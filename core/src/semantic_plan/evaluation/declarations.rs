//! Declaration calls and topological recomputation use these same owned values.
use crate::formula::ExpressionKind;
use super::*;
use crate::semantic_plan::{identity::BaseIdentity, values::SetPlan};
use crate::formula::Metadata;
use crate::metric_properties::Properties;
use crate::temporal::Builtins;
fn set_type(value: &Completed) -> Result<Type> {
    match &value.r#type {
        StaticType::Set(dtype) | StaticType::Literal(dtype) => Ok(dtype.clone()),
        StaticType::Metric(dtype) => Ok(dtype.result.clone()),
        _ => Err("expected a dimension or metric result type".into()),
    }
}
impl Evaluator {
    pub(super) fn declaration(&mut self, formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>) -> Result<Completed> {
        use Operation::*;
        if let Some(condition) = formula.operation.condition() {
            return Completed::new(Value::Error(condition.message().into()), StaticType::Error);
        }
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            if let CellInput::Cell(id) = input {
                let (input_formula, value) = fetch(id)?;
                value.validate_inputs(&input_formula)?;
                if matches!(input_formula.operation, Scope(_)) && formula.operation.is_lookup() {continue;}
                if let Value::Error(cause) = &value.value {
                    if matches!(formula.operation, Composition(_) | Interface(_)) {inputs.push((id.clone(), value));continue;}
                    return Completed::new(Value::Error(cause.clone()), StaticType::Error);
                }
                inputs.push((id.clone(), value));
            }
        }
        let input = |index:usize| inputs.get(index).ok_or_else(||crate::CoreError::Internal(format!("{:?} missing input {index}",formula.operation)));
        let static_set = |dtype:Type,source:Option<Source>| Completed::new(Value::Set{plan:SetPlan::Static(dtype.clone()),source}, StaticType::Set(dtype));
        match &formula.operation {
            SetExpression { operator, fields: names } => {
                use crate::lua_boundary::SetOperator;
                let dtype = |index| set_type(&input(index)?.1);
                let left = dtype(0)?;
                let (key, source) = match operator {
                    SetOperator::Negate => (left.negate(), None),
                    SetOperator::NamedProduct => {
                        let fields = names.iter().enumerate().map(|(index, name)| {
                            Ok((name.clone(), dtype(index + 1)?))
                        }).collect::<Result<Vec<_>>>()?;
                        let source = matches!(input(0)?.1.value, Value::Set { source: Some(_), .. })
                            .then(|| Source::Input(inputs[0].0.clone()));
                        (left.named_product(&fields)?, source)
                    }
                    SetOperator::Union | SetOperator::PublicUnion => {
                        let right = dtype(1)?;
                        let union = if matches!(operator, SetOperator::PublicUnion) {
                            left.public_union(&right, self.builtins.require("Null")?)?
                        } else {
                            left.union(&right)?
                        };
                        let source = Source::Union(inputs.iter().map(|(cell, _)| Source::Input(cell.clone())).collect());
                        (union, Some(source))
                    }
                    SetOperator::Intersection => {
                        let right = dtype(1)?;
                        (left.intersection(&right)?, None)
                    }
                    SetOperator::Product => {
                        let right = dtype(1)?;
                        let source = Source::Product {
                            left: Box::new(Source::Input(inputs[0].0.clone())),
                            right: Box::new(Source::Input(inputs[1].0.clone())),
                        };
                        (left.product(&right), Some(source))
                    }
                };
                static_set(key, source)
            }
            Set(recipe) => {
                use cell_operation::{SetKind, SetRecipe};
                let mut source = None;
                let dtype = match recipe {
                    SetRecipe::Base(identity) => Type::Base(identity.clone()),
                    SetRecipe::Subset(declaration) => Type::OpaqueSubset {
                        declaration: declaration.clone(),
                        parent: Box::new(set_type(&input(0)?.1)?),
                    },
                    SetRecipe::Structural(dtype) => dtype.clone(),
                    SetRecipe::Node(recipe) => {
                        let component = |index: Option<usize>| -> Result<Box<Source>> {
                            let (cell, value) = input(index.ok_or("product has no component input")?)?;
                            if !matches!(value.r#type, StaticType::Set(_)) { return Err("product fields must be dimensions".into()); }
                            Ok(Box::new(Source::Input(cell.clone())))
                        };
                        source = match recipe.tag {
                            SetKind::Product => Some(Source::Product { left: component(recipe.left)?, right: component(recipe.right)? }),
                            SetKind::Union => Some(Source::Union(inputs.iter().map(|(cell, _)| Source::Input(cell.clone())).collect())),
                            _ => None,
                        };
                        let node = recipe.clone().try_map_refs(|index, _| match index {
                            Some(index) => set_type(&input(index)?.1),
                            None => Ok(Type::Absent),
                        })?;
                        match recipe.tag {
                            SetKind::Literal => node.primitive.datum_literal(&node.value)?,
                            SetKind::Union => node.parts.iter().try_fold(Type::empty(), |a, b| a.union(b))?,
                            SetKind::Intersection => node.parts.iter().try_fold(Type::any(), |a, b| a.intersection(b))?,
                            _ => Type::from(node.map_payload(|tag| tag.tag().into(), serde_json::Value::from)),
                        }
                    }
                };
                static_set(dtype, source)
            }
            Dimension { declaration, .. } => {
                let declaration = declaration.clone();
                // Representation is an explicit input but never nominal identity.
                set_type(&input(0)?.1)?;
                let dtype=if inputs.len()>1 {Type::OpaqueSubset{declaration,parent:Box::new(set_type(&input(1)?.1)?)}}
                    else {Type::Base(BaseIdentity::Declared(declaration))};
                static_set(dtype.clone(),Some(Source::Nominal{domain:dtype}))
            }
            Member(member) => {
                if member.projection {
                    return self.projection(formula, member, fetch);
                }
                if inputs.len()!=2 {return Err(format!("{} metric {}",if inputs.len()>2 {"ambiguous"} else {"no"},member.name.as_deref().unwrap_or("")).into());}
                let (receiver_id,receiver)=input(0)?;
                let (selected_id,selected)=input(1)?;
                self.application(receiver_id,receiver,selected_id,selected,fetch)
            }
            NamedValue { key, .. } => {
                if inputs.len()!=1 {return Err(format!("no namespace export {}.{}",key.namespace, key.name).into());}
                let (selected, value)=input(0)?;
                if let (Value::Metric(plan),StaticType::Metric(dtype))=(&value.value,&value.r#type) {
                    return Completed::new(Value::Metric(MetricPlan{expression:Expr::Input(selected.clone()),source:Source::Input(selected.clone()),..plan.clone()}),StaticType::Metric(dtype.clone()));
                }
                let (Value::Set { source, .. },StaticType::Set(dtype)) = (&value.value,&value.r#type) else {return Err("namespace value reference is not a dimension or metric".into());};
                static_set(dtype.clone(), source.as_ref().map(|_| Source::Input(selected.clone())))
            }
            Interface(interface) => {
                let names = &interface.members;
                if inputs.len()!=names.len()+1 {return Err("lookup read has unselected Cell inputs".into());}
                let mut members=Vec::new();let mut types=Vec::new();
                for (index,name) in names.iter().enumerate() {
                    let name=name.clone();
                    let (id,result)=input(index+1)?;members.push((name.clone(),id.clone()));types.push((name,result.r#type.clone()));
                }
                Completed::new(Value::Composition{members,constraints:vec![]},StaticType::Composition(types))
            }
            Composition(names) => {
                if names.len()>inputs.len() {return Err("composition missing fields".into());}
                let mut members=Vec::new();let mut types=Vec::new();
                for (index,name) in names.iter().enumerate() {
                    let name=name.clone();
                    let (id,result)=input(index)?;
                    members.push((name.clone(),id.clone()));types.push((name,result.r#type.clone()));
                }
                Completed::new(Value::Composition{members,constraints:inputs[names.len()..].iter().map(|(id,_)|id.clone()).collect()},StaticType::Composition(types))
            }
            Scope(scope) => Completed::new(Value::Scope(scope.clone()), StaticType::Scope),
            CodeExport(key) => Completed::new(Value::Callable(key.clone()), StaticType::Callable),
            Namespace(name) => Completed::new(Value::Namespace(name.clone()), StaticType::Namespace),
            Literal(value) => {
                let dtype = set_type(&input(0)?.1)?;
                if !crate::membership::accepts(&dtype, value, &self.builtins)? { return Err("literal does not belong to the declared dimension".into()); }
                let expression = if matches!(value, cell_operation::Datum::Null) { Expr::Node(Box::new(Expression { meta: Metadata::default(), kind: ExpressionKind::Null {} })) }
                    else { Expr::Node(Box::new(Expression { meta: Metadata::default(), kind: ExpressionKind::Literal { value: value.clone().into() } })) };
                Completed::new(Value::Literal { expression }, StaticType::Literal(dtype))
            }
            TypedLiteral { value, singleton, duration } => {
                let declared = set_type(&input(0)?.1)?;
                let duration_value;
                let value = if *duration {
                    duration_value = cell_operation::Datum::Number(crate::temporal::duration_value(&declared, value)?);
                    &duration_value
                } else {
                    value
                };
                let (exact, value) = crate::membership::typed_literal(&declared, value, &self.builtins)?;
                let expression = if matches!(value, cell_operation::Datum::Null) {
                    Expr::Node(Box::new(Expression { meta: Metadata::default(), kind: ExpressionKind::Null {} }))
                } else {
                    let literal = |value| Expr::Node(Box::new(Expression { meta: Metadata::default(), kind: ExpressionKind::Literal { value } }));
                    if exact.node().primitive == Type::builtin(super::super::identity::BuiltinKind::Time) {
                        if declared.subtype(self.builtins.require("Day")?)? {
                            let date = value.as_str().and_then(|value| value.get(..10)).ok_or("invalid UTC date")?;
                            Expr::call("cast_date", vec![literal(serde_json::json!(date))])
                        } else {
                            Expr::call("to_timestamp", vec![literal(value.into())])
                        }
                    } else {
                        literal(value.into())
                    }
                };
                let dtype = if exact.tag() != "literal" || *singleton {
                    exact
                } else {
                    declared
                };
                Completed::new(Value::Literal { expression }, StaticType::Literal(dtype))
            }
            SourceField { key, unique, unused, .. } => {
                let (domain_id,domain)=input(0)?;
                let domain=set_type(domain)?;
                let returns=set_type(&input(1)?.1)?;
                let nullable = !returns.disjoint(self.builtins.require("Null")?)?;
                let unique = *unique;
                if unique && nullable {return Err("invertible metric cannot return null on its domain".into());}
                let source=Source::Input(domain_id.clone());
                let expression=Expr::Node(Box::new(Expression { meta:Metadata::default(), kind: ExpressionKind::Field {plan:source.clone(),name:key.name.clone()} }));
                Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source,expression,
                    properties:Properties{nullable,unused:*unused,unused_origins:None},unique}),StaticType::Metric(MetricType{domain,result:returns}))
            }
            Formula { .. } | LiftLiteral => {
                let (unique, cube_measure) = match formula.operation {
                    Formula { unique, cube_measure } => (unique, cube_measure),
                    LiftLiteral => (false, false),
                    _ => unreachable!(),
                };
                let (domain_id,domain_input)=input(0)?;
                let domain=set_type(domain_input)?;
                let (body_id,body)=input(1)?;
                if cube_measure {
                    let StaticType::Metric(dtype) = &body.r#type else {
                        return Err("cube metric must be an aggregate on the cube schema".into());
                    };
                    if !matches!(domain, Type::Cube(_)) || domain.hash()? != dtype.domain.hash()? {
                        return Err("aggregate uses a different cube schema".into());
                    }
                }
                self.require_public_fact(body_id,body,fetch)?;
                // A body on its own Group/Filter is evaluated at the declared
                // argument through the same composition kernel. Unit bodies
                // are independent values, just like literal constants.
                let mut expression=Expr::Input(body_id.clone());
                let body=if let StaticType::Metric(dtype)=&body.r#type {
                    let unit = self.builtins.require("Unit")?;
                    if !dtype.domain.subtype(unit)? || domain.subtype(unit)? {
                        let applied=self.application(domain_id,domain_input,body_id,body,fetch)?;
                        if let Value::Metric(plan)=&applied.value {expression=plan.expression.clone();}
                        applied
                    }else{body.clone()}
                }else{body.clone()};
                let returns=if inputs.len()>2 {set_type(&input(2)?.1)?}else{set_type(&body)?};
                let body_type = set_type(&body)?;
                if !body_type.subtype(&returns)? {return Err("metric formula has incompatible result type".into());}
                let nullable=!returns.disjoint(self.builtins.require("Null")?)?;
                if unique && nullable {return Err("invertible metric cannot return null on its domain".into());}
                let unused=matches!(&body.value,Value::Metric(plan) if plan.properties.unused);
                // A literal on the universal formal domain has no population.
                // Nominal declarations retain their rows, even with literal bodies.
                let universal = domain.tag() == "any";
                let source=if universal && matches!(&body.value,Value::Literal{..}) {Source::Unit}
                    else{Source::Input(domain_id.clone())};
                Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source,expression,
                    properties:Properties{nullable,unused,unused_origins:None},unique}),StaticType::Metric(MetricType{domain,result:returns}))
            }
            _ => unreachable!(),
        }
    }
}

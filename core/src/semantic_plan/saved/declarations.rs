//! Declaration calls and topological recomputation use these same owned values.
use super::*;
use crate::semantic_plan::{identity::{BaseIdentity, NominalDeclKey}, values::SetPlan};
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
        if let Some(condition)=formula.literals["lookup"].get("condition") {
            let condition:super::SelectionCondition=serde_json::from_value(condition.clone()).map_err(|error|crate::CoreError::Internal(error.to_string()))?;
            return Completed::new(Value::Error(condition.message()),StaticType::Error);
        }
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            if let CellInput::Cell(id) = input {
                let (input_formula, value) = fetch(id)?;
                value.validate_inputs(&input_formula)?;
                if input_formula.operation=="scope" && matches!(formula.operation.as_str(),"member"|"lookup-read") {continue;}
                if let Value::Error(cause) = &value.value {
                    if formula.operation == "composition" || formula.operation=="lookup-read" && formula.literals["lookup"]["method"]=="interface" {inputs.push((id.clone(), value));continue;}
                    return Completed::new(Value::Error(cause.clone()), StaticType::Error);
                }
                inputs.push((id.clone(), value));
            }
        }
        let input = |index:usize| inputs.get(index).ok_or_else(||crate::CoreError::Internal(format!("{} missing input {index}",formula.operation)));
        let static_set = |dtype:Type,source:Option<Source>| Completed::new(Value::Set{plan:SetPlan::Static(dtype.clone()),source}, StaticType::Set(dtype));
        match formula.operation.as_str() {
            "set-expression" => {
                use crate::lua_boundary::SetOperator;
                let operator: SetOperator = serde_json::from_value(formula.literals["operator"].clone())
                    .map_err(|error| crate::CoreError::Internal(error.to_string()))?;
                let dtype = |index| set_type(&input(index)?.1);
                let left = dtype(0)?;
                let (key, source) = match operator {
                    SetOperator::Negate => (left.negate(), None),
                    SetOperator::NamedProduct => {
                        let names = formula.literals["fields"].as_array().ok_or("missing named product fields")?;
                        let fields = names.iter().enumerate().map(|(index, name)| {
                            Ok((name.as_str().ok_or("missing product field name")?.to_owned(), dtype(index + 1)?))
                        }).collect::<Result<Vec<_>>>()?;
                        let source = matches!(input(0)?.1.value, Value::Set { source: Some(_), .. })
                            .then(|| Source::Input(inputs[0].0.clone()));
                        (left.named_product(&fields)?, source)
                    }
                    SetOperator::Union | SetOperator::PublicUnion => {
                        let right = dtype(1)?;
                        let union = if matches!(operator, SetOperator::PublicUnion) {
                            left.public_union(&right, self.owned_builtins.require("Null")?)?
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
            "set" => {
                let dtype = if let Some(identity) = formula.literals.get("base_identity") {
                    Type::Base(serde_json::from_value::<BaseIdentity>(identity.clone()).map_err(|e|crate::CoreError::Internal(e.to_string()))?)
                } else if let Some(declaration) = formula.literals.get("declaration") {
                    Type::OpaqueSubset {
                        declaration:serde_json::from_value(declaration.clone()).map_err(|e|crate::CoreError::Internal(e.to_string()))?,
                        parent:Box::new(set_type(&input(0)?.1)?),
                    }
                } else if let Some(value) = formula.literals.get("structural") {
                    serde_json::from_value(value.clone()).map_err(|e| crate::CoreError::Internal(e.to_string()))?
                } else {
                    let node:crate::sets::Node<Option<usize>> = serde_json::from_value(formula.literals.clone()).map_err(|e|crate::CoreError::Internal(e.to_string()))?;
                    if node.tag == "atom" { return Err("set atom has no proven identity".into()); }
                    let node = node.try_map_refs(|index, _| match index {
                        Some(index) => set_type(&input(index)?.1),
                        None => Ok(Type::Absent),
                    })?;
                    match node.tag.as_str() {
                        "literal" => node.primitive.literal(&node.value)?,
                        "union" => node.parts.iter().try_fold(Type::empty(), |a, b| a.union(b))?,
                        "intersection" => node.parts.iter().try_fold(Type::any(), |a, b| a.intersection(b))?,
                        _ => Type::from(node),
                    }
                };
                let source = if formula.literals["tag"] == "product" {
                    let component = |side: &str| -> Result<Box<Source>> {
                        let index = formula.literals[side].as_u64().ok_or("product has no component input")?;
                        let (cell, value) = input(index as usize)?;
                        if !matches!(value.r#type, StaticType::Set(_)) {return Err("product fields must be dimensions".into());}
                        Ok(Box::new(Source::Input(cell.clone())))
                    };
                    Some(Source::Product { left: component("left")?, right: component("right")? })
                } else if formula.literals["tag"] == "union" {
                    Some(Source::Union(inputs.iter().map(|(cell,_)|Source::Input(cell.clone())).collect()))
                } else {None};
                static_set(dtype,source)
            }
            "dimension" => {
                let declaration=NominalDeclKey{
                    namespace:formula.literals["namespace"].as_str().ok_or("dimension has no namespace")?.into(),
                    name:formula.literals["source"].as_str().ok_or("dimension has no declaration name")?.into(),
                };
                // Representation is an explicit input but never nominal identity.
                set_type(&input(0)?.1)?;
                let dtype=if inputs.len()>1 {Type::OpaqueSubset{declaration,parent:Box::new(set_type(&input(1)?.1)?)}}
                    else {Type::Base(BaseIdentity::Declared(declaration))};
                static_set(dtype.clone(),Some(Source::Nominal{domain:dtype}))
            }
            "member" => {
                if formula.literals["projection"] == true {
                    return self.projection(formula, fetch);
                }
                if inputs.len()!=2 {return Err(format!("{} metric {}",if inputs.len()>2 {"ambiguous"} else {"no"},formula.literals["lookup"]["name"].as_str().unwrap_or("" )).into());}
                let (receiver_id,receiver)=input(0)?;
                let (selected_id,selected)=input(1)?;
                self.application(receiver_id,receiver,selected_id,selected,fetch)
            }
            "lookup-read" if formula.literals["lookup"]["method"]=="value" => {
                if inputs.len()!=1 {return Err(format!("no namespace export {}.{}",formula.literals["lookup"]["binding"]["namespace"].as_str().unwrap_or(""),formula.literals["lookup"]["binding"]["name"].as_str().unwrap_or("")).into());}
                let (selected, value)=input(0)?;
                if let (Value::Metric(plan),StaticType::Metric(dtype))=(&value.value,&value.r#type) {
                    return Completed::new(Value::Metric(MetricPlan{expression:Expr::Input(selected.clone()),formula:Expr::Input(selected.clone()),source:Source::Input(selected.clone()),..plan.clone()}),StaticType::Metric(dtype.clone()));
                }
                let (Value::Set { source, .. },StaticType::Set(dtype)) = (&value.value,&value.r#type) else {return Err("namespace value reference is not a dimension or metric".into());};
                static_set(dtype.clone(), source.as_ref().map(|_| Source::Input(selected.clone())))
            }
            "lookup-read" => {
                let names=formula.literals["members"].as_array().ok_or("lookup read has no selected members")?;
                if inputs.len()!=names.len()+1 {return Err("lookup read has unselected Cell inputs".into());}
                let mut members=Vec::new();let mut types=Vec::new();
                for (index,name) in names.iter().enumerate() {
                    let name=name.as_str().ok_or("lookup member is not text")?.to_owned();
                    let (id,result)=input(index+1)?;members.push((name.clone(),id.clone()));types.push((name,result.r#type.clone()));
                }
                Completed::new(Value::Composition{members,constraints:vec![]},StaticType::Composition(types))
            }
            "composition" => {
                let names=formula.literals.as_array().ok_or("composition has no ordered field names")?;
                if names.len()>inputs.len() {return Err("composition missing fields".into());}
                let mut members=Vec::new();let mut types=Vec::new();
                for (index,name) in names.iter().enumerate() {
                    let name=name.as_str().ok_or("composition field name is not text")?.to_owned();
                    let (id,result)=input(index)?;
                    members.push((name.clone(),id.clone()));types.push((name,result.r#type.clone()));
                }
                Completed::new(Value::Composition{members,constraints:inputs[names.len()..].iter().map(|(id,_)|id.clone()).collect()},StaticType::Composition(types))
            }
            "scope" => Completed::new(Value::Scope(serde_json::from_value(formula.literals.clone()).map_err(|error|crate::CoreError::Invalid(error.to_string()))?),StaticType::Scope),
            "code-export" => Completed::new(
                Value::Callable(serde_json::from_value(formula.literals.clone()).map_err(|error| crate::CoreError::Invalid(error.to_string()))?),
                StaticType::Callable,
            ),
            "namespace" => Completed::new(Value::Namespace(formula.literals.as_str().or_else(||formula.literals["name"].as_str()).ok_or("namespace has no name")?.into()),StaticType::Namespace),
            "literal" => {
                let dtype=set_type(&input(0)?.1)?;
                if !crate::membership::accepts(&dtype, &formula.literals, &self.owned_builtins)? {return Err("literal does not belong to the declared dimension".into());}
                let expression=if formula.literals.is_null() {Expr::Node(Box::new(Expression::Null{meta:Metadata::default()}))}
                    else {Expr::Node(Box::new(Expression::Literal{meta:Metadata::default(),value:formula.literals.clone()}))};
                Completed::new(Value::Literal{expression},StaticType::Literal(dtype))
            }
            "typed-literal" => {
                let declared = set_type(&input(0)?.1)?;
                let raw = &formula.literals["value"];
                let value = if formula.literals["duration"] == true {
                    serde_json::json!(crate::temporal::duration_value(&declared, raw)?)
                } else {
                    raw.clone()
                };
                let (exact, value) = crate::membership::typed_literal(&declared, &value, &self.owned_builtins)?;
                let expression = if value.is_null() {
                    Expr::Node(Box::new(Expression::Null { meta: Metadata::default() }))
                } else {
                    let literal = |value| Expr::Node(Box::new(Expression::Literal { meta: Metadata::default(), value }));
                    if exact.node().primitive == Type::builtin(super::super::identity::BuiltinKind::Time) {
                        if declared.subtype(self.owned_builtins.require("Day")?)? {
                            let date = value.as_str().and_then(|value| value.get(..10)).ok_or("invalid UTC date")?;
                            Expr::call("cast_date", vec![literal(serde_json::json!(date))])
                        } else {
                            Expr::call("to_timestamp", vec![literal(value)])
                        }
                    } else {
                        literal(value)
                    }
                };
                let dtype = if exact.tag() != "literal" || formula.literals["singleton"] == true {
                    exact
                } else {
                    declared
                };
                Completed::new(Value::Literal { expression }, StaticType::Literal(dtype))
            }
            "source-field" | "identity-field" | "identity-representation" => {
                let (domain_id,domain)=input(0)?;
                let domain=set_type(domain)?;
                let returns=set_type(&input(1)?.1)?;
                let nullable = !returns.disjoint(self.owned_builtins.require("Null")?)?;
                let unique=formula.literals["unique"]==true;
                if unique && nullable {return Err("invertible metric cannot return null on its domain".into());}
                let source=Source::Input(domain_id.clone());
                let expression=Expr::Node(Box::new(Expression::Field{meta:Metadata::default(),plan:source.clone(),name:formula.literals["column"].as_str().ok_or("source field has no column")?.into()}));
                Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source,formula:expression.clone(),expression,
                    properties:Properties{nullable,unused:formula.literals["unused"]==true,unused_origins:None},unique}),StaticType::Metric(MetricType{domain,result:returns}))
            }
            "formula" => {
                let (domain_id,domain_input)=input(0)?;
                let domain=set_type(domain_input)?;
                let (body_id,body)=input(1)?;
                if formula.literals["cube_measure"] == true {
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
                    let unit = self.owned_builtins.require("Unit")?;
                    if !dtype.domain.subtype(unit)? || domain.subtype(unit)? {
                        let applied=self.application(domain_id,domain_input,body_id,body,fetch)?;
                        if let Value::Metric(plan)=&applied.value {expression=plan.expression.clone();}
                        applied
                    }else{body.clone()}
                }else{body.clone()};
                let returns=if inputs.len()>2 {set_type(&input(2)?.1)?}else{set_type(&body)?};
                let body_type = set_type(&body)?;
                if !body_type.subtype(&returns)? {return Err("metric formula has incompatible result type".into());}
                let nullable=!returns.disjoint(self.owned_builtins.require("Null")?)?;
                let unique=formula.literals["unique"]==true;
                if unique && nullable {return Err("invertible metric cannot return null on its domain".into());}
                let unused=matches!(&body.value,Value::Metric(plan) if plan.properties.unused);
                // A literal on the universal formal domain has no population.
                // Nominal declarations retain their rows, even with literal bodies.
                let universal = domain.tag() == "any";
                let source=if universal && matches!(&body.value,Value::Literal{..}) {Source::Unit}
                    else{Source::Input(domain_id.clone())};
                Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source,formula:expression.clone(),expression,
                    properties:Properties{nullable,unused,unused_origins:None},unique}),StaticType::Metric(MetricType{domain,result:returns}))
            }
            _ => unreachable!(),
        }
    }
}

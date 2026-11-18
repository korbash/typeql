//! Saved inputs for the same semantic operation bodies as declaration calls.
//! No Lua, native records, current name lookups or persistent scratch metadata.
use super::{
    values::{Completed, ExpressionPlan, MetricPlan, MetricType, Source, StaticType, Value},
    Expr, LiteralKind, Operand, Type,
};
use crate::{
    formula::{Expression, Operator},
    storage::{CellFormula, CellId, CellInput},
};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, crate::CoreError>;
mod declarations;
mod union;
mod application;
mod case;
mod basic;
mod membership;
mod product;
mod aggregate;
mod inference;
mod selection;
mod scopes;
mod metric_family;
mod name_cycles;
mod implementation;
mod support;
pub(crate) use selection::{SelectionCondition,Selection,NameBinding};
pub(crate) struct Evaluator {
    sets: crate::sets::Engine,
    types: crate::temporal::Types,
}
struct Input {
    cell: CellId,
    formula: CellFormula,
    value: Completed,
}
#[derive(Clone)]
enum Argument {
    Cell(CellId),
    Literal(ExpressionPlan),
}
fn expression(value: Expr<Argument, Source, Source>) -> Result<ExpressionPlan> {
    match value {
        Expr::PairElement{input:Argument::Cell(input),index} => Ok(Expr::PairElement{input,index}),
        Expr::PairElement{..} => Err("literal cannot be a saved pair input".into()),
        Expr::Input(Argument::Cell(id)) => Ok(Expr::Input(id)),
        Expr::Input(Argument::Literal(plan)) => Ok(plan),
        Expr::Apply{function:Argument::Cell(function),receiver:Argument::Cell(receiver)} => Ok(Expr::Apply{function,receiver}),
        Expr::Apply{..} => Err("literal cannot be a saved application input".into()),
        Expr::Lookup{function:Argument::Cell(function),receiver:Argument::Cell(receiver),lookup} => Ok(Expr::Lookup{function,receiver,lookup}),
        Expr::Lookup{..} => Err("lookup inputs require cells".into()),
        Expr::Node(node) => Ok(Expr::Node(Box::new(node.try_map_refs(
            &mut expression,
            &mut Ok,
            &mut Ok,
        )?))),
    }
}
fn metric(input: &Input) -> Result<(&MetricPlan, &MetricType)> {
    match (&input.value.value, &input.value.r#type) {
        (Value::Metric(plan), StaticType::Metric(dtype)) => Ok((plan, dtype)),
        _ => Err("binary operation requires a metric".into()),
    }
}
impl Evaluator {
    pub(crate) fn new(types: &BTreeMap<String, Type>) -> Result<Self> {
        let mut sets = crate::sets::Engine::default();
        let types = types
            .iter()
            .map(|(name, dtype)| Ok((name.clone(), dtype.restore(&mut sets)?)))
            .collect::<Result<_>>()?;
        Ok(Self {
            sets,
            types: crate::temporal::Types(types),
        })
    }
    pub(crate) fn evaluate(
        &mut self,
        formula: &CellFormula,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
        mut infer: impl FnMut(
            &mut crate::sets::Engine,
            crate::semantics::BinaryType<'_>,
        ) -> Result<Option<String>>,
    ) -> Result<Completed> {
        let value = match formula.operation.as_str() {
            "defined" | "fact" | "witness" | "membership" => self.support(formula,&mut fetch),
            "implementation-read" | "implementation-column" => self.implementation(formula, &mut fetch),
            "error" => Completed::new(Value::Error(formula.literals.as_str().ok_or("error has no cause")?.into()), StaticType::Error),
            "one-of" => self.union(formula, &mut fetch),
            "variants" => self.variants(formula, &mut fetch),
            "case" => self.case(formula, &mut fetch),
            "binary" => self.binary(formula, &mut fetch, &mut infer),
            "tuple" | "pair" => self.product(formula,&mut fetch),
            "call" if formula.literals["method"].as_str().is_some_and(super::aggregate::is_method) => self.aggregate(formula, &mut fetch),
            "call" if formula.literals["method"]=="cube" => self.cube_key(formula, &mut fetch),
            "cube-population" | "cube-axis" | "cube-level" | "cube-level-on-keys" => self.cube(formula, &mut fetch),
            "membership-check" => self.membership(formula,&mut fetch),
            "call" if matches!(formula.literals["method"].as_str(),Some("is"|"is_not")) => self.membership_call(formula,&mut fetch),
            "call" if formula.literals["method"]=="parameter" => self.parameter(formula,&mut fetch),
            "call" if formula.literals["method"]=="at" => self.application_call(formula,&mut fetch),
            "call" if matches!(formula.literals["method"].as_str(), Some("asof" | "inverse")) => self.lookup_call(formula, &mut fetch),
            "unary" | "call" => self.basic(formula,&mut fetch),
            "metric-family" => self.metric_family(formula,&mut fetch),
            "scope" | "lookup-read" | "set" | "dimension" | "source-field" | "identity-field" | "identity-representation" | "literal" | "formula" | "namespace" | "composition" | "member" => self.declaration(formula, &mut fetch),
            operation => {
                return Err(crate::CoreError::Internal(format!(
                    "cell operation {operation} has no saved evaluator"
                )))
            }
        };
        let value = match value {
            Err(crate::CoreError::Invalid(cause)) => {
                Completed::new(Value::Error(cause), StaticType::Error)?
            }
            other => other?,
        };
        value.validate_inputs(formula)?;
        Ok(value)
    }
    fn binary(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
        infer: &mut impl FnMut(
            &mut crate::sets::Engine,
            crate::semantics::BinaryType<'_>,
        ) -> Result<Option<String>>,
    ) -> Result<Completed> {
        use crate::temporal::Builtins;
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (input_formula, value) = fetch(cell)?;
            value.validate_inputs(&input_formula)?;
            if let Value::Error(cause) = &value.value {
                return Completed::new(Value::Error(cause.clone()), StaticType::Error);
            }
            inputs.push(Input {
                cell: cell.clone(),
                formula: input_formula,
                value,
            });
        }
        let first = inputs.first().ok_or("binary operation requires a metric")?;
        let (_, first_type) = metric(first)?;
        let null = self.types.get("Null")?;
        let first_result = first_type.result.restore(&mut self.sets)?;
        let expected =
            crate::semantics::scalar_type(&mut self.sets, &first_result, null, false)?.dtype;
        let literals = formula.literals["literals"]
            .as_array()
            .filter(|v| v.len() == 2)
            .ok_or_else(|| {
                crate::CoreError::Internal("binary formula has no two operand slots".into())
            })?;
        let op = formula.literals["operator"]
            .as_str()
            .ok_or("missing binary operator")?;
        use serde::Deserialize;
        let operator = Operator::deserialize(serde::de::value::StrDeserializer::<
            serde::de::value::Error,
        >::new(if op == ".." { "||" } else { op }))
        .map_err(|e| crate::CoreError::Invalid(format!("invalid binary operator: {e}")))?;
        let mut next = inputs.iter();
        let mut operands = Vec::new();
        for literal in literals {
            if literal.is_null() {
                let input = next.next().ok_or_else(|| {
                    crate::CoreError::Internal("binary formula lost a cell operand".into())
                })?;
                let (plan, dtype) = metric(input)?;
                let returns = dtype.result.restore(&mut self.sets)?;
                let scalar = crate::semantics::scalar_type(&mut self.sets, &returns, null, false)?;
                let resolved = super::values::resolve_source(&plan.source, &input.formula, |id| {
                    let (formula, value) = fetch(id)?;
                    value.validate_inputs(&formula)?;
                    Ok((formula, value.value))
                })?;
                operands.push(Operand {
                    expression:Argument::Cell(input.cell.clone()),formula:Argument::Cell(input.cell.clone()),
                    dtype:scalar.dtype,temporal_type:returns.clone(),inference_type:returns,
                    shape:plan.shape,nullable:plan.properties.nullable,
                    source:Source::Input(input.cell.clone()),source_key:resolved.comparison_key()?,
                    parameter:matches!(&plan.expression,Expr::Node(node) if matches!(node.as_ref(),Expression::Parameter{..})),
                    literal:false,literal_integral:None,
                });
            } else {
                let kind = LiteralKind::parse(literal["kind"].as_str().unwrap_or(""))?;
                let value = &literal["value"];
                let plan = super::binary_literal(
                    &mut self.sets, kind, value, &expected, &self.types,
                )?;
                let carrier = self.types.get(kind.builtin())?;
                let dtype = if matches!(kind, LiteralKind::Null) {
                    carrier.to_owned()
                } else {
                    crate::membership::literal(&mut self.sets, value, carrier)?
                };
                let arg = Argument::Literal(plan.plan);
                operands.push(Operand {
                    expression: arg.clone(),
                    formula: arg,
                    dtype: plan.dtype,
                    temporal_type: dtype.clone(),
                    inference_type: dtype,
                    shape: crate::model::MetricShape::Scalar,
                    nullable: plan.nullable,
                    source: Source::Unit,
                    source_key: Source::Unit.comparison_key()?,
                    parameter: false,
                    literal: true,
                    literal_integral: None,
                });
            }
        }
        if next.next().is_some() {
            return Err(crate::CoreError::Internal(
                "binary formula has extra cell operands".into(),
            ));
        }
        let mut operands = operands.into_iter();
        let result = super::binary(
            &mut self.sets,
            operator,
            operands.next().unwrap(),
            operands.next().unwrap(),
            &self.types,
            infer,
        )?;
        let scalar =
            crate::semantics::scalar_type(&mut self.sets, &result.returns, null, result.nullable)?;
        let domain = match &result.source {
            Source::Input(id) => metric(
                inputs
                    .iter()
                    .find(|i| i.cell == *id)
                    .ok_or("binary source is not an input")?,
            )?
            .1
            .domain
            .clone(),
            Source::Unit => first_type.domain.clone(),
            _ => {
                return Err(crate::CoreError::Internal(
                    "binary produced an undeclared source".into(),
                ))
            }
        };
        let parents = inputs
            .iter()
            .map(|input| {
                let plan = metric(input)?.0;
                Ok(crate::metric_create::ParentProperties {
                    shape: plan.shape,
                    nullable: plan.properties.nullable,
                    unused: plan.properties.unused,
                    unused_origins: plan.properties.unused_origins.clone(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut properties = crate::metric_create::infer_properties(
            crate::metric_create::PropertyDeclaration {
                shape: crate::model::MetricShape::Scalar,
                nullable: Some(result.nullable),
                explicit_returns: false,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        properties.nullable = scalar.nullable;
        let value = MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            source: result.source,
            expression: expression(result.expression)?,
            formula: expression(result.formula)?,
            properties,
            unique: false,
        };
        Completed::new(
            Value::Metric(value),
            StaticType::Metric(MetricType {
                domain,
                result: Type::capture(&self.sets, &scalar.returns)?,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    mod aggregate;
    mod application;
    mod projection;
    mod dimension_product;
    mod union;
    mod dates;
    mod membership;
    mod case;
    use super::*;
    use crate::{
        formula::Metadata, metric_create::Properties, semantic_plan::values::SetPlan, sets::Node,
    };
    use serde_json::{json, Value as Json};
    fn setup() -> (BTreeMap<String, Type>, Type) {
        let mut sets = crate::sets::Engine::default();
        for node in json!([
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"integer","tag":"refinement","parent":"number","predicate":"integer"},
            {"key":"string","tag":"atom","name":"String","primitive":"string"},
            {"key":"null","tag":"atom","name":"Null","primitive":"null"},
            {"key":"boolean","tag":"atom","name":"Bool","primitive":"boolean"},
            {"key":"user","tag":"atom","name":"Item","namespace":"demo","primitive":"number"}
        ])
        .as_array()
        .unwrap()
        {
            sets.insert(serde_json::from_value::<Node>(node.clone()).unwrap())
                .unwrap();
        }
        use crate::semantic_plan::identity::{BaseIdentity as B, BuiltinKind as K, NominalDeclKey};
        let known = BTreeMap::from([
            ("number".into(), B::Builtin(K::Number)),
            ("string".into(), B::Builtin(K::String)),
            ("null".into(), B::Builtin(K::Null)),
            ("boolean".into(), B::Builtin(K::Bool)),
            (
                "user".into(),
                B::Declared(NominalDeclKey {
                    namespace: "demo".into(),
                    name: "Item".into(),
                }),
            ),
        ]);
        let types = [
            ("Number", "number"),
            ("Integer", "integer"),
            ("String", "string"),
            ("Null", "null"),
            ("Bool", "boolean"),
            ("Time", "0"),
            ("Duration", "0"),
            ("CalendarDuration", "0"),
        ]
        .into_iter()
        .map(|(name, key)| {
            (
                name.into(),
                Type::capture_known(&sets, key, &known).unwrap(),
            )
        })
        .collect();
        (types, Type::capture_known(&sets, "user", &known).unwrap())
    }
    type Cells = BTreeMap<CellId, (CellFormula, Completed)>;
    fn file_selection(cells:&mut Cells,receiver:&CellId,name:Option<&str>,method:Option<&str>,imports:Vec<crate::scope::Import>)->(CellFormula,crate::storage::CellNameKey,CellId) {
        let key=crate::storage::CellNameKey{domain:None,namespace:crate::scope::FILE_SCOPES.into(),name:"fixture.lua".into()};
        let scope=crate::scope::FileScope{imports};let cell=insert(cells,CellFormula{operation:"scope".into(),inputs:vec![],literals:json!(scope)},Completed::new(Value::Scope(scope),StaticType::Scope).unwrap());
        (CellFormula{operation:if method.is_some(){"lookup-read"}else{"member"}.into(),inputs:vec![CellInput::Cell(receiver.clone()),CellInput::Cell(cell.clone()),CellInput::Name(key.clone())],literals:json!({"lookup":{"name":name,"method":method,"file_scope":key}})},key,cell)
    }
    fn imported(namespace:&str)->crate::scope::Import {crate::scope::Import{namespace:namespace.into(),views:vec![]}}
    fn name_rows(key:&crate::storage::CellNameKey,bindings:&BTreeMap<crate::storage::CellNameKey,Vec<CellId>>)->Vec<(String,CellId)> {
        if key.name=="*" {bindings.iter().filter(|(name,_)|name.namespace==key.namespace&&name.name!="*").flat_map(|(name,cells)|cells.iter().map(|cell|(name.name.clone(),cell.clone()))).collect()}
        else {bindings.get(key).into_iter().flatten().map(|cell|(key.name.clone(),cell.clone())).collect()}
    }

    fn insert(cells: &mut Cells, formula: CellFormula, value: Completed) -> CellId {
        value.validate_inputs(&formula).unwrap();
        let id = formula.id().unwrap();
        cells.insert(id.clone(), (formula, value));
        id
    }
    fn domain(cells: &mut Cells, dtype: &Type) -> CellId {
        insert(
            cells,
            CellFormula {
                operation: "dimension".into(),
                inputs: vec![],
                literals: json!({"namespace":"demo","name":"Item"}),
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: Some(Source::Nominal {
                        domain: dtype.clone(),
                    }),
                },
                StaticType::Set(dtype.clone()),
            )
            .unwrap(),
        )
    }
    fn constant(
        cells: &mut Cells,
        domain: &CellId,
        domain_type: &Type,
        returns: &Type,
        value: i64,
    ) -> CellId {
        let expression = Expr::Node(Box::new(Expression::Literal {
            meta: Metadata::default(),
            value: json!(value),
        }));
        insert(
            cells,
            CellFormula {
                operation: "constant-metric".into(),
                inputs: vec![CellInput::Cell(domain.clone())],
                literals: json!({"value":value,"returns":"Integer"}),
            },
            Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(domain.clone()),
                    formula: expression.clone(),
                    expression,
                    properties: Properties {
                        nullable: false,
                        unused: false,
                        unused_origins: None,
                    },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: domain_type.clone(),
                    result: returns.clone(),
                }),
            )
            .unwrap(),
        )
    }
    fn add(a: &CellId, b: &CellId) -> CellFormula {
        CellFormula {
            operation: "binary".into(),
            inputs: vec![CellInput::Cell(a.clone()), CellInput::Cell(b.clone())],
            literals: json!({"operator":"+","literals":[null,null]}),
        }
    }
    fn evaluate(evaluator: &mut Evaluator, formula: &CellFormula, cells: &Cells) -> Completed {
        evaluator
            .evaluate(
                formula,
                |id| {
                    cells
                        .get(id)
                        .cloned()
                        .ok_or_else(|| crate::CoreError::Internal("missing test cell".into()))
                },
                crate::semantics::binary_type,
            )
            .unwrap()
    }
    #[test]
    fn saved_product_error_without_an_explicit_return_type_remains_selectable() {
        use crate::temporal::Builtins;
        let (types,item)=setup();let mut evaluator=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
        let domain=domain(&mut cells,&item);
        let cause="product components must have the same source";
        let body=insert(&mut cells,CellFormula{operation:"tuple".into(),inputs:vec![],literals:json!({"values":[]})},Completed::new(Value::Error(cause.into()),StaticType::Error).unwrap());
        let declaration=CellFormula{operation:"formula".into(),inputs:vec![CellInput::Cell(domain.clone()),CellInput::Cell(body)],literals:json!({})};
        let error=evaluate(&mut evaluator,&declaration,&cells);let declaration=insert(&mut cells,declaration,error);
        let key=crate::storage::CellNameKey{domain:None,namespace:"demo".into(),name:"broken".into()};
        let mut optional=item.restore(&mut evaluator.sets).unwrap();optional=evaluator.sets.combine("union",&optional,evaluator.types.get("Null").unwrap()).unwrap();let optional=Type::capture(&evaluator.sets,&optional).unwrap();
        let receiver=insert(&mut cells,CellFormula{operation:"test-optional-domain".into(),inputs:vec![],literals:json!(null)},Completed::new(Value::Set{plan:SetPlan::Static(optional.clone()),source:None},StaticType::Set(optional)).unwrap());
        for operation in ["member","lookup-read"] {
            let (formula,scope_key,scope_cell)=file_selection(&mut cells,&receiver,Some("broken"),(operation=="lookup-read").then_some("interface"),vec![imported("demo")]);
            let bindings=BTreeMap::from([(key.clone(),vec![declaration.clone()]),(scope_key,vec![scope_cell])]);
            let selected=evaluator.select(&formula,|key|Ok(name_rows(key,&bindings)),|id|Ok(cells[id].clone())).unwrap();
            assert!(selected.inputs.contains(&CellInput::Cell(declaration.clone())));
            let value=evaluate(&mut evaluator,&selected,&cells);
            if operation=="member" {assert!(matches!(value.value,Value::Error(message)if message==cause));}
            else {assert!(matches!(value.value,Value::Composition{members,..}if members==vec![("broken".into(),declaration.clone())]));}
        }
    }
    #[test]
    fn saved_product_source_guards_and_error_repair_keep_the_original_formula() {
        use crate::semantic_plan::identity::{BaseIdentity,NominalDeclKey};
        let (types,item)=setup();let mut evaluator=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
        let a=domain(&mut cells,&item);let first=constant(&mut cells,&a,&item,&types["Number"],3);
        let other=Type::Base(BaseIdentity::Declared(NominalDeclKey{namespace:"demo".into(),name:"Other".into()}));
        let b=insert(&mut cells,CellFormula{operation:"other-domain".into(),inputs:vec![],literals:json!("Other")},Completed::new(
            Value::Set{plan:SetPlan::Static(other.clone()),source:Some(Source::Nominal{domain:other.clone()})},StaticType::Set(other.clone())).unwrap());
        let unrelated=constant(&mut cells,&b,&other,&types["Number"],5);
        let make=|right|CellFormula{operation:"tuple".into(),inputs:vec![CellInput::Cell(first.clone()),CellInput::Cell(right)],literals:json!({"values":[{"value":{"input":0}},{"value":{"input":1}}]})};
        let invalid=make(unrelated);let rejected=evaluate(&mut evaluator,&invalid,&cells);
        let Value::Error(cause)=&rejected.value else {panic!("{rejected:?}")};assert!(cause.contains("same source"));
        let bad=insert(&mut cells,invalid.clone(),rejected.clone());
        let dependent=CellFormula{operation:"pair".into(),inputs:vec![CellInput::Cell(bad)],literals:json!({"values":[{"value":{"input":0}},{"value":{"kind":"number","value":0}}]})};
        let inherited=evaluate(&mut evaluator,&dependent,&cells);assert_eq!(crate::storage::canonical_key(&inherited).unwrap(),crate::storage::canonical_key(&rejected).unwrap());
        let good=constant(&mut cells,&a,&item,&types["Integer"],7);let repaired=make(good);
        assert_eq!(invalid.operation,repaired.operation);assert_ne!(invalid.id().unwrap(),repaired.id().unwrap());
        let result=evaluate(&mut evaluator,&repaired,&cells);let StaticType::Metric(dtype)=&result.r#type else {panic!("{result:?}")};
        assert_eq!(crate::storage::canonical_key(&dtype.domain).unwrap(),crate::storage::canonical_key(&item).unwrap());
        result.validate_inputs(&repaired).unwrap();
        let mut pair=repaired.clone();pair.operation="pair".into();assert_ne!(repaired.id().unwrap(),pair.id().unwrap());
        assert!(matches!(evaluate(&mut evaluator,&pair,&cells).value,Value::Metric(plan) if plan.shape==crate::model::MetricShape::Pair));
        let mut named=repaired.clone();named.literals["named"]=json!(true);named.literals["values"][0]["name"]=json!("a");named.literals["values"][1]["name"]=json!("a");
        assert!(matches!(evaluate(&mut evaluator,&named,&cells).value,Value::Error(cause) if cause.contains("duplicate")));
    }
    #[test]
    fn saved_product_preserves_exact_literals_and_ordered_shape() {
        let (types,_)=setup(); let mut evaluator=Evaluator::new(&types).unwrap();
        let formula=CellFormula{operation:"tuple".into(),inputs:vec![],literals:json!({"named":true,"values":[
            {"name":"amount","value":{"kind":"number","value":0}},
            {"name":"flag","value":{"kind":"boolean","value":false}},
            {"name":"note","value":{"kind":"string","value":""}}]})};
        let result=evaluate(&mut evaluator,&formula,&Cells::new());
        let StaticType::Metric(dtype)=&result.r#type else {panic!("{result:?}")};
        let key=dtype.result.restore(&mut evaluator.sets).unwrap();
        let shape=evaluator.sets.node(&key).unwrap();
        assert_eq!(shape.fields.iter().map(|field|field.name.as_str()).collect::<Vec<_>>(),vec!["amount","flag","note"]);
        let Value::Metric(plan)=&result.value else {panic!("metric")};
        assert!(matches!(plan.source,Source::Unit));
        assert!(!plan.properties.nullable);
        result.validate_inputs(&formula).unwrap();
        let mut other=formula.clone();other.literals["values"][1]["value"]["value"]=json!(true);
        assert_ne!(formula.id().unwrap(),other.id().unwrap());
        assert_ne!(result.type_hash,evaluate(&mut evaluator,&other,&Cells::new()).type_hash);
    }
    #[test]
    fn coalesce_null_fallback_retains_domain_and_distinct_formula_hashes() {
        use crate::semantic_plan::identity::{BaseIdentity,NominalDeclKey};
        let (types,dtype)=setup();let mut evaluator=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
        let domain=domain(&mut cells,&dtype);
        for (value,kind,carrier) in [(json!(0),"number","Number"),(json!(false),"boolean","Bool"),(json!(""),"string","String")] {
            let null_expr=Expr::Node(Box::new(Expression::Null{meta:Metadata::default()}));
            let null=insert(&mut cells,CellFormula{operation:"test-null".into(),inputs:vec![CellInput::Cell(domain.clone())],literals:json!({"carrier":carrier})},
                Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Input(domain.clone()),formula:null_expr.clone(),expression:null_expr,
                    properties:Properties{nullable:true,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:dtype.clone(),result:types["Null"].clone()})).unwrap());
            let formula=CellFormula{operation:"call".into(),inputs:vec![CellInput::Cell(null)],literals:json!({"method":"coalesce","arguments":[{"kind":kind,"value":value}]})};
            let result=evaluate(&mut evaluator,&formula,&cells);let StaticType::Metric(t)=&result.r#type else{panic!("{result:?}")};assert_eq!(crate::storage::canonical_key(&t.domain).unwrap(),crate::storage::canonical_key(&dtype).unwrap());
            let actual=t.result.restore(&mut evaluator.sets).unwrap();
            let expected=crate::membership::literal(&mut evaluator.sets,&value,&evaluator.types.0[carrier]).unwrap();
            assert!(evaluator.sets.subtype(&actual,&expected).unwrap() && evaluator.sets.subtype(&expected,&actual).unwrap());
            let Value::Metric(plan)=&result.value else{panic!("metric")};assert!(!plan.properties.nullable);
            let formula_id=formula.id().unwrap();
            let type_hash=result.type_hash.clone();
            let total=insert(&mut cells,formula.clone(),result);
            let compile=|table:&str| {
                let graph=crate::semantic_plan::presentation::graph(&total,"fallback","snowflake",|id|Ok(cells[id].clone()),|_,_|Ok(serde_json::from_value::<crate::model::Plan>(json!({
                    "id":0,"tag":"table","name":"items","table":table,"schema":[]
                })).unwrap())).unwrap();
                crate::sql::compile_graph(graph).unwrap()["sql"].clone()
            };
            assert_ne!(compile("one.items"),compile("two.items"));
            assert_eq!(cells[&total].0.id().unwrap(),formula_id);
            assert_eq!(cells[&total].1.type_hash,type_hash,"physical binding cannot decide logical coalesce type");
            for (receiver_type,is_null) in [(types["Null"].clone(),true),(Type::Base(BaseIdentity::Declared(NominalDeclKey{namespace:"demo".into(),name:"Outside".into()})),false)] {
                let receiver=insert(&mut cells,CellFormula{operation:"test-receiver".into(),inputs:vec![],literals:json!({"type":receiver_type})},
                    Completed::new(Value::Set{plan:SetPlan::Static(receiver_type.clone()),source:Some(Source::Nominal{domain:receiver_type.clone()})},StaticType::Set(receiver_type.clone())).unwrap());
                let application=CellFormula{operation:"member".into(),inputs:vec![CellInput::Cell(receiver),CellInput::Cell(total.clone())],literals:json!({})};
                let applied=evaluate(&mut evaluator,&application,&cells);
                if !is_null {assert!(matches!(applied.value,Value::Error(cause) if cause.contains("not applicable to receiver domain")));continue;}
                let StaticType::Metric(t)=applied.r#type else{panic!("applied metric")};
                let actual=t.result.restore(&mut evaluator.sets).unwrap();let null=evaluator.types.0["Null"].clone();
                assert!(evaluator.sets.subtype(&actual,&null).unwrap() && evaluator.sets.subtype(&null,&actual).unwrap());
            }
            let different=CellFormula{literals:json!({"method":"coalesce","arguments":[{"kind":kind,"value":value},{"kind":"nil","value":null}]}),..formula};
            assert_ne!(different.id().unwrap(),formula_id,"ordered input/literals enter CellId even with the same inferred result");
        }
    }
    #[test]
    fn saved_conditionals_preserve_false_zero_empty_and_null_else_paths() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        for condition in [json!(true), json!(false), json!(null)] {
            for (value, kind, carrier) in [(json!(0),"number","Number"),(json!(false),"boolean","Bool"),(json!(""),"string","String")] {
                let expression=Expr::Node(Box::new(if condition.is_null(){Expression::Null{meta:Metadata::default()}}else{Expression::Literal{meta:Metadata::default(),value:condition.clone()}}));
                let flag=insert(&mut cells,CellFormula{operation:"test-condition".into(),inputs:vec![CellInput::Cell(domain.clone())],literals:condition.clone()},Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Input(domain.clone()),formula:expression.clone(),expression,properties:Properties{nullable:condition.is_null(),unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:dtype.clone(),result:types[if condition.is_null(){"Null"}else{"Bool"}].clone()})).unwrap());
                let expression=Expr::Node(Box::new(Expression::Literal{meta:Metadata::default(),value:value.clone()}));
                let data=insert(&mut cells,CellFormula{operation:"test-data".into(),inputs:vec![CellInput::Cell(domain.clone())],literals:value.clone()},Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Input(domain.clone()),formula:expression.clone(),expression,properties:Properties{nullable:false,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:dtype.clone(),result:types[carrier].clone()})).unwrap());
                for formula in [
                    CellFormula{operation:"call".into(),inputs:vec![CellInput::Cell(flag.clone())],literals:json!({"method":"choose","arguments":[{"kind":kind,"value":value},{"kind":"nil","value":null}]})},
                    CellFormula{operation:"call".into(),inputs:vec![CellInput::Cell(flag),CellInput::Cell(data)],literals:json!({"method":"choose","arguments":[{"input":1},{"kind":"nil","value":null}]})}
                ] {
                    let result=evaluate(&mut evaluator,&formula,&cells);
                    let StaticType::Metric(t)=&result.r#type else{panic!("{result:?}")};
                    assert_eq!(crate::storage::canonical_key(&t.domain).unwrap(),crate::storage::canonical_key(&dtype).unwrap());
                    let actual=t.result.restore(&mut evaluator.sets).unwrap();
                    assert_eq!(crate::membership::accepts(&mut evaluator.sets,&actual,&value,&evaluator.types).unwrap(),condition==json!(true));
                    let null=evaluator.types.0["Null"].clone();
                    assert_eq!(!evaluator.sets.disjoint(&actual,&null).unwrap(),condition!=json!(true));
                    let Value::Metric(plan)=&result.value else{panic!("metric")};
                    assert!(matches!(&plan.expression,Expr::Node(n) if matches!(**n,Expression::Case{..})));
                    let total=insert(&mut cells,formula,result);
                    use crate::semantic_plan::identity::{BaseIdentity,NominalDeclKey};
                    for (receiver_type,is_null) in [(types["Null"].clone(),true),(Type::Base(BaseIdentity::Declared(NominalDeclKey{namespace:"demo".into(),name:"Outside".into()})),false)] {
                        let receiver=insert(&mut cells,CellFormula{operation:"test-receiver".into(),inputs:vec![],literals:json!({"type":receiver_type})},Completed::new(Value::Set{plan:SetPlan::Static(receiver_type.clone()),source:Some(Source::Nominal{domain:receiver_type.clone()})},StaticType::Set(receiver_type)).unwrap());
                        let application=CellFormula{operation:"member".into(),inputs:vec![CellInput::Cell(receiver),CellInput::Cell(total.clone())],literals:json!({})};
                        let applied=evaluate(&mut evaluator,&application,&cells);
                        if !is_null {
                            assert!(matches!(applied.value,Value::Error(cause) if cause.contains("not applicable to receiver domain")));
                            continue;
                        }
                        let StaticType::Metric(t)=applied.r#type else{panic!("application")};
                        let actual=t.result.restore(&mut evaluator.sets).unwrap();
                        assert!(evaluator.sets.subtype(&actual,&null).unwrap() && evaluator.sets.subtype(&null,&actual).unwrap());
                    }
                }
            }
        }
    }
    #[test]
    fn saved_coalesce_uses_ordered_inference_without_native_state() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 0);
        let formula = CellFormula {
            operation: "call".into(), inputs: vec![CellInput::Cell(a)],
            literals: json!({"method":"coalesce","arguments":[{"kind":"number","value":9}]}),
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        let StaticType::Metric(t) = &result.r#type else { panic!("metric type") };
        let actual=t.result.restore(&mut evaluator.sets).unwrap();
        let null=evaluator.types.0["Null"].clone();
        assert!(evaluator.sets.disjoint(&actual,&null).unwrap());
        assert!(crate::membership::accepts(&mut evaluator.sets,&actual,&json!(0),&evaluator.types).unwrap());
        assert!(!crate::membership::accepts(&mut evaluator.sets,&actual,&json!(9),&evaluator.types).unwrap());
        let wrong=CellFormula{literals:json!({"method":"coalesce","arguments":[{"kind":"string","value":"bad"}]}),..formula.clone()};
        let failed=evaluate(&mut evaluator,&wrong,&cells);
        assert!(matches!(failed.value,Value::Error(_)));
        assert_eq!(wrong.operation,"call");
        let primary=insert(&mut cells,wrong,failed.clone());
        let dependent=CellFormula{operation:"call".into(),inputs:vec![CellInput::Cell(primary)],literals:json!({"method":"coalesce","arguments":[{"kind":"number","value":1}]})};
        assert_eq!(format!("{:?}",evaluate(&mut evaluator,&dependent,&cells).value),format!("{:?}",failed.value));
        let Value::Metric(plan) = result.value else { panic!("metric plan") };
        let Expr::Node(n) = plan.expression else { panic!("owned plan") };
        assert!(matches!(*n,Expression::Coalesce{arguments,..} if arguments.len()==2));
    }
    #[test]
    fn saved_chain_recomputes_values_with_stable_types_and_direct_input_leaves() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 1);
        let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
        let e = constant(&mut cells, &domain, &dtype, &types["Integer"], 4);
        let formula_c = add(&a, &b);
        let result_c = evaluate(&mut evaluator, &formula_c, &cells);
        assert!(matches!(result_c.value, Value::Metric(_)));
        let c = insert(&mut cells, formula_c, result_c.clone());
        let formula_d = add(&c, &e);
        let result_d = evaluate(&mut evaluator, &formula_d, &cells);
        result_d.validate_inputs(&formula_d).unwrap();
        let Value::Metric(plan) = result_d.value else {
            panic!("successful source-compatible descendant")
        };
        assert!(matches!(plan.source,Source::Input(id) if id==c));
        let Expr::Node(expression) = plan.expression else {
            panic!("owned binary expression")
        };
        let Expression::Binary { left, right, .. } = *expression else {
            panic!("binary expression")
        };
        assert!(matches!(left,Expr::Input(id) if id==c));
        assert!(matches!(right,Expr::Input(id) if id==e));
        let changed_a = constant(&mut cells, &domain, &dtype, &types["Integer"], 3);
        let changed_formula = add(&changed_a, &b);
        let changed = evaluate(&mut evaluator, &changed_formula, &cells);
        assert_ne!(changed_formula.id().unwrap(), c);
        assert_eq!(changed.type_hash, result_c.type_hash);
    }
    #[test]
    fn literal_operands_are_owned_nodes_without_synthetic_cell_edges() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
        let formula = CellFormula {
            operation: "binary".into(),
            inputs: vec![CellInput::Cell(a.clone())],
            literals: json!({"operator":"+","literals":[null,{"kind":"number","value":1}]}),
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        result.validate_inputs(&formula).unwrap();
        let Value::Metric(plan) = result.value else {
            panic!("metric")
        };
        let Expr::Node(node) = plan.expression else {
            panic!("binary")
        };
        let Expression::Binary { right, .. } = *node else {
            panic!("binary")
        };
        let Expr::Node(node) = right else {
            panic!("literal stays owned")
        };
        assert!(matches!(*node,Expression::Literal {value,..} if value==json!(1)));
    }
    #[test]
    fn unsupported_and_internal_failures_never_become_completed_model_errors() {
        let (types,_)=setup();let mut evaluator=Evaluator::new(&types).unwrap();
        let formula=CellFormula{operation:"not-ported".into(),inputs:vec![],literals:json!(null)};
        assert!(matches!(evaluator.evaluate(&formula, |_|panic!("unsupported must fail before reading"),crate::semantics::binary_type),Err(crate::CoreError::Internal(_))));
        let formula=CellFormula{operation:"formula".into(),inputs:vec![CellInput::Cell(CellId("missing".into()))],literals:json!({})};
        assert!(matches!(evaluator.evaluate(&formula, |_|Err(crate::CoreError::Internal("broken store".into())),crate::semantics::binary_type),Err(crate::CoreError::Internal(cause)) if cause=="broken store"));
    }

    #[test]
    fn saved_dependents_keep_the_original_error_without_calling_semantics_again() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
        let cause = "no applicable metric named missing";
        let broken = insert(
            &mut cells,
            CellFormula {
                operation: "member".into(),
                inputs: vec![
                    CellInput::Cell(domain),
                    CellInput::Name(crate::storage::CellNameKey {domain:None,
                        namespace: "demo".into(),
                        name: "missing".into(),
                    }),
                ],
                literals: json!({"name":"missing"}),
            },
            Completed::new(Value::Error(cause.into()), StaticType::Error).unwrap(),
        );
        let formula = add(&broken, &b);
        let result = evaluator
            .evaluate(
                &formula,
                |id| Ok(cells[id].clone()),
                |_, _| panic!("input error must propagate before type inference"),
            )
            .unwrap();
        assert!(matches!(result.value,Value::Error(message) if message==cause));
        assert_eq!(formula.operation, "binary");
        assert!(matches!(formula.literals["literals"], Json::Array(_)));
    }
    #[test]
    fn a_checked_name_miss_repairs_the_saved_member_without_lua_and_losers_can_become_ambiguous() {
        use crate::storage::CellNameKey;
        let (types,dtype)=setup();let mut cells=Cells::new();
        let domain=domain(&mut cells,&dtype);
        let a=constant(&mut cells,&domain,&dtype,&types["Integer"],2);
        let b=constant(&mut cells,&domain,&dtype,&types["Integer"],3);
        let key_a=CellNameKey{domain:None,namespace:"provider".into(),name:"a".into()};
        let key_b=CellNameKey{domain:None,namespace:"other".into(),name:"a".into()};
        let (formula,scope_key,scope_cell)=file_selection(&mut cells,&domain,Some("a"),None,vec![imported("provider"),imported("other")]);
        let mut bindings=BTreeMap::from([(scope_key,vec![scope_cell])]);
        let mut evaluator=Evaluator::new(&types).unwrap();
        let missing=evaluator.evaluate(&formula,|id|Ok(cells[id].clone()),crate::semantics::binary_type).unwrap();
        assert!(matches!(missing.value,Value::Error(cause) if cause=="no metric a"));
        bindings.insert(key_a.clone(),vec![a.clone()]);
        let selected=evaluator.select(&formula,|key|Ok(name_rows(key,&bindings)),|id|Ok(cells[id].clone())).unwrap();
        assert_eq!(selected.inputs[1],CellInput::Cell(a.clone()));
        assert_ne!(selected.id().unwrap(),formula.id().unwrap());
        let repaired=evaluator.evaluate(&selected,|id|Ok(cells[id].clone()),crate::semantics::binary_type).unwrap();
        assert!(matches!(repaired.value,Value::Metric(_)));
        repaired.validate_inputs(&selected).unwrap();
        bindings.insert(key_b.clone(),vec![b.clone()]);
        let ambiguous=evaluator.select(&selected,|key|Ok(name_rows(key,&bindings)),|id|Ok(cells[id].clone())).unwrap();
        let failed=evaluator.evaluate(&ambiguous,|id|Ok(cells[id].clone()),crate::semantics::binary_type).unwrap();
        assert!(matches!(failed.value,Value::Error(cause) if cause=="ambiguous metric a"));
        // The selected old immutable result did not consult current bindings.
        assert!(matches!(repaired.value,Value::Metric(_)));
    }

    #[test]
    fn barrier_cycles_follow_selected_names_and_transitive_cells_without_cse_false_ownership() {
        use crate::storage::{Store,CellName,CellNameKey};
        let (types,dtype)=setup();let mut cells=Cells::new();
        let domain=domain(&mut cells,&dtype);
        let shared=constant(&mut cells,&domain,&dtype,&types["Integer"],2);
        let foreign=CellNameKey{domain:None,namespace:"foreign".into(),name:"a".into()};
        let own=CellNameKey{domain:None,namespace:"own".into(),name:"b".into()};
        let (formula,scope_key,scope_cell)=file_selection(&mut cells,&domain,Some("a"),None,vec![imported("foreign"),imported("own")]);
        let db=Store::memory().unwrap();
        for id in [&domain,&shared,&scope_cell] {
            db.cell_put(&cells[id].0).unwrap();db.cell_complete(id,&cells[id].1).unwrap();
        }
        db.cell_bind(&scope_key.namespace,&scope_key.storage_name(),&CellName{source:None,cell:scope_cell,metadata:json!({})}).unwrap();
        for (key,module) in [(&foreign,"provider"),(&own,"reader")] {
            db.cell_bind(&key.namespace,&key.storage_name(),&CellName{source:None,cell:shared.clone(),metadata:json!({"declared_by":module,"definition":{"path":format!("{module}.lua"),"line":1}})}).unwrap();
        }
        let mut evaluator=Evaluator::new(&types).unwrap();
        let select=|evaluator:&mut Evaluator,formula:&CellFormula|evaluator.select_with_names(formula,
            |key|db.cell_selector_bindings(key),
            |id|Ok((db.cell_formula(id)?.unwrap(),db.cell_result_required(id)?)));
        let (read,bindings)=select(&mut evaluator,&formula).unwrap();
        assert_eq!(bindings,vec![(foreign.clone(),shared.clone())]);
        let result=evaluator.evaluate(&read,|id|Ok(cells[id].clone()),crate::semantics::binary_type).unwrap();
        let read_cell=db.cell_put(&read).unwrap();db.cell_complete(&read_cell,&result).unwrap();
        let check=|evaluator:&mut Evaluator,input:&CellInput|db.cell_barrier_cycle(input,"reader",|formula|Ok(select(evaluator,formula)?.1));
        assert!(check(&mut evaluator,&CellInput::Cell(read_cell.clone())).unwrap().is_none(),"foreign a and unrelated own b share CSE but only a was selected");
        db.cell_bind(&foreign.namespace,&foreign.name,&CellName{source:None,cell:shared.clone(),metadata:json!({"declared_by":"reader"})}).unwrap();
        assert!(check(&mut evaluator,&CellInput::Cell(read_cell.clone())).unwrap().is_none(),"an own alias does not redeclare a structural foreign value");
        let nominal=CellFormula{operation:"formula".into(),inputs:vec![CellInput::Cell(domain.clone()),CellInput::Cell(shared.clone())],
            literals:json!({"declaration":{"namespace":"own","name":"actual","domain":domain},"unique":false})};
        let nominal_cell=db.cell_put(&nominal).unwrap();
        let result=evaluator.evaluate(&nominal,|id|Ok((db.cell_formula(id)?.unwrap(),db.cell_result_required(id)?)),crate::semantics::binary_type).unwrap();
        db.cell_complete(&nominal_cell,&result).unwrap();
        db.cell_bind("own","actual",&CellName{source:None,cell:nominal_cell.clone(),metadata:json!({"kind":"metric-declaration","declared_by":"reader"})}).unwrap();
        let alias=add(&nominal_cell,&shared);
        let result=evaluator.evaluate(&alias,|id|Ok((db.cell_formula(id)?.unwrap(),db.cell_result_required(id)?)),crate::semantics::binary_type).unwrap();
        let alias_cell=db.cell_put(&alias).unwrap();db.cell_complete(&alias_cell,&result).unwrap();
        db.cell_bind("foreign","alias",&CellName{source:None,cell:alias_cell.clone(),metadata:json!({"declared_by":"provider"})}).unwrap();
        assert!(check(&mut evaluator,&CellInput::Cell(alias_cell)).unwrap().is_some(),"a foreign alias cannot hide a transitive own nominal declaration");

    }

    #[test]
    fn direct_input_saved_chain_compiles_like_the_flat_owned_plan_without_native_state() {
        let (types,dtype)=setup();let mut evaluator=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
        let domain=domain(&mut cells,&dtype);
        let field=|cells:&mut Cells,name:&str| {
            let expression=Expr::Node(Box::new(Expression::Field{meta:Metadata::default(),plan:Source::Input(domain.clone()),name:name.into()}));
            insert(cells,CellFormula{operation:"source-field".into(),inputs:vec![CellInput::Cell(domain.clone())],literals:json!({"column":name,"returns":types["Integer"]})},
                Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Input(domain.clone()),formula:expression.clone(),expression,
                    properties:Properties{nullable:false,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:dtype.clone(),result:types["Integer"].clone()})).unwrap())
        };
        let a=field(&mut cells,"a");let b=field(&mut cells,"b");let e=field(&mut cells,"e");
        let formula_c=add(&a,&b);let result_c=evaluate(&mut evaluator,&formula_c,&cells);let c=insert(&mut cells,formula_c,result_c);
        let formula_d=add(&c,&e);let result_d=evaluate(&mut evaluator,&formula_d,&cells);let d=insert(&mut cells,formula_d.clone(),result_d.clone());
        let mut flat=result_d.clone();let Value::Metric(plan)=&mut flat.value else {panic!("metric")};
        let expression=Expr::Node(Box::new(Expression::Binary{meta:Metadata::default(),operator:Operator::Add,
            left:Expr::Node(Box::new(Expression::Binary{meta:Metadata::default(),operator:Operator::Add,left:Expr::Input(a.clone()),right:Expr::Input(b.clone())})),right:Expr::Input(e.clone())}));
        plan.expression=expression.clone();plan.formula=expression;plan.source=Source::Input(a.clone());
        let flat=insert(&mut cells,CellFormula{operation:"owned-flat".into(),inputs:vec![CellInput::Cell(a),CellInput::Cell(b),CellInput::Cell(e)],literals:json!(null)},flat);
        let compile=|id:&CellId,table:&str| {
            let graph=crate::semantic_plan::presentation::graph(id,"total","snowflake",|id|Ok(cells[id].clone()),|_,_|Ok(serde_json::from_value::<crate::model::Plan>(json!({
                "id":0,"tag":"table","name":"items","table":table,"identity":"id","schema":[
                    {"name":"a","kind":"number","physical":{"table":table,"column":"a"}},{"name":"b","kind":"number","physical":{"table":table,"column":"b"}},{"name":"e","kind":"number","physical":{"table":table,"column":"e"}}
                ]})).unwrap())).unwrap();
            assert_eq!(graph.plans.len(),1,"same immutable nominal source is shared only in this closed view");
            crate::sql::compile_graph(graph).unwrap()["sql"].clone()
        };
        assert_eq!(compile(&d,"one.items"),compile(&flat,"one.items"));
        assert_ne!(compile(&d,"one.items"),compile(&d,"two.items"));
        assert_eq!(cells[&d].0,formula_d);
        assert_eq!(cells[&d].1.type_hash,result_d.type_hash);
        assert_eq!(formula_d.inputs,vec![CellInput::Cell(c),formula_d.inputs[1].clone()]);
        cells[&d].1.validate_inputs(&formula_d).unwrap();
    }

    #[test]
    fn lookup_checks_domains_and_unselected_body_edits_keep_identity() {
        use crate::semantic_plan::identity::{BaseIdentity,NominalDeclKey};
        let (types,broad_type)=setup();let mut cells=Cells::new();
        let narrow_type=Type::OpaqueSubset{declaration:NominalDeclKey{namespace:"demo".into(),name:"Narrow".into()},parent:Box::new(broad_type.clone())};
        let other_type=Type::Base(BaseIdentity::Declared(NominalDeclKey{namespace:"demo".into(),name:"Other".into()}));
        let put_domain=|cells:&mut Cells,dtype:&Type,label:&str|insert(cells,CellFormula{operation:"dimension".into(),inputs:vec![],literals:json!({"namespace":"demo","name":label})},
            Completed::new(Value::Set{plan:SetPlan::Static(dtype.clone()),source:Some(Source::Nominal{domain:dtype.clone()})},StaticType::Set(dtype.clone())).unwrap());
        let broad_domain=put_domain(&mut cells,&broad_type,"Broad");let narrow_domain=put_domain(&mut cells,&narrow_type,"Narrow");let other_domain=put_domain(&mut cells,&other_type,"Other");
        let broad=constant(&mut cells,&broad_domain,&broad_type,&types["Integer"],1);
        let narrow=constant(&mut cells,&narrow_domain,&narrow_type,&types["Integer"],2);
        let other1=constant(&mut cells,&other_domain,&other_type,&types["Integer"],1);
        let other2=constant(&mut cells,&other_domain,&other_type,&types["Integer"],2);
        let broad_key=crate::storage::CellNameKey{domain:None,namespace:"arbitrary".into(),name:"broad".into()};
        let later_key=crate::storage::CellNameKey{domain:None,namespace:"arbitrary".into(),name:"later".into()};
        let mut import=imported("arbitrary");import.views.push(crate::scope::View{rename:[("broad".into(),"choice".into()),("later".into(),"choice".into())].into(),..Default::default()});
        let (formula,scope_key,scope_cell)=file_selection(&mut cells,&narrow_domain,Some("choice"),Some("resolve"),vec![import]);
        let mut bindings=BTreeMap::from([(broad_key.clone(),vec![broad.clone()]),(later_key.clone(),vec![]),(scope_key.clone(),vec![scope_cell.clone()])]);
        let mut evaluator=Evaluator::new(&types).unwrap();
        let select=|evaluator:&mut Evaluator,formula:&CellFormula,bindings:&BTreeMap<_,Vec<CellId>>|evaluator.select(formula,|key|Ok(name_rows(key,bindings)),|id|Ok(cells[id].clone())).unwrap();
        let first=select(&mut evaluator,&formula,&bindings);
        assert_eq!(first.inputs.iter().filter(|input|matches!(input,CellInput::Cell(_))).count(),3);
        for selected in [&narrow_domain,&broad,&scope_cell] {assert!(first.inputs.contains(&CellInput::Cell(selected.clone())),"receiver, selected broad metric and scope must all remain inputs");}
        assert!(first.inputs.contains(&CellInput::Name(later_key.clone())),"the missing alternative remains a checked Name dependency");
        bindings.insert(later_key.clone(),vec![other1.clone()]);let conflict=select(&mut evaluator,&first,&bindings);
        assert_eq!(first.id().unwrap(),conflict.id().unwrap(),"a disjoint candidate does not change the selected input");
        assert!(matches!(evaluate(&mut evaluator,&conflict,&cells).value,Value::Composition{..}));
        bindings.insert(later_key.clone(),vec![other2.clone()]);let changed=select(&mut evaluator,&conflict,&bindings);
        assert_eq!(conflict.id().unwrap(),changed.id().unwrap(),"unselected bodies are not selected inputs");
        bindings.insert(later_key.clone(),vec![narrow.clone()]);let nested=select(&mut evaluator,&changed,&bindings);
        assert_ne!(first.id().unwrap(),nested.id().unwrap(),"the fully covering narrower declaration wins");
        assert!(nested.inputs.contains(&CellInput::Cell(narrow.clone())));
        bindings.insert(later_key.clone(),vec![]);assert_eq!(first.id().unwrap(),select(&mut evaluator,&nested,&bindings).id().unwrap());
        // Exercise the real reverse index too: unchanged selection must leave
        // every checked Name user alive for a later applicable retarget.
        let db=crate::storage::Store::memory().unwrap();
        fn save(db:&crate::storage::Store,cells:&Cells,id:&CellId) {
            if db.cell_formula(id).unwrap().is_some(){return;}
            for input in &cells[id].0.inputs {if let CellInput::Cell(input)=input {save(db,cells,input);}}
            assert_eq!(db.cell_put(&cells[id].0).unwrap(),*id);db.cell_complete(id,&cells[id].1).unwrap();
        }
        for id in cells.keys(){save(&db,&cells,id);}
        db.cell_bind(&scope_key.namespace,&scope_key.storage_name(),&crate::storage::CellName{source:None,cell:scope_cell,metadata:json!({})}).unwrap();
        db.cell_bind(&broad_key.namespace,&broad_key.storage_name(),&crate::storage::CellName{source:None,cell:broad,metadata:json!({})}).unwrap();
        let read=db.cell_put(&first).unwrap();let value=evaluate(&mut evaluator,&first,&cells);db.cell_complete(&read,&value).unwrap();db.cell_add_module_user(&read,"reader").unwrap();
        let wave=|evaluator:&mut Evaluator|db.cell_substitute(BTreeMap::new(),&std::collections::BTreeSet::from([later_key.clone()]),|formula,_|Ok(formula.clone()),|formula| {
            let formula=evaluator.select(formula,|key|db.cell_selector_bindings(key),|id|Ok((db.cell_formula(id)?.ok_or("missing selection formula")?,db.cell_result_required(id)?)))?;
            let value=evaluator.evaluate(&formula,|id|Ok((db.cell_formula(id)?.unwrap(),db.cell_result_required(id)?)),crate::semantics::binary_type)?;Ok((formula,value))
        }).unwrap();
        db.cell_bind(&later_key.namespace,&later_key.storage_name(),&crate::storage::CellName{source:None,cell:other1.clone(),metadata:json!({})}).unwrap();
        let changed=wave(&mut evaluator);assert!(changed.modules.is_empty());
        assert!(changed.replacements.is_empty(),"an unchanged selection does not create a replacement");

        assert!(db.name_users(&later_key).unwrap().contains(&crate::storage::CellUser::Cell(conflict.id().unwrap())));
        db.cell_retarget_candidate(&later_key,"",&other1,&other2).unwrap();assert!(wave(&mut evaluator).modules.is_empty());
        db.cell_unbind(&later_key.namespace,&later_key.storage_name()).unwrap();let repaired=wave(&mut evaluator);
        assert!(repaired.replacements.is_empty(),"removing an inapplicable candidate leaves the original selection alive");


    }

    #[test]
    fn universal_literal_formulas_are_source_free_and_nominal_formulas_retain_their_population() {
        let (types,item)=setup();let mut evaluator=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
        evaluator.sets.insert(serde_json::from_value(json!({"key":"1","tag":"any"})).unwrap()).unwrap();
        let any=Type::capture(&evaluator.sets,"1").unwrap();
        let mut set=|dtype:Type,tag:&str|insert(&mut cells,CellFormula{operation:"set".into(),inputs:vec![],literals:json!({"tag":tag})},
            Completed::new(Value::Set{plan:SetPlan::Static(dtype.clone()),source:None},StaticType::Set(dtype)).unwrap());
        let any_cell=set(any.clone(),"any");let null_type=set(types["Null"].clone(),"null");
        let literal=CellFormula{operation:"literal".into(),inputs:vec![CellInput::Cell(null_type)],literals:Json::Null};
        let value=evaluate(&mut evaluator,&literal,&cells);let literal=insert(&mut cells,literal,value);
        let formula=CellFormula{operation:"formula".into(),inputs:vec![CellInput::Cell(any_cell),CellInput::Cell(literal)],literals:Json::Null};
        let result=evaluate(&mut evaluator,&formula,&cells);
        let StaticType::Metric(dtype)=&result.r#type else{panic!("{result:?}")};
        assert_eq!(dtype.domain.hash().unwrap(),any.hash().unwrap());assert_eq!(dtype.result.hash().unwrap(),types["Null"].hash().unwrap());
        assert!(matches!(&result.value,Value::Metric(plan) if matches!(plan.source,Source::Unit)));
        let constant=insert(&mut cells,formula.clone(),result);
        let graph=crate::semantic_plan::presentation::graph(&constant,"missing","snowflake",|id|Ok(cells[id].clone()),|_,_|Err("null constant must not need a physical source".into())).unwrap();
        assert!(graph.plans.is_empty());assert_eq!(graph.source.tag,"unit");
        let domain=domain(&mut cells,&item);
        for (value,carrier) in [(json!(false),"Bool"),(json!(0),"Integer"),(json!(""),"String"),(Json::Null,"Null")] {
            let dtype=types[carrier].clone();
            let type_cell=insert(&mut cells,CellFormula{operation:"test-type".into(),inputs:vec![],literals:json!(carrier)},Completed::new(Value::Set{plan:SetPlan::Static(dtype.clone()),source:None},StaticType::Set(dtype)).unwrap());
            let literal=CellFormula{operation:"literal".into(),inputs:vec![CellInput::Cell(type_cell)],literals:value};
            let result=evaluate(&mut evaluator,&literal,&cells);let literal=insert(&mut cells,literal,result);
            for (formal,source_free) in [(&formula.inputs[0],true),(&CellInput::Cell(domain.clone()),false)] {
                let formula=CellFormula{operation:"formula".into(),inputs:vec![formal.clone(),CellInput::Cell(literal.clone())],literals:Json::Null};
                let result=evaluate(&mut evaluator,&formula,&cells);
                let Value::Metric(plan)=result.value else{panic!("literal formula")};
                assert_eq!(matches!(plan.source,Source::Unit),source_free,"{carrier}");
                if !source_free {assert!(matches!(plan.source,Source::Input(ref id) if id==&domain));}
            }
        }
        let applied=CellFormula{operation:"member".into(),inputs:vec![CellInput::Cell(domain),CellInput::Cell(constant)],literals:Json::Null};
        let result=evaluate(&mut evaluator,&applied,&cells);assert!(matches!(result.value,Value::Metric(_)),"{result:?}");
        let StaticType::Metric(dtype)=result.r#type else{panic!("metric")};assert_eq!(dtype.result.hash().unwrap(),types["Null"].hash().unwrap());
    }

    #[test]
    fn saved_basic_operations_share_types_plans_and_primary_errors_without_native_state() {
        let (types,dtype)=setup();let mut evaluator=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
        let domain=domain(&mut cells,&dtype);let a=constant(&mut cells,&domain,&dtype,&types["Integer"],0);
        let formula=|operation:&str,literals:Json|CellFormula{operation:operation.into(),inputs:vec![CellInput::Cell(a.clone())],literals};
        for (formula,expected,tag,nullable) in [
            (formula("unary",json!("-")),"Number","unary",false),
            (formula("call",json!({"method":"floor","arguments":[]})),"Integer","call",false),
            (formula("call",json!({"method":"round","arguments":[]})),"Integer","call",false),
            (formula("call",json!({"method":"round","arguments":[{"kind":"number","value":2}]})),"Number","call",false),
            (formula("call",json!({"method":"round","arguments":[{"kind":"nil","value":null}]})),"Integer","call",true),
            (formula("call",json!({"method":"is","arguments":[]})),"Bool","null_check",false),
        ] {
            let result=evaluate(&mut evaluator,&formula,&cells);result.validate_inputs(&formula).unwrap();
            let StaticType::Metric(dtype)=&result.r#type else{panic!("{result:?}")};
            let actual=dtype.result.restore(&mut evaluator.sets).unwrap();let mut wanted=types[expected].restore(&mut evaluator.sets).unwrap();
            if nullable {wanted=evaluator.sets.combine("union",&wanted,evaluator.types.0.get("Null").unwrap()).unwrap();}
            assert!(evaluator.sets.subtype(&actual,&wanted).unwrap() && evaluator.sets.subtype(&wanted,&actual).unwrap(),"{actual} != {wanted}");
            let Value::Metric(plan)=&result.value else{panic!("metric")};assert_eq!(plan.properties.nullable,nullable);
            let Expr::Node(node)=&plan.expression else{panic!("owned expression")};assert_eq!(match node.as_ref(){Expression::Unary{..}=>"unary",Expression::Compare{..}=>"compare",Expression::NullCheck{..}=>"null_check",Expression::Call{..}=>"call",_=>"other"},tag);
            let repeated=evaluate(&mut evaluator,&formula,&cells);assert_eq!(result.type_hash,repeated.type_hash);
        }
        for (method,hint) in [("eq","x:is()"),("ne","x:is_not()")] {
            let formula=formula("call",json!({"method":method,"arguments":[{"kind":"nil","value":null}]}));
            let result=evaluate(&mut evaluator,&formula,&cells);
            assert!(matches!(result.value,Value::Error(cause) if cause.contains(hint)));
        }
        for (value,returns) in [(json!(false),"Bool"),(json!(0),"Integer"),(json!(""),"String"),(json!(null),"Null")] {
            let expression=Expr::Node(Box::new(Expression::Literal{meta:Metadata::default(),value:value.clone()}));
            let cell=insert(&mut cells,CellFormula{operation:"test-value".into(),inputs:vec![CellInput::Cell(domain.clone())],literals:value.clone()},Completed::new(Value::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Input(domain.clone()),expression:expression.clone(),formula:expression,properties:Properties{nullable:value.is_null(),unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:dtype.clone(),result:types[returns].clone()})).unwrap());
            let check=CellFormula{operation:"call".into(),inputs:vec![CellInput::Cell(cell.clone())],literals:json!({"method":"is","arguments":[]})};
            let result=evaluate(&mut evaluator,&check,&cells);
            let Value::Metric(plan)=result.value else{panic!("null check")};assert!(!plan.properties.nullable);
            assert!(matches!(plan.expression,Expr::Node(node) if matches!(node.as_ref(),Expression::NullCheck{value:Expr::Input(id),..} if id==&cell)));
            let unary=CellFormula{operation:"call".into(),inputs:vec![CellInput::Cell(cell)],literals:json!({"method":"not_","arguments":[]})};
            if returns=="Bool" {assert!(matches!(evaluate(&mut evaluator,&unary,&cells).value,Value::Metric(_)));}
        }
    }


}

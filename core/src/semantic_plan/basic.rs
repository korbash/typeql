//! The scalar operation body shared by native declaration adapters and saved
//! cells. Leaves, sources and guard targets belong to the calling adapter.
use super::{BinaryValue, Expr, Operand, SourceKey};
use crate::formula::{Expression, Metadata, Operator};
use crate::temporal::Builtins;
use serde_json::Value;
type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone)]
pub(crate) enum Operation {
    Date(super::dates::Operation),
    Coalesce,
    Where,
    Choose,
    Compare(Operator),
    Unary(Operator),
    Boolean(Operator),
    NullCheck(bool),
    Call {
        name: String,
        returns: Option<String>,
    },
}
pub(crate) struct Method {
    pub operation: Operation,
    pub default_zero: bool,
}
/// The existing public method dispatch, shared by both input adapters.
pub(crate) fn method(name: &str, kind: &str, argument_count: usize) -> Option<Method> {
    use Operation::*;
    use Operator as O;
    let operation = match name {
        "coalesce" => Coalesce,
        "where" => Where,
        "choose" => Choose,
        "eq" => Compare(O::Equal),
        "ne" => Compare(O::NotEqual),
        "lt" => Compare(O::Less),
        "lte" => Compare(O::LessEqual),
        "gt" => Compare(O::Greater),
        "gte" => Compare(O::GreaterEqual),
        "and_" => Boolean(O::And),
        "or_" => Boolean(O::Or),
        "not_" => Unary(O::Not),
        "is_null" => NullCheck(false),
        "is_not_null" => NullCheck(true),
        name => Call {
            name: match name {
                "round" | "lower" | "upper" | "floor" | "ceil" | "abs" | "substring"
                | "regexp_like" | "split_part" => name,
                "contains" if kind == "string" => name,
                "strip" => "trim",
                "to_string" => {
                    if argument_count == 0 {
                        "cast_string"
                    } else {
                        "to_varchar"
                    }
                }
                "to_number" => match kind {
                    "string" => "to_number",
                    "year" => "year",
                    _ => "cast_number",
                },
                "to_boolean" => "cast_boolean",
                _ => return None,
            }
            .into(),
            returns: None,
        },
    };
    Some(Method {
        operation,
        default_zero: name == "round",
    })
}
impl Operation {
    pub(crate) fn transport(&self) -> (&'static str, Value) {
        use serde_json::json;
        match self {
            Self::Date(_) => unreachable!("temporal methods use owned construction"),
            Self::Coalesce | Self::Where | Self::Choose => unreachable!("conditional construction uses owned cells"),
            Self::Compare(op) => ("compare", json!({"operator":op})),
            Self::Unary(op) => ("unary", json!({"operator":op})),
            Self::Boolean(op) => ("boolean", json!({"operator":op})),
            Self::NullCheck(negated) => ("null_check", json!({"negated":negated})),
            Self::Call { name, returns } => ("call", json!({"call":name,"returns":returns})),
        }
    }
}
#[derive(Clone)]
pub(crate) struct Guard<G> {
    pub target: G,
    pub subtype: String,
    pub preserve_null: bool,
}
#[derive(Clone)]
pub(crate) struct Guards<G> {
    pub yes: Vec<Guard<G>>,
    pub no: Vec<Guard<G>>,
}
impl<G> Default for Guards<G> {
    fn default() -> Self {
        Self {
            yes: vec![],
            no: vec![],
        }
    }
}
pub(crate) struct Input<I, S, K, G> {
    pub value: Operand<I, S, K>,
    pub guards: Guards<G>,
    pub target: Option<G>,
    pub literal_value: Value,
}
/// Literal anchoring belongs to the same typed operation as its validation.
pub(crate) fn argument_type(
    e: &mut crate::sets::Engine,
    operation: &Operation,
    receiver: &str,
    position: usize,
    previous: Option<&str>,
    types: &impl Builtins,
) -> Result<Option<String>> {
    Ok(match operation {
        Operation::Date(_) => None,
        Operation::Where if position == 0 => Some(types.get("Bool")?.into()),
        Operation::Where | Operation::Choose => {
            let dtype = if matches!(operation, Operation::Where) { Some(receiver) } else { previous };
            match dtype {
                Some(dtype) if crate::semantics::storage_kind(e, dtype)? != "null" => Some(dtype.into()),
                _ => None,
            }
        }
        Operation::Coalesce if crate::semantics::storage_kind(e, receiver)? == "null" => None,
        Operation::Coalesce | Operation::Compare(_) => Some(receiver.into()),
        Operation::Boolean(_) => Some(types.get("Bool")?.into()),
        _ => None,
    })
}
pub(crate) struct Public<'a> {
    pub name: &'a str,
    pub precision: Option<f64>,
}
pub(crate) struct Output<I, S, P, F, G> {
    pub value: BinaryValue<I, S, P, F>,
    pub guards: Guards<G>,
}
fn kind<I, S, K, G>(
    e: &mut crate::sets::Engine,
    m: &Input<I, S, K, G>,
    accepted: &str,
    name: &str,
) -> Result<()> {
    crate::metrics::require_scalar(m.value.shape, name)?;
    let actual = crate::semantics::storage_kind(e, &m.value.dtype)?;
    crate::metrics::require_kind(&actual, &[accepted], &m.value.dtype, name)
}
pub(crate) fn apply<I: Clone, S: Clone, P, F, K: SourceKey, G: Clone>(
    e: &mut crate::sets::Engine,
    operation: &Operation,
    receiver: Input<I, S, K, G>,
    arguments: Vec<Input<I, S, K, G>>,
    types: &impl Builtins,
    public: Option<Public<'_>>,
) -> Result<Output<I, S, P, F, G>> {
    use Operation::*;
    let name = match operation {
        Date(_) => "temporal method",
        Coalesce => "coalesce",
        Where => "where",
        Choose => "choose",
        Compare(_) => "compare",
        Unary(_) => "unary",
        Boolean(_) => "boolean",
        NullCheck(_) => "null_check",
        Call { .. } => "call",
    };
    crate::metrics::require_scalar(receiver.value.shape, name)?;
    for argument in &arguments {
        if argument.value.source_key != receiver.value.source_key
            && !argument.value.source_key.is_unit()
            && !argument.value.parameter
        {
            return Err(format!(
                "metric source mismatch: {} vs {}",
                argument.value.source_key, receiver.value.source_key
            )
            .into());
        }
    }
    let mut returns = receiver.value.dtype.clone();
    let mut nullable = receiver.value.nullable || arguments.iter().any(|a| a.value.nullable);
    let mut guards = Guards::default();
    let date_plan = if let Date(op)=operation {Some(super::dates::plan(e,op,&receiver,&arguments,types)?)}else{None};
    match operation {
        Date(_) => { returns=date_plan.as_ref().unwrap().returns.clone(); }
        Where | Choose => {
            if arguments.len() != 2 {
                return Err(format!("{name} expects two arguments").into());
            }
            let (condition, yes, no) = if matches!(operation, Where) {
                (&arguments[0], &receiver, &arguments[1])
            } else {
                (&receiver, &arguments[0], &arguments[1])
            };
            crate::metrics::require_scalar(condition.value.shape, name)?;
            let condition_kind = crate::semantics::storage_kind(e, &condition.value.dtype)?;
            crate::metrics::require_kind(&condition_kind, &["boolean", "null"], &condition.value.dtype, name)?;
            for branch in [yes, no] { crate::metrics::require_scalar(branch.value.shape, name)?; }
            let yes_kind = crate::semantics::storage_kind(e, &yes.value.dtype)?;
            let no_kind = crate::semantics::storage_kind(e, &no.value.dtype)?;
            crate::metrics::require_compatible(&yes_kind, &no_kind, &yes.value.dtype, &no.value.dtype, name)?;
            returns = yes.value.dtype.clone();
            nullable = yes.value.nullable || no.value.nullable;
        }
        Coalesce => {
            for argument in &arguments {
                crate::metrics::require_scalar(argument.value.shape, name)?;
                let a = crate::semantics::storage_kind(e, &receiver.value.dtype)?;
                let b = crate::semantics::storage_kind(e, &argument.value.dtype)?;
                crate::metrics::require_compatible(
                    &a,
                    &b,
                    &receiver.value.dtype,
                    &argument.value.dtype,
                    name,
                )?;
            }
            nullable = receiver.value.nullable && arguments.iter().all(|a| a.value.nullable);
            if !receiver.value.nullable {
                guards = receiver.guards.clone();
            }
        }
        Compare(operator) => {
            let b = arguments.first().ok_or("missing comparison operand")?;
            if b.value.literal && b.literal_value.is_null() {
                let hint = match operator {
                    Operator::Equal => Some("x:is()"),
                    Operator::NotEqual => Some("x:is_not()"),
                    _ => None,
                };
                if let Some(hint) = hint {
                    return Err(format!("comparison with literal nil is unsupported; use {hint}").into());
                }
            }
            crate::metrics::require_scalar(b.value.shape, name)?;
            let a_kind = crate::semantics::storage_kind(e, &receiver.value.dtype)?;
            let b_kind = crate::semantics::storage_kind(e, &b.value.dtype)?;
            crate::metrics::require_compatible(
                &a_kind,
                &b_kind,
                &receiver.value.dtype,
                &b.value.dtype,
                operator.as_str(),
            )?;
            if let Some(mut value) = b
                .literal_value
                .as_bool()
                .filter(|_| matches!(operator, Operator::Equal | Operator::NotEqual))
            {
                if *operator == Operator::NotEqual {
                    value = !value;
                }
                guards = receiver.guards.clone();
                if !value {
                    std::mem::swap(&mut guards.yes, &mut guards.no);
                }
            }
            for m in [&receiver, b] {
                if let Some(target) = &m.target {
                    let constraint = Guard {
                        target: target.clone(),
                        subtype: m.value.dtype.clone(),
                        preserve_null: false,
                    };
                    guards.yes.push(constraint.clone());
                    guards.no.push(constraint);
                }
            }
            if *operator == Operator::Equal && !b.literal_value.is_null() {
                let carrier = types.get(if b.literal_value.is_string() {
                    "String"
                } else if b.literal_value.is_boolean() {
                    "Bool"
                } else {
                    "Number"
                })?;
                let exact = crate::membership::literal(e, &b.literal_value, carrier)?;
                if !e.disjoint(&receiver.value.dtype, &exact)? {
                    if let Some(target) = &receiver.target {
                        guards.yes.push(Guard {
                            target: target.clone(),
                            subtype: exact,
                            preserve_null: false,
                        });
                    }
                }
            }
            returns = types.get("Bool")?.into();
        }
        Unary(operator) => match operator {
            Operator::Subtract => {
                kind(e, &receiver, "number", "unary -")?;
                returns = if crate::temporal::is_temporal(e, &receiver.value.temporal_type, types)?
                {
                    receiver.value.temporal_type.clone()
                } else {
                    types.get("Number")?.into()
                };
            }
            Operator::Not => {
                kind(e, &receiver, "boolean", "not")?;
                returns = types.get("Bool")?.into();
                guards = receiver.guards.clone();
                std::mem::swap(&mut guards.yes, &mut guards.no);
            }
            _ => return Err("invalid unary operator".into()),
        },
        Boolean(operator) => {
            kind(e, &receiver, "boolean", name)?;
            let b = arguments.first().ok_or("missing boolean operand")?;
            kind(e, b, "boolean", name)?;
            guards = receiver.guards.clone();
            match operator {
                Operator::And => {
                    guards.yes.extend(b.guards.yes.clone());
                    guards.no.clear();
                }
                Operator::Or => {
                    guards.no.extend(b.guards.no.clone());
                    guards.yes.clear();
                }
                _ => return Err("invalid boolean operator".into()),
            }
            returns = types.get("Bool")?.into();
        }
        NullCheck(negated) => {
            returns = types.get("Bool")?.into();
            nullable = false;
            if let Some(target) = &receiver.target {
                let constraint = Guard {
                    target: target.clone(),
                    subtype: receiver.value.dtype.clone(),
                    preserve_null: false,
                };
                if *negated {
                    guards.yes.push(constraint)
                } else {
                    guards.no.push(constraint)
                }
            }
        }
        Call {
            name,
            returns: declared,
        } => {
            let (result, min, max) = crate::operations::call_signature(name)?;
            if !(min..=max).contains(&(arguments.len() + 1)) {
                return Err(format!(
                    "invalid argument count for {name}: got {}, expected {min}..={max}",
                    arguments.len() + 1
                )
                .into());
            }
            if let Some(declared) = declared {
                returns = declared.clone();
            } else if let Some(result) = result {
                returns = types.get(result)?.into();
            }
            if name == "tuple" {
                nullable = false;
            }
        }
    }
    if let Some(public) = public {
        if crate::semantics::integer_operation(public.name, public.precision) {
            returns = types.get("Integer")?.into();
        }
    }
    let plan = |formula: bool| {
        let leaf = |m: &Input<I, S, K, G>| {
            Expr::Input(if formula {
                m.value.formula.clone()
            } else {
                m.value.expression.clone()
            })
        };
        let a = leaf(&receiver);
        if let Some(plan)=&date_plan {return plan.expression(&receiver,&arguments,formula);}
        let node = match operation {
            Date(_)=>unreachable!("temporal plan already built"),
            Where | Choose => {
                let (condition, yes, no) = if matches!(operation, Where) {
                    (leaf(&arguments[0]), a, leaf(&arguments[1]))
                } else {
                    (a, leaf(&arguments[0]), leaf(&arguments[1]))
                };
                Expression::Case { meta: Metadata::default(), branches: vec![crate::formula::Branch { when: condition, then_value: yes }], default: no }
            }
            Coalesce => Expression::Coalesce {
                meta: Metadata::default(),
                arguments: std::iter::once(a)
                    .chain(arguments.iter().map(leaf))
                    .collect(),
            },
            Compare(operator) => Expression::Compare {
                meta: Metadata::default(),
                operator: *operator,
                left: a,
                right: leaf(&arguments[0]),
            },
            Unary(operator) => Expression::Unary {
                meta: Metadata::default(),
                operator: *operator,
                operand: a,
            },
            Boolean(operator) => Expression::Boolean {
                meta: Metadata::default(),
                operator: *operator,
                left: a,
                right: leaf(&arguments[0]),
            },
            NullCheck(negated) => Expression::NullCheck {
                meta: Metadata {
                    negated: Some(*negated),
                    ..Default::default()
                },
                value: a,
            },
            Call { name, .. } => Expression::Call {
                meta: Metadata::default(),
                name: name.clone(),
                arguments: std::iter::once(a)
                    .chain(arguments.iter().map(leaf))
                    .collect(),
            },
        };
        Expr::Node(Box::new(node))
    };
    Ok(Output {
        value: BinaryValue {
            expression: plan(false),
            formula: plan(true),
            source: receiver.value.source,
            returns,
            nullable,
        },
        guards,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    type In = Input<String, String, String, String>;
    type Out = Output<String, String, (), (), String>;
    fn input(name: &str, dtype: &str, source: &str) -> In {
        let guard = |suffix: &str| Guard {
            target: format!("{name}-{suffix}"),
            subtype: dtype.into(),
            preserve_null: false,
        };
        Input {
            value: Operand {
                expression: name.into(),
                formula: name.into(),
                dtype: dtype.into(),
                temporal_type: dtype.into(),
                inference_type: dtype.into(),
                shape: crate::model::MetricShape::Scalar,
                nullable: false,
                source: source.into(),
                source_key: source.into(),
                parameter: false,
                literal: false,
                literal_integral: None,
            },
            guards: Guards {
                yes: vec![guard("yes")],
                no: vec![guard("no")],
            },
            target: Some(name.into()),
            literal_value: Value::Null,
        }
    }
    #[test]
    fn comparison_boolean_and_null_guards_and_source_validation_use_one_body() {
        let mut e = crate::sets::Engine::default();
        for node in json!([
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"boolean","tag":"atom","name":"Bool","primitive":"boolean"},
            {"key":"null","tag":"atom","name":"Null","primitive":"null"}
        ])
        .as_array()
        .unwrap()
        {
            e.insert(serde_json::from_value(node.clone()).unwrap())
                .unwrap();
        }
        let types = crate::temporal::Types(BTreeMap::from([
            ("Number".into(), "number".into()),
            ("Bool".into(), "boolean".into()),
            ("Null".into(), "null".into()),
        ]));
        for (operator, hint) in [(Operator::Equal, "x:is()"), (Operator::NotEqual, "x:is_not()")] {
            let mut null = input("nil", "null", "unit");
            null.value.literal = true;
            null.value.nullable = true;
            let result: Result<Out> = apply(&mut e, &Operation::Compare(operator), input("a", "number", "Item"), vec![null], &types, None);
            assert!(matches!(result, Err(crate::CoreError::Invalid(cause)) if cause.contains(hint)));
            let mut nullable = input("nullable", "number", "Item");
            nullable.value.nullable = true;
            let compared: Out = apply(&mut e, &Operation::Compare(operator), input("a", "number", "Item"), vec![nullable], &types, None).unwrap();
            assert!(compared.value.nullable, "nullable expressions remain comparison operands");
        }
        let literal = || {
            let mut m = input("false", "boolean", "unit");
            m.target = None;
            m.literal_value = json!(false);
            m
        };
        let compared: Out = apply(
            &mut e,
            &Operation::Compare(Operator::Equal),
            input("a", "boolean", "Item"),
            vec![literal()],
            &types,
            None,
        )
        .unwrap();
        assert_eq!(compared.guards.yes[0].target, "a-no");
        assert_eq!(compared.guards.no[0].target, "a-yes");
        let ordered: Out = apply(
            &mut e,
            &Operation::Compare(Operator::Less),
            input("a", "boolean", "Item"),
            vec![literal()],
            &types,
            None,
        )
        .unwrap();
        assert_eq!(ordered.guards.yes.len(), 1);
        assert_eq!(ordered.guards.yes[0].target, "a");
        let and: Out = apply(
            &mut e,
            &Operation::Boolean(Operator::And),
            input("a", "boolean", "Item"),
            vec![input("b", "boolean", "Item")],
            &types,
            None,
        )
        .unwrap();
        assert_eq!(
            and.guards
                .yes
                .iter()
                .map(|g| g.target.as_str())
                .collect::<Vec<_>>(),
            vec!["a-yes", "b-yes"]
        );
        assert!(and.guards.no.is_empty());
        let or: Out = apply(
            &mut e,
            &Operation::Boolean(Operator::Or),
            input("a", "boolean", "Item"),
            vec![input("b", "boolean", "Item")],
            &types,
            None,
        )
        .unwrap();
        assert!(or.guards.yes.is_empty());
        assert_eq!(or.guards.no.len(), 2);
        let not: Out = apply(
            &mut e,
            &Operation::Unary(Operator::Not),
            input("a", "boolean", "Item"),
            vec![],
            &types,
            None,
        )
        .unwrap();
        assert_eq!(not.guards.yes[0].target, "a-no");
        assert_eq!(not.guards.no[0].target, "a-yes");
        let check: Out = apply(
            &mut e,
            &Operation::NullCheck(false),
            input("a", "boolean", "Item"),
            vec![],
            &types,
            None,
        )
        .unwrap();
        assert!(check.guards.yes.is_empty());
        assert_eq!(check.guards.no[0].target, "a");
        assert!(!check.value.nullable);
        let mismatch: Result<Out> = apply(
            &mut e,
            &Operation::Compare(Operator::Equal),
            input("a", "number", "Item"),
            vec![input("b", "number", "Other")],
            &types,
            None,
        );
        assert!(
            matches!(mismatch,Err(crate::CoreError::Invalid(cause)) if cause=="metric source mismatch: Other vs Item")
        );
    }
}

//! The scalar operation body shared by native declaration adapters and saved
//! cells. Leaves, sources and guard targets belong to the calling adapter.
use super::{BinaryValue, Expr, Operand, SourceKey, Type};
use crate::formula::{Expression, Metadata, Operator};
use crate::{storage::cell_operation::Method as Verb, temporal::Builtins};
use serde_json::Value;
type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone)]
pub(crate) enum Operation {
    Date(super::dates::Operation),
    Coalesce,
    Choose,
    Compare(Operator),
    Unary(Operator),
    Boolean(Operator),
    NullCheck(bool),
    Call(ScalarFunction),
}
#[derive(Clone, Copy)]
pub(crate) enum ScalarFunction {
    Round,
    Lower,
    Upper,
    Trim,
    Floor,
    Ceil,
    Abs,
    Substring,
    RegexpLike,
    SplitPart,
    Contains,
    CastString,
    ToVarchar,
    ToNumber,
    Year,
    CastNumber,
    CastBoolean,
}
impl ScalarFunction {
    fn signature(self) -> (&'static str, &'static str, usize, usize) {
        match self {
            Self::Round => ("round", "Number", 1, 2),
            Self::Lower => ("lower", "String", 1, 1),
            Self::Upper => ("upper", "String", 1, 1),
            Self::Trim => ("trim", "String", 1, 1),
            Self::Floor => ("floor", "Number", 1, 1),
            Self::Ceil => ("ceil", "Number", 1, 1),
            Self::Abs => ("abs", "Number", 1, 1),
            Self::Substring => ("substring", "String", 2, 3),
            Self::RegexpLike => ("regexp_like", "Bool", 2, 3),
            Self::SplitPart => ("split_part", "String", 3, 3),
            Self::Contains => ("contains", "Bool", 2, 2),
            Self::CastString => ("cast_string", "String", 1, 1),
            Self::ToVarchar => ("to_varchar", "String", 1, 2),
            Self::ToNumber => ("to_number", "Number", 1, 2),
            Self::Year => ("year", "Number", 1, 1),
            Self::CastNumber => ("cast_number", "Number", 1, 1),
            Self::CastBoolean => ("cast_boolean", "Bool", 1, 1),
        }
    }
}

pub(crate) struct Method {
    pub operation: Operation,
    pub default_zero: bool,
}
/// The existing public method dispatch, shared by both input adapters.
pub(crate) fn method(method: Verb, kind: &str, argument_count: usize) -> Option<Method> {
    use Operation::*;
    use Operator as O;
    let operation = match method {
        Verb::Coalesce => Coalesce,
        Verb::Choose => Choose,
        Verb::Eq => Compare(O::Equal),
        Verb::Ne => Compare(O::NotEqual),
        Verb::Lt => Compare(O::Less),
        Verb::Lte => Compare(O::LessEqual),
        Verb::Gt => Compare(O::Greater),
        Verb::Gte => Compare(O::GreaterEqual),
        Verb::And => Boolean(O::And),
        Verb::Or => Boolean(O::Or),
        Verb::Not => Unary(O::Not),
        method => Call(match method {
            Verb::Round => ScalarFunction::Round,
            Verb::Lower => ScalarFunction::Lower,
            Verb::Upper => ScalarFunction::Upper,
            Verb::Floor => ScalarFunction::Floor,
            Verb::Ceil => ScalarFunction::Ceil,
            Verb::Abs => ScalarFunction::Abs,
            Verb::Substring => ScalarFunction::Substring,
            Verb::RegexpLike => ScalarFunction::RegexpLike,
            Verb::SplitPart => ScalarFunction::SplitPart,
            Verb::Contains if kind == "string" => ScalarFunction::Contains,
            Verb::Strip => ScalarFunction::Trim,
            Verb::ToString if argument_count == 0 => ScalarFunction::CastString,
            Verb::ToString => ScalarFunction::ToVarchar,
            Verb::ToNumber => match kind {
                "string" => ScalarFunction::ToNumber,
                "year" => ScalarFunction::Year,
                _ => ScalarFunction::CastNumber,
            },
            Verb::ToBoolean => ScalarFunction::CastBoolean,
            _ => return None,
        }),
    };
    Some(Method {
        operation,
        default_zero: method == Verb::Round,
    })
}
#[derive(Clone)]
pub(crate) struct Guard<G> {
    pub target: G,
    pub subtype: Type,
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
    operation: &Operation,
    receiver: &Type,
    _position: usize,
    previous: Option<&Type>,
    types: &crate::temporal::Types,
) -> Result<Option<Type>> {
    Ok(match operation {
        Operation::Date(_) => None,
        Operation::Choose => {
            let dtype = previous;
            match dtype {
                Some(dtype) if dtype.storage_kind()? != "null" => Some(dtype.clone()),
                _ => None,
            }
        }
        Operation::Coalesce if receiver.storage_kind()? == "null" => None,
        Operation::Coalesce | Operation::Compare(_) => Some(receiver.clone()),
        Operation::Boolean(_) => Some(types.require("Bool")?.clone()),
        _ => None,
    })
}
pub(crate) struct Public {
    pub method: Verb,
    pub precision: Option<f64>,
}
pub(crate) struct Output<I, S, P, F, G> {
    pub value: BinaryValue<I, S, P, F>,
    pub guards: Guards<G>,
}
fn kind<I, S, K, G>(
    m: &Input<I, S, K, G>,
    accepted: &str,
    name: &str,
) -> Result<()> {
    crate::metrics::require_scalar(m.value.shape, name)?;
    let actual = m.value.dtype.storage_kind()?;
    crate::metrics::require_kind(&actual, &[accepted], &actual, name)
}
pub(crate) fn apply<I: Clone, S: Clone, P, F, K: SourceKey, G: Clone>(
    operation: &Operation,
    receiver: Input<I, S, K, G>,
    arguments: Vec<Input<I, S, K, G>>,
    types: &crate::temporal::Types,
    public: Option<Public>,
) -> Result<Output<I, S, P, F, G>> {
    use Operation::*;
    let name = match operation {
        Date(_) => "temporal method",
        Coalesce => "coalesce",
        Choose => "choose",
        Compare(_) => "compare",
        Unary(_) => "unary",
        Boolean(_) => "boolean",
        NullCheck(_) => "null_check",
        Call(_) => "call",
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
    let mut compare_date = (false, false);
    let date_plan = if let Date(op)=operation {Some(super::dates::plan(op,&receiver,&arguments,types)?)}else{None};
    match operation {
        Date(_) => { returns=date_plan.as_ref().unwrap().returns.clone(); }
        Choose => {
            if arguments.len() != 2 {
                return Err(format!("{name} expects two arguments").into());
            }
            let (condition, yes, no) = (&receiver, &arguments[0], &arguments[1]);
            crate::metrics::require_scalar(condition.value.shape, name)?;
            let condition_kind = condition.value.dtype.storage_kind()?;
            crate::metrics::require_kind(&condition_kind, &["boolean", "null"], &condition_kind, name)?;
            for branch in [yes, no] { crate::metrics::require_scalar(branch.value.shape, name)?; }
            let yes_kind = yes.value.dtype.storage_kind()?;
            let no_kind = no.value.dtype.storage_kind()?;
            crate::metrics::require_compatible(&yes_kind, &no_kind, &yes_kind, &no_kind, name)?;
            returns = yes.value.dtype.clone();
            nullable = yes.value.nullable || no.value.nullable;
        }
        Coalesce => {
            for argument in &arguments {
                crate::metrics::require_scalar(argument.value.shape, name)?;
                let a = receiver.value.dtype.storage_kind()?;
                let b = argument.value.dtype.storage_kind()?;
                crate::metrics::require_compatible(
                    &a,
                    &b,
                    &a,
                    &b,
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
            let a_kind = receiver.value.dtype.storage_kind()?;
            let b_kind = b.value.dtype.storage_kind()?;
            crate::metrics::require_compatible(
                &a_kind,
                &b_kind,
                &a_kind,
                &b_kind,
                operator.as_str(),
            )?;
            if matches!(a_kind.as_str(), "datetime" | "date") && matches!(b_kind.as_str(), "datetime" | "date") {
                let day = types.require("Day")?;
                let left_date = receiver.value.dtype.subtype(day)?;
                let right_date = b.value.dtype.subtype(day)?;
                compare_date = (left_date && !right_date, right_date && !left_date);
            }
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
                let carrier = types.require(if b.literal_value.is_string() {
                    "String"
                } else if b.literal_value.is_boolean() {
                    "Bool"
                } else {
                    "Number"
                })?;
                let exact = carrier.literal(&b.literal_value)?;
                if !receiver.value.dtype.disjoint(&exact)? {
                    if let Some(target) = &receiver.target {
                        guards.yes.push(Guard {
                            target: target.clone(),
                            subtype: exact,
                            preserve_null: false,
                        });
                    }
                }
            }
            returns = types.require("Bool")?.clone();
        }
        Unary(operator) => match operator {
            Operator::Subtract => {
                kind( &receiver, "number", "unary -")?;
                returns = if crate::temporal::is_temporal( &receiver.value.temporal_type, types)?
                {
                    receiver.value.temporal_type.clone()
                } else {
                    types.require("Number")?.clone()
                };
            }
            Operator::Not => {
                kind( &receiver, "boolean", "not")?;
                returns = types.require("Bool")?.clone();
                guards = receiver.guards.clone();
                std::mem::swap(&mut guards.yes, &mut guards.no);
            }
            _ => return Err("invalid unary operator".into()),
        },
        Boolean(operator) => {
            kind( &receiver, "boolean", name)?;
            let b = arguments.first().ok_or("missing boolean operand")?;
            kind( b, "boolean", name)?;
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
            returns = types.require("Bool")?.clone();
        }
        NullCheck(negated) => {
            returns = types.require("Bool")?.clone();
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
        Call(function) => {
            let (name, result, min, max) = function.signature();
            if !(min..=max).contains(&(arguments.len() + 1)) {
                return Err(format!(
                    "invalid argument count for {name}: got {}, expected {min}..={max}",
                    arguments.len() + 1
                ).into());
            }
            returns = types.require(result)?.clone();
        }
    }
    if let Some(public) = public {
        if crate::semantics::integer_operation(public.method, public.precision) {
            returns = types.require("Integer")?.clone();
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
            Choose => {
                let (condition, yes, no) = (a, leaf(&arguments[0]), leaf(&arguments[1]));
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
                left: a.instant(compare_date.0),
                right: leaf(&arguments[0]).instant(compare_date.1),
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
            Call(function) => Expression::Call {
                meta: Metadata::default(),
                name: function.signature().0.into(),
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
    type In = Input<String, String, String, String>;
    type Out = Output<String, String, (), (), String>;
    fn input(name: &str, dtype: &str, source: &str) -> In {
        use crate::semantic_plan::identity::BuiltinKind::*;
        let dtype = Type::builtin(match dtype { "null" => Null, "boolean" => Bool, "number" => Number, _ => unreachable!() });
        let guard = |suffix: &str| Guard {
            target: format!("{name}-{suffix}"),
            subtype: dtype.clone(),
            preserve_null: false,
        };
        Input {
            value: Operand {
                expression: name.into(),
                formula: name.into(),
                dtype: dtype.clone(),
                temporal_type: dtype.clone(),
                inference_type: dtype.clone(),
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
        use crate::semantic_plan::identity::BuiltinKind::*;
        let types = [Number, Bool, Null].into_iter().map(|kind| (kind.name().into(), Type::builtin(kind))).collect();
        for (operator, hint) in [(Operator::Equal, "x:is()"), (Operator::NotEqual, "x:is_not()")] {
            let mut null = input("nil", "null", "unit");
            null.value.literal = true;
            null.value.nullable = true;
            let result: Result<Out> = apply(&Operation::Compare(operator), input("a", "number", "Item"), vec![null], &types, None);
            assert!(matches!(result, Err(crate::CoreError::Invalid(cause)) if cause.contains(hint)));
            let mut nullable = input("nullable", "number", "Item");
            nullable.value.nullable = true;
            let compared: Out = apply(&Operation::Compare(operator), input("a", "number", "Item"), vec![nullable], &types, None).unwrap();
            assert!(compared.value.nullable, "nullable expressions remain comparison operands");
        }
        let literal = || {
            let mut m = input("false", "boolean", "unit");
            m.target = None;
            m.literal_value = json!(false);
            m
        };
        let compared: Out = apply(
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

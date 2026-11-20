//! Literal membership and symbolic membership formulas.
use crate::{
    semantic_plan::{identity::BuiltinKind, Type},
    sets::Node,
    storage::cell_operation::Datum,
    temporal::{Builtins, Types},
};
use serde_json::Value;

pub(crate) fn contains(
    target: &Type,
    value: &Datum,
    types: &Types,
) -> Result<bool, crate::CoreError> {
    if matches!(value, Datum::Null) {
        return target.disjoint(types.require("Null")?).map(|v| !v);
    }
    match target.set_node() {
        Some(Node::Product {
            fields,
            left,
            right,
        }) => {
            if !fields.is_empty() {
                let Datum::Record(values) = value else {
                    return Ok(false);
                };
                if values
                    .keys()
                    .any(|name| !fields.iter().any(|f| &f.name == name))
                {
                    return Ok(false);
                }
                for field in fields {
                    if !contains(
                        &field.dtype,
                        values.get(&field.name).unwrap_or(&Datum::Null),
                        types,
                    )? {
                        return Ok(false);
                    }
                }
                Ok(true)
            } else {
                let Datum::List(values) = value else {
                    return Ok(false);
                };
                let [left_value, right_value] = values.as_slice() else {
                    return Ok(false);
                };
                Ok(contains(left, left_value, types)? && contains(right, right_value, types)?)
            }
        }
        Some(Node::Union { parts }) => {
            for part in parts {
                if contains(part, value, types)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Some(Node::Intersection { parts }) => {
            for part in parts {
                if !contains(part, value, types)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Some(Node::Negate { parent }) => contains(parent, value, types).map(|v| !v),
        _ => {
            let name = match value {
                Datum::String(_) => "String",
                Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_) => "Number",
                Datum::Boolean(_) => "Bool",
                _ => return Ok(false),
            };
            types.require(name)?.datum_literal(value)?.subtype(target)
        }
    }
}
pub(crate) fn accepts(
    target: &Type,
    value: &Datum,
    types: &Types,
) -> Result<bool, crate::CoreError> {
    if let Some(Node::Union { parts }) = target.set_node() {
        for part in parts {
            if accepts(part, value, types)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if let Some(Node::Intersection { parts }) = target.set_node() {
        for part in parts {
            if !accepts(part, value, types)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if let Some(singleton) = target.singleton() {
        return Ok(*value == Datum::from(singleton));
    }
    if let Some(accepted) = crate::temporal::accepts_literal(target, value, types)? {
        return Ok(accepted);
    }
    contains(target, value, types)
}

/// Validate the explicit representation and return the canonical singleton.
/// The declared result type of a constant can be wider than this singleton.
pub(crate) fn typed_literal(
    declared: &Type,
    value: &Datum,
    types: &Types,
) -> Result<(Type, Datum), crate::CoreError> {
    let carrier = declared.carrier();
    let carrier = match carrier.set_node() {
        Some(Node::Literal { primitive, .. }) => primitive,
        _ => carrier,
    };
    if !matches!(carrier, Type::Base(_)) {
        return Err("value expects one scalar carrier".into());
    }
    let name = declared
        .base_name()
        .or_else(|| carrier.base_name())
        .unwrap_or("type");
    let invalid = || {
        crate::CoreError::Semantic(crate::error::SemanticError::new(
            crate::error::SemanticErrorKind::InvalidLiteral,
            format!("invalid literal for {name}: {}", Value::from(value.clone())),
        ))
    };
    let value = if *carrier == Type::builtin(BuiltinKind::Time) {
        let stamp = value
            .as_str()
            .and_then(crate::temporal::normalize_timestamp)
            .ok_or_else(invalid)?;
        Datum::String(stamp)
    } else {
        value.clone()
    };
    if !accepts(declared, &value, types)? {
        return Err(invalid());
    }
    let exact = if matches!(value, Datum::Null) {
        types.require("Null")?.clone()
    } else {
        carrier.datum_literal(&value)?
    };
    Ok((exact, value))
}
/// A logical check is total; these decisions describe owned operations.
#[derive(Clone, Debug)]
pub(crate) enum Check {
    Constant(bool),
    Null { negated: bool },
    Equal(Value),
    EqualInstant { value: Value, input_date: bool },
    Not(Box<Check>),
    Union(Vec<Check>),
    Intersection(Vec<Check>),
    Integer,
    Modulo(f64),
    UtcAlignment(Option<String>),
    Lookup(Type),
}
pub(crate) fn symbolic(
    dtype: &Type,
    target: &Type,
    types: &Types,
    population: bool,
) -> Result<Check, crate::CoreError> {
    if population {
        return Ok(Check::Lookup(target.clone()));
    }
    let null = types.require("Null")?;
    if target.subtype(null)? && null.subtype(target)? {
        return Ok(Check::Null { negated: false });
    }
    if target.tag() == "any" {
        return Ok(Check::Constant(true));
    }
    if target.tag() == "empty" {
        return Ok(Check::Constant(false));
    }
    let clean = dtype.without_null(null)?;
    if !population {
        // Full types first: a nullable target accepts a null candidate.
        if dtype.subtype(target)? {
            return Ok(Check::Constant(true));
        }
        if clean.subtype(target)? {
            return Ok(Check::Null { negated: true });
        }
        if dtype.disjoint(target)? {
            return Ok(Check::Constant(false));
        }
        match target.set_node() {
            Some(Node::Literal { primitive, value }) => {
                return Ok(if *primitive == Type::builtin(BuiltinKind::Time) {
                    Check::EqualInstant {
                        value: value.clone(),
                        input_date: clean.subtype(types.require("Day")?)?,
                    }
                } else {
                    Check::Equal(value.clone())
                })
            }
            Some(node @ (Node::Union { parts } | Node::Intersection { parts })) => {
                let parts = parts
                    .iter()
                    .map(|part| symbolic(dtype, part, types, false))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(if matches!(node, Node::Union { .. }) {
                    Check::Union(parts)
                } else {
                    Check::Intersection(parts)
                });
            }
            Some(Node::Negate { parent }) => {
                return Ok(Check::Not(Box::new(symbolic(dtype, parent, types, false)?)))
            }
            _ => {}
        }
    }
    if !population
        && target == types.require("Integer")?
        && clean.subtype(types.require("Number")?)?
    {
        return Ok(Check::Integer);
    }
    if !population {
        if let (Some(target_time), Some(input_time)) = (
            crate::temporal::info(target, types)?,
            crate::temporal::info(dtype, types)?,
        ) {
            if target_time.kind == input_time.kind {
                if let (crate::temporal::Kind::Instant, Some(unit)) =
                    (target_time.kind, target_time.unit)
                {
                    let round = crate::temporal::method(dtype, unit.method(), types)?
                        .ok_or("missing temporal membership rounding")?;
                    return Ok(Check::UtcAlignment(round.call));
                } else if let Some(step) = target_time.step {
                    return Ok(Check::Modulo(step));
                }
            }
        }
    }
    Ok(Check::Lookup(target.clone()))
}

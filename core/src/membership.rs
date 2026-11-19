//! Literal membership and symbolic membership formulas.
use crate::{semantic_plan::{identity::{BaseIdentity, BuiltinKind}, Type}, sets::TypeWire, temporal::{Builtins, Types}};
use serde_json::{json, Value};

pub(crate) fn literal(
    wire: &TypeWire,
    value: &Value,
    primitive: &str,
) -> Result<String, crate::CoreError> {
    wire.dtype(primitive)?.literal(value)?.wire_key()
}
pub(crate) fn contains(
    target: &Type,
    value: &Value,
    types: &Types,
) -> Result<bool, crate::CoreError> {
    if value.is_null() {
        return target
            .disjoint(types.require("Null")?)
            .map(|v| !v);
    }
    if let Some(fact) = value.get("$typeql_fact") {
        let declared = TypeWire::default().dtype(fact["type"].as_str().ok_or("fact has no type")?)?;
        return fact_identity(&declared, &fact["value"], fact["annotated"] == true, types)?.subtype(target);
    }
    let node = target.node();
    match node.tag.as_str() {
        "product" => {
            if !node.fields.is_empty() {
                let Some(values) = value.as_object() else {
                    return Ok(false);
                };
                if values
                    .keys()
                    .any(|name| !node.fields.iter().any(|f| &f.name == name))
                {
                    return Ok(false);
                }
                for field in &node.fields {
                    if !contains(&field.dtype, &value[&field.name], types)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            } else {
                let Some(values) = value.as_array().filter(|v| v.len() == 2) else {
                    return Ok(false);
                };
                Ok(contains(&node.left, &values[0], types)?
                    && contains(&node.right, &values[1], types)?)
            }
        }
        "union" => {
            for part in &node.parts {
                if contains(part, value, types)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        "intersection" => {
            for part in &node.parts {
                if !contains(part, value, types)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        "not" => contains(&node.parent, value, types).map(|v| !v),
        _ => {
            let name = match value {
                Value::String(_) => "String",
                Value::Number(_) => "Number",
                Value::Bool(_) => "Bool",
                _ => return Ok(false),
            };
            types.require(name)?.literal(value)?.subtype(target)
        }
    }
}
pub(crate) fn accepts(
    target: &Type,
    value: &Value,
    types: &Types,
) -> Result<bool, crate::CoreError> {
    let node = target.node();
    if node.tag == "union" {
        for part in &node.parts {
            if accepts(part, value, types)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if node.tag == "intersection" {
        for part in &node.parts {
            if !accepts(part, value, types)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if !node.singleton.is_null() {
        return Ok(value == &node.singleton
            || value["$typeql_fact"]["type"].as_str().map(|key| TypeWire::default().dtype(key)).transpose()?.as_ref() == Some(types.require("Unit")?));
    }
    if let Some(accepted)=crate::temporal::accepts_literal(target,value,types)? {return Ok(accepted);}
    contains(target, value, types)
}

/// A decoded fact carries its nominal identity. A literal annotation still
/// requires proof that the supplied representation belongs to its type.
pub(crate) fn fact_identity(
    declared: &Type, value: &Value, annotated: bool, types: &Types,
) -> Result<Type, crate::CoreError> {
    let carrier = declared.carrier();
    if !annotated && matches!(carrier, Type::Base(BaseIdentity::Declared(_))) {
        return carrier.literal(value);
    }
    Ok(typed_literal(declared, value, types)?.0)
}

/// Validate the explicit representation and return the canonical singleton.
/// The declared result type of a constant can be wider than this singleton.
pub(crate) fn typed_literal(
    declared: &Type, value: &Value, types: &Types,
) -> Result<(Type, Value), crate::CoreError> {
    let carrier = declared.carrier();
    let carrier = if carrier.tag() == "literal" { carrier.node().primitive.clone() } else { carrier.clone() };
    if carrier.tag() != "atom" {
        return Err("value expects one scalar carrier".into());
    }
    let declared_node = declared.node();
    let carrier_node = carrier.node();
    let name = if declared_node.name.is_empty() { &carrier_node.name } else { &declared_node.name };
    let invalid = || crate::CoreError::Invalid(format!("invalid literal for {name}: {value}"));
    let value = if carrier == Type::builtin(BuiltinKind::Time) {
        let stamp = value.as_str().and_then(crate::temporal::normalize_timestamp).ok_or_else(invalid)?;
        Value::String(stamp)
    } else {
        value.clone()
    };
    if !accepts(declared, &value, types)? {
        return Err(invalid());
    }
    let exact = if value.is_null() {
        types.require("Null")?.clone()
    } else {
        carrier.literal(&value)?
    };
    Ok((exact, value))
}
/// A logical check is total; these decisions describe owned operations.
#[derive(Clone, Debug)]
pub(crate) enum Check {
    Constant(bool), Null { negated: bool }, Equal(Value),
    EqualInstant { value: Value, input_date: bool }, Not(Box<Check>),
    Union(Vec<Check>), Intersection(Vec<Check>), Integer, Modulo(f64),
    UtcAlignment(Option<String>), Lookup(Type),
}
pub(crate) fn symbolic(dtype:&Type,target:&Type,types:&Types,population:bool)->Result<Check,crate::CoreError> {
    if population {return Ok(Check::Lookup(target.clone()));}
    let null=types.require("Null")?;
    if target.subtype(null)? && null.subtype(target)? {return Ok(Check::Null{negated:false});}
    if target.tag()=="any" {return Ok(Check::Constant(true));}
    if target.tag()=="empty" {return Ok(Check::Constant(false));}
    let clean=dtype.without_null(null)?;
    let node=target.node();
    if !population {
        // Full types first: a nullable target accepts a null candidate.
        if dtype.subtype(target)? {return Ok(Check::Constant(true));}
        if clean.subtype(target)? {return Ok(Check::Null{negated:true});}
        if dtype.disjoint(target)? {return Ok(Check::Constant(false));}
        if node.tag == "literal" {
            return Ok(if node.primitive == Type::builtin(BuiltinKind::Time) {
                Check::EqualInstant { value: node.value.clone(), input_date: clean.subtype(types.require("Day")?)? }
            } else {
                Check::Equal(node.value.clone())
            });
        }
        if node.tag=="union" || node.tag=="intersection" {
            let parts=node.parts.iter().map(|part|symbolic(dtype,part,types,false)).collect::<Result<Vec<_>,_>>()?;
            return Ok(if node.tag=="union" {Check::Union(parts)}else{Check::Intersection(parts)});
        }
        if node.tag=="not" {return Ok(Check::Not(Box::new(symbolic(dtype,&node.parent,types,false)?)));}
    }
    if !population && target==types.require("Integer")? && clean.subtype(types.require("Number")?)? {return Ok(Check::Integer);}
    if !population {
        if let (Some(target_time),Some(input_time))=(crate::temporal::info(target,types)?,crate::temporal::info(dtype,types)?) {
            if target_time.kind==input_time.kind {
                if target_time.kind=="instant" && !target_time.unit.is_empty() {
                    let round=crate::temporal::method(dtype,&format!("to_{}",target_time.unit),types)?.ok_or("missing temporal membership rounding")?;
                    return Ok(Check::UtcAlignment(round.call));
                } else if let Some(step)=target_time.step {return Ok(Check::Modulo(step));}
            }
        }
    }
    Ok(Check::Lookup(target.clone()))
}

pub(crate) fn analyze(wire: &TypeWire, request: &Value) -> Result<Value, crate::CoreError> {
    let target = wire.dtype(request["left"].as_str().unwrap_or("0"))?;
    let value = &request["value"];
    let types = crate::temporal::decode_builtins(wire, request)?;
    match request["method"].as_str().unwrap_or("") {
        "contains_literal" => Ok(json!(contains(&target, value, &types)?)),
        "accepts_literal" => Ok(json!(accepts(&target, value, &types)?)),
        method => Err(format!("unknown membership operation {method}").into()),
    }
}

//! Literal membership and symbolic membership formulas.
use crate::sets::{Engine, Node};
use serde_json::{json, Value};

fn builtin<'a>(request: &'a Value, name: &str) -> Result<&'a str, crate::CoreError> {
    request["builtins"][name]
        .as_str()
        .ok_or_else(|| crate::CoreError::Invalid(format!("missing membership carrier {name}")))
}
pub(crate) fn literal(
    engine: &mut Engine,
    value: &Value,
    primitive: &str,
) -> Result<String, crate::CoreError> {
    if value["nonfinite"] == true {
        return Err("literal values must be finite".into());
    }
    let kind = match value {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Null => "nil",
        _ => return Err("unsupported fact literal".into()),
    };
    let mut node = Node::syntax(
        format!(
            "{primitive}:{kind}:{}",
            if let Some(v) = value.as_str() {
                v.to_owned()
            } else {
                canonical_literal(value)
            }
        ),
        "literal",
    );
    node.value = value.clone();
    node.primitive = primitive.into();
    node.base_union = true;
    engine.insert(node)
}
fn canonical_literal(value: &Value) -> String {
    if value.as_i64().is_some() || value.as_u64().is_some() {
        return value.to_string();
    }
    if let Some(v) = value.as_f64() {
        if v == 0. {
            return "0".into();
        }
        if v.fract() == 0. && v >= i64::MIN as f64 && v < i64::MAX as f64 {
            return format!("{}", v as i64);
        }
    }
    value.to_string()
}
fn contains(
    engine: &mut Engine,
    target: &str,
    value: &Value,
    request: &Value,
) -> Result<bool, crate::CoreError> {
    if value.is_null() {
        return engine
            .disjoint(target, builtin(request, "Null")?)
            .map(|v| !v);
    }
    if let Some(fact) = value.get("$typeql_fact") {
        let primitive = engine.carrier(fact["type"].as_str().ok_or("fact has no type")?)?;
        let lit = literal(engine, &fact["value"], &primitive)?;
        return engine.subtype(&lit, target);
    }
    let node = engine.node(target)?;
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
                    if !contains(engine, &field.dtype, &value[&field.name], request)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            } else {
                let Some(values) = value.as_array().filter(|v| v.len() == 2) else {
                    return Ok(false);
                };
                Ok(contains(engine, &node.left, &values[0], request)?
                    && contains(engine, &node.right, &values[1], request)?)
            }
        }
        "union" => {
            for part in &node.parts {
                if contains(engine, part, value, request)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        "intersection" => {
            for part in &node.parts {
                if !contains(engine, part, value, request)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        "not" => contains(engine, &node.parent, value, request).map(|v| !v),
        _ => {
            let name = match value {
                Value::String(_) => "String",
                Value::Number(_) => "Number",
                Value::Bool(_) => "Bool",
                _ => return Ok(false),
            };
            let lit = literal(engine, value, builtin(request, name)?)?;
            engine.subtype(&lit, target)
        }
    }
}
fn accepts(
    engine: &mut Engine,
    target: &str,
    value: &Value,
    request: &Value,
) -> Result<bool, crate::CoreError> {
    let node = engine.node(target)?;
    if node.tag == "union" {
        for part in &node.parts {
            if accepts(engine, part, value, request)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if node.tag == "intersection" {
        for part in &node.parts {
            if !accepts(engine, part, value, request)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if !node.singleton.is_null() {
        return Ok(value == &node.singleton
            || value["$typeql_fact"]["type"].as_str() == Some(builtin(request, "Unit")?));
    }
    let mut temporal = request.clone();
    temporal["method"] = json!("temporal_accepts");
    temporal["left"] = json!(target);
    let accepted = crate::temporal::analyze(engine, &temporal)?;
    if let Some(value) = accepted.as_bool() {
        return Ok(value);
    }
    contains(engine, target, value, request)
}
fn symbolic(
    engine: &mut Engine,
    dtype: &str,
    target: &str,
    request: &Value,
    view: bool,
) -> Result<Value, crate::CoreError> {
    let view = view
        || request["view_keys"]
            .as_array()
            .is_some_and(|v| v.iter().any(|v| v == target));
    let null = builtin(request, "Null")?;
    if engine.subtype(target, null)? && engine.subtype(null, target)? {
        return Ok(json!({"action":"is_null"}));
    }
    if target == "1" {
        return Ok(json!({"action":"literal","value":true}));
    }
    if target == "0" {
        return Ok(json!({"action":"literal","value":false}));
    }
    let not = engine.negate(null)?;
    let clean = engine.combine("intersection", dtype, &not)?;
    let node = engine.node(target)?;
    if !view {
        if engine.subtype(&clean, target)? {
            return Ok(json!({"action":"is_not_null"}));
        }
        if engine.disjoint(dtype, target)? {
            return Ok(json!({"action":"literal","value":false}));
        }
        if node.tag == "literal" {
            return Ok(json!({"action":"equal","value":node.value}));
        }
        if node.tag == "union" || node.tag == "intersection" {
            let mut parts = Vec::new();
            for part in &node.parts {
                parts.push(symbolic(engine, dtype, part, request, false)?);
            }
            return Ok(json!({"action":node.tag,"parts":parts}));
        }
        if node.tag == "not" {
            return Ok(
                json!({"action":"not","part":symbolic(engine,dtype,&node.parent,request,false)?}),
            );
        }
    }
    if target == builtin(request, "Integer")?
        && engine.subtype(&clean, builtin(request, "Number")?)?
    {
        return Ok(json!({"action":"integer"}));
    }
    let mut temporal = request.clone();
    temporal["method"] = json!("temporal_info");
    temporal["left"] = json!(target);
    let target_time = crate::temporal::analyze(engine, &temporal)?;
    temporal["left"] = json!(dtype);
    let input_time = crate::temporal::analyze(engine, &temporal)?;
    if !target_time.is_null() && !input_time.is_null() && target_time["kind"] == input_time["kind"]
    {
        if target_time["kind"] == "instant" {
            if let Some(unit) = target_time["unit"].as_str() {
                temporal["method"] = json!("temporal_method");
                temporal["name"] = json!(format!("to_{unit}"));
                return Ok(
                    json!({"action":"utc_alignment","round":crate::temporal::analyze(engine,&temporal)?}),
                );
            }
        } else if let Some(step) = target_time["step"].as_f64() {
            return Ok(json!({"action":"mod","step":step}));
        }
    }
    Ok(json!({"action":"lookup","target":target}))
}
pub(crate) fn analyze(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let target = request["left"].as_str().unwrap_or("0");
    let value = &request["value"];
    match request["method"].as_str().unwrap_or("") {
        "contains_literal" => Ok(json!(contains(engine, target, value, request)?)),
        "accepts_literal" => Ok(json!(accepts(engine, target, value, request)?)),
        "membership" => symbolic(
            engine,
            request["right"].as_str().unwrap_or("0"),
            target,
            request,
            request["view"] == true,
        ),
        method => Err(format!("unknown membership operation {method}").into()),
    }
}

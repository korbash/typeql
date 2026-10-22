//! Validation and lookup of declared finite relations and catalogs.
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}
fn stable(v: &Value) -> String {
    if v.as_i64().is_some() || v.as_u64().is_some() {
        return v.to_string();
    }
    if let Some(number) = v.as_f64() {
        if number.fract() == 0. && number >= i64::MIN as f64 && number < i64::MAX as f64 {
            return (number as i64).to_string();
        }
    }
    match v {
        Value::Array(values) => format!(
            "[{}]",
            values.iter().map(stable).collect::<Vec<_>>().join(",")
        ),
        _ => v.to_string(),
    }
}
pub fn evaluate(r: &Value) -> Result<Value, crate::CoreError> {
    if let Some(method) = r["method"]
        .as_str()
        .and_then(|m| m.strip_prefix("catalog_"))
    {
        let id = r["plan"].as_u64().ok_or("missing catalogue plan")?;
        let plan = crate::context::with(|c| c.catalog.borrow().plans.get(&id))?
            .ok_or("unknown catalogue plan")?;
        let rows = json!(plan.rows);
        let fields = plan
            .schema
            .iter()
            .map(|f| json!({"name":f.name}))
            .collect::<Vec<_>>();
        let request = json!({"method":method,"rows":rows,"fields":fields,"key":[r["key"]],"field":r["field"],
            "value":r["value"],"from":r["from"],"to":r["to"]});
        if method == "value"
            && !plan.rows.iter().any(|row| {
                r["key"].as_str().is_some_and(|key| {
                    stable(row.get(key).unwrap_or(&Value::Null)) == stable(&r["value"])
                })
            })
        {
            return Err(format!("unknown catalogue value {}", text(&r["value"])).into());
        }
        return evaluate(&request);
    }
    let method = r["method"].as_str().unwrap_or("");
    if method == "enumeration" {
        return enumeration(r);
    }
    let rows = r["rows"]
        .as_array()
        .ok_or("finite relation rows must be an array")?;
    let name = r["name"].as_str().unwrap_or("relation");
    let fields = r["fields"]
        .as_array()
        .ok_or("missing finite relation fields")?;
    let names: BTreeSet<_> = fields.iter().filter_map(|v| v["name"].as_str()).collect();
    let keys: Vec<_> = r["key"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if method == "validate" {
        for key in &keys {
            if !names.contains(key) {
                return Err(format!("finite relation key references absent field {key}").into());
            }
        }
        let mut unique: HashMap<_, HashSet<String>> = fields
            .iter()
            .filter(|v| v["unique"] == true)
            .map(|v| (v["name"].as_str().unwrap(), HashSet::new()))
            .collect();
        let mut seen_keys = HashSet::new();
        let mut validated = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let row = row.as_object().ok_or_else(|| {
                crate::CoreError::Invalid(format!("finite relation row #{} must be a table", i + 1))
            })?;
            for key in row.keys() {
                if !names.contains(key.as_str()) {
                    return Err(
                        format!("finite relation row #{} has unknown field {key}", i + 1).into(),
                    );
                }
            }
            for field in fields {
                let field_name = field["name"].as_str().unwrap();
                let value = row.get(field_name).unwrap_or(&Value::Null);
                if value.is_null() && field["nullable"] != true {
                    return Err(format!(
                        "finite relation row #{} omits total relation {field_name}",
                        i + 1
                    )
                    .into());
                }
                if !value.is_null() {
                    let kind = match value {
                        Value::String(_) => "string",
                        Value::Number(_) => "number",
                        Value::Bool(_) => "boolean",
                        _ => return Err("unsupported fact literal".into()),
                    };
                    if field["kind"] != "any" && field["kind"] != kind {
                        return Err(format!(
                            "finite relation row #{}.{field_name} has Lua type {kind}, expected {}",
                            i + 1,
                            field["type_name"].as_str().unwrap_or("type")
                        )
                        .into());
                    }
                    if let Some(seen) = unique.get_mut(field_name) {
                        if !seen.insert(stable(value)) {
                            return Err(format!("finite relation {name} has duplicate unique value for {field_name}").into());
                        }
                    }
                }
            }
            if !keys.is_empty() {
                let key = Value::Array(
                    keys.iter()
                        .map(|key| row.get(*key).cloned().unwrap_or(Value::Null))
                        .collect(),
                );
                if !seen_keys.insert(stable(&key)) {
                    return Err(format!("finite relation {name} has duplicate key").into());
                }
            }
            validated.push(row.clone());
        }
        return Ok(json!(validated));
    }
    let field = r["field"].as_str().unwrap_or("nil");
    if matches!(method, "values" | "value") && !names.contains(field) {
        return Err(format!("unknown finite relation field {field}").into());
    }
    if method == "values" {
        return Ok(json!(rows
            .iter()
            .map(|v| v[field].clone())
            .collect::<Vec<_>>()));
    }
    if method == "map" {
        let from = r["from"].as_str().unwrap_or("nil");
        let to = r["to"].as_str().unwrap_or("nil");
        if !names.contains(from) {
            return Err(format!("unknown finite relation key field {from}").into());
        }
        if !names.contains(to) {
            return Err(format!("unknown finite relation value field {to}").into());
        }
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for row in rows {
            let key = &row[from];
            if key.is_null() {
                return Err(format!("finite relation map key {from} is NULL").into());
            }
            if !row[to].is_null() && !seen.insert(stable(key)) {
                return Err(format!("finite relation map key {} is not unique", text(key)).into());
            }
            result.push(json!({"key":key,"value":row[to]}));
        }
        return Ok(json!(result));
    }
    if matches!(method, "row" | "value") {
        if keys.len() != 1 {
            return Err("row lookup requires a one-field finite relation key".into());
        }
        let found = rows
            .iter()
            .find(|v| stable(&v[keys[0]]) == stable(&r["value"]));
        return Ok(found
            .map(|v| {
                if method == "row" {
                    v.clone()
                } else {
                    v[field].clone()
                }
            })
            .unwrap_or(Value::Null));
    }
    Err(format!("unknown finite relation operation {method}").into())
}

fn enumeration(r: &Value) -> Result<Value, crate::CoreError> {
    let entries = r["entries"]
        .as_array()
        .ok_or("literal one_of expects a list")?;
    let mut identity = "id";
    for entry in entries {
        if entry.is_object() {
            if !entry["id"].is_null() {
                identity = "id";
                break;
            }
            if !entry["value"].is_null() || entry["name"].is_string() {
                identity = "value";
            }
        }
    }
    let scalar = |value: &Value| -> Result<&'static str, crate::CoreError> {
        match value {
            Value::String(_) => Ok("string"),
            Value::Number(_) => Ok("number"),
            Value::Bool(_) => Ok("boolean"),
            v if v["nonfinite"] == true => Err("literal values must be finite".into()),
            _ => Err("literal one_of expects values of one scalar kind".into()),
        }
    };
    let mut kind = None;
    let mut values = Vec::new();
    let mut variants = Vec::new();
    let mut seen = HashMap::new();
    let mut attributes: std::collections::BTreeMap<String, (String, Vec<Value>, HashSet<String>)> =
        std::collections::BTreeMap::new();
    for entry in entries {
        if entry["nonfinite"] == true {
            return Err("literal values must be finite".into());
        }
        let record = entry.is_object();
        let value = if record {
            if identity == "id" {
                if entry["id"].is_null() {
                    return Err("literal one_of record requires id".into());
                }
                entry["id"].clone()
            } else if !entry["value"].is_null() {
                entry["value"].clone()
            } else if entry["name"].is_string() {
                entry["name"].clone()
            } else {
                return Err("literal one_of record requires value or string name".into());
            }
        } else {
            entry.clone()
        };
        let current = scalar(&value)?;
        if kind.is_some_and(|v| v != current) {
            return Err("literal one_of expects values of one scalar kind".into());
        }
        kind = Some(current);
        let key = stable(&value);
        if seen
            .get(&key)
            .is_some_and(|was_record| record || *was_record)
        {
            return Err("literal one_of has duplicate value metadata".into());
        }
        if !seen.contains_key(&key) {
            variants.push(json!({"value":value,"fields":if record{entry.clone()}else{let mut fields=serde_json::Map::new();fields.insert(identity.into(),value.clone());Value::Object(fields)}}));
        }
        seen.insert(key.clone(), record);
        values.push(value.clone());
        if let Some(fields) = entry.as_object() {
            for (name, attribute) in fields {
                if name == identity {
                    continue;
                }
                let mut chars = name.chars();
                if !chars
                    .next()
                    .is_some_and(|v| v.is_ascii_alphabetic() || v == '_')
                    || !chars.all(|v| v.is_ascii_alphanumeric() || v == '_')
                {
                    return Err("invalid literal metric name".into());
                }
                let field_kind = scalar(attribute)
                    .map_err(|_| "literal metrics expect scalar values".to_owned())?;
                let state = attributes.entry(name.clone()).or_insert((
                    field_kind.into(),
                    Vec::new(),
                    HashSet::new(),
                ));
                if state.0 != field_kind {
                    return Err(
                        format!("literal metric values must have one scalar kind: {name}").into(),
                    );
                }
                state.1.push(json!({"input":value,"value":attribute}));
                state.2.insert(key.clone());
            }
        }
    }
    let kind =
        kind.ok_or("literal one_of expects a nonempty list of strings, numbers or booleans")?;
    let attributes:Vec<_>=attributes.into_iter().map(|(name,(kind,entries,present))|json!({"name":name,"kind":kind,"entries":entries,"complete":seen.keys().all(|key|present.contains(key))})).collect();
    Ok(
        json!({"identity":identity,"kind":kind,"values":values,"variants":variants,"attributes":attributes}),
    )
}

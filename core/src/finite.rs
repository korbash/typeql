//! Validation and lookup of declared finite relations and catalogs.
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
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
    let method = r["method"].as_str().unwrap_or("");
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
    Err(format!("unknown finite relation operation {method}").into())
}

use crate::lua_boundary::{LuaDatum, LuaScalar, ScalarKind};
use std::collections::BTreeMap;

pub(crate) struct Enumeration {
    pub(crate) identity: &'static str,
    pub(crate) kind: ScalarKind,
    pub(crate) values: Vec<LuaDatum>,
    pub(crate) variants: Vec<Variant>,
    pub(crate) attributes: BTreeMap<String, Attribute>,
}

#[derive(serde::Serialize)]
pub(crate) struct Variant {
    value: LuaDatum,
    fields: BTreeMap<String, LuaDatum>,
}

pub(crate) struct Attribute {
    pub(crate) kind: ScalarKind,
    pub(crate) entries: Vec<(LuaDatum, LuaDatum)>,
    pub(crate) complete: bool,
}

fn record(value: &LuaDatum) -> Option<&BTreeMap<String, LuaDatum>> {
    match value { LuaDatum::Record(fields) => Some(fields), _ => None }
}

fn present<'a>(fields: &'a BTreeMap<String, LuaDatum>, name: &str) -> Option<&'a LuaDatum> {
    fields.get(name).filter(|value| !matches!(value, LuaDatum::Null))
}

fn enumeration_kind(value: &LuaDatum) -> Result<ScalarKind, crate::CoreError> {
    Ok(match value {
        LuaDatum::Scalar(LuaScalar::String(_)) => ScalarKind::String,
        LuaDatum::Scalar(LuaScalar::Integer(_) | LuaScalar::Number(_)) => ScalarKind::Number,
        LuaDatum::Scalar(LuaScalar::Boolean(_)) => ScalarKind::Boolean,
        LuaDatum::Record(fields) if fields.get("nonfinite") == Some(&LuaDatum::Scalar(LuaScalar::Boolean(true))) =>
            return Err("literal values must be finite".into()),
        _ => return Err("literal one_of expects values of one scalar kind".into()),
    })
}

pub(crate) fn enumeration(entries: Vec<LuaDatum>) -> Result<Enumeration, crate::CoreError> {
    let mut identity = "id";
    for fields in entries.iter().filter_map(record) {
        if present(fields, "id").is_some() {
            identity = "id";
            break;
        }
        if present(fields, "value").is_some() || matches!(fields.get("name"), Some(LuaDatum::Scalar(LuaScalar::String(_)))) {
            identity = "value";
        }
    }
    let mut kind = None;
    let mut values = Vec::new();
    let mut variants = Vec::new();
    let mut seen = HashMap::new();
    let mut attributes = BTreeMap::<String, (Attribute, HashSet<String>)>::new();
    for entry in entries {
        let fields = record(&entry);
        let value = if let Some(fields) = fields {
            if fields.get("nonfinite") == Some(&LuaDatum::Scalar(LuaScalar::Boolean(true))) {
                return Err("literal values must be finite".into());
            }
            if identity == "id" {
                present(fields, "id").ok_or("literal one_of record requires id")?
            } else {
                present(fields, "value").or_else(|| fields.get("name").filter(|value| matches!(value, LuaDatum::Scalar(LuaScalar::String(_)))))
                    .ok_or("literal one_of record requires value or string name")?
            }
        } else {
            &entry
        };
        let current = enumeration_kind(value)?;
        if kind.is_some_and(|kind| kind != current) {
            return Err("literal one_of expects values of one scalar kind".into());
        }
        kind = Some(current);
        let key = stable(&json!(value));
        if let Some(was_record) = seen.insert(key.clone(), fields.is_some()) {
            if was_record || fields.is_some() {
                return Err("literal one_of has duplicate value metadata".into());
            }
        } else {
            variants.push(Variant {
                value: value.clone(),
                fields: fields.cloned().unwrap_or_else(|| BTreeMap::from([(identity.into(), value.clone())])),
            });
        }
        values.push(value.clone());
        for (name, attribute) in fields.into_iter().flatten() {
            if name == identity { continue; }
            let mut chars = name.chars();
            if !chars.next().is_some_and(|value| value.is_ascii_alphabetic() || value == '_')
                || !chars.all(|value| value.is_ascii_alphanumeric() || value == '_')
            {
                return Err("invalid literal metric name".into());
            }
            let kind = enumeration_kind(attribute).map_err(|_| "literal metrics expect scalar values".to_owned())?;
            let (output, present) = attributes.entry(name.clone()).or_insert_with(|| (
                Attribute { kind, entries: Vec::new(), complete: false }, HashSet::new(),
            ));
            if output.kind != kind { return Err(format!("literal metric values must have one scalar kind: {name}").into()); }
            output.entries.push((value.clone(), attribute.clone()));
            present.insert(key.clone());
        }
    }
    let kind = kind.ok_or("literal one_of expects a nonempty list of strings, numbers or booleans")?;
    let attributes = attributes.into_iter().map(|(name, (mut output, present))| {
        output.complete = seen.keys().all(|key| present.contains(key));
        (name, output)
    }).collect();
    Ok(Enumeration { identity, kind, values, variants, attributes })
}

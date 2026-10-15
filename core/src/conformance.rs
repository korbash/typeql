//! Physical schema validation against an observed database catalog.
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

pub fn primitive_type(value: &str) -> &'static str {
    let name = value.to_uppercase();
    if name.contains("BOOL") {
        "boolean"
    } else if name.contains("TIMESTAMP") || name.contains("DATETIME") {
        "datetime"
    } else if name.contains("DATE") {
        "date"
    } else if name.contains("TIME") {
        "time"
    } else if [
        "NUMBER", "NUMERIC", "DECIMAL", "INT", "FLOAT", "DOUBLE", "REAL",
    ]
    .iter()
    .any(|t| name.contains(t))
    {
        "number"
    } else {
        "string"
    }
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}
fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
fn issue(
    issues: &mut Vec<Value>,
    code: &str,
    path: &str,
    expected: Option<Value>,
    actual: Option<Value>,
) {
    let mut item = json!({"code":code, "path":path});
    let mut message = format!("{code} at {path}");
    if let Some(value) = expected {
        message.push_str(&format!(": expected {}", text(&value)));
        item["expected"] = value;
    }
    if let Some(value) = actual {
        message.push_str(&format!(", observed {}", text(&value)));
        item["actual"] = value;
    }
    item["message"] = json!(message);
    issues.push(item);
}

pub fn evaluate(request: &Value) -> Result<Value, String> {
    if request["method"] == "primitive_type" {
        return Ok(json!(primitive_type(
            request["value"].as_str().unwrap_or("STRING")
        )));
    }
    let mut tables = BTreeMap::new();
    for (index, model) in array(&request["observed"]).enumerate() {
        if !model.is_object() {
            return Err(format!(
                "observed catalog model #{} must be a table",
                index + 1
            ));
        }
        let mut name = model["table"]
            .as_str()
            .or_else(|| model["name"].as_str())
            .unwrap_or("")
            .to_owned();
        if name.is_empty() {
            return Err(format!(
                "observed catalog model #{} has no table name",
                index + 1
            ));
        }
        if !name.contains('.') {
            name = format!(
                "{}.{name}",
                request["options"]["schema"].as_str().unwrap_or("DEFAULT")
            );
        }
        name = name.to_uppercase();
        if tables.contains_key(&name) {
            return Err(format!("duplicate observed table {name}"));
        }
        let grain: HashSet<_> = array(&model["grain"])
            .map(|v| text(v).to_uppercase())
            .collect();
        let mut columns = BTreeMap::new();
        let fields = model
            .get("columns")
            .or_else(|| model.get("fields"))
            .unwrap_or(&Value::Null);
        for (index, column) in array(fields).enumerate() {
            let physical = column["column"]
                .as_str()
                .or_else(|| column["name"].as_str())
                .unwrap_or("")
                .to_uppercase();
            if physical.is_empty() {
                return Err(format!(
                    "observed table {name} column #{} has no name",
                    index + 1
                ));
            }
            if columns.contains_key(&physical) {
                return Err(format!("duplicate observed column {name}.{physical}"));
            }
            columns.insert(physical.clone(),json!({"type":primitive_type(column["type"].as_str().or_else(||column["data_type"].as_str()).unwrap_or("STRING")),"nullable":column["nullable"]!=false,"unique":column["unique"]==true || grain.len()==1 && grain.contains(&physical)}));
        }
        tables.insert(name, columns);
    }
    let mut issues = Vec::new();
    for (index, source) in array(&request["expected"]).enumerate() {
        let Some(name) = source["table"].as_str() else {
            return Err(format!(
                "expected physical source #{} has no table",
                index + 1
            ));
        };
        let name = name.to_uppercase();
        let Some(columns) = tables.get(&name) else {
            issue(&mut issues, "missing_table", &name, None, None);
            continue;
        };
        for (index, field) in array(&source["fields"]).enumerate() {
            let column = field["column"].as_str().unwrap_or("").to_uppercase();
            if column.is_empty() {
                return Err(format!(
                    "expected source {name} field #{} has no column",
                    index + 1
                ));
            }
            let path = format!("{name}.{column}");
            let Some(actual) = columns.get(&column) else {
                issue(&mut issues, "missing_column", &path, None, None);
                continue;
            };
            if !field["type"].is_null() && field["type"] != actual["type"] {
                issue(
                    &mut issues,
                    "type_mismatch",
                    &path,
                    Some(field["type"].clone()),
                    Some(actual["type"].clone()),
                );
            }
            if field["nullable"] == false && actual["nullable"] == true {
                issue(
                    &mut issues,
                    "nullable_mismatch",
                    &path,
                    Some(json!(false)),
                    Some(json!(true)),
                );
            }
            if field["unique"] == true && actual["unique"] != true {
                issue(
                    &mut issues,
                    "unique_mismatch",
                    &path,
                    Some(json!(true)),
                    Some(json!(false)),
                );
            }
        }
    }
    Ok(json!(issues))
}

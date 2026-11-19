//! Physical schema validation against an observed database catalog.
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

fn primitive_type(value: &str) -> &'static str {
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
struct ObservedColumn {
    kind: &'static str,
    nullable: bool,
    unique: bool,
}

pub fn compare(expected: &Value, observed: &Value, schema: &str) -> Result<Vec<String>, crate::CoreError> {
    if !(expected.is_object() || expected.is_array()) {
        return Err("expected physical schema must be a table".into());
    }
    let mut tables = BTreeMap::new();
    for (index, model) in array(observed).enumerate() {
        if !model.is_object() {
            return Err(format!("observed catalog model #{} must be a table", index + 1).into());
        }
        let mut name = model["table"]
            .as_str()
            .or_else(|| model["name"].as_str())
            .unwrap_or("")
            .to_owned();
        if name.is_empty() {
            return Err(format!("observed catalog model #{} has no table name", index + 1).into());
        }
        if !name.contains('.') {
            name = format!("{schema}.{name}");
        }
        name = name.to_uppercase();
        if tables.contains_key(&name) {
            return Err(format!("duplicate observed table {name}").into());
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
                return Err(
                    format!("observed table {name} column #{} has no name", index + 1).into(),
                );
            }
            if columns.contains_key(&physical) {
                return Err(format!("duplicate observed column {name}.{physical}").into());
            }
            let observed = ObservedColumn {
                kind: primitive_type(column["type"].as_str().or_else(|| column["data_type"].as_str()).unwrap_or("STRING")),
                nullable: column["nullable"] != false,
                unique: column["unique"] == true || grain.len() == 1 && grain.contains(&physical),
            };
            columns.insert(physical, observed);
        }
        tables.insert(name, columns);
    }
    let mut issues = Vec::new();
    for (index, source) in array(expected).enumerate() {
        let Some(name) = source["table"].as_str() else {
            return Err(format!("expected physical source #{} has no table", index + 1).into());
        };
        let name = name.to_uppercase();
        let Some(columns) = tables.get(&name) else {
            issues.push(format!("missing_table at {name}"));
            continue;
        };
        for (index, field) in array(&source["fields"]).enumerate() {
            let column = field["column"].as_str().unwrap_or("").to_uppercase();
            if column.is_empty() {
                return Err(
                    format!("expected source {name} field #{} has no column", index + 1).into(),
                );
            }
            let path = format!("{name}.{column}");
            let Some(actual) = columns.get(&column) else {
                issues.push(format!("missing_column at {path}"));
                continue;
            };
            if !field["type"].is_null() && field["type"] != actual.kind {
                issues.push(format!("type_mismatch at {path}: expected {}, observed {}", text(&field["type"]), actual.kind));
            }
            if field["nullable"] == false && actual.nullable {
                issues.push(format!("nullable_mismatch at {path}: expected false, observed true"));
            }
            if field["unique"] == true && !actual.unique {
                issues.push(format!("unique_mismatch at {path}: expected true, observed false"));
            }
        }
    }
    Ok(issues)
}

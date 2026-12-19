//! Numeric-text fixture comparisons shared by the SQLite adapter and live Snowflake.
use serde_json::{json, Value};

#[path = "../../app/src/connectors/sqlite/decimal.rs"]
mod decimal;
pub(crate) use decimal::decimal_parts;

pub(crate) fn normalize_row(row: &mut Value, columns: &[String], contract: &Value) {
    let Some(names) = contract["native_numeric_text_columns"].as_array() else {
        return;
    };
    let named = row.is_object();
    let when = &contract["native_numeric_text_when"];
    if !when.is_null() {
        let tag = columns
            .iter()
            .position(|column| when["column"].as_str() == Some(column))
            .and_then(|index| {
                if named {
                    row.get(&columns[index])
                } else {
                    row.get(index)
                }
            });
        let Some(tag) = tag else {
            return;
        };
        let Some(values) = when["values"].as_array() else {
            return;
        };
        // Snowflake may return a typed numeric discriminator as a string.
        let number = |value: &Value| {
            if let Some(text) = value.as_str() {
                decimal_parts(text)
            } else {
                value.as_number().and_then(|n| decimal_parts(&n.to_string()))
            }
        };
        if !values.iter().any(|value| {
            tag == value || matches!((number(tag), number(value)), (Some(a), Some(b)) if a == b)
        }) {
            return;
        }
    }
    for (index, name) in columns.iter().enumerate() {
        if !names.iter().any(|column| column.as_str() == Some(name)) {
            continue;
        }
        // Numeric JSON has its own normalization contract in the SQLite adapter.
        if contract["native_numeric_json_columns"]
            .as_array()
            .is_some_and(|columns| columns.iter().any(|column| column.as_str() == Some(name)))
        {
            continue;
        }
        let cell = if named {
            row.get_mut(name)
        } else {
            row.get_mut(index)
        };
        if let Some(cell) = cell {
            if let Some(parts) = cell.as_str().and_then(decimal_parts) {
                *cell = json!({"native_numeric_text_value": parts});
            }
        }
    }
}

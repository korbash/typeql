//! Numeric-text fixture comparisons shared by the SQLite adapter and live Snowflake.
use serde_json::{json, Value};

pub(crate) fn decimal_parts(text: &str) -> Option<(bool, String, i32)> {
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
        None => (text, 0),
    };
    let negative = mantissa.starts_with('-');
    let mantissa = mantissa.trim_start_matches(['+', '-']);
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    let significant = digits.trim_end_matches('0');
    if significant.is_empty() {
        return Some((false, "0".into(), 0));
    }
    let scale = exponent
        .checked_sub(i32::try_from(fraction.len()).ok()?)?
        .checked_add(i32::try_from(digits.len() - significant.len()).ok()?)?;
    Some((negative, significant.into(), scale))
}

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

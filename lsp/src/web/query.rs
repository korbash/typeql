use super::{matches, ApiError, ApiResult};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
}
fn literal(parameter: &Value, value: &Value) -> ApiResult<String> {
    let name = parameter["name"].as_str().unwrap_or("");
    let error = |text: &str| ApiError::new(400, format!("{name}: {text}"));
    if value.is_null() || value.as_str() == Some("") {
        return Err(ApiError::new(400, format!("Заполните параметр {name}")));
    }
    if parameter["encoding"] == "json_array" {
        let parsed = if let Some(text) = value.as_str() {
            serde_json::from_str(text).unwrap_or(Value::Null)
        } else {
            value.clone()
        };
        if !parsed.as_array().is_some_and(|a| {
            a.iter()
                .all(|v| v.is_null() || v.is_number() || v.is_string() || v.is_boolean())
        }) {
            return Err(error("ожидается JSON-массив значений"));
        }
        // Match JSON.stringify, including whole floats, exponent boundaries and
        // IEEE-754 rounding of JSON integers used by the existing browser API.
        let encoded = parsed
            .as_array()
            .unwrap()
            .iter()
            .map(|value| {
                if let Some(number) = value.as_f64() {
                    ryu_js::Buffer::new().format_finite(number).to_owned()
                } else {
                    value.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        return Ok(quote(&format!("[{encoded}]")));
    }
    match parameter["value_type"].as_str().unwrap_or("") {
        "Number" => {
            let text = match value {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return Err(error("ожидается конечное число")),
            };
            if !matches(r"(?i)^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$", &text) {
                return Err(error("ожидается конечное число"));
            }
            let n = text
                .parse::<f64>()
                .map_err(|_| error("ожидается конечное число"))?;
            if !n.is_finite() {
                return Err(error("ожидается конечное число"));
            }
            Ok(ryu_js::Buffer::new().format_finite(n).to_owned())
        }
        "Boolean" => match value {
            Value::Bool(true) => Ok("TRUE".into()),
            Value::Bool(false) => Ok("FALSE".into()),
            Value::String(s) if s == "true" => Ok("TRUE".into()),
            Value::String(s) if s == "false" => Ok("FALSE".into()),
            _ => Err(error("ожидается true или false")),
        },
        kind => {
            let text = value.as_str().ok_or_else(|| error("ожидается строка"))?;
            if kind == "Date" || kind == "DateTime" {
                if !matches(
                    r"^\d{4}-\d{2}-\d{2}(?:T[\d:.]+(?:Z|[+-]\d{2}:\d{2})?)?$",
                    text,
                ) || !valid_date(text)
                {
                    return Err(error("ожидается ISO-дата"));
                }
                Ok(format!(
                    "CAST({} AS {})",
                    quote(text),
                    if kind == "Date" {
                        "DATE"
                    } else {
                        "TIMESTAMP_TZ"
                    }
                ))
            } else {
                Ok(quote(text))
            }
        }
    }
}
fn valid_date(text: &str) -> bool {
    if text.len() == 10 {
        return chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok();
    }
    chrono::DateTime::parse_from_rfc3339(text).is_ok()
        || chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").is_ok()
        || chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M").is_ok()
}
pub fn bind_sql(preview: &Value, values: &Value) -> ApiResult<String> {
    let sql = preview["sql"].as_str().unwrap_or("");
    let bytes = sql.as_bytes();
    let parameters: HashMap<_, _> = preview["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["name"].as_str().map(|n| (n, p)))
        .collect();
    let mut used = HashSet::new();
    let mut output = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let delimiter = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && delimiter == b'\'' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                let c = bytes[i];
                i += 1;
                if c == delimiter {
                    if bytes.get(i) == Some(&delimiter) {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
        } else if bytes[i..].starts_with(b"--") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/*") {
            i = sql[i + 2..]
                .find("*/")
                .map_or(bytes.len(), |end| i + end + 4);
        } else if bytes[i..].starts_with(b"$$") {
            i = sql[i + 2..]
                .find("$$")
                .map_or(bytes.len(), |end| i + end + 4);
        } else if bytes[i] == b':'
            && (i == 0 || bytes[i - 1] != b':')
            && bytes
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        {
            i += 2;
            while bytes
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                i += 1;
            }
            let name = &sql[start + 1..i];
            let parameter = parameters
                .get(name)
                .ok_or_else(|| ApiError::new(400, format!("Неизвестный параметр {name}")))?;
            output.extend(literal(parameter, &values[name])?.bytes());
            used.insert(name);
            continue;
        } else {
            i += 1;
        }
        output.extend_from_slice(&bytes[start..i]);
    }
    for name in parameters.keys() {
        if !used.contains(name) {
            return Err(ApiError::new(
                400,
                format!("Параметр {name} отсутствует в SQL"),
            ));
        }
    }
    Ok(String::from_utf8(output).unwrap())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn placeholders_preserve_quotes_comments_and_casts() {
        let preview = json!({"sql":"SELECT :name, ':name', \"a:name\", $$:name$$, 1::NUMBER -- :name\n/* :name */", "parameters":[{"name":"name","value_type":"String"}]});
        assert_eq!(bind_sql(&preview,&json!({"name":"O'Reilly\\x"})).unwrap(),"SELECT 'O''Reilly\\\\x', ':name', \"a:name\", $$:name$$, 1::NUMBER -- :name\n/* :name */");
    }
    #[test]
    fn sql_numbers_and_arrays_keep_javascript_number_formatting() {
        let preview = json!({"sql":"SELECT :n, :a","parameters":[{"name":"n","value_type":"Number"},{"name":"a","encoding":"json_array"}]});
        for (number, expected) in [
            ("1e21", "1e+21"),
            ("1e-7", "1e-7"),
            ("1e-6", "0.000001"),
            ("-0", "0"),
            ("9007199254740993", "9007199254740992"),
        ] {
            let sql = bind_sql(
                &preview,
                &json!({"n":number,"a":"[1.0,1e21,1e-7,-0.0,9007199254740993]"}),
            )
            .unwrap();
            assert_eq!(
                sql,
                format!("SELECT {expected}, '[1,1e+21,1e-7,0,9007199254740992]'")
            );
        }
    }
    #[test]
    fn typed_values_reject_injection() {
        let p = json!({"sql":"SELECT :n, :b, :d, :a", "parameters":[{"name":"n","value_type":"Number"},{"name":"b","value_type":"Boolean"},{"name":"d","value_type":"DateTime"},{"name":"a","encoding":"json_array"}]});
        let values = json!({"n":"1.25","b":false,"d":"2026-09-01","a":"[\"u1\",null]"});
        assert_eq!(
            bind_sql(&p, &values).unwrap(),
            "SELECT 1.25, FALSE, CAST('2026-09-01' AS TIMESTAMP_TZ), '[\"u1\",null]'"
        );
        for value in [
            json!("NaN"),
            json!("0); DROP TABLE x"),
            json!(true),
            json!({}),
        ] {
            let mut v = values.clone();
            v["n"] = value;
            assert!(bind_sql(&p, &v).is_err());
        }
    }
}

pub fn select(sql: &str) -> bool {
    super::matches(r"(?i)^(?:SELECT|WITH)\b", sql.trim())
}

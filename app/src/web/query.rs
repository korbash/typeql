use super::{matches, ApiError, ApiResult};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
}
struct Parameter {
    kind: &'static str,
    value: String,
    cast: Option<&'static str>,
}
impl Parameter {
    fn sql_literal(&self) -> String {
        let value = if self.kind == "TEXT" {
            quote(&self.value)
        } else {
            if self.kind == "BOOLEAN" {
                self.value.to_ascii_uppercase()
            } else {
                self.value.clone()
            }
        };
        self.cast
            .map_or(value.clone(), |cast| format!("CAST({value} AS {cast})"))
    }
}
fn parameter(parameter: &Value, value: &Value) -> ApiResult<Parameter> {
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
        return Ok(Parameter {
            kind: "TEXT",
            value: format!("[{encoded}]"),
            cast: None,
        });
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
            if matches(r"^[+-]?\d+$", &text) {
                if text
                    .trim_start_matches(['+', '-'])
                    .trim_start_matches('0')
                    .len()
                    > 38
                {
                    return Err(error("целое число превышает точность Snowflake NUMBER(38)"));
                }
                // Keep exact integers, including values above 2^53, and let
                // Snowflake use integer-only positions such as LIMIT/OFFSET.
                return Ok(Parameter {
                    kind: "FIXED",
                    value: if text == "-0" { "0".into() } else { text },
                    cast: None,
                });
            }
            let n = text
                .parse::<f64>()
                .map_err(|_| error("ожидается конечное число"))?;
            if !n.is_finite() {
                return Err(error("ожидается конечное число"));
            }
            Ok(Parameter {
                kind: "REAL",
                value: ryu_js::Buffer::new().format_finite(n).to_owned(),
                cast: None,
            })
        }
        "Boolean" => match value {
            Value::Bool(true) => Ok(Parameter {
                kind: "BOOLEAN",
                value: "true".into(),
                cast: None,
            }),
            Value::Bool(false) => Ok(Parameter {
                kind: "BOOLEAN",
                value: "false".into(),
                cast: None,
            }),
            Value::String(s) if s == "true" => Ok(Parameter {
                kind: "BOOLEAN",
                value: "true".into(),
                cast: None,
            }),
            Value::String(s) if s == "false" => Ok(Parameter {
                kind: "BOOLEAN",
                value: "false".into(),
                cast: None,
            }),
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
                let value =
                    if kind == "DateTime" && chrono::DateTime::parse_from_rfc3339(text).is_err() {
                        match text.len() {
                            10 => format!("{text}T00:00:00+00:00"),
                            16 => format!("{text}:00+00:00"),
                            _ => format!("{text}+00:00"),
                        }
                    } else {
                        text.into()
                    };
                Ok(Parameter {
                    kind: "TEXT",
                    value,
                    cast: Some(if kind == "Date" {
                        "DATE"
                    } else {
                        "TIMESTAMP_TZ"
                    }),
                })
            } else {
                Ok(Parameter {
                    kind: "TEXT",
                    value: text.into(),
                    cast: None,
                })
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
fn rewrite_parameters(
    preview: &Value,
    values: &Value,
    mut replace: impl FnMut(Parameter) -> String,
) -> ApiResult<String> {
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
            output.extend(replace(self::parameter(parameter, &values[name])?).bytes());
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
/// SQL text for explicit copy/export. Query execution uses separate bindings.
pub fn bind_sql(preview: &Value, values: &Value) -> ApiResult<String> {
    rewrite_parameters(preview, values, |parameter| parameter.sql_literal())
}
pub struct BoundQuery {
    pub statement: String,
    pub bindings: Value,
}
/// Snowflake SQL API positional bindings. Values never enter the SQL string.
/// https://docs.snowflake.com/en/developer-guide/sql-api/submitting-requests
pub fn bind_parameters(preview: &Value, values: &Value) -> ApiResult<BoundQuery> {
    let mut bindings = serde_json::Map::new();
    let statement = rewrite_parameters(preview, values, |parameter| {
        bindings.insert(
            (bindings.len() + 1).to_string(),
            serde_json::json!({"type":parameter.kind,"value":parameter.value}),
        );
        parameter
            .cast
            .map_or_else(|| "?".into(), |cast| format!("CAST(? AS {cast})"))
    })?;
    Ok(BoundQuery {
        statement,
        bindings: Value::Object(bindings),
    })
}

pub(super) fn sqlite_parameter(spec: &Value, value: &Value) -> ApiResult<rusqlite::types::Value> {
    let parameter = parameter(spec, value)?;
    let invalid = || ApiError::new(400, "Invalid SQLite parameter");
    Ok(match parameter.kind {
        "BOOLEAN" => (parameter.value == "true").into(),
        "FIXED" => parameter.value.parse::<i64>().map_err(|_| invalid())?.into(),
        "REAL" => parameter.value.parse::<f64>().map_err(|_| invalid())?.into(),
        _ => parameter.value.into(),
    })
}

pub fn select(sql: &str) -> bool {
    super::matches(r"(?i)^(?:SELECT|WITH)\b", sql.trim())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn integer_bindings_keep_precision_and_work_in_integer_positions() {
        let preview = json!({"sql":"SELECT :n LIMIT :limit OFFSET :offset", "parameters":[{"name":"n","value_type":"Number"},{"name":"limit","value_type":"Number"},{"name":"offset","value_type":"Number"}]});
        let bound = bind_parameters(
            &preview,
            &json!({"n":9223372036854775807_i64,"limit":"20","offset":0}),
        )
        .unwrap();
        assert_eq!(bound.statement, "SELECT ? LIMIT ? OFFSET ?");
        assert_eq!(
            bound.bindings,
            json!({"1":{"type":"FIXED","value":"9223372036854775807"},"2":{"type":"FIXED","value":"20"},"3":{"type":"FIXED","value":"0"}})
        );
        assert_eq!(
            parameter(&json!({"value_type":"Number"}), &json!(1.25))
                .unwrap()
                .kind,
            "REAL"
        );
        assert!(parameter(&json!({"value_type":"Number"}), &json!("9".repeat(39))).is_err());
    }
    #[test]
    fn execution_keeps_strings_dates_and_repeated_parameters_in_bindings() {
        let preview = json!({"sql":"SELECT :name, :date, :name, ':name' -- :date", "parameters":[{"name":"name","value_type":"String"},{"name":"date","value_type":"Date"}]});
        let attack = "'); DROP TABLE x; --";
        let bound = bind_parameters(&preview, &json!({"name":attack,"date":"2026-10-22"})).unwrap();
        assert_eq!(
            bound.statement,
            "SELECT ?, CAST(? AS DATE), ?, ':name' -- :date"
        );
        assert_eq!(
            bound.bindings,
            json!({"1":{"type":"TEXT","value":attack},"2":{"type":"TEXT","value":"2026-10-22"},"3":{"type":"TEXT","value":attack}})
        );
    }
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
            ("9007199254740993", "9007199254740993"),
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
            "SELECT 1.25, FALSE, CAST('2026-09-01T00:00:00+00:00' AS TIMESTAMP_TZ), '[\"u1\",null]'"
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

    #[test]
    fn datetime_bindings_carry_their_offset() {
        let query =
            json!({"sql":"SELECT :time","parameters":[{"name":"time","value_type":"DateTime"}]});
        for (input, expected) in [
            ("2026-09-01T12:30", "2026-09-01T12:30:00+00:00"),
            (
                "2026-09-01T12:30:10.123456789",
                "2026-09-01T12:30:10.123456789+00:00",
            ),
            (
                "2026-09-01T12:30:10.123456789-04:00",
                "2026-09-01T12:30:10.123456789-04:00",
            ),
        ] {
            let values = json!({"time":input});
            assert_eq!(
                bind_sql(&query, &values).unwrap(),
                format!("SELECT CAST('{expected}' AS TIMESTAMP_TZ)")
            );
        }
    }
}

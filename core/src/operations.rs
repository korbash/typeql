//! Canonical builtin method descriptors. Lua binds implementations to these names.
use serde_json::{json, Value};
use std::collections::BTreeMap;
const GROUPS: &[(&str, bool, &[&str])] = &[
    (
        "typeql.symbol",
        false,
        &[
            "operations",
            "metrics",
            "storage_fields",
            "members",
            "interface",
            "descriptions",
            "ir",
            "doc",
            "parameter",
            "as_type",
            "literal",
            "is",
            "is_not",
            "case",
        ],
    ),
    (
        "typeql.comparable",
        false,
        &["eq", "ne"],
    ),
    (
        "typeql.ordered",
        false,
        &["lt", "lte", "gt", "gte", "min", "max"],
    ),
    ("typeql.nullable", false, &["coalesce"]),
    (
        "typeql.boolean",
        true,
        &[
            "semantic_subtype",
            "and_",
            "or_",
            "not_",
            "choose",
            "to_string",
            "to_number",
        ],
    ),
    (
        "typeql.number",
        true,
        &["to_string", "to_datetime", "round", "floor", "ceil", "abs"],
    ),
    (
        "typeql.string",
        true,
        &[
            "lower",
            "upper",
            "strip",
            "substring",
            "regexp_like",
            "contains",
            "split_part",
            "to_number",
            "to_boolean",
            "to_date",
            "to_datetime",
            "to_time",
        ],
    ),
    (
        "typeql.datetime",
        true,
        &[
            "to_string",
            "to_timezone",
            "to_second",
            "to_minute",
            "to_hour",
            "to_day",
            "to_week",
            "to_date",
            "to_time",
            "to_month",
            "to_quarter",
            "to_year",
            "diff",
            "lag",
        ],
    ),
    (
        "typeql.date",
        true,
        &[
            "to_string",
            "to_day",
            "to_week",
            "to_month",
            "to_quarter",
            "to_year",
            "to_datetime",
            "diff",
            "lag",
        ],
    ),
    ("typeql.time", true, &["to_string", "to_hour"]),
    ("typeql.month", true, &[]),
    ("typeql.second", true, &[]),
    ("typeql.minute", true, &[]),
    ("typeql.hour", true, &[]),
    ("typeql.day", true, &[]),
    ("typeql.week", true, &[]),
    ("typeql.quarter", true, &[]),
    ("typeql.year", true, &["to_number"]),
    ("typeql.aggregate_any", false, &["count", "uniq"]),
    ("typeql.aggregate_number", false, &["sum", "avg"]),
    ("typeql.aggregate_boolean", false, &["sum"]),
    ("typeql.dimension", false, &["cube", "top"]),
    ("typeql.window", false, &["lag", "row_number"]),
    (
        "typeql.record",
        false,
        &[
            "metrics",
            "members",
            "descriptions",
            "count",
            "alias",
            "nest",
        ],
    ),
    (
        "typeql.row_transform",
        false,
        &[
            "filter",
            "assign",
            "rename",
            "drop",
            "describe",
            "materialized_as",
            "materialization",
            "reverse_binding",
        ],
    ),
    ("typeql.pair", false, &[]),
];
fn applicable(request: &Value) -> Result<Vec<&str>, crate::CoreError> {
    let shape = request["shape"].as_str().ok_or("missing metric shape")?;
    let mut result = Vec::new();
    for group in request["groups"]
        .as_array()
        .ok_or("missing operation groups")?
    {
        let name = group.as_str().ok_or("invalid operation group")?;
        if !GROUPS.iter().any(|g| g.0 == name) {
            return Err(format!("unknown builtin group {name}").into());
        }
        let target = match name {
            "typeql.symbol" => "any",
            "typeql.record" | "typeql.row_transform" => "row",
            "typeql.pair" => "pair",
            _ => "scalar",
        };
        if (target == "any" || target == shape) && !result.contains(&name) {
            result.push(name);
        }
    }
    Ok(result)
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    if request["groups"].is_null() && request["type_query"].is_object() {
        let storage = crate::set_requests::evaluate(&request["type_query"])?["value"].clone();
        let mut request = request.clone();
        request["kind"] = storage["kind"].clone();
        request["groups"] = storage["capabilities"].clone();
        return evaluate(&request);
    }
    if request["method"] == "filtered_source_key" {
        return Ok(json!(crate::sources::filtered_key(
            request["base"].as_str().ok_or("missing source key")?,
            request["predicate"]
                .as_u64()
                .ok_or("missing filter predicate")? as usize,
        )?));
    }
    let groups = applicable(request)?;
    if request["method"] != "interface" {
        return Ok(json!(groups));
    }
    let mut descriptors = BTreeMap::<String, Value>::new();
    for group in groups {
        let (_, specific, names) = GROUPS.iter().find(|g| g.0 == group).unwrap();
        for name in *names {
            let entry = descriptors.entry((*name).into()).or_insert_with(|| {
                json!({"name":name,"kind":"function",
                "capability":group,"capabilities":[],"binding":group,"specific":specific})
            });
            entry["capabilities"]
                .as_array_mut()
                .unwrap()
                .push(json!(group));
            if *specific {
                entry["specific"] = json!(true);
                entry["capability"] = json!(group);
                entry["binding"] = json!(group);
            }
        }
    }
    // Null is the false path of the existing Bool choice kernel. Preserve that
    // method on a pure Null expression as well as nullable Bool expressions.
    if request["shape"] == "scalar" && request["kind"] == "null" {
        descriptors.insert("choose".into(),json!({"name":"choose","kind":"function",
            "capability":"typeql.boolean","capabilities":["typeql.boolean"],"binding":"typeql.boolean","specific":true}));
    }
    if request["shape"] == "scalar" {
        let names: &[&str] = match request["kind"].as_str() {
            Some("number") => &["+", "-", "*", "/", "unary -"],
            Some("string") => &[".."],
            _ => &[],
        };
        for name in names {
            descriptors.insert((*name).into(),json!({"name":name,"kind":"operator","capability":"typeql.operator","capabilities":["typeql.operator"],"specific":false}));
        }
    }
    if let Some(kind) = request["dimension_kind"].as_str() {
        descriptors.remove("reverse_binding");
        let common: &[&str] = if kind == "dimension" {
            &[
                "declare",
                "with_namespace",
                "keys",
                "fact",
                "from",
                "membership",
                "is",
                "is_not",
                "returns",
            ]
        } else {
            &[
                "declare",
                "with_namespace",
                "keys",
                "defined",
                "membership",
                "at",
                "asof",
                "is",
                "is_not",
                "returns",
            ]
        };
        for name in common {
            descriptors.entry((*name).into()).or_insert_with(||json!({"name":name,"kind":"function","capability":"typeql.dimensions","capabilities":["typeql.dimensions"],"specific":false}));
        }
        descriptors.get_mut("declare").unwrap()["signature"]=json!({"result":"metric","min_arguments":2,"max_arguments":3});
        descriptors.get_mut("with_namespace").unwrap()["signature"]=json!({"result":"receiver","min_arguments":1,"max_arguments":1});
        let temporal: &[&str] = match request["temporal_kind"].as_str() {
            Some("instant") => &[
                "to_second",
                "to_minute",
                "to_hour",
                "to_day",
                "to_week",
                "to_month",
                "to_quarter",
                "to_year",
                "to_datetime",
                "to_date",
            ],
            Some("duration") => &["in_seconds"],
            Some("calendar_duration") => &["in_months"],
            _ => &[],
        };
        for name in temporal {
            descriptors.entry((*name).into()).or_insert_with(||json!({"name":name,"kind":"function","capability":"typeql.temporal","capabilities":["typeql.temporal"],"description":"Preserves temporal precision.","specific":true}));
        }
    }
    let (mut functions, mut common) = (Vec::new(), Vec::new());
    for (_, mut item) in descriptors {
        if let Ok((result, min, max)) = call_signature(item["name"].as_str().unwrap_or("")) {
            // Method arity excludes the receiver passed to the scalar call.
            item["signature"] = json!({
                "result": result,
                "min_arguments": min.saturating_sub(1),
                "max_arguments": if max == usize::MAX { None } else { Some(max.saturating_sub(1)) }
            });
        }
        let specific = item.as_object_mut().unwrap().remove("specific") == Some(json!(true));
        if specific {
            functions.push(item)
        } else {
            common.push(item)
        }
    }
    Ok(json!({"functions":functions,"common_functions":common}))
}

/// Canonical result carrier and arity for the SQL scalar calls exposed by Lua.
/// Tuple construction/projection has a semantic result supplied by inference.
pub(crate) fn call_signature(
    name: &str,
) -> Result<(Option<&'static str>, usize, usize), crate::CoreError> {
    let signature = match name {
        "cast_string" | "lower" | "upper" | "trim" => (Some("String"), 1, 1),
        "cast_number" | "floor" | "ceil" | "abs" | "hour" | "year" => (Some("Number"), 1, 1),
        "cast_boolean" => (Some("Bool"), 1, 1),
        "cast_date" => (Some("Date"), 1, 1),
        "cast_time" => (Some("TimeOfDay"), 1, 1),
        "cast_timestamp" | "utc_date" | "utc_week" => (Some("Time"), 1, 1),
        "to_number" => (Some("Number"), 1, 2),
        "to_varchar" => (Some("String"), 1, 2),
        "to_timestamp" | "to_timestamp_tz" => (Some("Time"), 1, 2),
        "to_date" => (Some("Date"), 1, 2),
        "to_time" => (Some("TimeOfDay"), 1, 2),
        "round" => (Some("Number"), 1, 2),
        "substring" => (Some("String"), 2, 3),
        "regexp_like" => (Some("Bool"), 2, 3),
        "contains" => (Some("Bool"), 2, 2),
        "is" | "is_not" => (Some("Bool"), 1, usize::MAX),
        "split_part" => (Some("String"), 3, 3),
        "convert_timezone" | "add_elapsed_seconds" | "add_calendar_months" => (Some("Time"), 2, 2),
        "elapsed_seconds" => (Some("Number"), 2, 2),
        "tuple" => (None, 1, usize::MAX),
        _ if name.starts_with("tuple_left_") || name.starts_with("tuple_right_") => (None, 1, 1),
        _ => {
            let (prefix, unit) = ["datediff_", "utc_period_", "period_"]
                .iter()
                .find_map(|p| name.strip_prefix(p).map(|unit| (*p, unit)))
                .ok_or_else(|| crate::CoreError::Invalid(format!("unknown scalar call {name}")))?;
            let period = match unit {
                "second" => "Second",
                "minute" => "Minute",
                "hour" => "Hour",
                "day" => "Day",
                "week" => "Week",
                "month" => "Month",
                "quarter" => "Quarter",
                "year" => "Year",
                _ => return Err(format!("invalid temporal unit {unit}").into()),
            };
            match prefix {
                "datediff_" => (Some("Number"), 2, 2),
                "utc_period_" => (Some("Time"), 1, 1),
                _ => (Some(period), 1, 1),
            }
        }
    };
    Ok(signature)
}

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
            "named",
            "parameter",
            "as_type",
            "literal",
        ],
    ),
    (
        "typeql.comparable",
        false,
        &["eq", "ne", "isin", "is_null", "is_not_null"],
    ),
    (
        "typeql.ordered",
        false,
        &["lt", "lte", "gt", "gte", "min", "max"],
    ),
    ("typeql.nullable", false, &["coalesce", "where", "map"]),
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
            "contains",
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
            "contains",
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
            "select",
            "describe",
            "materialized_as",
            "materialization",
            "reverse_binding",
            "named",
        ],
    ),
    ("typeql.pair", false, &[]),
];
fn applicable(request: &Value) -> Result<Vec<&str>, String> {
    let shape = request["shape"].as_str().ok_or("missing metric shape")?;
    let mut result = Vec::new();
    for group in request["groups"]
        .as_array()
        .ok_or("missing operation groups")?
    {
        let name = group.as_str().ok_or("invalid operation group")?;
        if !GROUPS.iter().any(|g| g.0 == name) {
            return Err(format!("unknown builtin group {name}"));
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
pub fn evaluate(request: &Value) -> Result<Value, String> {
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
                "keys",
                "fact",
                "from",
                "contains",
                "membership",
                "in_",
                "not_in",
                "returns",
            ]
        } else {
            &[
                "keys",
                "defined",
                "membership",
                "at",
                "asof",
                "in_",
                "not_in",
                "returns",
            ]
        };
        for name in common {
            descriptors.entry((*name).into()).or_insert_with(||json!({"name":name,"kind":"function","capability":"typeql.dimensions","capabilities":["typeql.dimensions"],"specific":false}));
        }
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
        let specific = item.as_object_mut().unwrap().remove("specific") == Some(json!(true));
        if specific {
            functions.push(item)
        } else {
            common.push(item)
        }
    }
    Ok(json!({"functions":functions,"common_functions":common}))
}

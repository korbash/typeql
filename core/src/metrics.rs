//! Source compatibility and operator validation.
use serde_json::{json, Value};
fn source(value: &Value) -> String {
    if value.is_null() || value["tag"] == "unit" {
        "unit".into()
    } else if let Some(id) = value["id"].as_u64() {
        format!("plan:{id}")
    } else {
        value["key"].as_str().unwrap_or("unknown").into()
    }
}
fn scalar(value: &Value, name: &str) -> Result<(), crate::CoreError> {
    let shape = serde_json::from_value(value["shape"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid metric shape: {e}")))?;
    require_scalar(shape, name)
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    for field in ["left", "right"] {
        if request[field]["kind"].is_null() {
            if let Some(dtype) = request[field]["dtype"].as_str() {
                let kind =
                    crate::context::with_sets(|sets| crate::semantics::storage_kind(sets, dtype))?;
                let mut request = request.clone();
                request[field]["kind"] = json!(kind);
                return evaluate(&request);
            }
        }
    }
    let name = request["name"].as_str().unwrap_or("operation");
    let left = &request["left"];
    let right = &request["right"];
    match request["method"].as_str().unwrap_or("") {
        "relation_key" => {
            if request["same_project"] != true {
                return Err(
                    "computed relation metrics must belong to the same TypeQL project".into(),
                );
            }
            let left = request["left_type"]
                .as_str()
                .ok_or("missing relation dimension")?;
            let right = request["right_type"]
                .as_str()
                .ok_or("missing relation key")?;
            crate::context::with_sets(|sets| {
                if !sets.subtype(left, right)? && !sets.subtype(right, left)? {
                    return Err(format!(
                        "computed relation key {right} is incompatible with dimension {left}"
                    )
                    .into());
                }
                Ok(json!(true))
            })
        }
        "unique_identity" => {
            if request["shape"] != "row" {
                return Err(format!("{name} expects a row model").into());
            }
            let mut selected = None;
            let mut key = Value::Null;
            for (index, field) in request["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if field["unique"] != true && field["physical_unique"] != true {
                    continue;
                }
                if selected.is_some() && key != field["key"] {
                    return Err(
                        format!("{name} model has more than one unique identity field").into(),
                    );
                }
                if selected.is_none() {
                    selected = Some(index + 1);
                    key = field["key"].clone();
                }
            }
            Ok(json!(selected.ok_or_else(|| crate::CoreError::Invalid(
                format!("{name} model needs one unique identity field")
            ))?))
        }
        "relation" => {
            if left["shape"] != "scalar" || left["source"]["tag"] != "group" {
                return Err("computed tq.relation target must be a scalar metric grouped by one semantic key".into());
            }
            if request["dimension_count"] != 1 || request["by_metric"] != true {
                return Err("computed tq.relation requires exactly one grouping metric".into());
            }
            if right["shape"] != "scalar"
                || right["expression_tag"] == "cube"
                || right["expression_tag"] == "top"
                || source(&right["source"]) != source(&request["input"])
                || request["by_key"] != request["group_key"]
            {
                return Err(
                    "computed tq.relation grouping metric does not match target source".into(),
                );
            }
            Ok(json!("metric"))
        }
        "isin" => {
            if right["kind"] != left["kind"] && right["kind"] != "any" && left["kind"] != "any" {
                return Err(format!(
                    "isin candidate type {} is incompatible with {}",
                    right["type_name"].as_str().unwrap_or("type"),
                    left["type_name"].as_str().unwrap_or("type")
                )
                .into());
            }
            Ok(json!(
                if source(&left["source"]) != source(&right["source"])
                    && right["source"]["tag"] != "unit"
                    && right["expression_tag"] != "parameter"
                {
                    "query"
                } else {
                    "values"
                }
            ))
        }
        "model_source" => {
            let mut formula = false;
            let mut selected = None;
            let mut selected_source = String::new();
            for (i, field) in request["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if field["declared"] == true {
                    continue;
                }
                formula = true;
                if field["metric"] != true {
                    continue;
                }
                if field["same_project"] != true {
                    return Err(format!(
                        "model metric {name}.{} belongs to another project",
                        field["name"].as_str().unwrap_or("")
                    )
                    .into());
                }
                if field["source"]["tag"] != "unit" {
                    let key = source(&field["source"]);
                    if selected.is_some() && selected_source != key {
                        return Err(format!("model {name} combines incompatible metric sources: {selected_source} and {key}").into());
                    }
                    if selected.is_none() {
                        selected = Some(i + 1);
                        selected_source = key;
                    }
                }
            }
            Ok(json!({"formula":formula,"source":selected}))
        }
        "result_source" => {
            let fields = request["fields"]
                .as_array()
                .ok_or("missing result fields")?;
            if fields.is_empty() {
                return Err("result expects at least one metric".into());
            }
            let mut project = None;
            let mut selected = None;
            for (i, field) in fields.iter().enumerate() {
                if field["metric"] != true {
                    continue;
                }
                if project.is_none() && !field["project"].is_null() {
                    project = Some(field["project"].clone());
                }
                if selected.is_none() || field["source"]["tag"] == "group" {
                    selected = Some(i + 1);
                }
            }
            if project.is_none() {
                return Err("a result needs at least one metric to determine its project".into());
            }
            Ok(json!({"project":project,"source":selected}))
        }

        "nullable" => {
            let policy = request["policy"].as_str().unwrap_or("any");
            let values: Vec<_> = request["values"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(i, _)| match policy {
                    "fallbacks" => *i > 0,
                    "case" => {
                        *i % 2 == 1 || Some(*i + 1) == request["values"].as_array().map(Vec::len)
                    }
                    _ => true,
                })
                .map(|(_, v)| v == &Value::Bool(true))
                .collect();
            Ok(json!(if policy == "all" {
                values.into_iter().all(|v| v)
            } else {
                values.into_iter().any(|v| v)
            }))
        }
        "union_properties" => {
            let mut nullable = false;
            let mut unique = true;
            for field in request["fields"].as_array().into_iter().flatten() {
                nullable |= field.is_null() || field["nullable"] == true;
                unique &= field["unique"] == true;
            }
            Ok(json!({"nullable":nullable,"unique":unique}))
        }

        "group_keys" => {
            if left["tag"] != "group" {
                return Err("keys requires an aggregated result".into());
            }
            let dimensions = request["dimensions"]
                .as_array()
                .ok_or("missing group dimensions")?;
            let dimension_keys = crate::arena::keys(dimensions)?;
            let mut names = request["existing"].as_object().cloned().unwrap_or_default();
            for entry in request["names"]
                .as_array()
                .ok_or("missing group key names")?
            {
                let name = entry["name"].as_str().ok_or("invalid group key name")?;
                let mut chars = name.chars();
                if !chars
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    return Err("invalid group key name".into());
                }
                let index = entry["index"]
                    .as_f64()
                    .filter(|i| i.fract() == 0. && *i >= 1. && *i <= dimensions.len() as f64)
                    .ok_or("group key index out of range")? as u64;
                if let Some(position) = name
                    .strip_prefix('_')
                    .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
                {
                    if position.parse::<u64>().ok() != Some(index) {
                        return Err(format!("reserved positional group key {name}").into());
                    }
                }
                if let Some(field) = request["fields"].get(name).filter(|v| !v.is_null()) {
                    if crate::arena::keys(std::slice::from_ref(field))?[0]
                        != dimension_keys[index as usize - 1]
                    {
                        return Err(format!("group key conflicts with result field {name}").into());
                    }
                }
                if names.get(name).is_some_and(|v| v != &json!(index)) {
                    return Err(format!("group key name already bound: {name}").into());
                }
                names.insert(name.into(), json!(index));
            }
            Ok(json!(names))
        }
        "group_dimension" => Ok(json!(
            left["tag"] == "group"
                && request["dimensions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|v| v["key"] == request["key"] || v["inner_key"] == request["key"])
        )),
        "align" => {
            if source(left) == source(right) {
                return Ok(json!("source"));
            }
            if request["shape"] == "scalar" {
                if left["tag"] == "unit"
                    || request["expression_tag"] == "parameter"
                    || request["group_dimension"] == true
                {
                    return Ok(json!("source"));
                }
                return Err(format!(
                    "result metric source mismatch: {} vs {}",
                    source(left),
                    source(right)
                )
                .into());
            }
            Ok(json!("children"))
        }
        "window" => {
            let ordering = request["ordering"]
                .as_array()
                .ok_or("missing window ordering")?;
            if ordering.is_empty() {
                return Err(format!("{name} requires order_by").into());
            }
            if name == "row_number" && !request["offset"].is_null() {
                return Err("row_number does not accept offset".into());
            }
            let offset = if request["offset"].is_null() {
                1.
            } else {
                request["offset"].as_f64().unwrap_or(0.)
            };
            if offset < 1. || offset.fract() != 0. {
                return Err("lag offset must be a positive integer".into());
            }
            for (kind, values) in [
                ("partition_by", &request["partition"]),
                ("order_by", &request["ordering"]),
            ] {
                for value in values.as_array().into_iter().flatten() {
                    if source(&value["source"]) != source(left) && value["group_dimension"] != true
                    {
                        return Err(format!("{name} {kind} must have the metric source").into());
                    }
                }
            }
            Ok(json!({"offset":(offset as u64),"number":name=="row_number"}))
        }

        "aggregate" => {
            let from = source(left);
            let mut keys = Vec::new();
            let mut filters = Vec::new();
            for (i, dimension) in request["dimensions"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if source(&dimension["source"]) != from && left["tag"] != "group" {
                    return Err(
                        "aggregation dimension must be derived from the metric source".into(),
                    );
                }
                keys.push(dimension["key"].as_str().unwrap_or(""));
                if request["dimension_semantics"] == true && dimension["nullable"] == true {
                    filters.push(i + 1);
                }
            }
            let nullable = request["nullable"]
                .as_bool()
                .unwrap_or(request["input_nullable"] == true);
            Ok(
                json!({"key":format!("group({from}:{})",keys.join(",")),"nullable":nullable,"filters":filters}),
            )
        }
        "refinements" => {
            let mut yes = request["left_true"].as_array().cloned().unwrap_or_default();
            let mut no = request["left_false"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            match request["operator"].as_str().unwrap_or("") {
                "NOT" => std::mem::swap(&mut yes, &mut no),
                "AND" => {
                    yes.extend(
                        request["right_true"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .cloned(),
                    );
                    no.clear();
                }
                "OR" => {
                    no.extend(
                        request["right_false"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .cloned(),
                    );
                    yes.clear();
                }
                "=" | "<>" => {
                    if let Some(mut value) = request["literal"].as_bool() {
                        if request["operator"] == "<>" {
                            value = !value;
                        }
                        if !value {
                            std::mem::swap(&mut yes, &mut no);
                        }
                    } else {
                        yes.clear();
                        no.clear();
                    }
                }
                "<" | ">" | "<=" | ">=" => {
                    yes.clear();
                    no.clear();
                }
                "null_check" => {
                    if request["negated"] == true {
                        no.clear();
                    } else {
                        no = yes;
                        yes = Vec::new();
                    }
                }
                _ => {}
            }
            Ok(json!({"true":yes,"false":no}))
        }

        "visible" => Ok(json!(visible(request))),

        "source_key" => Ok(json!(source(left))),
        "same_source" => Ok(json!(source(left) == source(right))),
        "ensure_source" => {
            let from = source(left);
            let to = source(right);
            if request["has_expected"] == true && from != to {
                if left["tag"] == "unit" || request["expression_tag"] == "parameter" {
                    return Ok(json!(true));
                }
                return Err(format!("metric source mismatch: {from} vs {to}").into());
            }
            Ok(json!(false))
        }
        "literal_type" => Ok(json!(match request["lua_kind"].as_str().unwrap_or("") {
            "nil" => "null",
            "boolean" => "boolean",
            "number" => "number",
            "string" => "string",
            kind => return Err(format!("unsupported TypeQL literal type {kind}").into()),
        })),
        "ensure_literal" => {
            if request["is_null"] != true
                && !right.is_null()
                && right["kind"] != "any"
                && right["kind"] != left["kind"]
            {
                return Err(format!(
                    "literal type {} is incompatible with expected {}",
                    left["name"].as_str().unwrap_or(""),
                    right["name"].as_str().unwrap_or("")
                )
                .into());
            }
            Ok(Value::Null)
        }
        "scalar" => {
            scalar(left, name)?;
            Ok(Value::Null)
        }
        "kind" => {
            scalar(left, name)?;
            let accepted: Vec<_> = request["accepted"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, v)| **v == true)
                .map(|(k, _)| k.as_str())
                .collect();
            require_kind(
                left["kind"].as_str().unwrap_or(""),
                &accepted,
                left["type_name"].as_str().unwrap_or(""),
                name,
            )?;
            Ok(Value::Null)
        }
        "right_kind" => {
            if request["accepted"][right["kind"].as_str().unwrap_or("")] != true {
                return Err(format!(
                    "{name} received incompatible type {}",
                    right["type_name"].as_str().unwrap_or("")
                )
                .into());
            }
            Ok(Value::Null)
        }
        "compatible" => {
            require_compatible(
                left["kind"].as_str().unwrap_or(""),
                right["kind"].as_str().unwrap_or(""),
                left["type_name"].as_str().unwrap_or(""),
                right["type_name"].as_str().unwrap_or(""),
                name,
            )?;
            Ok(Value::Null)
        }
        method => Err(format!("unknown metric operation {method}").into()),
    }
}

pub(crate) fn require_scalar(
    shape: crate::catalog::MetricShape,
    name: &str,
) -> Result<(), crate::CoreError> {
    if shape == crate::catalog::MetricShape::Scalar {
        Ok(())
    } else {
        Err(format!("{name} expects a scalar metric").into())
    }
}
pub(crate) fn require_kind(
    kind: &str,
    accepted: &[&str],
    dtype: &str,
    name: &str,
) -> Result<(), crate::CoreError> {
    if accepted.contains(&kind) {
        Ok(())
    } else {
        Err(format!("{name} is not available for metric type {dtype}").into())
    }
}
pub(crate) fn require_compatible(
    a: &str,
    b: &str,
    left: &str,
    right: &str,
    name: &str,
) -> Result<(), crate::CoreError> {
    if !matches!(a, "any" | "null") && !matches!(b, "any" | "null") && a != b {
        Err(format!("{name} received incompatible metric types {left} and {right}").into())
    } else {
        Ok(())
    }
}

// The same visibility rule serves scalar API calls and the candidate traversal.
pub(crate) fn visible(request: &Value) -> bool {
    let name = request["name"].as_str().unwrap_or("");
    let imported = &request["imported"];
    !(imported.is_object() && imported[name] != true
        || request["masked"][name] == true
        || request["result_local"] == true
            && request["catalog_members"] != true
            && !request["members"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| v == &Value::Bool(true)))
}

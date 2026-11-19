//! Whole-record transformations over registered metric handles.
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
type Result<T> = std::result::Result<T, crate::CoreError>;
fn collect(id: &Value, seen: &mut HashSet<u64>, out: &mut Vec<Value>) -> Result<()> {
    if !seen.insert(id.as_u64().ok_or("invalid row metric")?) {
        return Ok(());
    }
    let metric = crate::catalog::metric(id)?;
    for field in metric["fields"]
        .as_object()
        .into_iter()
        .flatten()
        .chain(metric["semantic_fields"].as_object().into_iter().flatten())
    {
        collect(field.1, seen, out)?;
    }
    out.push(metric);
    Ok(())
}
pub(crate) fn refine(request: &Value) -> Result<Value> {
    let mut records = Vec::new();
    collect(&request["metric"], &mut HashSet::new(), &mut records)?;
    let scalar_roots: Vec<_> = records
        .iter()
        .filter(|m| m["shape"] == "scalar")
        .map(|m| m["formula"].clone())
        .collect();
    let keys = crate::arena::keys(&scalar_roots)?;
    let mut keys = keys.into_iter();
    let mut semantics = request["semantics"].clone();
    semantics["metrics"]=json!(records.iter().map(|m|json!({"id":m["id"],"shape":m["shape"],"type":m["type"],"nullable":m["nullable"],"key":if m["shape"]=="scalar"{keys.next().unwrap()}else{Value::Null}})).collect::<Vec<_>>());
    semantics["refinements"] = request["refinements"].clone();
    let updates = crate::set_requests::evaluate(&semantics)?;
    let updates = &updates["value"];
    let mut replacements = HashMap::<u64, Value>::new();
    let mut changed = Vec::new();
    for mut metric in records {
        let old = metric["id"].as_u64().unwrap();
        let mut dirty = false;
        for name in ["fields", "semantic_fields"] {
            for (_, id) in metric[name].as_object_mut().into_iter().flatten() {
                if let Some(replacement) = replacements.get(&id.as_u64().unwrap()) {
                    *id = replacement.clone();
                    dirty = true;
                }
            }
        }
        for id in metric["ordered_fields"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if let Some(replacement) = replacements.get(&id.as_u64().unwrap()) {
                *id = replacement.clone();
            }
        }
        let update = &updates[old.to_string()];
        let mut scalar = semantics.clone();
        scalar["method"] = json!("scalar_result");
        scalar["left"] = metric["returns"].clone();
        if update.is_object() {
            scalar["left"] = update["type"].clone();
            scalar["add_null"] = update["nullable"].clone();
            dirty = true;
        }
        if !dirty {
            continue;
        }
        let normalized = crate::set_requests::evaluate(&scalar)?;
        scalar["left"] = normalized["value"]["returns"].clone();
        let parent_ids = metric["parents"].as_array().cloned().unwrap_or_default();
        metric["explicit_returns"] = json!(true);
        metric["nullable"] = normalized["value"]["nullable"].clone();
        let mut response = crate::metric_create::evaluate(
            &json!({"scalar":scalar,"expression":metric["expression"],"formula":metric["formula"],"metric":metric}),
        )?;
        response["parents"] = json!(parent_ids);
        response["shape"] = metric["shape"].clone();
        response["fields"] = metric["fields"].clone();
        response["ordered_fields"] = metric["ordered_fields"].clone();
        response["semantic_fields"] = metric["semantic_fields"].clone();
        replacements.insert(old, response["id"].clone());
        changed.push(json!({"original":old,"metric":response}));
    }
    Ok(
        json!({"root":replacements.get(&request["metric"].as_u64().unwrap()).unwrap_or(&request["metric"]),"changed":changed}),
    )
}
#[derive(serde::Deserialize)]
struct RowView {
    receiver: u64,
    result: u64,
    name: String,
    receiver_type: String,
    #[serde(default)]
    row_fields: bool,
    #[serde(default)]
    public_fields: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    assigned: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    rename: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    drop: Vec<String>,
    #[serde(default)]
    masked: std::collections::BTreeMap<String, bool>,
    imported: Option<std::collections::BTreeMap<String, bool>>,
    #[serde(default)]
    filtered: bool,
}
/// Derive the result interface independently of Lua's lexical visibility.
pub(crate) fn view(request: &Value) -> Result<Value> {
    let r: RowView = serde_json::from_value(request.clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid row view: {e}")))?;
    let previous = crate::catalog::metric(&json!(r.receiver))?;
    let result = crate::catalog::metric(&json!(r.result))?;
    let fields: std::collections::BTreeSet<_> = result["fields"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(n, _)| n.clone())
        .collect();
    let mut hints = std::collections::BTreeMap::new();
    if matches!(
        r.name.as_str(),
        "assign" | "alias" | "drop" | "rename"
    ) {
        for name in fields.iter().chain(
            result["semantic_fields"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(n, _)| n),
        ) {
            if previous["fields"].get(name).is_some()
                || previous["semantic_fields"].get(name).is_some()
            {
                if let Some(t) = r.public_fields.get(name) {
                    hints.insert(name.clone(), t.clone());
                }
            }
        }
        if r.name == "rename" {
            for (old, new) in &r.rename {
                if let Some(t) = r.public_fields.get(old) {
                    hints.insert(new.clone(), t.clone());
                }
            }
        }
        if matches!(r.name.as_str(), "assign" | "alias") {
            hints.extend(r.assigned);
        }
    }
    let action = if r.row_fields && r.name != "filter" {
        match r.name.as_str() {
            "assign" | "rename" | "drop" => "local",
            "alias" | "nest" | "describe" => "inherit",
            _ => "infer",
        }
    } else {
        "view"
    };
    let mut masked = r.masked;
    if action == "local" {
        if r.name == "rename" {
            for old in r.rename.keys() {
                masked.insert(old.clone(), true);
            }
        }
        if r.name == "drop" {
            for name in r.drop {
                masked.insert(name, true);
            }
        }
        for name in &fields {
            masked.remove(name);
        }
    }
    let imported = r.imported.map(|_| {
        fields
            .iter()
            .map(|n| (n.clone(), true))
            .collect::<std::collections::BTreeMap<_, _>>()
    });
    let dtype = r.receiver_type;
    let types = crate::set_requests::evaluate(&json!({"method":"union","left":dtype,"right":"0"}))?;
    Ok(
        json!({"types":types,"action":action,"hints":hints,"masked":masked,"imported":imported,"type":dtype,"filtered":r.filtered}),
    )
}


//! Deterministic response limits. Only the presentation is shortened, never the model.
use serde::{ser::Error, Serialize};
use serde_json::{json, Value};

pub(super) fn serialize<S: serde::Serializer>(
    packet: &impl Serialize,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut output = serde_json::to_value(packet).map_err(S::Error::custom)?;
    apply(&mut output).map_err(S::Error::custom)?;
    output.serialize(serializer)
}

const NODES: usize = 512;
const EDGES: usize = 2048;
pub(super) const BYTES: usize = 2 * 1024 * 1024;
fn collections(value: &mut Value, key: &str, omitted: &mut usize) {
    match value {
        Value::Array(items) => {
            let limit = if matches!(key, "nodes" | "choices" | "containers") {
                NODES
            } else {
                EDGES
            };
            *omitted += items.len().saturating_sub(limit);
            items.truncate(limit);
            for item in items {
                collections(item, "", omitted);
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                collections(value, key, omitted)
            }
        }
        Value::String(text) if text.len() > 16384 => {
            let mut end = 16384;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            *omitted += 1;
        }
        _ => {}
    }
}
fn largest(value: &Value, key: &str, path: &mut Vec<String>, best: &mut (usize, Vec<String>)) {
    let removable = matches!(value,Value::Array(items) if items.len()>1)
        || matches!(
            key,
            "resolutions"
                | "declarations"
                | "identities"
                | "counts"
                | "namespaceTreeCounts"
                | "namespaceMetrics"
        ) && value.as_object().is_some_and(|v| !v.is_empty());
    if removable {
        let size = value.to_string().len();
        if size > best.0 {
            *best = (size, path.clone());
        }
    }
    match value {
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                path.push(index.to_string());
                largest(value, "", path, best);
                path.pop();
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                path.push(key.clone());
                largest(value, key, path, best);
                path.pop();
            }
        }
        _ => {}
    }
}
pub(super) fn apply(value: &mut Value) -> Result<(), crate::CoreError> {
    let original = value.to_string().len();
    let mut omitted = 0;
    collections(value, "", &mut omitted);
    while value.to_string().len() > BYTES - 2048 {
        let mut best = (0, Vec::new());
        largest(value, "", &mut Vec::new(), &mut best);
        if best.1.is_empty() {
            return Err(crate::CoreError::Limit(
                "Explorer response metadata exceeds byte budget".into(),
            ));
        }
        let mut target = &mut *value;
        for key in best.1 {
            target = match target {
                Value::Array(items) => &mut items[key.parse::<usize>().unwrap()],
                Value::Object(fields) => fields.get_mut(&key).unwrap(),
                _ => unreachable!(),
            };
        }
        match target {
            Value::Array(items) => {
                let length = (items.len() / 2).max(1);
                omitted += items.len() - length;
                items.truncate(length);
            }
            Value::Object(fields) => {
                let length = fields.len() / 2;
                let keys: Vec<_> = fields.keys().skip(length).cloned().collect();
                omitted += keys.len();
                for key in keys {
                    fields.remove(&key);
                }
            }
            _ => unreachable!(),
        }
    }
    if omitted > 0 {
        let current = value.to_string().len();
        value["truncation"] = json!({"omitted":omitted,"omittedBytes":original.saturating_sub(current),"maxNodes":NODES,"maxEdges":EDGES,"maxBytes":BYTES});
        if let Some(view) = value.get_mut("view").and_then(Value::as_object_mut) {
            let existing = view.get("omitted").and_then(Value::as_u64).unwrap_or(0);
            view.insert(
                "omitted".into(),
                json!(existing.saturating_add(omitted as u64)),
            );
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_wide_presentations_deterministically_and_preserves_root() {
        let input = json!({"root":"first","nodes":[{"id":"first"}],"edges":(0..5000).map(|i|json!({"id":i,"description":"λ".repeat(2000)})).collect::<Vec<_>>()});
        let mut a = input.clone();
        let mut b = input;
        apply(&mut a).unwrap();
        apply(&mut b).unwrap();
        assert_eq!(a, b);
        assert!(a.to_string().len() <= BYTES);
        assert_eq!(a["nodes"][0]["id"], "first");
        assert!(a["truncation"]["omitted"].as_u64().unwrap() > 0);
    }
}

//! Compare exported graph/description artifacts across storage ID generations.
//! Usage: compare_snapshots BEFORE AFTER REPORT
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

struct Normalizer {
    nodes: HashMap<String, Value>,
    labels: HashMap<String, String>,
    active: HashSet<String>,
    anonymous: regex::Regex,
}
impl Normalizer {
    fn document(value: Value) -> Result<Value, String> {
        let nodes = value["graph"]["nodes"]
            .as_array()
            .ok_or("missing graph nodes")?
            .iter()
            .map(|node| {
                Ok((
                    node["id"]
                        .as_str()
                        .ok_or("missing graph node ID")?
                        .to_owned(),
                    node.clone(),
                ))
            })
            .collect::<Result<_, String>>()?;
        Self {
            nodes,
            labels: HashMap::new(),
            active: HashSet::new(),
            anonymous: regex::Regex::new(r"type:[0-9]+").unwrap(),
        }
        .visit(value, "", false)
    }
    fn label(&mut self, id: &str) -> Result<String, String> {
        if !id
            .strip_prefix("type:")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        {
            return Ok(id.into());
        }
        if let Some(label) = self.labels.get(id) {
            return Ok(label.clone());
        }
        if !self.active.insert(id.into()) {
            return Err(format!(
                "cyclic anonymous type {id}: provide an explicit cycle mapping"
            ));
        }
        let mut node = self
            .nodes
            .get(id)
            .cloned()
            .ok_or_else(|| format!("unknown anonymous type {id}"))?;
        node.as_object_mut()
            .ok_or("invalid graph node")?
            .remove("id");
        let shape = self.visit(node, "", false)?;
        let label = format!(
            "anonymous:{:x}",
            Sha256::digest(serde_json::to_vec(&shape).map_err(|e| e.to_string())?)
        );
        self.active.remove(id);
        self.labels.insert(id.into(), label.clone());
        Ok(label)
    }
    fn visit(&mut self, value: Value, field: &str, sort_parts: bool) -> Result<Value, String> {
        Ok(match value {
            Value::String(value) => {
                if matches!(field, "literal" | "value" | "code" | "description" | "name") {
                    Value::String(value)
                } else if self.nodes.contains_key(&value) {
                    Value::String(self.label(&value)?)
                } else if field == "id" {
                    let matches: Vec<_> = self
                        .anonymous
                        .find_iter(&value)
                        .map(|m| (m.start(), m.end()))
                        .collect();
                    let mut result = String::new();
                    let mut offset = 0;
                    for (start, end) in matches {
                        result.push_str(&value[offset..start]);
                        result.push_str(&self.label(&value[start..end])?);
                        offset = end;
                    }
                    result.push_str(&value[offset..]);
                    Value::String(result)
                } else {
                    Value::String(value)
                }
            }
            Value::Array(values) => {
                let mut values = values
                    .into_iter()
                    .map(|value| self.visit(value, field, false))
                    .collect::<Result<Vec<_>, _>>()?;
                if sort_parts
                    || matches!(
                        field,
                        "nodes"
                            | "edges"
                            | "typeEdges"
                            | "namespaces"
                            | "exports"
                            | "aliases"
                            | "declarations"
                            | "metrics"
                            | "functions"
                            | "commonFunctions"
                            | "types"
                            | "alternatives"
                            | "related"
                            | "broader"
                            | "narrower"
                            | "same"
                            | "overlapping"
                            | "scopeGroups"
                            | "sourceFiles"
                            | "nameAliases"
                    )
                {
                    values.sort_by_cached_key(Value::to_string);
                }
                Value::Array(values)
            }
            Value::Object(values) => {
                let unordered_parts = matches!(
                    values
                        .get("kind")
                        .or_else(|| values.get("tag"))
                        .and_then(Value::as_str),
                    Some("union" | "intersection")
                );
                let values: BTreeMap<_, _> = values
                    .into_iter()
                    .filter(|(key, _)| key != "semanticId" && key != "version")
                    .collect();
                let mut result = Map::new();
                for (key, value) in values {
                    let value = self.visit(value, &key, key == "parts" && unordered_parts)?;
                    result.insert(key, value);
                }
                Value::Object(result)
            }
            value => value,
        })
    }
}
fn differences(a: &Value, b: &Value, path: &str, output: &mut Vec<Value>) {
    if a == b || output.len() >= 100 {
        return;
    }
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
            for key in keys {
                differences(
                    a.get(key).unwrap_or(&Value::Null),
                    b.get(key).unwrap_or(&Value::Null),
                    &format!("{path}/{key}"),
                    output,
                );
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for index in 0..a.len().max(b.len()) {
                differences(
                    a.get(index).unwrap_or(&Value::Null),
                    b.get(index).unwrap_or(&Value::Null),
                    &format!("{path}/{index}"),
                    output,
                );
            }
        }
        _ => output.push(json!({"path":path,"before":a,"after":b})),
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 3 {
        return Err("usage: compare_snapshots BEFORE AFTER REPORT".into());
    }
    let before = Normalizer::document(serde_json::from_slice(&std::fs::read(&args[0])?)?)?;
    let after = Normalizer::document(serde_json::from_slice(&std::fs::read(&args[1])?)?)?;
    let mut diff = Vec::new();
    differences(&before, &after, "", &mut diff);
    let equal = before == after;
    let report = json!({"equal":equal,"method":"Remove semanticId/version tokens, map anonymous type IDs by full structural SHA-256, sort named unordered collections and union/intersection parts; preserve ordered arguments/projections/fields and all literal values.","before":args[0].to_string_lossy(),"after":args[1].to_string_lossy(),"differences":diff,"difference_limit":100});
    std::fs::write(&args[2], serde_json::to_vec_pretty(&report)?)?;
    println!(
        "{}",
        json!({"equal":equal,"differences":diff.len(),"report":args[2].to_string_lossy()})
    );
    if !equal {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn normalize(value: Value) -> Value {
        Normalizer::document(json!({"graph":{"nodes":[]},"description":value})).unwrap()
    }
    #[test]
    fn comparison_preserves_argument_order_and_literal_values() {
        assert_ne!(
            normalize(json!({"arguments":[1,2]})),
            normalize(json!({"arguments":[2,1]}))
        );
        assert_ne!(
            normalize(json!({"value":false})),
            normalize(json!({"value":null}))
        );
        assert_eq!(
            normalize(json!({"kind":"union","parts":["a","b"]})),
            normalize(json!({"kind":"union","parts":["b","a"]}))
        );
        let document = |literal: &str| json!({"graph":{"nodes":[{"id":"type:1","kind":"literal","literal":7},{"id":"type:2","kind":"literal","literal":7}]},"description":{"literal":literal}});
        assert_ne!(
            Normalizer::document(document("type:1")).unwrap(),
            Normalizer::document(document("type:2")).unwrap()
        );
    }
}

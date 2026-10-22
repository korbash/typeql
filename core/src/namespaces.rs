//! Namespace ownership, inheritance, import cycles and alias precedence.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
#[derive(Clone, Deserialize, Serialize)]
struct Entry {
    value: usize,
    name: String,
    namespace: String,
    path: String,
    #[serde(default)]
    semantic_id: String,
}
#[derive(Deserialize)]
struct Space {
    name: String,
    #[serde(default)]
    imports: Vec<String>,
    #[serde(default)]
    entries: Vec<Entry>,
}
#[derive(Default)]
struct Index {
    resolved: HashMap<String, BTreeMap<String, Vec<Entry>>>,
    active: HashSet<String>,
    owned: BTreeMap<String, Vec<Entry>>,
    scoped: BTreeMap<String, Vec<Entry>>,
    index: BTreeMap<usize, Vec<Entry>>,
}
impl Index {
    fn resolve(
        &mut self,
        name: &str,
        spaces: &HashMap<&str, &Space>,
    ) -> Result<BTreeMap<String, Vec<Entry>>, crate::CoreError> {
        if let Some(result) = self.resolved.get(name) {
            return Ok(result.clone());
        }
        if !self.active.insert(name.into()) {
            return Err(format!("cyclic namespace import {name}").into());
        }
        let space = spaces
            .get(name)
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown namespace {name}")))?;
        let mut inherited = BTreeMap::new();
        for dependency in &space.imports {
            for (id, entries) in self.resolve(dependency, spaces)? {
                inherited.entry(id).or_insert(entries);
            }
        }
        let mut all = inherited.clone();
        let (mut own, mut scoped) = (Vec::new(), Vec::new());
        for entry in &space.entries {
            let owners = if let Some(owners) = inherited.get(&entry.semantic_id) {
                owners.clone()
            } else {
                own.push(entry.clone());
                all.entry(entry.semantic_id.clone())
                    .or_default()
                    .push(entry.clone());
                vec![entry.clone()]
            };
            for owner in owners {
                let mut selected = owner.clone();
                selected.value = entry.value;
                scoped.push(selected);
                self.index.entry(entry.value).or_default().push(owner);
            }
        }
        self.owned.insert(name.into(), own);
        self.scoped.insert(name.into(), scoped);
        self.active.remove(name);
        self.resolved.insert(name.into(), all.clone());
        Ok(all)
    }
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    match request["method"].as_str().unwrap_or("") {
        "index" | "imports" => {
            let spaces: Vec<Space> =
                serde_json::from_value(request["spaces"].clone()).map_err(|e| {
                    crate::CoreError::Invalid(format!("invalid namespace catalog: {e}"))
                })?;
            let by_name: HashMap<_, _> = spaces.iter().map(|s| (s.name.as_str(), s)).collect();
            let mut index = Index::default();
            for space in &spaces {
                index.resolve(&space.name, &by_name)?;
            }
            if request["method"] == "imports" {
                let imports: BTreeMap<_, _> = spaces
                    .iter()
                    .map(|s| {
                        let mut seen = HashSet::new();
                        (
                            s.name.clone(),
                            s.imports
                                .iter()
                                .filter(|n| seen.insert(*n))
                                .cloned()
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect();
                return Ok(json!(imports));
            }
            Ok(json!({"index":index.index,"owned":index.owned,"scoped":index.scoped}))
        }
        "expand" => {
            let nodes: HashMap<usize, Vec<usize>> = request["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| {
                    (
                        v["id"].as_u64().unwrap_or(0) as usize,
                        v["dependencies"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_u64)
                            .map(|v| v as usize)
                            .collect(),
                    )
                })
                .collect();
            let mut result = Vec::new();
            let mut seen = HashSet::new();
            for root in request["roots"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
            {
                if seen.insert(root as usize) {
                    result.push(root as usize);
                }
            }
            let mut index = 0;
            while index < result.len() {
                for &dependency in nodes.get(&result[index]).ok_or("unknown namespace root")? {
                    if seen.insert(dependency) {
                        result.push(dependency);
                    }
                }
                index += 1;
            }
            Ok(json!(result))
        }
        "aliases" => {
            let id = request["semantic_id"].as_str().unwrap_or("");
            let mut seen = HashSet::new();
            let mut result = Vec::new();
            for entry in request["entries"].as_array().into_iter().flatten() {
                let path = entry["path"].as_str().unwrap_or("");
                if entry["semantic_id"] == id && seen.insert(path.to_owned()) {
                    result.push(entry.clone());
                }
            }
            result.sort_by_key(|v| v["priority"].as_u64().unwrap_or(u64::MAX));
            Ok(json!(result))
        }
        method => Err(format!("unknown namespace operation {method}").into()),
    }
}

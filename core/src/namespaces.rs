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
    #[serde(default)]
    exports: Vec<Value>,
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
fn definition(id: u64) -> Result<Value, crate::CoreError> {
    crate::context::with(|c| c.store.read_definition(id))
}
fn handle(value: &Value) -> Result<u64, crate::CoreError> {
    value
        .as_u64()
        .ok_or_else(|| "missing namespace object".into())
}
fn dimension_key(id: u64) -> Result<String, crate::CoreError> {
    let value = definition(id)?;
    let dtype = if let Some(id) = value["owner"]["dtype"].as_u64() {
        definition(id)?
    } else {
        value
    };
    dtype["key"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "missing namespace dimension".into())
}
/// Namespace equivalence uses the canonical metric and formula already in the
/// engine. Neither a Lua facade's object address nor its display name is a key.
fn semantic_id(id: u64) -> Result<String, crate::CoreError> {
    let value = definition(id)?;
    if value["kind"] == "Function" {
        return Ok(format!(
            "function:{}",
            value["native_id"].as_u64().unwrap_or(id)
        ));
    }
    let (dtype, domain, metric, domain_object) = if value["kind"] == "Dimension" {
        let dtype = dimension_key(id)?;
        let Some(row) = value["owner"]["value"].as_u64() else {
            return Ok(format!("type:{dtype}"));
        };
        (
            dtype.clone(),
            dtype,
            handle(&definition(row)?["native_id"])?,
            value["owner"]["dtype"].as_u64().or(Some(id)),
        )
    } else if value["kind"] == "Expression" {
        let syntax = &value["syntax"];
        let dtype = dimension_key(handle(&syntax["dtype"])?)?;
        let domain = syntax["domain"]
            .as_u64()
            .or_else(|| syntax["source"].as_u64());
        (
            dtype.clone(),
            domain.map(dimension_key).transpose()?.unwrap_or(dtype),
            handle(&syntax["value"])?,
            domain,
        )
    } else {
        return Err("namespace member has no semantic value".into());
    };
    let metric = crate::context::with(|c| c.catalog.borrow().metrics.get(&metric))?
        .ok_or("unknown namespace metric")?;
    let root = metric
        .formula
        .or(metric.expression)
        .ok_or("missing namespace formula")?;
    let mut source_chain = Vec::new();
    let mut source = Some(metric.source_id);
    let mut seen = HashSet::new();
    while let Some(id) = source {
        if !seen.insert(id) {
            break;
        }
        let record = crate::context::with(|c| c.catalog.borrow().sources.get(id))?;
        source_chain.push(json!({"tag":record.data.tag,"key":record.data.key,"id":record.data.id}));
        source = record.input;
    }
    let mut domain_chain = Vec::new();
    let mut key = domain.clone();
    let mut view = domain_object.map(definition).transpose()?;
    let mut seen = HashSet::new();
    while !key.is_empty() && seen.insert(key.clone()) {
        let node = crate::context::with_sets(|e| e.node(&key))?;
        domain_chain.push(
            json!({"key":key,"filtered":view.as_ref().is_some_and(|v| v["filtered"] == true)}),
        );
        let parent = view.as_ref().and_then(|v| {
            v["shape"]["parent"]
                .as_u64()
                .or_else(|| v["metadata"]["parent"].as_u64())
        });
        view = parent.map(definition).transpose()?;
        key = view
            .as_ref()
            .and_then(|v| v["key"].as_str())
            .unwrap_or(&node.parent)
            .into();
    }
    let result = crate::execute_operation(
        json!({"operation":"expressions","method":"semantic_id","domain":domain,"type":dtype,
        "source_chain":source_chain,"domain_chain":domain_chain,
        "graph":{"version":1,"arena":true,"plans":[],"expression_roots":[root],"source":{"tag":"unit"}}}),
    )?;
    result["values"][0]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "missing namespace semantic identity".into())
}
/// Consume the executor's published declarations, rather than republishing a
/// growing Lua catalog to perform the same namespace resolution a second time.
fn project_spaces(project: u64) -> Result<Value, crate::CoreError> {
    let project = definition(project)?;
    let mut spaces = Vec::new();
    for name in project["namespace_order"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let namespace = definition(handle(&project["namespaces"][format!("s:{name}")])?)?;
        let mut entries = Vec::new();
        let mut exports = Vec::new();
        for (key, value) in namespace["members"].as_object().into_iter().flatten() {
            let value = handle(value)?;
            let exported = definition(value)?;
            let path = format!("namespaces.{name}.{}", key.trim_start_matches("s:"));
            let location = &namespace["definitions"][key.trim_start_matches("s:")];
            exports.push(json!({"value":value,"name":key.trim_start_matches("s:"),"namespace":name,"path":path,
                "definition":{"path":location["path"],"line":location["line"]}}));
            let mut declarations = Vec::new();
            if exported["syntax"]["declaration"] == true {
                declarations.push((value, path.clone()));
            }
            for value in exported["owner"]["catalog"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
            {
                let member = definition(value)?;
                if member["syntax"]["declaration"] == true {
                    let member_name = member["syntax"]["name"]
                        .as_str()
                        .ok_or("missing metric name")?;
                    declarations.push((value, format!("{path}.{member_name}")));
                }
            }
            for (value, path) in declarations {
                entries.push(json!({"value":value,"name":path.rsplit('.').next(),"namespace":name,"path":path,"semantic_id":semantic_id(value)?}));
            }
        }
        spaces.push(
            json!({"name":name,"imports":namespace["imports"],"entries":entries,"exports":exports}),
        );
    }
    Ok(json!(spaces))
}

fn semantic_value(value: &Value) -> Result<String, crate::CoreError> {
    if let Some(key) = value.as_str() {
        return Ok(format!("type:{key}"));
    }
    semantic_id(handle(value)?)
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    match request["method"].as_str().unwrap_or("") {
        "semantic_id" => Ok(json!(semantic_value(&request["value"])?)),
        "semantic_ids" => Ok(json!(request["values"]
            .as_array()
            .ok_or("missing namespace values")?
            .iter()
            .map(semantic_value)
            .collect::<Result<Vec<_>, crate::CoreError>>()?)),
        "project_index" => evaluate(
            &json!({"method":"index","spaces":project_spaces(handle(&request["project"])?)?}),
        ),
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
            let mut direct = BTreeMap::<u64, Vec<Value>>::new();
            for space in &spaces {
                for entry in &space.exports {
                    let mut entry = entry.clone();
                    let id = handle(&entry["value"])?;
                    entry.as_object_mut().unwrap().remove("value");
                    direct.entry(id).or_default().push(entry);
                }
            }
            let mut metadata = BTreeMap::<u64, Vec<Value>>::new();
            for (&id, entries) in &index.index {
                metadata.insert(
                    id as u64,
                    serde_json::to_value(entries)
                        .map_err(|e| crate::CoreError::Internal(e.to_string()))?
                        .as_array()
                        .unwrap()
                        .clone(),
                );
            }
            for (id, entries) in direct {
                metadata.entry(id).or_insert(entries);
            }
            for entries in metadata.values_mut() {
                let mut seen = HashSet::new();
                entries
                    .retain(|entry| seen.insert(entry["path"].as_str().unwrap_or("").to_owned()));
            }
            Ok(
                json!({"index":index.index,"owned":index.owned,"scoped":index.scoped,"metadata":metadata}),
            )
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

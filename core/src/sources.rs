//! One source record per semantic key. Runtime handles are aliases; nested
//! sources are ID links, expanded only when emitting a closed graph or response.
use crate::catalog::Source;
use serde_json::{json, Value};
pub(crate) fn filtered_key(base: &str, predicate: usize) -> Result<String> {
    let keys = crate::arena::keys(&[json!(predicate)])?;
    Ok(format!(
        "{base}:defined:{}",
        keys[0].as_str().ok_or("invalid filter key")?
    ))
}
use std::collections::{HashMap, HashSet};
pub(crate) type Id = u64;
type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Record {
    // Child declarations have been removed from this body and replaced by IDs.
    pub data: Source,
    pub input: Option<Id>,
    pub alternatives: Vec<Id>,
    pub branches: Vec<Id>,
}
pub(crate) struct Registry {
    records: crate::storage::ObjectMap<Id, Record>,
    keys: crate::storage::IdIndex<String>,
    runtimes: HashMap<u64, Id>,
    revisions: HashMap<Id, u64>,
    revision_inputs: HashMap<Id, Vec<(Id, u64)>>,
    pub registrations: u64,
    pub semantic_epoch: u64,
    pub expansions: std::cell::Cell<u64>,
}
impl Default for Registry {
    fn default() -> Self {
        Self::new(crate::storage::Store::memory().expect("source store"))
    }
}
impl Registry {
    pub(crate) fn new(store: std::rc::Rc<crate::storage::Store>) -> Self {
        Self {
            records: crate::storage::ObjectMap::new(
                std::rc::Rc::clone(&store),
                crate::storage::Role::Source,
            ),
            keys: crate::storage::IdIndex::new(store, crate::storage::Role::SourceKey),
            runtimes: HashMap::new(),
            revisions: HashMap::new(),
            revision_inputs: HashMap::new(),
            registrations: 0,
            semantic_epoch: 0,
            expansions: std::cell::Cell::new(0),
        }
    }
    pub(crate) fn insert_view(&mut self, mut data: Source) -> Result<Id> {
        let input = data
            .input
            .take()
            .map(|value| self.insert_view(*value))
            .transpose()?;
        let alternatives = std::mem::take(&mut data.alternatives)
            .into_iter()
            .map(|value| self.insert_view(value))
            .collect::<Result<Vec<_>>>()?;
        let branches = std::mem::take(&mut data.branches)
            .into_iter()
            .map(|value| self.insert_view(value))
            .collect::<Result<Vec<_>>>()?;
        let id = crate::context::with(|c| c.view_id());
        self.records.insert_ephemeral(
            id,
            Record {
                data,
                input,
                alternatives,
                branches,
            },
        );
        Ok(id)
    }
    fn put_record(&mut self, id: Id, record: Record) -> Result<()> {
        if self
            .records
            .get(&id)?
            .as_ref()
            .is_some_and(|old| old != &record)
        {
            self.semantic_epoch = self.semantic_epoch.wrapping_add(1);
        }
        self.records.insert(id, record)
    }
    fn set_runtime(&mut self, runtime: u64, id: Id) {
        if self
            .runtimes
            .insert(runtime, id)
            .is_some_and(|old| old != id)
        {
            self.semantic_epoch = self.semantic_epoch.wrapping_add(1);
        }
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        self.records.flush()
    }
    pub(crate) fn clear_decoded(&mut self) {
        self.records.clear_decoded();
        self.keys.clear_decoded();
    }
    pub(crate) fn reset_runtime(&mut self) {
        self.runtimes.clear();
        self.revisions.clear();
        self.revision_inputs.clear();
        self.semantic_epoch = self.semantic_epoch.wrapping_add(1);
    }
    pub(crate) fn runtime_id(&self, runtime: u64) -> Result<Id> {
        self.runtimes
            .get(&runtime)
            .copied()
            .ok_or(crate::CoreError::Invalid(
                "unknown source runtime handle".into(),
            ))
    }
    pub(crate) fn handle(&self, id: Id) -> Value {
        // Runtime aliases can outlive weak Lua objects. A canonical source ID
        // cannot identify an arbitrary live Lua occurrence of that source.
        json!({"source_id":id})
    }
    pub(crate) fn snapshot(&self, source: &Source) -> Result<Id> {
        let mut data = source.clone();
        let input = data.input.take().map(|s| self.snapshot(&s)).transpose()?;
        let alternatives = std::mem::take(&mut data.alternatives)
            .iter()
            .map(|s| self.snapshot(s))
            .collect::<Result<Vec<_>>>()?;
        let branches = std::mem::take(&mut data.branches)
            .iter()
            .map(|s| self.snapshot(s))
            .collect::<Result<Vec<_>>>()?;
        let record = Record {
            data,
            input,
            alternatives,
            branches,
        };
        if let Some(id) = self.keys.get(&Self::semantic_key(&record.data))? {
            if self.records.get(&id)?.as_ref() == Some(&record) {
                return Ok(id);
            }
        }
        self.records.intern(&record)
    }
    pub(crate) fn len(&self) -> Result<usize> {
        self.records.len()
    }
    fn semantic_key(source: &Source) -> String {
        if source.tag == "unit" {
            "unit".into()
        } else if let Some(id) = source.id {
            format!("plan:{id}")
        } else {
            source.key.clone().unwrap_or_else(|| "unknown".into())
        }
    }
    pub(crate) fn register(&mut self, value: &Value) -> Result<Id> {
        let source = serde_json::from_value(value.clone())
            .map_err(|e| crate::CoreError::Invalid(format!("invalid source declaration: {e}")))?;
        self.intern(source)
    }
    fn intern(&mut self, mut source: Source) -> Result<Id> {
        let key = Self::semantic_key(&source);
        let input = source.input.take().map(|s| self.intern(*s)).transpose()?;
        let alternatives = std::mem::take(&mut source.alternatives)
            .into_iter()
            .map(|s| self.intern(s))
            .collect::<Result<_>>()?;
        let branches = std::mem::take(&mut source.branches)
            .into_iter()
            .map(|s| self.intern(s))
            .collect::<Result<_>>()?;
        let id = self.keys.get_or_allocate(key)?;
        let record = Record {
            data: source,
            input,
            alternatives,
            branches,
        };
        self.registrations += 1;
        self.revisions.remove(&id);
        if self.records.get(&id)?.as_ref() != Some(&record) {
            self.put_record(id, record)?;
        }
        Ok(id)
    }
    pub(crate) fn update(&mut self, updates: &Value) -> Result<()> {
        for update in updates.as_array().into_iter().flatten() {
            let handle = &update["handle"];
            let runtime = handle["_runtime"]
                .as_u64()
                .ok_or("missing source runtime")?;
            let revision = handle["_revision"]
                .as_u64()
                .ok_or("missing source revision")?;
            let data: Source = serde_json::from_value(update["data"].clone())
                .map_err(|e| crate::CoreError::Invalid(format!("invalid source update: {e}")))?;
            let input = if update["input"].is_object() {
                Some(self.bind(&update["input"], None)?)
            } else {
                None
            };
            let mut children = [Vec::new(), Vec::new()];
            for (i, name) in ["alternatives", "branches"].iter().enumerate() {
                for child in update[name].as_array().into_iter().flatten() {
                    children[i].push(self.bind(child, None)?);
                }
            }
            let key = Self::semantic_key(&data);
            let id = self.keys.get_or_allocate(key)?;
            let mut expected = Vec::new();
            if let Some(input) = input {
                if update["input"]["source_id"].is_null() {
                    expected.push((
                        input,
                        update["input"]["_revision"]
                            .as_u64()
                            .ok_or("missing child source revision")?,
                    ));
                }
            }
            for (i, name) in ["alternatives", "branches"].iter().enumerate() {
                for (child, handle) in children[i]
                    .iter()
                    .zip(update[name].as_array().into_iter().flatten())
                {
                    if handle["source_id"].is_null() {
                        expected.push((
                            *child,
                            handle["_revision"]
                                .as_u64()
                                .ok_or("missing child source revision")?,
                        ));
                    }
                }
            }
            self.revision_inputs.insert(id, expected);
            self.put_record(
                id,
                Record {
                    data,
                    input,
                    alternatives: std::mem::take(&mut children[0]),
                    branches: std::mem::take(&mut children[1]),
                },
            )?;
            self.set_runtime(runtime, id);
            self.revisions.insert(id, revision);
            self.registrations += 1;
        }
        Ok(())
    }
    pub(crate) fn insert_record(&mut self, record: Record) -> Result<Id> {
        let key = Self::semantic_key(&record.data);
        let id = self.keys.get_or_allocate(key)?;
        // A native change must be acknowledged by a Lua declaration before its
        // versioned runtime handle can be used again.
        self.revisions.remove(&id);
        self.put_record(id, record)?;
        self.registrations += 1;
        Ok(id)
    }
    fn current(&self, id: Id, revision: u64, seen: &mut HashSet<Id>) -> bool {
        if self.revisions.get(&id) != Some(&revision) {
            return false;
        }
        if !seen.insert(id) {
            return true;
        }
        self.revision_inputs
            .get(&id)
            .into_iter()
            .flatten()
            .all(|(child, version)| self.current(*child, *version, seen))
    }
    pub(crate) fn bind(&mut self, handle: &Value, data: Option<&Value>) -> Result<Id> {
        if let Some(id) = handle["source_id"].as_u64() {
            self.get(id)?;
            return Ok(id);
        }
        let runtime = handle["_runtime"].as_u64();
        let id = if let Some(data) = data.filter(|v| v.is_object()) {
            self.register(data)?
        } else if let Some(runtime) = runtime {
            *self
                .runtimes
                .get(&runtime)
                .ok_or("missing metric source declaration")?
        } else {
            let source: Source = serde_json::from_value(handle.clone())
                .map_err(|e| crate::CoreError::Invalid(format!("invalid source handle: {e}")))?;
            let key = Self::semantic_key(&source);
            match self.keys.get(&key)? {
                Some(id) => id,
                None => self.intern(source)?,
            }
        };
        if data.is_none() {
            if let Some(revision) = handle["_revision"].as_u64() {
                if !self.current(id, revision, &mut HashSet::new()) {
                    return Err("stale source handle; resend declaration".into());
                }
            }
        }
        if let Some(runtime) = runtime {
            self.set_runtime(runtime, id);
        }
        Ok(id)
    }
    pub(crate) fn bind_id(&mut self, handle: &Value, id: Id) -> Result<()> {
        self.get(id)?;
        let runtime = handle["_runtime"]
            .as_u64()
            .ok_or("missing source runtime")?;
        self.set_runtime(runtime, id);
        Ok(())
    }
    pub(crate) fn get(&self, id: Id) -> Result<Record> {
        self.records
            .get(&id)?
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown canonical source {id}")))
    }
    pub(crate) fn key(&self, id: Id) -> Result<String> {
        Ok(Self::semantic_key(&self.get(id)?.data))
    }
    pub(crate) fn runtime(&self, id: u64) -> Result<Value> {
        self.expand(
            *self
                .runtimes
                .get(&id)
                .ok_or("unknown source runtime handle")?,
        )
    }
    pub(crate) fn runtime_record(&self, runtime: u64) -> Result<Record> {
        self.get(
            *self
                .runtimes
                .get(&runtime)
                .ok_or("unknown source runtime handle")?,
        )
    }
    /// Resolve a source for a newly registered formula, without a JSON roundtrip.
    pub(crate) fn runtime_typed(&self, runtime: u64) -> Result<Source> {
        fn visit(registry: &Registry, id: Id, active: &mut HashSet<Id>) -> Result<Source> {
            if !active.insert(id) {
                return Err("cyclic source declaration".into());
            }
            let record = registry.get(id)?;
            let mut source = record.data.clone();
            source.input = record
                .input
                .map(|id| visit(registry, id, active).map(Box::new))
                .transpose()?;
            source.alternatives = record
                .alternatives
                .iter()
                .map(|id| visit(registry, *id, active))
                .collect::<Result<_>>()?;
            source.branches = record
                .branches
                .iter()
                .map(|id| visit(registry, *id, active))
                .collect::<Result<_>>()?;
            active.remove(&id);
            Ok(source)
        }
        visit(
            self,
            *self
                .runtimes
                .get(&runtime)
                .ok_or("unknown source runtime handle")?,
            &mut HashSet::new(),
        )
    }
    pub(crate) fn expand(&self, id: Id) -> Result<Value> {
        self.expansions.set(self.expansions.get() + 1);
        fn visit(registry: &Registry, id: Id, active: &mut HashSet<Id>) -> Result<Value> {
            if !active.insert(id) {
                return Err("cyclic source declaration".into());
            }
            let record = registry.get(id)?;
            let mut value = serde_json::to_value(&record.data)
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
            if let Some(input) = record.input {
                value["input"] = visit(registry, input, active)?;
            }
            for (key, ids) in [
                ("alternatives", &record.alternatives),
                ("branches", &record.branches),
            ] {
                value[key] = json!(ids
                    .iter()
                    .map(|id| visit(registry, *id, active))
                    .collect::<Result<Vec<_>>>()?);
            }
            active.remove(&id);
            Ok(value)
        }
        visit(self, id, &mut HashSet::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_and_nested_sources_share_records_and_preserve_metadata() {
        let mut registry = Registry::default();
        let data = json!({"tag":"group","key":"group:a","input":{"tag":"plan","id":7,"dependency_tag":"filter","conditions":[8]},
            "dimensions":[9],"dimension_metrics":[10],"dimension_filter":11,"key_names":{"axis":1},"custom":{"flag":false,"empty":[]}});
        let first = registry
            .bind(&json!({"_runtime":100}), Some(&data))
            .unwrap();
        let second = registry
            .bind(&json!({"_runtime":101}), Some(&data))
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(registry.records.len().unwrap(), 2);
        assert!(registry.get(first).unwrap().data.input.is_none());
        assert_eq!(
            registry.runtime(100).unwrap(),
            registry.runtime(101).unwrap()
        );
        let expanded = registry.expand(first).unwrap();
        for key in [
            "dimensions",
            "dimension_metrics",
            "dimension_filter",
            "key_names",
            "custom",
        ] {
            assert_eq!(expanded[key], data[key]);
        }
        registry
            .register(&json!({"tag":"plan","id":7,"dependency_tag":"filter","conditions":[12]}))
            .unwrap();
        assert_eq!(
            registry.runtime(100).unwrap()["input"]["conditions"],
            json!([12])
        );
        assert_eq!(registry.records.len().unwrap(), 2);
        assert!(registry.runtime(999).is_err());
    }
    #[test]
    fn cyclic_source_expansion_returns_an_error() {
        let mut registry = Registry::default();
        let id = registry
            .register(&json!({"tag":"group","key":"cycle","input":{"tag":"group","key":"cycle"}}))
            .unwrap();
        assert!(registry
            .expand(id)
            .unwrap_err()
            .to_string()
            .contains("cyclic"));
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    #[test]
    fn runtime_groups_keep_native_source_links_without_lua_revisions() {
        let mut registry = Registry::default();
        let source = registry
            .register(&json!({"tag":"plan","id":7,"dependency_tag":"table"}))
            .unwrap();
        let group = json!({"_runtime":101,"_revision":1});
        registry.update(&json!([{"handle":group,"data":{"tag":"group","key":"native-group"},"input":{"source_id":source}}])).unwrap();
        let id = registry.bind(&group, None).unwrap();
        assert_eq!(registry.get(id).unwrap().input, Some(source));
        registry
            .register(&json!({"tag":"plan","id":7,"dependency_tag":"table","conditions":[8]}))
            .unwrap();
        assert_eq!(registry.bind(&group, None).unwrap(), id);
        assert_eq!(
            registry.expand(id).unwrap()["input"]["conditions"],
            json!([8])
        );
    }
    #[test]
    fn versioned_handles_require_current_canonical_records_and_fresh_contexts() {
        let mut registry = Registry::default();
        let first = json!({"_runtime":101,"_revision":1});
        let child = json!({"_runtime":102,"_revision":2});
        registry
            .update(&json!([
                {"handle":child,"data":{"tag":"filter","key":"child","conditions":[7]}},
                {"handle":first,"data":{"tag":"group","key":"parent"},"input":child}
            ]))
            .unwrap();
        let id = registry.bind(&first, None).unwrap();
        assert_eq!(
            registry.expand(id).unwrap()["input"]["conditions"],
            json!([7])
        );
        let alias = json!({"_runtime":103,"_revision":3});
        registry.update(&json!([{"handle":alias,"data":{"tag":"group","key":"parent","dimensions":[9]},"input":child}])).unwrap();
        assert!(registry
            .bind(&first, None)
            .unwrap_err()
            .to_string()
            .contains("stale"));
        assert_eq!(registry.bind(&alias, None).unwrap(), id);
        assert!(Registry::default().bind(&alias, None).is_err());
        let updated = json!({"_runtime":102,"_revision":4});
        registry
            .update(
                &json!([{"handle":updated,"data":{"tag":"filter","key":"child","conditions":[8]}}]),
            )
            .unwrap();
        assert_eq!(
            registry.expand(id).unwrap()["input"]["conditions"],
            json!([8])
        );
        assert!(registry
            .bind(&child, None)
            .unwrap_err()
            .to_string()
            .contains("stale"));
    }
}

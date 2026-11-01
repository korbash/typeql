//! The stale set belongs to the model, never to one calculation task.
//! Recipes retain their last body so interruption cannot lose pending work.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
pub(super) const OUTPUTS: MultimapTableDefinition<u64, u64> =
    MultimapTableDefinition::new("calculation.outputs");
pub(super) const ERRORS: TableDefinition<(u64, &str), &[u8]> =
    TableDefinition::new("calculation.errors");
#[derive(Serialize, Deserialize)]
pub(super) struct Failure {
    message: String,
    fingerprint: String,
    #[serde(default)]
    pub(super) inputs: serde_json::Value,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkKind {
    All,
    Construction,
}

fn arguments(value: &serde_json::Value, ids: &mut Vec<u64>) {
    if value["kind"] == "Object" {
        if let Some(id) = value["value"].as_u64() {
            ids.push(id);
        }
    } else if matches!(value["kind"].as_str(), Some("Map" | "List")) {
        match &value["value"] {
            serde_json::Value::Array(items) => {
                for item in items {
                    arguments(item, ids);
                }
            }
            serde_json::Value::Object(items) => {
                for item in items.values() {
                    arguments(item, ids);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    fn save(db: &Store, body: Value, deps: &[u64]) -> u64 {
        let id = db.allocate().unwrap();
        db.evaluate(&json!({"method":"definition_put","id":id,"definition":body}))
            .unwrap();
        db.extend_dependencies(id, deps).unwrap();
        id
    }
    fn application(db: &Store, function: u64, result: u64, argument: u64) -> u64 {
        save(
            db,
            json!({"kind":"Application","function_id":function,"result":result,"arguments":[{"kind":"Object","value":argument}]}),
            &[function, argument],
        )
    }
    fn function(db: &Store, path: &str) -> u64 {
        save(
            db,
            json!({"kind":"Function","path":path,"selector":"run","line":1,"last":1,"parameters":[],"vararg":false,"documentation":{}}),
            &[],
        )
    }
    #[test]
    fn construction_selection_preserves_dependencies_from_other_work_kinds() {
        let db = Store::memory().unwrap();
        let ordinary = function(&db, "ordinary.lua");
        let constructor = save(
            &db,
            json!({"kind":"Function","module_callable":true,"path":"constructor.lua","selector":"run","line":1,"last":1,"parameters":[],"vararg":false,"documentation":{}}),
            &[],
        );
        let a = save(&db, json!({"kind":"Group","members":{}}), &[ordinary]);
        let b = save(&db, json!({"kind":"Group","members":{}}), &[constructor]);
        let before = application(&db, ordinary, a, ordinary);
        let after = application(&db, constructor, b, a);
        db.invalidate(&[ordinary, constructor]).unwrap();
        let selected = db.select_work(WorkKind::Construction).unwrap();
        assert_eq!(selected["applications"].as_array().unwrap().len(), 1);
        assert_eq!(selected["applications"][0]["id"], after);
        assert_eq!(selected["applications"][0]["requires"], json!([before]));
    }
    #[test]
    fn construction_selection_leaves_ordinary_cycles_to_their_own_phase() {
        let db = Store::memory().unwrap();
        let f = function(&db, "cycle.lua");
        let a = save(&db, json!({"kind":"Group","members":{}}), &[f]);
        let b = save(&db, json!({"kind":"Group","members":{}}), &[f]);
        let one = application(&db, f, a, b);
        let two = application(&db, f, b, a);
        db.invalidate(&[f]).unwrap();
        assert_eq!(
            db.select_work(WorkKind::Construction).unwrap()["cycles"],
            json!([])
        );
        assert_eq!(db.stale_work().unwrap()["cycles"], json!([one, two]));
    }
    #[test]
    fn failed_work_and_its_dependents_stay_blocked_across_unrelated_changes() {
        let db = Store::memory().unwrap();
        let f = function(&db, "a.lua");
        let x = function(&db, "x.lua");
        let a = save(&db, json!({"kind":"Group","members":{}}), &[f]);
        let b = save(&db, json!({"kind":"Group","members":{}}), &[a]);
        let first = application(&db, f, a, f);
        let second = application(&db, f, b, a);
        db.invalidate(&[f]).unwrap();
        let work = db.stale_work().unwrap();
        assert_eq!(
            work["applications"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["id"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![first, second]
        );
        db.work_error(first, "broken input").unwrap();
        assert_eq!(db.work_errors().unwrap()[0]["message"], "broken input");
        db.commit().unwrap();
        db.start_command().unwrap();
        db.invalidate(&[x]).unwrap();
        let blocked = db.stale_work().unwrap();
        assert_eq!(blocked["applications"], json!([]));
        assert_eq!(blocked["blocked"], json!([first, second]));
        // An aborted attempt cannot turn a stale recipe into a current result.
        db.evaluate(&json!({"method":"definition_put","id":first,"definition":{"kind":"Application","function_id":f,"result":a,"arguments":[]}})).unwrap();
        db.abort().unwrap();
        db.start_command().unwrap();
        assert_eq!(
            db.stale_work().unwrap()["applications"],
            blocked["applications"]
        );
        db.invalidate(&[f]).unwrap();
        assert_eq!(db.work_errors().unwrap()[0]["message"], "broken input");
        db.save(
            Role::Definition,
            &f,
            &json!({"kind":"Function","path":"changed.lua"}),
        )
        .unwrap();
        assert_eq!(db.work_errors().unwrap(), json!([]));
    }
    #[test]
    fn cyclic_recipes_are_reported_without_blocking_independent_work() {
        let db = Store::memory().unwrap();
        let f = function(&db, "cycle.lua");
        let a = save(&db, json!({"kind":"Group","members":{}}), &[f]);
        let b = save(&db, json!({"kind":"Group","members":{}}), &[f]);
        let c = save(&db, json!({"kind":"Group","members":{}}), &[f]);
        let one = application(&db, f, a, b);
        let two = application(&db, f, b, a);
        let independent = application(&db, f, c, f);
        db.invalidate(&[f]).unwrap();
        let work = db.stale_work().unwrap();
        assert_eq!(work["cycles"], json!([one, two]));
        assert_eq!(work["applications"][0]["id"], independent);
        assert_eq!(work["applications"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn identity_applications_do_not_make_each_other_cyclic() {
        let db = Store::memory().unwrap();
        let first = function(&db, "first.lua");
        let second = function(&db, "second.lua");
        let value = save(&db, json!({"kind":"Group","members":{}}), &[first]);
        application(&db, first, value, value);
        application(&db, second, value, value);
        db.invalidate(&[first, second]).unwrap();
        let work = db.stale_work().unwrap();
        assert_eq!(work["cycles"], json!([]));
        assert_eq!(work["applications"].as_array().unwrap().len(), 2);
    }
    #[test]
    fn a_failed_aborted_read_retries_only_when_that_input_changes() {
        use sha2::{Digest, Sha256};
        let db = Store::memory().unwrap();
        let file = std::env::temp_dir().join(format!(
            "typeql-failed-input-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&file, "broken").unwrap();
        let f = function(&db, "a.lua");
        let g = function(&db, "independent.lua");
        let a = save(&db, json!({"kind":"Literal","value":"a"}), &[f]);
        let b = save(&db, json!({"kind":"Literal","value":"b"}), &[g]);
        let failed = application(&db, f, a, f);
        let independent = application(&db, g, b, g);
        db.invalidate(&[f, g]).unwrap();
        db.work_error_inputs(failed,"broken",json!({"files":{file.to_string_lossy().to_string():format!("{:x}",Sha256::digest(b"broken"))},"environment":{}})).unwrap();
        let work = db.stale_work().unwrap();
        assert_eq!(work["applications"].as_array().unwrap().len(), 1);
        assert_eq!(work["applications"][0]["id"], independent);
        assert_eq!(db.work_errors().unwrap().as_array().unwrap().len(), 1);
        db.commit().unwrap();
        std::fs::write(&file, "fixed").unwrap();
        db.start_command().unwrap();
        assert_eq!(
            db.stale_work().unwrap()["applications"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(db.work_errors().unwrap(), json!([]));
        std::fs::remove_file(file).unwrap();
    }
    #[test]
    fn failure_rows_are_scoped_and_success_removes_the_current_context_row() {
        let db = Store::memory().unwrap();
        let f = function(&db, "scope.lua");
        let value = save(&db, json!({"kind":"Literal","value":1}), &[f]);
        let put = json!({"method":"application_put","function_id":f,"arguments":[],"result":value,"inputs":[]});
        db.evaluate(&put).unwrap();
        db.invalidate(&[f]).unwrap();
        let id = db.stale_work().unwrap()["applications"][0]["id"]
            .as_u64()
            .unwrap();
        db.commit().unwrap();
        let scope = |name: &str| {
            let mut inputs = crate::EngineInputs::default();
            inputs.failure_context = name.into();
            *db.explicit_inputs.borrow_mut() = Some(inputs);
            db.start_command().unwrap();
        };
        scope("a");
        db.work_error(id, "draft a").unwrap();
        db.commit().unwrap();
        scope("b");
        db.work_error(id, "draft b").unwrap();
        db.commit().unwrap();
        scope("a");
        assert_eq!(db.work_errors().unwrap()[0]["message"], "draft a");
        db.evaluate(&put).unwrap();
        assert!(!db.failures().unwrap().contains_key(&id));
        db.commit().unwrap();
        scope("b");
        assert_eq!(db.failures().unwrap()[&id].message, "draft b");
    }
    #[test]
    fn failure_input_files_are_hashed_once_per_command() {
        use sha2::{Digest, Sha256};
        let db = Store::memory().unwrap();
        let f = function(&db, "reads.lua");
        let a = save(&db, json!({"kind":"Literal","value":1}), &[f]);
        let b = save(&db, json!({"kind":"Literal","value":2}), &[f]);
        let one = application(&db, f, a, f);
        let two = application(&db, f, b, f);
        db.invalidate(&[f]).unwrap();
        let file = std::env::temp_dir().join(format!(
            "typeql-failure-cache-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&file, "broken").unwrap();
        let inputs = json!({"files":{file.to_string_lossy().to_string():format!("{:x}",Sha256::digest(b"broken"))},"environment":{}});
        db.work_error_inputs(one, "one", inputs.clone()).unwrap();
        db.work_error_inputs(two, "two", inputs).unwrap();
        for _ in 0..3 {
            assert_eq!(db.work_errors().unwrap().as_array().unwrap().len(), 2);
            db.stale_work().unwrap();
        }
        assert_eq!(db.failure_files.borrow().len(), 1);
        assert_eq!(db.failure_checks.borrow().len(), 2);
        db.commit().unwrap();
        db.start_command().unwrap();
        assert!(db.failure_files.borrow().is_empty());
        db.work_errors().unwrap();
        #[cfg(unix)]
        assert_eq!(
            db.failure_disk_reads.get(),
            1,
            "unchanged files must not be rehashed for the next diagnostic"
        );
        std::fs::remove_file(file).unwrap();
    }
    #[test]
    fn deleting_a_function_invalidates_old_consumers_and_removes_its_recipe() {
        let db = Store::memory().unwrap();
        let f = function(&db, "deleted.lua");
        let result = save(&db, json!({"kind":"Group","members":{}}), &[f]);
        let recipe = application(&db, f, result, f);
        db.prune_definitions(|row| row.id == f).unwrap();
        assert!(db.invalidated(result).unwrap());
        assert!(db.invalidated(recipe).unwrap());
        assert_eq!(db.stale_work().unwrap()["applications"], json!([]));
        assert!(db
            .evaluate(&json!({"method":"definition_get","id":f}))
            .is_err());
    }
}
impl Store {
    fn failure_fingerprint(&self, id: u64, inputs: &serde_json::Value) -> Result<String> {
        use serde_json::Value;
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        read!(self, tx, {
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let edges = tx
                .open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let recipe = objects
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|bytes| decode::<Record<Value>>(bytes.value()))
                .transpose()?;
            let mut todo = Vec::new();
            if let Some(recipe) = recipe {
                hash.update(encode(&(
                    recipe.body.get("function_id"),
                    recipe.body.get("arguments"),
                    recipe.body.get("inputs"),
                ))?);
                if let Some(function) = recipe.body["function_id"].as_u64() {
                    todo.push(function);
                }
                for argument in recipe.body["arguments"].as_array().into_iter().flatten() {
                    arguments(argument, &mut todo);
                }
                todo.extend(
                    recipe.body["inputs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64),
                );
            }
            let mut seen = BTreeSet::new();
            let mut records = BTreeMap::new();
            while let Some(dependency) = todo.pop() {
                if !seen.insert(dependency) {
                    continue;
                }
                if let Some(bytes) = objects
                    .get(dependency)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    #[derive(Deserialize)]
                    struct Version {
                        semantic_hash: Option<[u8; 32]>,
                    }
                    records.insert(
                        dependency,
                        encode(&decode::<Version>(bytes.value())?.semantic_hash)?,
                    );
                } else if let Some(bytes) = files
                    .get(dependency)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let file: FileRecord = decode(bytes.value())?;
                    records.insert(dependency, encode(&(file.path, file.semantic_hash))?);
                }
                for edge in edges
                    .get(dependency)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    todo.push(
                        edge.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    );
                }
            }
            hash.update(encode(&records)?);
            Ok(())
        })?;
        hash.update(codec_hash().as_bytes());
        hash.update(
            self.project
                .borrow()
                .as_ref()
                .unwrap()
                .sdk_semantics_hash
                .as_bytes(),
        );
        hash.update(encode(inputs)?);
        Ok(format!("{:x}", hash.finalize()))
    }
    pub(super) fn failure_context(&self) -> String {
        self.explicit_inputs
            .borrow()
            .as_ref()
            .map(|i| i.failure_context.clone())
            .unwrap_or_default()
    }
    fn failure_matches(&self, id: u64, failure: &Failure) -> Result<bool> {
        let key = (id, failure.fingerprint.clone());
        if let Some(value) = self.failure_checks.borrow().get(&key) {
            return Ok(*value);
        }
        let matches = self
            .failure_fingerprint(id, &self.current_failure_inputs(&failure.inputs))?
            == failure.fingerprint;
        self.failure_checks.borrow_mut().insert(key, matches);
        Ok(matches)
    }
    pub(super) fn clear_failure(&self, id: u64) -> Result<()> {
        let context = self.failure_context();
        self.write(|tx| {
            if tx
                .open_table(ERRORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .remove((id, context.as_str()))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some()
            {
                self.changed.set(true);
            }
            Ok(())
        })
    }
    fn current_failure_inputs(&self, inputs: &serde_json::Value) -> serde_json::Value {
        use sha2::{Digest, Sha256};
        let mut files = BTreeMap::new();
        let mut environment = BTreeMap::new();
        // Failed reads need not have become durable graph edges.
        for path in inputs["files"]
            .as_object()
            .into_iter()
            .flat_map(|files| files.keys())
        {
            let mode = inputs["file_modes"][path].as_str().unwrap_or("legacy");
            let cache_key = format!("{mode}:{path}");
            if let Some(hash) = self.failure_files.borrow().get(&cache_key).cloned() {
                files.insert(path, hash);
                continue;
            }
            let overlay = if mode == "bytes" {
                None
            } else {
                self.explicit_inputs
                    .borrow()
                    .as_ref()
                    .and_then(|inputs| inputs.overlays.get(path).cloned())
            };
            let digest = match overlay {
                Some(source) => source.map(|source| {
                    if mode == "source" && path.ends_with(".lua") {
                        typeql_protocol::lua::fingerprint(&source)
                    } else {
                        format!("{:x}", Sha256::digest(source.as_bytes()))
                    }
                }),
                None => {
                    #[cfg(unix)]
                    if let Some(file) = self
                        .failure_disk
                        .borrow()
                        .get(path)
                        .filter(|file| file.unchanged(std::path::Path::new(path)))
                        .cloned()
                    {
                        let hash = if mode == "source" {
                            file.semantic_hash.or(file.hash)
                        } else {
                            file.hash
                        };
                        files.insert(path, hash.clone());
                        self.failure_files
                            .borrow_mut()
                            .insert(cache_key.clone(), hash);
                        continue;
                    }
                    self.failure_disk_reads
                        .set(self.failure_disk_reads.get() + 1);
                    let file = crate::inputs::File::read(std::path::Path::new(path)).ok();
                    let hash = file.as_ref().and_then(|file| {
                        if mode == "source" {
                            file.semantic_hash.clone().or(file.hash.clone())
                        } else {
                            file.hash.clone()
                        }
                    });
                    if let Some(file) = file {
                        let mut cache = self.failure_disk.borrow_mut();
                        if cache.len() >= 1024 {
                            cache.clear();
                        }
                        cache.insert(path.clone(), file);
                    }
                    hash
                }
            };
            self.failure_files
                .borrow_mut()
                .insert(cache_key, digest.clone());
            files.insert(path, digest);
        }
        for name in inputs["environment"]
            .as_object()
            .into_iter()
            .flat_map(|env| env.keys())
        {
            environment.insert(name, self.environment_hash(name));
        }
        serde_json::json!({"files":files,"file_modes":inputs["file_modes"].as_object().cloned().unwrap_or_default(),"environment":environment})
    }
    pub(super) fn failures(&self) -> Result<BTreeMap<u64, Failure>> {
        read!(self, tx, {
            let table = match tx.open_table(ERRORS) {
                Ok(table) => table,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(BTreeMap::new()),
                Err(error) => return Err(crate::CoreError::Storage(error.to_string())),
            };
            let context = self.failure_context();
            let result = table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .filter_map(|row| match row {
                    Ok((key, value)) if key.value().1.is_empty() || key.value().1 == context => {
                        Some(Ok((key, value)))
                    }
                    Ok(_) => None,
                    Err(e) => Some(Err(e)),
                })
                .map(|row| {
                    let (id, bytes) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok((id.value().0, decode(bytes.value())?))
                })
                .collect();
            result
        })
    }
    pub(super) fn replace_outputs(&self, owner: u64, current: &[u64]) -> Result<()> {
        let previous = read!(self, tx, {
            tx.open_multimap_table(OUTPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(owner)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| {
                    r.map(|r| r.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        let current = current.iter().copied().collect::<HashSet<_>>();
        for id in previous.iter().filter(|id| !current.contains(id)) {
            let row = read!(self, tx, {
                Ok(tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(*id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| decode::<Record<serde_json::Value>>(r.value()))
                    .transpose()?)
            })?;
            if let Some(row) = row.filter(|r| {
                !r.deleted && matches!(r.role, Role::Declaration | Role::Binding | Role::Function)
            }) {
                // Reusing an existing namespace does not execute its creation
                // binding again. Its member directory owns that lifetime.
                if row.role == Role::Binding
                    && row.body["target_id"]
                        .as_u64()
                        .map(|target| self.is_scope(target))
                        .transpose()?
                        .unwrap_or(false)
                {
                    continue;
                }
                self.delete_object(*id)?;
            }
        }
        self.write(|tx| {
            let mut table = tx
                .open_multimap_table(OUTPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for id in previous.iter().filter(|id| !current.contains(id)) {
                table
                    .remove(owner, *id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            for id in current {
                table
                    .insert(owner, id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })
    }
    pub(super) fn delete_object(&self, id: u64) -> Result<()> {
        let bytes = read!(self, tx, {
            Ok(tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| r.value().to_vec()))
        })?;
        let Some(mut bytes) = bytes else {
            return Ok(());
        };
        let Some((deleted, first, last)) = record_field::<bool>(&bytes, "deleted")? else {
            return Err("missing object tombstone field".into());
        };
        if deleted {
            return Ok(());
        }
        let role = record_field::<Role>(&bytes, "role")?.map(|v| v.0);
        if role == Some(Role::Binding) {
            let row: Record<Binding> = decode(&bytes)?;
            let binding = row.body;
            self.write(|tx| {
                tx.open_multimap_table(NAMES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove((binding.scope_id, binding.name.as_str()), id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(())
            })?;
            self.refresh_name_input(binding.scope_id, &binding.name)?;
        }
        if role == Some(Role::Declaration) {
            let row: Record<serde_json::Value> = decode(&bytes)?;
            if let Some(project) = row.body["project"].as_u64() {
                let project = self.identity("sdk-project", &project, false)?;
                self.write(|tx| {
                    tx.open_table(facade::PROJECT_DECLARATIONS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .remove((project, id))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok(())
                })?;
            }
        }
        bytes.splice(first..last, encode(&true)?);
        self.invalidate(&[id])?;
        self.write(|tx| {
            tx.open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, bytes.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.set_readiness(id, State::Stale)?;
            Ok(())
        })?;
        self.changed.set(true);
        Ok(())
    }
    pub(super) fn remove_absent_definitions(&self, files: &[FileRecord]) -> Result<()> {
        let missing = files
            .iter()
            .filter(|file| file.active_hash.is_none() && file.path.ends_with(".lua"))
            .map(|file| file.id)
            .collect::<Vec<_>>();
        if missing.is_empty() {
            return Ok(());
        }
        let removed = read!(self, tx, {
            let objects = tx
                .open_multimap_table(source::FILE_OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let modules = tx
                .open_multimap_table(source::MODULE_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut ids = HashSet::new();
            for file in missing {
                for id in objects
                    .get(file)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    ids.insert(
                        id.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    );
                }
                for id in modules
                    .get(file)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    ids.insert(
                        id.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    );
                }
            }
            Ok(ids)
        })?;
        for id in removed {
            self.delete_object(id)?;
        }
        Ok(())
    }
    pub(super) fn remove_old_functions(
        &self,
        paths: &HashSet<String>,
        current: &BTreeSet<u64>,
    ) -> Result<()> {
        self.prune_definitions(|row| {
            self.invalidated(row.id).unwrap_or(true)
                && row.body["kind"] == "Function"
                && !current.contains(&row.id)
                && row.body["selector"]
                    .as_str()
                    .is_some_and(|selector| !selector.starts_with('#'))
                && row.body["path"]
                    .as_str()
                    .is_some_and(|path| paths.contains(path))
        })
    }
    fn prune_definitions(
        &self,
        deleted: impl Fn(&Record<serde_json::Value>) -> bool,
    ) -> Result<()> {
        use serde_json::Value;
        let rows = read!(self, tx, {
            #[derive(Deserialize)]
            struct Header {
                role: Role,
            }
            let table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut rows = Vec::new();
            for row in table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (_, bytes) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if decode::<Header>(bytes.value())?.role == Role::Definition {
                    rows.push(decode::<Record<Value>>(bytes.value())?);
                }
            }
            Ok(rows)
        })?;
        let removed: HashSet<_> = rows
            .iter()
            .filter(|row| !row.deleted && deleted(row))
            .map(|row| row.id)
            .collect();
        if removed.is_empty() {
            return Ok(());
        }
        self.invalidate(&removed.iter().copied().collect::<Vec<_>>())?;
        self.write(|tx| {
            let mut table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut errors = tx
                .open_table(ERRORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for mut row in rows {
                if removed.contains(&row.id)
                    || row.body["kind"] == "Application"
                        && row.body["function_id"]
                            .as_u64()
                            .is_some_and(|id| removed.contains(&id))
                {
                    row.deleted = true;
                    tx.set_readiness(row.id, State::Stale)?;
                    table
                        .insert(row.id, encode(&row)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    errors
                        .remove((row.id, self.failure_context().as_str()))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    self.changed.set(true);
                }
            }
            Ok(())
        })
    }
    pub(super) fn work_errors(&self) -> Result<serde_json::Value> {
        use serde_json::{json, Value};
        let mut current = BTreeMap::new();
        for (id, failure) in self.failures()? {
            if self.invalidated(id)? && self.failure_matches(id, &failure)? {
                current.insert(id, failure);
            }
        }
        read!(self, tx, {
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut errors = Vec::new();
            for (id, failure) in current {
                let Some(bytes) = objects
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                else {
                    continue;
                };
                let application: Record<Value> = decode(bytes.value())?;
                if !self.invalidated(id)? || application.deleted {
                    continue;
                }
                let Some(function) = application.body["function_id"].as_u64() else {
                    continue;
                };
                let Some(bytes) = objects
                    .get(function)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                else {
                    continue;
                };
                let function: Record<Value> = decode(bytes.value())?;
                errors.push(json!({"id":id,"message":failure.message,"path":function.body["path"],"line":function.body["line"]}));
            }
            Ok(json!(errors))
        })
    }
    pub(super) fn stale_work(&self) -> Result<serde_json::Value> {
        self.select_work(WorkKind::All)
    }
    pub(super) fn construction_work(&self) -> Result<serde_json::Value> {
        let pending = self.select_work(WorkKind::Construction)?;
        let roots = pending["applications"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|application| application["id"].as_u64())
            .collect::<Vec<_>>();
        self.check_roots(&roots)?;
        self.select_work(WorkKind::Construction)
    }
    fn select_work(&self, kind: WorkKind) -> Result<serde_json::Value> {
        use serde_json::{json, Value};
        let (rows, stale_count) = read!(self, tx, {
            #[derive(Deserialize)]
            struct Header {
                role: Role,
                #[serde(default)]
                deleted: bool,
            }
            let table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut rows = BTreeMap::new();
            let mut stale_count = 0;
            let dirty = tx
                .open_table(DIRTY)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for entry in dirty
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (id, _) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let Some(bytes) = table
                    .get(id.value())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                else {
                    continue;
                };
                let header: Header = decode(bytes.value())?;
                if !self.invalidated(id.value())? || header.deleted {
                    continue;
                }
                stale_count += 1;
                if header.role == Role::Definition {
                    let record: Record<Value> = decode(bytes.value())?;
                    if record.body["kind"] == "Application" {
                        rows.insert(id.value(), record.body);
                    }
                }
            }
            Ok((rows, stale_count))
        })?;
        let mut paths = BTreeMap::new();
        let mut construction = HashSet::new();
        for (id, recipe) in &rows {
            if let Some(function) = recipe["function_id"].as_u64() {
                let path = read!(self, tx, {
                    let table = tx
                        .open_table(OBJECTS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let row = table
                        .get(function)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok(row
                        .map(|bytes| decode::<Record<Value>>(bytes.value()))
                        .transpose()?
                        .and_then(|row| {
                            if row.body["module_callable"] == true {
                                construction.insert(*id);
                            };
                            row.body["path"].as_str().map(str::to_owned)
                        }))
                })?;
                if let Some(path) = path {
                    paths.insert(*id, path);
                }
            }
        }
        let mut results: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for (id, recipe) in &rows {
            if let Some(result) = recipe["result"].as_u64() {
                let mut inputs = Vec::new();
                for argument in recipe["arguments"].as_array().into_iter().flatten() {
                    arguments(argument, &mut inputs);
                }
                if self.invalidated(result)? && !inputs.contains(&result) {
                    results.entry(result).or_default().push(*id);
                }
            }
        }
        let mut dependencies = BTreeMap::new();
        for (id, recipe) in &rows {
            let mut todo = Vec::new();
            for argument in recipe["arguments"].as_array().into_iter().flatten() {
                arguments(argument, &mut todo);
            }
            let mut seen = BTreeSet::new();
            let mut before = BTreeSet::new();
            while let Some(object) = todo.pop() {
                if !seen.insert(object) {
                    continue;
                }
                if let Some(producers) = results.get(&object) {
                    before.extend(producers.iter().filter(|producer| *producer != id));
                }
                todo.extend(self.dependencies_of(object)?);
            }
            dependencies.insert(*id, before);
        }
        let mut blocked = BTreeSet::new();
        for (id, failure) in self.failures()? {
            if rows.contains_key(&id) && self.failure_matches(id, &failure)? {
                blocked.insert(id);
            }
        }
        loop {
            let dependents: Vec<_> = dependencies
                .iter()
                .filter(|(id, inputs)| !blocked.contains(id) && !inputs.is_disjoint(&blocked))
                .map(|(id, _)| *id)
                .collect();
            if dependents.is_empty() {
                break;
            }
            blocked.extend(dependents);
        }
        let mut remaining: BTreeSet<_> = rows
            .keys()
            .filter(|id| !blocked.contains(id))
            .copied()
            .collect();
        let mut ordered = Vec::new();
        loop {
            let ready: Vec<_> = remaining
                .iter()
                .filter(|id| dependencies[id].is_disjoint(&remaining))
                .copied()
                .collect();
            if ready.is_empty() {
                break;
            }
            for id in ready {
                remaining.remove(&id);
                if kind == WorkKind::All || construction.contains(&id) {
                    ordered.push(json!({"id":id,"function_id":rows[&id]["function_id"],"arguments":rows[&id]["arguments"],"path":paths.get(&id),"requires":dependencies[&id],"construction":construction.contains(&id)}));
                }
            }
        }
        if kind == WorkKind::Construction {
            remaining.retain(|id| construction.contains(id));
            blocked.retain(|id| construction.contains(id));
            paths.retain(|id, _| construction.contains(id));
        }
        Ok(
            json!({"applications":ordered,"cycles":remaining,"blocked":blocked,"paths":paths,"stale":stale_count}),
        )
    }
    #[cfg(test)]
    pub(super) fn work_error(&self, id: u64, message: &str) -> Result<()> {
        self.work_error_inputs(id, message, serde_json::Value::Null)
    }
    pub(super) fn work_error_inputs(
        &self,
        id: u64,
        message: &str,
        inputs: serde_json::Value,
    ) -> Result<()> {
        if !self.invalidated(id)? {
            return Ok(());
        }
        let inputs = serde_json::json!({
            "files": inputs["files"].as_object().cloned().unwrap_or_default(),
            "file_modes": inputs["file_modes"].as_object().cloned().unwrap_or_default(),
            "environment": inputs["environment"].as_object().cloned().unwrap_or_default()
        });
        let failure = Failure {
            message: message.into(),
            fingerprint: self.failure_fingerprint(id, &inputs)?,
            inputs,
        };
        let context = self.failure_context();
        self.write(|tx| {
            tx.open_table(ERRORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert((id, context.as_str()), encode(&failure)?.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.changed.set(true);
            Ok(())
        })
    }
}

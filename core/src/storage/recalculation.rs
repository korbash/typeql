//! The stale set belongs to the model, never to one calculation task.
//! Recipes retain their last body so interruption cannot lose pending work.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
pub(super) const ERRORS: TableDefinition<u64, &[u8]> = TableDefinition::new("calculation.errors");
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
    fn interrupted_work_survives_an_unrelated_change_and_a_committed_error() {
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
        assert_eq!(
            db.stale_work().unwrap()["applications"],
            work["applications"]
        );
        // An aborted attempt cannot turn a stale recipe into a current result.
        db.evaluate(&json!({"method":"definition_put","id":first,"definition":{"kind":"Application","function_id":f,"result":a,"arguments":[]}})).unwrap();
        db.abort().unwrap();
        db.start_command().unwrap();
        assert_eq!(
            db.stale_work().unwrap()["applications"],
            work["applications"]
        );
        db.invalidate(&[f]).unwrap();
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
    pub(super) fn remove_absent_definitions(&self, files: &[FileRecord]) -> Result<()> {
        let missing: HashSet<_> = files
            .iter()
            .filter(|file| file.active_hash.is_none() && file.path.ends_with(".lua"))
            .map(|file| file.path.as_str())
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        self.prune_definitions(|row| {
            let body = &row.body;
            let path = match body["kind"].as_str() {
                Some("Function" | "LexicalScope") => body["path"].as_str(),
                Some("Dimension") => body["definition"]["path"].as_str(),
                Some("Expression") => body["syntax"]["definition"]["path"].as_str(),
                _ => None,
            };
            path.is_some_and(|path| missing.contains(path))
        })
    }
    pub(super) fn remove_old_functions(
        &self,
        paths: &HashSet<String>,
        current: &BTreeSet<u64>,
    ) -> Result<()> {
        self.prune_definitions(|row| {
            row.state == State::Stale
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
                    row.state = State::Stale;
                    table
                        .insert(row.id, encode(&row)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    errors
                        .remove(row.id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    self.changed.set(true);
                }
            }
            Ok(())
        })
    }
    pub(super) fn work_errors(&self) -> Result<serde_json::Value> {
        use serde_json::{json, Value};
        read!(self, tx, {
            let table = match tx.open_table(ERRORS) {
                Ok(table) => table,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(json!([])),
                Err(error) => return Err(crate::CoreError::Storage(error.to_string())),
            };
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut errors = Vec::new();
            for row in table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (id, message) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let Some(bytes) = objects
                    .get(id.value())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                else {
                    continue;
                };
                let application: Record<Value> = decode(bytes.value())?;
                if application.state != State::Stale || application.deleted {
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
                errors.push(json!({"id":id.value(),"message":String::from_utf8_lossy(message.value()),"path":function.body["path"],"line":function.body["line"]}));
            }
            Ok(json!(errors))
        })
    }
    pub(super) fn stale_work(&self) -> Result<serde_json::Value> {
        use serde_json::{json, Value};
        let (rows, stale_count) = read!(self, tx, {
            #[derive(Deserialize)]
            struct Header {
                role: Role,
                state: State,
                #[serde(default)]
                deleted: bool,
            }
            let table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut rows = BTreeMap::new();
            let mut stale_count = 0;
            for row in table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (id, bytes) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let header: Header = decode(bytes.value())?;
                if header.state != State::Stale || header.deleted {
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
        let mut remaining: BTreeSet<_> = rows.keys().copied().collect();
        let mut paths = BTreeMap::new();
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
                        .and_then(|row| row.body["path"].as_str().map(str::to_owned)))
                })?;
                if let Some(path) = path {
                    paths.insert(*id, path);
                }
            }
        }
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
                ordered.push(json!({"id":id,"function_id":rows[&id]["function_id"],"arguments":rows[&id]["arguments"],"path":paths.get(&id)}));
            }
        }
        Ok(json!({"applications":ordered,"cycles":remaining,"paths":paths,"stale":stale_count}))
    }
    pub(super) fn work_error(&self, id: u64, message: &str) -> Result<()> {
        if !self.invalidated(id)? {
            return Ok(());
        }
        self.write(|tx| {
            tx.open_table(ERRORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, message.as_bytes())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.changed.set(true);
            Ok(())
        })
    }
}

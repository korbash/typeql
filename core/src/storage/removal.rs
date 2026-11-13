//! Removal of definitions whose saved source no longer declares them.
use super::*;
use std::collections::BTreeSet;
impl Store {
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
                && row.body["module_callable"] != true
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
                    self.changed.set(true);
                }
            }
            Ok(())
        })
    }
}

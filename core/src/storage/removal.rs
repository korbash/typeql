//! Removal of definitions whose saved source no longer declares them.
use super::*;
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
        }
        bytes.splice(first..last, encode(&true)?);
        self.write(|tx| {
            tx.open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, bytes.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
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


}

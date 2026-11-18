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
        let mut removed = HashSet::new();
        for file in files.iter().filter(|file| file.active_hash.is_none() && file.path.ends_with(".lua")) {
            for (owner, _) in self.regions_for_file(&file.path)? {
                if let source::RegionOwner::Object(id) = decode(&owner)? { removed.insert(id); }
            }
            for module in self.module_inventory()? {
                if module.path == file.path { self.delete_module(&module.name)?; }
            }
        }
        for id in removed {
            self.delete_object(id)?;
        }
        Ok(())
    }


}

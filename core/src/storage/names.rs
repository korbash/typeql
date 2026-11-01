//! Presence inputs keep unresolved names in the reverse dependency graph.
use super::*;
pub(super) const INPUTS: TableDefinition<(u64, &str), u64> = TableDefinition::new("names.inputs");
pub(super) const VERSIONS: TableDefinition<u64, &[u8]> = TableDefinition::new("names.versions");
impl Store {
    pub(super) fn name_input(&self, scope: u64, name: &str) -> Result<u64> {
        let existing = read!(self, tx, {
            Ok(tx
                .open_table(INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((scope, name))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| r.value()))
        })?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let id = self.identity("name-input", &(scope, name), false)?;
        self.write(|tx| {
            tx.open_table(INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert((scope, name), id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        self.refresh_name_input(scope, name)?;
        Ok(id)
    }
    pub(super) fn refresh_name_input(&self, scope: u64, name: &str) -> Result<()> {
        let input = read!(self, tx, {
            Ok(tx
                .open_table(INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((scope, name))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| r.value()))
        })?;
        let Some(input) = input else {
            return Ok(());
        };
        let ids = read!(self, tx, {
            tx.open_multimap_table(NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((scope, name))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| {
                    r.map(|r| r.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        let version: [u8; 32] = Sha256::digest(encode(&ids)?).into();
        let same = read!(self, tx, {
            Ok(tx
                .open_table(VERSIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(input)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some_and(|r| r.value() == version))
        })?;
        if !same {
            self.invalidate(&[input])?;
            self.write(|tx| {
                tx.open_table(VERSIONS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert(input, version.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(())
            })?;
            self.semantic_versions.borrow_mut().remove(&input);
            self.check_cache.borrow_mut().clear();
            self.changed.set(true);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn adding_a_name_wakes_an_unresolved_consumer_without_touching_its_body() {
        let db = Store::memory().unwrap();
        let input = db.name_input(900, "later").unwrap();
        let consumer = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &consumer,
            &json!({"kind":"Group","members":{}}),
        )
        .unwrap();
        db.extend_dependencies(consumer, &[input]).unwrap();
        let before = db.record_bytes(Role::Definition, &consumer).unwrap();
        db.evaluate(&json!({"method":"bind","scope_id":900,"name":"later","target_id":901}))
            .unwrap();
        assert!(db.invalidated(consumer).unwrap());
        assert_eq!(
            before,
            db.record_bytes(Role::Definition, &consumer).unwrap()
        );
        assert_eq!(db.names(900, "later").unwrap().len(), 1);
    }
    #[test]
    fn removed_module_outputs_leave_tombstones_and_restore_the_same_binding() {
        let db = Store::memory().unwrap();
        let request = json!({"method":"bind","scope_id":900,"name":"value","target_id":901});
        let id = db.evaluate(&request).unwrap().as_u64().unwrap();
        let owner = db.allocate().unwrap();
        db.replace_outputs(owner, &[id]).unwrap();
        let input = db.name_input(900, "value").unwrap();
        let consumer = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &consumer,
            &json!({"kind":"Group","members":{}}),
        )
        .unwrap();
        db.extend_dependencies(consumer, &[input, id]).unwrap();
        db.replace_outputs(owner, &[]).unwrap();
        assert!(db.invalidated(consumer).unwrap());
        assert!(db.names(900, "value").unwrap().is_empty());
        let (_, bytes) = db.record_bytes(Role::Binding, &id).unwrap().unwrap();
        assert!(decode::<Record<Binding>>(&bytes).unwrap().deleted);
        assert_eq!(db.evaluate(&request).unwrap(), json!(id));
        db.replace_outputs(owner, &[id]).unwrap();
        assert_eq!(db.names(900, "value").unwrap().len(), 1);
    }
}

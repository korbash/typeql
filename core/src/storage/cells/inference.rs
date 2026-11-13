//! Type inference depends on input types, independently of formula identities.
use super::*;
pub(in crate::storage) const TYPES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("cells.inferred_types");

#[derive(Clone, Serialize)]
pub(crate) struct Inference {
    pub operation: String,
    pub inputs: Vec<String>,
    pub parameters: Value,
}
impl Store {
    /// Only successful inference is retained. A null result means the operation
    /// uses its declared carrier; it is a valid cached answer too.
    pub(crate) fn cell_infer_type(
        &self,
        key: &Inference,
        infer: impl FnOnce() -> Result<Option<String>>,
    ) -> Result<Option<String>> {
        self.ensure_project()?;
        let key = {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            canonical_key(&(
                crate::ENGINE_HASH,
                &project.engine_hash,
                &project.sdk_semantics_hash,
                key,
            ))?
        };
        let saved: Option<Option<String>> = read!(self, tx, {
            tx.open_table(TYPES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(key.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|value| decode(value.value()))
                .transpose()
        })?;
        if let Some(value) = saved {
            self.type_inference_hits
                .set(self.type_inference_hits.get() + 1);
            return Ok(value);
        }
        self.type_inferences.set(self.type_inferences.get() + 1);
        let value = infer()?;
        let data = encode(&value)?;
        self.write(|tx| {
            tx.open_table(TYPES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(key.as_slice(), data.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key() -> Inference {
        Inference {
            operation: "binary".into(),
            inputs: vec!["Number".into(), "Number".into()],
            parameters: json!({"operator":"+"}),
        }
    }
    fn cached(db: &Store, key: &Inference, expected: Option<&str>) {
        let writes = db.row_writes.get();
        let value = db.cell_infer_type(key, || panic!("unchanged inference must be cached"));
        assert_eq!(value.unwrap().as_deref(), expected);
        assert_eq!(db.row_writes.get(), writes);
    }
    #[test]
    fn changed_formulas_reuse_types_but_changed_types_and_parameters_do_not() {
        let db = Store::memory().unwrap();
        let mut key = key();
        let infer = |key: &Inference, value: Option<&str>| {
            let result = db.cell_infer_type(key, || Ok(value.map(str::to_owned)));
            assert_eq!(result.unwrap().as_deref(), value);
            cached(&db, key, value);
        };
        infer(&key, Some("Number"));
        key.inputs[0] = "String".into();
        assert!(db
            .cell_infer_type(&key, || Err("wrong operand type".into()))
            .is_err());
        // Failures never suppress a successful evaluation, including null.
        infer(&key, None);
        key.inputs[0] = "Number".into();
        key.parameters = json!({"operator":"/"});
        infer(&key, Some("Fraction"));
    }
    #[test]
    fn inferred_types_persist_only_for_committed_matching_engine_and_sdk_versions() {
        let root = std::env::temp_dir().join(format!(
            "typeql-inferred-types-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        let key = key();
        let discarded = Inference {
            operation: "discarded".into(),
            ..key.clone()
        };
        for (engine, sdk, expected) in [
            (crate::ENGINE_HASH, "sdk-a", "old-type"),
            ("previous-engine", "sdk-a", "new-engine-type"),
            (crate::ENGINE_HASH, "sdk-b", "new-sdk-type"),
        ] {
            if engine != crate::ENGINE_HASH {
                let db = Store::open(&path).unwrap();
                db.ensure_project().unwrap();
                db.project.borrow_mut().as_mut().unwrap().engine_hash = engine.into();
                db.changed.set(true);
                db.commit().unwrap();
            }
            let open = || {
                let db = Store::open(&path).unwrap();
                db.prepare(root.to_str().unwrap(), crate::ENGINE_HASH)
                    .unwrap();
                // Equal operand hashes isolate the inference-rule version.
                db.project.borrow_mut().as_mut().unwrap().sdk_semantics_hash = sdk.into();
                db
            };
            {
                let db = open();
                assert_eq!(
                    db.cell_infer_type(&key, || Ok(Some(expected.into())))
                        .unwrap()
                        .as_deref(),
                    Some(expected)
                );
                db.commit().unwrap();
                db.begin().unwrap();
                db.cell_infer_type(&discarded, || Ok(Some("wrong".into())))
                    .unwrap();
                db.abort().unwrap();
            }
            let db = open();
            cached(&db, &key, Some(expected));
            assert_eq!(
                db.cell_infer_type(&discarded, || Ok(Some("correct".into())))
                    .unwrap()
                    .as_deref(),
                Some("correct")
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

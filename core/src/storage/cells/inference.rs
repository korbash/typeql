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
        let key = canonical_key(key)?;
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
    #[test]
    fn changed_formulas_reuse_types_but_changed_types_and_parameters_do_not() {
        let db = Store::memory().unwrap();
        let key = Inference {
            operation: "binary".into(),
            inputs: vec!["Number".into(), "Number".into()],
            parameters: json!({"operator":"+"}),
        };
        assert_eq!(
            db.cell_infer_type(&key, || Ok(Some("Number".into())))
                .unwrap(),
            Some("Number".into())
        );
        let before = db.row_writes.get();
        assert_eq!(
            db.cell_infer_type(&key, || panic!(
                "unchanged input types must reuse inference"
            ))
            .unwrap(),
            Some("Number".into())
        );
        assert_eq!(db.row_writes.get(), before);
        let mut changed = key.clone();
        changed.inputs[0] = "String".into();
        assert!(db
            .cell_infer_type(&changed, || Err("wrong operand type".into()))
            .is_err());
        // Failures never suppress a subsequent successful evaluation.
        assert_eq!(db.cell_infer_type(&changed, || Ok(None)).unwrap(), None);
        assert_eq!(
            db.cell_infer_type(&changed, || panic!("null inference must also be cached"))
                .unwrap(),
            None
        );
        changed = key;
        changed.parameters = json!({"operator":"/"});
        assert_eq!(
            db.cell_infer_type(&changed, || Ok(Some("Fraction".into())))
                .unwrap(),
            Some("Fraction".into())
        );
    }
    #[test]
    fn inferred_types_survive_reopening_and_discarded_commands_do_not_publish_them() {
        let root = std::env::temp_dir().join(format!(
            "typeql-inferred-types-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        let key = Inference {
            operation: "binary".into(),
            inputs: vec!["Number".into()],
            parameters: json!({"operator":"+"}),
        };
        let mut discarded = key.clone();
        discarded.operation = "discarded".into();
        {
            let db = Store::open(&path).unwrap();
            db.prepare(root.to_str().unwrap(), "engine").unwrap();
            db.cell_infer_type(&key, || Ok(Some("Number".into())))
                .unwrap();
            db.commit().unwrap();
            db.begin().unwrap();
            db.cell_infer_type(&discarded, || Ok(Some("wrong".into())))
                .unwrap();
            db.abort().unwrap();
        }
        {
            let db = Store::open(&path).unwrap();
            db.prepare(root.to_str().unwrap(), "engine").unwrap();
            assert_eq!(
                db.cell_infer_type(&key, || panic!("saved inference was lost"))
                    .unwrap(),
                Some("Number".into())
            );
            assert_eq!(
                db.cell_infer_type(&discarded, || Ok(Some("correct".into())))
                    .unwrap(),
                Some("correct".into())
            );
            db.commit().unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

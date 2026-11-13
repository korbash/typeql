//! Immutable formula cells. Names and declaration metadata are separate roots;
//! a namespace edit never changes the meaning of an already stored cell.
use super::*;
use serde_json::Value;
pub(super) mod inference;
pub(crate) use inference::Inference;
mod names;
mod project;
pub(super) use names::Draft as NameDraft;
pub(crate) use project::{
    PROJECT_DECLARATIONS, PROJECT_MATERIALIZATIONS, PROJECT_MODELS, PROJECT_NAMESPACES,
};

pub(super) const CELLS: TableDefinition<&str, &[u8]> = TableDefinition::new("cells.formulas");
pub(super) const RESULTS: TableDefinition<&str, &[u8]> = TableDefinition::new("cells.results");
pub(super) const CELL_NAMES: TableDefinition<&str, &[u8]> = TableDefinition::new("cells.names");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CellId(pub String);
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Formula {
    pub operation: String,
    pub inputs: Vec<CellId>,
    pub literals: Value,
}
impl Formula {
    pub(crate) fn id(&self) -> Result<CellId> {
        Ok(CellId(format!(
            "{:x}",
            Sha256::digest(canonical_key(self)?)
        )))
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CellResult {
    /// The independent inference key. Formula identity is never a type hash.
    pub type_hash: String,
    pub value: Value,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Name {
    pub cell: CellId,
    pub metadata: Value,
}
impl Store {
    pub(crate) fn cell_put(&self, formula: &Formula) -> Result<CellId> {
        let id = formula.id()?;
        self.capture_cell(&id);
        if self.cell_formula(&id)?.is_some() {
            return Ok(id);
        }
        // Inputs must already exist. Construction order is a topological order;
        // unresolved/self references cannot accidentally enter the cell graph.
        for input in &formula.inputs {
            if self.cell_formula(input)?.is_none() {
                return Err(format!("unresolved formula input {}", input.0).into());
            }
        }
        let data = encode(formula)?;
        self.write(|tx| {
            tx.open_table(CELLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id.0.as_str(), data.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        self.cell_creations.set(self.cell_creations.get() + 1);
        Ok(id)
    }
    pub(crate) fn cell_formula(&self, id: &CellId) -> Result<Option<Formula>> {
        read!(self, tx, {
            let table = tx
                .open_table(CELLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(id.0.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| decode(data.value()))
                .transpose()
        })
    }
    pub(crate) fn cell_result(&self, id: &CellId) -> Result<Option<CellResult>> {
        read!(self, tx, {
            let table = tx
                .open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(id.0.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| decode(data.value()))
                .transpose()
        })
    }
    /// A cell is written together with its result, so a referenced cell
    /// without one is a broken graph invariant, never a "not ready" state.
    pub(crate) fn cell_result_required(&self, id: &CellId) -> Result<CellResult> {
        self.cell_result(id)?.ok_or_else(|| {
            crate::CoreError::Internal(format!("invariant violated: cell {} has no result", id.0))
        })
    }
    pub(crate) fn cell_complete(&self, id: &CellId, result: &CellResult) -> Result<()> {
        if self.cell_formula(id)?.is_none() {
            return Err("result without a formula cell".into());
        }
        if let Some(previous) = self.cell_result(id)? {
            if canonical_key(&previous)? != canonical_key(result)? {
                return Err(crate::CoreError::Internal(format!(
                    "attempt to change immutable cell {} ({})",
                    id.0,
                    self.cell_formula(id)?.unwrap().operation
                )));
            }
            return Ok(());
        }
        let data = encode(result)?;
        self.write(|tx| {
            tx.open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id.0.as_str(), data.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_name_publication_replaces_roots_without_rewriting_retained_names_or_cells() {
        let db = Store::memory().unwrap();
        let cell = db
            .cell_put(&Formula {
                operation: "literal".into(),
                inputs: vec![],
                literals: json!(3),
            })
            .unwrap();
        db.cell_complete(
            &cell,
            &CellResult {
                type_hash: "integer".into(),
                value: json!(3),
            },
        )
        .unwrap();
        let binding = Name {
            cell: cell.clone(),
            metadata: json!({}),
        };
        for (scope, name) in [
            ("model", "removed"),
            ("model", "retained"),
            ("@sdk", "Integer"),
        ] {
            db.cell_bind(scope, name, &binding).unwrap();
        }
        let before = db.row_writes.get();
        db.cell_names_begin();
        assert!(db.cell_name("model", "removed").unwrap().is_none());
        assert!(db.cell_previous_name("model", "removed").unwrap().is_some());
        assert!(db.cell_name("@sdk", "Integer").unwrap().is_some());
        db.cell_bind("model", "retained", &binding).unwrap();
        assert_eq!(db.cell_members("model").unwrap().len(), 1);
        db.cell_names_finish().unwrap();
        assert!(db.cell_name("model", "removed").unwrap().is_none());
        assert_eq!(
            db.cell_name("model", "retained").unwrap().unwrap().cell,
            cell
        );
        assert_eq!(db.cell_result(&cell).unwrap().unwrap().value, json!(3));
        assert_eq!(db.row_writes.get() - before, 1);
        let before = db.row_writes.get();
        db.cell_names_begin();
        db.cell_bind("model", "retained", &binding).unwrap();
        db.cell_names_finish().unwrap();
        assert_eq!(db.row_writes.get(), before);
        db.cell_names_begin();
        db.cell_names_begin();
        db.cell_bind("model", "retained", &binding).unwrap();
        db.cell_names_finish().unwrap();
        assert_eq!(db.row_writes.get(), before);
        db.cell_names_finish().unwrap();
        assert_eq!(db.row_writes.get(), before);
    }
    #[test]
    fn discarded_name_publications_and_their_diagnostics_do_not_replace_saved_roots() {
        let db = Store::memory().unwrap();
        let cell = db
            .cell_put(&Formula {
                operation: "literal".into(),
                inputs: vec![],
                literals: json!(3),
            })
            .unwrap();
        db.cell_complete(
            &cell,
            &CellResult {
                type_hash: "error".into(),
                value: json!({"error":"failure"}),
            },
        )
        .unwrap();
        db.cell_bind(
            "model",
            "saved",
            &Name {
                cell: cell.clone(),
                metadata: json!({}),
            },
        )
        .unwrap();
        db.cell_names_begin();
        db.cell_bind_error(
            "broken",
            Name {
                cell,
                metadata: json!({"diagnostic":{"path":"test.lua"}}),
            },
        )
        .unwrap();
        assert_eq!(db.cell_errors(None).unwrap().as_array().unwrap().len(), 1);
        assert!(db.cell_name("@error/test.lua", "broken").unwrap().is_some());
        db.reset_request();
        assert!(db.cell_name("model", "saved").unwrap().is_some());
        assert!(db.cell_name("@error/test.lua", "broken").unwrap().is_none());
        assert_eq!(db.cell_errors(None).unwrap(), json!([]));
    }
    #[test]
    fn removing_a_name_keeps_aliases_and_historical_cell_results() {
        let db = Store::memory().unwrap();
        let cell = db
            .cell_put(&Formula {
                operation: "literal".into(),
                inputs: vec![],
                literals: json!(3),
            })
            .unwrap();
        db.cell_complete(
            &cell,
            &CellResult {
                type_hash: "integer".into(),
                value: json!(3),
            },
        )
        .unwrap();
        let binding = Name {
            cell: cell.clone(),
            metadata: json!({}),
        };
        db.cell_bind("model", "old", &binding).unwrap();
        db.cell_bind("model", "alias", &binding).unwrap();
        db.cell_unbind("model", "old").unwrap();
        assert!(db.cell_name("model", "old").unwrap().is_none());
        assert_eq!(db.cell_name("model", "alias").unwrap().unwrap().cell, cell);
        assert_eq!(db.cell_result(&cell).unwrap().unwrap().value, json!(3));
        let writes = db.row_writes.get();
        db.cell_unbind("model", "old").unwrap();
        assert_eq!(db.row_writes.get(), writes);
    }
    #[test]
    fn formula_versions_share_types_but_keep_results_and_names_independent() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        let (old, new) = engine.with(|| {
            crate::context::with(|c| {
                let formula = |factor| Formula {
                    operation: "multiply".into(),
                    inputs: vec![],
                    literals: json!({"factor":factor}),
                };
                let old = c.store.cell_put(&formula(2)).unwrap();
                let new = c.store.cell_put(&formula(3)).unwrap();
                assert_ne!(old, new);
                let result = CellResult {
                    type_hash: "number".into(),
                    value: json!({"type":"number"}),
                };
                c.store.cell_complete(&old, &result).unwrap();
                assert!(c.store.cell_result(&new).unwrap().is_none());
                c.store.cell_complete(&new, &result).unwrap();
                c.store
                    .cell_bind(
                        "sales",
                        "amount",
                        &Name {
                            cell: old.clone(),
                            metadata: json!({"line":10}),
                        },
                    )
                    .unwrap();
                c.store
                    .cell_bind(
                        "sales",
                        "amount",
                        &Name {
                            cell: new.clone(),
                            metadata: json!({"line":20}),
                        },
                    )
                    .unwrap();
                assert_eq!(
                    c.store.cell_name("sales", "amount").unwrap().unwrap().cell,
                    new
                );
                assert!(c.store.cell_result(&old).unwrap().is_some());
                assert!(c
                    .store
                    .cell_complete(
                        &old,
                        &CellResult {
                            type_hash: "string".into(),
                            value: json!({})
                        }
                    )
                    .is_err());
                let independent = Store::memory().unwrap();
                assert!(independent.cell_formula(&old).unwrap().is_none());
                assert!(independent.cell_name("sales", "amount").unwrap().is_none());
                (old, new)
            })
        });
        engine.command("commit").unwrap();
        let mut fork = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            engine.0.store.clone(),
        )));
        fork.command("begin").unwrap();
        fork.with(|| {
            crate::context::with(|c| {
                assert_eq!(
                    c.store.cell_name("sales", "amount").unwrap().unwrap().cell,
                    new
                );
                assert_eq!(
                    c.store.cell_result(&old).unwrap().unwrap().type_hash,
                    "number"
                );
            })
        });
        fork.command("commit").unwrap();
    }
}

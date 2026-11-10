//! Immutable formula cells. Names and declaration metadata are separate roots;
//! a namespace edit never changes the meaning of an already stored cell.
use super::*;
use serde_json::Value;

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
    pub(crate) fn cell_bind(&self, scope: &str, name: &str, value: &Name) -> Result<()> {
        if self.cell_formula(&value.cell)?.is_none() {
            return Err("name without a formula cell".into());
        }
        if let Some(previous) = self.cell_name(scope, name)? {
            if canonical_key(&previous)? == canonical_key(value)? {
                return Ok(());
            }
        }
        let key = serde_json::to_string(&(scope, name))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let data = encode(value)?;
        self.write(|tx| {
            tx.open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(key.as_str(), data.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })
    }
    pub(crate) fn cell_clear_errors(&self, path: &str) -> Result<()> {
        self.write(|tx| {
            let mut table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut keys = Vec::new();
            for entry in table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (key, data) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let name: Name = decode(data.value())?;
                if name.metadata["diagnostic"]["path"] == path {
                    keys.push(key.value().to_owned());
                }
            }
            for key in keys {
                table
                    .remove(key.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                self.changed.set(true);
            }
            Ok(())
        })
    }
    pub(crate) fn cell_errors(&self, path: Option<&str>) -> Result<Value> {
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut diagnostics = std::collections::BTreeMap::new();
            for item in table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (_, data) = item.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let name: Name = decode(data.value())?;
                let diagnostic = &name.metadata["diagnostic"];
                if diagnostic.is_object() && path.is_none_or(|path| diagnostic["path"] == path) {
                    diagnostics.insert(canonical_key(diagnostic)?, diagnostic.clone());
                }
            }
            Ok(Value::Array(diagnostics.into_values().collect()))
        })
    }
    pub(crate) fn cell_members(&self, scope: &str) -> Result<Vec<(String, Name)>> {
        let prefix = format!(
            "[{},",
            serde_json::to_string(scope).map_err(|e| crate::CoreError::Storage(e.to_string()))?
        );
        let upper = format!("{prefix}\u{10ffff}");
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut members = Vec::new();
            for item in table
                .range(prefix.as_str()..upper.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (key, data) = item.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let (_, name): (String, String) = serde_json::from_str(key.value())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                members.push((name, decode(data.value())?));
            }
            Ok(members)
        })
    }
    pub(crate) fn cell_names(&self) -> Result<Vec<(String, String, Name)>> {
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let names = table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (key, value) =
                        entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let (scope, name): (String, String) = serde_json::from_str(key.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok((scope, name, decode(value.value())?))
                })
                .collect();
            names
        })
    }
    pub(crate) fn cell_name(&self, scope: &str, name: &str) -> Result<Option<Name>> {
        let key = serde_json::to_string(&(scope, name))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(key.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| decode(data.value()))
                .transpose()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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
        let mut fork =
            crate::Engine::overlay(engine.snapshot().unwrap(), Path::new("cells-context")).unwrap();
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

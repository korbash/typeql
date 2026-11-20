//! Immutable formula cells. Names and declaration metadata are separate roots;
//! a namespace edit never changes the meaning of an already stored cell.
#[cfg(test)]
use crate::formula::ExpressionKind;
use super::*;
#[cfg(test)]
use serde_json::Value;
mod names;
mod codec;
pub(crate) mod operation;
pub(super) mod users;
mod wave;
#[cfg(test)]
mod storage_tests;
pub(super) use names::Draft as NameDraft;
pub(crate) const PROJECT_NAMESPACES: &str = "@project.namespaces";
pub(crate) use wave::Wave;

pub(super) const CELLS: TableDefinition<&[u8; 32], &[u8]> = TableDefinition::new("cells.formulas");
pub(super) const RESULTS: TableDefinition<&[u8; 32], &[u8]> = TableDefinition::new("cells.results");
pub(super) const FILE_SCOPES: TableDefinition<&str, &[u8]> = TableDefinition::new("scopes");
pub(super) const CELL_NAMES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("names");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CellId(pub String);
impl CellId {
    /// Hex is a transport spelling only; all persisted graph keys are SHA-256 bytes.
    fn bytes(&self) -> Result<[u8; 32]> {
        let mut bytes = [0; 32];
        if self.0.len() != 64 { return Err("invalid cell ID".into()); }
        for (byte, pair) in bytes.iter_mut().zip(self.0.as_bytes().chunks_exact(2)) {
            let text = std::str::from_utf8(pair).map_err(|_| crate::CoreError::Invalid("invalid cell ID".into()))?;
            *byte = u8::from_str_radix(text, 16).map_err(|_| crate::CoreError::Invalid("invalid cell ID".into()))?;
        }
        Ok(bytes)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NameKey {
    pub namespace: String,
    pub name: String,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub domain: Option<String>,
}
impl NameKey {
    pub(crate) fn stored(namespace:&str,name:&str)->Self {
        let (name,domain)=name.split_once('\0').map(|(name,domain)|(name,Some(domain.into()))).unwrap_or((name,None));
        Self{namespace:namespace.into(),name:name.into(),domain}
    }
    pub(crate) fn storage_name(&self)->String {match &self.domain {Some(domain)=>format!("{}\0{domain}",self.name),None=>self.name.clone()}}
    fn storage_key(&self) -> Vec<u8> {
        format!("{}\0{}", self.namespace, self.storage_name()).into_bytes()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Input {
    Cell(CellId),
    Name(NameKey),
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum User {
    Cell(CellId),
    Name { key: NameKey, declared_by: String },
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Formula {
    pub operation: operation::Operation,
    pub inputs: Vec<Input>,
}
impl Formula {
    pub(crate) fn id(&self) -> Result<CellId> {
        Ok(CellId(format!(
            "{:x}",
            Sha256::digest(canonical_key(&(&self.operation, &self.inputs))?)
        )))
    }
}
pub(crate) type CellResult = crate::semantic_plan::values::Completed;
#[derive(Clone, Serialize, Deserialize)]
pub struct Name {
    pub cell: CellId,
    /// A direct namespace value reference, distinct from sharing its CellId.
    pub source: Option<NameKey>,
    pub metadata: NameMetadata,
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
            if let Input::Cell(input) = input {
                if self.cell_formula(input)?.is_none() {
                    return Err(format!("unresolved formula input {}", input.0).into());
                }
            }
        }
        let data = codec::formula(formula)?;
        self.write(|tx| {
            tx.open_table(CELLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(&id.bytes()?, data.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        self.cell_register_inputs(&id, formula)?;
        self.cell_garbage.borrow_mut().insert(id.clone());
        self.cell_creations.set(self.cell_creations.get() + 1);
        Ok(id)
    }
    pub(crate) fn cell_formula(&self, id: &CellId) -> Result<Option<Formula>> {
        // Transport probes may carry a non-cell key (for example a namespace).
        // Such a key has no row; only writes require a valid SHA-256 identity.
        let Ok(key) = id.bytes() else { return Ok(None) };
        read!(self, tx, {
            let table = tx
                .open_table(CELLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(&key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| codec::read_formula(data.value()))
                .transpose()
        })
    }
    pub(crate) fn cell_result(&self, id: &CellId) -> Result<Option<CellResult>> {
        let Ok(key) = id.bytes() else { return Ok(None) };
        read!(self, tx, {
            let table = tx
                .open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(&key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| codec::read_result(data.value()))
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
        let formula = self
            .cell_formula(id)?
            .ok_or("result without a formula cell")?;
        result.validate_inputs(&formula)?;
        let data = codec::result(result)?;
        let previous = read!(self, tx, {
            Ok(tx.open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(&id.bytes()?)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|previous| previous.value() == data.as_slice()))
        })?;
        if let Some(unchanged) = previous {
            if !unchanged {
                return Err(crate::CoreError::Internal(format!(
                    "attempt to change immutable cell {} ({:?})", id.0, formula.operation
                )));
            }
            return Ok(());
        }
        self.write(|tx| {
            tx.open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(&id.bytes()?, data.as_slice())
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
fn test_result(value: Value) -> CellResult {
    use crate::formula::{Expression, Metadata};
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::{StaticType, Value as V},
        Expr, Type,
    };
    if let Some(cause) = value["error"].as_str() {
        return CellResult::new(V::Error(cause.into()), StaticType::Error).unwrap();
    }
    CellResult::new(
        V::Literal {
            expression: Expr::Node(Box::new(Expression { meta: Metadata::default(), kind: ExpressionKind::Literal {
                value,
            } })),
        },
        StaticType::Literal(Type::Base(BaseIdentity::Builtin(BuiltinKind::Number))),
    )
    .unwrap()
}
#[cfg(test)]
fn test_value(value: &crate::semantic_plan::values::Value) -> Value {
    use crate::semantic_plan::{values::Value as V, Expr};
    match value {
        V::Literal {
            expression: Expr::Node(node),
        } => match node.as_ref() {
            crate::formula::Expression { kind: ExpressionKind::Literal { value, .. }, .. } => value.clone(),
            _ => panic!("not a test literal"),
        },
        _ => panic!("not a test literal"),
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
            .cell_put(&Formula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::Integer(3)), inputs: vec![] })
            .unwrap();
        db.cell_complete(&cell, &test_result(json!(3))).unwrap();
        let binding = Name {source:None,
            cell: cell.clone(),
            metadata: NameMetadata { declared_by: Some("model".into()), declaration_phase: Some(DeclarationPhase::Module), ..Default::default() },
        };
        for (scope, name) in [
            ("model", "removed"),
            ("model", "retained"),
            ("@sdk", "Integer"),
        ] {
            db.cell_bind(scope, name, &binding).unwrap();
        }
        db.save_module(&crate::storage::modules::ModuleRecord {
                name: "model".into(),
                path: "/model.lua".into(),
                code: "test".into(),
                requires: vec![],
                conservative: vec![],
                exports: vec![
                    NameKey {domain:None,
                        namespace: "model".into(),
                        name: "removed".into(),
                    },
                    NameKey {domain:None,
                        namespace: "model".into(),
                        name: "retained".into(),
                    },
                ],
                ..Default::default()
            })
        .unwrap();
        let creations = db.cell_creations.get();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("model", false, true).unwrap();
        // Untouched output remains visible during this execution; only the
        // completed scope proves it was removed by the new code.
        assert!(db.cell_name("model", "removed").unwrap().is_some());
        assert!(db.cell_previous_name("model", "removed").unwrap().is_some());
        assert!(db.cell_name("@sdk", "Integer").unwrap().is_some());
        db.cell_bind("model", "retained", &binding).unwrap();
        assert_eq!(db.cell_members("model").unwrap().len(), 2);
        db.saved_name_scope_finish("model",false).unwrap();
        assert_eq!(db.cell_members("model").unwrap().len(), 1);
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        assert!(db.cell_name("model", "removed").unwrap().is_none());
        assert_eq!(
            db.cell_name("model", "retained").unwrap().unwrap().cell,
            cell
        );
        assert_eq!(
            test_value(&db.cell_result(&cell).unwrap().unwrap().value),
            json!(3)
        );
        assert_eq!(db.cell_creations.get(), creations);
        assert_eq!(db.cell_refcount(&cell).unwrap(), 2);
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
            .cell_put(&Formula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::Integer(3)), inputs: vec![] })
            .unwrap();
        db.cell_complete(&cell, &test_result(json!({"error":"failure"})))
            .unwrap();
        db.cell_bind(
            "model",
            "saved",
            &Name {source:None,
                cell: cell.clone(),
                metadata: Default::default(),
            },
        )
        .unwrap();
        db.cell_names_begin();
        db.cell_bind_error(
            "broken",
            Name {source:None,
                cell,
                metadata: crate::storage::NameMetadata { declared_by: Some("model".into()), diagnostic: Some(crate::storage::DiagnosticSite::from(crate::storage::DeclarationLocation { path: "test.lua".into(), line: 1 })), ..Default::default() },
            },
        )
        .unwrap();
        assert_eq!(db.cell_errors(None).unwrap().len(), 1);
        assert!(db.cell_name("@error/model", "broken").unwrap().is_some());
        db.reset_request();
        assert!(db.cell_name("model", "saved").unwrap().is_some());
        assert!(db.cell_name("@error/model", "broken").unwrap().is_none());
        assert!(db.cell_errors(None).unwrap().is_empty());
    }
    #[test]
    fn removing_a_name_keeps_aliases_and_historical_cell_results() {
        let db = Store::memory().unwrap();
        let cell = db
            .cell_put(&Formula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::Integer(3)), inputs: vec![] })
            .unwrap();
        db.cell_complete(&cell, &test_result(json!(3))).unwrap();
        let binding = Name {source:None,
            cell: cell.clone(),
            metadata: Default::default(),
        };
        db.cell_bind("model", "old", &binding).unwrap();
        db.cell_bind("model", "alias", &binding).unwrap();
        db.cell_unbind("model", "old").unwrap();
        assert!(db.cell_name("model", "old").unwrap().is_none());
        assert_eq!(db.cell_name("model", "alias").unwrap().unwrap().cell, cell);
        assert_eq!(
            test_value(&db.cell_result(&cell).unwrap().unwrap().value),
            json!(3)
        );
        let writes = db.row_writes.get();
        db.cell_unbind("model", "old").unwrap();
        assert_eq!(db.row_writes.get(), writes);
    }
    #[test]
    fn formula_versions_share_types_but_keep_results_and_names_independent() {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command(crate::Transaction::Begin).unwrap();
        let (old, new) = engine.with(|| {
            crate::context::with(|c| {
                let formula = |factor| Formula { operation: crate::storage::cell_operation::Operation::Fixture("multiply".into(), crate::storage::cell_operation::Datum::from(json!({"factor":factor}))), inputs: vec![] };
                let old = c.store.cell_put(&formula(2)).unwrap();
                let new = c.store.cell_put(&formula(3)).unwrap();
                assert_ne!(old, new);
                let result = test_result(json!({"type":"number"}));
                c.store.cell_complete(&old, &result).unwrap();
                assert!(c.store.cell_result(&new).unwrap().is_none());
                c.store.cell_complete(&new, &result).unwrap();
                c.store
                    .cell_bind(
                        "sales",
                        "amount",
                        &Name {source:None,
                            cell: old.clone(),
                            metadata: Default::default(),
                        },
                    )
                    .unwrap();
                c.store
                    .cell_retarget_candidate(
                        &NameKey {domain:None,
                            namespace: "sales".into(),
                            name: "amount".into(),
                        },
                        "",
                        &old,
                        &new,
                    )
                    .unwrap();
                c.store
                    .cell_bind(
                        "sales",
                        "amount",
                        &Name {source:None,
                            cell: new.clone(),
                            metadata: Default::default(),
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
                    .cell_complete(&old, &test_result(json!({})))
                    .is_err());
                let independent = Store::memory().unwrap();
                assert!(independent.cell_formula(&old).unwrap().is_none());
                assert!(independent.cell_name("sales", "amount").unwrap().is_none());
                (old, new)
            })
        });
        engine.command(crate::Transaction::Commit).unwrap();
        let mut fork = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            engine.0.store.clone(),
        )));
        fork.command(crate::Transaction::Begin).unwrap();
        fork.with(|| {
            crate::context::with(|c| {
                assert_eq!(
                    c.store.cell_name("sales", "amount").unwrap().unwrap().cell,
                    new
                );
                assert_eq!(
                    c.store.cell_result(&old).unwrap().unwrap().type_hash,
                    test_result(json!({"type":"number"})).type_hash
                );
            })
        });
        fork.command(crate::Transaction::Commit).unwrap();
    }
}

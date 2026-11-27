//! Immutable formula cells. Names and declaration metadata are separate roots;
//! a namespace edit never changes the meaning of an already stored cell.
use super::*;
#[cfg(test)]
use crate::formula::ExpressionKind;
#[cfg(test)]
use serde_json::Value;
mod name_key;
mod names;
pub use name_key::{NameKey, NameNamespace, ProjectName};
mod codec;
pub(crate) mod operation;
#[cfg(test)]
mod storage_tests;
pub(super) mod users;
mod wave;
pub(super) use names::Draft as NameDraft;
pub(crate) use wave::Wave;

pub(super) const CELLS: TableDefinition<&[u8; 32], &[u8]> = TableDefinition::new("cells.formulas");
pub(super) const RESULTS: TableDefinition<&[u8; 32], &[u8]> = TableDefinition::new("cells.results");
pub(super) const FILE_SCOPES: TableDefinition<&str, &[u8]> = TableDefinition::new("scopes");
pub(super) const CELL_NAMES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("names");

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellId([u8; 32]);

impl CellId {
    pub(crate) fn digest(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    #[cfg(test)]
    pub(crate) fn fixture(label: &str) -> Self {
        Self::digest(label.as_bytes())
    }
}

impl std::fmt::Display for CellId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl std::fmt::Debug for CellId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::str::FromStr for CellId {
    type Err = crate::CoreError;

    fn from_str(hex: &str) -> Result<Self> {
        if hex.len() != 64 || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
            return Err("invalid cell ID".into());
        }
        let mut bytes = [0; 32];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
                .expect("validated hexadecimal digits");
        }
        Ok(Self(bytes))
    }
}

impl Serialize for CellId {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for CellId {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let hex = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        hex.parse().map_err(serde::de::Error::custom)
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
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Formula {
    #[serde(flatten)]
    pub(crate) operation: operation::Operation,
    pub(crate) inputs: Vec<Input>,
}
impl Formula {
    pub(crate) fn id(&self) -> Result<CellId> {
        Ok(CellId::digest(&canonical_key(&(
            &self.operation,
            &self.inputs,
        ))?))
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
impl Name {
    pub fn report(&self) -> impl Serialize + '_ {
        #[derive(Serialize)]
        struct ReportedName<'a> {
            cell: CellId,
            source: Option<&'a NameKey>,
            metadata: super::name_metadata::ReportedNameMetadata<'a>,
        }
        ReportedName {
            cell: self.cell,
            source: self.source.as_ref(),
            metadata: self.metadata.report(),
        }
    }

    fn dependencies(&self) -> impl Iterator<Item = &NameKey> {
        self.source.iter().chain(
            self.metadata
                .blocked_metric_key
                .iter()
                .filter(|key| self.source.as_ref() != Some(*key)),
        )
    }
}

impl Store {
    pub(crate) fn cell_put(&self, formula: &Formula) -> Result<CellId> {
        let id = formula.id()?;
        if self.cell_has_formula(&id)? {
            return Ok(id);
        }
        // Inputs must already exist. Construction order is a topological order;
        // unresolved/self references cannot accidentally enter the cell graph.
        for input in &formula.inputs {
            if let Input::Cell(input) = input {
                if !self.cell_has_formula(input)? {
                    return Err(format!("unresolved formula input {}", input).into());
                }
            }
        }
        let data = codec::formula(formula)?;
        self.write(|tx| {
            tx.open_table(CELLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(&id.0, data.as_slice())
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
        self.read_cell_formula(id, codec::read_formula)
    }
    pub(super) fn cell_has_formula(&self, id: &CellId) -> Result<bool> {
        Ok(self.read_cell_formula(id, |_| Ok(()))?.is_some())
    }
    fn read_cell_formula<T>(
        &self,
        id: &CellId,
        read: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<Option<T>> {
        let key = id.0;
        read!(self, tx, {
            let table = tx
                .open_table(CELLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(&key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| read(data.value()))
                .transpose()
        })
    }
    pub(crate) fn cell_result(&self, id: &CellId) -> Result<Option<CellResult>> {
        self.read_cell_result(id, codec::read_result)
    }
    pub(crate) fn cell_has_result(&self, id: &CellId) -> Result<bool> {
        Ok(self.read_cell_result(id, |_| Ok(()))?.is_some())
    }
    fn cell_error(&self, id: &CellId) -> Result<Option<crate::error::SemanticError>> {
        self.read_cell_result(id, codec::read_error)?
            .ok_or_else(|| {
                crate::CoreError::Internal(format!("invariant violated: cell {} has no result", id))
            })
    }
    fn read_cell_result<T>(
        &self,
        id: &CellId,
        read: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<Option<T>> {
        let key = id.0;
        read!(self, tx, {
            let table = tx
                .open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(&key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| read(data.value()))
                .transpose()
        })
    }
    /// A cell is written together with its result, so a referenced cell
    /// without one is a broken graph invariant, never a "not ready" state.
    pub(crate) fn cell_result_required(&self, id: &CellId) -> Result<CellResult> {
        self.cell_result(id)?.ok_or_else(|| {
            crate::CoreError::Internal(format!("invariant violated: cell {} has no result", id))
        })
    }
    pub(crate) fn cell_complete(&self, id: &CellId, result: &CellResult) -> Result<()> {
        let formula = self
            .cell_formula(id)?
            .ok_or("result without a formula cell")?;
        result.validate_inputs(&formula)?;
        let data = codec::result(result)?;
        let previous = read!(self, tx, {
            Ok(tx
                .open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(&id.0)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|previous| previous.value() == data.as_slice()))
        })?;
        if let Some(unchanged) = previous {
            if !unchanged {
                return Err(crate::CoreError::Internal(format!(
                    "attempt to change immutable cell {} ({:?})",
                    id, formula.operation
                )));
            }
            return Ok(());
        }
        self.write(|tx| {
            tx.open_table(RESULTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(&id.0, data.as_slice())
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
            expression: Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Literal {
                    value: value.into(),
                },
            })),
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
            crate::formula::Expression {
                kind: ExpressionKind::Literal { value, .. },
                ..
            } => value.clone().into(),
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
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(3),
                ),
                inputs: vec![],
            })
            .unwrap();
        db.cell_complete(&cell, &test_result(json!(3))).unwrap();
        let binding = Name {
            source: None,
            cell: cell.clone(),
            metadata: NameMetadata::fixture("model", None, None),
        };
        for name in ["removed", "retained"] {
            db.cell_bind("model", name, &binding).unwrap();
        }
        db.cell_put_name(
            &NameKey::object("@sdk", "Integer"),
            &Name {
                metadata: NameMetadata::new(
                    NameOwner::from_module("@sdk"),
                    NameProvenance::Builtin { definition: None },
                ),
                ..binding.clone()
            },
        )
        .unwrap();
        db.save_module(&crate::storage::modules::ModuleRecord {
            name: "model".into(),
            path: "/model.lua".into(),
            code: "test".into(),
            requires: vec![],
            conservative: vec![],
            exports: vec![
                NameKey::object("model", "removed"),
                NameKey::object("model", "retained"),
            ],
            ..Default::default()
        })
        .unwrap();
        let creations = db.cell_creations.get();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("model", false, true).unwrap();
        // An output the re-executed code has not declared again is not the
        // current declaration (a cold build has not seen it); it remains
        // the previous name until the completed scope removes it.
        assert!(db.cell_name("model", "removed").unwrap().is_none());
        assert!(db.cell_previous_name("model", "removed").unwrap().is_some());
        assert!(db.cell_name("@sdk", "Integer").unwrap().is_some());
        db.cell_bind("model", "retained", &binding).unwrap();
        assert_eq!(db.cell_members("model").unwrap().len(), 1);
        db.saved_name_scope_finish("model", false).unwrap();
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
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(3),
                ),
                inputs: vec![],
            })
            .unwrap();
        db.cell_complete(&cell, &test_result(json!({"error":"failure"})))
            .unwrap();
        db.cell_bind(
            "model",
            "saved",
            &Name {
                source: None,
                cell: cell.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        db.cell_names_begin();
        db.cell_bind_error(
            "broken",
            cell,
            NameMetadata::diagnostic_name(
                NameOwner::from_module("model"),
                DeclarationLocation {
                    path: "test.lua".into(),
                    line: 1,
                }
                .into(),
                DiagnosticSubject::default(),
            ),
        )
        .unwrap();
        assert_eq!(db.cell_errors(None).unwrap().len(), 1);
        assert!(db
            .cell_get_name(&crate::storage::CellNameKey::Diagnostic {
                module: "model".into(),
                name: "broken".into()
            })
            .unwrap()
            .is_some());
        db.reset_request();
        assert!(db.cell_name("model", "saved").unwrap().is_some());
        assert!(db
            .cell_get_name(&crate::storage::CellNameKey::Diagnostic {
                module: "model".into(),
                name: "broken".into()
            })
            .unwrap()
            .is_none());
        assert!(db.cell_errors(None).unwrap().is_empty());
    }
    #[test]
    fn removing_a_name_keeps_aliases_and_historical_cell_results() {
        let db = Store::memory().unwrap();
        let cell = db
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(3),
                ),
                inputs: vec![],
            })
            .unwrap();
        db.cell_complete(&cell, &test_result(json!(3))).unwrap();
        let binding = Name {
            source: None,
            cell: cell.clone(),
            metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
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
                let formula = |factor| Formula {
                    operation: crate::storage::cell_operation::Operation::fixture(
                        "multiply".into(),
                        crate::storage::cell_operation::Datum::from(json!({"factor":factor})),
                    ),
                    inputs: vec![],
                };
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
                        &Name {
                            source: None,
                            cell: old.clone(),
                            metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                        },
                    )
                    .unwrap();
                assert!(c
                    .store
                    .cell_retarget_candidate(
                        &NameKey::object("sales", "amount"),
                        "fixture",
                        &old,
                        &new,
                    )
                    .unwrap());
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

    fn failed_cell(db: &Store, value: i64, inputs: Vec<CellId>) -> CellId {
        let cell = db
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(value),
                ),
                inputs: inputs.into_iter().map(Input::Cell).collect(),
            })
            .unwrap();
        db.cell_complete(&cell, &test_result(json!({"error":"failure"})))
            .unwrap();
        cell
    }

    fn report(
        db: &Store,
        module: &str,
        key: &str,
        cell: CellId,
        line: u64,
        subject: DiagnosticSubject,
    ) {
        db.cell_bind_error(
            key,
            cell,
            NameMetadata::diagnostic_name(
                NameOwner::from_module(module),
                DeclarationLocation {
                    path: format!("{module}.lua"),
                    line,
                }
                .into(),
                subject,
            ),
        )
        .unwrap();
    }

    fn reported(db: &Store) -> Vec<(String, u64)> {
        db.cell_errors(None)
            .unwrap()
            .into_iter()
            .map(|diagnostic| {
                assert_eq!(diagnostic.message, "failure");
                (diagnostic.site.location.path, diagnostic.site.location.line)
            })
            .collect()
    }

    fn site(name: &str) -> DiagnosticSubject {
        DiagnosticSubject::Site {
            scope: String::new(),
            name: name.into(),
        }
    }

    #[test]
    fn an_inherited_site_error_folds_into_its_diagnosed_origin_in_the_module() {
        let db = Store::memory().unwrap();
        db.cell_names_begin();
        let origin = failed_cell(&db, 1, vec![]);
        let dependent = failed_cell(&db, 2, vec![origin]);
        report(&db, "model", "origin", origin, 1, site("tuple"));
        report(&db, "model", "image", dependent, 2, site("image"));
        let metric = crate::storage::CellNameKey::metric("shop", "score", origin);
        report(
            &db,
            "model",
            "score",
            dependent,
            3,
            DiagnosticSubject::Name(metric),
        );
        report(&db, "reader", "reader", dependent, 1, site("filter"));
        // The publication at line 3 inherits the cause shown at line 1 of the
        // same file and does not repeat it; another file reports its own site.
        assert_eq!(
            reported(&db),
            [("model.lua".to_owned(), 1), ("reader.lua".to_owned(), 1)]
        );
    }

    #[test]
    fn the_error_report_skips_inputs_without_a_formula() {
        let db = Store::memory().unwrap();
        db.cell_names_begin();
        let source = failed_cell(&db, 1, vec![]);
        report(&db, "model", "source", source, 1, site("binding_catalog"));
        let collected = failed_cell(&db, 2, vec![]);
        let dependent = failed_cell(&db, 3, vec![collected]);
        report(&db, "model", "value", dependent, 2, site("value"));
        db.write(|tx| {
            tx.open_table(CELLS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .remove(&collected.0)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            reported(&db),
            [("model.lua".to_owned(), 1), ("model.lua".to_owned(), 2)]
        );
    }
}

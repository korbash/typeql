//! Immutable formula cells. Names and declaration metadata are separate roots;
//! a namespace edit never changes the meaning of an already stored cell.
use super::*;
#[cfg(test)]
use crate::formula::ExpressionKind;
#[cfg(test)]
use serde_json::Value;
use std::sync::{Arc, OnceLock};
mod index;
pub(crate) use index::RevisionIndex;
pub(super) mod manifest;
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

// MessagePack treats this newtype as transparent. Only the redb encoder
// interprets the marker, so ordinary strings resembling IDs remain strings.
pub(super) const CELL_ID_WIRE: &str = "typeql::CellId";

impl CellId {
    pub(super) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub(crate) fn digest(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub(crate) fn bit(self, bit: usize) -> bool {
        self.0[bit / 8] & (0x80 >> (bit % 8)) != 0
    }

    pub(crate) fn common_prefix(self, other: Self) -> usize {
        self.0.iter().zip(other.0).enumerate().find_map(|(index, (a, b))| {
            (a != &b).then(|| index * 8 + (a ^ b).leading_zeros() as usize)
        }).unwrap_or(256)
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
        if serializer.is_human_readable() {
            return serializer.collect_str(self);
        }
        serializer.serialize_newtype_struct(CELL_ID_WIRE, &format_args!("{self}"))
    }
}

impl<'de> Deserialize<'de> for CellId {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Id;
        impl<'de> serde::de::Visitor<'de> for Id {
            type Value = CellId;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a hexadecimal cell ID or a 32-byte record value")
            }

            fn visit_str<E: serde::de::Error>(self, hex: &str) -> std::result::Result<CellId, E> {
                hex.parse().map_err(E::custom)
            }

            fn visit_bytes<E: serde::de::Error>(
                self,
                bytes: &[u8],
            ) -> std::result::Result<CellId, E> {
                bytes
                    .try_into()
                    .map(CellId)
                    .map_err(|_| E::invalid_length(bytes.len(), &self))
            }
        }
        deserializer.deserialize_str(Id)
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
    Module(String),
    Name { key: NameKey, declared_by: String },
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Formula {
    #[serde(flatten)]
    pub(crate) operation: operation::Operation,
    pub(crate) inputs: Vec<Input>,
}
impl Formula {
    /// The type promised on the applicable facts, before extending with Null.
    pub(crate) fn source_declared_type(&self) -> Option<CellId> {
        match (&self.operation, self.inputs.get(1)) {
            (operation::Operation::SourceField { .. }, Some(Input::Cell(id))) => Some(*id),
            _ => None,
        }
    }

    /// A source property's optional applicability predicate. Its domain input
    /// stays the declared base even when the predicate restricts its values.
    pub(crate) fn source_when(&self) -> Option<CellId> {
        match (&self.operation, self.inputs.get(2)) {
            (operation::Operation::SourceField { .. }, Some(Input::Cell(id))) => Some(*id),
            _ => None,
        }
    }

    /// An already selected metric applied to the receiver. The lookup
    /// that selected it keeps its own scope and name subscriptions.
    pub(crate) fn application(receiver: CellId, metric: CellId) -> Self {
        Self {
            operation: operation::Operation::Member(Default::default()),
            inputs: vec![Input::Cell(receiver), Input::Cell(metric)],
        }
    }

    pub(crate) fn piecewise_application(
        receiver: CellId,
        metrics: impl Iterator<Item = CellId>,
    ) -> Self {
        Self {
            operation: operation::Operation::PiecewiseMember(Default::default()),
            inputs: std::iter::once(receiver)
                .chain(metrics)
                .map(Input::Cell)
                .collect(),
        }
    }

    pub(crate) fn id(&self) -> Result<CellId> {
        Ok(CellId::digest(&crate::canonical::key(&(
            &self.operation,
            &self.inputs,
        ))?))
    }
}
pub(crate) type CellResult = crate::semantic_plan::values::Completed;
pub(crate) type CellGraph = im::HashMap<CellId, Arc<Cell>>;

pub(crate) struct Cell {
    pub formula: Formula,
    pub result: CellResult,
    pub source: OnceLock<crate::semantic_plan::source::ResolvedSource>,
    pub dimension: OnceLock<Option<crate::semantic_plan::domains::Domain>>,
    pub declaration_domain: OnceLock<Option<crate::semantic_plan::domains::Domain>>,
    pub subject: OnceLock<Arc<crate::semantic_plan::subject::Term>>,
    pub inverse: OnceLock<Option<crate::invertibility::Invertibility>>,
    pub inverse_step: OnceLock<crate::invertibility::InverseStep>,
    pub metric_leaves: OnceLock<crate::invertibility::MetricLeaves>,
    pub recipe_dependencies: OnceLock<Arc<bindings::RecipeDependencies>>,
    pub static_test: OnceLock<crate::semantic_plan::evaluation::PredicateProof>,
    pub set_premises: OnceLock<Arc<crate::semantic_plan::evaluation::FilterAssumptions>>,
    pub population_identity: OnceLock<CellId>,
    pub stored_key: OnceLock<Option<Arc<CellId>>>,
    pub metric_behind: OnceLock<Option<Arc<CellId>>>,
    pub conditional_read: OnceLock<crate::semantic_plan::values::ConditionalRead>,
    pub pointwise_field: OnceLock<crate::semantic_plan::values::PointwiseField>,
    pub stage_depth: OnceLock<crate::semantic_plan::values::StageDepth>,
    pub scalar_access: OnceLock<crate::semantic_plan::values::ScalarAccess>,
}

impl Cell {
    pub(crate) fn new(formula: Formula, result: CellResult) -> Arc<Self> {
        Arc::new(Self {
            formula,
            result,
            source: OnceLock::new(),
            dimension: OnceLock::new(),
            declaration_domain: OnceLock::new(),
            subject: OnceLock::new(),
            inverse: OnceLock::new(),
            inverse_step: OnceLock::new(),
            metric_leaves: OnceLock::new(),
            recipe_dependencies: OnceLock::new(),
            static_test: OnceLock::new(),
            set_premises: OnceLock::new(),
            population_identity: OnceLock::new(),
            stored_key: OnceLock::new(),
            metric_behind: OnceLock::new(),
            conditional_read: OnceLock::new(),
            pointwise_field: OnceLock::new(),
            stage_depth: OnceLock::new(),
            scalar_access: OnceLock::new(),
        })
    }
}

fn missing_result(id: &CellId) -> crate::CoreError {
    crate::CoreError::Internal(format!("invariant violated: cell {} has no result", id))
}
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

/// Evaluators can also read temporary cells, for example a narrowed branch.
/// A graph edge always returns the same completed cell and its derived data.
pub(crate) trait ReadCells {
    fn cell(&mut self, id: &CellId) -> Result<Arc<Cell>>;

    /// A view that only narrows types can read the original value plans to
    /// resolve logical sources.
    fn source_cell(&mut self, id: &CellId) -> Result<Arc<Cell>> {
        self.cell(id)
    }

    fn builtin_types(&self) -> Option<crate::temporal::Types> {
        None
    }

    fn read(&mut self, id: &CellId) -> Result<(Formula, CellResult)> {
        let cell = self.cell(id)?;
        Ok((cell.formula.clone(), cell.result.clone()))
    }
}

impl<F: FnMut(&CellId) -> Result<(Formula, CellResult)>> ReadCells for F {
    fn cell(&mut self, id: &CellId) -> Result<Arc<Cell>> {
        let (formula, result) = self(id)?;
        Ok(Cell::new(formula, result))
    }
}

impl<'a, 'b> ReadCells for &'a mut (dyn ReadCells + 'b) {
    fn builtin_types(&self) -> Option<crate::temporal::Types> {
        (**self).builtin_types()
    }
    fn cell(&mut self, id: &CellId) -> Result<Arc<Cell>> {
        (**self).cell(id)
    }

    fn source_cell(&mut self, id: &CellId) -> Result<Arc<Cell>> {
        (**self).source_cell(id)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CellReader<'a>(&'a Store);

impl ReadCells for CellReader<'_> {
    fn builtin_types(&self) -> Option<crate::temporal::Types> {
        Some(self.0.sdk_types().clone())
    }
    fn cell(&mut self, id: &CellId) -> Result<Arc<Cell>> {
        self.0.require_cell(id)
    }
}

pub(crate) type LocalCells = std::collections::BTreeMap<CellId, Arc<Cell>>;

pub(crate) struct CellOverlay<'a> {
    pub store: &'a Store,
    pub local: &'a LocalCells,
}

impl CellOverlay<'_> {
    /// An optional synthesized formula need not be present. Ordinary graph
    /// edges must use ReadCells::cell, which reports a missing dependency.
    pub(crate) fn get(&self, id: &CellId) -> Option<Arc<Cell>> {
        self.local.get(id).cloned().or_else(|| self.store.cell(id))
    }
}

impl ReadCells for CellOverlay<'_> {
    fn builtin_types(&self) -> Option<crate::temporal::Types> {
        Some(self.store.sdk_types().clone())
    }
    fn cell(&mut self, id: &CellId) -> Result<Arc<Cell>> {
        self.get(id).ok_or_else(|| missing_result(id))
    }
}

impl Store {
    pub(crate) fn fetch(&self) -> CellReader<'_> {
        CellReader(self)
    }

    /// Resolve a request formula in the immutable graph before extending its
    /// local overlay. Only ordinary inputs are valid here. CASE substitutions
    /// under assumptions can change the meaning of an input and stay separate.
    pub(crate) fn temporary_cell(
        &self,
        evaluator: &mut crate::semantic_plan::evaluation::Evaluator,
        local: &mut LocalCells,
        formula: Formula,
    ) -> Result<(CellId, Arc<Cell>)> {
        self.temporary_with(evaluator, local, formula, |_| None)
    }

    pub(crate) fn temporary_with(
        &self,
        evaluator: &mut crate::semantic_plan::evaluation::Evaluator,
        local: &mut LocalCells,
        formula: Formula,
        retained: impl FnOnce(CellId) -> Option<Arc<Cell>>,
    ) -> Result<(CellId, Arc<Cell>)> {
        use crate::interrupt::{count_work, WorkKind};
        let id = formula.id()?;
        if let Some(cell) = self.cell(&id) {
            crate::interrupt::check()?;
            count_work(WorkKind::TemporaryStoredHits);
            return Ok((id, cell));
        }
        if let Some(cell) = local.get(&id) {
            crate::interrupt::check()?;
            count_work(WorkKind::TemporaryLocalHits);
            return Ok((id, cell.clone()));
        }
        if self.can_reuse_plan() {
            if let Some(cell) = retained(id) {
                crate::interrupt::check()?;
                count_work(WorkKind::TemporaryRetainedHits);
                local.insert(id, cell.clone());
                return Ok((id, cell));
            }
        }
        let result = crate::cell_evaluation::evaluate(evaluator, &formula, CellOverlay { store: self, local })?;
        count_work(WorkKind::TemporaryEvaluations);
        let cell = Cell::new(formula, result);
        local.insert(id, cell.clone());
        Ok((id, cell))
    }

    /// Publish one complete immutable vertex and register its forward inputs.
    pub(crate) fn save_cell(&self, formula: Formula, result: CellResult) -> Result<CellId> {
        let id = formula.id()?;
        result.validate_inputs(&formula)?;
        if let Some(previous) = self.cell(&id) {
            if codec::result(&previous.result)? != codec::result(&result)? {
                return Err(crate::CoreError::Internal(format!(
                    "attempt to change immutable cell {id} ({:?})",
                    formula.operation
                )));
            }
            return Ok(id);
        }
        let cell = Cell::new(formula, result);
        let mut inputs = self.fetch();
        crate::semantic_plan::source::cell_source(&cell, &mut inputs)?;
        if matches!(cell.result.value, crate::semantic_plan::values::Value::Metric(_)) {
            crate::invertibility::prepare(&id, &cell, &mut inputs)?;
            crate::semantic_plan::subject::prepare(&id, &cell, &mut inputs)?;
        }
        self.save_formula(id, &cell.formula)?;
        self.save_result(id, &cell.result)?;
        self.graph.borrow_mut().insert(id, cell);
        Ok(id)
    }

    #[cfg(test)]
    pub(crate) fn cell_put(&self, formula: &Formula) -> Result<CellId> {
        let id = formula.id()?;
        if !self.cell_has_formula(&id)? {
            self.save_formula(id, formula)?;
        }
        Ok(id)
    }

    fn save_formula(&self, id: CellId, formula: &Formula) -> Result<()> {
        // No publishing a formula before the cells it references.
        for input in &formula.inputs {
            if let Input::Cell(input) = input {
                if !self.cell_has_formula(input)? {
                    return Err(format!("unresolved formula input {input}").into());
                }
            }
        }
        let data = codec::formula(formula)?;
        self.write(|tx| {
            tx.open_table(CELLS)
                .map_err(storage_error)?
                .insert(&id.0, data.as_slice())
                .map_err(storage_error)?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        self.cell_register_inputs(&id, formula)?;
        self.writer()?.cell_garbage.borrow_mut().insert(id);
        self.cell_creations.set(self.cell_creations.get() + 1);
        Ok(())
    }

    pub(super) fn load_cells(&self) -> Result<()> {
        let graph = read!(self, tx, {
            let formulas = tx.open_table(CELLS).map_err(storage_error)?;
            let results = tx.open_table(RESULTS).map_err(storage_error)?;
            let mut graph = CellGraph::new();
            for row in formulas.iter().map_err(storage_error)? {
                let (id, formula) = row.map_err(storage_error)?;
                let id = CellId(*id.value());
                let Some(result) = results.get(&id.0).map_err(storage_error)? else {
                    // Unit fixtures exercise incomplete writes directly.
                    #[cfg(test)]
                    {
                        continue;
                    }
                    #[cfg(not(test))]
                    {
                        return Err(missing_result(&id));
                    }
                };
                let formula = codec::read_formula(formula.value())?;
                let result = codec::read_result(result.value())?;
                result.validate_inputs(&formula)?;
                graph.insert(id, Cell::new(formula, result));
            }
            Ok(graph)
        })?;
        *self.graph.borrow_mut() = graph;
        Ok(())
    }

    pub(crate) fn cell(&self, id: &CellId) -> Option<Arc<Cell>> {
        self.graph.borrow().get(id).cloned()
    }

    pub(crate) fn require_cell(&self, id: &CellId) -> Result<Arc<Cell>> {
        self.cell(id).ok_or_else(|| missing_result(id))
    }

    pub(crate) fn formula(&self, id: &CellId) -> Result<Option<Formula>> {
        if let Some(cell) = self.cell(id) {
            return Ok(Some(cell.formula.clone()));
        }
        // Unit fixtures can create intentionally incomplete formula rows.
        #[cfg(test)]
        if self.transaction.borrow().is_some() || self.read_transaction.borrow().is_some() {
            return read!(self, tx, {
                let table = tx.open_table(CELLS).map_err(storage_error)?;
                table
                    .get(&id.0)
                    .map_err(storage_error)?
                    .map(|data| codec::read_formula(data.value()))
                    .transpose()
            });
        }
        Ok(None)
    }

    pub(super) fn cell_has_formula(&self, id: &CellId) -> Result<bool> {
        #[cfg(test)]
        {
            return self.formula(id).map(|formula| formula.is_some());
        }
        #[cfg(not(test))]
        {
            Ok(self.cell(id).is_some())
        }
    }

    pub(crate) fn result(&self, id: &CellId) -> Result<Option<CellResult>> {
        Ok(self.cell(id).map(|cell| cell.result.clone()))
    }

    fn cell_error(&self, id: &CellId) -> Result<Option<crate::error::SemanticError>> {
        match &self.require_cell(id)?.result.value {
            crate::semantic_plan::values::Value::Error(error) => Ok(Some(error.clone())),
            _ => Ok(None),
        }
    }

    pub(crate) fn require_result(&self, id: &CellId) -> Result<CellResult> {
        Ok(self.require_cell(id)?.result.clone())
    }
    #[cfg(test)]
    pub(crate) fn cell_complete(&self, id: &CellId, result: &CellResult) -> Result<()> {
        let formula = self.formula(id)?.ok_or("result without a formula cell")?;
        result.validate_inputs(&formula)?;
        if let Some(previous) = self.cell(id) {
            if codec::result(&previous.result)? != codec::result(result)? {
                return Err(crate::CoreError::Internal(format!(
                    "attempt to change immutable cell {} ({:?})",
                    id, formula.operation
                )));
            }
            return Ok(());
        }
        self.save_result(*id, result)?;
        self.graph
            .borrow_mut()
            .insert(*id, Cell::new(formula, result.clone()));
        Ok(())
    }

    fn save_result(&self, id: CellId, result: &CellResult) -> Result<()> {
        let data = codec::result(result)?;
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
pub(super) fn test_result(value: Value) -> CellResult {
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
            test_value(&db.result(&cell).unwrap().unwrap().value),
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
        db.abort_unit_names();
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
            test_value(&db.result(&cell).unwrap().unwrap().value),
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
                assert!(c.store.result(&new).unwrap().is_none());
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
                assert!(c.store.result(&old).unwrap().is_some());
                assert!(c
                    .store
                    .cell_complete(&old, &test_result(json!({})))
                    .is_err());
                let independent = Store::memory().unwrap();
                assert!(independent.formula(&old).unwrap().is_none());
                assert!(independent.cell_name("sales", "amount").unwrap().is_none());
                (old, new)
            })
        });
        engine.command(crate::Transaction::Commit).unwrap();
        let mut fork = crate::Engine::for_store(engine.0.store.clone());
        fork.command(crate::Transaction::Begin).unwrap();
        fork.with(|| {
            crate::context::with(|c| {
                assert_eq!(
                    c.store.cell_name("sales", "amount").unwrap().unwrap().cell,
                    new
                );
                assert_eq!(
                    c.store.result(&old).unwrap().unwrap().type_hash,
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
    fn module_failures_share_origins_without_hiding_unrelated_diagnostics() {
        use crate::interrupt::{WorkCounters, WorkKind};

        let db = Store::memory().unwrap();
        db.cell_names_begin();
        let mut origins = Vec::new();
        for i in 0..64 {
            let module = format!("failed{i}");
            let mut diagnostic = DiagnosticSite::from(DeclarationLocation {
                path: format!("{module}.lua"),
                line: 1,
            });
            diagnostic.code = Some(DiagnosticCode::ModuleFailure);
            let cell = failed_cell(&db, i, vec![]);
            origins.push(cell);
            db.cell_bind_error(
                "abort",
                cell,
                NameMetadata::diagnostic_name(
                    NameOwner::from_module(module),
                    diagnostic,
                    site("lua"),
                ),
            )
            .unwrap();
        }
        // All cells have the same message. Only a graph dependency should
        // suppress a reader's diagnostic, even for an individual file query.
        let inherited = failed_cell(&db, 64, vec![origins[0]]);
        let separate = failed_cell(&db, 65, vec![]);
        report(&db, "reader", "use", inherited, 2, site("reader"));
        report(&db, "other", "local", separate, 3, site("other"));
        let check = |path: Option<&str>, expected: u64| {
            let work = WorkCounters::default();
            let _scope = work.enter();
            let errors = db.cell_errors(path).unwrap();
            assert_eq!(work.count(WorkKind::DiagnosticOrigins), expected);
            errors
        };
        assert!(check(Some("clean.lua"), 64).is_empty());
        assert!(check(Some("reader.lua"), 65).is_empty());
        let all = check(None, 66);
        assert_eq!(all.len(), 65);
        for (path, count) in [("failed0.lua", 64), ("other.lua", 65)] {
            let errors = check(Some(path), count);
            assert_eq!(errors.len(), 1);
            assert!(all.contains(&errors[0]));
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

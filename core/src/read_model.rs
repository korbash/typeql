//! Reads of the last published revision (architecture §6.4, §7). Every request
//! first waits for the one workspace rebuild covering all saves made before it;
//! a reader then pins a redb read transaction and never runs Lua. Editor queries
//! are answered on the builder thread after that wait (one queue per workspace);
//! reports and owner reads use the same published revision in parallel.
//!
//! A position the published revision cannot resolve (an uncaptured or stale
//! scope, an unknown member) has no descriptor; the client gets an empty reply.
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::{
    storage::{CellNameKey as Key, DeclarationLocation, NameMetadata, ProjectName, Store},
    CoreError,
};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};
mod description;
pub use description::*;
mod metrics;
use metrics::metric_packet;
pub(crate) use metrics::selection_binding;

#[derive(Clone)]
pub struct PublishedModel {
    pub(crate) cells: crate::storage::CellGraph,
    pub(crate) index: crate::storage::RevisionIndex,
    pub(crate) database: Arc<redb::Database>,
    pub(crate) snapshot: Arc<redb::ReadTransaction>,
    pub(crate) plans: Arc<crate::sql::planner::Plans>,
    pub(crate) publication: Arc<()>,
    pub(crate) statistics: Arc<std::sync::Mutex<Option<crate::data_tests::batch::Batch>>>,
    pub(crate) configuration: Option<(String, String)>,
}
mod request;
pub use crate::dimension_display::{CompiledProjection, Projection};
pub use crate::sql::CompiledQuery;
pub use crate::storage::{CellName, CellNameKey, CellUser};
pub use request::*;
pub use typeql_protocol::protocol::SavedSource;

pub type CellInventory = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Serialize)]
#[serde(untagged)]
pub enum Inspection {
    Cell(Option<CellInspection>),
    Names(BTreeMap<String, Vec<NameCandidate>>),
    Candidates(Vec<NameCandidate>),
}

#[derive(Serialize)]
pub struct CellInspection {
    pub formula: crate::storage::CellFormula,
    pub result: crate::semantic_plan::values::Completed,
    pub users: Vec<crate::storage::CellUser>,
    pub refcount: u64,
}

#[derive(Deserialize, Serialize)]
pub struct NameCandidate {
    pub cell: String,
    pub location: InspectionLocation,
    pub declared_by: String,
    pub message: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct InspectionLocation {
    path: Option<String>,
    line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<typeql_protocol::lua::SyntaxRange>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum ModelInspection {
    Dimension(Box<crate::dimension_display::Projection>),
    Metric(ExpressionView),
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ExplorerOutput {
    Compiled(Box<CompiledProjection>),
    Dimension(Box<Projection>),
    Document(Box<crate::explorer::ExplorerDocument>),
}

pub struct SavedDiagnostic {
    pub message: String,
    pub line: usize,
    pub range: Option<typeql_protocol::lua::SyntaxRange>,
    pub related: Vec<(crate::lua_boundary::DeclarationLocation, Option<String>)>,
}

#[derive(PartialEq, Serialize)]
#[serde(untagged)]
pub enum InventoryScope {
    Namespace(String),
    SystemKey(CellNameKey),
}

fn inventory_member(key: &Key) -> Option<(&str, String)> {
    let (namespace, name) = key.member()?;
    let namespace = namespace.public()?;
    let name = match key.domain() {
        Some(domain) => format!("{name}\0{domain}"),
        None => name.to_owned(),
    };
    Some((namespace, name))
}

pub(crate) fn saved_name_key(
    address: &typeql_protocol::protocol::SavedAddress,
) -> Result<Key, CoreError> {
    Ok(match &address.domain {
        Some(domain) => Key::metric(&address.namespace, &address.name, domain.parse()?),
        None => Key::object(&address.namespace, &address.name),
    })
}

impl PublishedModel {
    pub fn revision(&self) -> Result<u64, CoreError> {
        Store::reader(self)?.saved_revision()
    }

    pub fn explorer(&self, request: ExplorerRequest) -> Result<ExplorerOutput, CoreError> {
        self.explore(request, None)
    }

    /// Compile with a snapshot accepted for this request. Opening and displaying
    /// model objects do not consult physical planning options.
    pub fn explorer_with_cost(
        &self,
        request: ExplorerRequest,
        options: crate::statistics::PlanningOptions,
    ) -> Result<ExplorerOutput, CoreError> {
        self.explore(request, Some(options))
    }

    fn explore(
        &self,
        request: ExplorerRequest,
        options: Option<crate::statistics::PlanningOptions>,
    ) -> Result<ExplorerOutput, CoreError> {
        let (max_lag, cost) = match &request {
            ExplorerRequest::Compile(request) => (request.max_lag, options),
            _ => (None, None),
        };
        self.with_reader_options(max_lag, cost, |store, engine| match request {
            ExplorerRequest::Open(request) => open_saved(store, engine, request)
                .map(Box::new)
                .map(ExplorerOutput::Document),
            ExplorerRequest::Display(request) => {
                crate::dimension_display::read(store, engine, request)
                    .map(Box::new)
                    .map(ExplorerOutput::Dimension)
            }
            ExplorerRequest::Compile(request) => {
                crate::dimension_display::compile(store, engine, request)
                    .map(Box::new)
                    .map(ExplorerOutput::Compiled)
            }
        })
    }

    fn with_reader<T>(
        &self,
        read: impl FnOnce(&Store, &crate::Engine) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        self.with_reader_options(None, None, read)
    }

    fn with_reader_options<T>(
        &self,
        max_lag: Option<u64>,
        cost: Option<crate::statistics::PlanningOptions>,
        read: impl FnOnce(&Store, &crate::Engine) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let store = Store::reader_with_cost(self, max_lag, cost)?;
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            store.clone(),
        )));
        engine.with(|| read(&store, &engine))
    }

    pub fn diagnostics(&self, path: Option<&str>) -> Result<Vec<crate::CellDiagnostic>, CoreError> {
        Store::reader(self)?.cell_errors(path)
    }

    pub fn checked_diagnostics(
        &self,
        path: Option<&str>,
    ) -> Result<Vec<crate::CellDiagnostic>, CoreError> {
        self.with_reader(|store, engine| {
            let mut diagnostics = store.cell_errors(path)?;
            let diagnosed = store
                .cell_diagnostic_names(None)?
                .into_iter()
                .filter(|(_, name)| name.metadata.diagnostic().is_some())
                .map(|(_, name)| name.cell)
                .collect();
            let files = match path {
                Some(path) => vec![path.to_owned()],
                None => store.returned_view_paths()?,
            };
            for file in files {
                if let Some(diagnostic) =
                    crate::dimension_display::check_returned(store, engine, &file, &diagnosed)?
                {
                    diagnostics.push(diagnostic);
                }
            }
            Ok(diagnostics)
        })
    }

    pub fn document_diagnostics(
        &self,
        path: &str,
    ) -> Result<(SavedSource, Vec<SavedDiagnostic>), CoreError> {
        let store = Store::reader(self)?;
        let source = store.saved_source(path)?;
        let errors = if source.model {
            // Diagnostic locations still reside in Name metadata. Keep the
            // original metadata presentation for rebuild and inspect.
            self.checked_diagnostics(Some(path))?
                .into_iter()
                .map(|row| SavedDiagnostic {
                    range: row.site.range,
                    line: row.site.location.line as usize,
                    message: row.message,
                    related: row.site.related.into_iter().map(|related| {
                        (related.location, related.name)
                    }).collect(),
                })
                .collect()
        } else {
            source
                .syntax
                .iter()
                .map(|syntax| SavedDiagnostic {
                    message: syntax.message.clone(),
                    line: syntax.line,
                    range: Some(syntax.range.clone()),
                    related: Vec::new(),
                })
                .collect()
        };
        Ok((source, errors))
    }

    pub fn inspect(&self, target: InspectTarget) -> Result<Inspection, CoreError> {
        let store = Store::reader(self)?;
        let (rows, name) = match target {
            InspectTarget::Cell { cell } => {
                let Ok(id) = cell.parse() else {
                    return Ok(Inspection::Cell(None));
                };
                let Some(formula) = store.formula(&id)? else {
                    return Ok(Inspection::Cell(None));
                };
                return Ok(Inspection::Cell(Some(CellInspection {
                    formula: formula,
                    result: store.require_result(&id)?,
                    users: store.cell_users(&id)?,
                    refcount: store.cell_refcount(&id)?,
                })));
            }
            InspectTarget::Namespace { namespace, name } => {
                (store.cell_namespace_members(&namespace.into())?, name)
            }
            InspectTarget::Diagnostics { module } => {
                (store.cell_diagnostic_names(Some(&module))?, None)
            }
            InspectTarget::CallOutput { call, name } => (store.cell_call_outputs(&call)?, name),
        };
        let mut names: BTreeMap<String, Vec<NameCandidate>> = BTreeMap::new();
        for (key, binding) in rows {
            let is_error = matches!(key, Key::Diagnostic { .. });
            let name = match &key {
                Key::Diagnostic { name, .. }
                | Key::Project(ProjectName::CallOutput { name, .. }) => name.clone(),
                _ => inventory_member(&key).map_or_else(|| key.to_string(), |(_, name)| name),
            };
            let metadata = &binding.metadata;
            let location = metadata
                .diagnostic()
                .map(|site| &site.location)
                .or(metadata.definition());
            names.entry(name).or_default().push(NameCandidate {
                cell: binding.cell.to_string(),
                location: InspectionLocation {
                    path: location.map(|place| place.path.clone()),
                    line: location.map(|place| place.line),
                    range: metadata.diagnostic().and_then(|site| site.range.clone()),
                },
                declared_by: metadata.owner().to_owned(),
                message: is_error
                    .then(|| store.cell_error_message(&binding))
                    .transpose()?,
            });
        }
        Ok(match name {
            Some(name) => Inspection::Candidates(names.remove(&name).unwrap_or_default()),
            None => Inspection::Names(names),
        })
    }

    pub fn names(&self) -> Result<Vec<(InventoryScope, String, CellName)>, CoreError> {
        Ok(Store::reader(self)?
            .cell_names()?
            .into_iter()
            .map(|(key, binding)| {
                if let Some((namespace, name)) = inventory_member(&key) {
                    (
                        InventoryScope::Namespace(namespace.to_owned()),
                        name,
                        binding,
                    )
                } else {
                    (InventoryScope::SystemKey(key), String::new(), binding)
                }
            })
            .collect())
    }

    pub fn cells(&self) -> Result<CellInventory, CoreError> {
        let store = Store::reader(self)?;
        let mut cells = CellInventory::new();
        for (key, binding) in store.cell_names()? {
            let Some((scope, name)) = inventory_member(&key) else {
                continue;
            };
            let path = binding
                .metadata
                .definition()
                .map(|location| location.path.as_str());
            let module = path
                .map(|path| store.module_namespace(path))
                .unwrap_or_else(|| scope.to_owned());
            cells
                .entry(module)
                .or_default()
                .insert(format!("{scope}::{name}"), binding.cell.to_string());
        }
        Ok(cells)
    }

    pub fn schema(&self) -> Result<Vec<SchemaTable>, CoreError> {
        self.with_reader(|store, _| inspect_schema(store))
    }

    /// Generate SQL for each published table without executing it or
    /// consulting the ordinary query plan cache.
    pub fn data_tests(&self) -> Result<Vec<crate::data_tests::DataTest>, CoreError> {
        self.with_reader(|store, _| crate::data_tests::data_tests(store))
    }

    /// Reuse compiled checks across readers of this immutable publication.
    /// Access credentials, source slice and run results never enter the template.
    pub fn statistics_manifest(
        &self,
        scope: crate::statistics::AccessScope,
        slice: Option<String>,
    ) -> Result<crate::statistics::StatisticsManifest, CoreError> {
        let mut memo = self
            .statistics
            .lock()
            .map_err(|_| CoreError::Internal("statistics template lock poisoned".into()))?;
        if memo.is_none() {
            *memo =
                Some(self.with_reader(|store, _| crate::data_tests::batch::Batch::build(store))?);
        }
        Ok(memo.as_ref().unwrap().manifest(scope, slice))
    }

    pub fn inspect_model(&self, selector: InspectSelector) -> Result<ModelInspection, CoreError> {
        self.with_reader(|store, engine| inspect_model(store, engine, selector))
    }

    pub fn expression(
        &self,
        request: ExpressionRead,
    ) -> Result<Option<ExpressionView>, CoreError> {
        self.with_reader(|store, engine| {
            if store.module_unavailable(&request.path)? {
                return Ok(None);
            }
            match read_expression(store, engine, &request) {
                Err(CoreError::UnavailableReference(_)) => Ok(None),
                result => result,
            }
        })
    }
}

fn inspect_model(
    store: &Store,
    engine: &crate::Engine,
    selector: InspectSelector,
) -> Result<ModelInspection, CoreError> {
    use crate::lua_boundary::DisplayScope;
    use crate::semantic_plan::values::{StaticType, Value as OwnedValue};
    let mut scope = DisplayScope::default();
    let cell = match selector {
        InspectSelector::File { path } => {
            crate::dimension_display::returned_dimension(store, &path, &mut scope)?
        }
        InspectSelector::Name { namespace, name } => {
            let mut bindings = store
                .cell_namespace_members(&namespace.clone().into())?
                .into_iter()
                .filter(|(key, _)| key.member().is_some_and(|(_, member)| member == name));
            let (key, binding) = bindings.next().ok_or("unknown saved name")?;
            if bindings.next().is_some() {
                return Err("saved name has multiple declaration domains".into());
            }
            let completed = store.require_result(&binding.cell)?;
            if let OwnedValue::Error(cause) = completed.value {
                return Err(cause.into());
            }
            let path = binding
                .metadata
                .definition()
                .map_or("", |location| location.path.as_str());
            if matches!(completed.r#type, StaticType::Metric(_)) {
                let types = TypePresentation::current(engine, store, path)?;
                let descriptor =
                    binding_descriptor(&key, &binding.cell, &name, &binding.metadata, Some(path));
                let packet = metric_packet(
                    store,
                    engine,
                    &types,
                    &binding.cell,
                    &name,
                    path,
                    Some(&descriptor),
                )?
                .ok_or("saved name is not an inspectable metric")?;
                return Ok(ModelInspection::Metric(packet));
            }
            scope.path = Some(path.into());
            scope.namespace = Some(namespace);
            binding.cell
        }
    };
    let view = crate::dimension_display::project(store, engine, &cell, &scope)?;
    Ok(ModelInspection::Dimension(Box::new(view)))
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct SchemaTable {
    table: String,
    schema: String,
    #[serde(flatten)]
    content: SchemaContent,
    /// The row key of the table (semantics §5.4): the inference rule and the
    /// key columns, e.g. a union key `(IS_BOT, ID)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    row_key: Option<SchemaRowKey>,
    /// The number of records of a catalog (`tq.catalog`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rows: Option<usize>,
    /// Declared maximum end-to-end lag in seconds. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_lag: Option<u64>,
    /// Columns marked `tq.unused`: never read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unused: Vec<String>,
    /// Recoveries that select this table, with the explanation of every
    /// promised property (semantics §5.4.1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recoveries: Vec<SchemaRecovery>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct SchemaRowKey {
    rule: String,
    columns: Vec<String>,
    premises: Vec<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct SchemaRecovery {
    target: String,
    identity: String,
    /// Selected source names mapped to their tables or catalogs.
    sources: BTreeMap<String, String>,
    /// The reads that enumerate the facts (semantics §5.4.2): the tables of
    /// the whole set, or the parts of a partition.
    enumerators: Vec<String>,
    /// Every recipe of every promised property, one per read that recovers
    /// it, in view order and then by table.
    fields: Vec<SchemaDerivation>,
    /// Every binding of every table of the record by its formula.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stored: Vec<SchemaStored>,
}

/// A binding of a table of a recovery record (architecture §3.10 `stored`).
#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct SchemaStored {
    formula: String,
    table: String,
    slot: String,
    /// `whole`, `optional` or `part`.
    kind: String,
}

/// How one promised property is recovered: the rule, the columns, the row
/// key of the read and the premises.
#[derive(serde::Deserialize, serde::Serialize)]
struct SchemaDerivation {
    field: String,
    rule: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    columns: Vec<String>,
    row_key: Vec<String>,
    premises: Vec<String>,
}

/// A readable table lists its fields; a table whose binding or contract is
/// invalid is reported with its cause instead of failing the whole schema.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
enum SchemaContent {
    Fields {
        name: String,
        fields: Vec<SchemaField>,
    },
    Skipped {
        skipped: String,
    },
}

impl SchemaContent {
    fn name(&self) -> &str {
        match self {
            Self::Fields { name, .. } => name,
            Self::Skipped { .. } => "",
        }
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
struct SchemaField {
    name: String,
    column: String,
    kind: String,
    r#type: String,
    returns: String,
    nullable: bool,
    unique: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc: Option<String>,
}

pub(crate) fn inspect_schema(store: &Store) -> Result<Vec<SchemaTable>, CoreError> {
    use crate::storage::bindings::{BindingKind, Contract};
    let mut tables = Vec::new();
    let mut table_keys = Vec::new();
    let mut bindings = store.bindings_with_causes(BindingKind::Table)?;
    bindings.extend(store.bindings_with_causes(BindingKind::Catalog)?);
    for (key, binding, cause) in bindings {
        let Contract::Representation(rep) = binding.contract else {
            continue;
        };
        // A catalog is named by its publication; its rows are in the model.
        let (database, table, rows) = match &rep.storage {
            crate::storage::bindings::Storage::Table {
                database, table, ..
            } => (database.clone(), table.clone(), None),
            crate::storage::bindings::Storage::Finite { rows } => {
                ("catalog".to_owned(), rep.name.clone(), Some(rows.len()))
            }
        };
        let read = match cause {
            Some(cause) => Err(cause),
            None => schema_fields(store, &rep),
        };
        let row_key = match &read {
            Ok(_) => match store.row_key(&key)? {
                Some(row_key) => Some(SchemaRowKey {
                    rule: row_key.rule.name().into(),
                    columns: row_key.parts.into_iter().map(|part| part.column).collect(),
                    premises: row_key
                        .premises
                        .iter()
                        .map(|premise| store.premise_text(premise))
                        .collect::<Result<_, CoreError>>()?,
                }),
                None => None,
            },
            Err(_) => None,
        };
        let content = match read {
            Ok((name, fields)) => SchemaContent::Fields { name, fields },
            Err(error) if error.invalidates_command() => return Err(error),
            Err(error) => SchemaContent::Skipped {
                skipped: error.to_string(),
            },
        };
        table_keys.push(key);
        tables.push(SchemaTable {
            table,
            schema: database,
            rows,
            content,
            row_key,
            max_lag: rep.max_lag,
            unused: rep.unused.clone(),
            recoveries: vec![],
        });
    }
    schema_recoveries(store, &table_keys, &mut tables)?;
    tables.sort_by(|a, b| {
        (&a.table, &a.schema, a.content.name()).cmp(&(&b.table, &b.schema, b.content.name()))
    });
    Ok(tables)
}

/// A stored formula in `typeql schema` shows at most this many nodes: one with
/// shared subterms would otherwise grow exponentially with its cells.
const SCHEMA_FORMULA_NODES: usize = 200;

fn schema_recoveries(
    store: &Store,
    table_keys: &[String],
    tables: &mut [SchemaTable],
) -> Result<(), CoreError> {
    use crate::storage::bindings::{BindingKind, Contract};
    let label = |key: &str| -> Result<String, CoreError> {
        Ok(
            match store.physical_binding(key)?.map(|binding| binding.contract) {
                Some(Contract::Representation(source)) => match source.storage.table() {
                    Some((database, table)) => format!("{database}.{table}"),
                    None => source.name,
                },
                _ => key.into(),
            },
        )
    };
    for (_, binding) in store.published_bindings(BindingKind::Recovery)? {
        let Contract::Recovery(recovery) = binding.contract else {
            continue;
        };
        // A require_storage proof does not provide another query implementation.
        if !recovery.is_automatic() {
            continue;
        }
        let target = match store.require_result(&recovery.target.cell(store)?)?.r#type {
            crate::semantic_plan::values::StaticType::Set(dtype) => dtype.presentation()?,
            _ => continue,
        };
        let mut sources = BTreeMap::new();
        for (name, key) in &recovery.sources {
            sources.insert(name.clone(), label(key)?);
        }
        // Every recipe, in view order and then by table.
        let mut fields = Vec::new();
        let names = crate::storage::bindings::columns(store, &recovery.target_selection.cell(store)?)?;
        for (name, _) in &names {
            for (_, field) in recovery.recipes(name) {
                let row_key = match field
                    .source
                    .as_ref()
                    .and_then(|source| recovery.sources.get(source))
                {
                    Some(key) => match store.row_key(key) {
                        Ok(Some(row_key)) if row_key.parts.is_empty() => {
                            vec![row_key.rule.name().into()]
                        }
                        Ok(Some(row_key)) => {
                            row_key.parts.into_iter().map(|part| part.column).collect()
                        }
                        _ => vec![],
                    },
                    None => vec![],
                };
                fields.push(SchemaDerivation {
                    field: field.field.clone(),
                    rule: field.rule.clone(),
                    source: field.source.clone(),
                    columns: field.columns.clone(),
                    row_key,
                    premises: field.premises.clone(),
                });
            }
        }
        let enumerators = recovery
            .enumerators()
            .map(|(_, read)| read.source.clone())
            .collect::<Vec<_>>();
        // The index rendered over the stored fact, by table and slot.
        let mut stored = Vec::new();
        let mut fetch = store.fetch();
        let mut names = |cell: &crate::storage::CellId| crate::module_graph::derivation::metric_name(store, cell);
        for formula in recovery.stored.iter().filter(|formula| formula.field.is_none()) {
            let term = crate::semantic_plan::subject::term(&formula.formula, &mut fetch)?;
            let rendered = crate::recoverability::Deriver {
                columns: &[],
                fetch: &mut fetch,
                names: &mut names,
            }
            .render_within(&term, &mut { SCHEMA_FORMULA_NODES })?;
            stored.push(SchemaStored {
                formula: rendered,
                table: formula.table.clone(),
                slot: formula.slot.clone(),
                kind: formula.kind.name().into(),
            });
        }
        stored.sort_by(|a, b| (&a.table, &a.slot).cmp(&(&b.table, &b.slot)));
        for key in recovery
            .sources
            .values()
            .collect::<std::collections::BTreeSet<_>>()
        {
            if let Some(index) = table_keys.iter().position(|table| table == key) {
                tables[index].recoveries.push(SchemaRecovery {
                    target: target.clone(),
                    identity: if recovery.is_fact_value() {
                        format!(
                            "({})",
                            recovery
                                .fact_value
                                .iter()
                                .map(|projection| projection.field.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    } else {
                        recovery.identity.clone()
                    },
                    sources: sources.clone(),
                    enumerators: enumerators.clone(),
                    stored: stored.clone(),
                    fields: fields
                        .iter()
                        .map(|field| SchemaDerivation {
                            field: field.field.clone(),
                            rule: field.rule.clone(),
                            source: field.source.clone(),
                            columns: field.columns.clone(),
                            row_key: field.row_key.clone(),
                            premises: field.premises.clone(),
                        })
                        .collect(),
                });
            }
        }
    }
    Ok(())
}

/// The documentation of the declared property a column reads directly.
fn direct_doc(store: &Store, cell: &crate::storage::CellId) -> Result<Option<String>, CoreError> {
    use crate::storage::cell_operation::Operation;
    let mut fetch = store.fetch();
    let crate::semantic_plan::subject::Term::Leaf(leaf) = crate::semantic_plan::subject::term(cell, &mut fetch)?
    else {
        return Ok(None);
    };
    let Some(Operation::SourceField { key, .. }) =
        store.formula(&leaf)?.map(|formula| formula.operation)
    else {
        return Ok(None);
    };
    let name = crate::storage::CellNameKey::metric(key.namespace.as_str(), key.name, key.domain);
    Ok(store
        .cell_get_name(&name)?
        .and_then(|binding| binding.metadata.doc().map(str::to_owned)))
}

fn schema_fields(
    store: &Store,
    rep: &crate::storage::bindings::Representation,
) -> Result<(String, Vec<SchemaField>), CoreError> {
    use crate::{
        semantic_plan::{
            identity::BuiltinKind,
            values::{StaticType, Value as OwnedValue},
            Type,
        },
        storage::bindings::columns,
        type_presentation,
    };
    let null = Type::builtin(BuiltinKind::Null);
    let StaticType::Set(domain) = store.require_result(&rep.domain.cell(store)?)?.r#type else {
        return Err("physical representation has no dimension type".into());
    };
    let mut fields = Vec::new();
    for (name, cell) in columns(store, &rep.selection.cell(store)?)? {
        let result = store.require_result(&cell)?;
        let (OwnedValue::Metric(plan), StaticType::Metric(dtype)) = (result.value, result.r#type)
        else {
            return Err("physical column must be a metric".into());
        };
        let data_type = crate::semantics::scalar(&dtype.result, &null, false)?.dtype;
        fields.push(SchemaField {
            column: name.clone(),
            name,
            kind: dtype.result.storage_kind()?.as_str().into(),
            r#type: type_presentation::owned(&data_type, &[])?.name.clone(),
            returns: type_presentation::owned(&dtype.result, &[])?.name.clone(),
            nullable: plan.properties.nullable,
            unique: plan.unique,
            doc: direct_doc(store, &cell)?,
        });
    }
    Ok((type_presentation::owned(&domain, &[])?.name.clone(), fields))
}

/// A projection of the current saved Name/Cell. No SDK object restoration,
/// physical bindings, expression evaluation or persistent inspection cells.
fn open_saved(
    store: &Store,
    engine: &crate::Engine,
    request: SavedOpen,
) -> Result<crate::explorer::ExplorerDocument, CoreError> {
    use crate::explorer::model::{Definition, Document, Link, LinkKind};
    use crate::semantic_plan::values::{StaticType, Value as OwnedValue};
    let SavedOpen {
        address,
        document_url,
        options,
    } = request;
    address.validate().map_err(CoreError::Invalid)?;
    let key = saved_name_key(&address)?;
    let candidate = store
        .cell_get_name(&key)?
        .filter(|candidate| candidate.cell.to_string() == address.cell)
        .ok_or("Сохранённое имя удалено или изменено. Откройте новую ссылку из редактора.")?;
    let formula = store
        .formula(&candidate.cell)?
        .ok_or("Сохранённая ячейка отсутствует")?;
    let completed = store.require_result(&candidate.cell)?;
    let (kind, result, domain) = match &completed.r#type {
        StaticType::Metric(dtype) => (LinkKind::Metric, &dtype.result, Some(&dtype.domain)),
        StaticType::Set(dtype) => (LinkKind::Dimension, dtype, None),
        _ => return Err("Сохранённое имя не является метрикой или множеством.".into()),
    };
    let presentation = TypePresentation::current(
        engine,
        store,
        candidate
            .metadata
            .definition()
            .map_or("", |location| location.path.as_str()),
    )?;
    let type_link = |dtype: &crate::semantic_plan::Type| -> Result<Link, CoreError> {
        let form = presentation.owned(engine, store, dtype)?;
        Ok(Link {
            name: form.name,
            kind: Some(LinkKind::Dimension),
            definition: form.definition.map(Definition::from),
            ..Link::default()
        })
    };
    let result = type_link(result)?;
    let definition = candidate
        .metadata
        .definition()
        .cloned()
        .map(Definition::from);
    let version = store.read_revision().to_string();
    let mut doc = Document {
        link: Link {
            name: address.name.clone(),
            namespace: Some(address.namespace.clone()),
            display_name: Some(format!("{}.{}", address.namespace, address.name)),
            semantic_id: Some(address.cell.clone()),
            kind: Some(kind),
            named: Some(true),
            definition,
            description: candidate.metadata.doc().map(str::to_owned),
            version: Some(1),
            functions: Some(Vec::new()),
            common_functions: Some(Vec::new()),
            saved: Some(address.clone()),
            ..Link::default()
        },
        cell_formula: Some(formula),
        type_label: result.name.clone(),
        types: vec![result],
        source: domain.map(type_link).transpose()?,
        ..Document::default()
    };
    if let OwnedValue::Metric(plan) = &completed.value {
        doc.link.nullable = Some(plan.properties.nullable);
        doc.link.invertible = Some(plan.unique);
    } else if matches!(completed.r#type, StaticType::Set(_)) {
        let scope = crate::lua_boundary::DisplayScope {
            path: candidate
                .metadata
                .definition()
                .map(|location| location.path.clone()),
            ..Default::default()
        };
        let display = crate::dimension_display::project(store, engine, &candidate.cell, &scope)?;
        doc.metrics = display
            .columns
            .iter()
            .map(|column| {
                let name = column.name.clone();
                let target = column.r#type.name.clone();
                let binding = &column.binding;
                Ok(Document {
                    link: Link {
                        name,
                        semantic_id: Some(column.cell.to_string()),
                        kind: Some(LinkKind::Metric),
                        definition: binding.definition.clone().map(Definition::from),
                        namespace: Some(binding.namespace.clone()),
                        description: binding.description.clone(),
                        version: Some(1),
                        nullable: Some(column.nullable),
                        applicability: Some(column.applicability),
                        functions: Some(Vec::new()),
                        common_functions: Some(Vec::new()),
                        ..Link::default()
                    },
                    type_label: target.clone(),
                    types: vec![Link {
                        name: target,
                        kind: Some(LinkKind::Dimension),
                        definition: column.r#type.definition.clone().map(Definition::from),
                        ..Link::default()
                    }],
                    source: Some(doc.link.clone()),
                    ..Document::default()
                })
            })
            .collect::<Result<Vec<_>, CoreError>>()?;
    }
    crate::explorer::open(doc, &address.url(), &version, document_url, options)
}
/// A table published in a namespace (architecture §3.10 `tables`).
pub(crate) struct PublishedTable {
    key: String,
    representation: crate::storage::bindings::Representation,
}

impl PublishedTable {
    pub(crate) fn domain(&self, store: &Store) -> Result<crate::storage::CellId, CoreError> {
        Ok(self.representation.domain.cell(store)?)
    }
    fn header(&self, store: &Store) -> Result<metrics::TableHeader, CoreError> {
        use crate::storage::bindings::Storage;
        let storage = match &self.representation.storage {
            Storage::Table {
                database, table, ..
            } => format!("{database}.{table}"),
            Storage::Finite { .. } => "catalog".into(),
        };
        let mut columns =
            crate::storage::bindings::columns(store, &self.representation.selection.cell(store)?)?
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>();
        columns.extend(self.representation.unused.iter().cloned());
        let definition = store
            .cell_get_name(&Key::Project(ProjectName::Binding(self.key.clone())))?
            .and_then(|binding| binding.metadata.definition().cloned());
        Ok(metrics::TableHeader {
            name: self.representation.name.clone(),
            storage,
            binding: Some(self.representation.name.clone()),
            definition,
            columns,
        })
    }
}

/// Current tables and catalogs published in `namespace`, by name.
pub(crate) fn published_tables(
    store: &Store,
    namespace: &str,
) -> Result<Vec<(String, PublishedTable)>, CoreError> {
    use crate::storage::bindings::{BindingKind, Contract};
    let prefix = format!("{namespace}.");
    let mut tables = Vec::new();
    for kind in [BindingKind::Table, BindingKind::Catalog] {
        for (key, binding) in store.published_bindings(kind)? {
            let Contract::Representation(representation) = binding.contract else {
                continue;
            };
            let Some(name) = representation
                .name
                .strip_prefix(&prefix)
                .filter(|name| !name.contains('.'))
            else {
                continue;
            };
            tables.push((
                name.to_owned(),
                PublishedTable {
                    key,
                    representation,
                },
            ));
        }
    }
    tables.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(tables)
}

fn namespace_address(
    store: &Store,
    path: &str,
    namespace: &Namespace,
) -> Result<Option<String>, CoreError> {
    Ok(match namespace {
        Namespace::Sdk => Some("@sdk".into()),
        Namespace::Global(name) => Some(name.clone()),
        Namespace::File(suffix) => Some(crate::file_namespace_name(
            &store.canonical_file_path(path),
            "",
            suffix.as_deref(),
        )),
    })
}

fn read_expression(
    store: &Store,
    engine: &crate::Engine,
    request: &ExpressionRead,
) -> Result<Option<ExpressionView>, CoreError> {
    let ExpressionRead {
        path,
        expression,
        declaration,
        reference,
        sdk_callables,
        sdk_exports,
    } = request;
    let parts: Vec<_> = expression.split('.').collect();
    if declaration.is_none()
        && reference.is_none()
        && parts
            .iter()
            .any(|p| p.is_empty() || !p.chars().all(|c| c == '_' || c.is_alphanumeric()))
    {
        return Ok(None);
    }

    let types = TypePresentation::current(engine, store, path)?;
    let mut namespace = None;
    match reference {
        Some(Reference::Literal(literal)) => {
            use crate::{
                datum::Datum,
                semantic_plan::{identity::BuiltinKind, Type},
            };
            let kind = match literal {
                Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_) => BuiltinKind::Number,
                Datum::String(_) => BuiltinKind::String,
                Datum::Boolean(_) => BuiltinKind::Bool,
                Datum::Null => BuiltinKind::Null,
                _ => return Ok(None),
            };
            let form = types.owned(engine, store, &Type::builtin(kind))?;
            return Ok(Some(ExpressionView::Fact {
                name: expression.clone(),
                r#type: form,
            }));
        }
        // `t.NAME = formula` prepares a column: columns are not metrics and
        // are never read through `t`.
        Some(Reference::Member { receiver, .. })
            if declaration.is_some() && matches!(**receiver, Reference::Table { .. }) =>
        {
            return Ok(None);
        }
        Some(Reference::Table {
            domain,
            database,
            table,
        }) => {
            return metrics::read_table(
                store,
                engine,
                &types,
                metrics::TableRows::Reference(domain),
                path,
                metrics::TableHeader {
                    name: expression.clone(),
                    storage: format!("{database}.{table}"),
                    binding: None,
                    definition: None,
                    columns: Vec::new(),
                },
            )
            .map(Some);
        }
        Some(Reference::LuaGlobal(name)) => {
            return Ok(Some(ExpressionView::Function(FunctionView {
                name: name.clone(),
                parameters: Vec::new(),
                variadic: true,
                declaration: None,
            })));
        }
        Some(
            reference @ (Reference::Unary { .. }
            | Reference::Binary { .. }
            | Reference::Call { .. }
            | Reference::Member { .. }
            | Reference::LocalDimension { .. }
            | Reference::Qualified { .. }),
        ) => {
            return metrics::read_reference(store, engine, &types, reference, path, expression)
                .map(Some);
        }
        Some(Reference::Namespace {
            qualification: Some(qualification),
            ..
        }) => {
            namespace = namespace_address(store, path, qualification)?;
            if namespace.is_none() {
                return Ok(None);
            }
        }
        _ => {}
    }
    let (key, cell) = if let Some(ExportSite { name, line }) = declaration {
        // Positions identify a published export for editor presentation only.
        let mut matches = std::collections::BTreeSet::new();
        for key in store.source_export_names(path)? {
            if let Some(binding) = store.cell_get_name(&key)? {
                let Some(location) = binding.metadata.definition() else {
                    continue;
                };
                if key.public_export()
                    && key.member().is_some_and(|(_, actual)| actual == name)
                    && location.line == *line as u64 + 1
                    && store.canonical_file_path(&location.path) == store.canonical_file_path(path)
                {
                    matches.insert((key.clone(), binding.cell));
                }
            }
        }
        if matches.len() != 1 {
            return Ok(None);
        }
        matches.into_iter().next().unwrap()
    } else {
        let Some(Reference::Namespace {
            namespace: reference,
            members,
            ..
        }) = reference
        else {
            return Ok(None);
        };
        let sdk = matches!(reference, Namespace::Sdk);
        let Some(address) = namespace_address(store, path, reference)? else {
            return Ok(None);
        };
        if !sdk
            && store
                .cell_get_name(&Key::Project(ProjectName::Namespace(address.clone())))?
                .is_none()
        {
            return Ok(None);
        }
        let Some((name, rest)) = members.split_first() else {
            let mut entries = Vec::new();
            if sdk {
                for callable in sdk_callables {
                    entries.push(NamespaceMember {
                        name: callable.name.clone(),
                        kind: NamespaceMemberKind::Function,
                        type_label: Some("Lua function".into()),
                    });
                }
            }
            for name in engine.namespace_names(&address, Vec::new())? {
                if sdk && !sdk_exports.contains(&name) {
                    continue;
                }
                let Some(candidate) = store.cell_get_name(&Key::object(&address, &name))? else {
                    continue;
                };
                let completed = store.require_result(&candidate.cell)?;
                use crate::semantic_plan::values::StaticType;
                let (kind, type_label) = match completed.r#type {
                    StaticType::Metric(dtype) => (
                        NamespaceMemberKind::Expression,
                        Some(types.owned(engine, store, &dtype.result)?.name),
                    ),
                    StaticType::Set(_) if sdk && name == "String" => (
                        NamespaceMemberKind::Dimension,
                        Some("String or String(T) for a text parsing target".into()),
                    ),
                    StaticType::Set(dtype) => (
                        NamespaceMemberKind::Dimension,
                        Some(types.describe_type(&dtype, None)?.name),
                    ),
                    StaticType::Callable => (NamespaceMemberKind::Function, None),
                    _ => continue,
                };
                entries.push(NamespaceMember {
                    name,
                    kind,
                    type_label,
                });
            }
            if !sdk {
                for (name, _) in published_tables(store, &address)? {
                    entries.push(NamespaceMember {
                        name,
                        kind: NamespaceMemberKind::Table,
                        type_label: Some("table".into()),
                    });
                }
            }
            return Ok(Some(ExpressionView::Namespace {
                name: if sdk { "typeql".into() } else { address },
                members: entries,
            }));
        };
        if sdk && !sdk_exports.contains(name) {
            return Ok(None);
        }
        if sdk && rest.is_empty() {
            if let Some(callable) = sdk_callables.iter().find(|callable| callable.name == *name) {
                return Ok(Some(ExpressionView::Function(FunctionView {
                    name: name.clone(),
                    parameters: callable.parameters.clone(),
                    variadic: callable.variadic,
                    declaration: Some(FunctionDeclaration {
                        definition: DeclarationLocation {
                            path: callable.path.clone(),
                            line: callable.line as u64,
                        },
                        description: callable.description.clone(),
                        details: None,
                    }),
                })));
            }
        }
        // A published table is an object of the namespace; its name is not a
        // set or a metric.
        if let Some((_, table)) = published_tables(store, &address)?
            .into_iter()
            .find(|(table, _)| table == name)
        {
            let domain = table.domain(store)?;
            if !rest.is_empty() {
                return metrics::read_chain(
                    store,
                    engine,
                    &types,
                    &domain,
                    rest,
                    path,
                    namespace.as_deref(),
                )
                .map(Some);
            }
            return metrics::read_table(
                store,
                engine,
                &types,
                metrics::TableRows::Cell(domain),
                path,
                table.header(store)?,
            )
            .map(Some);
        }
        let Some(candidate) = store.cell_get_name(&Key::object(&address, name))? else {
            return Ok(None);
        };
        if !rest.is_empty() {
            return metrics::read_chain(
                store,
                engine,
                &types,
                &candidate.cell,
                rest,
                path,
                namespace.as_deref(),
            )
            .map(Some);
        }
        (Key::object(&address, name), candidate.cell.clone())
    };
    let (_, exported_name) = key.member().ok_or("expected a namespace member")?;
    let binding = store
        .cell_get_name(&key)?
        .into_iter()
        .find(|candidate| candidate.cell == cell)
        .map(|candidate| binding_descriptor(&key, &cell, exported_name, &candidate.metadata, None));
    if let Some(formula) = store.formula(&cell)? {
        if let crate::storage::cell_operation::Operation::CodeExport(callable) = formula.operation {
            let Some(code) = store.module_callable(&callable)? else {
                return Ok(None);
            };
            return Ok(Some(ExpressionView::Function(FunctionView {
                name: exported_name.into(),
                parameters: code.parameters,
                variadic: code.vararg,
                declaration: Some(FunctionDeclaration {
                    definition: DeclarationLocation {
                        path: code.path,
                        line: code.line,
                    },
                    description: code
                        .documentation
                        .as_ref()
                        .and_then(|doc| doc.description.clone()),
                    details: Some(FunctionDetails {
                        fallbacks: code.fallbacks,
                        documentation: code.documentation,
                    }),
                }),
            })));
        }
    }
    let scope = crate::lua_boundary::DisplayScope {
        path: Some(path.into()),
        namespace,
        ..Default::default()
    };
    let reference_name = parts.last().copied().unwrap_or(exported_name);
    metrics::cell_packet(
        store,
        engine,
        &types,
        &cell,
        reference_name,
        &scope,
        binding.as_ref(),
    )
}
/// Presentation of the already selected Name, never an alias search by Cell.
/// The effective spelling comes from the executed saved Scope views, without changing object spellings.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct BindingView {
    pub cell: String,
    pub namespace: String,
    pub domain: Option<String>,
    pub exported_name: String,
    pub effective_name: String,
    pub imported_in: Option<String>,
    pub definition: Option<DeclarationLocation>,
    pub description: Option<String>,
}

pub(crate) fn binding_descriptor(
    key: &crate::storage::CellNameKey,
    cell: &crate::storage::CellId,
    effective: &str,
    metadata: &NameMetadata,
    imported_in: Option<&str>,
) -> BindingView {
    let (namespace, exported_name) = key
        .member()
        .expect("binding descriptor requires a namespace member");
    let domain = key.domain().map(ToString::to_string);
    BindingView {
        cell: cell.to_string(),
        namespace: namespace.to_string(),
        domain,
        exported_name: exported_name.to_owned(),
        effective_name: effective.into(),
        imported_in: imported_in.map(str::to_owned),
        definition: metadata.definition().cloned(),
        description: metadata.doc().map(str::to_owned),
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PresentedType {
    key: String,
    pub name: String,
    pub definition: Option<DeclarationLocation>,
}

/// One transient inventory per pinned request, from current file Scope and Names.
/// Lua locals and declaration source names never supply visible aliases.
#[derive(Default)]
pub(crate) struct TypePresentation {
    aliases: Vec<crate::type_presentation::Alias>,
    definitions: Vec<Option<DeclarationLocation>>,
}
impl TypePresentation {
    pub(crate) fn current(
        engine: &crate::Engine,
        _store: &Store,
        path: &str,
    ) -> Result<Self, CoreError> {
        engine.with(|| Self::active(path))
    }
    pub(crate) fn active(path: &str) -> Result<Self, CoreError> {
        let rows =
            crate::context::with(|context| context.module_graph.borrow().visible_types(path))?;
        let mut types = Self::default();
        for (name, dtype, definition) in rows {
            types.definitions.push(definition);
            types.aliases.push(crate::type_presentation::Alias {
                dtype,
                name,
                index: types.definitions.len(),
            });
        }
        crate::type_presentation::sort_aliases(&mut types.aliases);
        Ok(types)
    }
    pub(crate) fn owned(
        &self,
        _engine: &crate::Engine,
        store: &Store,
        dtype: &crate::semantic_plan::Type,
    ) -> Result<PresentedType, CoreError> {
        self.with_definitions(store, dtype)
    }
    pub(crate) fn with_definitions(
        &self,
        store: &Store,
        dtype: &crate::semantic_plan::Type,
    ) -> Result<PresentedType, CoreError> {
        use crate::semantic_plan::{identity::BaseIdentity, values::StaticType, Type};
        // Definition fallback only: visible alias spelling is still chosen by
        // describe from the exact saved file Scope. No global alias search.
        let named_definition = |namespace: &str,
                                name: &str|
         -> Result<Option<DeclarationLocation>, CoreError> {
            let Some(binding) = store.cell_get_name(&Key::object(namespace, name))? else {
                return Ok(None);
            };
            let StaticType::Set(actual) = store.require_result(&binding.cell)?.r#type else {
                return Ok(None);
            };
            if &actual != dtype {
                return Ok(None);
            }
            Ok(binding.metadata.definition().cloned())
        };
        let definition = match dtype {
            Type::Base(BaseIdentity::Builtin(kind)) => named_definition("@sdk", kind.name())?,
            Type::Base(BaseIdentity::Declared(declaration))
            | Type::OpaqueSubset { declaration, .. } => {
                named_definition(&declaration.namespace, &declaration.name)?
            }
            Type::Set(_) => {
                let mut definition = None;
                for (_, binding) in store.cell_namespace_members(&"@sdk".into())? {
                    if let StaticType::Set(candidate) = store.require_result(&binding.cell)?.r#type
                    {
                        if &candidate == dtype {
                            definition = binding.metadata.definition().cloned();
                            break;
                        }
                    }
                }
                definition
            }
            _ => None,
        };
        self.describe_type(dtype, definition.as_ref())
    }
    pub(crate) fn describe_type(
        &self,
        dtype: &crate::semantic_plan::Type,
        fallback: Option<&DeclarationLocation>,
    ) -> Result<PresentedType, CoreError> {
        let form = crate::type_presentation::owned(dtype, &self.aliases)?;
        let definition = form
            .alias_index
            .and_then(|index| self.definitions.get(index - 1))
            .map(Option::as_ref)
            .unwrap_or(fallback);
        Ok(PresentedType {
            key: crate::explorer::type_ids::encode(dtype)?,
            name: form.name.clone(),
            definition: definition.cloned(),
        })
    }
}

#[cfg(test)]
mod saved_explorer_tests {
    use super::*;
    use crate::{
        semantic_plan::{
            identity::{BaseIdentity, BuiltinKind},
            values::{Completed, MetricPlan, MetricType, Source, StaticType, Value as OwnedValue},
            Expr, Type,
        },
        storage::{CellFormula, CellName},
    };
    fn number() -> Type {
        Type::Base(BaseIdentity::Builtin(BuiltinKind::Number))
    }
    #[test]
    fn saved_metric_links_distinguish_domains_and_never_fall_back_after_removal() {
        let store = Store::memory().unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            store.clone(),
        )));
        let cell = engine.with(|| {
            engine.0.command(crate::Transaction::Begin).unwrap();
            let cell = store
                .cell_put(&CellFormula {
                    operation: crate::storage::cell_operation::Operation::fixture(
                        "saved-metric-link-fixture".into(),
                        crate::storage::cell_operation::Datum::Integer(7),
                    ),
                    inputs: vec![],
                })
                .unwrap();
            let expr = Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: 7.into() },
            }));
            store
                .cell_complete(
                    &cell,
                    &Completed::new(
                        OwnedValue::Metric(MetricPlan {
                            shape: crate::model::MetricShape::Scalar,
                            source: Source::Nominal { domain: number() },
                            expression: expr,
                            properties: crate::metric_properties::Properties { nullable: false },
                            unique: false,
                        }),
                        StaticType::Metric(MetricType {
                            domain: number(),
                            result: number(),
                        }),
                    )
                    .unwrap(),
                )
                .unwrap();
            for domain in ["left", "right"] {
                store
                    .cell_bind(
                        "sample",
                        &format!("score\0{domain}"),
                        &CellName {
                            source: None,
                            cell: cell.clone(),
                            metadata: NameMetadata::fixture("fixture", None, Some(domain.into())),
                        },
                    )
                    .unwrap();
            }
            engine.0.command(crate::Transaction::Commit).unwrap();
            cell
        });
        let open = |domain: Option<&str>| {
            ExplorerRequest::Open(SavedOpen {
                address: typeql_protocol::protocol::SavedAddress {
                    cell: cell.to_string(),
                    namespace: "sample".into(),
                    name: "score".into(),
                    domain: domain.map(|label| crate::storage::CellId::fixture(label).to_string()),
                },
                options: None,
                document_url: None,
            })
        };
        for domain in ["left", "right"] {
            let result = engine
                .published()
                .unwrap()
                .explorer(open(Some(domain)))
                .unwrap();
            let opened = serde_json::to_value(result).unwrap();
            assert_eq!(opened["document"]["description"], domain);
            assert_eq!(
                opened["document"]["saved"]["domain"],
                crate::storage::CellId::fixture(domain).to_string()
            );
            typeql_protocol::contract::validate("ExplorerOpened", &opened).unwrap();
        }
        assert!(engine.published().unwrap().explorer(open(None)).is_err());
        engine.with(|| {
            engine.0.command(crate::Transaction::Begin).unwrap();
            store.cell_unbind("sample", "score\0left").unwrap();
            engine.0.command(crate::Transaction::Commit).unwrap();
        });
        assert!(engine
            .published()
            .unwrap()
            .explorer(open(Some("left")))
            .err()
            .unwrap()
            .to_string()
            .contains("удалено или изменено"));
        let right = engine
            .published()
            .unwrap()
            .explorer(open(Some("right")))
            .unwrap();
        assert_eq!(
            serde_json::to_value(right).unwrap()["document"]["description"],
            "right"
        );
    }
    #[test]
    fn saved_revision_zero_and_one_are_presentation_strings_in_a_read_only_context() {
        use crate::explorer::model::LinkKind;
        let owner = crate::Engine::memory().unwrap();
        owner.with(|| {
            owner.0.command(crate::Transaction::Begin).unwrap();
            owner.0.command(crate::Transaction::Commit).unwrap();
        });
        let reader = Store::reader(&owner.published().unwrap()).unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            reader.clone(),
        )));
        engine.with(|| {
            let before = reader.stats();
            for version in ["0", "1"] {
                let document = crate::explorer::model::Document {
                    link: crate::explorer::model::Link {
                        name: "logical".into(),
                        kind: Some(LinkKind::Dimension),
                        version: Some(1),
                        functions: Some(Vec::new()),
                        common_functions: Some(Vec::new()),
                        ..Default::default()
                    },
                    type_label: "Number".into(),
                    types: vec![crate::explorer::model::Link {
                        name: "Number".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                let opened = crate::explorer::open(document, "", version, None, None).unwrap();
                let opened = serde_json::to_value(opened).unwrap();
                assert_eq!(opened["version"], version);
                assert_eq!(opened["resource"]["version"], version);
                typeql_protocol::contract::validate("ExplorerOpened", &opened).unwrap();
            }
            let after = reader.stats();
            assert_eq!(before.object_writes, after.object_writes);
            assert_eq!(before.record_write_bytes, after.record_write_bytes);
            assert_eq!(before.cells_created, after.cells_created);
        });
    }
    #[test]
    fn saved_explorer_reads_logical_result_and_exact_current_name_without_bindings() {
        let store = Store::memory().unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            store.clone(),
        )));
        let cell = engine.with(|| {
            engine.0.command(crate::Transaction::Begin).unwrap();
            let formula = CellFormula {
                operation: crate::storage::cell_operation::Operation::fixture(
                    "saved-explorer-fixture".into(),
                    crate::storage::cell_operation::Datum::Integer(7),
                ),
                inputs: vec![],
            };
            let cell = store.cell_put(&formula).unwrap();
            let expression = Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: 7.into() },
            }));
            store
                .cell_complete(
                    &cell,
                    &Completed::new(
                        OwnedValue::Metric(MetricPlan {
                            shape: crate::model::MetricShape::Scalar,
                            source: Source::Nominal { domain: number() },
                            expression: expression.clone(),
                            properties: crate::metric_properties::Properties { nullable: false },
                            unique: false,
                        }),
                        StaticType::Metric(MetricType {
                            domain: number(),
                            result: number(),
                        }),
                    )
                    .unwrap(),
                )
                .unwrap();
            for (name, line, doc) in [("first", 3, "First export"), ("second", 9, "Second export")]
            {
                store
                    .cell_bind(
                        "sample",
                        name,
                        &CellName {
                            source: None,
                            cell: cell.clone(),
                            metadata: NameMetadata::fixture(
                                "fixture",
                                Some(DeclarationLocation {
                                    path: "/sample.lua".into(),
                                    line: line,
                                }),
                                Some(doc.into()),
                            ),
                        },
                    )
                    .unwrap();
            }
            engine.0.command(crate::Transaction::Commit).unwrap();
            cell
        });
        let address = |name: &str| typeql_protocol::protocol::SavedAddress {
            cell: cell.to_string(),
            namespace: "sample".into(),
            name: name.into(),
            domain: None,
        };
        let open = |name: &str| {
            ExplorerRequest::Open(SavedOpen {
                address: address(name),
                document_url: None,
                options: Some(ExplorerOptions {
                    kind: "graph".into(),
                    direction: "out".into(),
                    depth: 1,
                    ..Default::default()
                }),
            })
        };
        let published = engine.published().unwrap();
        let before = published.cells().unwrap();
        for (name, line, doc) in [("first", 3, "First export"), ("second", 9, "Second export")] {
            let opened = serde_json::to_value(published.explorer(open(name)).unwrap()).unwrap();
            let document = &opened["document"];
            assert_eq!(document["name"], name);
            assert_eq!(document["saved"]["cell"], cell.to_string());
            assert_eq!(document["definition"]["line"], line);
            assert_eq!(document["description"], doc);
            assert_eq!(document["typeLabel"], "Number");
            assert_eq!(document["source"]["name"], "Number");
            assert_eq!(document["cellFormula"]["operation"], "fixture");
            typeql_protocol::contract::validate("ExplorerOpened", &opened).unwrap();
            let repeat = serde_json::to_value(published.explorer(open(name)).unwrap()).unwrap();
            assert_eq!(opened, repeat, "saved reads are stable");
        }
        assert_eq!(before, published.cells().unwrap());
        let compile = ExplorerRequest::Compile(DisplayRequest {
            max_lag: None,
            selector: DisplayTarget::Name {
                saved: address("first"),
            },
            scope: None,
        });
        assert!(published
            .explorer(compile)
            .err()
            .unwrap()
            .to_string()
            .contains("dimension display requires the request file scope"));
        engine.with(|| {
            engine.0.command(crate::Transaction::Begin).unwrap();
            store.cell_unbind("sample", "first").unwrap();
            // The same Cell remains live under another Name: removal must still fail.
            engine.0.command(crate::Transaction::Commit).unwrap();
        });
        assert!(engine
            .published()
            .unwrap()
            .explorer(open("first"))
            .err()
            .unwrap()
            .to_string()
            .contains("удалено или изменено"));
        engine.with(|| {
            engine.0.command(crate::Transaction::Begin).unwrap();
            let other = store
                .cell_put(&CellFormula {
                    operation: crate::storage::cell_operation::Operation::fixture(
                        "saved-other".into(),
                        crate::storage::cell_operation::Datum::Integer(8),
                    ),
                    inputs: vec![],
                })
                .unwrap();
            let result = store.require_result(&cell).unwrap();
            store.cell_complete(&other, &result).unwrap();
            store
                .cell_bind(
                    "sample",
                    "first",
                    &CellName {
                        source: None,
                        cell: other,
                        metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                    },
                )
                .unwrap();
            engine.0.command(crate::Transaction::Commit).unwrap();
        });
        assert!(engine
            .published()
            .unwrap()
            .explorer(open("first"))
            .err()
            .unwrap()
            .to_string()
            .contains("удалено или изменено"));
        engine.with(|| {
            engine.0.command(crate::Transaction::Begin).unwrap();
            store.cell_unbind("sample", "second").unwrap();
            store.cell_collect_garbage().unwrap();
            engine.0.command(crate::Transaction::Commit).unwrap();
        });
        assert!(engine
            .published()
            .unwrap()
            .explorer(open("second"))
            .is_err());
        assert!(
            matches!(
                engine
                    .published()
                    .unwrap()
                    .inspect(InspectTarget::Cell {
                        cell: cell.to_string()
                    })
                    .unwrap(),
                Inspection::Cell(None)
            ),
            "unreferenced saved Cell was not removed"
        );
    }
}

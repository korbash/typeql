//! Reads of the last published revision (architecture §6.4, §7). Every request
//! first waits for the one workspace rebuild covering all saves made before it;
//! a reader then pins a redb read transaction and never runs Lua. Editor queries
//! are answered on the builder thread after that wait (one queue per workspace);
//! reports and owner reads use the same published revision in parallel.
//!
//! A position the published revision cannot resolve (an uncaptured or stale
//! scope, an unknown member) has no descriptor; the client gets an empty reply.
use crate::{storage::{DeclarationLocation, NameMetadata, Store}, CoreError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};
mod cell_formula;
mod owned_metrics;
use owned_metrics::owned_metric_packet;

#[derive(Clone)]
pub struct PublishedModel {
    pub(crate) database: Arc<redb::Database>,
    pub(crate) explorer: Option<Arc<crate::explorer::Store>>,
    pub(crate) configuration: Option<(String, String)>,
}
mod request;
pub use crate::dimension_display::{CompiledProjection, Projection};
pub use crate::storage::{CellName, CellUser};
pub use request::*;
pub use typeql_protocol::protocol::SavedSource;

pub type CellInventory = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum Inspection {
    Cell(Option<CellInspection>),
    Names(BTreeMap<String, Vec<NameCandidate>>),
    Candidates(Vec<NameCandidate>),
}

#[derive(Deserialize, Serialize)]
pub struct CellInspection {
    pub formula: Value,
    pub result: Value,
    pub users: Vec<crate::storage::CellUser>,
    pub refcount: u64,
}

#[derive(Deserialize, Serialize)]
pub struct NameCandidate {
    pub cell: String,
    pub location: InspectionLocation,
    pub declared_by: Option<String>,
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
    Metric(Value),
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum ExplorerOutput {
    Compiled(Box<CompiledProjection>),
    Dimension(Box<Projection>),
    Document(Value),
}

pub struct SavedDiagnostic {
    pub message: String,
    pub line: usize,
    pub range: Option<typeql_protocol::lua::SyntaxRange>,
}

impl ExplorerRead {
    /// The fixture binary supplies its own graph at the CLI boundary.
    pub fn evaluate_fixture(self) -> Result<Value, CoreError> {
        let engine = crate::Engine::memory()?;
        engine.with(|| crate::explorer::read(self))
    }
}

impl PublishedModel {
    pub fn explorer(&self, request: ExplorerRequest) -> Result<ExplorerOutput, CoreError> {
        self.with_reader(|store, engine| match request {
            ExplorerRequest::Open(request) => {
                open_saved(store, engine, request).map(ExplorerOutput::Document)
            }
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
            ExplorerRequest::Graph(request) => {
                let Some(snapshot) = &self.explorer else {
                    return Err("Explorer requires a saved Name, Cell or returned dimension".into());
                };
                *engine.0.explorer.borrow_mut() =
                    crate::explorer::State::from_snapshot(snapshot.clone());
                crate::explorer::read(*request).map(ExplorerOutput::Document)
            }
        })
    }

    fn with_reader<T>(
        &self,
        read: impl FnOnce(&Store, &crate::Engine) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let store = Store::reader(self)?;
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            store.clone(),
        )));
        engine.with(|| read(&store, &engine))
    }

    pub fn diagnostics(&self, path: Option<&str>) -> Result<Vec<crate::CellDiagnostic>, CoreError> {
        Store::reader(self)?.cell_errors(path)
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
            store
                .cell_errors(Some(path))?
                .into_iter()
                .map(|row| SavedDiagnostic {
                    range: row.site.range,
                    line: row.site.location.line as usize,
                    message: row.message,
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
                })
                .collect()
        };
        Ok((source, errors))
    }

    pub fn inspect(&self, target: InspectTarget) -> Result<Inspection, CoreError> {
        let store = Store::reader(self)?;
        let (namespace, name) = match target {
            InspectTarget::Cell { cell } => {
                let id = crate::storage::CellId(cell);
                let Some(formula) = store.cell_formula(&id)? else {
                    return Ok(Inspection::Cell(None));
                };
                return Ok(Inspection::Cell(Some(CellInspection {
                    formula: cell_formula::view(&formula),
                    result: cell_formula::result(store.cell_result_required(&id)?),
                    users: store.cell_users(&id)?,
                    refcount: store.cell_refcount(&id)?,
                })));
            }
            InspectTarget::Namespace { namespace, name } => (namespace, name),
        };
        let is_error = namespace.starts_with("@error/");
        let mut names: BTreeMap<String, Vec<NameCandidate>> = BTreeMap::new();
        for (name, binding) in store.cell_members(&namespace)? {
            let metadata = &binding.metadata;
            let location = metadata.diagnostic.as_ref().map(|site| &site.location).or(metadata.definition.as_ref());
            names.entry(name).or_default().push(NameCandidate {
                cell: binding.cell.0.clone(),
                location: InspectionLocation {
                    path: location.map(|place| place.path.clone()),
                    line: location.map(|place| place.line),
                    range: metadata.diagnostic.as_ref().and_then(|site| site.range.clone()),
                },
                declared_by: metadata.declared_by.clone(),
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

    pub fn names(&self) -> Result<Vec<(String, String, crate::storage::CellName)>, CoreError> {
        Store::reader(self)?.cell_names()
    }

    pub fn cells(&self) -> Result<CellInventory, CoreError> {
        let store = Store::reader(self)?;
        let mut cells = CellInventory::new();
        for (scope, name, binding) in store.cell_names()? {
            let path = binding.metadata.definition.as_ref().map(|location| location.path.as_str());
            let module = path
                .map(|path| store.module_namespace(path))
                .unwrap_or_else(|| scope.clone());
            cells
                .entry(module)
                .or_default()
                .insert(format!("{scope}::{name}"), binding.cell.0);
        }
        Ok(cells)
    }

    pub fn schema(&self) -> Result<Vec<SchemaTable>, CoreError> {
        self.with_reader(|store, _| {
            let errors = store.cell_errors(None)?;
            if !errors.is_empty() {
                return Err(json!(errors).to_string().into());
            }
            inspect_schema(store)
        })
    }

    pub fn inspect_model(&self, selector: InspectSelector) -> Result<ModelInspection, CoreError> {
        self.with_reader(|store, engine| inspect_model(store, engine, selector))
    }

    pub fn expression(&self, mut request: ExpressionRead) -> Result<Value, CoreError> {
        self.with_reader(|store, engine| {
            if store.module_unavailable(&request.path)? {
                return Ok(Value::Null);
            }
            if let Some(reference) = &mut request.reference {
                if !resolve_modules(store, reference)? {
                    return Ok(Value::Null);
                }
            }
            match read_expression(store, engine, &request) {
                Err(CoreError::Invalid(message))
                    if message.starts_with("stale ")
                        || message.starts_with("missing SDK definition") =>
                {
                    Ok(Value::Null)
                }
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
    use crate::storage::CellNameKey;
    let mut scope = DisplayScope::default();
    let cell = match selector {
        InspectSelector::File { path } => {
            crate::dimension_display::returned_dimension(store, &path, &mut scope)?
        }
        InspectSelector::Name { namespace, name } => {
            let mut bindings =
                store
                    .cell_members(&namespace)?
                    .into_iter()
                    .filter_map(|(stored, binding)| {
                        let key = CellNameKey::stored(&namespace, &stored);
                        (key.name == name).then_some((key, binding))
                    });
            let (key, binding) = bindings.next().ok_or("unknown saved name")?;
            if bindings.next().is_some() {
                return Err("saved name has multiple declaration domains".into());
            }
            let completed = store.cell_result_required(&binding.cell)?;
            if let OwnedValue::Error(cause) = completed.value {
                return Err(cause.into());
            }
            let path = binding.metadata.definition.as_ref().map_or("", |location| location.path.as_str());
            if matches!(completed.r#type, StaticType::Metric(_)) {
                let types = TypePresentation::current(engine, store, path)?;
                let descriptor =
                    binding_descriptor(&key, &binding.cell, &name, &binding.metadata, Some(path));
                let packet = owned_metric_packet(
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
    name: String,
    fields: Vec<SchemaField>,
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
    ignored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc: Option<String>,
}

fn inspect_schema(store: &Store) -> Result<Vec<SchemaTable>, CoreError> {
    use crate::{
        semantic_plan::{
            identity::BuiltinKind,
            values::{StaticType, Value as OwnedValue},
            Type,
        },
        storage::bindings::{columns, Contract},
        type_presentation,
    };
    let null = Type::builtin(BuiltinKind::Null);
    let mut tables = Vec::new();
    let mut evaluator = crate::module_graph::cell_evaluator()?;
    for (_, binding) in store.physical_bindings()? {
        let Contract::Representation(rep) = binding.contract else {
            continue;
        };
        let Some((database, table)) = rep.storage.table() else {
            continue;
        };
        let StaticType::Set(domain) = store.cell_result_required(&rep.domain.cell(store)?)?.r#type
        else {
            return Err("physical representation has no dimension type".into());
        };
        let selection = rep.selection.cell(store)?;
        let formula = store
            .cell_formula(&selection)?
            .ok_or("missing physical selection")?;
        let decision = evaluator.select_decision(
            &formula,
            |key| store.cell_selector_bindings(key),
            |id| {
                let formula = store
                    .cell_formula(id)?
                    .ok_or("missing physical selection input")?;
                Ok((formula, store.cell_result_required(id)?))
            },
        )?;
        let metrics = columns(store, &selection)?;
        if metrics.len() != decision.names.len() {
            return Err("physical selection is missing column bindings".into());
        }
        let mut fields = Vec::new();
        for ((name, cell), (key, selected)) in metrics.into_iter().zip(decision.names) {
            let binding = store
                .cell_candidates(&key.namespace, &key.storage_name())?
                .into_iter()
                .find(|binding| binding.cell == cell && selected == cell)
                .ok_or("missing selected physical column")?;
            let result = store.cell_result_required(&cell)?;
            let (OwnedValue::Metric(plan), StaticType::Metric(dtype)) =
                (result.value, result.r#type)
            else {
                return Err("physical column must be a metric".into());
            };
            let data_type = crate::semantics::scalar(&dtype.result, &null, false)?.dtype;
            fields.push(SchemaField {
                column: name.to_uppercase(),
                name,
                kind: dtype.result.storage_kind()?,
                r#type: type_presentation::owned(&data_type, &[])?.name.clone(),
                returns: type_presentation::owned(&dtype.result, &[])?.name.clone(),
                nullable: plan.properties.nullable,
                unique: plan.unique,
                ignored: plan.properties.unused,
                doc: binding.metadata.doc,
            });
        }
        let name = type_presentation::owned(&domain, &[])?.name.clone();
        tables.push(SchemaTable {
            table: table.into(),
            schema: database.into(),
            name,
            fields,
        });
    }
    tables.sort_by(|a, b| (&a.table, &a.schema, &a.name).cmp(&(&b.table, &b.schema, &b.name)));
    Ok(tables)
}

/// A projection of the current saved Name/Cell. No SDK object restoration,
/// physical bindings, expression evaluation or persistent inspection cells.
fn open_saved(
    store: &Store,
    engine: &crate::Engine,
    request: SavedOpen,
) -> Result<Value, CoreError> {
    use crate::explorer::model::{Definition, Document, Link};
    use crate::semantic_plan::values::{StaticType, Value as OwnedValue};
    let SavedOpen {
        address,
        document_url,
        options,
    } = request;
    address.validate().map_err(CoreError::Invalid)?;
    let key = crate::storage::CellNameKey {
        namespace: address.namespace.clone(),
        name: address.name.clone(),
        domain: address.domain.clone(),
    };
    let candidates = store.cell_candidates(&key.namespace, &key.storage_name())?;
    if candidates.len() != 1 || candidates[0].cell.0 != address.cell {
        return Err(
            "Сохранённое имя удалено или изменено. Откройте новую ссылку из редактора.".into(),
        );
    }
    let candidate = &candidates[0];
    let formula = store
        .cell_formula(&candidate.cell)?
        .ok_or("Сохранённая ячейка отсутствует")?;
    let completed = store.cell_result_required(&candidate.cell)?;
    let (kind, result, domain) = match &completed.r#type {
        StaticType::Metric(dtype) => ("metric", &dtype.result, Some(&dtype.domain)),
        StaticType::Set(dtype) => ("dimension", dtype, None),
        _ => return Err("Сохранённое имя не является метрикой или множеством.".into()),
    };
    let presentation = TypePresentation::current(
        engine,
        store,
        candidate.metadata.definition.as_ref().map_or("", |location| location.path.as_str()),
    )?;
    let type_link = |dtype: &crate::semantic_plan::Type| -> Result<Link, CoreError> {
        let form = presentation.owned(engine, store, dtype)?;
        Ok(Link {
            name: form.name,
            kind: Some("dimension".into()),
            definition: form.definition.map(Definition::from),
            ..Link::default()
        })
    };
    let result = type_link(result)?;
    let definition = candidate.metadata.definition.clone().map(Definition::from);
    let mut doc = Document {
        link: Link {
            name: address.name.clone(),
            namespace: Some(address.namespace.clone()),
            display_name: Some(format!("{}.{}", address.namespace, address.name)),
            semantic_id: Some(address.cell.clone()),
            kind: Some(kind.into()),
            named: Some(true),
            definition,
            description: candidate.metadata.doc.clone(),
            ..Link::default()
        },
        type_label: result.name.clone(),
        types: vec![result],
        source: domain.map(type_link).transpose()?,
        ..Document::default()
    };
    doc.link.extra.insert("version".into(), json!(1));
    doc.link.extra.insert("functions".into(), json!([]));
    doc.link.extra.insert("commonFunctions".into(), json!([]));
    doc.link.extra.insert("saved".into(), json!(address));
    doc.link
        .extra
        .insert("cellFormula".into(), cell_formula::view(&formula));
    if let OwnedValue::Metric(plan) = &completed.value {
        doc.link
            .extra
            .insert("nullable".into(), json!(plan.properties.nullable));
        doc.link
            .extra
            .insert("invertible".into(), json!(plan.unique));
    } else if matches!(
        completed.r#type,
        StaticType::Set(crate::semantic_plan::Type::Cube(_))
    ) {
        let scope = crate::lua_boundary::DisplayScope {
            path: candidate.metadata.definition.as_ref().map(|location| location.path.clone()),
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
                        semantic_id: Some(column.cell.0.clone()),
                        kind: Some("metric".into()),
                        definition: binding.definition.clone().map(Definition::from),
                        namespace: Some(binding.namespace.clone()),
                        description: binding.description.clone(),
                        extra: BTreeMap::from([
                            ("version".into(), json!(1)),
                            ("nullable".into(), json!(column.nullable)),
                            ("applicability".into(), json!(column.applicability)),
                            ("functions".into(), json!([])),
                            ("commonFunctions".into(), json!([])),
                        ]),
                        ..Link::default()
                    },
                    type_label: target.clone(),
                    types: vec![Link {
                        name: target,
                        kind: Some("dimension".into()),
                        definition: column.r#type.definition.clone().map(Definition::from),
                        ..Link::default()
                    }],
                    source: Some(doc.link.clone()),
                    ..Document::default()
                })
            })
            .collect::<Result<Vec<_>, CoreError>>()?;
    }
    let version = store.read_revision().to_string();
    *engine.0.explorer.borrow_mut() = crate::explorer::State::for_revision(version.clone());
    let mut opened = crate::explorer::open(doc, None, &address.url(), None, document_url, options)?;
    opened["document"]["generation"] = json!(version);
    Ok(opened)
}
fn resolve_modules(store: &Store, reference: &mut Reference) -> Result<bool, CoreError> {
    fn resolve_namespace(store: &Store, namespace: &mut Namespace) -> Result<bool, CoreError> {
        if let Namespace::Module(module) = namespace {
            let Some(name) = store.saved_namespace_return(module)? else {
                return Ok(false);
            };
            *namespace = Namespace::Global(name);
        }
        Ok(true)
    }
    match reference {
        Reference::Namespace {
            namespace,
            qualification,
            ..
        } => {
            if !resolve_namespace(store, namespace)? {
                return Ok(false);
            }
            qualification
                .as_mut()
                .map_or(Ok(true), |namespace| resolve_namespace(store, namespace))
        }
        Reference::Qualified {
            receiver,
            qualification,
        } => Ok(resolve_namespace(store, qualification)? && resolve_modules(store, receiver)?),
        Reference::Unary { operand }
        | Reference::Member {
            receiver: operand, ..
        } => resolve_modules(store, operand),
        Reference::Binary {
            operands: [left, right],
            ..
        } => Ok(resolve_modules(store, left)? && resolve_modules(store, right)?),
        Reference::Call {
            receiver,
            arguments,
            ..
        } => {
            if !resolve_modules(store, receiver)? {
                return Ok(false);
            }
            for argument in arguments {
                if !resolve_modules(store, argument)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Reference::Literal(_) | Reference::LuaGlobal(_) => Ok(true),
    }
}

fn namespace_address(
    store: &Store,
    path: &str,
    namespace: &Namespace,
) -> Result<Option<String>, CoreError> {
    Ok(match namespace {
        Namespace::Sdk => Some("@sdk".into()),
        Namespace::Global(name) => Some(name.clone()),
        Namespace::Module(module) => store.saved_namespace_return(module)?,
        Namespace::File(suffix) => {
            let base = crate::file_namespace_name(&store.canonical_file_path(path), "");
            // This is the historical public namespace key.
            Some(suffix.as_ref().map_or_else(
                || base.clone(),
                |suffix| format!("file-named:{}", json!([base, suffix])),
            ))
        }
    })
}

fn read_expression(
    store: &Store,
    engine: &crate::Engine,
    request: &ExpressionRead,
) -> Result<Value, CoreError> {
    let ExpressionRead {
        path,
        expression,
        declaration,
        reference,
        sdk_callables,
        sdk_exports,
    } = request;
    let parts: Vec<_> = expression.split('.').collect();
    if reference.is_none()
        && parts
            .iter()
            .any(|p| p.is_empty() || !p.chars().all(|c| c == '_' || c.is_alphanumeric()))
    {
        return Ok(Value::Null);
    }

    let types = TypePresentation::current(engine, store, path)?;
    let mut namespace = None;
    match reference {
        Some(Reference::Literal(literal)) => {
            use crate::semantic_plan::{identity::BuiltinKind, Type};
            let kind = match literal {
                Literal::Number(_) => BuiltinKind::Number,
                Literal::String(_) => BuiltinKind::String,
                Literal::Boolean(_) => BuiltinKind::Bool,
                Literal::Nil => BuiltinKind::Null,
            };
            let form = types.owned(engine, store, &Type::builtin(kind))?;
            return Ok(json!({"kind":"fact","name":expression,"type":form}));
        }
        Some(Reference::LuaGlobal(name)) => {
            return Ok(json!({"kind":"function","name":name,"parameters":[],"variadic":true}));
        }
        Some(
            reference @ (Reference::Unary { .. }
            | Reference::Binary { .. }
            | Reference::Call { .. }
            | Reference::Member { .. }
            | Reference::Qualified { .. }),
        ) => {
            return owned_metrics::read_reference(
                store, engine, &types, reference, path, expression,
            );
        }
        Some(Reference::Namespace {
            qualification: Some(qualification),
            ..
        }) => {
            namespace = namespace_address(store, path, qualification)?;
            if namespace.is_none() {
                return Ok(Value::Null);
            }
        }
        _ => {}
    }
    let (key, cell) = if let Some(ExportSite { name, line }) = declaration {
        // Positions identify a published export for editor presentation only.
        let mut matches = std::collections::BTreeSet::new();
        for key in store.source_export_names(path)? {
            for binding in store.cell_candidates(&key.namespace, &key.storage_name())? {
                let namespace = &key.namespace;
                let Some(location) = &binding.metadata.definition else { continue };
                if !namespace.starts_with('@')
                    && key.name == *name
                    && location.line == *line as u64 + 1
                    && store.canonical_file_path(&location.path) == store.canonical_file_path(path)
                {
                    matches.insert((key.clone(), binding.cell));
                }
            }
        }
        if matches.len() != 1 {
            return Ok(Value::Null);
        }
        matches.into_iter().next().unwrap()
    } else {
        let Some(Reference::Namespace {
            namespace: reference,
            members,
            ..
        }) = reference
        else {
            return Ok(Value::Null);
        };
        let sdk = matches!(reference, Namespace::Sdk);
        let Some(address) = namespace_address(store, path, reference)? else {
            return Ok(Value::Null);
        };
        if !sdk
            && store
                .cell_candidates(crate::storage::PROJECT_NAMESPACES, &address)?
                .is_empty()
        {
            return Ok(Value::Null);
        }
        let Some((name, rest)) = members.split_first() else {
            let mut entries = Vec::new();
            if sdk {
                for callable in sdk_callables {
                    entries.push(
                        json!({"name":callable.name,"kind":"Function","typeLabel":"Lua function"}),
                    );
                }
            }
            for name in engine.namespace_names(&address, Vec::new())? {
                if sdk && !sdk_exports.contains(&name) {
                    continue;
                }
                let candidates = store.cell_candidates(&address, &name)?;
                let [candidate] = candidates.as_slice() else {
                    continue;
                };
                let completed = store.cell_result_required(&candidate.cell)?;
                use crate::semantic_plan::values::StaticType;
                let (kind, type_label) = match completed.r#type {
                    StaticType::Metric(dtype) => (
                        "Expression",
                        json!(types.owned(engine, store, &dtype.result)?.name),
                    ),
                    StaticType::Set(dtype) => (
                        "Dimension",
                        json!(types.describe_type(&dtype, None)?.name),
                    ),
                    StaticType::Callable => ("Function", Value::Null),
                    _ => continue,
                };
                entries.push(json!({"name":name,"kind":kind,"typeLabel":type_label}));
            }
            return Ok(
                json!({"kind":"namespace","name":if sdk {"typeql"} else {&address},"members":entries}),
            );
        };
        if sdk && !sdk_exports.contains(name) {
            return Ok(Value::Null);
        }
        if sdk && rest.is_empty() {
            if let Some(callable) = sdk_callables.iter().find(|callable| callable.name == *name) {
                return Ok(json!({
                    "kind":"function","name":name,"parameters":callable.parameters,"variadic":callable.variadic,
                    "definition":{"path":callable.path,"line":callable.line},"description":callable.description
                }));
            }
        }
        let candidates = store.cell_candidates(&address, name)?;
        let [candidate] = candidates.as_slice() else {
            return Ok(Value::Null);
        };
        if !rest.is_empty() {
            return owned_metrics::read_chain(
                store,
                engine,
                &types,
                &candidate.cell,
                rest,
                path,
                namespace.as_deref(),
            );
        }
        (
            crate::storage::CellNameKey::stored(&address, name),
            candidate.cell.clone(),
        )
    };
    let binding = store
        .cell_candidates(&key.namespace, &key.storage_name())?
        .into_iter()
        .find(|candidate| candidate.cell == cell)
        .map(|candidate| binding_descriptor(&key, &cell, &key.name, &candidate.metadata, None));
    if let Some(formula) = store.cell_formula(&cell)? {
        if let crate::storage::cell_operation::Operation::CodeExport(callable) = formula.operation {
            let Some(code) = store.module_callable(&callable)? else {
                return Ok(Value::Null);
            };
            return Ok(
                json!({"kind":"function","name":key.name,"parameters":code.parameters,
                "variadic":code.vararg,"definition":{"path":code.path,"line":code.line},
                "description":json!(code.documentation)["description"],
                "fallbacks":code.fallbacks,"documentation":code.documentation}),
            );
        }
    }
    let scope = crate::lua_boundary::DisplayScope {
        path: Some(path.into()),
        namespace,
        ..Default::default()
    };
    let reference_name = parts.last().copied().unwrap_or(&key.name);
    owned_metrics::owned_cell_packet(
        store,
        engine,
        &types,
        &cell,
        reference_name,
        &scope,
        binding.as_ref(),
    )
    .map(|packet| packet.unwrap_or(Value::Null))
}
/// Presentation of the already selected Name, never an alias search by Cell.
/// The effective spelling comes from the executed saved Scope views, without changing object spellings.
#[derive(Deserialize, Serialize)]
pub struct BindingView {
    cell: String,
    namespace: String,
    domain: Option<String>,
    exported_name: String,
    effective_name: String,
    imported_in: Option<String>,
    definition: Option<DeclarationLocation>,
    description: Option<String>,
}

pub(crate) fn binding_descriptor(
    key: &crate::storage::CellNameKey,
    cell: &crate::storage::CellId,
    effective: &str,
    metadata: &NameMetadata,
    imported_in: Option<&str>,
) -> BindingView {
    BindingView {
        cell: cell.0.clone(),
        namespace: key.namespace.clone(),
        domain: key.domain.clone(),
        exported_name: key.name.clone(),
        effective_name: effective.into(),
        imported_in: imported_in.map(str::to_owned),
        definition: metadata.definition.clone(),
        description: metadata.doc.clone(),
    }
}

#[derive(Deserialize, Serialize)]
pub struct PresentedType {
    key: String,
    pub name: String,
    definition: Option<DeclarationLocation>,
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
        let rows = engine.with(|| {
            crate::context::with(|context| context.module_graph.borrow().visible_types(path))
        })?;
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
        use crate::semantic_plan::{identity::BaseIdentity, values::StaticType, Type};
        // Definition fallback only: visible alias spelling is still chosen by
        // describe from the exact saved file Scope. No global alias search.
        let named_definition = |namespace: &str, name: &str| -> Result<Option<DeclarationLocation>, CoreError> {
            let Some(binding) = store.cell_name(namespace, name)? else {
                return Ok(None);
            };
            let StaticType::Set(actual) = store.cell_result_required(&binding.cell)?.r#type else {
                return Ok(None);
            };
            if crate::storage::canonical_key(&actual)? != crate::storage::canonical_key(dtype)? {
                return Ok(None);
            }
            Ok(binding.metadata.definition)
        };
        let definition = match dtype {
            Type::Base(BaseIdentity::Builtin(kind)) => named_definition("@sdk", kind.name())?,
            Type::Base(BaseIdentity::Declared(declaration))
            | Type::OpaqueSubset { declaration, .. } => {
                named_definition(&declaration.namespace, &declaration.name)?
            }
            Type::Set(_) => {
                let mut definition = None;
                for (_, binding) in store.cell_members("@sdk")? {
                    if let StaticType::Set(candidate) =
                        store.cell_result_required(&binding.cell)?.r#type
                    {
                        if crate::storage::canonical_key(&candidate)?
                            == crate::storage::canonical_key(dtype)?
                        {
                            definition = binding.metadata.definition;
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
    fn describe_type(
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

/// Use the declared identity representation to present available methods.
pub(crate) fn editor_storage_kind(
    store: &Store,
    dtype: &crate::semantic_plan::Type,
) -> Result<String, CoreError> {
    use crate::{
        semantic_plan::{values::StaticType, Type},
        storage::{CellId, CellInput},
    };
    fn kind(
        store: &Store,
        dtype: &Type,
        active: &mut HashSet<CellId>,
    ) -> Result<String, CoreError> {
        dtype.storage_kind_with(&mut |declaration| {
            let Some(binding) = store.cell_name(&declaration.namespace, &declaration.name)? else {
                return Ok(None);
            };
            let Some(formula) = store.cell_formula(&binding.cell)? else { return Ok(None) };
            if !matches!(formula.operation, crate::storage::cell_operation::Operation::Dimension { declaration: ref key, .. } if key == declaration) {
                return Ok(None);
            }
            let Some(CellInput::Cell(input)) = formula.inputs.first() else { return Ok(None) };
            let StaticType::Set(representation) = store.cell_result_required(input)?.r#type else {
                return Ok(None);
            };
            if !active.insert(binding.cell.clone()) {
                return Ok(None);
            }
            let result = kind(store, &representation, active).map(Some);
            active.remove(&binding.cell);
            result
        })
    }
    kind(store, dtype, &mut HashSet::new())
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
                    operation: crate::storage::cell_operation::Operation::Fixture(
                        "saved-metric-link-fixture".into(),
                        crate::storage::cell_operation::Datum::Integer(7),
                    ),
                    inputs: vec![],
                })
                .unwrap();
            let expr = Expr::Node(Box::new(crate::formula::Expression::Literal {
                meta: Default::default(),
                value: json!(7),
            }));
            store
                .cell_complete(
                    &cell,
                    &Completed::new(
                        OwnedValue::Metric(MetricPlan {
                            shape: crate::model::MetricShape::Scalar,
                            source: Source::Nominal { domain: number() },
                            expression: expr.clone(),
                            formula: expr,
                            properties: crate::metric_properties::Properties {
                                nullable: false,
                                unused: false,
                                unused_origins: None,
                            },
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
                            metadata: NameMetadata { doc: Some(domain.into()), ..Default::default() },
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
                    cell: cell.0.clone(),
                    namespace: "sample".into(),
                    name: "score".into(),
                    domain: domain.map(str::to_owned),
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
            assert_eq!(opened["document"]["saved"]["domain"], domain);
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
                *engine.0.explorer.borrow_mut() =
                    crate::explorer::State::for_revision(version.into());
                let document = crate::explorer::model::Document {
                    link: crate::explorer::model::Link {
                        name: "logical".into(),
                        kind: Some("dimension".into()),
                        extra: BTreeMap::from([
                            ("version".into(), json!(1)),
                            ("functions".into(), json!([])),
                            ("commonFunctions".into(), json!([])),
                        ]),
                        ..Default::default()
                    },
                    type_label: "Number".into(),
                    types: vec![crate::explorer::model::Link {
                        name: "Number".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                let opened = crate::explorer::open(document, None, "", None, None, None).unwrap();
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
        let cell=engine.with(|| {
            engine.0.command(crate::Transaction::Begin).unwrap();
            let formula=CellFormula{ operation: crate::storage::cell_operation::Operation::Fixture("saved-explorer-fixture".into(), crate::storage::cell_operation::Datum::Integer(7)), inputs:vec![] };
            let cell=store.cell_put(&formula).unwrap();
            let expression=Expr::Node(Box::new(crate::formula::Expression::Literal{meta:Default::default(),value:json!(7)}));
            store.cell_complete(&cell,&Completed::new(OwnedValue::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Nominal{domain:number()},expression:expression.clone(),formula:expression,properties:crate::metric_properties::Properties{nullable:false,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:number(),result:number()})).unwrap()).unwrap();
            for (name,line,doc) in [("first",3,"First export"),("second",9,"Second export")] {
                store.cell_bind("sample",name,&CellName{source:None,cell:cell.clone(),metadata: NameMetadata { definition: Some(DeclarationLocation { path: "/sample.lua".into(), line: line }), doc: Some(doc.into()), ..Default::default() }}).unwrap();
            }
            engine.0.command(crate::Transaction::Commit).unwrap();cell
        });
        let address = |name: &str| typeql_protocol::protocol::SavedAddress {
            cell: cell.0.clone(),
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
            assert_eq!(document["saved"]["cell"], cell.0);
            assert_eq!(document["definition"]["line"], line);
            assert_eq!(document["description"], doc);
            assert_eq!(document["typeLabel"], "Number");
            assert_eq!(document["source"]["name"], "Number");
            assert_eq!(
                document["cellFormula"]["operation"],
                "saved-explorer-fixture"
            );
            typeql_protocol::contract::validate("ExplorerOpened", &opened).unwrap();
            let repeat = serde_json::to_value(published.explorer(open(name)).unwrap()).unwrap();
            assert_eq!(opened, repeat, "saved reads are stable");
        }
        assert_eq!(before, published.cells().unwrap());
        let compile = ExplorerRequest::Compile(DisplayRequest {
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
            .contains("SQL"));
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
                    operation: crate::storage::cell_operation::Operation::Fixture(
                        "saved-other".into(),
                        crate::storage::cell_operation::Datum::Integer(8),
                    ),
                    inputs: vec![],
                })
                .unwrap();
            let result = store.cell_result_required(&cell).unwrap();
            store.cell_complete(&other, &result).unwrap();
            store
                .cell_bind(
                    "sample",
                    "first",
                    &CellName {
                        source: None,
                        cell: other,
                        metadata: Default::default(),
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
                        cell: cell.0.clone()
                    })
                    .unwrap(),
                Inspection::Cell(None)
            ),
            "unreferenced saved Cell was not removed"
        );
    }
}

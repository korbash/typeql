//! Transactional object tables. Decoded records belong to one command only.
use redb::{Database, MultimapTableDefinition, ReadableDatabase, TableDefinition};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    borrow::Borrow,
    cell::RefCell,
    collections::{BTreeSet, HashSet},
    hash::Hash,
    path::Path,
    rc::Rc,
};
#[macro_use]
mod tables;
mod cells;
mod calls;
mod checks;
pub(crate) use cells::{CellId, CellResult, Formula as CellFormula, Name as CellName};
pub(crate) use cells::{
    PROJECT_DECLARATIONS, PROJECT_MATERIALIZATIONS, PROJECT_MODELS, PROJECT_NAMESPACES,
};
mod codec;
mod facade;
mod modules;
mod names;
mod ordered;
pub(crate) mod overlay;
mod recalculation;
mod source;
mod transaction;
pub(crate) use codec::Codec;
pub use facade::Location as SourceLocation;
use transaction::{ReadTransaction, WriteTransaction};

type Result<T> = std::result::Result<T, crate::CoreError>;
// Both transaction kinds expose the same typed table reads. Compile the small
// read closure for each kind; never open a writer just to read a ready row.
macro_rules! read {
    ($store:expr, $tx:ident, $body:block) => {{
        let writer = $store.transaction.borrow();
        if let Some($tx) = writer.as_ref() {
            (|| -> Result<_> { $body })()
        } else {
            let reader = $store.read_transaction.borrow();
            let $tx = reader
                .as_ref()
                .ok_or("graph access outside a storage command")?;
            (|| -> Result<_> { $body })()
        }
    }};
}
pub(super) use read;

impl Store {
    pub(crate) fn read_definition(&self, id: u64) -> Result<serde_json::Value> {
        facade::evaluate(
            self,
            &serde_json::json!({"method":"definition_get","id":id}),
        )
    }
    /// An error reference keeps its original cause even without a ready result.
    /// The immutable saved error is the source of truth, not a runtime error list.
    pub(crate) fn error_message(&self, id: u64) -> Result<Option<String>> {
        let Some((_, bytes)) = self.record_bytes(Role::Definition, &id)? else {
            return Ok(None);
        };
        let record: Record<facade::Definition> = decode(&bytes)?;
        Ok(match record.body {
            facade::Definition::Error { message, .. } => Some(message),
            _ => None,
        })
    }
    pub(crate) fn binding_object(&self, value: &serde_json::Value) -> Result<Option<u64>> {
        let value = serde_json::from_value(value.clone())
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        facade::binding_object(self, &value)
    }
    pub(crate) fn read_stale(&self, id: u64) -> Result<bool> {
        self.invalidated(id)
    }
    pub(crate) fn recomputed_replacement(&self, previous: u64) -> Result<()> {
        if self.invalidated(previous)? {
            self.models_recomputed.set(self.models_recomputed.get() + 1);
        }
        Ok(())
    }
    pub(crate) fn read_revision(&self) -> u64 {
        self.project
            .borrow()
            .as_ref()
            .map_or(0, |p| p.storage_revision)
    }
    pub(crate) fn semantic_revision(&self) -> u64 {
        self.project
            .borrow()
            .as_ref()
            .map_or(0, |p| p.semantic_revision)
    }
    pub(crate) fn declaration_location(&self, id: u64) -> Result<Option<SourceLocation>> {
        let Some(location) = facade::declaration_location(self, id)? else {
            return Ok(None);
        };
        let mut value =
            serde_json::to_value(location).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        self.position_definition(&mut value, false)?;
        serde_json::from_value(value)
            .map(Some)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))
    }
    pub(crate) fn lexical_object(
        &self,
        path: &str,
        offset: u64,
        name: &str,
    ) -> Result<LexicalObject> {
        facade::lexical_object(self, path, offset, name)
    }
}
pub(crate) enum LexicalObject {
    SdkModule,
    Uncaptured,
    Stale,
    Value(Option<u64>),
}
/// Bump when a persisted row codec or index meaning changes.
const SCHEMA_VERSION: u32 = 17;
/// Bump when inference or published semantic-read rules change, independently of executable builds.
pub(crate) const SEMANTICS_VERSION: u32 = 4;
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const REFERENCES: TableDefinition<u64, u8> = TableDefinition::new("objects.reference_containers");
const READINESS: TableDefinition<u64, u8> = TableDefinition::new("objects.readiness");
const OBJECTS: TableDefinition<u64, &[u8]> = TableDefinition::new("objects");
const FILE_INPUTS: TableDefinition<u64, &[u8]> = TableDefinition::new("files.inputs");
const FILES: TableDefinition<u64, &[u8]> = TableDefinition::new("files");
const FILE_PATHS: TableDefinition<&str, u64> = TableDefinition::new("files.by_path");
const LOOKUP: TableDefinition<(u8, &[u8]), u64> = TableDefinition::new("objects.by_role_key");
const FORMULAS: TableDefinition<(&[u8], &[u8]), u64> = TableDefinition::new("objects.by_formula");
const FORMULA_KEYS: TableDefinition<u64, &[u8]> = TableDefinition::new("objects.formula_key");
const NAMES: MultimapTableDefinition<(u64, &str), u64> =
    MultimapTableDefinition::new("objects.by_name");
const SELECTORS: TableDefinition<(u8, &str), u64> = TableDefinition::new("objects.by_selector");
const TYPE_KEYS: TableDefinition<u64, &str> = TableDefinition::new("objects.type_key");
const DEPENDENCIES: MultimapTableDefinition<u64, u64> =
    MultimapTableDefinition::new("dependencies.by_dependent");
const DEPENDENTS: MultimapTableDefinition<u64, u64> =
    MultimapTableDefinition::new("dependencies.by_dependency");

/// Closed roles select a typed record codec within the common object table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub(crate) enum Role {
    Expression = 1,
    Metric = 2,
    Plan = 3,
    Declaration = 4,
    Source = 5,
    Set = 6,
    Dimension = 7,
    EmptyFact = 8,
    SubtypeFact = 9,
    DisjointFact = 10,
    Scope = 11,
    Binding = 12,
    Function = 13,
    DimensionSource = 15,
    Definition = 17,
    SourceKey = 32,
}

impl Role {
    fn owns_id(self) -> bool {
        matches!(
            self,
            Self::Expression
                | Self::Metric
                | Self::Plan
                | Self::Declaration
                | Self::Source
                | Self::Dimension
                | Self::Scope
                | Self::Binding
                | Self::Function
                | Self::Definition
        )
    }
    fn kind(self) -> ObjectKind {
        match self {
            Self::Expression => ObjectKind::Expression,
            Self::Metric | Self::Declaration => ObjectKind::Metric,
            Self::Plan => ObjectKind::Plan,
            Self::Source | Self::SourceKey => ObjectKind::Source,
            Self::Set | Self::Dimension => ObjectKind::Dimension,
            Self::EmptyFact | Self::SubtypeFact | Self::DisjointFact => ObjectKind::Fact,
            Self::Scope => ObjectKind::Scope,
            Self::Binding | Self::DimensionSource | Self::Definition => ObjectKind::Binding,
            Self::Function => ObjectKind::Function,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum ObjectKind {
    Dimension,
    Metric,
    Expression,
    Source,
    Plan,
    Scope,
    Function,
    Fact,
    Binding,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum State {
    Current,
    Stale,
}
#[derive(Serialize, Deserialize)]
struct Record<T> {
    id: u64,
    kind: ObjectKind,
    role: Role,
    #[serde(default)]
    deleted: bool,
    built_revision: u64,
    semantic_hash: Option<[u8; 32]>,
    semantic_key: Option<Vec<u8>>,
    body: T,
}
#[derive(Serialize, Deserialize)]
struct Project {
    schema_version: u32,
    #[serde(default)]
    codec_hash: String,
    next_id: u64,
    model_revision: u64,
    #[serde(default)]
    storage_revision: u64,
    #[serde(default)]
    semantic_revision: u64,
    #[serde(default)]
    sdk_semantics_hash: String,
    #[serde(default)]
    database_id: String,
    #[serde(default)]
    root: String,
    #[serde(default)]
    engine_hash: String,
    #[serde(default)]
    input_tree_hash: String,
    #[serde(default)]
    overlay_layout_hash: String,
    #[serde(default)]
    role_counts: std::collections::BTreeMap<String, u64>,
    #[serde(default)]
    environment: std::collections::BTreeMap<String, Option<String>>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct FileRecord {
    id: u64,
    path: String,
    disk_hash: Option<String>,
    active_hash: Option<String>,
    #[serde(default)]
    semantic_hash: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    locations_source: Option<String>,
    #[serde(default)]
    last_good: Option<String>,
    #[serde(default)]
    syntax: Vec<typeql_protocol::lua::SyntaxError>,
    #[serde(default)]
    localized: bool,
    overlay: Option<String>,
    revision: u64,
}
/// Commit guards never decode source texts or enumerate the file inventory.
#[derive(Serialize, Deserialize)]
struct FileInput {
    path: String,
    semantic_hash: Option<String>,
    #[serde(default)]
    disk_hash: Option<String>,
    #[serde(default)]
    active_hash: Option<String>,
    overlay: bool,
}
impl From<&FileRecord> for FileInput {
    fn from(file: &FileRecord) -> Self {
        Self {
            path: file.path.clone(),
            semantic_hash: file.semantic_hash.clone(),
            disk_hash: file.disk_hash.clone(),
            active_hash: file.active_hash.clone(),
            overlay: file.overlay.is_some(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Scope {
    selector: String,
    parent_id: Option<u64>,
    owner_file_id: Option<u64>,
    imports: Vec<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    scope_id: u64,
    name: String,
    target_id: u64,
    file_id: Option<u64>,
    start_byte: Option<u64>,
    end_byte: Option<u64>,
    line: Option<u64>,
    doc: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Function {
    file_id: Option<u64>,
    selector: String,
    scope_id: u64,
    parameters: Vec<String>,
    returns_id: Option<u64>,
    #[serde(default)]
    vararg: bool,
    #[serde(default)]
    start_line: Option<u64>,
    #[serde(default)]
    end_line: Option<u64>,
}
fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    rmp_serde::to_vec_named(value)
        .map_err(|e| crate::CoreError::Storage(format!("storage encode: {e}")))
}
fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    rmp_serde::from_slice(bytes)
        .map_err(|e| crate::CoreError::Storage(format!("storage decode: {e}")))
}
fn sdk_input_hash(snapshot: &crate::inputs::Snapshot) -> String {
    let mut entries = std::collections::BTreeMap::new();
    if let Some(library) = &snapshot.library {
        let root = library.join("lua/typeql");
        for (path, file) in &snapshot.files {
            if let Ok(relative) = path.strip_prefix(&root) {
                entries.insert(
                    relative.to_string_lossy().into_owned(),
                    file.semantic_hash.as_ref().or(file.hash.as_ref()).cloned(),
                );
            }
        }
    }
    format!(
        "{:x}",
        Sha256::digest(encode(&entries).expect("SDK input hash"))
    )
}
fn codec_hash() -> String {
    format!(
        "typeql-storage-{SCHEMA_VERSION}-{}-semantics-{SEMANTICS_VERSION}",
        env!("TYPEQL_STORAGE_FORMAT_HASH")
    )
}
/// Read a map field without walking the payload that follows the header.
fn record_field<T: DeserializeOwned>(
    bytes: &[u8],
    name: &str,
) -> Result<Option<(T, usize, usize)>> {
    use std::io::Read;
    let mut input = std::io::Cursor::new(bytes);
    let mut marker = [0];
    input
        .read_exact(&mut marker)
        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
    let count = match marker[0] {
        marker @ 0x80..=0x8f => u32::from(marker & 15),
        0xde => {
            let mut length = [0; 2];
            input
                .read_exact(&mut length)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            u32::from(u16::from_be_bytes(length))
        }
        0xdf => {
            let mut length = [0; 4];
            input
                .read_exact(&mut length)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            u32::from_be_bytes(length)
        }
        _ => {
            return Err(crate::CoreError::Storage(
                "object record is not a map".into(),
            ))
        }
    };
    for _ in 0..count {
        let key: String = rmp_serde::from_read(&mut input)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        if key == name {
            let begin = input.position() as usize;
            let value: T = rmp_serde::from_read(&mut input)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            return Ok(Some((value, begin, input.position() as usize)));
        }
        let _: serde::de::IgnoredAny = rmp_serde::from_read(&mut input)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
    }
    Ok(None)
}

/// Canonical inputs use typed fields, ordered tuples and BTreeMap collections.
/// Literal/transport JSON maps are ordered by the core's serde_json contract.
pub(crate) fn canonical_key<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    encode(value)
}

fn has_runtime(role: Role, value: &serde_json::Value) -> bool {
    fn source(value: &serde_json::Value) -> bool {
        value.get("_runtime").is_some()
            || value.get("input").is_some_and(source)
            || ["alternatives", "branches"].iter().any(|name| {
                value[*name]
                    .as_array()
                    .is_some_and(|values| values.iter().any(source))
            })
    }
    match role {
        Role::Expression => crate::formula::SOURCES
            .iter()
            .copied()
            .chain(["source_type"])
            .any(|name| source(&value[name])),
        Role::Source => source(&value["data"]),
        Role::Plan => source(&value["result_source"]),
        Role::Declaration => {
            source(&value["application"]["source_type"])
                || source(&value["application"]["graph"]["source"])
        }
        Role::Metric | Role::DimensionSource => source(&value["source"]),
        // Field names and literal JSON are data, even when named _runtime.
        _ => false,
    }
}

pub(crate) struct Store {
    name_draft: RefCell<Option<cells::NameDraft>>,
    composition_projections: RefCell<std::collections::BTreeSet<u64>>,
    call_frames: RefCell<Vec<calls::Frame>>,
    call_seen: RefCell<HashSet<String>>,
    pub(crate) explicit_inputs: RefCell<Option<crate::EngineInputs>>,
    pub(crate) database_opens: std::cell::Cell<u64>,
    database: RefCell<Option<std::sync::Arc<Database>>>,
    read_only: bool,
    pub(crate) cache_epoch: std::cell::Cell<u64>,
    overlay: Option<overlay::Backend>,
    shared_path: Option<std::path::PathBuf>,
    configuration: RefCell<Option<(String, String)>>,
    input_snapshot: RefCell<Option<crate::inputs::Snapshot>>,
    transaction: RefCell<Option<WriteTransaction>>,
    read_transaction: RefCell<Option<ReadTransaction>>,
    project: RefCell<Option<Project>>,
    reads: std::cell::Cell<u64>,
    decoded_bytes: std::cell::Cell<u64>,
    commits: std::cell::Cell<u64>,
    commit_ns: std::cell::Cell<u64>,
    input_conflict: std::cell::Cell<bool>,
    conflict_reason: RefCell<Option<String>>,
    // Occurrence counters distinguish independent declarations with identical
    // constructor data. Only digests/counts survive between commands, not bodies.
    occurrences: RefCell<std::collections::HashMap<[u8; 32], u64>>,
    bound_scopes: RefCell<HashSet<u64>>,
    changed: std::cell::Cell<bool>,
    marked: std::cell::Cell<u64>,
    checked: std::cell::Cell<u64>,
    check_cache: RefCell<std::collections::HashMap<u64, bool>>,
    result_versions: RefCell<std::collections::HashMap<u64, [u8; 32]>>,
    semantic_versions: RefCell<std::collections::HashMap<u64, Option<[u8; 32]>>>,
    produced: RefCell<HashSet<u64>>,
    published_definitions: RefCell<HashSet<u64>>,
    pending_scopes: RefCell<HashSet<u64>>,
    captured_scopes: RefCell<HashSet<u64>>,
    new_outputs: RefCell<HashSet<u64>>,
    native_publication: std::cell::Cell<bool>,
    publication_rows: RefCell<HashSet<u64>>,
    row_writes: std::cell::Cell<u64>,
    cell_creations: std::cell::Cell<u64>,
    model_writes: std::cell::Cell<u64>,
    models_recomputed: std::cell::Cell<u64>,
    models_checked: std::cell::Cell<u64>,
    row_write_bytes: std::cell::Cell<u64>,
    scratch_next: std::cell::Cell<u64>,
    object_id_floor: std::cell::Cell<u64>,
    input_group: RefCell<Vec<HashSet<u64>>>,
    group_outputs: RefCell<Vec<HashSet<u64>>>,
    input_isolation: RefCell<Vec<usize>>,
    command_inputs: RefCell<HashSet<u64>>,
    command_observed: RefCell<HashSet<u64>>,
    command_environment: RefCell<HashSet<String>>,
    command_bytes: RefCell<std::collections::BTreeMap<String, Option<String>>>,
    loaded_sources: RefCell<std::collections::HashMap<String, String>>,
    file_cache: RefCell<std::collections::HashMap<String, u64>>,
    source_analysis: RefCell<std::collections::HashMap<String, std::sync::Arc<source::Analysis>>>,
    position_cache:
        RefCell<std::collections::HashMap<String, Option<std::sync::Arc<source::PositionMap>>>>,
    write_transactions: std::cell::Cell<u64>,
    volatile_input: std::cell::Cell<bool>,
    failure_checks: RefCell<std::collections::HashMap<(u64, String), bool>>,
    failure_files: RefCell<std::collections::HashMap<String, Option<String>>>,
    failure_disk: RefCell<std::collections::HashMap<String, crate::inputs::File>>,
    failure_disk_reads: std::cell::Cell<u64>,
}
impl Drop for Store {
    fn drop(&mut self) {
        self.transaction.get_mut().take();
        self.read_transaction.get_mut().take();
        self.database.get_mut().take();
    }
}
impl Store {
    pub(crate) fn overlay(
        base: std::sync::Arc<overlay::Snapshot>,
        _path: &Path,
    ) -> Result<Rc<Self>> {
        let mut store = Self::state(base.database.clone(), None, false);
        Rc::get_mut(&mut store).unwrap().overlay = Some(overlay::Backend::new(base));
        store.database_opens.set(0);
        store.begin()?;
        store.initialize_schema()?;
        Ok(store)
    }
    pub(crate) fn fork_context(&self) -> Result<Rc<Self>> {
        let backend = self
            .overlay
            .as_ref()
            .ok_or("cannot fork the saved writer")?;
        if self.transaction.borrow().is_some() {
            return Err("cannot fork an active write unit".into());
        }
        let mut store = Self::state(
            self.database
                .borrow()
                .as_ref()
                .ok_or("database closed")?
                .clone(),
            None,
            false,
        );
        Rc::get_mut(&mut store).unwrap().overlay = Some(backend.pinned());
        store.database_opens.set(0);
        *store.configuration.borrow_mut() = self.configuration.borrow().clone();
        *store.explicit_inputs.borrow_mut() = self.explicit_inputs.borrow().clone();
        *store.pending_scopes.borrow_mut() = self.pending_scopes.borrow().clone();
        *store.input_snapshot.borrow_mut() = self.input_snapshot.borrow().clone();
        store.begin()?;
        Ok(store)
    }
    pub(crate) fn snapshot(&self) -> Result<std::sync::Arc<overlay::Snapshot>> {
        overlay::Snapshot::new(
            self.database
                .borrow()
                .as_ref()
                .ok_or("database closed")?
                .clone(),
        )
    }
    pub(crate) fn overlay_bytes(&self) -> u64 {
        self.transaction
            .borrow()
            .as_ref()
            .map(WriteTransaction::private_bytes)
            .unwrap_or_else(|| self.overlay.as_ref().map_or(0, overlay::Backend::bytes))
    }
    pub(crate) fn overlay_records(&self) -> u64 {
        self.overlay
            .as_ref()
            .map_or(0, |o| o.view.read().unwrap().1.records())
    }
    pub(crate) fn model_revision(&self) -> u64 {
        self.project
            .borrow()
            .as_ref()
            .map_or(0, |p| p.model_revision)
    }
    pub(crate) fn is_context(&self) -> bool {
        self.overlay.is_some()
    }
    fn model_generation(&self) -> String {
        // This identifies the prepared inputs, independent of request scratch
        // and of which environment names a client has already reported.
        let base = self
            .overlay
            .as_ref()
            .map_or(self.read_revision(), |b| b.view.read().unwrap().0.revision);
        let inputs = self.explicit_inputs.borrow();
        let overlays: std::collections::BTreeMap<_, _> = inputs
            .as_ref()
            .map(|i| i.overlays.iter().collect())
            .unwrap_or_default();
        let project = self.project.borrow();
        let environment: std::collections::BTreeMap<_, _> = project
            .as_ref()
            .map(|p| {
                p.environment
                    .iter()
                    .filter(|(name, _)| {
                        !matches!(
                            name.as_str(),
                            "TYPEQL_ENGINE_SESSION"
                                | "TYPEQL_ENGINE_ID"
                                | "TYPEQL_EXPLORER_URL"
                                | "TYPEQL_EXPLORER_TOKEN"
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let fingerprint =
            serde_json::to_vec(&(overlays, environment)).expect("model inputs serialize");
        format!(
            "{}:{base}:{:x}:{}",
            crate::ENGINE_HASH,
            Sha256::digest(fingerprint),
            self.failure_context()
        )
    }
    pub(crate) fn matches_base_inputs(&self) -> Result<bool> {
        self.matches_saved_inputs(false)
    }
    fn matches_saved_inputs(&self, allow_new_documents: bool) -> Result<bool> {
        let Some(backend) = &self.overlay else {
            return Ok(true);
        };
        let view = backend.view.read().unwrap().clone();
        let explicit = self.explicit_inputs.borrow();
        let Some(inputs) = explicit.as_ref() else {
            return Ok(false);
        };
        let paths = view
            .0
            .transaction
            .open_table(FILE_PATHS)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let files = view
            .0
            .transaction
            .open_table(FILES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        for (path, source) in &inputs.overlays {
            let Some(id) = paths
                .get(path.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                // A new calling document is rebuilt from its supplied text.
                // It must not prevent a reverted saved dependency from falling
                // back to the common graph. Observed missing module candidates
                // already have file IDs and still participate below.
                if allow_new_documents && !Path::new(path).starts_with(&inputs.root) {
                    continue;
                }
                return Ok(false);
            };
            let saved = files
                .get(id.value())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let saved = saved.map(|v| decode::<FileRecord>(v.value())).transpose()?;
            if saved.as_ref().and_then(|f| f.source.as_ref()) != source.as_ref() {
                return Ok(false);
            }
        }
        let meta = view
            .0
            .transaction
            .open_table(META)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let project = meta
            .get("project")
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .ok_or("missing base project")?;
        let project: Project = decode(project.value())?;
        for (name, hash) in &project.environment {
            if matches!(
                name.as_str(),
                "TYPEQL_ENGINE_SESSION"
                    | "TYPEQL_ENGINE_ID"
                    | "TYPEQL_EXPLORER_URL"
                    | "TYPEQL_EXPLORER_TOKEN"
            ) {
                continue;
            }
            if self.environment_hash(name) != *hash {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(crate) fn context_memory_limit(&self, bytes: u64) {
        if let Some(overlay) = &self.overlay {
            overlay
                .limit
                .store(bytes, std::sync::atomic::Ordering::Relaxed);
        }
    }
    /// A new base starts a new delta. Buffered inputs are applied by the
    /// context worker on its next unit, never by the saved writer's commit.
    pub(crate) fn fresh_context_base(&self) -> Result<Option<Rc<Self>>> {
        let Some(overlay) = &self.overlay else {
            return Ok(None);
        };
        if self.transaction.borrow().is_some() {
            return Err("active context unit".into());
        }
        let next = self.snapshot()?;
        if next.revision == overlay.view.read().unwrap().0.revision {
            return Ok(None);
        }
        let fresh = Self::overlay(next, Path::new("."))?;
        *fresh.configuration.borrow_mut() = self.configuration.borrow().clone();
        *fresh.explicit_inputs.borrow_mut() = self.explicit_inputs.borrow().clone();
        *fresh.input_snapshot.borrow_mut() = self.input_snapshot.borrow().clone();
        fresh.context_memory_limit(overlay.limit.load(std::sync::atomic::Ordering::Relaxed));
        Ok(Some(fresh))
    }
    fn check_context_budget(&self) -> Result<()> {
        let Some(overlay) = &self.overlay else {
            return Ok(());
        };
        let limit = overlay.limit.load(std::sync::atomic::Ordering::Relaxed);
        let (bytes, records) = self
            .transaction
            .borrow()
            .as_ref()
            .map(WriteTransaction::layer_usage)
            .unwrap_or_default();
        if bytes > limit {
            eprintln!("typeql-context: bytes={bytes} records={records} limit={limit}");
            return Err(crate::CoreError::Limit(format!(
                "Context layer memory limit exceeded: {bytes} bytes, {records} records, limit {limit} bytes"
            )));
        }
        Ok(())
    }
    /// Only a change wave may compute a private replacement of a saved object.
    pub(super) fn context_compute(&self, id: Option<u64>, path: Option<&str>) -> Result<()> {
        let Some(backend) = &self.overlay else {
            return Ok(());
        };
        // Module inventory checks only its own units. Once those inputs have
        // settled, validate the affected semantic graph once before the factory.
        if path.is_none() {
            self.check_dirty()?;
        }
        let view = backend.view.read().unwrap();
        let inputs = self.explicit_inputs.borrow();
        let Some(inputs) = inputs.as_ref() else {
            return Err(crate::CoreError::Preparing);
        };
        let selector = inputs
            .environment
            .get("TYPEQL_PROJECT_MODULE")
            .map(String::as_str)
            .unwrap_or("project");
        let selectors = view
            .0
            .transaction
            .open_table(SELECTORS)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let registry = selectors
            .get((Role::Definition as u8, selector))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .map(|v| v.value());
        let objects = view
            .0
            .transaction
            .open_table(OBJECTS)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        #[derive(Deserialize)]
        struct Header {
            #[serde(default)]
            deleted: bool,
        }
        // A failed later wave can leave independent base objects Current.
        // The coordinator waits for publication; the checks below still forbid
        // recomputing any common object. An empty cold base has no registry.
        let ready = registry
            .map(|id| -> Result<bool> {
                let row = objects
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(row
                    .map(|v| decode::<Header>(v.value()))
                    .transpose()?
                    .is_some_and(|h| !h.deleted))
            })
            .transpose()?
            .unwrap_or(false);
        if !ready {
            return Err(crate::CoreError::Preparing);
        }
        let paths = view
            .0
            .transaction
            .open_table(FILE_PATHS)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let files = view
            .0
            .transaction
            .open_table(FILES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let mut changed = HashSet::new();
        // Environment values are private semantic inputs too. A module that
        // observes one can differ even when its saved text is unchanged.
        let metadata = view
            .0
            .transaction
            .open_table(META)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let base_project = metadata
            .get("project")
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .ok_or("missing base project")?;
        let base_project: Project = decode(base_project.value())?;
        for (name, expected) in base_project.environment {
            if matches!(
                name.as_str(),
                "TYPEQL_ENGINE_SESSION"
                    | "TYPEQL_ENGINE_ID"
                    | "TYPEQL_EXPLORER_URL"
                    | "TYPEQL_EXPLORER_TOKEN"
            ) {
                continue;
            }
            if self.environment_hash(&name) != expected {
                let selector = format!("environment:{name}");
                if let Some(id) = selectors
                    .get((Role::Definition as u8, selector.as_str()))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    changed.insert(id.value());
                }
            }
        }
        let mut direct = false;
        for (name, source) in &inputs.overlays {
            let file = paths
                .get(name.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value());
            let saved = file
                .map(|id| -> Result<Option<FileRecord>> {
                    files
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .map(|v| decode(v.value()))
                        .transpose()
                })
                .transpose()?
                .flatten();
            let fingerprint = source.as_deref().map(typeql_protocol::lua::fingerprint);
            if saved.as_ref().and_then(|f| f.semantic_hash.as_ref()) != fingerprint.as_ref() {
                if path == Some(name.as_str()) {
                    direct = true;
                }
                if let Some(id) = file {
                    changed.insert(id);
                }
            }
        }
        if direct {
            return Ok(());
        }
        drop(view);
        let mut todo = id.into_iter().collect::<Vec<_>>();
        let mut seen = HashSet::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            if changed.contains(&id) {
                return Ok(());
            }
            todo.extend(self.dependencies_of(id)?);
        }
        Err(crate::CoreError::Preparing)
    }

    fn note_pending_scope(&self, id: u64, bytes: &[u8]) -> Result<bool> {
        if record_field::<Role>(bytes, "role")?.is_some_and(|(role, _, _)| role == Role::Definition)
        {
            #[derive(Deserialize)]
            struct Kind {
                kind: String,
            }
            let row: Record<Kind> = decode(bytes)?;
            if row.body.kind == "LexicalScope" && !row.deleted {
                self.pending_scopes.borrow_mut().insert(id);
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(crate) fn reset_request(&self) {
        self.name_draft.borrow_mut().take();
        self.composition_projections.borrow_mut().clear();
        self.call_frames.borrow_mut().clear();
        self.call_seen.borrow_mut().clear();
        self.input_group.borrow_mut().clear();
        self.group_outputs.borrow_mut().clear();
        self.input_isolation.borrow_mut().clear();
        self.command_inputs.borrow_mut().clear();
        self.command_observed.borrow_mut().clear();
        self.command_environment.borrow_mut().clear();
        self.command_bytes.borrow_mut().clear();
        self.loaded_sources.borrow_mut().clear();
        self.file_cache.borrow_mut().clear();
        self.position_cache.borrow_mut().clear();
        self.source_analysis.borrow_mut().clear();
        // Proofs belong to the native graph, not to a disposable Lua request.
        // Graph writes invalidate them; begin() checks the signal publication.
        self.produced.borrow_mut().clear();
        self.published_definitions.borrow_mut().clear();
        self.captured_scopes.borrow_mut().clear();
        self.new_outputs.borrow_mut().clear();
        self.native_publication.set(false);
        self.publication_rows.borrow_mut().clear();
        self.occurrences.borrow_mut().clear();
        self.bound_scopes.borrow_mut().clear();
        self.reads.set(0);
        self.decoded_bytes.set(0);
        self.row_writes.set(0);
        self.cell_creations.set(0);
        self.model_writes.set(0);
        self.models_recomputed.set(0);
        self.models_checked.set(0);
        self.row_write_bytes.set(0);
        self.commits.set(0);
        self.commit_ns.set(0);
        self.write_transactions.set(0);
        self.volatile_input.set(false);
    }
    pub(crate) fn memory() -> Result<Rc<Self>> {
        let db = Database::builder()
            .set_cache_size(32 * 1024 * 1024)
            .create_with_backend(redb::backends::InMemoryBackend::new())
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        Self::new(db)
    }
    #[cfg(test)]
    pub(crate) fn open(path: &Path) -> Result<Rc<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        }
        Self::new(
            Database::builder()
                .set_cache_size(32 * 1024 * 1024)
                .create(path)
                .map_err(|e| crate::CoreError::Storage(format!("{}: {e}", path.display())))?,
        )
    }
    fn new(database: Database) -> Result<Rc<Self>> {
        Self::new_owner(database, None)
    }
    pub(crate) fn shared(path: &Path) -> Result<Rc<Self>> {
        Self::new_owner(Self::database(path)?, Some(path.to_owned()))
    }
    fn database(path: &Path) -> Result<Database> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        }
        Database::builder()
            .set_cache_size(32 * 1024 * 1024)
            .create(path)
            .map_err(|e| crate::CoreError::Storage(format!("{}: {e}", path.display())))
    }
    fn new_owner(database: Database, shared_path: Option<std::path::PathBuf>) -> Result<Rc<Self>> {
        let store = Self::state(std::sync::Arc::new(database), shared_path, false);
        store.begin()?;
        store.initialize_schema()?;
        Ok(store)
    }
    pub(crate) fn published(&self) -> Result<crate::PublishedModel> {
        self.ensure_project()?;
        Ok(crate::PublishedModel {
            database: self
                .database
                .borrow()
                .as_ref()
                .ok_or("database closed")?
                .clone(),
            snapshot: Some(match &self.overlay {
                Some(overlay) => overlay.pinned(),
                None => overlay::Backend::new(self.snapshot()?),
            }),
            explorer: None,
            semantic_revision: self.semantic_revision(),
            base_epoch: self.overlay.as_ref().map_or(0, |backend| {
                backend.view.read().unwrap().1.semantic_base_epoch
            }),
            live_backend: self.overlay.clone(),
            saved_inputs: self.matches_base_inputs()?,
        })
    }
    pub(crate) fn reader(model: &crate::PublishedModel) -> Result<Rc<Self>> {
        let mut store = Self::state(model.database.clone(), None, true);
        Rc::get_mut(&mut store).unwrap().overlay = model
            .live_backend
            .as_ref()
            .or(model.snapshot.as_ref())
            .map(overlay::Backend::pinned);
        store.begin()?;
        store.ensure_project()?;
        Ok(store)
    }
    pub(crate) fn signal_buffers(
        &self,
        buffers: &std::collections::HashMap<String, Option<String>>,
    ) -> Result<bool> {
        let mut changed = Vec::new();
        for (path, source) in buffers {
            let Some(file) = self.source_record(path)? else {
                continue;
            };
            if file.source.as_ref() == source.as_ref() {
                continue;
            }
            let fingerprint = source.as_deref().map(typeql_protocol::lua::fingerprint);
            if file.semantic_hash != fingerprint {
                changed.extend(self.source_changes(&file, source.as_deref(), false)?);
            }
        }
        if changed.is_empty() && self.transaction.borrow().is_none() {
            return Ok(false);
        }
        self.invalidate(&changed)?;
        // Publish flags only. No evaluation, input validation or disk writer is
        // involved. The shared layer also protects against an older writer.
        if let Some(tx) = self.transaction.borrow_mut().take() {
            tx.commit()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        }
        self.read_transaction.borrow_mut().take();
        self.begin()?;
        Ok(true)
    }
    pub(crate) fn signal_environment(&self, hashes: &serde_json::Value) -> Result<bool> {
        let mut changed = Vec::new();
        for (name, hash) in hashes.as_object().into_iter().flatten() {
            let Some(id) =
                self.find_selected_id(Role::Definition, &format!("environment:{name}"))?
            else {
                continue;
            };
            if let Some(facade::Definition::Environment { hash: previous, .. }) =
                self.load::<_, facade::Definition>(Role::Definition, &id)?
            {
                if previous.as_deref() != hash.as_str() {
                    changed.push(id);
                }
            }
        }
        if changed.is_empty() {
            return Ok(false);
        }
        self.invalidate(&changed)?;
        if let Some(tx) = self.transaction.borrow_mut().take() {
            tx.commit()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        }
        self.read_transaction.borrow_mut().take();
        Ok(true)
    }
    pub(crate) fn signal_reader(model: &crate::PublishedModel) -> Result<Rc<Self>> {
        let mut store = Self::state(model.database.clone(), None, false);
        Rc::get_mut(&mut store).unwrap().overlay = model
            .live_backend
            .as_ref()
            .or(model.snapshot.as_ref())
            .cloned();
        store.begin()?;
        store.ensure_project()?;
        Ok(store)
    }
    fn state(
        database: std::sync::Arc<Database>,
        shared_path: Option<std::path::PathBuf>,
        read_only: bool,
    ) -> Rc<Self> {
        let store = Rc::new(Self {
            name_draft: Default::default(),
            composition_projections: Default::default(),
            call_frames: Default::default(),
            call_seen: Default::default(),
            explicit_inputs: RefCell::new(None),
            database_opens: std::cell::Cell::new(1),
            database: RefCell::new(Some(database)),
            read_only,
            cache_epoch: Default::default(),
            overlay: None,
            shared_path,
            configuration: RefCell::new(None),
            input_snapshot: RefCell::new(None),
            transaction: RefCell::new(None),
            read_transaction: RefCell::new(None),
            project: RefCell::new(None),
            reads: Default::default(),
            decoded_bytes: Default::default(),
            commits: Default::default(),
            commit_ns: Default::default(),
            input_conflict: Default::default(),
            conflict_reason: Default::default(),
            occurrences: Default::default(),
            bound_scopes: Default::default(),
            changed: Default::default(),
            marked: Default::default(),
            checked: Default::default(),
            check_cache: Default::default(),
            result_versions: Default::default(),
            semantic_versions: Default::default(),
            produced: Default::default(),
            published_definitions: Default::default(),
            pending_scopes: Default::default(),
            captured_scopes: Default::default(),
            new_outputs: Default::default(),
            native_publication: Default::default(),
            publication_rows: Default::default(),
            row_writes: Default::default(),
            cell_creations: Default::default(),
            model_writes: Default::default(),
            models_recomputed: Default::default(),
            models_checked: Default::default(),
            row_write_bytes: Default::default(),
            scratch_next: std::cell::Cell::new(usize::MAX as u64),
            object_id_floor: Default::default(),
            input_group: RefCell::new(Vec::new()),
            group_outputs: Default::default(),
            input_isolation: Default::default(),
            command_inputs: Default::default(),
            command_observed: Default::default(),
            command_environment: Default::default(),
            command_bytes: Default::default(),
            loaded_sources: Default::default(),
            file_cache: Default::default(),
            source_analysis: Default::default(),
            position_cache: Default::default(),
            write_transactions: Default::default(),
            volatile_input: Default::default(),
            failure_checks: Default::default(),
            failure_files: Default::default(),
            failure_disk: Default::default(),
            failure_disk_reads: Default::default(),
        });
        store
    }
    fn initialize_schema(&self) -> Result<()> {
        if let Some(tx) = self.read_transaction.borrow().as_ref() {
            match tx.open_table(META) {
                Ok(meta)
                    if meta
                        .get("project")
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_some() =>
                {
                    return Ok(())
                }
                Ok(_) | Err(redb::TableError::TableDoesNotExist(_)) => {}
                Err(error) => return Err(crate::CoreError::Storage(error.to_string())),
            }
        }
        self.write(|tx| {
            let mut meta = tx
                .open_table(META)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let missing = meta
                .get("project")
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_none();
            if missing {
                self.changed.set(true);
                let database_id = format!(
                    "{:x}",
                    Sha256::digest(format!(
                        "{}:{:?}",
                        std::process::id(),
                        std::time::SystemTime::now()
                    ))
                );
                let bytes = encode(&Project {
                    schema_version: SCHEMA_VERSION,
                    codec_hash: codec_hash(),
                    next_id: 1,
                    model_revision: 0,
                    storage_revision: 0,
                    semantic_revision: 0,
                    sdk_semantics_hash: String::new(),
                    database_id,
                    root: String::new(),
                    engine_hash: String::new(),
                    input_tree_hash: String::new(),
                    overlay_layout_hash: String::new(),
                    role_counts: Default::default(),
                    environment: Default::default(),
                })?;
                meta.insert("project", bytes.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            macro_rules! normal {
                ($table:expr, $effect:ident, $reset:ident) => {
                    tx.open_table($table)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                };
            }
            macro_rules! multi {
                ($table:expr, $effect:ident, $reset:ident) => {
                    tx.open_multimap_table($table)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                };
            }
            drop(meta);
            tables!(normal, multi);
            Ok(())
        })?;
        // Schema creation must survive aborting the first model command. No
        // model input has been observed yet, so commit independently of command
        // validation and command write statistics.
        self.read_transaction.borrow_mut().take();
        self.transaction
            .borrow_mut()
            .take()
            .ok_or("missing schema transaction")?
            .commit()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        self.changed.set(false);
        self.reset_request();
        self.begin()?;
        Ok(())
    }
    pub(crate) fn begin(&self) -> Result<()> {
        self.failure_checks.borrow_mut().clear();
        self.failure_files.borrow_mut().clear();
        if self.transaction.borrow().is_some() || self.read_transaction.borrow().is_some() {
            return Err("storage command already active".into());
        }
        *self.read_transaction.borrow_mut() = Some(if let Some(overlay) = &self.overlay {
            ReadTransaction::memory(overlay)
        } else {
            ReadTransaction::Disk(
                self.database
                    .borrow()
                    .as_ref()
                    .ok_or("semantic database is closed")?
                    .begin_read()
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
            )
        });
        self.check_cache.borrow_mut().clear();
        self.semantic_versions.borrow_mut().clear();
        Ok(())
    }
    fn promote_write(&self) -> Result<()> {
        if self.transaction.borrow().is_some() {
            return Ok(());
        }
        if self.read_transaction.borrow_mut().take().is_none() {
            return Err("graph write outside a storage command".into());
        }
        let mut transaction = if let Some(overlay) = &self.overlay {
            WriteTransaction::memory(overlay)
        } else {
            transaction::disk(
                self.database
                    .borrow()
                    .as_ref()
                    .ok_or("semantic database is closed")?
                    .begin_write()
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
            )
        };
        transaction
            .set_durability(redb::Durability::Immediate)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        *self.transaction.borrow_mut() = Some(transaction);
        self.write_transactions
            .set(self.write_transactions.get() + 1);
        Ok(())
    }
    pub(crate) fn configure(&self, root: &str, engine: &str) -> Result<()> {
        self.prepare(root, engine)?;
        *self.configuration.borrow_mut() = Some((root.into(), engine.into()));
        Ok(())
    }
    /// Module namespaces are relative to the model, independent of checkout and
    /// source positions. The call site's module owns its nominal declarations.
    pub(crate) fn module_namespace(&self, path: &str) -> String {
        let normalized = path.replace('\\', "/");
        let normalized = normalized
            .split_once("/lua/typeql/")
            .map(|(_, suffix)| format!("typeql/{suffix}"))
            .unwrap_or(normalized);
        let configuration = self.configuration.borrow();
        let relative = configuration
            .as_ref()
            .and_then(|(root, _)| Path::new(&normalized).strip_prefix(root).ok())
            .unwrap_or_else(|| Path::new(&normalized));
        let relative = relative.to_string_lossy();
        let relative = relative.strip_prefix("./").unwrap_or(&relative);
        let relative = relative.strip_prefix("lua/").unwrap_or(relative);
        let relative = relative.strip_suffix(".lua").unwrap_or(relative);
        relative
            .strip_suffix("/init")
            .unwrap_or(relative)
            .replace('/', ".")
    }
    pub(crate) fn checkpoint(&self, path: &Path) -> Result<()> {
        self.start_command()?;
        // Publish prepare() changes before copying, while retaining our OS lock.
        let result = self.commit().and_then(|()| {
            self.shared_path
                .as_ref()
                .ok_or(crate::CoreError::Invalid(
                    "memory database cannot be copied".into(),
                ))
                .and_then(|source| {
                    std::fs::copy(source, path)
                        .map(|_| ())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
        });
        let ended = self.finish_command();
        result.and(ended)
    }
    fn artifacts(&self) -> Vec<std::path::PathBuf> {
        if let Some(inputs) = self.explicit_inputs.borrow().as_ref() {
            return inputs.artifacts.clone();
        }
        Vec::new()
    }
    pub(crate) fn configure_snapshot(
        &self,
        root: &str,
        engine: &str,
        snapshot: crate::inputs::Snapshot,
    ) -> Result<()> {
        self.prepare_snapshot(root, engine, Some(snapshot))?;
        *self.configuration.borrow_mut() = Some((root.into(), engine.into()));
        Ok(())
    }
    pub(crate) fn start_command(&self) -> Result<()> {
        if self.transaction.borrow().is_none() && self.read_transaction.borrow().is_none() {
            self.begin()?;
        }
        self.ensure_project()
    }
    pub(crate) fn finish_command(&self) -> Result<()> {
        self.begin()
    }
    fn seal_output_checks(&self, ids: &[u64]) -> Result<()> {
        // A unit may publish mutually linked project/declaration rows. Their
        // proofs describe the final graph, not intermediate construction order.
        for &id in ids {
            let mut inputs = self.dependencies_of(id)?;
            let back_reference = read!(self, tx, {
                let table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|v| -> Result<Option<u64>> {
                        #[derive(Deserialize)]
                        struct Header {
                            role: Role,
                        }
                        let header: Header = decode(v.value())?;
                        if !matches!(header.role, Role::Definition | Role::Plan) {
                            return Ok(None);
                        }
                        let row: Record<serde_json::Value> = decode(v.value())?;
                        Ok(
                            if header.role == Role::Definition && row.body["kind"] == "Application"
                            {
                                row.body["result"].as_u64()
                            } else if header.role == Role::Plan && row.body["tag"] == "model" {
                                row.body["reverse"].as_u64()
                            } else {
                                None
                            },
                        )
                    })
                    .transpose()?
                    .flatten())
            })?;
            if let Some(result) = back_reference {
                inputs.retain(|&id| id != result);
            }
            self.seal_checks(id, &inputs)?;
        }
        Ok(())
    }
    fn scope_output_hash<T: Serialize>(&self, body: &T, inputs: &[u64]) -> Result<[u8; 32]> {
        let value =
            serde_json::to_value(body).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let hash = self.result_hash(Role::Scope, body, None)?;
        if value["selector"]
            .as_str()
            .is_some_and(|s| s.starts_with("project:") || s.starts_with("namespace:"))
        {
            return Ok(hash);
        }
        let mut digest = Sha256::new();
        digest.update(hash);
        for &id in inputs {
            let stable = read!(self, tx, {
                if tx
                    .open_table(FILE_INPUTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .is_some()
                {
                    return Ok(true);
                }
                let table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| decode::<Record<serde_json::Value>>(r.value()))
                    .transpose()?
                    .is_some_and(|r| {
                        r.role == Role::Definition
                            && matches!(
                                r.body["kind"].as_str(),
                                Some("Module" | "Environment" | "FileBytes")
                            )
                    }))
            })?;
            if stable {
                digest.update(id.to_le_bytes());
                digest.update(encode(&self.semantic_version(id)?)?);
            }
        }
        Ok(digest.finalize().into())
    }
    fn finish_scope_inputs(&self, outputs: &HashSet<u64>, inputs: &[u64]) -> Result<()> {
        let mut updates = Vec::new();
        for &id in outputs {
            let row = read!(self, tx, {
                #[derive(Deserialize)]
                struct Header {
                    role: Role,
                }
                let table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let row = table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(match row {
                    Some(row) if decode::<Header>(row.value())?.role == Role::Scope => {
                        Some(decode::<Record<Scope>>(row.value())?)
                    }
                    _ => None,
                })
            })?;
            if let Some(mut row) = row {
                let dependencies = inputs
                    .iter()
                    .copied()
                    .filter(|&input| input != id)
                    .collect::<Vec<_>>();
                if !row.body.selector.starts_with("project:")
                    && !row.body.selector.starts_with("namespace:")
                {
                    self.extend_dependencies(id, &dependencies)?;
                }
                let hash = self.scope_output_hash(&row.body, &self.dependencies_of(id)?)?;
                if row.semantic_hash != Some(hash) {
                    row.semantic_hash = Some(hash);
                    updates.push((id, encode(&row)?));
                }
            }
        }
        if !updates.is_empty() {
            self.invalidate_except(
                &updates.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
                outputs,
                true,
            )?;
            self.write(|tx| {
                let mut table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for (id, bytes) in updates {
                    table
                        .insert(id, bytes.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                self.changed.set(true);
                Ok(())
            })?;
        }
        self.seal_output_checks(&outputs.iter().copied().collect::<Vec<_>>())?;
        Ok(())
    }
    pub(crate) fn begin_native_publication(&self) {
        self.native_publication.set(true);
        self.publication_rows.borrow_mut().clear();
    }
    pub(crate) fn finish_native_publication(&self, success: bool) -> Result<()> {
        self.native_publication.set(false);
        let ids = self.publication_rows.take().into_iter().collect::<Vec<_>>();
        if success {
            self.seal_output_checks(&ids)?;
        }
        Ok(())
    }
    pub(crate) fn commit(&self) -> Result<()> {
        let result = self.commit_unit();
        if result.is_err() {
            self.abort()?;
        }
        result
    }
    fn commit_unit(&self) -> Result<()> {
        let started = std::time::Instant::now();
        self.validate_inputs()?;
        let validated = started.elapsed();
        if self.input_conflict.get() {
            return Err(crate::CoreError::InputConflict(format!(
                "source changed during a semantic command; restart its owner ({})",
                self.conflict_reason
                    .borrow()
                    .as_deref()
                    .unwrap_or("inputs changed")
            )));
        }
        self.seal_output_checks(&self.produced.borrow().iter().copied().collect::<Vec<_>>())?;
        let sealed = started.elapsed();
        // Captured bindings can be invalidated by the final graph flush in the
        // same wave. Their proofs now describe that completed graph; publish
        // their flags here instead of reviving them during the next read.
        if self.changed.get() || !self.produced.borrow().is_empty() {
            self.seal_output_checks(
                &self
                    .captured_scopes
                    .borrow()
                    .iter()
                    .copied()
                    .collect::<Vec<_>>(),
            )?;
            let scopes = self
                .pending_scopes
                .borrow()
                .iter()
                .copied()
                .collect::<Vec<_>>();
            for id in scopes {
                let exists = self.record_bytes(Role::Definition, &id)?.is_some();
                if !exists || self.check_current(id)? {
                    self.pending_scopes.borrow_mut().remove(&id);
                }
            }
        }

        for path in self
            .loaded_sources
            .borrow()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
        {
            self.mark_syntax(&path)?;
        }
        self.new_outputs.borrow_mut().clear();
        let scoped = started.elapsed();
        if !self.changed.get() {
            if let Some(tx) = self.transaction.borrow_mut().take() {
                tx.abort()
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            self.read_transaction.borrow_mut().take();
            self.project.borrow_mut().take();
            return Ok(());
        }
        if let Some(project) = self.project.borrow_mut().as_mut() {
            project.storage_revision += 1;
        }
        if let Some(project) = self.project.borrow().as_ref() {
            self.write(|tx| {
                tx.open_table(META)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert("project", encode(project)?.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(())
            })?;
        }
        self.check_context_budget()?;
        if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            eprintln!(
                "typeql-commit: validate {:?}, outputs {:?}, scopes {:?}, compact {:?}",
                validated,
                sealed - validated,
                scoped - sealed,
                started.elapsed() - scoped
            );
        }

        let begin = std::time::Instant::now();
        self.transaction
            .borrow_mut()
            .take()
            .ok_or("no storage command")?
            .commit()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        self.project.borrow_mut().take();
        self.changed.set(false);
        self.commits.set(self.commits.get() + 1);
        self.commit_ns
            .set(self.commit_ns.get() + begin.elapsed().as_nanos() as u64);
        Ok(())
    }
    pub(crate) fn abort(&self) -> Result<()> {
        self.name_draft.borrow_mut().take();
        self.composition_projections.borrow_mut().clear();
        self.call_frames.borrow_mut().clear();
        self.call_seen.borrow_mut().clear();
        self.check_cache.borrow_mut().clear();
        self.semantic_versions.borrow_mut().clear();
        self.new_outputs.borrow_mut().clear();
        self.input_conflict.set(false);
        self.conflict_reason.borrow_mut().take();
        self.changed.set(false);
        self.project.borrow_mut().take();
        self.read_transaction.borrow_mut().take();
        if let Some(tx) = self.transaction.borrow_mut().take() {
            tx.abort()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        }
        Ok(())
    }
    fn write<T>(&self, f: impl FnOnce(&WriteTransaction) -> Result<T>) -> Result<T> {
        if self.read_only {
            return Err("published model is read-only".into());
        }
        let failure_checks = self.failure_checks.take();
        let proofs = self.check_cache.take();
        let mut versions = self.semantic_versions.take();
        let epoch = self.cache_epoch.get();
        self.cache_epoch.set(self.cache_epoch.get().wrapping_add(1));
        self.promote_write()?;
        let transaction = self.transaction.borrow();
        let transaction = transaction
            .as_ref()
            .ok_or("graph access outside a storage command")?;
        let before = transaction.write_epoch();
        let before_proofs = transaction.proof_write_epoch();
        let before_versions = transaction.version_write_epoch();
        let version_snapshot = transaction.version_snapshot();
        let result = f(transaction);
        if let Some(snapshot) = version_snapshot {
            let changed = if before_versions == transaction.version_write_epoch() {
                Vec::new()
            } else {
                transaction.changed_versions(&snapshot)
            };
            if !changed.contains(&0) {
                for id in changed {
                    versions.remove(&id);
                }
                // Every version is a column keyed by its own input/object ID.
                // Flags and unrelated rows cannot invalidate these cached hashes.
                *self.semantic_versions.borrow_mut() = versions;
            }
        }
        if before_proofs.is_some() && before_proofs == transaction.proof_write_epoch() {
            // Identity, position and inventory metadata change no input
            // version, readiness flag, dependency edge or saved input proof.
            *self.check_cache.borrow_mut() = proofs;
            if before == transaction.write_epoch() {
                *self.failure_checks.borrow_mut() = failure_checks;
                self.cache_epoch.set(epoch);
            }
        }
        result
    }
    pub(crate) fn next_id(&self) -> Result<u64> {
        self.ensure_project()?;
        Ok(self.project.borrow().as_ref().unwrap().next_id)
    }
    pub(crate) fn database_id(&self) -> Result<String> {
        self.ensure_project()?;
        Ok(self.project.borrow().as_ref().unwrap().database_id.clone())
    }
    fn ensure_project(&self) -> Result<()> {
        if self.project.borrow().is_some() {
            return Ok(());
        }
        let project = read!(self, tx, {
            let table = tx
                .open_table(META)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let data = table
                .get("project")
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .ok_or("missing project metadata")?;
            decode::<Project>(data.value())
        })?;
        *self.project.borrow_mut() = Some(project);
        Ok(())
    }
    pub(crate) fn allocate(&self) -> Result<u64> {
        self.ensure_project()?;
        let mut project = self.project.borrow_mut();
        let project = project.as_mut().unwrap();
        if self.overlay.is_some() {
            project.next_id = project.next_id.max(1u64 << 52);
        }
        project.next_id = project.next_id.max(self.object_id_floor.get());
        let id = project.next_id;
        project.next_id = id.checked_add(1).ok_or("object ID space exhausted")?;
        self.changed.set(true);
        Ok(id)
    }
    pub(crate) fn ephemeral_ids(&self, floor: u64, parent: &Store) {
        self.object_id_floor.set(floor);
        *self.configuration.borrow_mut() = parent.configuration.borrow().clone();
        *self.explicit_inputs.borrow_mut() = parent.explicit_inputs.borrow().clone();
        *self.input_snapshot.borrow_mut() = parent.input_snapshot.borrow().clone();
    }
    pub(crate) fn identity<T: Serialize>(
        &self,
        kind: &str,
        parts: &T,
        distinct: bool,
    ) -> Result<u64> {
        self.constructor_identity(kind, parts, distinct)
    }
    fn temporary_id(&self) -> u64 {
        let id = self.scratch_next.get();
        self.scratch_next.set(id - 1);
        id
    }
    fn invalidated(&self, id: u64) -> Result<bool> {
        read!(self, tx, { Ok(tx.readiness(id)? == Some(State::Stale)) })
    }
    fn invalidate(&self, files: &[u64]) -> Result<usize> {
        self.invalidate_except(files, &HashSet::new(), false)
    }
    fn invalidate_except(
        &self,
        files: &[u64],
        produced: &HashSet<u64>,
        publishing: bool,
    ) -> Result<usize> {
        self.write(|tx| {
            let reverse = tx
                .open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut affected = HashSet::new();
            let mut todo = files.to_vec();
            while let Some(id) = todo.pop() {
                if !affected.insert(id) {
                    continue;
                }
                for dependent in reverse
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    todo.push(
                        dependent
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    );
                }
            }
            let mut count = 0;
            for id in affected {
                if produced.contains(&id)
                    || publishing && self.published_definitions.borrow().contains(&id)
                    || publishing
                        && self.native_publication.get()
                        && self.publication_rows.borrow().contains(&id)
                {
                    continue;
                }
                self.produced.borrow_mut().remove(&id);
                self.published_definitions.borrow_mut().remove(&id);
                if tx.readiness(id)? == Some(State::Current) {
                    // Readiness changes never touch immutable model payloads.
                    tx.set_readiness(id, State::Stale)?;
                    self.marked.set(self.marked.get() + 1);
                    count += 1;
                }
            }
            if count > 0 {
                self.changed.set(true);
            }
            Ok(count)
        })
    }
    fn extend_dependencies(&self, id: u64, files: &[u64]) -> Result<()> {
        self.write(|tx| {
            let mut forward = tx
                .open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut reverse = tx
                .open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for &file in files {
                forward
                    .insert(id, file)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                reverse
                    .insert(file, id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })?;
        self.seal_checks(id, &self.dependencies_of(id)?)
    }
    #[cfg(test)]
    fn replace_dependencies(
        &self,
        id: u64,
        dependencies: impl IntoIterator<Item = u64>,
    ) -> Result<()> {
        self.write(|tx| {
            let mut forward = tx
                .open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut reverse = tx
                .open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let old = forward
                .remove_all(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| {
                    v.map(|v| v.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<Vec<_>>>()?;
            for input in old {
                reverse
                    .remove(input, id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            for input in dependencies {
                forward
                    .insert(id, input)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                reverse
                    .insert(input, id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })?;
        self.seal_checks(id, &self.dependencies_of(id)?)
    }
    fn dependencies_of(&self, id: u64) -> Result<Vec<u64>> {
        read!(self, tx, {
            tx.open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    entry
                        .map(|entry| entry.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect()
        })
    }
    fn constructor_identity<T: Serialize>(
        &self,
        kind: &str,
        parts: &T,
        distinct: bool,
    ) -> Result<u64> {
        let normalized = if kind == "plan" && distinct {
            let parts = serde_json::to_value(parts)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            (parts["plan"]["tag"]=="model" && parts["plan"]["name"].as_str().is_some_and(|s|!s.is_empty())).then(||serde_json::json!({"project":parts["project"],"plan":{"tag":"model","name":parts["plan"]["name"],"identity":parts["plan"]["identity"]}}))
        } else {
            None
        };
        let key = if let Some(normalized) = normalized {
            encode(&(kind, normalized))?
        } else {
            encode(&(kind, parts))?
        };
        let ordinal = if distinct {
            let hash: [u8; 32] = Sha256::digest(&key).into();
            let mut counts = self.occurrences.borrow_mut();
            let count = counts.entry(hash).or_default();
            let ordinal = *count;
            *count += 1;
            ordinal
        } else {
            0
        };
        // This is an identity index, not a semantic object or an object count.
        // The MessagePack constructor key is self-delimiting; a fixed-width
        // ordinal suffix avoids encoding its bytes again as a JSON integer array.
        let mut key = key;
        key.extend_from_slice(&ordinal.to_le_bytes());
        let existing = read!(self, tx, {
            Ok(tx
                .open_table(LOOKUP)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((33, key.as_slice()))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value()))
        })?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let id = if matches!(kind, "declaration" | "nominal-dimension") {
            match self.source_identity(
                kind,
                &serde_json::to_value(parts)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
                ordinal,
            )? {
                Some(id) => id,
                None => self.allocate()?,
            }
        } else {
            self.allocate()?
        };
        self.write(|tx| {
            tx.open_table(LOOKUP)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert((33, key.as_slice()), id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        Ok(id)
    }
    fn lookup<Q: Serialize + ?Sized>(&self, role: Role, key: &Q) -> Result<Option<u64>> {
        let key = encode(key)?;
        read!(self, tx, {
            Ok(tx
                .open_table(LOOKUP)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((role as u8, key.as_slice()))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value()))
        })
    }
    fn bind<Q: Serialize + ?Sized>(&self, role: Role, key: &Q, id: u64) -> Result<()> {
        self.ensure_project()?;
        let type_key = if role == Role::Set {
            serde_json::to_value(key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .as_str()
                .map(str::to_owned)
        } else {
            None
        };
        let key = encode(key)?;
        self.write(|tx| {
            if let Some(key) = &type_key {
                tx.open_table(TYPE_KEYS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert(id, key.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            let previous = tx
                .open_table(LOOKUP)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert((role as u8, key.as_slice()), id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|previous| previous.value());
            let new = previous.is_none();
            if previous != Some(id) {
                self.changed.set(true);
            }
            if new {
                self.changed.set(true);
                *self
                    .project
                    .borrow_mut()
                    .as_mut()
                    .unwrap()
                    .role_counts
                    .entry((role as u8).to_string())
                    .or_default() += 1;
            }
            Ok(())
        })
    }
    fn reserve<Q: Serialize + ?Sized>(&self, role: Role, key: &Q) -> Result<u64> {
        if let Some(id) = self.lookup(role, key)? {
            return Ok(id);
        }
        let id = if role.owns_id() {
            serde_json::to_value(key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .as_u64()
                .ok_or("object primary ID must be an integer")?
        } else {
            self.allocate()?
        };
        if id == 0 {
            return Err("object ID zero is reserved".into());
        }
        if role.owns_id() {
            self.ensure_project()?;
            let mut project = self.project.borrow_mut();
            let project = project.as_mut().unwrap();
            if project.next_id <= id {
                project.next_id = id.checked_add(1).ok_or("object ID space exhausted")?;
            }
        }
        self.bind(role, key, id)?;
        Ok(id)
    }
    fn record_bytes<K: Serialize + ?Sized>(
        &self,
        role: Role,
        key: &K,
    ) -> Result<Option<(u64, Vec<u8>)>> {
        let Some(id) = self.lookup(role, key)? else {
            return Ok(None);
        };
        let bytes = read!(self, tx, {
            let table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let Some(data) = table
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            else {
                return Ok(None);
            };
            self.reads.set(self.reads.get() + 1);
            self.decoded_bytes
                .set(self.decoded_bytes.get() + data.value().len() as u64);
            Ok(Some(data.value().to_vec()))
        })?;
        Ok(bytes.map(|bytes| (id, bytes)))
    }
    pub(crate) fn load<K: Serialize + ?Sized, V: Codec>(
        &self,
        role: Role,
        key: &K,
    ) -> Result<Option<V>> {
        let Some((id, bytes)) = self.record_bytes(role, key)? else {
            return Ok(None);
        };
        let record: Record<V::Body> = decode(&bytes)
            .map_err(|e| crate::CoreError::Storage(format!("object {id} ({role:?}): {e}")))?;
        if record.id != id || record.role != role || record.kind != role.kind() {
            return Err(crate::CoreError::Storage(format!(
                "object {id} codec/identity mismatch"
            )));
        }
        if record.deleted || self.invalidated(id)? {
            if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some()
                && matches!(
                    role,
                    Role::Declaration
                        | Role::Metric
                        | Role::Definition
                        | Role::Source
                        | Role::Scope
                )
            {
                eprintln!(
                    "typeql-load: {role:?} {id} {:?}, deleted={}, produced={}, inputs={:?}",
                    self.invalidated(id)?,
                    record.deleted,
                    self.produced.borrow().contains(&id),
                    self.dependencies_of(id)?
                );
                if role == Role::Definition {
                    let row: Record<serde_json::Value> = decode(&bytes)?;
                    eprintln!(
                        "typeql-facade: kind={}, name={}, cell={}, type={}, native={}",
                        row.body["kind"],
                        row.body["name"],
                        row.body["cell"],
                        row.body["syntax"]["dtype"],
                        row.body["syntax"]["native_id"]
                    );
                }
            }
            return Ok(None);
        }
        V::restored(record.body, self, role, id, &encode(key)?)
            .map(Some)
            .map_err(|error| match error {
                crate::CoreError::Invalid(message) => {
                    crate::CoreError::Storage(format!("object {id} ({role:?}): {message}"))
                }
                control => control,
            })
    }
    pub(crate) fn save<K: Serialize, V: Codec>(
        &self,
        role: Role,
        key: &K,
        value: &V,
    ) -> Result<()> {
        self.save_batch(role, &[(key, value)])
    }
    fn save_batch<K: Serialize, V: Codec>(&self, role: Role, rows: &[(K, &V)]) -> Result<()> {
        self.save_batch_with_inputs(role, rows, &[])
    }
    fn save_batch_with_inputs<K: Serialize, V: Codec>(
        &self,
        role: Role,
        rows: &[(K, &V)],
        retained_inputs: &[u64],
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        self.ensure_project()?;
        let built_revision = self.project.borrow().as_ref().unwrap().model_revision;
        // Bind the whole batch before encoding references. Forward type links
        // must not disappear from the dependency graph because of map order.
        for (key, _) in rows {
            self.reserve(role, key)?;
        }
        let type_hashes = if role == Role::Set {
            let mut staged = std::collections::BTreeMap::new();
            for (key, value) in rows {
                let id = self.reserve(role, key)?;
                let body = value.stored(self, role, &encode(key)?)?;
                staged.insert(
                    id,
                    serde_json::to_value(body)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
                );
            }
            self.type_hashes(&staged)?
        } else {
            std::collections::BTreeMap::new()
        };
        // Resolve typed references before borrowing the output table. This also
        // permits source normalization to insert its own small referenced rows.
        let mut prepared = Vec::with_capacity(rows.len());
        for (key, value) in rows {
            let id = self.reserve(role, key)?;
            let key = encode(key)?;
            let body = value.stored(self, role, &key)?;
            let mut dependencies =
                if let Some(ids) = V::stored_dependencies(&body, self, role, &key)? {
                    ids
                } else {
                    value.dependencies(self, role, &key)?
                };
            if matches!(
                role,
                Role::Expression | Role::Source | Role::Metric | Role::DimensionSource
            ) {
                let mut logical = Vec::with_capacity(dependencies.len());
                for dependency in dependencies {
                    if !self.definition_plan(dependency)? {
                        logical.push(dependency);
                    }
                }
                dependencies = logical;
            }
            dependencies.extend(retained_inputs.iter().copied());
            if role == Role::Declaration && value.formula_cell().is_none() {
                if let Some(inputs) = self.input_group.borrow().last() {
                    dependencies.extend(read!(self, tx, {
                        let files = tx
                            .open_table(FILE_INPUTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        let objects = tx
                            .open_table(OBJECTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        let mut observed = Vec::new();
                        for &input in inputs {
                            if input == id {
                                continue;
                            }
                            if files
                                .get(input)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                .is_some()
                            {
                                observed.push(input);
                                continue;
                            }
                            if let Some(row) = objects
                                .get(input)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            {
                                #[derive(Deserialize)]
                                struct Header {
                                    role: Role,
                                }
                                let header: Header = decode(row.value())?;
                                let external = if header.role == Role::Definition {
                                    #[derive(Deserialize)]
                                    struct Kind {
                                        kind: String,
                                    }
                                    let row: Record<Kind> = decode(row.value())?;
                                    matches!(
                                        row.body.kind.as_str(),
                                        "Module" | "Function" | "Environment" | "FileBytes"
                                    )
                                } else {
                                    header.role == Role::Scope
                                };
                                if external {
                                    observed.push(input);
                                }
                            }
                        }
                        // SDK facades are aliases of the declaration's typed
                        // inputs, not additional reads of their entire graphs.
                        Ok(observed)
                    })?);
                }
            }
            if matches!(
                role,
                Role::Definition | Role::Declaration | Role::Binding | Role::Function
            ) {
                let mut json = if role == Role::Declaration {
                    serde_json::to_value(value)
                } else {
                    serde_json::to_value(&body)
                }
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if role == Role::Declaration {
                    self.position_definition(&mut json, true)?;
                }
                self.region_input(id, role, &json, &mut dependencies)?;
            }
            if role == Role::Scope {
                let body = serde_json::to_value(&body)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if !body["selector"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("project:") || s.starts_with("namespace:"))
                {
                    if let Some(inputs) = self.input_group.borrow().last() {
                        dependencies.extend(inputs.iter().copied().filter(|&i| i != id));
                    }
                }
            }
            let semantic_key = read!(self, tx, {
                let keys = tx
                    .open_table(FORMULA_KEYS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let key = keys
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|v| v.value().to_vec());
                Ok(key)
            })?;
            let semantic_hash = Some(match type_hashes.get(&id) {
                Some(hash) => *hash,
                None if role == Role::Scope => self.scope_output_hash(&body, &dependencies)?,
                None => self.result_hash_for_id(role, id, &body, semantic_key.as_ref())?,
            });
            let data = encode(&Record {
                id,
                kind: role.kind(),
                role,
                deleted: false,
                built_revision,
                semantic_key,
                semantic_hash,
                body,
            })?;
            prepared.push((id, data, dependencies));
        }
        if role == Role::Definition {
            for (id, data, _) in &prepared {
                if self.note_pending_scope(*id, data)? {
                    self.captured_scopes.borrow_mut().insert(*id);
                }
            }
        }
        let proofs = prepared
            .iter()
            .map(|(id, data, deps)| {
                let mut inputs = deps.clone();
                if role == Role::Definition {
                    if let Ok(record) = decode::<Record<serde_json::Value>>(data) {
                        if record.body["kind"] == "Application" {
                            if let Some(result) = record.body["result"].as_u64() {
                                inputs.retain(|&id| id != result);
                            }
                        }
                    }
                }
                (*id, inputs)
            })
            .collect::<Vec<_>>();
        let (prepared, changed_outputs, introduced) = read!(self, tx, {
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut changed = Vec::new();
            let mut changed_outputs = Vec::new();
            let mut introduced = Vec::new();
            for (id, mut data, dependencies) in prepared {
                let old = objects
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let unchanged = match old {
                    Some(old) if old.value() == data.as_slice() => true,
                    Some(old) => {
                        let bytes = old.value();
                        let old: Record<serde_json::Value> = decode(bytes)?;
                        let incoming: Record<serde_json::Value> = decode(&data)?;
                        if old.semantic_hash != incoming.semantic_hash {
                            changed_outputs.push(id);
                        }
                        let same = old.id == incoming.id
                            && old.deleted == incoming.deleted
                            && old.role == incoming.role
                            && old.kind == incoming.kind
                            && old.semantic_key == incoming.semantic_key
                            && old.semantic_hash == incoming.semantic_hash
                            && old.body == incoming.body;
                        if same {
                            // Revalidation changes proofs, not the value's
                            // build revision. This can fall through to the
                            // common row rather than retaining a full copy.
                            data = bytes.to_vec();
                        }
                        same
                    }
                    None => {
                        introduced.push(id);
                        false
                    }
                };
                let mut previous = self.dependencies_of(id)?;
                previous.sort_unstable();
                previous.dedup();
                let mut next = dependencies.clone();
                next.sort_unstable();
                next.dedup();
                if !unchanged || previous != next {
                    changed.push((id, data, dependencies, !unchanged));
                }
            }
            Ok((changed, changed_outputs, introduced))
        })?;
        for (id, _) in &proofs {
            let readiness = read!(self, tx, { tx.readiness(*id) })?;
            if role == Role::Declaration && readiness == Some(State::Stale) {
                self.models_recomputed.set(self.models_recomputed.get() + 1);
            }
            if readiness != Some(State::Current) {
                self.write(|tx| tx.set_readiness(*id, State::Current))?;
                self.changed.set(true);
            }
        }
        self.capture_objects(proofs.iter().map(|(id, _)| *id));
        self.new_outputs
            .borrow_mut()
            .extend(introduced.iter().copied());
        self.produced
            .borrow_mut()
            .extend(proofs.iter().map(|(id, _)| *id));
        if self.native_publication.get() {
            self.publication_rows
                .borrow_mut()
                .extend(proofs.iter().map(|(id, _)| *id));
        }
        if role != Role::Definition {
            for outputs in self
                .group_outputs
                .borrow_mut()
                .iter_mut()
                .skip(self.input_isolation.borrow().last().copied().unwrap_or(0))
            {
                outputs.extend(proofs.iter().map(|(id, _)| *id));
            }
        }
        if role == Role::Definition {
            self.published_definitions
                .borrow_mut()
                .extend(proofs.iter().map(|(id, _)| *id));
        }
        if prepared.is_empty() {
            for (id, inputs) in proofs {
                self.seal_checks(id, &inputs)?;
            }
            return Ok(());
        }
        if !changed_outputs.is_empty() {
            self.invalidate_except(
                &changed_outputs,
                &proofs.iter().map(|(id, _)| *id).collect(),
                true,
            )?;
        }
        if !introduced.is_empty() {
            // Forward references created in this command already describe the
            // new graph. Publishing their input for the first time must not
            // discard them before commit seals their final input versions.
            self.invalidate_except(&introduced, &self.new_outputs.borrow(), true)?;
        }
        if !changed_outputs.is_empty()
            || !introduced.is_empty()
            || role == Role::Plan && prepared.iter().any(|(_, _, _, changed)| *changed)
        {
            self.project
                .borrow_mut()
                .as_mut()
                .unwrap()
                .semantic_revision += 1;
        }
        self.write(|tx| {
            let mut table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut forward = tx
                .open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut reverse = tx
                .open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            #[derive(Deserialize)]
            struct Header {
                role: Role,
            }
            for (id, data, dependencies, payload_changed) in prepared {
                if let Some(old) = table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    if decode::<Header>(old.value())?.role != role {
                        return Err(
                            format!("object ID {id} already belongs to another kind").into()
                        );
                    }
                }
                if payload_changed {
                    table
                        .insert(id, data.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    self.row_writes.set(self.row_writes.get() + 1);
                    if role == Role::Declaration {
                        self.model_writes.set(self.model_writes.get() + 1);
                    }
                    self.row_write_bytes
                        .set(self.row_write_bytes.get() + data.len() as u64);
                }
                self.changed.set(true);
                let old = forward
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|v| {
                        v.map(|v| v.value())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))
                    })
                    .collect::<Result<BTreeSet<_>>>()?;
                let next = dependencies
                    .into_iter()
                    .filter(|id| *id != 0)
                    .collect::<BTreeSet<_>>();
                // Changing a payload does not replace its unchanged edges.
                // Rebuilding every reverse list makes a private warm flush
                // quadratic in the fanout of shared types and source files.
                for &dependency in old.difference(&next) {
                    forward
                        .remove(id, dependency)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    reverse
                        .remove(dependency, id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                for &dependency in next.difference(&old) {
                    forward
                        .insert(id, dependency)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    reverse
                        .insert(dependency, id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
            }
            Ok(())
        })?;
        for (id, inputs) in proofs {
            self.seal_checks(id, &inputs)?;
        }
        Ok(())
    }
    fn record_dependencies(
        role: Role,
        key: &serde_json::Value,
        value: &serde_json::Value,
        mut type_id: impl FnMut(&str) -> Result<Option<u64>>,
    ) -> Result<Vec<u64>> {
        use serde_json::Value;
        let mut dependencies = Vec::new();
        let mut add = |value: &Value| {
            if let Some(id) = value.as_u64().filter(|id| *id != 0) {
                dependencies.push(id);
            }
        };
        match role {
            Role::Expression => {
                let mut node = crate::formula::Expression::from_value(value.clone())?;
                node.map_links(true, &mut |id, _| {
                    if id != 0 {
                        dependencies.push(id as u64);
                    }
                    Ok(id)
                })?;
                for name in ["plan", "target_plan"] {
                    if let Some(id) = value[name].as_u64().filter(|id| *id != 0) {
                        dependencies.push(id);
                    }
                }
                for name in crate::formula::SOURCES {
                    if let Some(id) = value[*name]["source_id"].as_u64() {
                        dependencies.push(id);
                    }
                }
            }
            Role::Metric => {
                for name in ["source_id", "plan", "expression", "formula"] {
                    add(&value[name]);
                }
                for name in ["parents", "ordered_fields"] {
                    for id in value[name].as_array().into_iter().flatten() {
                        add(id);
                    }
                }
                for name in ["fields", "semantic_fields"] {
                    for id in value[name]
                        .as_object()
                        .into_iter()
                        .flat_map(|fields| fields.values())
                    {
                        add(id);
                    }
                }
            }
            Role::Plan => {
                for name in ["input", "left", "right", "reverse"] {
                    add(&value[name]);
                }
                add(&value["result_source"]["source_id"]);
                for name in ["branches", "conditions"] {
                    for id in value[name].as_array().into_iter().flatten() {
                        add(id);
                    }
                }
                for column in value["schema"].as_array().into_iter().flatten() {
                    add(&column["expression"]);
                    add(&column["formula"]);
                }
            }
            Role::Source => {
                add(&value["input"]);
                add(&value["data"]["id"]);
                add(&value["data"]["dimension_filter"]);
                for name in ["alternatives", "branches"] {
                    for id in value[name].as_array().into_iter().flatten() {
                        add(id);
                    }
                }
                for name in ["dimensions", "dimension_metrics", "conditions"] {
                    for id in value["data"][name].as_array().into_iter().flatten() {
                        add(id);
                    }
                }
            }
            Role::Dimension => add(&value["base"]),
            Role::EmptyFact => add(key),
            Role::SubtypeFact | Role::DisjointFact => {
                for id in key.as_array().into_iter().flatten() {
                    add(id);
                }
            }
            Role::Declaration => {
                for name in ["value", "domain"] {
                    add(&value["application"][name]);
                }
            }
            Role::Binding => {
                add(&value["scope_id"]);
                add(&value["target_id"]);
                add(&value["file_id"]);
            }
            Role::Scope => {
                add(&value["parent_id"]);
                add(&value["owner_file_id"]);
                for id in value["imports"].as_array().into_iter().flatten() {
                    add(id);
                }
            }
            Role::Function => {
                add(&value["scope_id"]);
                add(&value["file_id"]);
            }
            Role::DimensionSource => {
                add(&value["plan"]);
                add(&value["expression"]);
                add(&value["source_id"]);
            }
            Role::Set | Role::SourceKey | Role::Definition => (),
        }
        let mut types = Vec::new();
        match role {
            Role::Set => {
                for name in ["parent", "left", "right", "primitive"] {
                    if let Some(key) = value[name].as_str().filter(|key| !key.is_empty()) {
                        types.push(key);
                    }
                }
                for key in value["parts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    types.push(key);
                }
                for field in value["fields"].as_array().into_iter().flatten() {
                    if let Some(key) = field["type"].as_str() {
                        types.push(key);
                    }
                }
            }
            Role::Metric => {
                for name in ["type", "returns"] {
                    if let Some(key) = value[name].as_str() {
                        types.push(key);
                    }
                }
            }
            Role::Declaration => {
                for name in ["domain", "result"] {
                    if let Some(key) = value[name].as_str() {
                        types.push(key);
                    }
                }
            }
            Role::Dimension => {
                if let Some(key) = value["key"].as_str() {
                    types.push(key);
                }
            }
            Role::DimensionSource => {
                if let Some(key) = key[1].as_str() {
                    types.push(key);
                }
            }
            _ => (),
        }
        for key in types {
            if let Some(id) = type_id(key)? {
                dependencies.push(id);
            }
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        Ok(dependencies)
    }
    fn type_columns(
        role: Role,
        value: &mut serde_json::Value,
        mut visit: impl FnMut(&mut serde_json::Value) -> Result<()>,
    ) -> Result<()> {
        if !value.is_object() {
            return Ok(());
        }
        let columns: &[&str] = match role {
            Role::Set => &["parent", "left", "right", "primitive"],
            Role::Metric => &["type", "returns"],
            Role::Declaration => &["domain", "result"],
            Role::Dimension => &["key"],
            _ => &[],
        };
        for column in columns {
            if let Some(value) = value.get_mut(*column) {
                visit(value)?;
            }
        }
        if role == Role::Set {
            for value in value
                .get_mut("parts")
                .and_then(serde_json::Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                visit(value)?;
            }
            for field in value
                .get_mut("fields")
                .and_then(serde_json::Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(value) = field.get_mut("type") {
                    visit(value)?;
                }
            }
        }
        if role == Role::Plan {
            for field in value
                .get_mut("schema")
                .and_then(serde_json::Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(value) = field.get_mut("type_key") {
                    visit(value)?;
                }
            }
        }
        Ok(())
    }
    fn dehydrate(
        role: Role,
        key: &serde_json::Value,
        value: &mut serde_json::Value,
        mut type_id: impl FnMut(&str) -> Result<Option<u64>>,
    ) -> Result<()> {
        use serde_json::{json, Value};
        Self::type_columns(role, value, |value| {
            if let Some(key) = value.as_str() {
                if let Some(id) = type_id(key)? {
                    *value = json!(id);
                }
            }
            Ok(())
        })?;
        match role {
            Role::Set => {
                if let Some(value) = value.as_object_mut() {
                    value.remove("key");
                }
            }
            Role::EmptyFact | Role::SubtypeFact | Role::DisjointFact => {
                let operation = match role {
                    Role::EmptyFact => "empty",
                    Role::SubtypeFact => "subtype",
                    _ => "disjoint",
                };
                let (left, right) = if role == Role::EmptyFact {
                    (key.clone(), Value::Null)
                } else {
                    (key[0].clone(), key[1].clone())
                };
                *value =
                    json!({"operation":operation,"left_id":left,"right_id":right,"result":value});
            }
            Role::Plan => {
                if let Some(id) = value["result_source"]["source_id"].as_u64() {
                    value["result_source"] = json!({"source_id":id});
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn hydrate<K: Serialize + ?Sized>(
        &self,
        role: Role,
        key: &K,
        value: &mut serde_json::Value,
    ) -> Result<()> {
        use serde_json::json;
        if !matches!(
            role,
            Role::Set
                | Role::Metric
                | Role::Declaration
                | Role::Dimension
                | Role::Plan
                | Role::EmptyFact
                | Role::SubtypeFact
                | Role::DisjointFact
        ) {
            return Ok(());
        }
        read!(self, tx, {
            let keys = tx
                .open_table(TYPE_KEYS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Self::type_columns(role, value, |value| {
                if let Some(id) = value.as_u64() {
                    let key = keys
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .ok_or_else(|| {
                            crate::CoreError::Storage(format!("missing dimension key {id}"))
                        })?;
                    *value = json!(key.value());
                }
                Ok(())
            })
        })?;
        match role {
            Role::Set => {
                if value.is_object() {
                    value["key"] = serde_json::to_value(key)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
            }
            Role::EmptyFact | Role::SubtypeFact | Role::DisjointFact => {
                if value.is_object() {
                    *value = value.get_mut("result").ok_or("missing fact result")?.take();
                }
            }
            Role::Plan => {
                if let Some(id) = value["result_source"]["source_id"].as_u64() {
                    value["result_source"] =
                        serde_json::to_value(self.source(id, &mut HashSet::new())?)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn source(&self, id: u64, active: &mut HashSet<u64>) -> Result<crate::catalog::Source> {
        if !active.insert(id) {
            return Err("cyclic stored source".into());
        }
        let record: crate::sources::Record = self
            .load(Role::Source, &id)?
            .ok_or("missing stored source")?;
        let mut source = record.data;
        source.input = record
            .input
            .map(|id| self.source(id, active).map(Box::new))
            .transpose()?;
        source.alternatives = record
            .alternatives
            .into_iter()
            .map(|id| self.source(id, active))
            .collect::<Result<_>>()?;
        source.branches = record
            .branches
            .into_iter()
            .map(|id| self.source(id, active))
            .collect::<Result<_>>()?;
        active.remove(&id);
        Ok(source)
    }
    fn keys<K: DeserializeOwned>(&self, role: Role) -> Result<Vec<K>> {
        read!(self, tx, {
            let table = tx
                .open_table(LOOKUP)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let result = table
                .range((role as u8, &[][..])..(role as u8 + 1, &[][..]))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (key, _) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    decode(key.value().1)
                })
                .collect();
            result
        })
    }
    fn count(&self, role: Role) -> Result<usize> {
        self.ensure_project()?;
        Ok(self
            .project
            .borrow()
            .as_ref()
            .unwrap()
            .role_counts
            .get(&(role as u8).to_string())
            .copied()
            .unwrap_or(0) as usize)
    }
    pub(crate) fn find_formula(&self, key: &[u8]) -> Result<Option<u64>> {
        let Some(id) = self.formula_identity(key)? else {
            return Ok(None);
        };
        let current = read!(self, tx, {
            let table = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(table
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| -> Result<bool> {
                    let current = tx.readiness(id)? == Some(State::Current);
                    let deleted = record_field::<bool>(row.value(), "deleted")?
                        .is_some_and(|(deleted, _, _)| deleted);
                    Ok(current && !deleted)
                })
                .transpose()?
                .unwrap_or(false))
        })?;
        Ok(current.then_some(id))
    }
    /// A rebuild keeps the logical formula's ID without reading its old result.
    pub(crate) fn formula_identity(&self, key: &[u8]) -> Result<Option<u64>> {
        let hash: [u8; 32] = Sha256::digest(key).into();
        let id = read!(self, tx, {
            Ok(tx
                .open_table(FORMULAS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((hash.as_slice(), key))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value()))
        })?;
        Ok(id)
    }
    pub(crate) fn bind_formula(&self, key: &[u8], id: u64) -> Result<()> {
        let hash: [u8; 32] = Sha256::digest(key).into();
        self.write(|tx| {
            let mut index = tx
                .open_table(FORMULAS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut keys = tx
                .open_table(FORMULA_KEYS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let old = keys
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value().to_vec());
            if old.as_deref() == Some(key)
                && index
                    .get((hash.as_slice(), key))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .is_some_and(|v| v.value() == id)
            {
                return Ok(());
            }
            self.changed.set(true);
            if let Some(old) = old.filter(|old| old.as_slice() != key) {
                let old_hash: [u8; 32] = Sha256::digest(&old).into();
                let owns = index
                    .get((old_hash.as_slice(), old.as_slice()))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .is_some_and(|value| value.value() == id);
                if owns {
                    index
                        .remove((old_hash.as_slice(), old.as_slice()))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
            }
            index
                .insert((hash.as_slice(), key), id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            keys.insert(id, key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })
    }
    pub(crate) fn intern<T: Codec>(&self, role: Role, value: &T) -> Result<u64> {
        let key = canonical_key(&(role, value))?;
        if let Some(id) = self.find_formula(&key)? {
            return Ok(id);
        }
        let id = match self.formula_identity(&key)? {
            Some(id) => id,
            None => self.allocate()?,
        };
        self.bind_formula(&key, id)?;
        self.save(role, &id, value)?;
        Ok(id)
    }
    pub(crate) fn stats(&self) -> serde_json::Value {
        serde_json::json!({"marked":self.marked.replace(0),"checked_without_execution":self.checked.replace(0),"object_reads":self.reads.get(),"decoded_bytes":self.decoded_bytes.get(),"record_read_bytes":self.decoded_bytes.get(),"record_write_bytes":self.row_write_bytes.get(),"object_writes":self.row_writes.get(),"cells_created":self.cell_creations.get(),"model_writes":self.model_writes.get(),"models_recomputed":self.models_recomputed.get(),"models_checked_without_execution":self.models_checked.get(),"commits":self.commits.get(),"write_transactions":self.write_transactions.get(),"durable_commit_ns":self.commit_ns.get()})
    }
    fn audit(&self) -> Result<serde_json::Value> {
        use serde_json::json;
        read!(self, tx, {
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut ids = HashSet::new();
            let mut errors = Vec::new();
            for entry in objects
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (id, data) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                ids.insert(id.value());
                let row: Record<serde_json::Value> = decode(data.value())?;
                if row.id != id.value() || row.role.kind() != row.kind {
                    errors.push(format!("object {} identity/codec mismatch", id.value()));
                }
                if has_runtime(row.role, &row.body) {
                    errors.push(format!("object {} contains a runtime handle", id.value()));
                }
            }
            let file_ids: HashSet<u64> = files
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    entry
                        .map(|(id, _)| id.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<_>>()?;
            let forward = tx
                .open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let reverse = tx
                .open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut input_ids = file_ids.clone();
            for row in tx
                .open_table(source::REGIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                input_ids.insert(
                    row.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .0
                        .value(),
                );
            }
            for row in tx
                .open_table(names::VERSIONS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                input_ids.insert(
                    row.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .0
                        .value(),
                );
            }
            let mut edges = HashSet::new();
            for entry in forward
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (dependent, dependencies) =
                    entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for dependency in dependencies {
                    let dependency = dependency
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .value();
                    edges.insert((dependent.value(), dependency));
                }
            }
            for (dependent, dependency) in &edges {
                if !ids.contains(dependent) {
                    errors.push(format!("missing dependent {dependent}"));
                }
                if !ids.contains(dependency) && !input_ids.contains(dependency) {
                    errors.push(format!("missing dependency {dependency} of {dependent}"));
                }
            }
            let mut reversed = HashSet::new();
            for entry in reverse
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (dependency, dependents) =
                    entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for dependent in dependents {
                    reversed.insert((
                        dependent
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                        dependency.value(),
                    ));
                }
            }
            if edges != reversed {
                errors.push("dependency indexes disagree".into());
            }
            let formulas = tx
                .open_table(FORMULAS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for entry in formulas
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (_, id) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if !ids.contains(&id.value()) {
                    errors.push(format!(
                        "formula index points to missing object {}",
                        id.value()
                    ));
                }
            }
            Ok(
                json!({"valid":errors.is_empty(),"errors":errors,"objects":ids.len(),"files":file_ids.len(),"dependencies":edges.len()}),
            )
        })
    }
    pub(crate) fn is_scope(&self, id: u64) -> Result<bool> {
        Ok(self.load::<_, Scope>(Role::Scope, &id)?.is_some())
    }
    fn input_files(&self) -> Result<Vec<FileRecord>> {
        read!(self, tx, {
            tx.open_table(FILE_INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (id, value) =
                        entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let input: FileInput = decode(value.value())?;
                    // Inventory readers need hashes and paths only. Load the
                    // source row separately when its active bytes changed.
                    Ok(FileRecord {
                        id: id.value(),
                        path: input.path,
                        disk_hash: input.disk_hash,
                        active_hash: input.active_hash,
                        semantic_hash: input.semantic_hash,
                        source: None,
                        locations_source: None,
                        last_good: None,
                        syntax: vec![],
                        localized: true,
                        overlay: None,
                        revision: 0,
                    })
                })
                .collect()
        })
    }
    fn scan_inputs(
        &self,
        root: &str,
        files: &[FileRecord],
        startup: Option<&crate::inputs::Snapshot>,
    ) -> Result<crate::inputs::Snapshot> {
        let library = if let Some(inputs) = self.explicit_inputs.borrow().as_ref() {
            inputs.library.clone()
        } else {
            (!root.is_empty())
                .then(|| std::env::var_os("TYPEQL_LIBRARY_ROOT"))
                .flatten()
                .map(std::path::PathBuf::from)
        };
        let artifacts = self.artifacts();
        let mut extra: Vec<_> = files
            .iter()
            .map(|file| Path::new(&file.path).to_owned())
            .collect();
        extra.extend(artifacts.iter().cloned());
        if !root.is_empty() {
            extra.extend(
                ["typeql.json", "typeql.local.json", "typeql.lock"]
                    .map(|name| Path::new(root).join(name)),
            );
        }
        let previous = self.input_snapshot.borrow();
        // Reuse unchanged digests at every boundary. Unix identity includes
        // inode and ctime as well as size/mtime, so a same-length replacement
        // with restored mtime is still read. Other platforms re-read contents.
        crate::inputs::Snapshot::scan(
            Path::new(root),
            library.as_deref(),
            &extra,
            startup.or(previous.as_ref()),
            &[],
        )
        .map_err(crate::CoreError::Storage)
    }
    pub(crate) fn environment_names(&self) -> Result<Vec<String>> {
        self.ensure_project()?;
        let mut names: std::collections::BTreeSet<String> = self
            .project
            .borrow()
            .as_ref()
            .unwrap()
            .environment
            .keys()
            .cloned()
            .collect();
        for failure in self.failures()?.values() {
            if let Some(environment) = failure.inputs["environment"].as_object() {
                names.extend(environment.keys().cloned());
            }
        }
        Ok(names.into_iter().collect())
    }
    pub(crate) fn environment_hash(&self, name: &str) -> Option<String> {
        if let Some(inputs) = self.explicit_inputs.borrow().as_ref() {
            if let Some(hash) = inputs.environment_hashes.get(name) {
                return hash.clone();
            }
            // An explicit environment is a complete client snapshot. Absence
            // must not fall back to a different client's owner process.
            return inputs
                .environment
                .get(name)
                .map(|value| format!("{:x}", Sha256::digest(value.as_bytes())));
        }
        std::env::var_os(name)
            .map(|value| format!("{:x}", Sha256::digest(value.as_encoded_bytes())))
    }
    fn current_input(&self, path: &Path) -> Result<crate::inputs::File> {
        let cached = self
            .input_snapshot
            .borrow()
            .as_ref()
            .and_then(|s| s.files.get(path))
            .filter(|f| f.unchanged(path))
            .cloned();
        if let Some(file) = cached {
            return Ok(file);
        }
        let file = crate::inputs::File::read(path)?;
        if let Some(snapshot) = self.input_snapshot.borrow_mut().as_mut() {
            snapshot.files.insert(path.to_owned(), file.clone());
        }
        Ok(file)
    }
    fn validate_inputs(&self) -> Result<()> {
        self.ensure_project()?;
        let mut file_changed = false;
        for &id in self.command_inputs.borrow().iter() {
            let input: Option<FileInput> = read!(self, tx, {
                let table = tx
                    .open_table(FILE_INPUTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|row| decode(row.value()))
                    .transpose()
            })?;
            let Some(input) = input else { continue };
            if input.overlay {
                continue;
            }
            let actual = self.current_input(Path::new(&input.path))?;
            if actual.semantic_hash.as_ref().or(actual.hash.as_ref())
                != input.semantic_hash.as_ref()
            {
                file_changed = true;
                *self.conflict_reason.borrow_mut() = Some(input.path);
            }
        }
        let mut bytes_changed = false;
        for (path, expected) in self.command_bytes.borrow().iter() {
            bytes_changed |=
                self.current_input(Path::new(path))?.hash.as_ref() != expected.as_ref();
        }
        let mut engine_changed = false;
        for path in self.artifacts() {
            let previous = self
                .input_snapshot
                .borrow()
                .as_ref()
                .and_then(|s| s.files.get(&path))
                .cloned();
            if let Some(previous) = previous {
                engine_changed |= previous.hash != self.current_input(&path)?.hash;
            }
        }
        let environment_changed = self
            .project
            .borrow()
            .as_ref()
            .unwrap()
            .environment
            .iter()
            .any(|(name, expected)| {
                self.command_environment.borrow().contains(name)
                    && self.environment_hash(name) != *expected
            });
        if file_changed || bytes_changed || environment_changed || engine_changed {
            if environment_changed {
                *self.conflict_reason.borrow_mut() = Some("observed environment changed".into());
            }
            if engine_changed {
                *self.conflict_reason.borrow_mut() = Some("SDK engine changed".into());
            }
            self.input_conflict.set(true);
        }
        Ok(())
    }
    pub(crate) fn validate_context_inputs(
        &self,
        latest: &std::collections::HashMap<String, Option<String>>,
    ) -> Result<()> {
        for path in self
            .explicit_inputs
            .borrow()
            .iter()
            .flat_map(|inputs| inputs.overlays.keys())
        {
            if !latest.contains_key(path) {
                return Err(crate::CoreError::InputConflict(format!(
                    "Context buffer closed before publication: {path}"
                )));
            }
        }
        read!(self, tx, {
            let inputs = tx
                .open_table(FILE_INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let paths = tx
                .open_table(FILE_PATHS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            // Proof pruning can make a capture current without evaluating its
            // module. Its configured inputs must still match the latest signal.
            for (path, expected) in latest {
                let Some(id) = paths
                    .get(path.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                else {
                    continue;
                };
                if let Some(row) = inputs
                    .get(id.value())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let input: FileInput = decode(row.value())?;
                    if expected != &input.semantic_hash {
                        return Err(crate::CoreError::InputConflict(format!(
                            "Context input changed before publication: {}",
                            input.path
                        )));
                    }
                }
            }
            Ok(())
        })
    }
    /// A cache hit still reads its original inputs. Register them for the
    /// command's commit guard without traversing a module's exported graph.
    fn observe_saved_inputs(&self, inputs: &[u64]) -> Result<()> {
        if self.read_only {
            return Ok(());
        }
        let mut todo = inputs.to_vec();
        while let Some(id) = todo.pop() {
            if !self.command_observed.borrow_mut().insert(id) {
                continue;
            }
            let file = read!(self, tx, {
                let files = tx
                    .open_table(FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(files
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .is_some())
            })?;
            if file {
                self.command_inputs.borrow_mut().insert(id);
                continue;
            }
            let definition = read!(self, tx, {
                #[derive(Deserialize)]
                struct Header {
                    role: Role,
                }
                let objects = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(
                    match objects
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    {
                        Some(row) if decode::<Header>(row.value())?.role == Role::Definition => {
                            Some(decode::<Record<facade::Definition>>(row.value())?.body)
                        }
                        _ => None,
                    },
                )
            })?;
            match definition {
                Some(facade::Definition::Module { inputs, .. }) => todo.extend(inputs),
                Some(facade::Definition::Registry { value, .. }) => todo.extend(
                    self.dependencies_of(id)?
                        .into_iter()
                        .filter(|v| *v != value),
                ),
                Some(facade::Definition::Environment { name, .. }) => {
                    self.command_environment.borrow_mut().insert(name);
                }
                Some(facade::Definition::FileBytes { path, hash }) => {
                    self.command_bytes.borrow_mut().entry(path).or_insert(hash);
                }
                Some(facade::Definition::Application { result, .. }) => todo.extend(
                    self.dependencies_of(id)?
                        .into_iter()
                        .filter(|v| *v != result),
                ),
                _ => todo.extend(self.dependencies_of(id)?),
            }
        }
        Ok(())
    }
    pub(crate) fn prepare(&self, root: &str, engine_hash: &str) -> Result<()> {
        self.prepare_snapshot(root, engine_hash, None)
    }
    fn prepare_snapshot(
        &self,
        root: &str,
        engine_hash: &str,
        startup: Option<crate::inputs::Snapshot>,
    ) -> Result<()> {
        self.ensure_project()?;
        let files = self.input_files()?;
        let snapshot = self.scan_inputs(root, &files, startup.as_ref())?;
        if let Some(startup) = &startup {
            if startup.root != snapshot.root
                || startup.library != snapshot.library
                || self
                    .artifacts()
                    .into_iter()
                    .any(|path| startup.hash(Path::new(&path)) != snapshot.hash(Path::new(&path)))
            {
                return Err(crate::CoreError::InputConflict(
                    "SDK changed during owner startup; restart its owner".into(),
                ));
            }
        }
        let input_tree_hash = snapshot.layout_hash.clone();
        let hard_reset = {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            project.schema_version < SCHEMA_VERSION || project.codec_hash != codec_hash()
        };
        let environment_updates = self
            .project
            .borrow()
            .as_ref()
            .unwrap()
            .environment
            .iter()
            .filter_map(|(name, old)| {
                let hash = self.environment_hash(name);
                (hash != *old).then(|| (name.clone(), hash))
            })
            .collect::<Vec<_>>();
        let incompatible = {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            if project.schema_version > SCHEMA_VERSION {
                return Err(crate::CoreError::Storage(
                    "semantic database has a newer schema".into(),
                ));
            }
            if !root.is_empty() && !project.root.is_empty() && project.root != root {
                return Err(crate::CoreError::Storage(
                    "semantic database belongs to another project".into(),
                ));
            }
            project.schema_version < SCHEMA_VERSION
                || project.codec_hash != codec_hash()
                || !project.input_tree_hash.is_empty() && project.input_tree_hash != input_tree_hash
        };
        if incompatible && std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            let environment: Vec<_> = project
                .environment
                .iter()
                .filter(|(name, expected)| self.environment_hash(name) != **expected)
                .map(|(name, _)| name.as_str())
                .collect();
            eprintln!("typeql-storage: reset schema={} codec={} layout={} engine={} environment={environment:?}",
                project.schema_version != SCHEMA_VERSION, project.codec_hash != codec_hash(),
                project.input_tree_hash != input_tree_hash,
                !engine_hash.is_empty() && !project.engine_hash.is_empty() && project.engine_hash != engine_hash);
        }
        #[derive(Deserialize)]
        struct Input {
            path: String,
            source: Option<String>,
        }
        let inputs = if let Some(explicit) = self.explicit_inputs.borrow().as_ref() {
            explicit.overlays.clone()
        } else {
            let input_manifest = match std::env::var_os("TYPEQL_STORE_INPUTS_FILE") {
                Some(path) => std::fs::read_to_string(&path).map_err(|e| {
                    format!("storage input manifest {}: {e}", Path::new(&path).display())
                })?,
                None => std::env::var("TYPEQL_STORE_INPUTS").unwrap_or_else(|_| "[]".into()),
            };
            let inputs: Vec<Input> = serde_json::from_str(&input_manifest)
                .map_err(|e| crate::CoreError::Storage(format!("storage input manifest: {e}")))?;
            let inputs: std::collections::HashMap<String, Option<String>> = inputs
                .into_iter()
                .map(|input| {
                    let path = std::path::absolute(&input.path)
                        .unwrap_or_else(|_| Path::new(&input.path).to_owned())
                        .to_string_lossy()
                        .into_owned();
                    (path, input.source)
                })
                .collect();
            inputs
        };
        // A new Lua owner has no unsaved buffers. Validate every recorded input
        // before it can read a ready object; v1 rebuilds the whole model.
        let new_paths: Vec<_> = inputs
            .iter()
            .filter(|(path, source)| source.is_some() && snapshot.hash(Path::new(path)).is_none())
            .map(|(path, _)| path)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let overlay_layout = if new_paths.is_empty() {
            String::new()
        } else {
            format!("{:x}", Sha256::digest(encode(&new_paths)?))
        };
        let overlay_layout_changed =
            self.project.borrow().as_ref().unwrap().overlay_layout_hash != overlay_layout;
        let module_name = |path: &str| {
            let relative = Path::new(path).strip_prefix(&root).ok()?.to_str()?;
            let relative = relative
                .strip_prefix("lua/")
                .unwrap_or(relative)
                .strip_suffix(".lua")?;
            Some(
                relative
                    .strip_suffix("/init")
                    .unwrap_or(relative)
                    .to_owned(),
            )
        };
        let introduced: HashSet<_> = if overlay_layout_changed {
            new_paths
                .iter()
                .filter_map(|path| module_name(path))
                .collect()
        } else {
            HashSet::new()
        };
        let mut changed = incompatible;
        let mut changed_files = Vec::new();
        let mut file_updates = Vec::new();
        let mut current = Vec::new();
        for header in files {
            // A new overlay can shadow another candidate for the same module.
            // Unrelated new consumers do not invalidate the saved registry.
            if module_name(&header.path).is_some_and(|name| introduced.contains(&name)) {
                changed_files.push(header.id);
            }
            let hash = snapshot.hash(Path::new(&header.path)).map(str::to_owned);
            let overlay = inputs
                .get(&header.path)
                .cloned()
                .flatten()
                .filter(|text| Some(format!("{:x}", Sha256::digest(text.as_bytes()))) != hash);
            let active_hash = overlay
                .as_ref()
                .map(|text| format!("{:x}", Sha256::digest(text.as_bytes())))
                .or_else(|| hash.clone());
            if inputs.contains_key(&header.path)
                && std::env::var_os("TYPEQL_STORAGE_TRACE").is_some()
            {
                eprintln!(
                    "typeql-overlay-input: {} {:?} -> {:?}",
                    header.path, header.active_hash, active_hash
                );
            }
            if active_hash == header.active_hash && hash == header.disk_hash {
                current.push(header);
                continue;
            }
            let mut file = self
                .source_record(&header.path)?
                .ok_or("missing changed source row")?;
            let before = file.clone();
            let source = if Path::new(&file.path)
                .extension()
                .is_some_and(|e| e == "lua")
            {
                overlay.clone().or_else(|| {
                    if file.active_hash == active_hash {
                        file.source.clone()
                    } else {
                        std::fs::read_to_string(&file.path).ok()
                    }
                })
            } else {
                None
            };
            let semantic_hash = if active_hash == file.active_hash {
                file.semantic_hash.clone()
            } else {
                source
                    .as_deref()
                    .map(typeql_protocol::lua::fingerprint)
                    .or_else(|| active_hash.clone())
            };
            if file.semantic_hash != semantic_hash {
                let path = Path::new(&file.path);
                let descriptor = matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("typeql.json" | "typeql.local.json" | "typeql.lock")
                );
                let sdk_source = snapshot
                    .library
                    .as_ref()
                    .is_some_and(|library| path.starts_with(library.join("lua/typeql")));
                let artifact = self
                    .artifacts()
                    .into_iter()
                    .any(|file| Path::new(&file) == path);
                if !descriptor && !sdk_source && !artifact {
                    changed_files.extend(self.source_changes(&file, source.as_deref(), true)?);
                } else if !artifact {
                    changed = true;
                }
                file.locations_source = source.clone();
            }
            file.disk_hash = hash;
            file.active_hash = active_hash;
            file.semantic_hash = semantic_hash;
            if let Some(text) = source.as_deref() {
                let recovery = typeql_protocol::lua::recover(
                    file.last_good.as_deref().or(file.source.as_deref()),
                    text,
                );
                file.last_good = recovery.runtime_source.or(file.last_good);
                file.syntax = recovery.errors;
                if !file.syntax.is_empty() {
                    file.locations_source = file.last_good.clone();
                }
                file.localized = recovery.localized;
            }
            file.source = source;
            file.overlay = overlay;
            if file != before
                || header.active_hash != file.active_hash
                || header.disk_hash != file.disk_hash
            {
                file_updates.push(file.clone());
            }
            current.push(file);
        }
        let sdk_semantics_hash = sdk_input_hash(&snapshot);
        *self.input_snapshot.borrow_mut() = Some(snapshot);
        if !changed {
            let affected = if changed_files.is_empty() {
                0
            } else {
                self.invalidate(&changed_files)?
            };
            if !file_updates.is_empty() {
                self.write(|tx| {
                    let mut table = tx
                        .open_table(FILES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    for file in &file_updates {
                        tx.open_table(FILE_INPUTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .insert(file.id, encode(&FileInput::from(file))?.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        table
                            .insert(file.id, encode(file)?.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    }
                    Ok(())
                })?;
                self.changed.set(true);
            }
            if !changed_files.is_empty() {
                self.project.borrow_mut().as_mut().unwrap().model_revision += 1;
                self.project
                    .borrow_mut()
                    .as_mut()
                    .unwrap()
                    .semantic_revision += 1;
                self.changed.set(true);
            }
            if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                eprintln!(
                    "typeql-storage: invalidated_files={} invalidated_objects={affected}",
                    changed_files.len()
                );
            }
        }
        // An unobserved editor buffer is not a dependency of the saved model.
        // Existing dependencies above are checked against their active overlay;
        // new files are recorded if the command actually reads them.
        if changed {
            self.write(|tx| {
                tx.delete_table(checks::CHECKS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(())
            })?;
            self.occurrences.borrow_mut().clear();
            self.bound_scopes.borrow_mut().clear();
            if hard_reset {
                self.write(|tx| {
                    macro_rules! normal {
                        ($table:path, $effect:ident, retain) => {};
                        ($table:path, $effect:ident, reset) => {
                            tx.delete_table($table)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                            tx.open_table($table)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        };
                    }
                    macro_rules! multi {
                        ($table:path, $effect:ident, $reset:ident) => {
                            tx.delete_multimap_table($table)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                            tx.open_multimap_table($table)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        };
                    }
                    tables!(normal, multi);
                    let mut table = tx
                        .open_table(FILES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    for file in &file_updates {
                        tx.open_table(FILE_INPUTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .insert(file.id, encode(&FileInput::from(file))?.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        table
                            .insert(file.id, encode(file)?.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    }
                    Ok(())
                })?;
            } else {
                let ids = read!(self, tx, {
                    tx.open_table(OBJECTS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .iter()
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .map(|row| {
                            row.map(|(id, _)| id.value())
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))
                        })
                        .collect::<Result<Vec<_>>>()
                })?;
                self.invalidate(&ids)?;
                self.write(|tx| {
                    let mut table = tx
                        .open_table(FILES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    for file in &file_updates {
                        tx.open_table(FILE_INPUTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .insert(file.id, encode(&FileInput::from(file))?.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        table
                            .insert(file.id, encode(file)?.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    }
                    Ok(())
                })?;
            }
            let mut project = self.project.borrow_mut();
            let project = project.as_mut().unwrap();
            project.model_revision += 1;
            project.semantic_revision += 1;
            if hard_reset {
                project.role_counts.clear();
            }
            project.environment.clear();
        }
        {
            let mut project = self.project.borrow_mut();
            let project = project.as_mut().unwrap();
            if changed
                || overlay_layout_changed
                || project.schema_version != SCHEMA_VERSION
                || project.codec_hash != codec_hash()
                || project.input_tree_hash != input_tree_hash
                || !root.is_empty() && project.root != root
                || !engine_hash.is_empty() && project.engine_hash != engine_hash
            {
                self.changed.set(true);
            }
            project.schema_version = SCHEMA_VERSION;
            project.codec_hash = codec_hash();
            project.input_tree_hash = input_tree_hash;
            project.sdk_semantics_hash = sdk_semantics_hash;
            project.overlay_layout_hash = overlay_layout;
            if !root.is_empty() {
                project.root = root.into();
            }
            if !engine_hash.is_empty() {
                project.engine_hash = engine_hash.into();
            }
        }
        for (name, hash) in environment_updates {
            let id = self.selected_id(Role::Definition, &format!("environment:{name}"))?;
            self.invalidate(&[id])?;
            self.save(
                Role::Definition,
                &id,
                &facade::Definition::Environment {
                    name: name.clone(),
                    hash: hash.clone(),
                },
            )?;
            self.project
                .borrow_mut()
                .as_mut()
                .unwrap()
                .environment
                .insert(name, hash);
        }
        // A Lua file read as data is byte-sensitive even when its comments do
        // not affect execution as a module. These are separate input leaves.
        for file in &current {
            if let Some(id) = self.find_selected_id(
                Role::Definition,
                &format!("bytes:{}:{}", file.path.len(), file.path),
            )? {
                let same = matches!(self.load::<_,facade::Definition>(Role::Definition,&id)?,Some(facade::Definition::FileBytes{hash,..}) if hash==file.disk_hash);
                if !same {
                    self.save(
                        Role::Definition,
                        &id,
                        &facade::Definition::FileBytes {
                            path: file.path.clone(),
                            hash: file.disk_hash.clone(),
                        },
                    )?;
                }
            }
        }
        self.remove_absent_definitions(&current)?;
        // Descriptor changes affect module resolution even when Lua text did
        // not change. Missing optional descriptors are tracked as absent inputs.
        if !root.is_empty() {
            for name in ["typeql.json", "typeql.local.json", "typeql.lock"] {
                self.file(&Path::new(root).join(name).to_string_lossy(), None)?;
            }
        }
        // Input preparation publishes invalidation. The writer's requested
        // units check proofs after their changed module inputs are rebuilt.
        Ok(())
    }
    fn observe_file(&self, id: u64) {
        for group in self
            .input_group
            .borrow_mut()
            .iter_mut()
            .skip(self.input_isolation.borrow().last().copied().unwrap_or(0))
        {
            group.insert(id);
        }
        self.command_inputs.borrow_mut().insert(id);
    }
    fn file(&self, path: &str, overlay: Option<Option<String>>) -> Result<u64> {
        let path = std::path::absolute(path)
            .unwrap_or_else(|_| Path::new(path).to_owned())
            .to_string_lossy()
            .into_owned();
        if overlay.is_none() {
            let cached = self.file_cache.borrow().get(&path).copied();
            let unchanged = self
                .input_snapshot
                .borrow()
                .as_ref()
                .and_then(|snapshot| snapshot.files.get(Path::new(&path)))
                .is_some_and(|file| file.unchanged(Path::new(&path)));
            if let Some(id) = cached.filter(|_| unchanged) {
                self.observe_file(id);
                return Ok(id);
            }
        }
        let existing = read!(self, tx, {
            Ok(tx
                .open_table(FILE_PATHS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(path.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value()))
        })?;
        let id = match existing {
            Some(id) => id,
            None => self.allocate()?,
        };
        self.observe_file(id);
        let old: Option<FileRecord> = read!(self, tx, {
            let table = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let value = table
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| decode(v.value()))
                .transpose();
            value
        })?;
        let cached = self
            .input_snapshot
            .borrow()
            .as_ref()
            .and_then(|snapshot| snapshot.files.get(Path::new(&path)))
            .filter(|file| file.unchanged(Path::new(&path)))
            .cloned();
        let input = match cached {
            Some(input) => input,
            None => crate::inputs::File::read(Path::new(&path))?,
        };
        let disk_hash = input.hash.clone();
        if let Some(snapshot) = self.input_snapshot.borrow_mut().as_mut() {
            snapshot.files.insert(Path::new(&path).to_owned(), input);
        }
        let overlay = overlay.unwrap_or_else(|| old.as_ref().and_then(|file| file.overlay.clone()));
        let overlay = overlay
            .filter(|text| Some(format!("{:x}", Sha256::digest(text.as_bytes()))) != disk_hash);
        let active_hash = overlay
            .as_ref()
            .map(|text| format!("{:x}", Sha256::digest(text.as_bytes())))
            .or_else(|| disk_hash.clone());
        if old.as_ref().is_some_and(|file| {
            file.disk_hash == disk_hash
                && file.active_hash == active_hash
                && file.overlay == overlay
        }) {
            self.ensure_project()?;
            self.file_cache.borrow_mut().insert(path, id);
            return Ok(id);
        }
        let source = if Path::new(&path).extension().is_some_and(|e| e == "lua") {
            overlay.clone().or_else(|| {
                if old
                    .as_ref()
                    .is_some_and(|file| file.active_hash == active_hash)
                {
                    old.as_ref().and_then(|file| file.source.clone())
                } else {
                    std::fs::read_to_string(&path).ok()
                }
            })
        } else {
            None
        };
        let semantic_hash =
            if let Some(file) = old.as_ref().filter(|file| file.active_hash == active_hash) {
                file.semantic_hash.clone()
            } else {
                source
                    .as_deref()
                    .map(typeql_protocol::lua::fingerprint)
                    .or_else(|| active_hash.clone())
            };
        let changed = old
            .as_ref()
            .is_some_and(|file| file.semantic_hash != semantic_hash);
        self.ensure_project()?;
        if changed {
            self.input_conflict.set(true);
            *self.conflict_reason.borrow_mut() = Some(path.clone());
            return Err(crate::CoreError::InputConflict(format!(
                "source changed during a semantic command; restart its owner ({path})"
            )));
        }
        let revision = old.as_ref().map_or_else(
            || self.project.borrow().as_ref().unwrap().model_revision,
            |file| file.revision,
        );
        let (runtime_source, syntax, localized) = source
            .as_deref()
            .map(|source| {
                let recovered = typeql_protocol::lua::recover(
                    old.as_ref().and_then(|file| file.last_good.as_deref()),
                    source,
                );
                (
                    recovered.runtime_source,
                    recovered.errors,
                    recovered.localized,
                )
            })
            .unwrap_or((None, Vec::new(), true));
        let file = FileRecord {
            id,
            path: path.clone(),
            disk_hash,
            active_hash,
            semantic_hash,
            locations_source: old
                .as_ref()
                .and_then(|file| file.locations_source.clone())
                .or_else(|| source.clone()),
            last_good: runtime_source.or_else(|| old.as_ref().and_then(|f| f.last_good.clone())),
            syntax,
            localized,
            source,
            overlay,
            revision,
        };
        if old.as_ref() == Some(&file) {
            self.file_cache.borrow_mut().insert(path, id);
            return Ok(id);
        }
        self.changed.set(true);
        self.write(|tx| {
            tx.open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, encode(&file)?.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(FILE_INPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, encode(&FileInput::from(&file))?.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(FILE_PATHS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(path.as_str(), id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        self.file_cache.borrow_mut().insert(path, id);
        Ok(id)
    }
    pub(crate) fn find_selected_id(&self, role: Role, selector: &str) -> Result<Option<u64>> {
        read!(self, tx, {
            let table = tx
                .open_table(SELECTORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let id = table
                .get((role as u8, selector))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value());
            Ok(id)
        })
    }
    pub(crate) fn type_object_id(&self, key: &str) -> Result<Option<u64>> {
        self.lookup(Role::Set, key)
    }
    pub(crate) fn selected_id(&self, role: Role, selector: &str) -> Result<u64> {
        if let Some(id) = read!(self, tx, {
            Ok(tx
                .open_table(SELECTORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((role as u8, selector))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value()))
        })? {
            return Ok(id);
        }
        let id = self.allocate()?;
        self.write(|tx| {
            tx.open_table(SELECTORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert((role as u8, selector), id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        Ok(id)
    }
    pub(crate) fn evaluate(&self, request: &serde_json::Value) -> Result<serde_json::Value> {
        use serde_json::{json, Value};
        let number = |name: &str| {
            request[name]
                .as_u64()
                .ok_or_else(|| crate::CoreError::Storage(format!("missing storage {name}")))
        };
        match request["method"].as_str().unwrap_or("") {
            "constructor_get" | "constructor_put" | "constructor_cancel" => calls::evaluate(self, request),
            "module_get" | "module_put" | "module_work" => modules::evaluate(self, request),
            "definitions_seal" => {
                let ids = request["ids"]
                    .as_array()
                    .ok_or("missing definition publication")?
                    .iter()
                    .map(|id| id.as_u64().ok_or("invalid definition ID"))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                self.seal_definitions(&ids)?;
                Ok(json!(true))
            }
            "observe_effect" => {
                let event = request["event"].as_str().ok_or("missing IO observation")?;
                let volatile = match event {
                    "io.lines" | "dofile" => !request["path"].is_string(),
                    "os.execute" | "io.popen" | "native.run_process" | "module.opaque" => true,
                    _ => return Err(format!("unknown IO observation {event}").into()),
                };
                if volatile {
                    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                        eprintln!("typeql-storage: volatile input {event}");
                    }
                    self.volatile_input.set(true);
                }
                Ok(json!(true))
            }
            "reuse_allowed" => Ok(json!(!self.volatile_input.get())),
            "check_dirty" => {
                if let Some(roots) = request["roots"].as_array() {
                    let roots = roots
                        .iter()
                        .map(|id| id.as_u64().ok_or("invalid proof root".into()))
                        .collect::<Result<Vec<_>>>()?;
                    self.check_roots(&roots)?;
                } else {
                    self.check_dirty()?;
                }
                Ok(json!(true))
            }
            "runtime_source" => {
                self.loaded_sources.borrow_mut().insert(
                    request["path"]
                        .as_str()
                        .ok_or("missing source path")?
                        .into(),
                    request["source"]
                        .as_str()
                        .ok_or("missing runtime source")?
                        .into(),
                );
                self.position_cache.borrow_mut().clear();
                Ok(json!(true))
            }
            "syntax_state" => {
                self.syntax_state(request["path"].as_str().ok_or("missing source path")?)
            }
            "syntax_mark" => {
                self.mark_syntax(request["path"].as_str().ok_or("missing source path")?)?;
                Ok(json!(true))
            }
            "stale_work" => self.stale_work(),
            "work_errors" => self.work_errors(),
            "work_error" => {
                self.work_error_inputs(
                    number("id")?,
                    request["message"]
                        .as_str()
                        .ok_or("Missing calculation error")?,
                    request["inputs"].clone(),
                )?;
                Ok(json!(true))
            }
            "input_versions" => Ok(json!(self
                .input_files()?
                .into_iter()
                .map(|file| (file.path, file.active_hash))
                .collect::<std::collections::BTreeMap<_, _>>())),
            "input_group_outputs" => Ok(json!(self
                .group_outputs
                .borrow()
                .last()
                .map(|ids| ids.iter().copied().collect::<Vec<_>>())
                .unwrap_or_default())),
            "input_group_peek" => Ok(json!(self
                .input_group
                .borrow()
                .last()
                .map(|s| s.iter().copied().collect::<Vec<_>>())
                .unwrap_or_default())),
            "input_group_begin" => {
                if request["isolated"] == true {
                    self.input_isolation
                        .borrow_mut()
                        .push(self.input_group.borrow().len());
                }
                self.input_group.borrow_mut().push(HashSet::new());
                self.group_outputs.borrow_mut().push(HashSet::new());
                Ok(json!(true))
            }
            "input_group_merge" => {
                let inputs = request["inputs"]
                    .as_array()
                    .ok_or("missing module inputs")?
                    .iter()
                    .map(|id| id.as_u64().ok_or("invalid module input"))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                self.observe_saved_inputs(&inputs)?;
                for group in self
                    .input_group
                    .borrow_mut()
                    .iter_mut()
                    .skip(self.input_isolation.borrow().last().copied().unwrap_or(0))
                {
                    group.extend(inputs.iter().copied());
                }
                Ok(json!(true))
            }
            "input_group_end" => {
                let isolated_end = self.input_isolation.borrow().last().copied()
                    == self.input_group.borrow().len().checked_sub(1);
                if self.input_isolation.borrow().last().copied()
                    == self.input_group.borrow().len().checked_sub(1)
                {
                    self.input_isolation.borrow_mut().pop();
                }
                let mut files = self
                    .input_group
                    .borrow_mut()
                    .pop()
                    .unwrap_or_default()
                    .into_iter()
                    .collect::<Vec<_>>();
                files.sort_unstable();
                let outputs = self.group_outputs.borrow_mut().pop().unwrap_or_default();
                if isolated_end || self.input_group.borrow().is_empty() {
                    self.finish_scope_inputs(&outputs, &files)?;
                }
                Ok(json!(files))
            }
            "environment" => {
                self.ensure_project()?;
                let name = request["name"]
                    .as_str()
                    .ok_or("missing environment input name")?;
                let hash = if request.get("hash").is_some() {
                    let hash = request["hash"].as_str().map(str::to_owned);
                    if hash
                        .as_ref()
                        .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        return Err("Invalid environment digest".into());
                    }
                    if let Some(inputs) = self.explicit_inputs.borrow_mut().as_mut() {
                        inputs.environment_hashes.insert(name.into(), hash.clone());
                    }
                    hash
                } else {
                    self.environment_hash(name)
                };
                {
                    let mut project = self.project.borrow_mut();
                    let project = project.as_mut().unwrap();
                    if project
                        .environment
                        .get(name)
                        .is_some_and(|old| *old != hash)
                    {
                        self.input_conflict.set(true);
                        return Err(crate::CoreError::InputConflict(
                            "environment changed during semantic command".into(),
                        ));
                    }
                    if !project.environment.contains_key(name) {
                        project.environment.insert(name.into(), hash.clone());
                        self.changed.set(true);
                    }
                }
                self.command_environment.borrow_mut().insert(name.into());
                let id = self.selected_id(Role::Definition, &format!("environment:{name}"))?;
                if self
                    .load::<_, facade::Definition>(Role::Definition, &id)?
                    .is_none()
                {
                    self.save(
                        Role::Definition,
                        &id,
                        &facade::Definition::Environment {
                            name: name.into(),
                            hash,
                        },
                    )?;
                }
                for group in self
                    .input_group
                    .borrow_mut()
                    .iter_mut()
                    .skip(self.input_isolation.borrow().last().copied().unwrap_or(0))
                {
                    group.insert(id);
                }
                Ok(json!(true))
            }

            "module_version" => Ok(json!(
                self.saved_checks(request["id"].as_u64().ok_or("missing module ID")?)?
            )),
            "definition_observe" => {
                let id = request["id"].as_u64().ok_or("missing model ID")?;
                for group in self
                    .input_group
                    .borrow_mut()
                    .iter_mut()
                    .skip(self.input_isolation.borrow().last().copied().unwrap_or(0))
                {
                    group.insert(id);
                }
                Ok(json!(true))
            }
            "definition_addresses"
            | "definition_catalog"
            | "definition_visible"
            | "declarations_get"
            | "lexical_map_put"
            | "lexical_put"
            | "lexical_get"
            | "definition_put"
            | "definitions_put"
            | "definition_get"
            | "definition_location"
            | "registry_put"
            | "context_compute"
            | "registry_get"
            | "registry_functions"
            | "registry_inputs"
            | "registry_forget"
            | "application_get"
            | "application_put" => facade::evaluate(self, request),
            "identity" => {
                let mut parts = request["parts"].clone();
                self.position_definition(&mut parts, true)?;
                Ok(json!(self.identity(
                    request["kind"].as_str().ok_or("missing identity kind")?,
                    &parts,
                    request["distinct"] != false
                )?))
            }
            "source_symbol" => Ok(json!(self.source_symbol(
                request["owner"]
                    .as_u64()
                    .ok_or("missing source symbol owner")?,
                request["proposed"]
                    .as_str()
                    .ok_or("missing proposed source symbol")?
            )?)),
            "audit" => self.audit(),
            "model_generation" => Ok(json!(self.model_generation())),
            "stats" => Ok(self.stats()),
            "meta" => {
                self.ensure_project()?;
                serde_json::to_value(self.project.borrow().as_ref().unwrap())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))
            }
            "file_bytes" => {
                let path = request["path"].as_str().ok_or("missing byte input path")?;
                let groups = self.input_group.replace(Vec::new());
                let isolation = self.input_isolation.replace(Vec::new());
                let observed = self.file(path, None);
                *self.input_group.borrow_mut() = groups;
                *self.input_isolation.borrow_mut() = isolation;
                observed?;
                let file = self
                    .source_record(path)?
                    .ok_or("missing observed byte input")?;
                self.command_bytes
                    .borrow_mut()
                    .entry(file.path.clone())
                    .or_insert(file.disk_hash.clone());
                let id = self.selected_id(
                    Role::Definition,
                    &format!("bytes:{}:{}", file.path.len(), file.path),
                )?;
                let same = matches!(self.load::<_,facade::Definition>(Role::Definition,&id)?,Some(facade::Definition::FileBytes{hash,..}) if hash==file.disk_hash);
                if !same {
                    self.save(
                        Role::Definition,
                        &id,
                        &facade::Definition::FileBytes {
                            path: file.path,
                            hash: file.disk_hash,
                        },
                    )?;
                }
                for group in self
                    .input_group
                    .borrow_mut()
                    .iter_mut()
                    .skip(self.input_isolation.borrow().last().copied().unwrap_or(0))
                {
                    group.insert(id);
                }
                Ok(json!(id))
            }
            "file" => {
                let overlay = if request.get("overlay").is_some() {
                    Some(request["overlay"].as_str().map(str::to_owned))
                } else {
                    None
                };
                let path = request["path"].as_str().ok_or("missing file path")?;
                let id = self.file(path, overlay)?;
                if let Some(source) = request["loaded_source"].as_str() {
                    let file = self.source_record(path)?.ok_or("missing module source")?;
                    if self
                        .loaded_sources
                        .borrow()
                        .get(&file.path)
                        .is_some_and(|previous| previous == source)
                    {
                        return Ok(json!(id));
                    }
                    let hash = if file.path.ends_with(".lua") {
                        if file.source.as_deref() == Some(source) {
                            file.semantic_hash
                                .clone()
                                .ok_or("missing Lua semantic fingerprint")?
                        } else {
                            typeql_protocol::lua::fingerprint(source)
                        }
                    } else {
                        format!("{:x}", Sha256::digest(source.as_bytes()))
                    };
                    if file.semantic_hash.as_deref() != Some(hash.as_str()) {
                        return Err(crate::CoreError::InputConflict(
                            "module source changed while it was being loaded".into(),
                        ));
                    }
                    self.loaded_sources
                        .borrow_mut()
                        .insert(file.path, source.into());
                    self.position_cache.borrow_mut().clear();
                }
                Ok(json!(id))
            }
            "scope" => {
                let id = match request["id"].as_u64() {
                    Some(id) => id,
                    None => self.identity(
                        "scope",
                        &(request["parent_id"].clone(), request["selector"].clone()),
                        false,
                    )?,
                };
                let old: Option<Scope> = self.load(Role::Scope, &id)?;
                let owner_file_id = request["path"]
                    .as_str()
                    .map(|path| self.file(path, None))
                    .transpose()?
                    .or_else(|| old.as_ref().and_then(|scope| scope.owner_file_id));
                if self.bound_scopes.borrow_mut().insert(id) {
                    self.write(|tx| {
                        let mut names = tx
                            .open_multimap_table(NAMES)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        let keys: Vec<_> = names
                            .range((id, "")..(id + 1, ""))
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .map(|entry| {
                                entry
                                    .map(|(key, _)| (key.value().0, key.value().1.to_owned()))
                                    .map_err(|e| crate::CoreError::Storage(e.to_string()))
                            })
                            .collect::<Result<_>>()?;
                        let mut objects = tx
                            .open_table(OBJECTS)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        for (scope, name) in keys {
                            let ids: Vec<_> = names
                                .remove_all((scope, name.as_str()))
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                .map(|id| {
                                    id.map(|v| v.value())
                                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                                })
                                .collect::<Result<_>>()?;
                            if !ids.is_empty() {
                                self.changed.set(true);
                            }
                            for id in ids {
                                let bytes = objects
                                    .get(id)
                                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                    .map(|v| v.value().to_vec());
                                if let Some(bytes) = bytes {
                                    let mut record: Record<Value> = decode(&bytes)?;
                                    tx.set_readiness(id, State::Stale)?;
                                    record.deleted = true;
                                    objects
                                        .insert(id, encode(&record)?.as_slice())
                                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                                }
                            }
                        }
                        Ok(())
                    })?;
                }
                let scope = Scope {
                    selector: request["selector"].as_str().unwrap_or("project").into(),
                    parent_id: request["parent_id"].as_u64(),
                    owner_file_id,
                    imports: serde_json::from_value(
                        request.get("imports").cloned().unwrap_or_else(|| json!([])),
                    )
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
                };
                self.save(Role::Scope, &id, &scope)?;
                Ok(json!(id))
            }
            "bind" => {
                let scope_id = number("scope_id")?;
                let name = request["name"].as_str().ok_or("missing binding name")?;
                let file_id = request["path"]
                    .as_str()
                    .map(|path| self.file(path, None))
                    .transpose()?;
                let target_id = if request["function"] == true && request["target_id"].is_null() {
                    let selector = format!("{scope_id}:{name}");
                    let id = self.selected_id(Role::Function, &selector)?;
                    let function = Function {
                        file_id: request["function_path"]
                            .as_str()
                            .map(|path| self.file(path, None))
                            .transpose()?
                            .or(file_id),
                        selector: request["selector"].as_str().unwrap_or(name).into(),
                        scope_id,
                        parameters: serde_json::from_value(
                            request
                                .get("parameters")
                                .cloned()
                                .unwrap_or_else(|| json!([])),
                        )
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
                        returns_id: None,
                        vararg: request["vararg"].as_bool().unwrap_or(false),
                        start_line: request["start_line"].as_u64(),
                        end_line: request["end_line"].as_u64(),
                    };
                    self.save(Role::Function, &id, &function)?;
                    id
                } else {
                    number("target_id")?
                };
                let id = self.identity("binding", &(scope_id, name, target_id, file_id), false)?;
                let binding = Binding {
                    scope_id,
                    name: name.into(),
                    target_id,
                    file_id,
                    start_byte: request["start_byte"].as_u64(),
                    end_byte: request["end_byte"].as_u64(),
                    line: request["line"].as_u64(),
                    doc: request["doc"].as_str().map(str::to_owned),
                };
                self.save(Role::Binding, &id, &binding)?;
                self.write(|tx| {
                    tx.open_multimap_table(NAMES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .insert((scope_id, name), id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok(())
                })?;
                self.refresh_name_input(scope_id, name)?;
                Ok(json!(id))
            }
            "name" => {
                let rows = self.names(
                    number("scope_id")?,
                    request["name"].as_str().ok_or("missing binding name")?,
                )?;
                Ok(Value::Array(
                    rows.into_iter()
                        .map(|(id, b)| json!({"id":id,"binding":b}))
                        .collect(),
                ))
            }
            _ => Err("unknown object storage operation".into()),
        }
    }
    fn names(&self, scope: u64, name: &str) -> Result<Vec<(u64, Binding)>> {
        let input = self.name_input(scope, name)?;
        self.observe_saved_inputs(&[input])?;
        let ids: Vec<u64> = read!(self, tx, {
            tx.open_multimap_table(NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((scope, name))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|id| {
                    id.map(|id| id.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect()
        })?;
        ids.into_iter()
            .map(|id| {
                if self.invalidated(id)? && !self.check_current(id)? {
                    return Err(crate::error::CoreError::InputConflict(
                        "Name binding is stale".into(),
                    ));
                }
                Ok((
                    id,
                    self.load(Role::Binding, &id)?
                        .ok_or("missing name binding")?,
                ))
            })
            .collect()
    }
}

/// Typed access to rows in objects. Reads return owned records directly from
/// redb; only uncommitted writes and temporary calculation results live here.
pub(crate) struct ObjectMap<K: Eq + Hash, V> {
    store: Rc<Store>,
    role: Role,
    pending: std::collections::HashMap<K, V>,
    decoded: RefCell<std::collections::HashMap<K, V>>,
    decoded_epoch: std::cell::Cell<u64>,
    dirty: HashSet<K>,
    ephemeral: HashSet<K>,
    transient_ids: std::collections::HashMap<K, u64>,
}

pub(crate) struct IdIndex<K: Eq + Hash> {
    store: Rc<Store>,
    role: Role,
    marker: std::marker::PhantomData<K>,
}
impl<K: Eq + Hash + Clone + Serialize + DeserializeOwned> IdIndex<K> {
    pub(crate) fn new(store: Rc<Store>, role: Role) -> Self {
        Self {
            store,
            role,
            marker: std::marker::PhantomData,
        }
    }
    pub(crate) fn get<Q>(&self, key: &Q) -> Result<Option<u64>>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + Serialize + ?Sized,
    {
        self.store.lookup(self.role, key)
    }
    pub(crate) fn get_or_allocate(&mut self, key: K) -> Result<u64> {
        if let Some(id) = self.get(&key)? {
            return Ok(id);
        }
        let id = self.store.allocate()?;
        self.store.bind(self.role, &key, id)?;
        Ok(id)
    }
    pub(crate) fn clear_decoded(&mut self) {}
}
impl<K, V> ObjectMap<K, V>
where
    K: Eq + Hash + Clone + Serialize + DeserializeOwned,
    V: Clone + Codec,
{
    pub(crate) fn new(store: Rc<Store>, role: Role) -> Self {
        Self {
            store,
            role,
            pending: Default::default(),
            decoded: Default::default(),
            decoded_epoch: Default::default(),
            dirty: HashSet::new(),
            ephemeral: HashSet::new(),
            transient_ids: Default::default(),
        }
    }
    pub(crate) fn get<Q>(&self, key: &Q) -> Result<Option<V>>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + Serialize + ToOwned<Owned = K> + ?Sized,
    {
        if let Some(value) = self.pending.get(key) {
            return Ok(Some(value.clone()));
        }
        if self.decoded_epoch.get() != self.store.cache_epoch.get() {
            self.decoded.borrow_mut().clear();
            self.decoded_epoch.set(self.store.cache_epoch.get());
        }
        if let Some(value) = self.decoded.borrow().get(key) {
            return Ok(Some(value.clone()));
        }
        let value: Option<V> = self.store.load(self.role, key)?;
        if let Some(value) = &value {
            let mut decoded = self.decoded.borrow_mut();
            if decoded.len() >= 2048 {
                decoded.clear();
            }
            decoded.insert(key.to_owned(), value.clone());
        }
        Ok(value)
    }
    pub(crate) fn contains_key<Q>(&self, key: &Q) -> Result<bool>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + Serialize + ToOwned<Owned = K> + ?Sized,
    {
        if self.pending.contains_key(key) {
            return Ok(true);
        }
        match self.store.lookup(self.role, key)? {
            Some(id) => Ok(!self.store.invalidated(id)?),
            None => Ok(false),
        }
    }
    pub(crate) fn get_mut<Q>(&mut self, key: &Q) -> Result<Option<&mut V>>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + Serialize + ToOwned<Owned = K> + ?Sized,
    {
        if !self.pending.contains_key(key) {
            let Some(value) = self.get(key)? else {
                return Ok(None);
            };
            self.pending.insert(key.to_owned(), value);
        }
        self.dirty.insert(key.to_owned());
        Ok(self.pending.get_mut(key))
    }
    pub(crate) fn insert(&mut self, key: K, value: V) -> Result<()> {
        if self.role.owns_id() || self.role == Role::Set {
            let id = self.store.reserve(self.role, &key)?;
            self.transient_ids.insert(key.clone(), id);
        }
        self.dirty.insert(key.clone());
        self.pending.insert(key, value);
        Ok(())
    }
    pub(crate) fn insert_ephemeral(&mut self, key: K, value: V) {
        if self.role == Role::Set && !self.transient_ids.contains_key(&key) {
            self.transient_ids
                .insert(key.clone(), self.store.temporary_id());
        }
        self.ephemeral.insert(key.clone());
        self.pending.insert(key, value);
    }
    pub(crate) fn has_ephemeral(&self) -> bool {
        !self.ephemeral.is_empty()
    }
    pub(crate) fn promote(&mut self, key: &K) -> Result<bool> {
        if !self.ephemeral.remove(key) {
            return Ok(false);
        }
        if self.transient_ids.contains_key(key) {
            let id = self.store.reserve(self.role, key)?;
            self.transient_ids.insert(key.clone(), id);
        }
        self.dirty.insert(key.clone());
        Ok(true)
    }
    pub(crate) fn cached<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.pending.get(key)
    }
    pub(crate) fn object_id<Q: Eq + Hash + Serialize + ?Sized>(
        &self,
        key: &Q,
    ) -> Result<Option<u64>>
    where
        K: Borrow<Q>,
    {
        if let Some(id) = self.transient_ids.get(key) {
            return Ok(Some(*id));
        }
        self.store.lookup(self.role, key)
    }
    pub(crate) fn intern(&self, value: &V) -> Result<u64> {
        self.store.intern(self.role, value)
    }
    pub(crate) fn len(&self) -> Result<usize> {
        if self.dirty.is_empty() {
            self.store.count(self.role)
        } else {
            Ok(self.all_keys()?.len())
        }
    }
    fn all_keys(&self) -> Result<HashSet<K>> {
        let mut keys: HashSet<K> = self.store.keys::<K>(self.role)?.into_iter().collect();
        keys.extend(self.dirty.iter().cloned());
        keys.extend(self.ephemeral.iter().cloned());
        Ok(keys)
    }
    pub(crate) fn iter(&self) -> Result<std::vec::IntoIter<(K, V)>> {
        let mut values = Vec::new();
        for key in self.all_keys()? {
            if let Some(value) = self.get(&key)? {
                values.push((key, value));
            }
        }
        Ok(values.into_iter())
    }
    pub(crate) fn values(&self) -> Result<impl Iterator<Item = V>> {
        Ok(self.iter()?.map(|(_, value)| value))
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        self.flush_with(|value| Ok(value.clone()))
    }
    pub(crate) fn flush_with(&mut self, project: impl Fn(&V) -> Result<V>) -> Result<()> {
        self.flush_with_key(|_, value| project(value))
    }
    pub(crate) fn flush_with_key(&mut self, project: impl Fn(&K, &V) -> Result<V>) -> Result<()> {
        let rows = self
            .dirty
            .iter()
            .map(|key| {
                let value = self.pending.get(key).ok_or("missing dirty object")?;
                Ok((key, project(key, value)?))
            })
            .collect::<Result<Vec<_>>>()?;
        let borrowed: Vec<_> = rows.iter().map(|(key, value)| (*key, value)).collect();
        self.store.save_batch(self.role, &borrowed)?;
        let mut decoded = self.decoded.borrow_mut();
        if self.decoded_epoch.get() != self.store.cache_epoch.get() {
            decoded.clear();
            self.decoded_epoch.set(self.store.cache_epoch.get());
        }
        if decoded.len() + rows.len() > 2048 {
            decoded.clear();
        }
        for (key, value) in rows {
            if decoded.len() < 2048 {
                decoded.insert(key.clone(), value);
            }
        }
        self.dirty.clear();
        self.pending.clear();
        self.ephemeral.clear();
        self.transient_ids.clear();
        Ok(())
    }
    pub(crate) fn clear_decoded(&mut self) {
        self.pending.clear();
        self.decoded.borrow_mut().clear();
        self.dirty.clear();
        self.ephemeral.clear();
        self.transient_ids.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn declaration_observations_keep_external_inputs_and_typed_values_without_facade_aliases() {
        let db = Store::memory().unwrap();
        let alias = db.allocate().unwrap();
        let environment = db.allocate().unwrap();
        let value = db.allocate().unwrap();
        let declaration = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &alias,
            &facade::Definition::Literal { value: json!(1) },
        )
        .unwrap();
        db.save(
            Role::Definition,
            &environment,
            &facade::Definition::Environment {
                name: "INPUT".into(),
                hash: Some("before".into()),
            },
        )
        .unwrap();
        db.save(Role::Metric, &value, &"before".to_owned()).unwrap();
        db.input_group
            .borrow_mut()
            .push(HashSet::from([alias, environment]));
        let body = json!({"project":900,"name":"field","domain":"1","result":"1","application":{"value":value}});
        db.save(Role::Declaration, &declaration, &body).unwrap();
        db.input_group.borrow_mut().pop();
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        db.save(
            Role::Definition,
            &alias,
            &facade::Definition::Literal { value: json!(2) },
        )
        .unwrap();
        assert!(!db.invalidated(declaration).unwrap());
        db.save(Role::Metric, &value, &"after".to_owned()).unwrap();
        assert!(db.invalidated(declaration).unwrap());
        db.save_batch_with_inputs(Role::Declaration, &[(declaration, &body)], &[environment])
            .unwrap();
        db.save(
            Role::Definition,
            &environment,
            &facade::Definition::Environment {
                name: "INPUT".into(),
                hash: Some("after".into()),
            },
        )
        .unwrap();
        assert!(db.invalidated(declaration).unwrap());
    }

    #[test]
    fn cell_declarations_do_not_inherit_ambient_construction_groups() {
        let db = Store::memory().unwrap();
        let environment = db.allocate().unwrap();
        let value = db.allocate().unwrap();
        let declaration = db.allocate().unwrap();
        let input = |hash: &str| facade::Definition::Environment {
            name: "INPUT".into(), hash: Some(hash.into()),
        };
        db.save(Role::Definition, &environment, &input("before")).unwrap();
        db.save(Role::Metric, &value, &"before".to_owned()).unwrap();
        db.input_group.borrow_mut().push(HashSet::from([environment]));
        let body = json!({"cell":"resolved-cell","project":900,"name":"field","domain":"1","result":"1","application":{"value":value}});
        db.save(Role::Declaration, &declaration, &body).unwrap();
        db.input_group.borrow_mut().pop();
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        db.save(Role::Definition, &environment, &input("after")).unwrap();
        assert!(!db.invalidated(declaration).unwrap());
        // Native value changes are still checked until those projections have
        // also moved to direct cell reads. Removing an ambient group does not
        // grant readiness to an arbitrary stale native row.
        db.save(Role::Metric, &value, &"after".to_owned()).unwrap();
        assert!(db.invalidated(declaration).unwrap());
    }

    #[test]
    fn model_plan_identity_survives_schema_changes_and_preserves_distinct_occurrences() {
        let db = Store::memory().unwrap();
        let a = json!({"project":10,"plan":{"tag":"model","name":"Model","identity":"id","schema":[{"name":"field","type_key":"string"}]}});
        let mut b = a.clone();
        b["plan"]["schema"][0]["type_key"] = json!("bool");
        let first = db.identity("plan", &a, true).unwrap();
        assert_ne!(first, db.identity("plan", &a, true).unwrap());
        db.reset_request();
        assert_eq!(first, db.identity("plan", &b, true).unwrap());
        assert_eq!(db.source_symbol(first, "original").unwrap(), "original");
        assert_eq!(db.source_symbol(first, "replay").unwrap(), "original");
    }
    #[test]
    fn typed_map_reports_corrupt_records_without_unwinding() {
        let store = Store::memory().unwrap();
        store
            .save(Role::Expression, &1usize, &"invalid expression".to_owned())
            .unwrap();
        let rows = ObjectMap::<usize, crate::formula::Expression>::new(store, Role::Expression);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rows.get(&1)));
        let error = result
            .expect("storage decode must return an error")
            .unwrap_err();
        assert_eq!(error.code(), "storage");
    }
    #[test]
    fn invalidation_preserves_nonfinite_and_binary_bodies_verbatim() -> Result<()> {
        let row = Record {
            id: 1,
            kind: ObjectKind::Expression,
            role: Role::Expression,
            deleted: false,
            built_revision: 1,
            semantic_hash: None,
            semantic_key: None,
            body: (f64::NAN, f64::INFINITY, vec![0u8, 255]),
        };
        let store = Store::memory().unwrap();
        let before = encode(&row).unwrap();
        store
            .write(|tx| {
                tx.open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert(1, before.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.set_readiness(1, State::Current)
            })
            .unwrap();
        assert!(record_field::<String>(&before, "state").unwrap().is_none());
        store.invalidate(&[1]).unwrap();
        assert!(store.invalidated(1).unwrap());
        let after = read!(store, tx, {
            Ok(tx
                .open_table(OBJECTS)
                .unwrap()
                .get(1)
                .unwrap()
                .unwrap()
                .value()
                .to_vec())
        })
        .unwrap();
        assert_eq!(after, before);
        let restored: Record<(f64, f64, Vec<u8>)> = decode(&after).unwrap();
        assert!(restored.body.0.is_nan());
        assert_eq!(restored.body.1, f64::INFINITY);
        assert_eq!(restored.body.2, vec![0, 255]);
        Ok(())
    }

    #[test]
    fn audit_does_not_promote_a_read_only_owner() {
        let store = Store::memory().unwrap();
        assert_eq!(store.audit().unwrap()["valid"], true);
        assert_eq!(store.stats()["write_transactions"], 0);
    }
    #[test]
    fn fresh_shared_store_survives_first_command_abort() {
        let root = std::env::temp_dir().join(format!(
            "typeql-first-abort-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        {
            let store = Store::shared(&path).unwrap();
            assert_eq!(store.allocate().unwrap(), 1);
            store.abort().unwrap();
        }
        {
            let store = Store::shared(&path).unwrap();
            assert_eq!(store.next_id().unwrap(), 1);
            store.abort().unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn abandoned_empty_database_is_repaired_on_shared_open() {
        let root = std::env::temp_dir().join(format!(
            "typeql-empty-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        drop(Database::create(&path).unwrap());
        {
            let store = Store::shared(&path).unwrap();
            assert_eq!(store.next_id().unwrap(), 1);
            store.abort().unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn nested_input_groups_keep_transitive_dependencies_of_loaded_modules() {
        let store = Store::memory().unwrap();
        store
            .evaluate(&json!({"method":"input_group_begin"}))
            .unwrap();
        let first = store.file("missing-input-first", None).unwrap();
        store
            .evaluate(&json!({"method":"input_group_begin"}))
            .unwrap();
        let second = store.file("missing-input-second", None).unwrap();
        assert_eq!(
            store
                .evaluate(&json!({"method":"input_group_end"}))
                .unwrap(),
            json!([second])
        );
        assert_eq!(
            store
                .evaluate(&json!({"method":"input_group_end"}))
                .unwrap(),
            json!([first, second])
        );
        store
            .evaluate(&json!({"method":"input_group_begin"}))
            .unwrap();
        store
            .evaluate(&json!({"method":"input_group_merge","inputs":[second]}))
            .unwrap();
        assert_eq!(
            store
                .evaluate(&json!({"method":"input_group_end"}))
                .unwrap(),
            json!([second])
        );
    }
    #[cfg(unix)]
    #[test]
    fn retargeting_a_file_link_invalidates_the_logical_file_dependency() {
        let root = std::env::temp_dir().join(format!(
            "typeql-link-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let first = root.join("first.data");
        let second = root.join("second.data");
        let link = root.join("input.data");
        std::fs::write(&first, "first").unwrap();
        std::fs::write(&second, "second").unwrap();
        std::os::unix::fs::symlink(&first, &link).unwrap();
        let path = root.join("model.redb");
        let id;
        {
            let store = Store::open(&path).unwrap();
            store.prepare(root.to_str().unwrap(), "engine").unwrap();
            let file = store.file(link.to_str().unwrap(), None).unwrap();
            id = store.allocate().unwrap();
            store
                .save(Role::Metric, &id, &"dependent".to_owned())
                .unwrap();
            store.replace_dependencies(id, [file]).unwrap();
            store.commit().unwrap();
        }
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&second, &link).unwrap();
        {
            let store = Store::open(&path).unwrap();
            store.prepare(root.to_str().unwrap(), "engine").unwrap();
            assert!(store
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .is_none());
            store.commit().unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn changed_lua_inputs_invalidate_only_their_dependents_and_preserve_the_registry() {
        let root = std::env::temp_dir().join(format!(
            "typeql-incremental-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(root.join("lua")).unwrap();
        let model = root.join("lua/model.lua");
        let view = root.join("lua/view.lua");
        std::fs::write(&model, "return 1").unwrap();
        std::fs::write(&view, "return 1").unwrap();
        let path = root.join("model.redb");
        let (registry, affected, unrelated);
        {
            let store = Store::open(&path).unwrap();
            store.prepare(root.to_str().unwrap(), "engine").unwrap();
            let model_file = store.file(model.to_str().unwrap(), None).unwrap();
            let view_file = store.file(view.to_str().unwrap(), None).unwrap();
            registry = store.allocate().unwrap();
            store.evaluate(&json!({"method":"definition_put","id":registry,"definition":{"kind":"Literal","value":1}})).unwrap();
            store.evaluate(&json!({"method":"registry_put","selector":"fixture","id":registry,"inputs":[model_file]})).unwrap();
            affected = store.allocate().unwrap();
            unrelated = store.allocate().unwrap();
            store
                .save(Role::Metric, &affected, &"view".to_owned())
                .unwrap();
            store.replace_dependencies(affected, [view_file]).unwrap();
            store
                .save(Role::Metric, &unrelated, &"unrelated".to_owned())
                .unwrap();
            store.commit().unwrap();
        }
        std::fs::write(&view, "return 2").unwrap();
        {
            let store = Store::open(&path).unwrap();
            store.prepare(root.to_str().unwrap(), "engine").unwrap();
            assert_eq!(
                store
                    .evaluate(&json!({"method":"registry_get","selector":"fixture"}))
                    .unwrap(),
                registry
            );
            assert!(store
                .load::<_, String>(Role::Metric, &affected)
                .unwrap()
                .is_none());
            assert_eq!(
                store
                    .load::<_, String>(Role::Metric, &unrelated)
                    .unwrap()
                    .as_deref(),
                Some("unrelated")
            );
            store.commit().unwrap();
        }
        std::fs::write(&model, "return 2").unwrap();
        {
            let store = Store::open(&path).unwrap();
            store.prepare(root.to_str().unwrap(), "engine").unwrap();
            assert!(store
                .evaluate(&json!({"method":"registry_get","selector":"fixture"}))
                .unwrap()
                .is_null());
            assert_eq!(
                store
                    .load::<_, String>(Role::Metric, &unrelated)
                    .unwrap()
                    .as_deref(),
                Some("unrelated")
            );
            store.commit().unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn workspace_database_stays_open_between_commands_and_rejects_a_second_owner() {
        let root = std::env::temp_dir().join(format!("typeql-owner-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        let store = Store::shared(&path).unwrap();
        store.commit().unwrap();
        store.finish_command().unwrap();
        for _ in 0..5 {
            store.start_command().unwrap();
            store.commit().unwrap();
            store.finish_command().unwrap();
        }
        assert_eq!(store.database_opens.get(), 1);
        assert!(Store::shared(&path).is_err());
        drop(store);
        assert!(Store::shared(&path).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn scratch_ids_do_not_modify_the_persisted_allocator() {
        let store = Store::memory().unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        let before = store.next_id().unwrap();
        let mut rows = ObjectMap::new(Rc::clone(&store), Role::Set);
        rows.insert_ephemeral("temporary".to_owned(), "scratch".to_owned());
        assert_eq!(store.next_id().unwrap(), before);
        assert!(!store.changed.get());
        assert!(store.transaction.borrow().is_none());
        assert!(rows.promote(&"temporary".to_owned()).unwrap());
        assert!(store.changed.get());
    }
    #[test]
    fn ready_rows_use_read_transactions_and_writes_upgrade_only_when_needed() {
        let store = Store::memory().unwrap();
        let id = store.allocate().unwrap();
        store.save(Role::Metric, &id, &"ready".to_owned()).unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        assert_eq!(
            store
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .as_deref(),
            Some("ready")
        );
        assert!(store.transaction.borrow().is_none());
        assert!(store.read_transaction.borrow().is_some());
        store
            .save(Role::Metric, &id, &"changed".to_owned())
            .unwrap();
        assert!(store.transaction.borrow().is_some());
        assert!(store.read_transaction.borrow().is_none());
        store.commit().unwrap();
    }
    #[test]
    fn unrelated_added_modules_preserve_results_but_observed_mid_command_edits_cannot_publish() {
        let root = std::env::temp_dir().join(format!(
            "typeql-tree-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(root.join("lua")).unwrap();
        std::fs::write(root.join("lua/project.lua"), "return 1").unwrap();
        let path = root.join("graph.redb");
        let id;
        {
            let store = Store::open(&path).unwrap();
            store.prepare(root.to_str().unwrap(), "engine").unwrap();
            id = store.allocate().unwrap();
            store.save(Role::Metric, &id, &json!({"id":id})).unwrap();
            store.commit().unwrap();
        }
        std::fs::write(root.join("lua/new_module.lua"), "return 2").unwrap();
        {
            let store = Store::open(&path).unwrap();
            store.prepare(root.to_str().unwrap(), "engine").unwrap();
            assert!(store
                .load::<_, serde_json::Value>(Role::Metric, &id)
                .unwrap()
                .is_some());
            assert_eq!(
                store.evaluate(&json!({"method":"meta"})).unwrap()["model_revision"],
                0
            );
            store
                .file(root.join("lua/new_module.lua").to_str().unwrap(), None)
                .unwrap();
            std::fs::write(root.join("lua/new_module.lua"), "return 3").unwrap();
            assert!(store.commit().is_err());
            store.abort().unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn repeated_nominal_constructors_stay_distinct_and_reopen_the_same_identities() {
        let path = std::env::temp_dir().join(format!(
            "typeql-identities-{}-{:?}.redb",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        let first;
        {
            let store = Store::open(&path).unwrap();
            first = store
                .identity("declaration", &json!({"name":"same","project":7}), true)
                .unwrap();
            let second = store
                .identity("declaration", &json!({"project":7,"name":"same"}), true)
                .unwrap();
            assert_ne!(first, second);
            let anonymous = store
                .identity("formula", &json!(["add", first, second]), false)
                .unwrap();
            assert_eq!(
                anonymous,
                store
                    .identity("formula", &json!(["add", first, second]), false)
                    .unwrap()
            );
            assert_ne!(
                anonymous,
                store
                    .identity("formula", &json!(["add", second, first]), false)
                    .unwrap()
            );
            store.commit().unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(
            first,
            store
                .identity("declaration", &json!({"project":7,"name":"same"}), true)
                .unwrap()
        );
        drop(store);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn caught_input_errors_cannot_commit_a_stale_graph() {
        let path = std::env::temp_dir().join(format!(
            "typeql-input-{}-{:?}.lua",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::write(&path, "before").unwrap();
        let store = Store::memory().unwrap();
        store.file(path.to_str().unwrap(), None).unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        std::fs::write(&path, "after").unwrap();
        assert!(store.file(path.to_str().unwrap(), None).is_err());
        assert!(store.commit().is_err());
        store.abort().unwrap();
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn literal_json_and_column_names_are_data_but_source_slots_reject_runtime_handles() {
        let store = Store::memory().unwrap();
        let id = store.allocate().unwrap();
        let payload = json!({"_runtime":7,"nested":{"_runtime":8}});
        let literal =
            crate::formula::Expression::from_value(json!({"tag":"literal","value":payload}))
                .unwrap();
        store.save(Role::Expression, &id, &literal).unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        let restored: crate::formula::Expression =
            store.load(Role::Expression, &id).unwrap().unwrap();
        assert_eq!(restored.to_value()["value"], payload);
        assert!(!has_runtime(
            Role::Metric,
            &json!({"fields":{"_runtime":id}})
        ));
        let invalid = crate::formula::Expression::from_value(
            json!({"tag":"in_query","value":id,"candidate":id,"candidate_source":{"_runtime":77}}),
        )
        .unwrap();
        let other = store.allocate().unwrap();
        assert!(store.save(Role::Expression, &other, &invalid).is_err());
        store.abort().unwrap();
        store.begin().unwrap();
        assert_eq!(
            store.evaluate(&json!({"method":"audit"})).unwrap()["valid"],
            true
        );
    }
    #[test]
    fn changed_inputs_invalidate_but_an_executable_rebuild_preserves_semantics() {
        let directory = std::env::temp_dir().join(format!(
            "typeql-input-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let input = directory.join("model.lua");
        let database = directory.join("store.redb");
        std::fs::write(&input, "return 1").unwrap();
        let id;
        {
            let store = Store::open(&database).unwrap();
            store.prepare("test-root", "engine-1").unwrap();
            let input_id = store.file(input.to_str().unwrap(), None).unwrap();
            id = store.allocate().unwrap();
            store
                .save(Role::Metric, &id, &"previous model".to_owned())
                .unwrap();
            store.replace_dependencies(id, [input_id]).unwrap();
            store.commit().unwrap();
        }
        std::fs::write(&input, "return 2").unwrap();
        {
            let store = Store::open(&database).unwrap();
            store.prepare("test-root", "engine-1").unwrap();
            assert!(store
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .is_none());
            assert!(store.allocate().unwrap() > id);
            let next = store.allocate().unwrap();
            store
                .save(Role::Metric, &next, &"new model".to_owned())
                .unwrap();
            store.commit().unwrap();
            store.begin().unwrap();
            store.prepare("test-root", "engine-2").unwrap();
            assert_eq!(
                store
                    .load::<_, String>(Role::Metric, &next)
                    .unwrap()
                    .as_deref(),
                Some("new model")
            );
            assert!(store.prepare("another-root", "engine-2").is_err());
            store.commit().unwrap();
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn dimension_columns_store_ids_and_round_trip_the_existing_engine_api() {
        let store = Store::memory().unwrap();
        let mut rows =
            ObjectMap::<String, Rc<crate::sets::Node>>::new(Rc::clone(&store), Role::Set);
        let atom = crate::sets::Node::syntax("atom".into(), "atom");
        let mut negated = crate::sets::Node::syntax("not(atom)".into(), "not");
        negated.parent = "atom".into();
        rows.insert(atom.key.clone(), Rc::new(atom)).unwrap();
        rows.insert(negated.key.clone(), Rc::new(negated)).unwrap();
        rows.flush().unwrap();
        let id = rows.object_id("not(atom)").unwrap().unwrap();
        store
            .write(|tx| {
                let table = tx.open_table(OBJECTS).unwrap();
                let value = table.get(id).unwrap().unwrap();
                let record: Record<serde_json::Value> = decode(value.value()).unwrap();
                assert!(record.body["parent"].is_u64());
                assert!(record.body.get("key").is_none());
                Ok(())
            })
            .unwrap();
        store.commit().unwrap();
        rows.clear_decoded();
        store.begin().unwrap();
        let restored = rows.get("not(atom)").unwrap().unwrap();
        assert_eq!(restored.key, "not(atom)");
        assert_eq!(restored.parent, "atom");
    }
    #[test]
    fn aliases_and_ambiguous_names_share_the_object_table_and_roll_back_together() {
        let store = Store::memory().unwrap();
        let scope = store
            .evaluate(&json!({"method":"scope","selector":"test"}))
            .unwrap();
        let first = store.allocate().unwrap();
        let second = store.allocate().unwrap();
        for (name, target) in [("total", first), ("amount", first), ("total", second)] {
            store
                .evaluate(&json!({"method":"bind","scope_id":scope,"name":name,"target_id":target}))
                .unwrap();
        }
        store.commit().unwrap();
        store.begin().unwrap();
        assert_eq!(
            store
                .evaluate(&json!({"method":"name","scope_id":scope,"name":"total"}))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            store
                .evaluate(&json!({"method":"name","scope_id":scope,"name":"amount"}))
                .unwrap()[0]["binding"]["target_id"],
            first
        );
        store
            .evaluate(
                &json!({"method":"bind","scope_id":scope,"name":"discarded","target_id":second}),
            )
            .unwrap();
        store.abort().unwrap();
        store.begin().unwrap();
        assert!(store
            .evaluate(&json!({"method":"name","scope_id":scope,"name":"discarded"}))
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
    }
    #[test]
    fn changed_namespace_imports_preserve_explicit_local_bindings() {
        let store = Store::memory().unwrap();
        let target = store.allocate().unwrap();
        store
            .save(
                Role::Definition,
                &target,
                &facade::Definition::Literal {
                    value: json!("local"),
                },
            )
            .unwrap();
        let scope = store
            .evaluate(&json!({"method":"scope", "selector":"local"}))
            .unwrap();
        let imported = store
            .evaluate(&json!({"method":"scope", "selector":"imported"}))
            .unwrap();
        store
            .evaluate(&json!({"method":"bind", "scope_id":scope, "name":"Row", "target_id":target}))
            .unwrap();
        let names = || {
            store
                .evaluate(&json!({"method":"name", "scope_id":scope, "name":"Row"}))
                .unwrap()
        };
        let before = names();
        store
            .evaluate(
                &json!({"method":"scope", "id":scope, "selector":"local", "imports":[imported]}),
            )
            .unwrap();
        assert_eq!(names(), before);
        store.commit().unwrap();
    }
    #[test]
    fn construction_scope_does_not_revive_a_declaration_after_an_import_changes() {
        use facade::Definition;
        let store = Store::memory().unwrap();
        let string = store.selected_id(Role::Definition, "scope-string").unwrap();
        let number = store.selected_id(Role::Definition, "scope-number").unwrap();
        let module = store.selected_id(Role::Definition, "scope-module").unwrap();
        let scope = store.selected_id(Role::Scope, "construction").unwrap();
        let declaration = store
            .selected_id(Role::Definition, "scope-consumer")
            .unwrap();
        for (id, name) in [(string, "String"), (number, "Number")] {
            store
                .save(
                    Role::Definition,
                    &id,
                    &Definition::Literal { value: json!(name) },
                )
                .unwrap();
        }
        let imported = |value| Definition::Module {
            name: "kind".into(),
            path: "kind.lua".into(),
            requires: Vec::new(),
            value: Some(value),
            inputs: vec![],
            conservative: vec![],
        };
        store
            .save(Role::Definition, &module, &imported(string))
            .unwrap();
        let body = Scope {
            selector: "construction".into(),
            parent_id: None,
            owner_file_id: None,
            imports: vec![module],
        };
        store.save(Role::Scope, &scope, &body).unwrap();
        store
            .save(
                Role::Definition,
                &declaration,
                &Definition::Literal {
                    value: json!("old String declaration"),
                },
            )
            .unwrap();
        store.replace_dependencies(declaration, [scope]).unwrap();
        store.commit().unwrap();
        store.reset_request();
        store.begin().unwrap();
        store
            .save(Role::Definition, &module, &imported(number))
            .unwrap();
        store.save(Role::Scope, &scope, &body).unwrap();
        assert!(
            !store.check_current(declaration).unwrap(),
            "unchanged scope names must not revive declarations built with the previous import"
        );
        store.abort().unwrap();
    }
    #[test]
    fn batched_facade_publication_preserves_forward_cycles_and_output_hashes() {
        let publish = |batch| {
            let store = Store::memory().unwrap();
            let a = store.selected_id(Role::Definition, "batch-a").unwrap();
            let b = store.selected_id(Role::Definition, "batch-b").unwrap();
            let leaf = store.selected_id(Role::Definition, "batch-leaf").unwrap();
            let rows = json!([
                {"id":a,"definition":{"kind":"Group","members":{"b":b,"leaf":leaf}}},
                {"id":b,"definition":{"kind":"Group","members":{"a":a}}},
                {"id":leaf,"definition":{"kind":"Literal","value":"unchanged"}}
            ]);
            if batch {
                store
                    .evaluate(&json!({"method":"definitions_put","definitions":rows}))
                    .unwrap();
            } else {
                for row in rows.as_array().unwrap() {
                    store.evaluate(&json!({"method":"definition_put","id":row["id"],"definition":row["definition"]})).unwrap();
                }
            }
            store.seal_definitions(&[a, b, leaf]).unwrap();
            [a, b, leaf]
                .into_iter()
                .map(|id| {
                    assert!(store
                        .load::<_, facade::Definition>(Role::Definition, &id)
                        .unwrap()
                        .is_some());
                    let (_, bytes) = store.record_bytes(Role::Definition, &id).unwrap().unwrap();
                    let row: Record<serde_json::Value> = decode(&bytes).unwrap();
                    (row.body, row.semantic_hash)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(publish(true), publish(false));
    }
    #[test]
    fn private_payload_updates_retain_common_edges_and_replace_changed_edges() {
        use facade::Definition;
        let saved = Store::memory().unwrap();
        let a = saved.selected_id(Role::Definition, "edge-a").unwrap();
        let b = saved.selected_id(Role::Definition, "edge-b").unwrap();
        let group = saved.selected_id(Role::Definition, "edge-group").unwrap();
        for id in [a, b] {
            saved
                .save(
                    Role::Definition,
                    &id,
                    &Definition::Literal { value: json!(id) },
                )
                .unwrap();
        }
        let members = |name: &str, target| Definition::Group {
            members: [(name.to_owned(), target)].into_iter().collect(),
        };
        saved
            .save(Role::Definition, &group, &members("before", a))
            .unwrap();
        saved.commit().unwrap();
        let private = Store::overlay(saved.snapshot().unwrap(), Path::new("unused")).unwrap();
        private
            .save(Role::Definition, &group, &members("renamed", a))
            .unwrap();
        private.commit().unwrap();
        {
            let view = private.overlay.as_ref().unwrap().view.read().unwrap();
            assert!(
                view.1
                    .multi
                    .get("dependencies.by_dependency")
                    .is_none_or(|table| table.rows.is_empty()),
                "a payload-only update must not copy unchanged reverse edges into the layer"
            );
        }
        private.begin().unwrap();
        private
            .save(Role::Definition, &group, &members("renamed", b))
            .unwrap();
        assert_eq!(private.dependencies_of(group).unwrap(), vec![b]);
        private
            .write(|tx| {
                let reverse = tx.open_multimap_table(DEPENDENTS).unwrap();
                assert_eq!(reverse.get(a).unwrap().count(), 0);
                assert_eq!(
                    reverse
                        .get(b)
                        .unwrap()
                        .map(|v| v.unwrap().value())
                        .collect::<Vec<_>>(),
                    vec![group]
                );
                Ok(())
            })
            .unwrap();
        private.abort().unwrap();
    }
    #[test]
    fn replacing_edges_updates_both_indexes_without_losing_argument_order_in_the_formula() {
        let store = Store::memory().unwrap();
        store.replace_dependencies(1, [2, 3, 2]).unwrap();
        store.replace_dependencies(1, [3, 4]).unwrap();
        store
            .write(|tx| {
                let forward = tx.open_multimap_table(DEPENDENCIES).unwrap();
                let reverse = tx.open_multimap_table(DEPENDENTS).unwrap();
                assert_eq!(
                    forward
                        .get(1)
                        .unwrap()
                        .map(|v| v.unwrap().value())
                        .collect::<Vec<_>>(),
                    vec![3, 4]
                );
                assert_eq!(reverse.get(2).unwrap().count(), 0);
                assert_eq!(
                    reverse
                        .get(3)
                        .unwrap()
                        .map(|v| v.unwrap().value())
                        .collect::<Vec<_>>(),
                    vec![1]
                );
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn command_commit_reloads_typed_nodes_without_retaining_decoded_records() {
        let store = Store::memory().unwrap();
        let mut rows =
            ObjectMap::<u64, crate::formula::Expression>::new(Rc::clone(&store), Role::Expression);
        let id = store.allocate().unwrap();
        rows.insert(
            id,
            crate::formula::Expression::from_value(json!({"tag":"literal","value":false})).unwrap(),
        )
        .unwrap();
        rows.flush().unwrap();
        store.bind_formula(b"literal:bool:false", id).unwrap();
        store.commit().unwrap();
        rows.clear_decoded();
        assert_eq!(rows.pending.len(), 0);
        store.begin().unwrap();
        assert_eq!(rows.get(&id).unwrap().unwrap().to_value()["value"], false);
        assert!(rows.pending.is_empty());
        assert!(rows.transient_ids.is_empty());
        assert_eq!(store.find_formula(b"literal:bool:false").unwrap(), Some(id));
    }
    #[test]
    fn writers_rebuild_stale_interned_objects_and_formulas_under_their_previous_ids() {
        let store = Store::memory().unwrap();
        let reserved = store.allocate().unwrap();
        store.bind_formula(b"not-published", reserved).unwrap();
        assert_eq!(store.find_formula(b"not-published").unwrap(), None);
        let value = "same semantic result".to_owned();
        let id = store.intern(Role::Metric, &value).unwrap();
        let key = canonical_key(&(Role::Metric, &value)).unwrap();
        store.invalidate(&[id]).unwrap();
        assert!(store
            .load::<_, String>(Role::Metric, &id)
            .unwrap()
            .is_none());
        assert_eq!(store.find_formula(&key).unwrap(), None);
        assert_eq!(store.intern(Role::Metric, &value).unwrap(), id);
        assert_eq!(store.count(Role::Metric).unwrap(), 1);
        assert_eq!(
            store.load::<_, String>(Role::Metric, &id).unwrap(),
            Some(value)
        );
        let context = Rc::new(crate::context::CoreContext::new(store.clone()));
        crate::context::enter(context.clone(), || {
            let node = serde_json::json!({"tag":"literal","value":7});
            let id = crate::arena::put(node.clone()).unwrap();
            context.flush().unwrap();
            store.invalidate(&[id as u64]).unwrap();
            context.clear_decoded();
            assert!(crate::arena::typed(id).is_err());
            assert_eq!(crate::arena::put(node).unwrap(), id);
            context.flush().unwrap();
            assert_eq!(crate::arena::typed(id).unwrap().to_value()["value"], 7);
        });
    }
    #[test]
    fn repeated_reads_go_to_redb_without_retaining_records_or_index_keys() {
        let store = Store::memory().unwrap();
        let rows = ObjectMap::<u64, String>::new(Rc::clone(&store), Role::Metric);
        let id = store.allocate().unwrap();
        store.save(Role::Metric, &id, &"first".to_owned()).unwrap();
        assert_eq!(rows.get(&id).unwrap().unwrap(), "first");
        store.save(Role::Metric, &id, &"second".to_owned()).unwrap();
        assert_eq!(rows.get(&id).unwrap().unwrap(), "second");
        assert!(rows.pending.is_empty());
        assert!(rows.transient_ids.is_empty());
        assert!(rows.dirty.is_empty());
    }
    #[test]
    fn rollback_removes_rows_formula_index_and_both_dependency_directions() {
        let store = Store::memory().unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        let mut rows = ObjectMap::<u64, String>::new(Rc::clone(&store), Role::Metric);
        let id = store.allocate().unwrap();
        rows.insert(id, "incomplete".into()).unwrap();
        rows.flush().unwrap();
        store.bind_formula(b"incomplete", id).unwrap();
        store.replace_dependencies(id, [7, 8, 7]).unwrap();
        store.abort().unwrap();
        rows.clear_decoded();
        store.begin().unwrap();
        assert!(rows.get(&id).unwrap().is_none());
        assert_eq!(store.find_formula(b"incomplete").unwrap(), None);
        store
            .write(|tx| {
                assert_eq!(
                    tx.open_multimap_table(DEPENDENCIES)
                        .unwrap()
                        .get(id)
                        .unwrap()
                        .count(),
                    0
                );
                assert_eq!(
                    tx.open_multimap_table(DEPENDENTS)
                        .unwrap()
                        .get(7)
                        .unwrap()
                        .count(),
                    0
                );
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn reopening_the_file_preserves_ids_and_typed_record_codecs() {
        let path = std::env::temp_dir().join(format!(
            "typeql-store-{}-{}.redb",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let id;
        {
            let store = Store::open(&path).unwrap();
            let mut rows = ObjectMap::<u64, crate::formula::Expression>::new(
                Rc::clone(&store),
                Role::Expression,
            );
            id = store.allocate().unwrap();
            rows.insert(
                id,
                crate::formula::Expression::from_value(json!({"tag":"literal","value":null}))
                    .unwrap(),
            )
            .unwrap();
            rows.flush().unwrap();
            store.commit().unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            let rows = ObjectMap::<u64, crate::formula::Expression>::new(
                Rc::clone(&store),
                Role::Expression,
            );
            assert_eq!(
                rows.get(&id).unwrap().unwrap().to_value()["value"],
                json!(null)
            );
            assert!(store.allocate().unwrap() > id);
            store.abort().unwrap();
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn flattened_metadata_preserves_the_existing_transport_field_precedence() {
        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        struct Metadata {
            kind: String,
        }
        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        struct Payload {
            #[serde(flatten)]
            metadata: Metadata,
            other: String,
        }
        let value = Payload {
            metadata: Metadata {
                kind: "metric".into(),
            },
            other: "kept".into(),
        };
        assert_eq!(decode::<Payload>(&encode(&value).unwrap()).unwrap(), value);
        #[derive(Serialize)]
        struct Duplicate {
            kind: String,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let duplicate = Duplicate {
            kind: "initial".into(),
            extra: std::collections::BTreeMap::from([("kind".into(), json!("selected"))]),
        };
        assert_eq!(
            decode::<serde_json::Value>(&encode(&duplicate).unwrap()).unwrap()["kind"],
            "selected"
        );
    }
}

#[cfg(test)]
mod context_layer_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn cold_client_waits_without_constructing_or_allocating_a_layer() {
        let saved = Store::memory().unwrap();
        saved.commit().unwrap();
        let client = Store::overlay(saved.snapshot().unwrap(), Path::new(".")).unwrap();
        *client.explicit_inputs.borrow_mut() = Some(crate::EngineInputs::default());
        client.context_memory_limit(0);
        assert_eq!(
            client.context_compute(None, None),
            Err(crate::CoreError::Preparing)
        );
        assert_eq!(client.overlay_bytes(), 0);
        assert_eq!(client.overlay_records(), 0);
    }
    #[test]
    fn reads_do_not_revive_dirty_records_or_validate_their_proofs() {
        let store = Store::memory().unwrap();
        let id = store.allocate().unwrap();
        store.save(Role::Metric, &id, &"ready".to_owned()).unwrap();
        store.commit().unwrap();
        store.start_command().unwrap();
        store.invalidate(&[id]).unwrap();
        let checked = store.checked.get();
        assert!(store
            .load::<_, String>(Role::Metric, &id)
            .unwrap()
            .is_none());
        assert!(store.invalidated(id).unwrap());
        assert_eq!(store.checked.get(), checked);
        // Validation belongs to the explicit change wave.
        assert!(store.check_current(id).unwrap());
        assert_eq!(
            store
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .as_deref(),
            Some("ready")
        );
    }
    #[test]
    fn a_limit_error_preserves_declarations_and_does_not_invalidate_dependents() {
        let saved = Store::memory().unwrap();
        let id = saved.allocate().unwrap();
        saved.save(Role::Metric, &id, &"common".to_owned()).unwrap();
        saved.commit().unwrap();
        let client = Store::overlay(saved.snapshot().unwrap(), Path::new(".")).unwrap();
        client.context_memory_limit(1);
        let dependent = client.allocate().unwrap();
        client
            .save(Role::Metric, &dependent, &"x".repeat(4096))
            .unwrap();
        client.replace_dependencies(dependent, [id]).unwrap();
        assert!(matches!(client.commit(), Err(crate::CoreError::Limit(_))));
        client.start_command().unwrap();
        assert!(!client.invalidated(id).unwrap());
        assert!(client
            .load::<_, String>(Role::Metric, &dependent)
            .unwrap()
            .is_none());
        assert_eq!(client.overlay_bytes(), 0);
    }
    #[test]
    fn unsaved_factory_waits_for_base_and_then_only_rebuilds_its_dependencies() {
        let saved = Store::memory().unwrap();
        let path = std::env::temp_dir().join(format!("typeql-context-{}.lua", std::process::id()));
        std::fs::write(&path, "return 1").unwrap();
        let path = path.to_string_lossy().into_owned();
        let file = saved.file(&path, None).unwrap();
        let registry = saved.allocate().unwrap();
        saved
            .save(
                Role::Definition,
                &registry,
                &json!({"kind":"Group","members":{}}),
            )
            .unwrap();
        saved.commit().unwrap();
        let client = Store::overlay(saved.snapshot().unwrap(), Path::new(".")).unwrap();
        let mut inputs = crate::EngineInputs::default();
        inputs
            .overlays
            .insert(path.clone(), Some("return 2".into()));
        *client.explicit_inputs.borrow_mut() = Some(inputs);
        assert_eq!(
            client.context_compute(None, Some(&path)),
            Err(crate::CoreError::Preparing)
        );
        saved.start_command().unwrap();
        saved.evaluate(&json!({"method":"registry_put","selector":"project","id":registry,"inputs":[file]})).unwrap();
        saved.commit().unwrap();
        let client = client.fresh_context_base().unwrap().unwrap();
        assert!(client.context_compute(None, Some(&path)).is_ok());
        assert_eq!(
            client.context_compute(None, Some("unrelated.lua")),
            Err(crate::CoreError::Preparing)
        );
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod context_publication_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn invalidation_keeps_a_sparse_flag_delta_and_pinned_readers() {
        let saved = Store::memory().unwrap();
        let input = saved.allocate().unwrap();
        let dependent = saved.allocate().unwrap();
        let payload = "x".repeat(2 * 1024 * 1024);
        for id in [input, dependent] {
            saved.save(Role::Metric, &id, &payload).unwrap();
        }
        saved.replace_dependencies(dependent, [input]).unwrap();
        saved.commit().unwrap();
        saved.start_command().unwrap();
        let client = Store::overlay(saved.snapshot().unwrap(), Path::new(".")).unwrap();
        client.context_memory_limit(32 * 1024);
        client.invalidate(&[input]).unwrap();
        assert!(client.invalidated(input).unwrap());
        assert!(client.invalidated(dependent).unwrap());
        assert!(
            client.overlay_bytes() < 32 * 1024,
            "invalidation copied common payloads: {} bytes",
            client.overlay_bytes()
        );
        assert!(client
            .load::<_, String>(Role::Metric, &input)
            .unwrap()
            .is_none());
        client.commit().unwrap();
        client.finish_command().unwrap();
        let pinned = Store::reader(&client.published().unwrap()).unwrap();
        assert!(pinned.invalidated(input).unwrap());
        assert!(!saved.invalidated(input).unwrap());
        assert_eq!(
            saved.load::<_, String>(Role::Metric, &input).unwrap(),
            Some(payload.clone())
        );

        client.start_command().unwrap();
        client.invalidate(&[input]).unwrap();
        client.save(Role::Metric, &input, &payload).unwrap();
        client.commit().unwrap();
        client.finish_command().unwrap();
        assert!(!client.invalidated(input).unwrap());
        assert!(
            pinned.invalidated(input).unwrap(),
            "a pinned reader changed publication"
        );
        assert!(
            client.check_current(dependent).unwrap(),
            "unchanged input should revive its dependent without recomputing it"
        );
        assert!(!client.invalidated(dependent).unwrap());
        assert!(pinned.invalidated(dependent).unwrap());
        assert!(client.overlay_bytes() < 32 * 1024);
    }
    #[test]
    fn signal_hides_only_affected_objects_and_reads_trust_current_flags() {
        let saved = Store::memory().unwrap();
        let root = std::env::temp_dir().join(format!("typeql-read-flags-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut paths = Vec::new();
        for (name, value) in [("x", 1), ("y", 2)] {
            let path = root
                .join(format!("{name}.lua"))
                .to_string_lossy()
                .into_owned();
            std::fs::write(&path, format!("local {name}={value}\nreturn {name}")).unwrap();
            let file = saved.file(&path, None).unwrap();
            let id = saved.allocate().unwrap();
            saved.evaluate(&json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":value}})).unwrap();
            saved.replace_dependencies(id, [file]).unwrap();
            saved.evaluate(&json!({"method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{name:{"local":true,"value":{"kind":"Object","value":id}}}})).unwrap();
            paths.push(path);
        }
        saved.commit().unwrap();
        saved.start_command().unwrap();
        let mut model = saved.published().unwrap();
        assert!(
            model
                .query(&json!({"kind":"explorer","args":["--compile","{}"]}))
                .unwrap()
                .is_null(),
            "unsupported snapshot operations must reach their handler"
        );
        let x = json!({"path":paths[0],"offset":10,"expression":"x"});
        let y = json!({"path":paths[1],"offset":10,"expression":"y"});
        assert_eq!(model.query(&x).unwrap()["object"]["value"], 1);
        std::fs::write(&paths[0], "local x=9\nreturn x").unwrap();
        assert_eq!(
            model.query(&x).unwrap()["object"]["value"],
            1,
            "no change signal means no validation on reads"
        );
        model
            .invalidate_inputs([(paths[0].clone(), Some("local x=9\nreturn x".into()))].into())
            .unwrap();
        assert_eq!(model.query(&x).unwrap()["freshness"]["state"], "preparing");
        assert_eq!(model.query(&y).unwrap()["object"]["value"], 2);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn contexts_share_immutable_layers_and_detach_on_an_edit() {
        let saved = Store::memory().unwrap();
        saved.commit().unwrap();
        let first = Store::overlay(saved.snapshot().unwrap(), Path::new(".")).unwrap();
        let id = first.allocate().unwrap();
        first.save(Role::Metric, &id, &"one".to_owned()).unwrap();
        first.commit().unwrap();
        first.start_command().unwrap();
        let second = first.fork_context().unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &first.overlay.as_ref().unwrap().view.read().unwrap().1,
            &second.overlay.as_ref().unwrap().view.read().unwrap().1
        ));
        second.save(Role::Metric, &id, &"two".to_owned()).unwrap();
        second.commit().unwrap();
        assert_eq!(
            first
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .as_deref(),
            Some("one")
        );
        second.start_command().unwrap();
        assert_eq!(
            second
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .as_deref(),
            Some("two")
        );
    }
}

#[cfg(test)]
mod context_rebase_tests {
    use super::*;
    #[test]
    fn generated_cold_model_keeps_zero_client_bytes_before_and_after_publication() {
        let saved = Store::memory().unwrap();
        saved.commit().unwrap();
        let client = Store::overlay(saved.snapshot().unwrap(), Path::new(".")).unwrap();
        *client.explicit_inputs.borrow_mut() = Some(crate::EngineInputs::default());
        client.context_memory_limit(0);
        saved.start_command().unwrap();
        let mut ids = Vec::new();
        for n in 0..256 {
            let id = saved.allocate().unwrap();
            saved
                .save(Role::Metric, &id, &format!("{n}:{}", "x".repeat(4096)))
                .unwrap();
            ids.push(id);
        }
        assert_eq!(
            client.context_compute(None, None),
            Err(crate::CoreError::Preparing)
        );
        assert!(client
            .load::<_, String>(Role::Metric, &ids[0])
            .unwrap()
            .is_none());
        assert_eq!(client.overlay_bytes(), 0);
        saved.commit().unwrap();
        let client = client.fresh_context_base().unwrap().unwrap();
        assert!(client
            .load::<_, String>(Role::Metric, &ids[255])
            .unwrap()
            .unwrap()
            .starts_with("255:"));
        assert_eq!(client.overlay_bytes(), 0);
        assert_eq!(client.overlay_records(), 0);
    }
    #[test]
    fn a_builder_publication_removes_equal_private_rows() {
        let saved = Store::memory().unwrap();
        let id = saved.allocate().unwrap();
        saved.save(Role::Metric, &id, &"before".to_owned()).unwrap();
        saved.commit().unwrap();
        let client = Store::overlay(saved.snapshot().unwrap(), Path::new(".")).unwrap();
        client.save(Role::Metric, &id, &"after".to_owned()).unwrap();
        client.commit().unwrap();
        client.start_command().unwrap();
        assert!(client.overlay_records() > 0);
        saved.start_command().unwrap();
        saved.save(Role::Metric, &id, &"after".to_owned()).unwrap();
        saved.commit().unwrap();
        let client = client.fresh_context_base().unwrap().unwrap();
        assert_eq!(
            client
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .as_deref(),
            Some("after")
        );
        assert_eq!(client.overlay_records(), 0);
    }
}

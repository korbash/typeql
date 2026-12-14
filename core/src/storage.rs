//! Canonical graph tables and transactional execution inputs.
pub use crate::lua_boundary::DeclarationLocation;
use redb::{Database, MultimapTableDefinition, ReadableDatabase, TableDefinition};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashSet},
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
};
use typeql_protocol::lua::SyntaxRange;
use typeql_protocol::protocol::SavedSource;
#[macro_use]
mod tables;
pub(crate) mod bindings;
mod calls;
mod cells;
pub(crate) use cells::manifest::Manifest;
pub(crate) use cells::operation as cell_operation;
pub(crate) use cells::{
    Cell as GraphCell, CellGraph, CellOverlay, Formula as CellFormula, LocalCells, ReadCells, RevisionIndex,
    Wave as CellWave, CURRENT_CELLS,
};
pub use cells::{CellId, Input as CellInput, NameKey as CellNameKey, NameNamespace, ProjectName};
pub use cells::{Name as CellName, User as CellUser};
mod modules;
pub use modules::{ModulePath, ModulePlan, ModuleStep};
mod name_metadata;
pub use name_metadata::{CellDiagnostic, NameMetadata};
pub(crate) use name_metadata::{
    DiagnosticCode, DiagnosticSite, DiagnosticSubject, ImportLocation, NameKind, NameOwner,
    NameProvenance, Publication, PublicationDoc, RelatedLocation,
};
mod ordered;
mod source;
mod staging;
#[cfg(test)]
pub(crate) mod test_support;
mod transaction;
use transaction::{ReadTransaction, WriteTransaction};

/// Counters for the active command or its most recent successful commit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StorageStats {
    pub write_tables: std::collections::BTreeMap<String, u64>,
    pub record_write_bytes: u64,
    pub object_writes: u64,
    pub cells_created: u64,
    pub writes: u64,
    pub cells_deleted: u64,
    pub commits: u64,
    pub write_transactions: u64,
    pub durable_commit_ns: u64,
}

type Result<T> = std::result::Result<T, crate::CoreError>;

fn storage_error(error: impl std::fmt::Display) -> crate::CoreError {
    crate::CoreError::Storage(error.to_string())
}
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
    pub(crate) fn saved_source(&self, path: &str) -> Result<SavedSource> {
        let file = self
            .source_record(path)?
            .ok_or("saved source is not recorded")?;
        let model = self
            .module_inventory()?
            .iter()
            .any(|module| module.path == path);
        Ok(SavedSource {
            source_hash: file.active_hash,
            syntax: file.syntax,
            model,
            revision: self.saved_revision()?,
        })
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
}
/// Bump when a persisted row codec or index meaning changes.
const SCHEMA_VERSION: u32 = 79; // Index the owner of first-ingestion history for each fact root.
/// Bump when inference or published semantic-read rules change, independently of executable builds.
pub(crate) const SEMANTICS_VERSION: u32 = 59; // Infer conditional source properties under predicates.
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const FILE_PENDING: TableDefinition<&str, &[u8]> = TableDefinition::new("files.pending");
const FILES: TableDefinition<&str, &[u8]> = TableDefinition::new("files");

#[derive(Clone, Serialize, Deserialize)]
struct Project {
    schema_version: u32,
    codec_hash: String,
    storage_revision: u64,
    semantic_revision: u64,
    sdk_semantics_hash: String,
    database_id: String,
    root: String,
    engine_hash: String,
    input_tree_hash: String,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct FileRecord {
    path: String,
    disk_hash: Option<String>,
    active_hash: Option<String>,
    semantic_hash: Option<String>,
    // Only code consumers prepare this source-version analysis; engine changes invalidate it.
    constructor: Option<typeql_protocol::lua::ModulePolicy>,
    source: Option<String>,
    locations_source: Option<String>,
    syntax: Vec<typeql_protocol::lua::SyntaxError>,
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
/// Canonical inputs use typed fields, ordered tuples and BTreeMap collections.
pub(crate) fn canonical_key<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    encode(value)
}

#[derive(Default)]
struct NameRevisions {
    epoch: u64,
    watched: BTreeMap<CellNameKey, u64>,
}

pub(crate) struct Store {
    graph: RefCell<CellGraph>,
    graph_at_begin: RefCell<Option<(CellGraph, RevisionIndex)>>,
    revision_index: RefCell<RevisionIndex>,
    name_revisions: RefCell<NameRevisions>,
    plan_reads: RefCell<Option<cells::manifest::Reads>>,
    name_draft: RefCell<Option<cells::NameDraft>>,
    // Transaction-local candidates, never an additional persisted reverse index.
    cell_garbage: RefCell<BTreeSet<CellId>>,
    saved_name_owner: RefCell<Option<(String, bool)>>,
    // Files of the modules the builder executes in this wave, by module name.
    module_files: RefCell<std::collections::BTreeMap<String, String>>,
    call_frames: RefCell<Vec<calls::Frame>>,
    pub(crate) explicit_inputs: RefCell<Option<crate::EngineInputs>>,
    database: RefCell<Option<std::sync::Arc<Database>>>,
    read_only: bool,
    /// Request-local maximum lag in seconds, set only on compile readers.
    pub(crate) query_max_lag: Option<u64>,
    pub(crate) query_cost: Option<crate::statistics::PlanningOptions>,
    pub(crate) plans: std::sync::Arc<crate::sql::planner::Plans>,
    pub(crate) publication: Option<std::sync::Arc<()>>,
    pub(crate) cache_epoch: std::cell::Cell<u64>,
    pub(crate) saved_rebuild: std::cell::Cell<bool>,
    completed_pending: RefCell<std::collections::BTreeMap<String, Option<String>>>,
    configuration: RefCell<Option<(String, String)>>,
    input_snapshot: RefCell<Option<crate::inputs::Snapshot>>,
    transaction: RefCell<Option<WriteTransaction>>,
    read_transaction: RefCell<Option<ReadTransaction>>,
    project: RefCell<Option<Project>>,
    commits: std::cell::Cell<u64>,
    commit_ns: std::cell::Cell<u64>,
    input_conflict: std::cell::Cell<bool>,
    conflict_reason: RefCell<Option<String>>,
    changed: std::cell::Cell<bool>,
    row_writes: std::cell::Cell<u64>,
    cell_creations: std::cell::Cell<u64>,
    committed_writes: std::cell::Cell<u64>,
    committed_tables: RefCell<std::collections::BTreeMap<String, u64>>,
    cell_deletions: std::cell::Cell<u64>,
    row_write_bytes: std::cell::Cell<u64>,
    command_inputs: RefCell<HashSet<String>>,
    module_inputs: RefCell<std::collections::BTreeMap<String, modules::CodeInputs>>,
    module_wave: RefCell<Option<modules::Wave>>,
    loaded_sources: RefCell<std::collections::HashMap<String, String>>,
    file_cache: RefCell<HashSet<String>>,
    source_analysis: RefCell<std::collections::HashMap<String, std::sync::Arc<source::Analysis>>>,
    position_cache:
        RefCell<std::collections::HashMap<String, Option<std::sync::Arc<source::PositionMap>>>>,
    write_transactions: std::cell::Cell<u64>,
}
impl Drop for Store {
    fn drop(&mut self) {
        self.transaction.get_mut().take();
        self.read_transaction.get_mut().take();
        self.database.get_mut().take();
    }
}
impl Store {
    pub(crate) fn reset_request(&self) {
        {
            let mut revisions = self.name_revisions.borrow_mut();
            revisions.epoch = revisions.epoch.wrapping_add(1);
            revisions.watched.clear();
        }
        self.name_draft.borrow_mut().take();
        self.cell_garbage.borrow_mut().clear();
        self.call_frames.borrow_mut().clear();
        self.command_inputs.borrow_mut().clear();
        self.module_inputs.borrow_mut().clear();
        self.module_wave.borrow_mut().take();
        self.loaded_sources.borrow_mut().clear();
        self.file_cache.borrow_mut().clear();
        self.position_cache.borrow_mut().clear();
        self.source_analysis.borrow_mut().clear();
        self.row_writes.set(0);
        self.cell_creations.set(0);
        self.committed_writes.set(0);
        self.committed_tables.borrow_mut().clear();
        self.cell_deletions.set(0);
        self.row_write_bytes.set(0);
        self.commits.set(0);
        self.commit_ns.set(0);
        self.write_transactions.set(0);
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
        Self::new_owner(database)
    }
    pub(crate) fn shared(path: &Path) -> Result<Rc<Self>> {
        Self::new_owner(Self::database(path)?)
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
    fn new_owner(database: Database) -> Result<Rc<Self>> {
        let store = Self::state(std::sync::Arc::new(database), None, None, None);
        store.begin()?;
        store.initialize_schema()?;
        store.load_cells()?;
        store.load_names()?;
        store.load_physical_index()?;
        store.remember_revision();
        Ok(store)
    }
    pub(crate) fn published(&self) -> Result<crate::PublishedModel> {
        let database = self
            .database
            .borrow()
            .as_ref()
            .ok_or("database closed")?
            .clone();
        let snapshot = match self.read_transaction.borrow().as_ref() {
            Some(ReadTransaction(transaction)) => transaction.clone(),
            None => std::sync::Arc::new(database.begin_read().map_err(storage_error)?),
        };
        Ok(crate::PublishedModel {
            database,
            cells: self
                .graph_at_begin
                .borrow()
                .as_ref()
                .map_or_else(|| self.graph.borrow().clone(), |(cells, _)| cells.clone()),
            index: self.graph_at_begin.borrow().as_ref().map_or_else(
                || self.revision_index.borrow().clone(),
                |(_, index)| index.clone(),
            ),
            snapshot,
            plans: self.plans.clone(),
            publication: Default::default(),
            statistics: Default::default(),
            configuration: self.configuration.borrow().clone(),
        })
    }
    pub(crate) fn reader(model: &crate::PublishedModel) -> Result<Rc<Self>> {
        Self::reader_with_lag(model, None)
    }
    pub(crate) fn reader_with_lag(
        model: &crate::PublishedModel,
        query_max_lag: Option<u64>,
    ) -> Result<Rc<Self>> {
        Self::reader_with_cost(model, query_max_lag, None)
    }
    pub(crate) fn reader_with_cost(
        model: &crate::PublishedModel,
        query_max_lag: Option<u64>,
        query_cost: Option<crate::statistics::PlanningOptions>,
    ) -> Result<Rc<Self>> {
        let store = Self::state(model.database.clone(), Some(model), query_max_lag, query_cost);
        *store.configuration.borrow_mut() = model.configuration.clone();
        *store.read_transaction.borrow_mut() = Some(ReadTransaction(model.snapshot.clone()));
        *store.graph.borrow_mut() = model.cells.clone();
        *store.revision_index.borrow_mut() = model.index.clone();
        store.ensure_project()?;
        Ok(store)
    }
    pub(crate) fn recover(&self) -> Result<Rc<Self>> {
        let database = self
            .database
            .borrow()
            .as_ref()
            .ok_or("database closed")?
            .clone();
        let store = Self::state(database, None, None, None);
        if let Some((graph, index)) = self.graph_at_begin.borrow().as_ref() {
            *store.graph.borrow_mut() = graph.clone();
            *store.revision_index.borrow_mut() = index.clone();
        } else {
            *store.graph.borrow_mut() = self.graph.borrow().clone();
            *store.revision_index.borrow_mut() = self.revision_index.borrow().clone();
        }
        *store.configuration.borrow_mut() = self.configuration.borrow().clone();
        *store.explicit_inputs.borrow_mut() = self.explicit_inputs.borrow().clone();
        *store.input_snapshot.borrow_mut() = self.input_snapshot.borrow().clone();
        Ok(store)
    }
    fn state(
        database: std::sync::Arc<Database>,
        reader: Option<&crate::PublishedModel>,
        query_max_lag: Option<u64>,
        query_cost: Option<crate::statistics::PlanningOptions>,
    ) -> Rc<Self> {
        let store = Rc::new(Self {
            graph: Default::default(),
            graph_at_begin: Default::default(),
            revision_index: Default::default(),
            name_revisions: Default::default(),
            plan_reads: Default::default(),
            name_draft: Default::default(),
            cell_garbage: Default::default(),
            saved_name_owner: Default::default(),
            module_files: Default::default(),
            call_frames: Default::default(),
            explicit_inputs: RefCell::new(None),
            database: RefCell::new(Some(database)),
            read_only: reader.is_some(),
            query_max_lag,
            query_cost,
            plans: reader.map(|model| model.plans.clone()).unwrap_or_default(),
            publication: reader.map(|model| model.publication.clone()),
            cache_epoch: Default::default(),
            saved_rebuild: Default::default(),
            completed_pending: Default::default(),
            configuration: RefCell::new(None),
            input_snapshot: RefCell::new(None),
            transaction: RefCell::new(None),
            read_transaction: RefCell::new(None),
            project: RefCell::new(None),
            commits: Default::default(),
            commit_ns: Default::default(),
            input_conflict: Default::default(),
            conflict_reason: Default::default(),
            changed: Default::default(),
            row_writes: Default::default(),
            cell_creations: Default::default(),
            committed_writes: Default::default(),
            committed_tables: Default::default(),
            cell_deletions: Default::default(),
            row_write_bytes: Default::default(),
            command_inputs: Default::default(),
            module_inputs: Default::default(),
            module_wave: Default::default(),
            loaded_sources: Default::default(),
            file_cache: Default::default(),
            source_analysis: Default::default(),
            position_cache: Default::default(),
            write_transactions: Default::default(),
        });
        store
    }
    fn initialize_schema(&self) -> Result<()> {
        let existing = if let Some(tx) = self.read_transaction.borrow().as_ref() {
            match tx.open_table(META) {
                Ok(meta) => meta
                    .get("project")
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|bytes| decode::<Project>(bytes.value()).ok()),
                Err(redb::TableError::TableDoesNotExist(_)) => None,
                Err(error) => return Err(crate::CoreError::Storage(error.to_string())),
            }
        } else {
            None
        };
        if let Some(project) = &existing {
            if project.as_ref().is_some_and(|p| {
                p.schema_version == SCHEMA_VERSION
                    && p.codec_hash == codec_hash()
                    && (p.engine_hash.is_empty() || p.engine_hash == crate::ENGINE_HASH)
            }) {
                return Ok(());
            }
            // architecture.md §8.2 and migration-plan.md §0 require a full
            // disposable-cache reset on schema incompatibility. The previous
            // registry reset already discarded every registered table, including
            // files, Cells and Names. Enumerating also drops removed tables.
            // Source files on disk are never touched; startup records them anew.
            self.read_transaction.borrow_mut().take();
            let database = self.database.borrow();
            let raw = database
                .as_ref()
                .ok_or("semantic database is closed")?
                .begin_write()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let normal = raw
                .list_tables()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .collect::<Vec<_>>();
            let multi = raw
                .list_multimap_tables()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .collect::<Vec<_>>();
            for table in multi {
                raw.delete_multimap_table(table)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            for table in normal {
                raw.delete_table(table)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            raw.commit()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            drop(database);
            self.begin()?;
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
                    storage_revision: 0,
                    semantic_revision: 0,
                    sdk_semantics_hash: String::new(),
                    database_id,
                    root: String::new(),
                    engine_hash: String::new(),
                    input_tree_hash: String::new(),
                })?;
                meta.insert("project", bytes.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            macro_rules! normal {
                ($table:expr) => {
                    tx.open_table($table)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                };
            }
            macro_rules! multi {
                ($table:expr) => {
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
        if self.transaction.borrow().is_some() || self.read_transaction.borrow().is_some() {
            return Err("storage command already active".into());
        }
        *self.read_transaction.borrow_mut() = Some(ReadTransaction(std::sync::Arc::new(
            self.database
                .borrow()
                .as_ref()
                .ok_or("semantic database is closed")?
                .begin_read()
                .map_err(storage_error)?,
        )));
        self.remember_revision();
        Ok(())
    }
    fn remember_revision(&self) {
        crate::interrupt::observe_cells(|trace| {
            trace.before.get_or_insert_with(|| self.graph.borrow().clone());
        });
        *self.graph_at_begin.borrow_mut() = Some((
            self.graph.borrow().clone(),
            self.revision_index.borrow().clone(),
        ));
    }
    fn promote_write(&self) -> Result<()> {
        if self.transaction.borrow().is_some() {
            return Ok(());
        }
        if self.read_transaction.borrow_mut().take().is_none() {
            return Err("graph write outside a storage command".into());
        }
        let mut transaction = WriteTransaction::staged(
            self.database
                .borrow()
                .as_ref()
                .ok_or("semantic database is closed")?
                .clone(),
        )?;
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
    /// File scope names use a canonical path relative to this store's project.
    /// The path selects mutable scope facts; it is not a nominal declaration key.
    pub(crate) fn canonical_file_path(&self, path: &str) -> String {
        let root = self
            .configuration
            .borrow()
            .as_ref()
            .map(|(root, _)| root.clone())
            .or_else(|| {
                self.project
                    .borrow()
                    .as_ref()
                    .map(|project| project.root.clone())
            });
        canonical_project_path(path, root.as_deref())
    }
    /// SQL diagnostics name declarations in the project, without exposing
    /// implementation locations in the selected SDK.
    pub(crate) fn diagnostic_place(&self, place: &DeclarationLocation) -> Option<String> {
        let path = self.canonical_file_path(&place.path);
        if Path::new(&path).is_absolute()
            || path.starts_with("lua/typeql/")
            || path.starts_with("typeql/")
        {
            None
        } else {
            Some(format!("{path}:{}", place.line))
        }
    }

    /// Module namespaces are relative to the model, independent of checkout and
    /// source positions. The call site's module owns its nominal declarations.
    pub(crate) fn module_namespace(&self, path: &str) -> String {
        let normalized = path.replace('\\', "/");
        let normalized = normalized
            .split_once("/lua/typeql/")
            .map(|(_, suffix)| format!("typeql/{suffix}"))
            .unwrap_or(normalized);
        let root = self
            .configuration
            .borrow()
            .as_ref()
            .map(|(root, _)| root.clone())
            .or_else(|| {
                self.project
                    .borrow()
                    .as_ref()
                    .map(|project| project.root.clone())
            });
        let relative = root
            .as_ref()
            .and_then(|root| Path::new(&normalized).strip_prefix(root).ok())
            .unwrap_or_else(|| Path::new(&normalized));
        let relative = relative.to_string_lossy();
        let relative = relative.strip_prefix("./").unwrap_or(&relative);
        typeql_protocol::lua::saved_module_name(relative)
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

    pub(crate) fn commit(&self) -> Result<()> {
        self.commit_with(|| ())
    }

    pub(crate) fn commit_with<T>(&self, inspect: impl FnOnce() -> T) -> Result<T> {
        let result = self.commit_unit(inspect);
        if result.is_err() {
            self.abort()?;
        } else {
            self.graph_at_begin.borrow_mut().take();
        }
        result
    }

    fn commit_unit<T>(&self, inspect: impl FnOnce() -> T) -> Result<T> {
        self.validate_command_inputs()?;
        if !self.changed.get() {
            let inspection = inspect();
            if let Some(tx) = self.transaction.borrow_mut().take() {
                tx.abort()
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            self.read_transaction.borrow_mut().take();
            self.project.borrow_mut().take();
            return Ok(inspection);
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
        if let Some(tx) = self.transaction.borrow_mut().as_mut() {
            tx.complete_pending(self.completed_pending.take());
        }
        let (writes, deletions) = self
            .transaction
            .borrow()
            .as_ref()
            .map(WriteTransaction::staged_counts)
            .unwrap_or_default();
        *self.committed_tables.borrow_mut() = self
            .transaction
            .borrow()
            .as_ref()
            .map(WriteTransaction::staged_tables)
            .unwrap_or_default();
        self.committed_writes.set(writes);
        self.cell_deletions.set(deletions);
        let inspection = inspect();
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
        Ok(inspection)
    }

    pub(crate) fn commit_stats(&self, stats: &mut StorageStats) {
        stats.commits = self.commits.get();
        stats.durable_commit_ns = self.commit_ns.get();
    }
    pub(crate) fn abort_unit_names(&self) {
        let mut current = self.name_draft.borrow_mut();
        if let Some(draft) = current.as_mut().filter(|draft| draft.wave) {
            draft.depth = 1;
        } else {
            current.take();
        }
    }
    pub(crate) fn abort(&self) -> Result<()> {
        if let Some((graph, index)) = self.graph_at_begin.borrow_mut().take() {
            *self.graph.borrow_mut() = graph;
            *self.revision_index.borrow_mut() = index;
        }
        self.saved_name_owner.borrow_mut().take();
        self.name_draft.borrow_mut().take();
        self.completed_pending.borrow_mut().clear();
        self.cell_garbage.borrow_mut().clear();
        self.call_frames.borrow_mut().clear();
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
        self.promote_write()?;
        let transaction = self.transaction.borrow();
        let transaction = transaction
            .as_ref()
            .ok_or("graph access outside a storage command")?;
        let before = transaction.write_epoch();
        let result = f(transaction);
        if before != transaction.write_epoch() {
            self.cache_epoch.set(self.cache_epoch.get().wrapping_add(1));
        }
        result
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
    pub(crate) fn stats(&self) -> StorageStats {
        let (writes, deleted) = self
            .transaction
            .borrow()
            .as_ref()
            .map(WriteTransaction::staged_counts)
            .unwrap_or((self.committed_writes.get(), self.cell_deletions.get()));
        let write_tables = self
            .transaction
            .borrow()
            .as_ref()
            .map(WriteTransaction::staged_tables)
            .unwrap_or_else(|| self.committed_tables.borrow().clone());
        StorageStats {
            write_tables,
            record_write_bytes: self.row_write_bytes.get(),
            object_writes: self.row_writes.get(),
            cells_created: self.cell_creations.get(),
            writes,
            cells_deleted: deleted,
            commits: self.commits.get(),
            write_transactions: self.write_transactions.get(),
            durable_commit_ns: self.commit_ns.get(),
        }
    }
    fn input_files(&self) -> Result<Vec<FileRecord>> {
        read!(self, tx, {
            tx.open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (_, value) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let input: FileRecord = decode(value.value())?;
                    // Inventory readers need hashes and paths only. Load the
                    // source row separately when its active bytes changed.
                    Ok(FileRecord {
                        path: input.path,
                        disk_hash: input.disk_hash,
                        active_hash: input.active_hash,
                        semantic_hash: input.semantic_hash,
                        constructor: None,
                        source: None,
                        locations_source: None,
                        syntax: vec![],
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
    fn current_input(&self, path: &Path) -> Result<crate::inputs::File> {
        let root = self.input_snapshot.borrow().as_ref().map(|s| s.root.clone());
        let cached = self
            .input_snapshot
            .borrow()
            .as_ref()
            .and_then(|s| s.files.get(path))
            .filter(|f| f.unchanged_in(path, root.as_deref()))
            .cloned();
        if let Some(file) = cached {
            return Ok(file);
        }
        let file = crate::inputs::File::read(path, root.as_deref())?;
        if let Some(snapshot) = self.input_snapshot.borrow_mut().as_mut() {
            snapshot.files.insert(path.to_owned(), file.clone());
        }
        Ok(file)
    }
    pub(crate) fn validate_command_inputs(&self) -> Result<()> {
        if !self.saved_rebuild.get() {
            self.validate_inputs()?;
        }
        if self.input_conflict.get() {
            return Err(crate::CoreError::InputConflict(format!(
                "source changed during a semantic command; restart its owner ({})",
                self.conflict_reason
                    .borrow()
                    .as_deref()
                    .unwrap_or("inputs changed")
            )));
        }
        Ok(())
    }

    fn validate_inputs(&self) -> Result<()> {
        self.ensure_project()?;
        let mut file_changed = false;
        for path in self.command_inputs.borrow().iter() {
            let input: Option<FileRecord> = read!(self, tx, {
                let table = tx
                    .open_table(FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                table
                    .get(path.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|row| decode(row.value()))
                    .transpose()
            })?;
            let Some(input) = input else { continue };
            let actual = self.current_input(Path::new(&input.path))?;
            if actual.semantic_hash.as_ref().or(actual.hash.as_ref())
                != input.semantic_hash.as_ref()
            {
                file_changed = true;
                *self.conflict_reason.borrow_mut() = Some(input.path);
            }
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
        if file_changed || engine_changed {
            if engine_changed {
                *self.conflict_reason.borrow_mut() = Some("SDK engine changed".into());
            }
            self.input_conflict.set(true);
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
        let incompatible = {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            if !root.is_empty() && !project.root.is_empty() && project.root != root {
                return Err(crate::CoreError::Storage(
                    "semantic database belongs to another project".into(),
                ));
            }
            !project.input_tree_hash.is_empty() && project.input_tree_hash != input_tree_hash
        };
        if incompatible && std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            eprintln!(
                "typeql-storage: reset schema={} codec={} layout={} engine={}",
                project.schema_version != SCHEMA_VERSION,
                project.codec_hash != codec_hash(),
                project.input_tree_hash != input_tree_hash,
                !engine_hash.is_empty()
                    && !project.engine_hash.is_empty()
                    && project.engine_hash != engine_hash
            );
        }
        let policy_changed = !engine_hash.is_empty()
            && self.project.borrow().as_ref().unwrap().engine_hash != engine_hash;
        let mut changed = incompatible;
        let mut source_changed = false;
        let mut file_updates = Vec::new();
        let mut current = Vec::new();
        for header in files {
            let hash = snapshot.hash(Path::new(&header.path)).map(str::to_owned);
            let active_hash = hash.clone();
            if active_hash == header.active_hash && hash == header.disk_hash && !policy_changed {
                current.push(header);
                continue;
            }
            let mut file = self
                .source_record(&header.path)?
                .ok_or("missing changed source row")?;
            let before = file.clone();
            let source = self.lua_source(
                &file.path,
                Some(&snapshot.root),
                active_hash.as_deref(),
                Some(&file),
            )?;
            let semantic_tokens = (active_hash != file.active_hash)
                .then(|| {
                    source
                        .as_deref()
                        .and_then(typeql_protocol::lua::Tokens::parse)
                })
                .flatten();
            let semantic_hash = if active_hash == file.active_hash {
                file.semantic_hash.clone()
            } else {
                source
                    .as_deref()
                    .map(|text| {
                        semantic_tokens
                            .as_ref()
                            .map(|tokens| tokens.hash.clone())
                            .unwrap_or_else(|| typeql_protocol::lua::invalid_fingerprint(text))
                    })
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
                    self.update_source_regions(&file, source.as_deref())?;
                    source_changed = true;
                } else if !artifact {
                    changed = true;
                }
                file.locations_source = source.clone();
            }
            if file.semantic_hash == semantic_hash && source != file.source {
                self.refresh_name_documentation(
                    &file,
                    source.as_deref(),
                    semantic_tokens.as_ref(),
                )?;
            }
            file.disk_hash = hash;
            file.active_hash = active_hash;
            file.semantic_hash = semantic_hash;
            if source != file.source || policy_changed && !file.syntax.is_empty() {
                file.syntax = if semantic_tokens.is_some() {
                    Vec::new()
                } else {
                    source
                        .as_deref()
                        .map(typeql_protocol::lua::syntax_errors)
                        .unwrap_or_default()
                };
            }
            if source != file.source || policy_changed {
                file.constructor = None;
            }
            file.source = source;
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
        // Record previously unseen saved inputs in the wave before Lua runs.
        // These are file records, not module roots or lexical publications.
        if self.saved_rebuild.get() {
            for path in self.saved_files()?.pending()?.keys() {
                if self.source_record(path)?.is_none() {
                    self.file(path)?;
                }
            }
        }
        if !file_updates.is_empty() {
            self.write(|tx| {
                let mut table = tx
                    .open_table(FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for file in &file_updates {
                    table
                        .insert(file.path.as_str(), encode(file)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                Ok(())
            })?;
            self.changed.set(true);
        }
        if source_changed || changed {
            self.project
                .borrow_mut()
                .as_mut()
                .unwrap()
                .semantic_revision += 1;
            self.changed.set(true);
        }
        {
            let mut project = self.project.borrow_mut();
            let project = project.as_mut().unwrap();
            if changed
                || project.input_tree_hash != input_tree_hash
                || !root.is_empty() && project.root != root
                || !engine_hash.is_empty() && project.engine_hash != engine_hash
            {
                self.changed.set(true);
            }
            project.input_tree_hash = input_tree_hash;
            project.sdk_semantics_hash = sdk_semantics_hash;
            if !root.is_empty() {
                project.root = root.into();
            }
            if !engine_hash.is_empty() {
                project.engine_hash = engine_hash.into();
            }
        }
        // Descriptor changes affect module resolution even when Lua text did
        // not change. Missing optional descriptors are tracked as absent inputs.
        if !root.is_empty() {
            for name in ["typeql.json", "typeql.local.json", "typeql.lock"] {
                self.file(&Path::new(root).join(name).to_string_lossy())?;
            }
        }
        // Source preparation records code versions; the saved builder drives
        // execution and immutable Cell/Name substitution on its next request.
        Ok(())
    }
    fn observe_file(&self, path: &str) {
        self.command_inputs.borrow_mut().insert(path.into());
    }
    fn lua_source(
        &self,
        path: &str,
        root: Option<&Path>,
        hash: Option<&str>,
        old: Option<&FileRecord>,
    ) -> Result<Option<String>> {
        let Some(expected) = hash.filter(|_| Path::new(path).extension().is_some_and(|e| e == "lua")) else {
            return Ok(None);
        };
        if let Some(file) = old.filter(|file| file.active_hash.as_deref() == hash) {
            return Ok(file.source.clone());
        }
        // The scan and this read are separate. Bind the exact bytes we parse
        // to the accepted digest, including during saved rebuilds.
        let read = || -> Result<Option<String>> {
            let mut bytes = Vec::new();
            if let Some(mut input) =
                crate::inputs::open_input(Path::new(path), root).map_err(storage_error)?
            {
                input.read_to_end(&mut bytes).map_err(storage_error)?;
                if format!("{:x}", Sha256::digest(&bytes)) == expected {
                    return Ok(String::from_utf8(bytes).ok());
                }
            }
            Err(crate::CoreError::InputConflict(format!(
                "source changed while loading {path}"
            )))
        };
        read().inspect_err(|_| {
            self.input_conflict.set(true);
            *self.conflict_reason.borrow_mut() = Some(path.to_owned());
            if let Some(snapshot) = self.input_snapshot.borrow_mut().as_mut() {
                snapshot.files.remove(Path::new(path));
            }
        })
    }
    fn file(&self, path: &str) -> Result<()> {
        let path = std::path::absolute(path)
            .unwrap_or_else(|_| Path::new(path).to_owned())
            .to_string_lossy()
            .into_owned();
        let root = self.input_snapshot.borrow().as_ref().map(|s| s.root.clone());
        {
            let cached = self.file_cache.borrow().contains(&path);
            let unchanged = self
                .input_snapshot
                .borrow()
                .as_ref()
                .and_then(|snapshot| snapshot.files.get(Path::new(&path)))
                .is_some_and(|file| file.unchanged_in(Path::new(&path), root.as_deref()));
            if cached && unchanged {
                self.observe_file(&path);
                return Ok(());
            }
        }
        let old = self.source_record(&path)?;
        self.observe_file(&path);
        if self.saved_rebuild.get() && old.is_some() {
            self.file_cache.borrow_mut().insert(path);
            return Ok(());
        }
        let cached = self
            .input_snapshot
            .borrow()
            .as_ref()
            .and_then(|snapshot| snapshot.files.get(Path::new(&path)))
            .filter(|file| file.unchanged_in(Path::new(&path), root.as_deref()))
            .cloned();
        let input = match cached {
            Some(input) => input,
            None => crate::inputs::File::read(Path::new(&path), root.as_deref())?,
        };
        let disk_hash = input.hash.clone();
        if let Some(snapshot) = self.input_snapshot.borrow_mut().as_mut() {
            snapshot.files.insert(Path::new(&path).to_owned(), input);
        }
        let active_hash = disk_hash.clone();
        if old
            .as_ref()
            .is_some_and(|file| file.disk_hash == disk_hash && file.active_hash == active_hash)
        {
            self.ensure_project()?;
            self.file_cache.borrow_mut().insert(path);
            return Ok(());
        }
        let source = self.lua_source(&path, root.as_deref(), active_hash.as_deref(), old.as_ref())?;
        let (semantic_hash, syntax) =
            if let Some(file) = old.as_ref().filter(|file| file.active_hash == active_hash) {
                (file.semantic_hash.clone(), file.syntax.clone())
            } else if let Some(source) = source.as_deref() {
                match typeql_protocol::lua::Tokens::parse(source) {
                    Some(tokens) => (Some(tokens.hash), Vec::new()),
                    None => (
                        Some(typeql_protocol::lua::invalid_fingerprint(source)),
                        typeql_protocol::lua::syntax_errors(source),
                    ),
                }
            } else {
                (active_hash.clone(), Vec::new())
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
        let file = FileRecord {
            path: path.clone(),
            disk_hash,
            active_hash,
            semantic_hash,
            constructor: None,
            locations_source: old
                .as_ref()
                .and_then(|file| file.locations_source.clone())
                .or_else(|| source.clone()),
            syntax,
            source,
        };
        self.changed.set(true);
        self.write(|tx| {
            tx.open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(path.as_str(), encode(&file)?.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        self.file_cache.borrow_mut().insert(path);
        Ok(())
    }
    pub(crate) fn runtime_source(&self, path: String, source: String) {
        self.loaded_sources.borrow_mut().insert(path, source);
        self.position_cache.borrow_mut().clear();
    }

    pub(crate) fn input_versions(
        &self,
    ) -> Result<std::collections::BTreeMap<String, Option<String>>> {
        Ok(self
            .input_files()?
            .into_iter()
            .map(|file| (file.path, file.active_hash))
            .collect())
    }

    /// Identify the saved build independently of the local revision counter
    /// and checkout path. The layout hash covers the selected SDK's Lua code.
    pub(crate) fn saved_build(&self) -> Result<String> {
        let project = self.project.borrow();
        let project = project.as_ref().ok_or("missing saved project")?;
        let mut sources = BTreeMap::new();
        for (path, hash) in self.input_versions()? {
            let Some(hash) = hash else { continue };
            if let Ok(relative) = Path::new(&path).strip_prefix(&project.root) {
                sources.insert(relative.to_path_buf(), hash);
            }
        }
        let key = canonical_key(&(
            "saved_build_v1",
            crate::ENGINE_HASH,
            &project.input_tree_hash,
            sources,
        ))?;
        Ok(format!("{:x}", Sha256::digest(key)))
    }

    pub(crate) fn observe_loaded_file(&self, path: &str, source: Option<&str>) -> Result<()> {
        self.file(path)?;
        let Some(source) = source else { return Ok(()) };
        let file = self.source_record(path)?.ok_or("missing module source")?;
        if self
            .loaded_sources
            .borrow()
            .get(&file.path)
            .is_some_and(|previous| previous == source)
        {
            return Ok(());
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
        self.runtime_source(file.path, source.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// Saved notifications have no parser, Lua executor or semantic command.
#[derive(Clone)]
pub struct SavedFiles {
    database: std::sync::Arc<Database>,
    project_root: Option<PathBuf>,
}
impl SavedFiles {
    pub fn with_project_root(mut self, root: PathBuf) -> Self {
        self.project_root = Some(root);
        self
    }

    pub fn is_tracked(&self, path: &Path) -> Result<bool> {
        let tx = self
            .database
            .begin_read()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let table = tx
            .open_table(FILES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let found = table
            .get(path.to_string_lossy().as_ref())
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .is_some();
        Ok(found)
    }
    pub fn record(&self, path: &Path, active: Option<&Option<String>>) -> Result<()> {
        self.record_all([(path, active)])
    }
    /// Record saved paths (hash only, no parse or Lua) in one write transaction.
    pub fn record_all<'a>(
        &self,
        paths: impl IntoIterator<Item = (&'a Path, Option<&'a Option<String>>)>,
    ) -> Result<()> {
        let tx = self
            .database
            .begin_write()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        for (path, active) in paths {
            self.record_in(&tx, path, active)?;
        }
        tx.commit()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))
    }
    fn record_in(
        &self,
        tx: &redb::WriteTransaction,
        path: &Path,
        active: Option<&Option<String>>,
    ) -> Result<()> {
        use redb::ReadableTable;
        let hash = match crate::inputs::open_input(path, self.project_root.as_deref())
            .map_err(storage_error)?
        {
            Some(mut input) => {
                let mut bytes = Vec::new();
                input.read_to_end(&mut bytes).map_err(storage_error)?;
                Some(format!("{:x}", Sha256::digest(bytes)))
            }
            None => None,
        };
        let path = path.to_string_lossy();
        let old = (|| -> Result<Option<String>> {
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let result = files
                .get(path.as_ref())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|value| decode::<FileRecord>(value.value()).map(|file| file.disk_hash))
                .transpose()
                .map(Option::flatten);
            result
        })()?;
        {
            let mut pending = tx
                .open_table(FILE_PENDING)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if old == hash && active.is_none_or(|active| *active == hash) {
                pending
                    .remove(path.as_ref())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            } else {
                pending
                    .insert(path.as_ref(), encode(&hash)?.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
        }
        Ok(())
    }
    pub fn clear_redundant_pending(&self) -> Result<()> {
        use redb::ReadableTable;
        let tx = self
            .database
            .begin_write()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        {
            let files = tx
                .open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut pending = tx
                .open_table(FILE_PENDING)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let rows = pending
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| {
                    let (path, hash) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok((
                        path.value().to_owned(),
                        decode::<Option<String>>(hash.value())?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            for (path, hash) in rows {
                let committed = files
                    .get(path.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|file| decode::<FileRecord>(file.value()).map(|file| file.disk_hash))
                    .transpose()?
                    .flatten();
                if hash == committed {
                    pending
                        .remove(path.as_str())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
            }
        }
        tx.commit()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))
    }
    pub fn pending(&self) -> Result<std::collections::BTreeMap<String, Option<String>>> {
        use redb::ReadableTable;
        let tx = self
            .database
            .begin_read()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let table = match tx.open_table(FILE_PENDING) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Default::default()),
            Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
        };
        table
            .iter()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .map(|row| {
                let (k, v) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok((k.value().into(), decode(v.value())?))
            })
            .collect()
    }
    pub fn paths(&self) -> Result<Vec<String>> {
        use redb::ReadableTable;
        let tx = self
            .database
            .begin_read()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let table = tx
            .open_table(FILES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        table
            .iter()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .map(|row| {
                row.map(|(k, _)| k.value().into())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))
            })
            .collect()
    }
    pub fn revision(&self) -> Result<u64> {
        let tx = self
            .database
            .begin_read()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let table = tx
            .open_table(META)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let value = table.get("saved_revision").map_err(storage_error)?;
        decode_saved_revision(value.as_ref().map(|value| value.value()))
    }
}

fn decode_saved_revision(value: Option<&[u8]>) -> Result<u64> {
    value
        .map(decode)
        .transpose()
        .map(|revision| revision.unwrap_or(0))
}

impl Store {
    pub(crate) fn saved_revision(&self) -> Result<u64> {
        read!(self, tx, {
            let table = tx.open_table(META).map_err(storage_error)?;
            let value = table.get("saved_revision").map_err(storage_error)?;
            decode_saved_revision(value.as_ref().map(|value| value.value()))
        })
    }

    pub(crate) fn saved_files(&self) -> Result<SavedFiles> {
        Ok(SavedFiles {
            database: self
                .database
                .borrow()
                .as_ref()
                .ok_or("database closed")?
                .clone(),
            project_root: None,
        })
    }
    pub(crate) fn complete_saved(
        &self,
        pending: &std::collections::BTreeMap<String, Option<String>>,
    ) -> Result<u64> {
        let revision = self.saved_files()?.revision()? + 1;
        // Pending entries are compared at final publication, after saves that arrived while Lua ran.
        self.write(|tx| {
            let mut meta = tx
                .open_table(META)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            meta.insert("saved_revision", encode(&revision)?.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
        *self.completed_pending.borrow_mut() = pending.clone();
        self.changed.set(true);
        Ok(revision)
    }
}

/// Common project-relative path address for file scopes and file namespaces.
pub(crate) fn canonical_project_path(path: &str, root: Option<&str>) -> String {
    let path = path.trim_start_matches('@').replace('\\', "/");
    let root = root.map(|root| root.replace('\\', "/"));
    let relative = root
        .as_ref()
        .and_then(|root| Path::new(&path).strip_prefix(root).ok())
        .unwrap_or_else(|| Path::new(&path));
    relative
        .to_string_lossy()
        .trim_start_matches("./")
        .to_owned()
}

//! Canonical graph tables and transactional execution inputs.
use redb::{Database, MultimapTableDefinition, ReadableDatabase, TableDefinition};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashSet},
    path::Path,
    rc::Rc,
};
#[macro_use]
mod tables;
mod calls;
pub(crate) mod bindings;
mod cells;
pub use cells::{CellId, Input as CellInput, NameKey as CellNameKey};
pub(crate) use cells::operation as cell_operation;
pub(crate) use cells::{Formula as CellFormula, Name as CellName, Wave as CellWave};
#[cfg(test)]
pub(crate) use cells::User as CellUser;
pub(crate) use cells::{
    PROJECT_NAMESPACES,
};
mod modules;
mod ordered;
mod source;
mod staging;
mod transaction;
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
    pub(crate) fn saved_source(&self, path: &str) -> Result<serde_json::Value> {
        let file = self
            .source_record(path)?
            .ok_or("saved source is not recorded")?;
        let model = self.query_input_counts(path)?["modules"]
            .as_u64()
            .unwrap_or(0)
            > 0;
        Ok(
            serde_json::json!({"source_hash":file.active_hash,"syntax":file.syntax,"model":model,"revision":self.saved_files()?.revision()?}),
        )
    }
    pub(crate) fn query_input_counts(&self, path: &str) -> Result<serde_json::Value> {
        let modules = self.module_inventory()?.into_iter().filter(|module| module.path == path).count();
        Ok(serde_json::json!({"modules":modules,"scopes":usize::from(self.cell_name(crate::scope::FILE_SCOPES, &self.canonical_file_path(path))?.is_some())}))
    }

pub(crate) fn read_revision(&self) -> u64 {
        self.project
            .borrow()
            .as_ref()
            .map_or(0, |p| p.storage_revision)
    }
    #[cfg(test)]
    pub(crate) fn semantic_revision(&self) -> u64 {
        self.project
            .borrow()
            .as_ref()
            .map_or(0, |p| p.semantic_revision)
    }
}
/// Bump when a persisted row codec or index meaning changes.
const SCHEMA_VERSION: u32 = 50; // Typed formula operation rows.
/// Bump when inference or published semantic-read rules change, independently of executable builds.
pub(crate) const SEMANTICS_VERSION: u32 = 24; // Prove registration on exact metric domains.
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const FILE_PENDING: TableDefinition<&str, &[u8]> = TableDefinition::new("files.pending");
const FILES: TableDefinition<&str, &[u8]> = TableDefinition::new("files");

#[derive(Clone, Serialize, Deserialize)]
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
    environment: std::collections::BTreeMap<String, Option<String>>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct FileRecord {
    path: String,
    disk_hash: Option<String>,
    active_hash: Option<String>,
    #[serde(default)]
    semantic_hash: Option<String>,
    #[serde(default)]
    // Only code consumers prepare this source-version analysis; engine changes invalidate it.
    constructor: Option<typeql_protocol::lua::ModulePolicy>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    locations_source: Option<String>,
    #[serde(default)]
    syntax: Vec<typeql_protocol::lua::SyntaxError>,
    revision: u64,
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
/// Literal/transport JSON maps are ordered by the core's serde_json contract.
pub(crate) fn canonical_key<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    encode(value)
}

pub(crate) struct Store {
    name_draft: RefCell<Option<cells::NameDraft>>,
    // Transaction-local candidates, never an additional persisted reverse index.
    cell_garbage: RefCell<BTreeSet<CellId>>,
    saved_name_owner: RefCell<Option<(String, bool)>>,
    call_frames: RefCell<Vec<calls::Frame>>,
    pub(crate) explicit_inputs: RefCell<Option<crate::EngineInputs>>,
    pub(crate) database_opens: std::cell::Cell<u64>,
    database: RefCell<Option<std::sync::Arc<Database>>>,
    read_only: bool,
    pub(crate) cache_epoch: std::cell::Cell<u64>,
    pub(crate) saved_rebuild: std::cell::Cell<bool>,
    completed_pending: RefCell<std::collections::BTreeMap<String, Option<String>>>,
    shared_path: Option<std::path::PathBuf>,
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
    command_environment: RefCell<HashSet<String>>,
    module_inputs: RefCell<std::collections::BTreeMap<String, modules::CodeInputs>>,
    command_bytes: RefCell<std::collections::BTreeMap<String, Option<String>>>,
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
    fn model_generation(&self) -> Result<String> {
        Ok(format!(
            "{}:{}",
            crate::ENGINE_HASH,
            self.saved_files()?.revision()?
        ))
    }

    pub(crate) fn reset_request(&self) {
        self.name_draft.borrow_mut().take();
        self.cell_garbage.borrow_mut().clear();
        self.call_frames.borrow_mut().clear();
        self.command_inputs.borrow_mut().clear();
        self.command_environment.borrow_mut().clear();
        self.module_inputs.borrow_mut().clear();
        self.command_bytes.borrow_mut().clear();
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
            explorer: None,
            configuration: self.configuration.borrow().clone(),
        })
    }
    pub(crate) fn reader(model: &crate::PublishedModel) -> Result<Rc<Self>> {
        let store = Self::state(model.database.clone(), None, true);
        *store.configuration.borrow_mut() = model.configuration.clone();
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
            cell_garbage: Default::default(),
            saved_name_owner: Default::default(),
            call_frames: Default::default(),
            explicit_inputs: RefCell::new(None),
            database_opens: std::cell::Cell::new(1),
            database: RefCell::new(Some(database)),
            read_only,
            cache_epoch: Default::default(),
            saved_rebuild: Default::default(),
            completed_pending: Default::default(),
            shared_path,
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
            command_environment: Default::default(),
            module_inputs: Default::default(),
            command_bytes: Default::default(),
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
            let raw = database.as_ref().ok_or("semantic database is closed")?
                .begin_write().map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let normal = raw.list_tables().map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .collect::<Vec<_>>();
            let multi = raw.list_multimap_tables().map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .collect::<Vec<_>>();
            for table in multi { raw.delete_multimap_table(table).map_err(|e| crate::CoreError::Storage(e.to_string()))?; }
            for table in normal { raw.delete_table(table).map_err(|e| crate::CoreError::Storage(e.to_string()))?; }
            raw.commit().map_err(|e| crate::CoreError::Storage(e.to_string()))?;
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
                    next_id: 1,
                    model_revision: 0,
                    storage_revision: 0,
                    semantic_revision: 0,
                    sdk_semantics_hash: String::new(),
                    database_id,
                    root: String::new(),
                    engine_hash: String::new(),
                    input_tree_hash: String::new(),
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
        if self.transaction.borrow().is_some() || self.read_transaction.borrow().is_some() {
            return Err("storage command already active".into());
        }
        *self.read_transaction.borrow_mut() = Some(ReadTransaction::Disk(
            self.database
                .borrow()
                .as_ref()
                .ok_or("semantic database is closed")?
                .begin_read()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
        ));
        Ok(())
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
    pub(crate) fn canonical_file_path(&self,path:&str)->String {
        let root=self.configuration.borrow().as_ref().map(|(root,_)|root.clone())
            .or_else(||self.project.borrow().as_ref().map(|project|project.root.clone()));
        canonical_project_path(path, root.as_deref())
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

pub(crate) fn commit(&self) -> Result<()> {
        let result = self.commit_unit();
        if result.is_err() {
            self.abort()?;
        }
        result
    }
    fn commit_unit(&self) -> Result<()> {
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
    pub(crate) fn abort_unit_names(&self) {
        let mut current = self.name_draft.borrow_mut();
        if let Some(draft) = current.as_mut().filter(|draft| draft.wave) {
            draft.depth = 1;
        } else {
            current.take();
        }
    }
    pub(crate) fn abort(&self) -> Result<()> {
        self.saved_name_owner.borrow_mut().take();
        self.name_draft.borrow_mut().take();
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
        if self.read_only { return Err("published model is read-only".into()); }
        self.promote_write()?;
        let transaction = self.transaction.borrow();
        let transaction = transaction.as_ref().ok_or("graph access outside a storage command")?;
        let before = transaction.write_epoch();
        let result = f(transaction);
        if before != transaction.write_epoch() { self.cache_epoch.set(self.cache_epoch.get().wrapping_add(1)); }
        result
    }
    #[cfg(test)]
    pub(crate) fn next_id(&self) -> Result<u64> {
        self.ensure_project()?;
        Ok(self.project.borrow().as_ref().unwrap().next_id)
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
        let id = project.next_id;
        project.next_id = id.checked_add(1).ok_or("object ID space exhausted")?;
        self.changed.set(true);
        Ok(id)
    }
    pub(crate) fn inherit_inputs(&self, parent: &Store) {
        *self.configuration.borrow_mut() = parent.configuration.borrow().clone();
        *self.explicit_inputs.borrow_mut() = parent.explicit_inputs.borrow().clone();
        *self.input_snapshot.borrow_mut() = parent.input_snapshot.borrow().clone();
    }

pub(crate) fn stats(&self) -> serde_json::Value {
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
        serde_json::json!({"write_tables":write_tables,"record_write_bytes":self.row_write_bytes.get(),"object_writes":self.row_writes.get(),"cells_created":self.cell_creations.get(),"writes":writes,"cells_deleted":deleted,"commits":self.commits.get(),"write_transactions":self.write_transactions.get(),"durable_commit_ns":self.commit_ns.get()})
    }
    fn input_files(&self) -> Result<Vec<FileRecord>> {
        read!(self, tx, {
            tx.open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (_, value) =
                        entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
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
        Ok(self
            .project
            .borrow()
            .as_ref()
            .unwrap()
            .environment
            .keys()
            .cloned()
            .collect())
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
    /// A cache hit still reads its original inputs. Register them for the
    /// command's commit guard without traversing a module's exported graph.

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
        let policy_changed = hard_reset
            || !engine_hash.is_empty()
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
            let source = if Path::new(&file.path)
                .extension()
                .is_some_and(|e| e == "lua")
            {
                (|| {
                    if file.active_hash == active_hash {
                        file.source.clone()
                    } else {
                        std::fs::read_to_string(&file.path).ok()
                    }
                })()
            } else {
                None
            };
            let semantic_tokens = (active_hash != file.active_hash).then(|| source.as_deref().and_then(typeql_protocol::lua::Tokens::parse)).flatten();
            let semantic_hash = if active_hash == file.active_hash {
                file.semantic_hash.clone()
            } else {
                source
                    .as_deref()
                    .map(|text| semantic_tokens.as_ref().map(|tokens| tokens.hash.clone()).unwrap_or_else(|| typeql_protocol::lua::fingerprint(text)))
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
                self.refresh_name_documentation(&file, source.as_deref(), semantic_tokens.as_ref())?;
            }
            file.disk_hash = hash;
            file.active_hash = active_hash;
            file.semantic_hash = semantic_hash;
            if source != file.source || policy_changed && !file.syntax.is_empty() {
                file.syntax = if semantic_tokens.is_some() { Vec::new() }
                    else { source.as_deref().map(typeql_protocol::lua::syntax_errors).unwrap_or_default() };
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
        if !changed {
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
            if source_changed {
                self.project.borrow_mut().as_mut().unwrap().model_revision += 1;
                self.project
                    .borrow_mut()
                    .as_mut()
                    .unwrap()
                    .semantic_revision += 1;
                self.changed.set(true);
            }
        }
        // New saved files are recorded when execution observes them. Sources
        // already observed above retain their immutable semantic identity.
        if changed {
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
                        table
                            .insert(file.path.as_str(), encode(file)?.as_slice())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    }
                    Ok(())
                })?;
            } else {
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
            }
            let mut project = self.project.borrow_mut();
            let project = project.as_mut().unwrap();
            project.model_revision += 1;
            project.semantic_revision += 1;
            project.environment.clear();
        }
        {
            let mut project = self.project.borrow_mut();
            let project = project.as_mut().unwrap();
            if changed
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
            if !root.is_empty() {
                project.root = root.into();
            }
            if !engine_hash.is_empty() {
                project.engine_hash = engine_hash.into();
            }
        }
        for (name, hash) in environment_updates {
            self.changed.set(true);
            self.project
                .borrow_mut()
                .as_mut()
                .unwrap()
                .environment
                .insert(name, hash);
        }
        for file in current.iter().filter(|file| file.active_hash.is_none() && file.path.ends_with(".lua")) {
            for module in self.module_inventory()? {
                if module.path == file.path { self.delete_module(&module.name)?; }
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
    fn observe_file(&self, path: &str) { self.command_inputs.borrow_mut().insert(path.into()); }
    fn file(&self, path: &str) -> Result<()> {
        let path = std::path::absolute(path)
            .unwrap_or_else(|_| Path::new(path).to_owned())
            .to_string_lossy()
            .into_owned();
        {
            let cached = self.file_cache.borrow().contains(&path);
            let unchanged = self
                .input_snapshot
                .borrow()
                .as_ref()
                .and_then(|snapshot| snapshot.files.get(Path::new(&path)))
                .is_some_and(|file| file.unchanged(Path::new(&path)));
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
        let active_hash = disk_hash.clone();
        if old
            .as_ref()
            .is_some_and(|file| file.disk_hash == disk_hash && file.active_hash == active_hash)
        {
            self.ensure_project()?;
            self.file_cache.borrow_mut().insert(path);
            return Ok(());
        }
        let source = if Path::new(&path).extension().is_some_and(|e| e == "lua") {
            (|| {
                if old
                    .as_ref()
                    .is_some_and(|file| file.active_hash == active_hash)
                {
                    old.as_ref().and_then(|file| file.source.clone())
                } else {
                    std::fs::read_to_string(&path).ok()
                }
            })()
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
        let syntax = source.as_deref().filter(|_| semantic_hash.as_deref().is_some_and(|hash| hash.starts_with("invalid:")))
            .map(typeql_protocol::lua::syntax_errors).unwrap_or_default();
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
            revision,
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
    pub(crate) fn evaluate(&self, request: &serde_json::Value) -> Result<serde_json::Value> {
        use serde_json::json;
        match request["method"].as_str().unwrap_or("") {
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
                }
                Ok(json!(true))
            }
            "module_require" => {
                self.observe_required_module(request["name"].as_str().ok_or("missing required module")?, false)?;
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
            "input_versions" => Ok(json!(self
                .input_files()?
                .into_iter()
                .map(|file| (file.path, file.active_hash))
                .collect::<std::collections::BTreeMap<_, _>>())),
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
                self.record_code_input(modules::CodeInput::Environment(name.into()), hash);
                Ok(json!(true))
            }

            "model_generation" => Ok(json!(self.model_generation()?)),
            "stats" => Ok(self.stats()),
            "meta" => {
                self.ensure_project()?;
                serde_json::to_value(self.project.borrow().as_ref().unwrap())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))
            }
            "file_bytes" | "lua_code_file" => {
                let path = request["path"].as_str().ok_or("missing Lua code input path")?;
                self.file(path)?;
                let file = self.source_record(path)?.ok_or("missing observed code input")?;
                if request["method"] == "file_bytes" {
                    self.command_bytes.borrow_mut().entry(file.path.clone()).or_insert_with(|| file.disk_hash.clone());
                    self.record_code_input(modules::CodeInput::Bytes(file.path), file.disk_hash);
                } else {
                    self.record_code_input(modules::CodeInput::Source(file.path), file.semantic_hash);
                }
                Ok(json!(true))
            }
            "file" => {
                let path = request["path"].as_str().ok_or("missing source path")?;
                self.file(path)?;
                if let Some(source) = request["loaded_source"].as_str() {
                    let file = self.source_record(path)?.ok_or("missing module source")?;
                    if self
                        .loaded_sources
                        .borrow()
                        .get(&file.path)
                        .is_some_and(|previous| previous == source)
                    {
                        return Ok(json!(true));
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
                Ok(json!(true))
            }
            _ => Err("unknown storage operation".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

#[test]
    fn incompatible_schema_discards_unregistered_cache_tables() -> Result<()> {
        use redb::ReadableTable;
        const RETIRED: TableDefinition<u64,u64> = TableDefinition::new("retired.cache");
        let store = Store::memory().unwrap();
        store.abort().unwrap();
        {
            let database = store.database.borrow();
            let raw = database.as_ref().unwrap().begin_write().unwrap();
            {
                let mut meta = raw.open_table(META).unwrap();
                let mut project: Project = decode(meta.get("project").unwrap().unwrap().value()).unwrap();
                project.schema_version = SCHEMA_VERSION - 1;
                meta.insert("project", encode(&project).unwrap().as_slice()).unwrap();
            }
            raw.open_table(RETIRED).unwrap().insert(1,2).unwrap();
            raw.commit().unwrap();
        }
        store.begin().unwrap();
        store.initialize_schema().unwrap();
        read!(store,tx,{
            assert!(matches!(tx.open_table(RETIRED), Err(redb::TableError::TableDoesNotExist(_))));
            Ok(())
        }).unwrap();
        assert!(store.cell_names().unwrap().is_empty());
        assert_eq!(store.next_id().unwrap(),1);
        Ok(())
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
    fn ready_cells_use_read_transactions_and_writes_upgrade_only_when_needed() {
        let store = Store::memory().unwrap();
        let ready = CellFormula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::Boolean(false)), inputs: vec![] };
        let id = store.cell_put(&ready).unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        assert_eq!(store.cell_formula(&id).unwrap().unwrap(), ready);
        assert!(store.transaction.borrow().is_none());
        assert!(store.read_transaction.borrow().is_some());
        store.cell_put(&CellFormula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::Boolean(true)), ..ready }).unwrap();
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
            store
                .prepare(root.to_str().unwrap(), crate::ENGINE_HASH)
                .unwrap();
            id = store.cell_put(&CellFormula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::Integer(1)), inputs: vec![] }).unwrap();
            store.commit().unwrap();
        }
        std::fs::write(root.join("lua/new_module.lua"), "return 2").unwrap();
        {
            let store = Store::open(&path).unwrap();
            store
                .prepare(root.to_str().unwrap(), crate::ENGINE_HASH)
                .unwrap();
            assert!(store.cell_formula(&id).unwrap().is_some());
            assert_eq!(
                store.evaluate(&json!({"method":"meta"})).unwrap()["model_revision"],
                0
            );
            store
                .file(root.join("lua/new_module.lua").to_str().unwrap())
                .unwrap();
            std::fs::write(root.join("lua/new_module.lua"), "return 3").unwrap();
            assert!(store.commit().is_err());
            store.abort().unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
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
        store.file(path.to_str().unwrap()).unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        std::fs::write(&path, "after").unwrap();
        assert!(store.file(path.to_str().unwrap()).is_err());
        assert!(store.commit().is_err());
        store.abort().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn changed_code_refreshes_policy_and_an_incompatible_engine_resets_the_cache() {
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
        let policy = |store: &Store| {
            store
                .code_policy(
                    &mut store
                        .source_record(input.to_str().unwrap())
                        .unwrap()
                        .unwrap(),
                )
                .unwrap()
        };
        let module_policy = |store: &Store| {
            store
                .module_get("policy-test", input.to_str().unwrap())
                .unwrap().policy.unwrap().conservative
        };
        let id;
        {
            let store = Store::open(&database).unwrap();
            store.prepare("test-root", crate::ENGINE_HASH).unwrap();
            store.file(input.to_str().unwrap()).unwrap();
            assert!(store
                .source_record(input.to_str().unwrap())
                .unwrap()
                .unwrap()
                .constructor
                .is_none());
            assert!(policy(&store).conservative.is_empty());
            id = store.cell_put(&CellFormula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::String("previous model".into())), inputs: vec![] }).unwrap();
            store.commit().unwrap();
        }
        std::fs::write(
            &input,
            "module_state=os.getenv('TYPEQL_POLICY_TEST');return module_state",
        )
        .unwrap();
        {
            let store = Store::open(&database).unwrap();
            store.prepare("test-root", crate::ENGINE_HASH).unwrap();
            assert!(store
                .source_record(input.to_str().unwrap())
                .unwrap()
                .unwrap()
                .constructor
                .is_none());
            assert!(!policy(&store).conservative.is_empty());
            let next = store.cell_put(&CellFormula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::String("new model".into())), inputs: vec![] }).unwrap();
            store.commit().unwrap();
            store.begin().unwrap();
            let mut file = store
                .source_record(input.to_str().unwrap())
                .unwrap()
                .unwrap();
            file.constructor = Some(Default::default()); // Stale eligibility from a previous algorithm.
            store
                .write(|tx| {
                    tx.open_table(FILES)
                        .unwrap()
                        .insert(file.path.as_str(), encode(&file)?.as_slice())
                        .unwrap();
                    Ok(())
                })
                .unwrap();
            assert!(
                !module_policy(&store).is_empty(),
                "old code-analysis records must fall back to the active source"
            );
            assert!(store
                .source_record(input.to_str().unwrap())
                .unwrap()
                .unwrap()
                .constructor
                .unwrap()
                .module_conservative
                .is_some());
            store.prepare("test-root", "engine-2").unwrap();
            assert!(
                !module_policy(&store).is_empty(),
                "module eligibility must refresh with the engine"
            );
            assert!(!policy(&store).conservative.is_empty());
            assert!(!policy(&store).module_conservative.unwrap().is_empty());
            assert_eq!(
                store.cell_formula(&next).unwrap().unwrap().operation,
                cell_operation::Operation::Literal(cell_operation::Datum::String("new model".into()))
            );
            assert!(store.prepare("another-root", "engine-2").is_err());
            store.commit().unwrap();
        }
        {
            // Reopening under this binary discards the incompatible engine cache.
            let store = Store::open(&database).unwrap();
            assert!(store.cell_formula(&id).unwrap().is_none());
            assert!(store
                .source_record(input.to_str().unwrap())
                .unwrap()
                .is_none());
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
    fn put_test_type(engine: &crate::Engine, kind: crate::semantic_plan::identity::BuiltinKind) -> CellName {
        use crate::lua_boundary::DimensionInput;
        let cell = engine.with(|| {
            engine.0.module_graph.borrow().syntax_cell(DimensionInput::Builtin { builtin: kind })
        }).unwrap();
        CellName { source: None, cell, metadata: json!({}) }
    }

    fn set_test_imports(engine: &crate::Engine, path: &str, namespaces: &[&str]) {
        use crate::lua_boundary::{DeclarationBatch, ExecutedScope, ImportFact, NameFact, NameUpdate};
        let imports = namespaces.iter().map(|namespace| ImportFact {
            definition: None,
            view: crate::scope::Import { namespace: (*namespace).into(), views: vec![] },
        }).collect();
        engine.name_facts(DeclarationBatch {
            records: vec![NameUpdate {
                store: None,
                seed_sdk: false,
                fact: NameFact::FileScope { path: path.into(), scope: ExecutedScope { imports } },
            }],
            builtin_context: None,
        }, false).unwrap();
    }

    #[test]
    fn aliases_and_ambiguous_imports_use_saved_names_and_survive_rollback() {
        use crate::semantic_plan::identity::BuiltinKind;
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        let first = put_test_type(&engine, BuiltinKind::Number);
        let second = put_test_type(&engine, BuiltinKind::String);
        let store = engine.0.store.clone();
        store.cell_bind("first", "total", &first).unwrap();
        store.cell_bind("first", "amount", &first).unwrap();
        let duplicate = store.cell_bind("first", "total", &second).unwrap_err();
        assert!(duplicate.to_string().contains("duplicate export first.total"), "{duplicate}");
        store.cell_bind("second", "total", &second).unwrap();
        let file = "/virtual/imports.lua";
        set_test_imports(&engine, file, &["first", "second"]);
        engine.command("commit").unwrap();

        let visible = |engine: &crate::Engine, name: &str| {
            engine.with(|| engine.0.module_graph.borrow().visible_types(file)).unwrap()
                .into_iter().filter(|(visible, _, _)| visible == name).count()
        };
        engine.command("begin").unwrap();
        assert_eq!(store.cell_name("second", "total").unwrap().unwrap().cell, second.cell);
        assert_eq!(visible(&engine, "total"), 0);
        assert_eq!(visible(&engine, "amount"), 1);
        assert_eq!(store.cell_name("first", "total").unwrap().unwrap().cell, first.cell);
        assert_eq!(store.cell_name("first", "amount").unwrap().unwrap().cell, first.cell);
        store.cell_bind("first", "discarded", &second).unwrap();
        store.cell_unbind("second", "total").unwrap();
        assert_eq!(visible(&engine, "total"), 1);
        engine.command("abort").unwrap();

        engine.command("begin").unwrap();
        assert!(store.cell_candidates("first", "discarded").unwrap().is_empty());
        assert_eq!(store.cell_name("second", "total").unwrap().unwrap().cell, second.cell);
        assert_eq!(visible(&engine, "total"), 0);
        assert_eq!(store.cell_name("first", "amount").unwrap().unwrap().cell, first.cell);
        engine.command("commit").unwrap();
    }

    #[test]
    fn changed_file_imports_preserve_explicit_local_bindings() {
        use crate::semantic_plan::{identity::BuiltinKind, values::Value as CellValue};
        let mut engine = crate::Engine::memory().unwrap();
        engine.command("begin").unwrap();
        let local = put_test_type(&engine, BuiltinKind::String);
        let imported = put_test_type(&engine, BuiltinKind::Number);
        let store = engine.0.store.clone();
        store.cell_bind("local", "Row", &local).unwrap();
        store.cell_bind("imported", "Row", &imported).unwrap();
        let file = "/virtual/local.lua";
        let scope_name = store.canonical_file_path(file);
        set_test_imports(&engine, file, &[]);
        let before = store.cell_name(crate::scope::FILE_SCOPES, &scope_name).unwrap().unwrap().cell;
        assert_eq!(engine.namespace_names("local", vec![]).unwrap(), ["Row"]);

        set_test_imports(&engine, file, &["imported"]);
        let after = store.cell_name(crate::scope::FILE_SCOPES, &scope_name).unwrap().unwrap().cell;
        assert_ne!(after, before);
        let CellValue::Scope(scope) = store.cell_result_required(&after).unwrap().value else {
            panic!("expected saved file scope");
        };
        assert_eq!(scope.imports, [crate::scope::Import { namespace: "imported".into(), views: vec![] }]);
        assert_eq!(engine.namespace_names("local", vec![]).unwrap(), ["Row"]);
        assert_eq!(store.cell_name("local", "Row").unwrap().unwrap().cell, local.cell);
        engine.command("commit").unwrap();
    }

#[test]
    fn rollback_removes_formulas_names_users_and_refcounts() {
        let store = Store::memory().unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        let input = store.cell_put(&CellFormula { operation: crate::storage::cell_operation::Operation::Fixture("input".into(), crate::storage::cell_operation::Datum::Integer(1)), inputs: vec![] }).unwrap();
        let name = CellNameKey {domain:None, namespace: "test".into(), name: "value".into() };
        let output = store.cell_put(&CellFormula { operation: crate::storage::cell_operation::Operation::Fixture("output".into(), crate::storage::cell_operation::Datum::Null), inputs: vec![CellInput::Cell(input.clone()), CellInput::Name(name.clone())] }).unwrap();
        store.cell_bind("test", "value", &CellName {source:None, cell: output.clone(), metadata: json!({"declared_by":"test"}) }).unwrap();
        assert_eq!(store.cell_refcount(&input).unwrap(), 1);
        assert_eq!(store.cell_refcount(&output).unwrap(), 1);
        assert_eq!(store.name_users(&name).unwrap(), vec![CellUser::Cell(output.clone())]);
        store.abort().unwrap();
        store.begin().unwrap();
        assert!(store.cell_formula(&input).unwrap().is_none());
        assert!(store.cell_formula(&output).unwrap().is_none());
        assert!(store.cell_name("test", "value").unwrap().is_none());
        assert!(store.cell_users(&input).unwrap().is_empty());
        assert!(store.name_users(&name).unwrap().is_empty());
        assert_eq!(store.cell_refcount(&input).unwrap(), 0);
        assert_eq!(store.cell_refcount(&output).unwrap(), 0);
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

/// Saved notifications have no parser, Lua executor or semantic command.
#[derive(Clone)]
pub struct SavedFiles {
    database: std::sync::Arc<Database>,
}
impl SavedFiles {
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
            Self::record_in(&tx, path, active)?;
        }
        tx.commit()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))
    }
    fn record_in(
        tx: &redb::WriteTransaction,
        path: &Path,
        active: Option<&Option<String>>,
    ) -> Result<()> {
        use redb::ReadableTable;
        let path = path.to_string_lossy();
        let hash = match std::fs::read(path.as_ref()) {
            Ok(bytes) => Some(format!("{:x}", Sha256::digest(bytes))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
        };
        let old = (|| -> Result<Option<String>> {
            let files = tx.open_table(FILES).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let result = files.get(path.as_ref()).map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|value| decode::<FileRecord>(value.value()).map(|file| file.disk_hash))
                .transpose().map(Option::flatten);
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
                let committed = files.get(path.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|file| decode::<FileRecord>(file.value()).map(|file| file.disk_hash))
                    .transpose()?.flatten();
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
        table
            .get("saved_revision")
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .map(|v| decode(v.value()))
            .transpose()
            .map(|r| r.unwrap_or(0))
    }
}
impl Store {
    pub(crate) fn saved_files(&self) -> Result<SavedFiles> {
        Ok(SavedFiles {
            database: self
                .database
                .borrow()
                .as_ref()
                .ok_or("database closed")?
                .clone(),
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
    let relative = root.as_ref().and_then(|root| Path::new(&path).strip_prefix(root).ok())
        .unwrap_or_else(|| Path::new(&path));
    relative.to_string_lossy().trim_start_matches("./").to_owned()
}

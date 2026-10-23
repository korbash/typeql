//! Transactional object tables. Decoded records belong to one command only.
use redb::{
    Database, MultimapTableDefinition, ReadTransaction, ReadableDatabase, ReadableMultimapTable,
    ReadableTable, TableDefinition, WriteTransaction,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{borrow::Borrow, cell::RefCell, collections::HashSet, hash::Hash, path::Path, rc::Rc};
mod codec;
mod facade;
mod idle;
pub(crate) use codec::Codec;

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
/// Bump when a persisted row codec or index meaning changes.
const SCHEMA_VERSION: u32 = 4;
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const OBJECTS: TableDefinition<u64, &[u8]> = TableDefinition::new("objects");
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
    Explorer = 14,
    DimensionSource = 15,
    ExplorerPart = 16,
    Definition = 17,
    SourceKey = 32,
}

pub(crate) struct LazyRecord<T> {
    store: Rc<Store>,
    role: Role,
    value: RefCell<Option<T>>,
    dirty: std::cell::Cell<bool>,
}
impl<T: Default + Clone + Codec> LazyRecord<T> {
    pub(crate) fn new(store: Rc<Store>, role: Role) -> Self {
        Self {
            store,
            role,
            value: RefCell::new(None),
            dirty: std::cell::Cell::new(false),
        }
    }
    fn ensure(&self) -> Result<()> {
        if self.value.borrow().is_none() {
            *self.value.borrow_mut() = Some(
                self.store
                    .load_direct(self.role, "current")?
                    .unwrap_or_default(),
            );
        }
        Ok(())
    }
    pub(crate) fn borrow(&self) -> Result<T> {
        if let Some(value) = self.value.borrow().as_ref() {
            return Ok(value.clone());
        }
        Ok(self
            .store
            .load_direct(self.role, "current")?
            .unwrap_or_default())
    }
    pub(crate) fn borrow_mut(&self) -> Result<std::cell::RefMut<'_, T>> {
        self.ensure()?;
        Ok(std::cell::RefMut::map(self.value.borrow_mut(), |v| {
            v.as_mut().unwrap()
        }))
    }
    pub(crate) fn changed(&self) {
        self.dirty.set(true);
    }
    pub(crate) fn is_changed(&self) -> bool {
        self.dirty.get()
    }
    pub(crate) fn flush(&self) -> Result<()> {
        if self.dirty.get() {
            if let Some(value) = self.value.borrow().as_ref() {
                self.store.save(self.role, &"current", value)?;
            }
        }
        self.dirty.set(false);
        Ok(())
    }
    pub(crate) fn clear_decoded(&self) {
        *self.value.borrow_mut() = None;
        self.dirty.set(false);
    }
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
                | Self::ExplorerPart
                | Self::Definition
        )
    }
    fn kind(self) -> ObjectKind {
        match self {
            Self::Expression => ObjectKind::Expression,
            Self::Metric | Self::Declaration => ObjectKind::Metric,
            Self::Plan | Self::Explorer | Self::ExplorerPart => ObjectKind::Plan,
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
    Ready,
    Dirty,
    Deleted,
}
#[derive(Serialize, Deserialize)]
struct Record<T> {
    id: u64,
    kind: ObjectKind,
    role: Role,
    state: State,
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
    database_id: String,
    #[serde(default)]
    root: String,
    #[serde(default)]
    engine_hash: String,
    #[serde(default)]
    input_tree_hash: String,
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
    overlay: Option<String>,
    revision: u64,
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
fn codec_hash() -> String {
    env!("TYPEQL_SEMANTIC_HASH").to_owned()
}
/// Replace only the state field. Bodies contain arbitrary MessagePack values
/// (including nonfinite floats); invalidation must never round-trip them via JSON.
fn dirty_record(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    use serde::de::{IgnoredAny, MapAccess, Visitor};
    use std::cell::Cell;
    struct Reader<'a> {
        bytes: &'a [u8],
        position: &'a Cell<usize>,
    }
    impl std::io::Read for Reader<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let count = std::io::Read::read(&mut self.bytes, out)?;
            self.position.set(self.position.get() + count);
            Ok(count)
        }
    }
    struct Header<'a>(&'a Cell<usize>);
    impl<'de> Visitor<'de> for Header<'_> {
        type Value = (State, usize, usize);
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("object record")
        }
        fn visit_map<M: MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut header = None;
            while let Some(key) = map.next_key::<String>()? {
                if key == "state" {
                    let begin = self.0.get();
                    let state = map.next_value::<State>()?;
                    let end = self.0.get();
                    // The replacement preserves the rest of the record verbatim.
                    header = Some((state, begin, end));
                    continue;
                }
                map.next_value::<IgnoredAny>()?;
            }
            header.ok_or_else(|| serde::de::Error::missing_field("state"))
        }
    }
    let position = Cell::new(0);
    let mut decoder = rmp_serde::Deserializer::new(Reader {
        bytes,
        position: &position,
    });
    let (state, begin, end) = serde::Deserializer::deserialize_map(&mut decoder, Header(&position))
        .map_err(|e| crate::CoreError::Storage(format!("storage record header: {e}")))?;
    if state != State::Ready {
        return Ok(None);
    }
    let mut result = bytes.to_vec();
    result.splice(begin..end, encode(&State::Dirty)?);
    Ok(Some(result))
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
    pub(crate) explicit_inputs: RefCell<Option<crate::EngineInputs>>,
    pub(crate) retain_writer: std::cell::Cell<bool>,
    pub(crate) database_opens: std::cell::Cell<u64>,
    database: RefCell<Option<idle::Handle>>,
    shared_path: Option<std::path::PathBuf>,
    owner_lock: RefCell<Option<std::fs::File>>,
    idle: Option<idle::Idle>,
    configuration: RefCell<Option<(String, String)>>,
    input_snapshot: RefCell<Option<crate::inputs::Snapshot>>,
    generation: RefCell<Option<(String, u64)>>,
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
    pub(crate) explorer_hint: RefCell<(String, Option<String>)>,
    changed: std::cell::Cell<bool>,
    row_writes: std::cell::Cell<u64>,
    scratch_next: std::cell::Cell<u64>,
    input_group: RefCell<Vec<HashSet<u64>>>,
    write_transactions: std::cell::Cell<u64>,
    volatile_input: std::cell::Cell<bool>,
}
impl Drop for Store {
    fn drop(&mut self) {
        self.transaction.get_mut().take();
        self.read_transaction.get_mut().take();
        self.database.get_mut().take();
        self.owner_lock.get_mut().take();
    }
}
impl Store {
    pub(crate) fn reset_request(&self) {
        self.generation.borrow_mut().take();
        self.input_group.borrow_mut().clear();
        self.occurrences.borrow_mut().clear();
        self.bound_scopes.borrow_mut().clear();
        self.reads.set(0);
        self.decoded_bytes.set(0);
        self.row_writes.set(0);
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
        Self::new_owner(idle::Handle::Writer(database), None, None)
    }
    pub(crate) fn shared(path: &Path) -> Result<Rc<Self>> {
        let (database, lock) = Self::open_handle(path)?;
        Self::new_owner(database, Some(path.to_owned()), Some(lock))
    }
    fn open_handle(path: &Path) -> Result<(idle::Handle, std::fs::File)> {
        if path.is_file() {
            let lock = crate::owner_lock::acquire_read(path)?;
            if let Ok(db) = Database::builder()
                .set_cache_size(32 * 1024 * 1024)
                .open_read_only(path)
            {
                // Recover files left by an owner that never committed a schema.
                // Other read errors must not be mistaken for an empty database.
                let ready = match db
                    .begin_read()
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .open_table(META)
                {
                    Ok(table) => table
                        .get("project")
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_some(),
                    Err(redb::TableError::TableDoesNotExist(_)) => false,
                    Err(error) => return Err(crate::CoreError::Storage(error.to_string())),
                };
                if ready {
                    return Ok((idle::Handle::Reader(db), lock));
                }
            }
            drop(lock);
        }
        let lock = Self::lock(path)?;
        Ok((idle::Handle::Writer(Self::database(path)?), lock))
    }
    fn lock(path: &Path) -> Result<std::fs::File> {
        crate::owner_lock::acquire(path).map_err(Into::into)
    }
    fn database(path: &Path) -> Result<Database> {
        Database::builder()
            .set_cache_size(32 * 1024 * 1024)
            .create(path)
            .map_err(|e| crate::CoreError::Storage(format!("{}: {e}", path.display())))
    }
    fn new_owner(
        database: idle::Handle,
        shared_path: Option<std::path::PathBuf>,
        lock: Option<std::fs::File>,
    ) -> Result<Rc<Self>> {
        let idle = shared_path
            .as_ref()
            .map(|path| idle::Idle::new(path.clone()))
            .transpose()?;
        let store = Rc::new(Self {
            idle,
            explicit_inputs: RefCell::new(None),
            retain_writer: std::cell::Cell::new(false),
            database_opens: std::cell::Cell::new(1),
            database: RefCell::new(Some(database)),
            shared_path,
            owner_lock: RefCell::new(lock),
            configuration: RefCell::new(None),
            input_snapshot: RefCell::new(None),
            generation: RefCell::new(None),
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
            explorer_hint: Default::default(),
            changed: Default::default(),
            row_writes: Default::default(),
            scratch_next: std::cell::Cell::new(usize::MAX as u64),
            input_group: RefCell::new(Vec::new()),
            write_transactions: Default::default(),
            volatile_input: Default::default(),
        });
        store.begin()?;
        store.initialize_schema()?;
        Ok(store)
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
        if self
            .database
            .borrow()
            .as_ref()
            .is_some_and(|db| db.read_only())
        {
            return Ok(());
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
                    database_id,
                    root: String::new(),
                    engine_hash: String::new(),
                    input_tree_hash: String::new(),
                    role_counts: Default::default(),
                    environment: Default::default(),
                })?;
                meta.insert("project", bytes.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            tx.open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(FILE_PATHS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(LOOKUP)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(FORMULAS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(FORMULA_KEYS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_multimap_table(NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(SELECTORS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(TYPE_KEYS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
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
        let generation = self.generation.borrow().clone();
        self.reset_request();
        *self.generation.borrow_mut() = generation;
        self.begin()?;
        Ok(())
    }
    pub(crate) fn begin(&self) -> Result<()> {
        if self.transaction.borrow().is_some() || self.read_transaction.borrow().is_some() {
            return Err("storage command already active".into());
        }
        *self.read_transaction.borrow_mut() = Some(
            self.database
                .borrow()
                .as_ref()
                .ok_or("semantic database is closed")?
                .begin_read()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
        );
        Ok(())
    }
    fn promote_write(&self) -> Result<()> {
        if self.transaction.borrow().is_some() {
            return Ok(());
        }
        let upgrading = self
            .database
            .borrow()
            .as_ref()
            .is_some_and(|db| db.read_only());
        let expected = if upgrading {
            read!(self, tx, {
                let table = tx
                    .open_table(META)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let bytes = table
                    .get("project")
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|v| v.value().to_vec());
                Ok(bytes)
            })?
        } else {
            None
        };
        if self.read_transaction.borrow_mut().take().is_none() {
            return Err("graph write outside a storage command".into());
        }
        if upgrading {
            self.database.borrow_mut().take();
            self.owner_lock.borrow_mut().take();
            let path = self
                .shared_path
                .as_ref()
                .ok_or("read-only store has no path")?;
            let lock = Self::lock(path)?;
            let database = Self::database(path)?;
            self.database_opens.set(self.database_opens.get() + 1);
            *self.owner_lock.borrow_mut() = Some(lock);
            *self.database.borrow_mut() = Some(idle::Handle::Writer(database));
        }
        let mut transaction = self
            .database
            .borrow()
            .as_ref()
            .ok_or("semantic database is closed")?
            .begin_write()
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        transaction
            .set_durability(redb::Durability::Immediate)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        if upgrading {
            let table = transaction
                .open_table(META)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let actual = table
                .get("project")
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value().to_vec());
            if actual != expected {
                return Err(crate::CoreError::Restart(
                    "semantic owner generation changed; restart its Lua owner".into(),
                ));
            }
        }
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
        let Some(path) = &self.shared_path else {
            return Ok(());
        };
        if self.transaction.borrow().is_none() && self.read_transaction.borrow().is_none() {
            let parked = self.idle.as_ref().and_then(|idle| idle.take());
            // A retained handle may refer to an unlinked database. Never reuse
            // its rows after the pathname has been removed. Retained readers
            // must also upgrade here: acquiring a writer halfway through a
            // command cannot be retried safely after semantic side effects.
            let parked = if path.exists()
                && !parked
                    .as_ref()
                    .is_some_and(|(db, _)| self.retain_writer.get() && db.read_only())
            {
                parked
            } else {
                drop(parked);
                None
            };
            let (database, lock) = match parked {
                Some(value) => value,
                None => {
                    self.database_opens.set(self.database_opens.get() + 1);
                    if self.retain_writer.get() {
                        let lock = Self::lock(path)?;
                        (idle::Handle::Writer(Self::database(path)?), lock)
                    } else {
                        Self::open_handle(path)?
                    }
                }
            };
            *self.owner_lock.borrow_mut() = Some(lock);
            *self.database.borrow_mut() = Some(database);
            self.begin()?;
            self.initialize_schema()?;
            if let Some((root, engine)) = self.configuration.borrow().as_ref() {
                self.prepare(root, engine)?;
            }
        }
        self.ensure_project()?;
        let generation = {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            (project.database_id.clone(), project.model_revision)
        };
        if self
            .generation
            .borrow()
            .as_ref()
            .is_some_and(|old| *old != generation)
        {
            self.abort()?;
            self.finish_command()?;
            return Err(crate::CoreError::Restart(
                "semantic owner generation changed; restart its Lua owner".into(),
            ));
        }
        *self.generation.borrow_mut() = Some(generation);
        Ok(())
    }
    pub(crate) fn finish_command(&self) -> Result<()> {
        if self.shared_path.is_some() {
            let database = self.database.borrow_mut().take();
            let lock = self.owner_lock.borrow_mut().take();
            if let (Some(database), Some(lock), Some(idle)) = (database, lock, self.idle.as_ref()) {
                idle.put(database, lock, self.retain_writer.get());
            }
            Ok(())
        } else {
            self.begin()
        }
    }
    pub(crate) fn commit(&self) -> Result<()> {
        self.validate_inputs()?;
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
        self.promote_write()?;
        let transaction = self.transaction.borrow();
        f(transaction
            .as_ref()
            .ok_or("graph access outside a storage command")?)
    }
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
        read!(self, tx, {
            #[derive(Deserialize)]
            struct Header {
                state: State,
            }
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let result = objects
                .get(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| decode::<Header>(row.value()).map(|row| row.state != State::Ready))
                .transpose()
                .map(|v| v.unwrap_or(false));
            result
        })
    }
    fn invalidate(&self, files: &[u64]) -> Result<usize> {
        self.write(|tx| {
            let reverse = tx
                .open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut affected = HashSet::new();
            let forward = tx
                .open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut units = HashSet::new();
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
                let row = objects
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|row| decode::<Record<serde_json::Value>>(row.value()))
                    .transpose()?;
                if let Some(row) = row {
                    if row.role == Role::Definition && row.body["kind"] == "Registry" {
                        let mut members =
                            vec![row.body["value"].as_u64().ok_or("invalid registry unit")?];
                        while let Some(member) = members.pop() {
                            if !units.insert(member) {
                                continue;
                            }
                            let item = objects
                                .get(member)
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                .map(|row| decode::<Record<serde_json::Value>>(row.value()))
                                .transpose()?;
                            if item.is_some_and(|row| row.role == Role::Definition) {
                                todo.push(member);
                                for dependency in forward
                                    .get(member)
                                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                {
                                    members.push(
                                        dependency
                                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                            .value(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            let mut count = 0;
            for id in affected {
                let bytes = objects
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|row| row.value().to_vec());
                let Some(bytes) = bytes else {
                    continue;
                };
                if let Some(bytes) = dirty_record(&bytes)? {
                    objects
                        .insert(id, bytes.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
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
        })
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
        let key = encode(&(kind, parts))?;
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
        let id = self.allocate()?;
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
    fn load_direct<K: Serialize + ?Sized, V: Codec>(
        &self,
        role: Role,
        key: &K,
    ) -> Result<Option<V>> {
        self.load(role, key)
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
        if record.state != State::Ready {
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
        if rows.is_empty() {
            return Ok(());
        }
        self.ensure_project()?;
        let built_revision = self.project.borrow().as_ref().unwrap().model_revision;
        // Resolve typed references before borrowing the output table. This also
        // permits source normalization to insert its own small referenced rows.
        let mut prepared = Vec::with_capacity(rows.len());
        for (key, value) in rows {
            let id = self.reserve(role, key)?;
            let key = encode(key)?;
            let body = value.stored(self, role, &key)?;
            let dependencies = if let Some(ids) = V::stored_dependencies(&body, self, role, &key)? {
                ids
            } else {
                value.dependencies(self, role, &key)?
            };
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
            let semantic_hash = semantic_key.as_ref().map(|key| Sha256::digest(key).into());
            let data = encode(&Record {
                id,
                kind: role.kind(),
                role,
                state: State::Ready,
                built_revision,
                semantic_key,
                semantic_hash,
                body,
            })?;
            prepared.push((id, data, dependencies));
        }
        let prepared = read!(self, tx, {
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut changed = Vec::new();
            for (id, data, dependencies) in prepared {
                let old = objects
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let unchanged = match old {
                    Some(old) if old.value() == data.as_slice() => true,
                    Some(old) => {
                        let old: Record<serde_json::Value> = decode(old.value())?;
                        let incoming: Record<serde_json::Value> = decode(&data)?;
                        old.state == State::Ready
                            && old.id == incoming.id
                            && old.role == incoming.role
                            && old.kind == incoming.kind
                            && old.semantic_key == incoming.semantic_key
                            && old.semantic_hash == incoming.semantic_hash
                            && old.body == incoming.body
                    }
                    None => false,
                };
                if !unchanged {
                    changed.push((id, data, dependencies));
                }
            }
            Ok(changed)
        })?;
        if prepared.is_empty() {
            return Ok(());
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
            for (id, data, dependencies) in prepared {
                if let Some(old) = table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    if decode::<Header>(old.value())?.role != role {
                        return Err(
                            format!("object ID {id} already belongs to another kind").into()
                        );
                    }
                    if old.value() == data.as_slice() {
                        continue;
                    }
                }
                table
                    .insert(id, data.as_slice())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                self.changed.set(true);
                self.row_writes.set(self.row_writes.get() + 1);
                let old = forward
                    .remove_all(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|v| {
                        v.map(|v| v.value())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                for dependency in old {
                    reverse
                        .remove(dependency, id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                for dependency in dependencies.into_iter().filter(|id| *id != 0) {
                    forward
                        .insert(id, dependency)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    reverse
                        .insert(dependency, id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
            }
            Ok(())
        })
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
                add(&value["project"]);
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
                add(&key[0]);
                add(&value["plan"]);
                add(&value["expression"]);
                add(&value["source_id"]);
            }
            Role::Set
            | Role::Explorer
            | Role::ExplorerPart
            | Role::SourceKey
            | Role::Definition => (),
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
            table
                .range((role as u8, &[][..])..(role as u8 + 1, &[][..]))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (key, _) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    decode(key.value().1)
                })
                .collect()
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
        let hash: [u8; 32] = Sha256::digest(key).into();
        let id = read!(self, tx, {
            Ok(tx
                .open_table(FORMULAS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get((hash.as_slice(), key))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| v.value()))
        })?;
        match id {
            Some(id) if self.invalidated(id)? => Ok(None),
            other => Ok(other),
        }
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
    #[cfg(test)]
    fn replace_dependencies(
        &self,
        dependent: u64,
        dependencies: impl IntoIterator<Item = u64>,
    ) -> Result<()> {
        self.changed.set(true);
        self.write(|tx| {
            let mut forward = tx
                .open_multimap_table(DEPENDENCIES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut reverse = tx
                .open_multimap_table(DEPENDENTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let old: Vec<_> = forward
                .remove_all(dependent)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|id| {
                    id.map(|v| v.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<_>>()?;
            for dependency in old {
                reverse
                    .remove(dependency, dependent)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            for dependency in dependencies {
                forward
                    .insert(dependent, dependency)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                reverse
                    .insert(dependency, dependent)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })
    }
    pub(crate) fn intern<T: Codec>(&self, role: Role, value: &T) -> Result<u64> {
        let key = canonical_key(&(role, value))?;
        if let Some(id) = self.find_formula(&key)? {
            return Ok(id);
        }
        let id = self.allocate()?;
        self.bind_formula(&key, id)?;
        self.save(role, &id, value)?;
        Ok(id)
    }
    pub(crate) fn stats(&self) -> serde_json::Value {
        serde_json::json!({"object_reads":self.reads.get(),"decoded_bytes":self.decoded_bytes.get(),"object_writes":self.row_writes.get(),"commits":self.commits.get(),"write_transactions":self.write_transactions.get(),"durable_commit_ns":self.commit_ns.get()})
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
                if !ids.contains(dependency) && !file_ids.contains(dependency) {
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
            tx.open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (_, value) = entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    decode(value.value())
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
        // Reuse the parent's startup scan once. Every later boundary hashes
        // sources afresh; the path and dependency checks share those digests.
        crate::inputs::Snapshot::scan(
            Path::new(root),
            library.as_deref(),
            &extra,
            startup.or_else(|| previous.as_ref().filter(|_| !artifacts.is_empty())),
            if startup.is_some() { &[] } else { &artifacts },
        )
        .map_err(crate::CoreError::Storage)
    }
    fn environment_hash(&self, name: &str) -> Option<String> {
        if let Some(value) = self
            .explicit_inputs
            .borrow()
            .as_ref()
            .and_then(|inputs| inputs.environment.get(name))
        {
            return Some(format!("{:x}", Sha256::digest(value.as_bytes())));
        }
        std::env::var_os(name)
            .map(|value| format!("{:x}", Sha256::digest(value.as_encoded_bytes())))
    }
    fn validate_inputs(&self) -> Result<()> {
        self.ensure_project()?;
        let (root, expected) = {
            let project = self.project.borrow();
            let project = project.as_ref().unwrap();
            (project.root.clone(), project.input_tree_hash.clone())
        };
        let files = self.input_files()?;
        let snapshot =
            self.scan_inputs(if expected.is_empty() { "" } else { &root }, &files, None)?;
        let tree_changed = !expected.is_empty()
            && (snapshot.layout_hash != expected
                || self
                    .input_snapshot
                    .borrow()
                    .as_ref()
                    .is_some_and(|before| before.tree_hash != snapshot.tree_hash));
        let file_changed = files.iter().any(|file| {
            let changed = file.overlay.is_none()
                && snapshot.hash(Path::new(&file.path)) != file.active_hash.as_deref();
            if changed {
                *self.conflict_reason.borrow_mut() = Some(file.path.clone());
            }
            changed
        });
        let engine_changed = !expected.is_empty()
            && self
                .input_snapshot
                .borrow()
                .as_ref()
                .is_some_and(|previous| {
                    self.artifacts().into_iter().any(|path| {
                        previous.hash(Path::new(&path)) != snapshot.hash(Path::new(&path))
                    })
                });
        *self.input_snapshot.borrow_mut() = Some(snapshot);
        let environment_changed = self
            .project
            .borrow()
            .as_ref()
            .unwrap()
            .environment
            .iter()
            .any(|(name, expected)| self.environment_hash(name) != *expected);
        if tree_changed || file_changed || environment_changed || engine_changed {
            if tree_changed {
                *self.conflict_reason.borrow_mut() = Some("Lua file inventory changed".into());
            }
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
                return Err(crate::CoreError::Restart(
                    "SDK changed during owner startup; restart its owner".into(),
                ));
            }
        }
        let input_tree_hash = snapshot.layout_hash.clone();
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
                || project
                    .environment
                    .iter()
                    .any(|(name, expected)| self.environment_hash(name) != *expected)
                || !project.input_tree_hash.is_empty() && project.input_tree_hash != input_tree_hash
                || !engine_hash.is_empty()
                    && !project.engine_hash.is_empty()
                    && project.engine_hash != engine_hash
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
        let mut changed = incompatible;
        let mut changed_files = Vec::new();
        let mut current = Vec::new();
        for mut file in files {
            let hash = snapshot.hash(Path::new(&file.path)).map(str::to_owned);
            let overlay = inputs
                .get(&file.path)
                .cloned()
                .flatten()
                .filter(|text| Some(format!("{:x}", Sha256::digest(text.as_bytes()))) != hash);
            let active_hash = overlay
                .as_ref()
                .map(|text| format!("{:x}", Sha256::digest(text.as_bytes())))
                .or_else(|| hash.clone());
            if file.active_hash != active_hash {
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
                    changed_files.push(file.id);
                } else {
                    changed = true;
                }
            }
            file.disk_hash = hash;
            file.active_hash = active_hash;
            file.overlay = overlay;
            current.push(file);
        }
        *self.input_snapshot.borrow_mut() = Some(snapshot);
        if !changed && !changed_files.is_empty() {
            let affected = self.invalidate(&changed_files)?;
            self.write(|tx| {
                let mut table = tx
                    .open_table(FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for file in &current {
                    table
                        .insert(file.id, encode(file)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                Ok(())
            })?;
            self.project.borrow_mut().as_mut().unwrap().model_revision += 1;
            self.changed.set(true);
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
            self.occurrences.borrow_mut().clear();
            self.bound_scopes.borrow_mut().clear();
            self.write(|tx| {
                tx.delete_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_table(LOOKUP)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(LOOKUP)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_table(FORMULAS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(FORMULAS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_table(FORMULA_KEYS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(FORMULA_KEYS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_table(TYPE_KEYS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(TYPE_KEYS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_table(SELECTORS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(SELECTORS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_multimap_table(NAMES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_multimap_table(NAMES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_multimap_table(DEPENDENCIES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_multimap_table(DEPENDENCIES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.delete_multimap_table(DEPENDENTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_multimap_table(DEPENDENTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let mut table = tx
                    .open_table(FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for file in &current {
                    table
                        .insert(file.id, encode(file)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                Ok(())
            })?;
            let mut project = self.project.borrow_mut();
            let project = project.as_mut().unwrap();
            project.model_revision += 1;
            project.role_counts.clear();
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
                self.file(&Path::new(root).join(name).to_string_lossy(), None)?;
            }
        }
        Ok(())
    }
    fn file(&self, path: &str, overlay: Option<Option<String>>) -> Result<u64> {
        let path = std::path::absolute(path)
            .unwrap_or_else(|_| Path::new(path).to_owned())
            .to_string_lossy()
            .into_owned();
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
        for group in self.input_group.borrow_mut().iter_mut() {
            group.insert(id);
        }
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
        let changed = old
            .as_ref()
            .is_some_and(|file| file.active_hash != active_hash);
        self.ensure_project()?;
        if changed {
            self.input_conflict.set(true);
            *self.conflict_reason.borrow_mut() = Some(path.clone());
            return Err(crate::CoreError::InputConflict(format!(
                "source changed during a semantic command; restart its owner ({path})"
            )));
        }
        let revision = self.project.borrow().as_ref().unwrap().model_revision;
        let file = FileRecord {
            id,
            path: path.clone(),
            disk_hash,
            active_hash,
            overlay,
            revision,
        };
        if old.as_ref() == Some(&file) {
            return Ok(id);
        }
        self.changed.set(true);
        self.write(|tx| {
            tx.open_table(FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(id, encode(&file)?.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            tx.open_table(FILE_PATHS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(path.as_str(), id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            Ok(())
        })?;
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
            "observe_effect" => {
                let event = request["event"].as_str().ok_or("missing IO observation")?;
                let volatile = match event {
                    "io.lines" | "dofile" => !request["path"].is_string(),
                    "os.execute" | "io.popen" | "native.run_process" => true,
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
            "input_group_begin" => {
                self.input_group.borrow_mut().push(HashSet::new());
                Ok(json!(true))
            }
            "input_group_merge" => {
                let inputs = request["inputs"]
                    .as_array()
                    .ok_or("missing module inputs")?
                    .iter()
                    .map(|id| id.as_u64().ok_or("invalid module input"))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                for group in self.input_group.borrow_mut().iter_mut() {
                    group.extend(inputs.iter().copied());
                }
                Ok(json!(true))
            }
            "input_group_end" => {
                let mut files = self
                    .input_group
                    .borrow_mut()
                    .pop()
                    .unwrap_or_default()
                    .into_iter()
                    .collect::<Vec<_>>();
                files.sort_unstable();
                Ok(json!(files))
            }
            "environment" => {
                self.ensure_project()?;
                let name = request["name"]
                    .as_str()
                    .ok_or("missing environment input name")?;
                let hash = self.environment_hash(name);
                let mut project = self.project.borrow_mut();
                let project = project.as_mut().unwrap();
                match project.environment.get(name) {
                    Some(old) if *old != hash => {
                        self.input_conflict.set(true);
                        Err(crate::CoreError::InputConflict(
                            "environment changed during semantic command".into(),
                        ))
                    }
                    Some(_) => Ok(json!(true)),
                    None => {
                        project.environment.insert(name.to_owned(), hash);
                        self.changed.set(true);
                        Ok(json!(true))
                    }
                }
            }
            "definition_semantic_id"
            | "namespace_index_put"
            | "namespace_index_get"
            | "definition_addresses"
            | "definition_catalog"
            | "definition_visible"
            | "declarations_get"
            | "lexical_map_put"
            | "lexical_put"
            | "lexical_get"
            | "definition_put"
            | "definition_get"
            | "registry_put"
            | "registry_get"
            | "registry_inputs"
            | "registry_forget"
            | "application_get"
            | "application_put" => facade::evaluate(self, request),
            "identity" => Ok(json!(self.identity(
                request["kind"].as_str().ok_or("missing identity kind")?,
                &request["parts"],
                request["distinct"] != false
            )?)),
            "audit" => self.audit(),
            "stats" => Ok(self.stats()),
            "meta" => {
                self.ensure_project()?;
                serde_json::to_value(self.project.borrow().as_ref().unwrap())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))
            }
            "file" => {
                let overlay = if request.get("overlay").is_some() {
                    Some(request["overlay"].as_str().map(str::to_owned))
                } else {
                    None
                };
                Ok(json!(self.file(
                    request["path"].as_str().ok_or("missing file path")?,
                    overlay
                )?))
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
                            .iter()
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
                        for (scope, name) in keys.into_iter().filter(|(scope, _)| *scope == id) {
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
                                    record.state = State::Deleted;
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
                if self.invalidated(id)? {
                    return Err(crate::error::CoreError::Rebind);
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
            dirty: HashSet::new(),
            ephemeral: HashSet::new(),
            transient_ids: Default::default(),
        }
    }
    pub(crate) fn get<Q>(&self, key: &Q) -> Result<Option<V>>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + Serialize + ?Sized,
    {
        if let Some(value) = self.pending.get(key) {
            return Ok(Some(value.clone()));
        }
        self.store.load(self.role, key)
    }
    pub(crate) fn contains_key<Q>(&self, key: &Q) -> Result<bool>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + Serialize + ?Sized,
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
        Q: Eq + Hash + Serialize + ?Sized,
    {
        if !self.pending.contains_key(key) {
            let Some(value) = self.store.load(self.role, key)? else {
                return Ok(None);
            };
            self.pending.insert(decode(&encode(key)?)?, value);
        }
        self.dirty.insert(decode(&encode(key)?)?);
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
        self.dirty.clear();
        self.pending.retain(|key, _| self.ephemeral.contains(key));
        self.transient_ids
            .retain(|key, _| self.ephemeral.contains(key));
        Ok(())
    }
    pub(crate) fn clear_decoded(&mut self) {
        self.pending.clear();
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
    fn invalidation_preserves_nonfinite_and_binary_bodies_verbatim() {
        let row = Record {
            id: 1,
            kind: ObjectKind::Expression,
            role: Role::Expression,
            state: State::Ready,
            built_revision: 1,
            semantic_hash: None,
            semantic_key: None,
            body: (f64::NAN, f64::INFINITY, vec![0u8, 255]),
        };
        let before = encode(&row).unwrap();
        let after = dirty_record(&before).unwrap().unwrap();
        let restored: Record<(f64, f64, Vec<u8>)> = decode(&after).unwrap();
        assert_eq!(restored.state, State::Dirty);
        assert!(restored.body.0.is_nan());
        assert_eq!(restored.body.1, f64::INFINITY);
        assert_eq!(restored.body.2, vec![0, 255]);
        assert!(dirty_record(&after).unwrap().is_none());
        let mut expected = row;
        expected.state = State::Dirty;
        assert_eq!(after, encode(&expected).unwrap());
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
    fn independent_read_only_owners_can_read_the_same_file_concurrently() {
        let root = std::env::temp_dir().join(format!(
            "typeql-readers-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        let store = Store::shared(&path).unwrap();
        let id = store.allocate().unwrap();
        store.save(Role::Metric, &id, &"ready".to_owned()).unwrap();
        store.commit().unwrap();
        store.finish_command().unwrap();
        store.start_command().unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let other_path = path.clone();
        let child = std::thread::spawn(move || {
            let other = Store::shared(&other_path).unwrap();
            sent.send(other.load::<_, String>(Role::Metric, &id).unwrap())
                .unwrap();
            other.commit().unwrap();
            other.finish_command().unwrap();
        });
        let value = received.recv_timeout(std::time::Duration::from_secs(3));
        store.commit().unwrap();
        store.finish_command().unwrap();
        child.join().unwrap();
        assert_eq!(value.unwrap().as_deref(), Some("ready"));
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn removed_idle_database_recreates_a_committed_schema_and_restarts_its_owner() {
        let root = std::env::temp_dir().join(format!(
            "typeql-unlinked-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        let store = Store::shared(&path).unwrap();
        store.start_command().unwrap();
        store.commit().unwrap();
        store.finish_command().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            store.start_command(),
            Err(crate::CoreError::Restart(_))
        ));
        drop(store);
        let replacement = Store::shared(&path).unwrap();
        replacement.start_command().unwrap();
        replacement.commit().unwrap();
        replacement.finish_command().unwrap();
        drop(replacement);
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
    fn idle_database_keeps_its_cache_and_yields_to_another_owner() {
        let root = std::env::temp_dir().join(format!(
            "typeql-yield-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("model.redb");
        let store = Store::shared(&path).unwrap();
        let id = store.allocate().unwrap();
        store.save(Role::Metric, &id, &"ready".to_owned()).unwrap();
        store.commit().unwrap();
        store.finish_command().unwrap();
        store.start_command().unwrap();
        store.commit().unwrap();
        store.finish_command().unwrap();
        assert!(store.idle.as_ref().unwrap().state_is_parked());
        let second = path.clone();
        std::thread::spawn(move || {
            let other = Store::shared(&second).unwrap();
            assert_eq!(
                other
                    .load::<_, String>(Role::Metric, &id)
                    .unwrap()
                    .as_deref(),
                Some("ready")
            );
            other
                .save(Role::Metric, &id, &"changed".to_owned())
                .unwrap();
            other.commit().unwrap();
            other.finish_command().unwrap();
        })
        .join()
        .unwrap();
        store.start_command().unwrap();
        assert_eq!(
            store
                .load::<_, String>(Role::Metric, &id)
                .unwrap()
                .as_deref(),
            Some("changed")
        );
        store.commit().unwrap();
        store.finish_command().unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn added_lua_inputs_invalidate_ready_objects_and_mid_command_changes_cannot_publish() {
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
                .is_none());
            assert_eq!(
                store.evaluate(&json!({"method":"meta"})).unwrap()["model_revision"],
                1
            );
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
    fn changed_inputs_and_engine_rebuild_the_model_without_reusing_old_ids() {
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
            assert!(store
                .load::<_, String>(Role::Metric, &next)
                .unwrap()
                .is_none());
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

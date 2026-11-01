//! The same typed tables over a saved redb transaction or a sparse record layer.
//! Private writes never acquire the database writer and never copy a database.
use super::overlay::{Backend, Layer, Multi, Normal};
use redb::{
    Key, MultimapTableHandle, ReadableMultimapTable, ReadableTable, ReadableTableMetadata,
    TableHandle, Value,
};
use std::{
    borrow::Borrow,
    cell::RefCell,
    cmp::Ordering,
    marker::PhantomData,
    ops::{Bound, RangeBounds},
    rc::Rc,
    sync::Arc,
};
const INDEXED: redb::TableDefinition<&str, u8> = redb::TableDefinition::new("multimaps.indexed");
/// Table handles belong to an immutable transaction. Reusing them avoids a
/// catalogue lookup and codec validation for every individual graph edge.
pub(super) struct ReadSnapshot {
    transaction: redb::ReadTransaction,
    tables: std::collections::HashMap<String, Box<dyn std::any::Any + Send + Sync>>,
}
impl ReadSnapshot {
    pub(super) fn new(transaction: redb::ReadTransaction) -> Result<Self, redb::TableError> {
        let mut snapshot = Self {
            transaction,
            tables: Default::default(),
        };
        macro_rules! normal {
            ($definition:expr) => {
                match snapshot.transaction.open_table($definition) {
                    Ok(table) => {
                        snapshot
                            .tables
                            .insert($definition.name().into(), Box::new(Arc::new(table)));
                    }
                    Err(redb::TableError::TableDoesNotExist(_)) => (),
                    Err(error) => return Err(error),
                }
            };
        }
        normal!(super::OBJECTS);
        normal!(super::READINESS);
        normal!(super::DIRTY);
        normal!(super::checks::CHECKS);
        normal!(super::LOOKUP);
        normal!(super::FILE_INPUTS);
        normal!(super::source::REGIONS);
        normal!(super::names::VERSIONS);
        normal!(super::modules::MODULE_SOURCES);
        normal!(super::modules::SOURCE_VERSIONS);
        normal!(INDEXED);
        for definition in [super::DEPENDENCIES, super::DEPENDENTS] {
            match snapshot.transaction.open_multimap_table(definition) {
                Ok(table) => {
                    snapshot
                        .tables
                        .insert(definition.name().into(), Box::new(Arc::new(table)));
                }
                Err(redb::TableError::TableDoesNotExist(_)) => (),
                Err(error) => return Err(error),
            }
            let name = membership_name(definition.name());
            normal!(redb::TableDefinition::<(&[u8], &[u8]), u8>::new(&name));
        }
        Ok(snapshot)
    }
    pub(super) fn open_table<K: Key + 'static, V: Value + 'static>(
        &self,
        definition: redb::TableDefinition<K, V>,
    ) -> Result<Arc<redb::ReadOnlyTable<K, V>>, redb::TableError> {
        if let Some(table) = self
            .tables
            .get(definition.name())
            .and_then(|table| table.downcast_ref::<Arc<redb::ReadOnlyTable<K, V>>>())
        {
            return Ok(table.clone());
        }
        self.transaction.open_table(definition).map(Arc::new)
    }
    pub(super) fn open_multimap_table<K: Key + 'static, V: Key + 'static>(
        &self,
        definition: redb::MultimapTableDefinition<K, V>,
    ) -> Result<Arc<redb::ReadOnlyMultimapTable<K, V>>, redb::TableError> {
        if let Some(table) = self
            .tables
            .get(definition.name())
            .and_then(|table| table.downcast_ref::<Arc<redb::ReadOnlyMultimapTable<K, V>>>())
        {
            return Ok(table.clone());
        }
        self.transaction
            .open_multimap_table(definition)
            .map(Arc::new)
    }
}
fn membership_name(name: &str) -> String {
    format!("multimaps.members:{name}")
}
fn membership_index(
    base: &ReadSnapshot,
    name: &str,
) -> Result<Option<Arc<redb::ReadOnlyTable<(&'static [u8], &'static [u8]), u8>>>, redb::TableError>
{
    let markers = match base.open_table(INDEXED) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    if markers
        .get(name)
        .map_err(redb::TableError::Storage)?
        .is_none()
    {
        return Ok(None);
    }
    Ok(Some(base.open_table(redb::TableDefinition::new(
        &membership_name(name),
    ))?))
}
pub(super) struct IndexedMulti<'a, K: Key + 'static, V: Key + 'static> {
    table: Tracked<redb::MultimapTable<'a, K, V>>,
    members: redb::Table<'a, (&'static [u8], &'static [u8]), u8>,
}
impl<'a, K: Key + 'static, V: Key + 'static> std::ops::Deref for IndexedMulti<'a, K, V> {
    type Target = Tracked<redb::MultimapTable<'a, K, V>>;
    fn deref(&self) -> &Self::Target {
        &self.table
    }
}
impl<K: Key + 'static, V: Key + 'static> std::ops::DerefMut for IndexedMulti<'_, K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.table
    }
}
// Build stamps and MessagePack map ordering do not distinguish an object
// from its saved counterpart. Every payload field still does.
fn equivalent(name: &str, saved: &[u8], incoming: &[u8]) -> Result<bool, E> {
    if saved == incoming {
        return Ok(true);
    }
    if name != "objects" {
        return Ok(false);
    }
    let field = |bytes, name| {
        super::record_field::<u64>(bytes, name).map_err(|e| E::Corrupted(e.to_string()))
    };
    let (_, begin, end) = field(saved, "built_revision")?
        .ok_or_else(|| E::Corrupted("missing build stamp".into()))?;
    let (_, other_begin, other_end) = field(incoming, "built_revision")?
        .ok_or_else(|| E::Corrupted("missing build stamp".into()))?;
    if saved[..begin] == incoming[..other_begin] && saved[end..] == incoming[other_end..] {
        return Ok(true);
    }
    // Native codecs keep payload bytes stable, including nonfinite numbers.
    // Facade definitions are JSON transport values and can reorder map keys.
    if !super::record_field::<super::Role>(saved, "role")
        .map_err(|e| E::Corrupted(e.to_string()))?
        .is_some_and(|(role, _, _)| role == super::Role::Definition)
    {
        return Ok(false);
    }
    let saved: super::Record<serde_json::Value> =
        super::decode(saved).map_err(|e| E::Corrupted(e.to_string()))?;
    let incoming: super::Record<serde_json::Value> =
        super::decode(incoming).map_err(|e| E::Corrupted(e.to_string()))?;
    Ok(saved.id == incoming.id
        && saved.kind == incoming.kind
        && saved.role == incoming.role
        && saved.deleted == incoming.deleted
        && saved.semantic_key == incoming.semantic_key
        && saved.semantic_hash == incoming.semantic_hash
        && saved.body == incoming.body)
}
/// Discard rows which became common after a builder publication. Tombstones
/// remain when the replacement base still contains the deleted row.
fn compact_since(
    layer: &mut Layer,
    base: &ReadSnapshot,
    previous: Option<&Layer>,
) -> Result<(), crate::CoreError> {
    fn compact<K: Key + 'static, V: Value + 'static>(
        layer: &mut Layer,
        base: &ReadSnapshot,
        definition: redb::TableDefinition<K, V>,
        previous: Option<&Layer>,
    ) -> Result<(), crate::CoreError> {
        let Some(delta) = layer.normal.get_mut(definition.name()) else {
            return Ok(());
        };
        if delta.cleared || delta.dropped {
            return Ok(());
        }
        let table = match base.open_table(definition) {
            Ok(table) => Some(table),
            Err(redb::TableError::TableDoesNotExist(_)) => None,
            Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
        };
        let mut common = Vec::new();
        let old = delta.as_ref().clone();
        let keys = changed_keys(
            previous
                .and_then(|p| p.normal.get(definition.name()))
                .map(|p| &p.rows),
            &delta.rows,
        );
        for key in &keys {
            let value = &delta.rows[key];
            let saved = table
                .as_ref()
                .map(|t| t.get(K::from_bytes(key)))
                .transpose()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .flatten();
            let same = match (saved, value) {
                (None, None) => true,
                (Some(saved), Some(value)) => equivalent(
                    definition.name(),
                    V::as_bytes(&saved.value()).as_ref(),
                    value,
                )
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
                _ => false,
            };
            if same {
                common.push(key.clone());
            }
        }
        let delta = Arc::make_mut(delta);
        for key in common {
            delta.rows.remove(&key);
        }
        delta.account(&old);
        Ok(())
    }
    fn compact_multi<K: Key + 'static, V: Key + 'static>(
        layer: &mut Layer,
        base: &ReadSnapshot,
        definition: redb::MultimapTableDefinition<K, V>,
        previous: Option<&Layer>,
    ) -> Result<(), crate::CoreError> {
        let Some(delta) = layer.multi.get_mut(definition.name()) else {
            return Ok(());
        };
        if delta.cleared || delta.dropped {
            return Ok(());
        }
        let table = match base.open_multimap_table(definition) {
            Ok(table) => Some(table),
            Err(redb::TableError::TableDoesNotExist(_)) => None,
            Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
        };
        let index = membership_index(base, definition.name())
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let delta = Arc::make_mut(delta);
        let old = delta.clone();
        let keys = changed_keys(
            previous
                .and_then(|p| p.multi.get(definition.name()))
                .map(|p| &p.rows),
            &delta.rows,
        );
        for key in keys {
            let mut edits = delta.rows[&key].clone();
            if !edits.cleared {
                if let Some(index) = &index {
                    for value in edits.add.clone() {
                        if index
                            .get((key.as_slice(), value.as_slice()))
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .is_some()
                        {
                            edits.add.remove(&value);
                        }
                    }
                    for value in edits.remove.clone() {
                        if index
                            .get((key.as_slice(), value.as_slice()))
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .is_none()
                        {
                            edits.remove.remove(&value);
                        }
                    }
                    if edits.add.is_empty() && edits.remove.is_empty() {
                        delta.rows.remove(&key);
                    } else {
                        delta.rows.insert(key, edits);
                    }
                    continue;
                }
            }
            let mut saved = im::OrdSet::new();
            if let Some(table) = &table {
                for value in table
                    .get(K::from_bytes(&key))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let value = value.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    saved.insert(V::as_bytes(&value.value()).as_ref().to_vec());
                }
            }
            if edits.cleared {
                // A rebuilt scope can replace its names with the exact saved
                // set. Keep a differing clear as a tombstone, including empty.
                if edits.add == saved {
                    edits.cleared = false;
                    edits.add.clear();
                    edits.remove.clear();
                }
                if !edits.cleared {
                    delta.rows.remove(&key);
                } else {
                    delta.rows.insert(key, edits);
                }
                continue;
            }
            edits.add = edits.add.relative_complement(saved.clone());
            edits.remove = edits.remove.intersection(saved);
            if edits.add.is_empty() && edits.remove.is_empty() {
                delta.rows.remove(&key);
            } else {
                delta.rows.insert(key, edits);
            }
        }
        delta.account(&old);
        Ok(())
    }
    compact_multi(layer, base, super::NAMES, previous)?;
    compact_multi(layer, base, super::recalculation::OUTPUTS, previous)?;
    compact_multi(layer, base, super::DEPENDENCIES, previous)?;
    compact_multi(layer, base, super::DEPENDENTS, previous)?;
    compact(layer, base, super::META, previous)?;
    compact(layer, base, super::OBJECTS, previous)?;
    compact(layer, base, super::FILES, previous)?;
    compact(layer, base, super::FILE_INPUTS, previous)?;
    compact(layer, base, super::READINESS, previous)?;
    compact(layer, base, super::DIRTY, previous)?;
    compact(layer, base, super::REFERENCES, previous)?;
    compact(layer, base, super::codec::CARRIERS, previous)?;
    compact(layer, base, super::codec::POSITIONS, previous)?;
    compact(layer, base, super::source::SYMBOLS, previous)?;
    compact(layer, base, super::facade::PROJECT_DECLARATIONS, previous)?;
    compact(layer, base, super::project_members::MEMBERS, previous)?;
    compact_multi(layer, base, super::project_members::OUTPUTS, previous)?;
    compact(layer, base, super::names::INPUTS, previous)?;
    compact(layer, base, super::names::VERSIONS, previous)?;
    compact(layer, base, super::source::REGIONS, previous)?;
    compact(layer, base, super::source::REGION_IDS, previous)?;
    compact_multi(layer, base, super::source::REGION_FILES, previous)?;
    compact_multi(layer, base, super::source::FILE_OBJECTS, previous)?;
    compact_multi(layer, base, super::source::MODULE_FILES, previous)?;
    compact(layer, base, super::FILE_PATHS, previous)?;
    compact(layer, base, super::LOOKUP, previous)?;
    compact(layer, base, super::FORMULAS, previous)?;
    compact(layer, base, super::FORMULA_KEYS, previous)?;
    compact(layer, base, super::SELECTORS, previous)?;
    compact(layer, base, super::TYPE_KEYS, previous)?;
    compact(layer, base, super::checks::CHECKS, previous)?;
    compact(layer, base, super::modules::MODULES, previous)?;
    compact(layer, base, super::modules::MODULE_SOURCES, previous)?;
    compact(layer, base, super::modules::SOURCE_VERSIONS, previous)?;
    compact(layer, base, super::recalculation::ERRORS, previous)?;
    Ok(())
}
type E = redb::StorageError;
pub(super) struct Guard<V: Value + 'static> {
    data: Arc<Vec<u8>>,
    kind: PhantomData<V>,
}
impl<V: Value + 'static> Guard<V> {
    fn new(data: Vec<u8>) -> Self {
        Self {
            data: Arc::new(data),
            kind: PhantomData,
        }
    }
    fn shared(data: Arc<Vec<u8>>) -> Self {
        Self {
            data,
            kind: PhantomData,
        }
    }
    pub(super) fn value(&self) -> V::SelfType<'_> {
        V::from_bytes(&self.data)
    }
}
type Rows<'a, K, V> = Box<dyn Iterator<Item = Result<(Guard<K>, Guard<V>), E>> + 'a>;
type Values<V> = std::vec::IntoIter<Result<Guard<V>, E>>;
type MultiRows<'a, K, V> = Box<dyn Iterator<Item = Result<(Guard<K>, Values<V>), E>> + 'a>;
const VERSION_TABLES: [&str; 4] = [
    "objects",
    "files.inputs",
    "sources.regions",
    "names.versions",
];
pub(super) type VersionSnapshot = [Option<Arc<Normal>>; 4];
#[derive(Clone)]
pub(super) enum Memory {
    Read(Arc<Layer>),
    Write(Rc<RefCell<Layer>>),
}
impl Memory {
    fn normal(&self, name: &str) -> Arc<Normal> {
        match self {
            Self::Read(s) => s.normal.get(name).cloned(),
            Self::Write(s) => s.as_ref().borrow().normal.get(name).cloned(),
        }
        .unwrap_or_default()
    }
    fn multi(&self, name: &str) -> Arc<Multi> {
        match self {
            Self::Read(s) => s.multi.get(name).cloned(),
            Self::Write(s) => s.as_ref().borrow().multi.get(name).cloned(),
        }
        .unwrap_or_default()
    }
    fn normal_write<T>(&self, name: &str, f: impl FnOnce(&mut Normal) -> T) -> Result<T, E> {
        match self {
            Self::Write(s) => {
                let mut s = s.borrow_mut();
                let table = Arc::make_mut(s.normal.entry(name.into()).or_default());
                let old = table.clone();
                let result = f(table);
                table.account(&old);
                if *table != old {
                    s.writes = s.writes.wrapping_add(1);
                    if matches!(
                        name,
                        "objects" | "files.inputs" | "sources.regions" | "names.versions"
                    ) {
                        s.version_writes = s.version_writes.wrapping_add(1);
                    }
                    if matches!(
                        name,
                        "objects"
                            | "objects.readiness"
                            | "objects.input_checks"
                            | "objects.reference_containers"
                            | "files"
                            | "files.inputs"
                            | "sources.regions"
                            | "names.versions"
                    ) {
                        s.proof_writes = s.proof_writes.wrapping_add(1);
                    }
                }
                Ok(result)
            }
            _ => Err(E::Corrupted("read-only layer".into())),
        }
    }
    fn multi_write<T>(&self, name: &str, f: impl FnOnce(&mut Multi) -> T) -> Result<T, E> {
        match self {
            Self::Write(s) => {
                let mut s = s.borrow_mut();
                let table = Arc::make_mut(s.multi.entry(name.into()).or_default());
                let old = table.clone();
                let result = f(table);
                table.account(&old);
                if *table != old {
                    s.writes = s.writes.wrapping_add(1);
                    if matches!(
                        name,
                        "dependencies.by_dependent" | "dependencies.by_dependency"
                    ) {
                        s.proof_writes = s.proof_writes.wrapping_add(1);
                    }
                }
                Ok(result)
            }
            _ => Err(E::Corrupted("read-only layer".into())),
        }
    }
}
type Changes = Rc<RefCell<std::collections::BTreeMap<String, std::collections::BTreeSet<Vec<u8>>>>>;
pub(super) const PUBLICATIONS: redb::TableDefinition<(u64, &str), &[u8]> =
    redb::TableDefinition::new("publications.keys");
pub(super) struct Tracked<T> {
    inner: T,
    changes: Changes,
    name: String,
}
impl<T> std::ops::Deref for Tracked<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.inner
    }
}
impl<T> std::ops::DerefMut for Tracked<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.inner
    }
}
impl<T> Tracked<T> {
    fn record<K: Key>(&self, key: &K::SelfType<'_>) {
        self.changes
            .as_ref()
            .borrow_mut()
            .entry(self.name.clone())
            .or_default()
            .insert(K::as_bytes(key).as_ref().to_vec());
    }
}
pub(super) struct Disk {
    inner: redb::WriteTransaction,
    changes: Changes,
}
impl std::ops::Deref for Disk {
    type Target = redb::WriteTransaction;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}
impl std::ops::DerefMut for Disk {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}
pub(super) fn disk(inner: redb::WriteTransaction) -> WriteTransaction {
    WriteTransaction::Disk(Disk {
        inner,
        changes: Default::default(),
    })
}
impl Disk {
    fn commit(self) -> Result<(), redb::CommitError> {
        let revision = self
            .inner
            .open_table(super::META)
            .map_err(|e| E::Corrupted(e.to_string()))?
            .get("project")?
            .and_then(|r| super::decode::<super::Project>(r.value()).ok())
            .map_or(0, |p| p.storage_revision);
        {
            let mut publications = self
                .inner
                .open_table(PUBLICATIONS)
                .map_err(|e| E::Corrupted(e.to_string()))?;
            for (name, keys) in self.changes.as_ref().borrow().iter() {
                let bytes = super::encode(keys).map_err(|e| E::Corrupted(e.to_string()))?;
                publications.insert((revision, name.as_str()), bytes.as_slice())?;
            }
        }
        self.inner.commit()
    }
    fn abort(self) -> Result<(), E> {
        self.inner.abort()
    }
}
/// Reconcile only keys named by publications since this context's pinned base.
/// Return changed semantic roots for ordinary reverse-dependency invalidation.
pub(super) fn refresh_layer(
    layer: &mut Layer,
    base: &ReadSnapshot,
    from: u64,
    to: u64,
) -> Result<Vec<u64>, crate::CoreError> {
    let mut previous = layer.clone();
    let mut roots = std::collections::BTreeSet::new();
    let publications = match base.open_table(PUBLICATIONS) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
        Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
    };
    for row in publications
        .range((from.saturating_add(1), "")..=(to, "\u{10ffff}"))
        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
    {
        let (key, bytes) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let name = key.value().1;
        let keys: Vec<Vec<u8>> = super::decode(bytes.value())?;
        if name == "@clear" {
            if keys.iter().any(|k| k == b"objects") {
                *layer = Layer {
                    semantic_base_epoch: layer.semantic_base_epoch.wrapping_add(1),
                    ..Default::default()
                };
                previous = layer.clone();
            } else {
                for key in keys {
                    let name = std::str::from_utf8(&key)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    layer.normal.remove(name);
                    layer.multi.remove(name);
                    previous.normal.remove(name);
                    previous.multi.remove(name);
                }
            }
            continue;
        }
        for key in keys {
            if let Some(table) = previous.normal.get_mut(name) {
                Arc::make_mut(table).rows.remove(&key);
            }
            if let Some(table) = previous.multi.get_mut(name) {
                Arc::make_mut(table).rows.remove(&key);
            }
            if matches!(
                name,
                "objects" | "sources.regions" | "files.inputs" | "names.versions"
            ) {
                roots.insert(<u64 as Value>::from_bytes(&key));
            }
            if name == "objects.by_name" {
                roots.insert(<(u64, &str) as Value>::from_bytes(&key).0);
            }
        }
    }
    compact_since(layer, base, Some(&previous))?;
    Ok(roots.into_iter().collect())
}
pub(super) enum ReadTransaction {
    Disk(redb::ReadTransaction),
    Memory {
        base: Arc<ReadSnapshot>,
        state: Arc<Layer>,
    },
}
pub(super) enum WriteTransaction {
    Disk(Disk),
    Memory {
        backend: Backend,
        original: Arc<Layer>,
        base: Arc<ReadSnapshot>,
        state: Rc<RefCell<Layer>>,
    },
}
impl ReadTransaction {
    pub(super) fn proof_write_epoch(&self) -> Option<u64> {
        match self {
            Self::Memory { state, .. } => Some(state.proof_writes),
            Self::Disk(_) => None,
        }
    }
    pub(super) fn read_signal_epoch(&self) -> u64 {
        match self {
            Self::Memory { state, .. } => state.semantic_base_epoch,
            Self::Disk(_) => 0,
        }
    }
    pub(super) fn memory(backend: &Backend) -> Self {
        let view = backend.view.read().unwrap();
        Self::Memory {
            base: view.0.transaction.clone(),
            state: view.1.clone(),
        }
    }
    pub(super) fn open_table<K: Key + 'static, V: Value + 'static>(
        &self,
        definition: redb::TableDefinition<K, V>,
    ) -> Result<Table<'_, K, V>, redb::TableError> {
        match self {
            Self::Disk(tx) => Ok(Table::Read(tx.open_table(definition)?)),
            Self::Memory { base, state } => {
                memory_table(base, Memory::Read(state.clone()), definition, false)
            }
        }
    }
    pub(super) fn open_multimap_table<K: Key + 'static, V: Key + 'static>(
        &self,
        definition: redb::MultimapTableDefinition<K, V>,
    ) -> Result<MultiTable<'_, K, V>, redb::TableError> {
        match self {
            Self::Disk(tx) => Ok(MultiTable::Read(tx.open_multimap_table(definition)?)),
            Self::Memory { base, state } => {
                memory_multi(base, Memory::Read(state.clone()), definition, false)
            }
        }
    }
}
impl WriteTransaction {
    pub(super) fn version_snapshot(&self) -> Option<VersionSnapshot> {
        match self {
            Self::Memory { state, .. } => {
                let state = state.as_ref().borrow();
                Some(std::array::from_fn(|i| {
                    state.normal.get(VERSION_TABLES[i]).cloned()
                }))
            }
            Self::Disk(_) => None,
        }
    }
    pub(super) fn changed_versions(&self, previous: &VersionSnapshot) -> Vec<u64> {
        let Self::Memory { state, .. } = self else {
            return vec![0];
        };
        let state = state.as_ref().borrow();
        let mut changed = Vec::new();
        for (i, before) in previous.iter().enumerate() {
            let after = state.normal.get(VERSION_TABLES[i]);
            if before
                .as_ref()
                .is_some_and(|table| table.cleared || table.dropped)
                != after.is_some_and(|table| table.cleared || table.dropped)
            {
                return vec![0];
            }
            let keys = match (before, after) {
                (Some(before), Some(after)) => {
                    use im::ordmap::DiffItem;
                    before
                        .rows
                        .diff(&after.rows)
                        .map(|item| match item {
                            DiffItem::Add(key, _)
                            | DiffItem::Remove(key, _)
                            | DiffItem::Update { new: (key, _), .. } => key,
                        })
                        .collect::<Vec<_>>()
                }
                (None, Some(after)) => after.rows.keys().collect(),
                (Some(before), None) => before.rows.keys().collect(),
                (None, None) => Vec::new(),
            };
            changed.extend(keys.into_iter().map(|key| <u64 as Value>::from_bytes(key)));
        }
        changed
    }
    pub(super) fn read_signal_epoch(&self) -> u64 {
        match self {
            Self::Memory { original, .. } => original.semantic_base_epoch,
            Self::Disk(_) => 0,
        }
    }
    pub(super) fn write_epoch(&self) -> Option<u64> {
        match self {
            Self::Memory { state, .. } => Some(state.as_ref().borrow().writes),
            Self::Disk(_) => None,
        }
    }
    pub(super) fn proof_write_epoch(&self) -> Option<u64> {
        match self {
            Self::Memory { state, .. } => Some(state.as_ref().borrow().proof_writes),
            Self::Disk(_) => None,
        }
    }
    pub(super) fn version_write_epoch(&self) -> Option<u64> {
        match self {
            Self::Memory { state, .. } => Some(state.as_ref().borrow().version_writes),
            Self::Disk(_) => None,
        }
    }
    pub(super) fn private_bytes(&self) -> u64 {
        match self {
            Self::Memory { state, .. } => state.as_ref().borrow().bytes(),
            _ => 0,
        }
    }
    pub(super) fn is_private_object(&self, id: u64) -> bool {
        match self {
            Self::Memory { state, .. } => {
                state.as_ref().borrow().normal.iter().any(|(name, table)| {
                    (name == "objects" || name == "objects.readiness")
                        && table
                            .rows
                            .contains_key(<u64 as Value>::as_bytes(&id).as_ref())
                })
            }
            _ => false,
        }
    }
    pub(super) fn layer_usage(&self) -> (u64, u64) {
        match self {
            Self::Memory { state, .. } => {
                let layer = state.as_ref().borrow();
                (layer.bytes(), layer.records())
            }
            _ => (0, 0),
        }
    }
    pub(super) fn memory(backend: &Backend) -> Self {
        let view = backend.view.read().unwrap();
        Self::Memory {
            backend: backend.clone(),
            original: view.1.clone(),
            base: view.0.transaction.clone(),
            state: Rc::new(RefCell::new((*view.1).clone())),
        }
    }
    pub(super) fn compact(&self) -> Result<(), crate::CoreError> {
        if let Self::Memory {
            base,
            state,
            original: previous,
            ..
        } = self
        {
            compact_since(&mut state.borrow_mut(), base, Some(&previous))?;
        }
        Ok(())
    }
    pub(super) fn open_table<K: Key + 'static, V: Value + 'static>(
        &self,
        definition: redb::TableDefinition<K, V>,
    ) -> Result<Table<'_, K, V>, redb::TableError> {
        match self {
            Self::Disk(tx) => Ok(Table::Write(Tracked {
                inner: tx.open_table(definition)?,
                changes: tx.changes.clone(),
                name: definition.name().into(),
            })),
            Self::Memory { base, state, .. } => {
                memory_table(base, Memory::Write(state.clone()), definition, true)
            }
        }
    }
    pub(super) fn open_multimap_table<K: Key + 'static, V: Key + 'static>(
        &self,
        definition: redb::MultimapTableDefinition<K, V>,
    ) -> Result<MultiTable<'_, K, V>, redb::TableError> {
        match self {
            Self::Disk(tx) => {
                let inner = tx.open_multimap_table(definition)?;
                let mut members = tx.open_table(redb::TableDefinition::new(&membership_name(
                    definition.name(),
                )))?;
                let mut markers = tx.open_table(INDEXED)?;
                if inner.len().map_err(redb::TableError::Storage)? == 0
                    && markers
                        .get(definition.name())
                        .map_err(redb::TableError::Storage)?
                        .is_none()
                {
                    members
                        .retain(|_, _| false)
                        .map_err(redb::TableError::Storage)?;
                    markers
                        .insert(definition.name(), 1)
                        .map_err(redb::TableError::Storage)?;
                }
                Ok(MultiTable::Write(IndexedMulti {
                    table: Tracked {
                        inner,
                        changes: tx.changes.clone(),
                        name: definition.name().into(),
                    },
                    members,
                }))
            }
            Self::Memory { base, state, .. } => {
                memory_multi(base, Memory::Write(state.clone()), definition, true)
            }
        }
    }
    pub(super) fn delete_table(
        &self,
        definition: impl TableHandle,
    ) -> Result<bool, redb::TableError> {
        match self {
            Self::Disk(tx) => {
                tx.changes
                    .borrow_mut()
                    .entry("@clear".into())
                    .or_default()
                    .insert(definition.name().as_bytes().to_vec());
                tx.delete_table(definition)
            }
            Self::Memory { state, .. } => {
                let mut state = state.borrow_mut();
                state.writes = state.writes.wrapping_add(1);
                state.proof_writes = state.proof_writes.wrapping_add(1);
                state.version_writes = state.version_writes.wrapping_add(1);
                Arc::make_mut(state.normal.entry(definition.name().into()).or_default()).clear();
                Ok(true)
            }
        }
    }
    pub(super) fn delete_multimap_table(
        &self,
        definition: impl MultimapTableHandle,
    ) -> Result<bool, redb::TableError> {
        match self {
            Self::Disk(tx) => {
                tx.delete_table(redb::TableDefinition::<(&[u8], &[u8]), u8>::new(
                    &membership_name(definition.name()),
                ))?;
                tx.open_table(INDEXED)?
                    .remove(definition.name())
                    .map_err(redb::TableError::Storage)?;
                tx.changes
                    .borrow_mut()
                    .entry("@clear".into())
                    .or_default()
                    .insert(definition.name().as_bytes().to_vec());
                tx.delete_multimap_table(definition)
            }
            Self::Memory { state, .. } => {
                let mut state = state.borrow_mut();
                state.writes = state.writes.wrapping_add(1);
                state.proof_writes = state.proof_writes.wrapping_add(1);
                state.version_writes = state.version_writes.wrapping_add(1);
                Arc::make_mut(state.multi.entry(definition.name().into()).or_default()).clear();
                Ok(true)
            }
        }
    }
    pub(super) fn set_durability(
        &mut self,
        durability: redb::Durability,
    ) -> Result<(), redb::SetDurabilityError> {
        if let Self::Disk(tx) = self {
            tx.set_durability(durability)?;
        }
        Ok(())
    }
    pub(super) fn commit(self) -> Result<(), redb::CommitError> {
        match self {
            Self::Disk(tx) => tx.commit(),
            Self::Memory {
                backend,
                state,
                original,
                ..
            } => {
                let mut view = backend.view.write().unwrap();
                let mut next = state.as_ref().borrow().clone();
                if !Arc::ptr_eq(&original, &view.1) {
                    if let Some(signals) = view.1.normal.get("objects.readiness") {
                        let keys = changed_keys(
                            original.normal.get("objects.readiness").map(|t| &t.rows),
                            &signals.rows,
                        );
                        let target = Arc::make_mut(
                            next.normal.entry("objects.readiness".into()).or_default(),
                        );
                        target.rows.order(<u64 as Key>::compare);
                        let old = target.clone();
                        let mut dirty_keys = Vec::new();
                        for key in keys {
                            if let Some(Some(marker)) = signals.rows.get(&key) {
                                if <u64 as Value>::from_bytes(marker) >= 2 {
                                    dirty_keys.push(key.clone());
                                    target.rows.insert(key, Some(marker.clone()));
                                }
                            }
                        }
                        target.account(&old);
                        let index = Arc::make_mut(
                            next.normal.entry("objects.dirty_index".into()).or_default(),
                        );
                        index.rows.order(<u64 as Key>::compare);
                        let old = index.clone();
                        for key in dirty_keys {
                            index.rows.insert(key, Some(Arc::new(vec![1])));
                        }
                        index.account(&old);
                    }
                    next.semantic_base_epoch =
                        next.semantic_base_epoch.max(view.1.semantic_base_epoch);
                }
                view.1 = Arc::new(next);
                Ok(())
            }
        }
    }
    pub(super) fn abort(self) -> Result<(), E> {
        match self {
            Self::Disk(tx) => tx.abort(),
            Self::Memory { .. } => Ok(()),
        }
    }
}
fn memory_table<'a, K: Key + 'static, V: Value + 'static>(
    base: &ReadSnapshot,
    state: Memory,
    definition: redb::TableDefinition<K, V>,
    write: bool,
) -> Result<Table<'a, K, V>, redb::TableError> {
    let name = definition.name().to_owned();
    let mut delta = state.normal(&name);
    if delta.dropped && !write {
        return Err(redb::TableError::TableDoesNotExist(name));
    }
    if write && (delta.dropped || !delta.created) {
        drop(delta);
        state
            .normal_write(&name, |d| {
                d.rows.order(K::compare);
                d.dropped = false;
                d.created = true;
            })
            .map_err(redb::TableError::Storage)?;
        delta = state.normal(&name);
    }
    let base = if delta.cleared {
        None
    } else {
        match base.open_table(definition) {
            Ok(table) => Some(table),
            Err(redb::TableError::TableDoesNotExist(_)) => None,
            Err(e) => return Err(e),
        }
    };
    if base.is_none() && !write && !delta.cleared && !delta.created && delta.rows.is_empty() {
        return Err(redb::TableError::TableDoesNotExist(name));
    }
    Ok(Table::Memory { base, state, name })
}
fn memory_multi<'a, K: Key + 'static, V: Key + 'static>(
    base: &ReadSnapshot,
    state: Memory,
    definition: redb::MultimapTableDefinition<K, V>,
    write: bool,
) -> Result<MultiTable<'a, K, V>, redb::TableError> {
    let name = definition.name().to_owned();
    let index = membership_index(base, &name)?;
    let mut delta = state.multi(&name);
    if delta.dropped && !write {
        return Err(redb::TableError::TableDoesNotExist(name));
    }
    if write && (delta.dropped || !delta.created) {
        drop(delta);
        state
            .multi_write(&name, |d| {
                d.rows.order(K::compare);
                d.dropped = false;
                d.created = true;
            })
            .map_err(redb::TableError::Storage)?;
        delta = state.multi(&name);
    }
    let base = if delta.cleared {
        None
    } else {
        match base.open_multimap_table(definition) {
            Ok(table) => Some(table),
            Err(redb::TableError::TableDoesNotExist(_)) => None,
            Err(e) => return Err(e),
        }
    };
    if base.is_none() && !write && !delta.cleared && !delta.created && delta.rows.is_empty() {
        return Err(redb::TableError::TableDoesNotExist(name));
    }
    Ok(MultiTable::Memory {
        base,
        state,
        name,
        index,
    })
}
pub(super) enum Table<'a, K: Key + 'static, V: Value + 'static> {
    Read(redb::ReadOnlyTable<K, V>),
    Write(Tracked<redb::Table<'a, K, V>>),
    Memory {
        base: Option<Arc<redb::ReadOnlyTable<K, V>>>,
        state: Memory,
        name: String,
    },
}
impl<K: Key + 'static, V: Value + 'static> Table<'_, K, V> {
    pub(super) fn get<'k>(&self, key: impl Borrow<K::SelfType<'k>>) -> Result<Option<Guard<V>>, E> {
        let key = key.borrow();
        match self {
            Self::Read(t) => t
                .get(key)
                .map(|v| v.map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()))),
            Self::Write(t) => t
                .get(key)
                .map(|v| v.map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()))),
            Self::Memory { base, state, name } => {
                let bytes = K::as_bytes(key);
                let delta = state.normal(name);
                let value = if let Some(value) = delta.rows.get(bytes.as_ref()) {
                    value.clone().map(Guard::shared)
                } else if delta.cleared {
                    None
                } else {
                    match base {
                        Some(t) => t.get(key).map(|v| {
                            v.map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()))
                        })?,
                        None => None,
                    }
                };
                Ok(value)
            }
        }
    }
    pub(super) fn insert<'k, 'v>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
        value: impl Borrow<V::SelfType<'v>>,
    ) -> Result<Option<Guard<V>>, E> {
        let key = key.borrow();
        let value = value.borrow();
        match self {
            Self::Write(t) => {
                let old = t
                    .get(key)?
                    .map(|r| Guard::new(V::as_bytes(&r.value()).as_ref().to_vec()));
                if old
                    .as_ref()
                    .is_some_and(|r| r.data.as_slice() == V::as_bytes(value).as_ref())
                {
                    return Ok(old);
                }
                t.record::<K>(key);
                t.insert(key, value)?;
                Ok(old)
            }
            Self::Memory { .. } => {
                let old = self.get(key)?;
                let Self::Memory { base, state, name } = self else {
                    unreachable!()
                };
                let bytes = V::as_bytes(value);
                let common = base
                    .as_ref()
                    .map(|table| table.get(key))
                    .transpose()?
                    .flatten();
                let same = common
                    .as_ref()
                    .map(|entry| {
                        equivalent(name, V::as_bytes(&entry.value()).as_ref(), bytes.as_ref())
                    })
                    .transpose()?
                    .unwrap_or(false);
                state.normal_write(name, |d| {
                    let key = K::as_bytes(key);
                    if same && !d.cleared {
                        d.rows.remove(key.as_ref());
                    } else {
                        d.rows.insert(
                            key.as_ref().to_vec(),
                            Some(Arc::new(bytes.as_ref().to_vec())),
                        );
                    }
                })?;
                Ok(old)
            }
            _ => Err(E::Corrupted("read-only table".into())),
        }
    }
    pub(super) fn remove<'k>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
    ) -> Result<Option<Guard<V>>, E> {
        let key = key.borrow();
        match self {
            Self::Write(t) => {
                let old = t
                    .remove(key)?
                    .map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()));
                if old.is_some() {
                    t.record::<K>(key);
                }
                Ok(old)
            }
            Self::Memory { .. } => {
                let old = self.get(key)?;
                let Self::Memory { base, state, name } = self else {
                    unreachable!()
                };
                let common = base
                    .as_ref()
                    .map(|table| table.get(key))
                    .transpose()?
                    .flatten()
                    .is_some();
                state.normal_write(name, |d| {
                    let key = K::as_bytes(key);
                    // Object tombstones also invalidate retained constructor
                    // indices when a private computed payload is evicted.
                    if name == "objects" || common && !d.cleared {
                        d.rows.insert(key.as_ref().to_vec(), None);
                    } else {
                        d.rows.remove(key.as_ref());
                    }
                })?;
                Ok(old)
            }
            _ => Err(E::Corrupted("read-only table".into())),
        }
    }
    pub(super) fn iter(&self) -> Result<Rows<'_, K, V>, E> {
        self.range::<K::SelfType<'static>>(..)
    }
    pub(super) fn range<'a, 'k, KR>(
        &'a self,
        range: impl RangeBounds<KR> + 'a + 'k,
    ) -> Result<Rows<'a, K, V>, E>
    where
        KR: Borrow<K::SelfType<'k>> + 'a + 'k,
        'k: 'a,
    {
        let owned = |b: Bound<&KR>| match b {
            Bound::Included(k) => Bound::Included(K::as_bytes(k.borrow()).as_ref().to_vec()),
            Bound::Excluded(k) => Bound::Excluded(K::as_bytes(k.borrow()).as_ref().to_vec()),
            Bound::Unbounded => Bound::Unbounded,
        };
        let lower = owned(range.start_bound());
        let upper = owned(range.end_bound());
        let cast = |row: Result<(redb::AccessGuard<'_, K>, redb::AccessGuard<'_, V>), E>| {
            row.map(|(k, v)| {
                (
                    Guard::new(K::as_bytes(&k.value()).as_ref().to_vec()),
                    Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()),
                )
            })
        };
        match self {
            Self::Read(t) => Ok(Box::new(t.range(range)?.map(cast))),
            Self::Write(t) => Ok(Box::new(t.range(range)?.map(cast))),
            Self::Memory { base, state, name } => {
                let delta = state.normal(name);
                let rows = delta
                    .rows
                    .range(lower.clone(), upper.clone())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect::<Vec<_>>();
                let base: Rows<'_, K, V> = if delta.cleared {
                    Box::new(std::iter::empty())
                } else {
                    match base {
                        Some(t) => Box::new(t.range(range)?.map(cast)),
                        None => Box::new(std::iter::empty()),
                    }
                };
                let rows = Merge {
                    base: base.peekable(),
                    delta: rows.into_iter().peekable(),
                };
                Ok(Box::new(rows))
            }
        }
    }
}
impl Table<'_, u64, &'static [u8]> {
    /// Inspect metadata in place. The flag is separate from the immutable body;
    /// callers must account for it when reading readiness, never for hashes.
    pub(super) fn inspect<T>(
        &self,
        id: u64,
        inspect: impl FnOnce(&[u8]) -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        match self {
            Self::Read(table) => table.get(id)?.map(|row| inspect(row.value())).transpose(),
            Self::Write(table) => table.get(id)?.map(|row| inspect(row.value())).transpose(),
            Self::Memory { base, state, name } => {
                let delta = state.normal(name);
                let key = <u64 as Value>::as_bytes(&id);
                if let Some(row) = delta.rows.get(key.as_ref()) {
                    return row.as_ref().map(|bytes| inspect(bytes)).transpose();
                }
                if delta.cleared {
                    return Ok(None);
                }
                base.as_ref()
                    .map(|t| t.get(id))
                    .transpose()?
                    .flatten()
                    .map(|row| inspect(row.value()))
                    .transpose()
            }
        }
    }
}

struct Merge<'a, K: Key + 'static, V: Value + 'static> {
    base: std::iter::Peekable<Rows<'a, K, V>>,
    delta: std::iter::Peekable<std::vec::IntoIter<(Vec<u8>, Option<Arc<Vec<u8>>>)>>,
}
impl<K: Key + 'static, V: Value + 'static> Iterator for Merge<'_, K, V> {
    type Item = Result<(Guard<K>, Guard<V>), E>;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let order = match (self.base.peek(), self.delta.peek()) {
                (Some(Err(_)), _) => return self.base.next(),
                (Some(Ok((key, _))), Some((other, _))) => K::compare(&key.data, other),
                (Some(_), None) => return self.base.next(),
                (None, Some(_)) => Ordering::Greater,
                (None, None) => return None,
            };
            if order == Ordering::Less {
                return self.base.next();
            }
            if order == Ordering::Equal {
                self.base.next();
            }
            let (key, value) = self.delta.next().unwrap();
            if let Some(value) = value {
                return Some(Ok((Guard::new(key), Guard::shared(value))));
            }
        }
    }
}
pub(super) enum MultiTable<'a, K: Key + 'static, V: Key + 'static> {
    Read(redb::ReadOnlyMultimapTable<K, V>),
    Write(IndexedMulti<'a, K, V>),
    Memory {
        base: Option<Arc<redb::ReadOnlyMultimapTable<K, V>>>,
        state: Memory,
        name: String,
        index: Option<Arc<redb::ReadOnlyTable<(&'static [u8], &'static [u8]), u8>>>,
    },
}
fn owned_values<'a, V: Key + 'static>(
    values: impl Iterator<Item = Result<redb::AccessGuard<'a, V>, E>>,
) -> Result<Values<V>, E> {
    Ok(values
        .map(|v| v.map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec())))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(Ok)
        .collect::<Vec<_>>()
        .into_iter())
}
impl<K: Key + 'static, V: Key + 'static> MultiTable<'_, K, V> {
    pub(super) fn get<'k>(&self, key: impl Borrow<K::SelfType<'k>>) -> Result<Values<V>, E> {
        let key = key.borrow();
        match self {
            Self::Read(t) => owned_values(t.get(key)?),
            Self::Write(t) => owned_values(t.get(key)?),
            Self::Memory {
                base, state, name, ..
            } => {
                let delta = state.multi(name);
                let keybytes = K::as_bytes(key);
                let values = if delta.cleared {
                    Vec::new()
                } else {
                    match base {
                        Some(t) => owned_values(t.get(key)?)?.collect::<Result<Vec<_>, _>>()?,
                        None => Vec::new(),
                    }
                };
                let mut values = values
                    .into_iter()
                    .map(|v| ((*v.data).clone(), v))
                    .collect::<std::collections::BTreeMap<_, _>>();
                if let Some(edits) = delta.rows.get(keybytes.as_ref()) {
                    if edits.cleared {
                        values.clear()
                    }
                    for value in &edits.remove {
                        values.remove(value);
                    }
                    for value in &edits.add {
                        values.insert(value.clone(), Guard::new(value.clone()));
                    }
                }
                let mut values = values.into_values().collect::<Vec<_>>();
                values.sort_by(|a, b| V::compare(&a.data, &b.data));
                Ok(values.into_iter().map(Ok).collect::<Vec<_>>().into_iter())
            }
        }
    }
    fn contains<'k, 'v>(&self, key: &K::SelfType<'k>, value: &V::SelfType<'v>) -> Result<bool, E> {
        if let Self::Memory {
            base,
            state,
            name,
            index,
        } = self
        {
            let delta = state.multi(name);
            let keybytes = K::as_bytes(key);
            let bytes = V::as_bytes(value);
            if let Some(edits) = delta.rows.get(keybytes.as_ref()) {
                if edits.add.contains(bytes.as_ref()) {
                    return Ok(true);
                }
                if edits.cleared || edits.remove.contains(bytes.as_ref()) {
                    return Ok(false);
                }
            }
            if delta.cleared {
                return Ok(false);
            }
            if let Some(index) = index {
                return Ok(index.get((keybytes.as_ref(), bytes.as_ref()))?.is_some());
            }
            let Some(base) = base else {
                return Ok(false);
            };
            let mut values = base.get(key)?;
            // Private IDs sort above saved IDs. Avoid copying or scanning a
            // high-fanout base dependency list for every new private edge.
            if let Some(last) = values.next_back() {
                match V::compare(V::as_bytes(&last?.value()).as_ref(), bytes.as_ref()) {
                    Ordering::Less => return Ok(false),
                    Ordering::Equal => return Ok(true),
                    _ => {}
                }
            } else {
                return Ok(false);
            }
            for current in values {
                match V::compare(V::as_bytes(&current?.value()).as_ref(), bytes.as_ref()) {
                    Ordering::Less => {}
                    Ordering::Equal => return Ok(true),
                    Ordering::Greater => return Ok(false),
                }
            }
            Ok(false)
        } else {
            let bytes = V::as_bytes(value);
            Ok(self
                .get(key)?
                .any(|v| v.is_ok_and(|v| v.data.as_slice() == bytes.as_ref())))
        }
    }
    pub(super) fn insert<'k, 'v>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
        value: impl Borrow<V::SelfType<'v>>,
    ) -> Result<bool, E> {
        let key = key.borrow();
        let value = value.borrow();
        match self {
            Self::Write(t) => {
                let existed = t.insert(key, value)?;
                if !existed {
                    t.members
                        .insert((K::as_bytes(key).as_ref(), V::as_bytes(value).as_ref()), 1)?;
                    t.record::<K>(key);
                }
                Ok(existed)
            }
            Self::Memory { .. } => {
                let bytes = V::as_bytes(value).as_ref().to_vec();
                let exists = self.contains(key, value)?;
                if exists {
                    return Ok(true);
                }
                let Self::Memory {
                    base, state, name, ..
                } = self
                else {
                    unreachable!()
                };
                state.multi_write(name, |d| -> Result<(), E> {
                    let keybytes = K::as_bytes(key);
                    let edits = d.rows.entry(keybytes.as_ref().to_vec()).or_default();
                    // A removed common member becomes a passthrough again.
                    if edits.remove.remove(&bytes).is_none() || edits.cleared || d.cleared {
                        edits.add.insert(bytes);
                    }
                    // Replacing a dependency list often reconstructs exactly
                    // its common contents. Keep no copy of that index row.
                    let restored = if edits.cleared && !d.cleared && edits.remove.is_empty() {
                        if let Some(base) = base {
                            let mut values = base.get(key)?;
                            if values.len() == edits.add.len() as u64 {
                                let mut same = true;
                                for value in &mut values {
                                    if !edits.add.contains(V::as_bytes(&value?.value()).as_ref()) {
                                        same = false;
                                        break;
                                    }
                                }
                                same
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if restored || edits.add.is_empty() && edits.remove.is_empty() && !edits.cleared
                    {
                        d.rows.remove(keybytes.as_ref());
                    }
                    Ok(())
                })??;
                Ok(exists)
            }
            _ => Err(E::Corrupted("read-only multimap".into())),
        }
    }
    pub(super) fn remove<'k, 'v>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
        value: impl Borrow<V::SelfType<'v>>,
    ) -> Result<bool, E> {
        let key = key.borrow();
        let value = value.borrow();
        match self {
            Self::Write(t) => {
                let removed = t.remove(key, value)?;
                if removed {
                    t.members
                        .remove((K::as_bytes(key).as_ref(), V::as_bytes(value).as_ref()))?;
                    t.record::<K>(key);
                }
                Ok(removed)
            }
            Self::Memory { .. } => {
                let bytes = V::as_bytes(value).as_ref().to_vec();
                let exists = self.contains(key, value)?;
                let Self::Memory { state, name, .. } = self else {
                    unreachable!()
                };
                if !exists {
                    return Ok(false);
                }
                state.multi_write(name, |d| {
                    let keybytes = K::as_bytes(key);
                    let edits = d.rows.entry(keybytes.as_ref().to_vec()).or_default();
                    if edits.add.remove(&bytes).is_none() && !edits.cleared && !d.cleared {
                        edits.remove.insert(bytes);
                    }
                    if edits.add.is_empty() && edits.remove.is_empty() && !edits.cleared {
                        d.rows.remove(keybytes.as_ref());
                    }
                })?;
                Ok(exists)
            }
            _ => Err(E::Corrupted("read-only multimap".into())),
        }
    }
    pub(super) fn remove_all<'k>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
    ) -> Result<Values<V>, E> {
        let key = key.borrow();
        match self {
            Self::Write(t) => {
                let values = owned_values(t.remove_all(key)?)?;
                if values.len() != 0 {
                    for value in values.as_slice() {
                        if let Ok(value) = value {
                            t.members
                                .remove((K::as_bytes(key).as_ref(), value.data.as_slice()))?;
                        }
                    }
                    t.record::<K>(key);
                }
                Ok(values)
            }
            Self::Memory { .. } => {
                let values = self.get(key)?;
                let Self::Memory {
                    base, state, name, ..
                } = self
                else {
                    unreachable!()
                };
                let common = base
                    .as_ref()
                    .map(|table| table.get(key))
                    .transpose()?
                    .is_some_and(|values| values.len() > 0);
                state.multi_write(name, |d| {
                    let keybytes = K::as_bytes(key);
                    if common && !d.cleared {
                        let edits = d.rows.entry(keybytes.as_ref().to_vec()).or_default();
                        edits.cleared = true;
                        edits.add.clear();
                        edits.remove.clear();
                    } else {
                        d.rows.remove(keybytes.as_ref());
                    }
                })?;
                Ok(values)
            }
            _ => Err(E::Corrupted("read-only multimap".into())),
        }
    }
    pub(super) fn iter(&self) -> Result<MultiRows<'_, K, V>, E> {
        self.range::<K::SelfType<'static>>(..)
    }
    pub(super) fn range<'a, 'k, KR>(
        &'a self,
        range: impl RangeBounds<KR> + 'a + 'k,
    ) -> Result<MultiRows<'a, K, V>, E>
    where
        KR: Borrow<K::SelfType<'k>> + 'a + 'k,
        'k: 'a,
    {
        let owned = |b: Bound<&KR>| match b {
            Bound::Included(k) => Bound::Included(K::as_bytes(k.borrow()).as_ref().to_vec()),
            Bound::Excluded(k) => Bound::Excluded(K::as_bytes(k.borrow()).as_ref().to_vec()),
            Bound::Unbounded => Bound::Unbounded,
        };
        let lower = owned(range.start_bound());
        let upper = owned(range.end_bound());
        let cast = |row: Result<(redb::AccessGuard<'_, K>, redb::MultimapValue<'_, V>), E>| {
            row.and_then(|(k, v)| {
                Ok((
                    Guard::new(K::as_bytes(&k.value()).as_ref().to_vec()),
                    owned_values(v)?,
                ))
            })
        };
        match self {
            Self::Read(t) => Ok(Box::new(t.range(range)?.map(cast))),
            Self::Write(t) => Ok(Box::new(t.range(range)?.map(cast))),
            Self::Memory {
                base, state, name, ..
            } => {
                let delta = state.multi(name);
                let keys = delta
                    .rows
                    .range(lower, upper)
                    .map(|(k, _)| k.clone())
                    .collect::<Vec<_>>();
                let mut saved_keys = Vec::new();
                // Only matching keys are materialized; no full-layer sort.
                if !delta.cleared {
                    if let Some(t) = base {
                        for row in t.range(range)? {
                            let (k, _) = row?;
                            saved_keys.push(K::as_bytes(&k.value()).as_ref().to_vec());
                        }
                    }
                }
                let mut private = keys.into_iter().peekable();
                let mut saved = saved_keys.into_iter().peekable();
                let mut keys = Vec::new();
                while private.peek().is_some() || saved.peek().is_some() {
                    let ordering = match (private.peek(), saved.peek()) {
                        (Some(a), Some(b)) => K::compare(a, b),
                        (Some(_), None) => Ordering::Less,
                        _ => Ordering::Greater,
                    };
                    if ordering == Ordering::Less {
                        keys.push(private.next().unwrap());
                    } else {
                        if ordering == Ordering::Equal {
                            private.next();
                        }
                        keys.push(saved.next().unwrap());
                    }
                }
                let mut rows = Vec::new();
                for key in keys {
                    let values = self.get(K::from_bytes(&key))?;
                    if values.len() > 0 {
                        rows.push(Ok((Guard::new(key), values)));
                    }
                }
                Ok(Box::new(rows.into_iter()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unit_compaction_does_not_inspect_untouched_payloads() {
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let saved = database.begin_write().unwrap();
        saved
            .open_table(super::super::OBJECTS)
            .unwrap()
            .insert(1, b"saved".as_slice())
            .unwrap();
        saved.commit().unwrap();
        let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
        let first = WriteTransaction::memory(&backend);
        // A sentinel: comparing these as object records would fail decoding.
        let WriteTransaction::Memory { state, .. } = &first else {
            unreachable!()
        };
        Memory::Write(state.clone())
            .normal_write("objects", |table| {
                table.rows.insert(
                    1u64.to_le_bytes().to_vec(),
                    Some(Arc::new(b"private".to_vec())),
                );
            })
            .unwrap();
        first.commit().unwrap();
        let next = WriteTransaction::memory(&backend);
        next.open_table(super::super::FILE_PATHS)
            .unwrap()
            .insert("one.lua", 2)
            .unwrap();
        next.compact().unwrap();
        assert_eq!(
            next.open_table(super::super::OBJECTS)
                .unwrap()
                .get(1)
                .unwrap()
                .unwrap()
                .value(),
            b"private"
        );
    }

    #[test]
    #[ignore = "isolated release timing check: typeql-dev check"]
    fn one_record_commit_scaling_stays_within_twenty_percent() {
        use super::super::{encode, Record, Role, OBJECTS};
        let record = |id, value| {
            encode(&Record {
                id,
                kind: Role::Definition.kind(),
                role: Role::Definition,
                deleted: false,
                built_revision: 0,
                semantic_hash: None,
                semantic_key: None,
                body: serde_json::json!({"kind":"Literal","value":value}),
            })
            .unwrap()
        };
        let mut layers = Vec::new();
        for size in [2_000, 20_000] {
            let database = Arc::new(
                redb::Database::builder()
                    .create_with_backend(redb::backends::InMemoryBackend::new())
                    .unwrap(),
            );
            let saved = disk(database.begin_write().unwrap());
            {
                let mut edges = saved.open_multimap_table(super::super::DEPENDENTS).unwrap();
                for value in 0..size {
                    edges.insert(7, value).unwrap();
                }
            }
            saved.commit().unwrap();
            let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
            let first = WriteTransaction::memory(&backend);
            for id in 0..size {
                first
                    .open_table(OBJECTS)
                    .unwrap()
                    .insert(id, record(id, id).as_slice())
                    .unwrap();
            }
            first.commit().unwrap();
            layers.push(backend);
        }
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..9 {
            for index in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let mut total = std::time::Duration::ZERO;
                for value in 0..2_000 {
                    let tx = WriteTransaction::memory(&layers[index]);
                    tx.open_table(OBJECTS)
                        .unwrap()
                        .insert(7, record(7, value).as_slice())
                        .unwrap();
                    let target = if index == 0 { 1_999 } else { 19_999 };
                    {
                        let mut edges = tx.open_multimap_table(super::super::DEPENDENTS).unwrap();
                        if value % 2 == 0 {
                            edges.remove(7, target).unwrap();
                        } else {
                            edges.insert(7, target).unwrap();
                        }
                    }
                    let started = std::time::Instant::now();
                    tx.compact().unwrap();
                    tx.commit().unwrap();
                    total += started.elapsed();
                }
                samples[index].push(total.as_nanos() as f64 / 2_000.0);
            }
        }
        for sample in &mut samples {
            sample.sort_by(f64::total_cmp);
        }
        let small = samples[0][4];
        let large = samples[1][4];
        eprintln!(
            "one-record commit: 2k={small:.0}ns, 20k={large:.0}ns, ratio={:.3}",
            large / small
        );
        assert!(
            large <= small * 1.20,
            "one-record commit grew by more than 20%: {small} -> {large}"
        );
    }

    #[test]
    fn one_record_units_keep_snapshots_and_incremental_accounting_at_both_scales() {
        const NORMAL: redb::TableDefinition<u64, u64> = redb::TableDefinition::new("normal");
        for size in [2_000, 20_000] {
            let database = Arc::new(
                redb::Database::builder()
                    .create_with_backend(redb::backends::InMemoryBackend::new())
                    .unwrap(),
            );
            let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
            let first = WriteTransaction::memory(&backend);
            for id in 0..size {
                first.open_table(NORMAL).unwrap().insert(id, id).unwrap();
            }
            assert_eq!(first.private_bytes(), size * 48);
            first.commit().unwrap();
            let reader = ReadTransaction::memory(&backend);
            let old = backend.view.read().unwrap().1.clone();
            let next = WriteTransaction::memory(&backend);
            next.open_table(NORMAL).unwrap().insert(7, 99).unwrap();
            let WriteTransaction::Memory { state, .. } = &next else {
                unreachable!()
            };
            assert_eq!(
                changed_keys(
                    Some(&old.normal["normal"].rows),
                    &state.as_ref().borrow().normal["normal"].rows
                )
                .len(),
                1
            );
            assert_eq!(next.private_bytes(), size * 48);
            next.commit().unwrap();
            assert_eq!(
                reader
                    .open_table(NORMAL)
                    .unwrap()
                    .get(7)
                    .unwrap()
                    .unwrap()
                    .value(),
                7
            );
            assert_eq!(
                ReadTransaction::memory(&backend)
                    .open_table(NORMAL)
                    .unwrap()
                    .get(7)
                    .unwrap()
                    .unwrap()
                    .value(),
                99
            );
            let rollback = WriteTransaction::memory(&backend);
            rollback.open_table(NORMAL).unwrap().remove(7).unwrap();
            assert_eq!(rollback.private_bytes(), (size - 1) * 48);
            rollback.abort().unwrap();
            assert_eq!(backend.bytes(), size * 48);
        }
    }
    #[test]
    fn reading_open_private_tables_does_not_clone_their_record_layers() {
        const NORMAL: redb::TableDefinition<u64, u64> = redb::TableDefinition::new("normal");
        const MULTI: redb::MultimapTableDefinition<u64, u64> =
            redb::MultimapTableDefinition::new("multi");
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let saved = database.begin_write().unwrap();
        {
            saved.open_table(NORMAL).unwrap();
            saved.open_multimap_table(MULTI).unwrap();
        }
        saved.commit().unwrap();
        let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
        let transaction = WriteTransaction::memory(&backend);
        transaction
            .open_table(NORMAL)
            .unwrap()
            .insert(1, 7)
            .unwrap();
        transaction
            .open_multimap_table(MULTI)
            .unwrap()
            .insert(1, 7)
            .unwrap();
        let WriteTransaction::Memory { state, .. } = &transaction else {
            unreachable!()
        };
        let normal = state.as_ref().borrow().normal["normal"].clone();
        let multi = state.as_ref().borrow().multi["multi"].clone();
        for _ in 0..100 {
            assert_eq!(
                transaction
                    .open_table(NORMAL)
                    .unwrap()
                    .get(1)
                    .unwrap()
                    .unwrap()
                    .value(),
                7
            );
            assert_eq!(
                transaction
                    .open_multimap_table(MULTI)
                    .unwrap()
                    .get(1)
                    .unwrap()
                    .len(),
                1
            );
        }
        assert!(Arc::ptr_eq(
            &normal,
            &state.as_ref().borrow().normal["normal"]
        ));
        assert!(Arc::ptr_eq(&multi, &state.as_ref().borrow().multi["multi"]));
        transaction
            .open_table(NORMAL)
            .unwrap()
            .insert(2, 8)
            .unwrap();
        transaction
            .open_multimap_table(MULTI)
            .unwrap()
            .insert(2, 8)
            .unwrap();
        assert_eq!(normal.rows.len(), 1);
        assert_eq!(multi.rows.len(), 1);
        assert!(!Arc::ptr_eq(
            &normal,
            &state.as_ref().borrow().normal["normal"]
        ));
        assert!(!Arc::ptr_eq(
            &multi,
            &state.as_ref().borrow().multi["multi"]
        ));
    }
    #[test]
    fn unchanged_and_reverted_writes_leave_no_private_payload_or_index_copies() {
        const NORMAL: redb::TableDefinition<u64, u64> = redb::TableDefinition::new("normal");
        const MULTI: redb::MultimapTableDefinition<u64, u64> =
            redb::MultimapTableDefinition::new("multi");
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let saved = database.begin_write().unwrap();
        saved.open_table(NORMAL).unwrap().insert(7, 123).unwrap();
        {
            let mut table = saved.open_multimap_table(MULTI).unwrap();
            for value in [1, 128, 256, 1000] {
                table.insert(7, value).unwrap();
            }
        }
        saved.commit().unwrap();
        let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
        let tx = WriteTransaction::memory(&backend);
        for _ in 0..1000 {
            assert_eq!(
                tx.open_table(NORMAL)
                    .unwrap()
                    .insert(7, 123)
                    .unwrap()
                    .unwrap()
                    .value(),
                123
            );
            assert!(tx
                .open_multimap_table(MULTI)
                .unwrap()
                .insert(7, 256)
                .unwrap());
        }
        assert_eq!(tx.private_bytes(), 0);
        {
            let mut table = tx.open_table(NORMAL).unwrap();
            table.insert(7, 999).unwrap();
            table.insert(7, 123).unwrap();
            table.remove(7).unwrap();
            table.insert(7, 123).unwrap();
            table.insert(8, 99).unwrap();
            table.remove(8).unwrap();
        }
        {
            let mut table = tx.open_multimap_table(MULTI).unwrap();
            table.remove(7, 128).unwrap();
            table.insert(7, 128).unwrap();
            table.insert(7, 999).unwrap();
            table.remove(7, 999).unwrap();
            table.remove_all(7).unwrap();
            for value in [1, 128, 256, 1000] {
                table.insert(7, value).unwrap();
            }
            assert_eq!(
                table
                    .get(7)
                    .unwrap()
                    .map(|v| v.unwrap().value())
                    .collect::<Vec<_>>(),
                vec![1, 128, 256, 1000]
            );
            table.insert(8, 99).unwrap();
            table.remove_all(8).unwrap();
        }
        assert_eq!(tx.private_bytes(), 0);
    }

    #[test]
    fn identical_cleared_name_sets_are_common_but_different_clears_keep_tombstones() {
        use super::super::NAMES;
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let saved = database.begin_write().unwrap();
        saved
            .open_multimap_table(NAMES)
            .unwrap()
            .insert((7, "field"), 11)
            .unwrap();
        saved.commit().unwrap();
        let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
        let transaction = WriteTransaction::memory(&backend);
        let mut names = transaction.open_multimap_table(NAMES).unwrap();
        names.remove_all((7, "field")).unwrap();
        names.insert((7, "field"), 11).unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage(), (0, 0));
        names.remove_all((7, "field")).unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage().1, 1);
        assert_eq!(names.get((7, "field")).unwrap().len(), 0);
        names.insert((7, "field"), 12).unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage().1, 1);
        assert_eq!(
            names
                .get((7, "field"))
                .unwrap()
                .map(|v| v.unwrap().value())
                .collect::<Vec<_>>(),
            vec![12]
        );
    }
    #[test]
    fn native_compaction_preserves_nonfinite_payloads_without_json_conversion() {
        let encode = |revision, value| {
            super::super::encode(&super::super::Record {
                id: 1,
                kind: super::super::Role::Expression.kind(),
                role: super::super::Role::Expression,
                deleted: false,
                built_revision: revision,
                semantic_hash: None,
                semantic_key: None,
                body: value,
            })
            .unwrap()
        };
        let saved = encode(1, f64::NAN);
        assert!(equivalent("objects", &saved, &encode(2, f64::NAN)).unwrap());
        assert!(!equivalent("objects", &saved, &encode(2, f64::INFINITY)).unwrap());
        assert!(!equivalent("objects", &saved, &encode(2, 0.0)).unwrap());
    }
    #[test]
    fn identical_objects_drop_build_stamps_and_encoding_copies_without_reviving_stale_rows() {
        use super::super::{encode, Record, Role, State, OBJECTS};
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let row = Record {
            id: 1,
            kind: Role::Definition.kind(),
            role: Role::Definition,
            deleted: false,
            built_revision: 1,
            semantic_hash: Some([1; 32]),
            semantic_key: None,
            body: super::super::facade::Definition::Literal {
                value: serde_json::json!({"z":1,"a":2}),
            },
        };
        let bytes = encode(&row).unwrap();
        let saved = database.begin_write().unwrap();
        saved
            .open_table(OBJECTS)
            .unwrap()
            .insert(1, bytes.as_slice())
            .unwrap();
        saved.commit().unwrap();
        let ready = database.begin_write().unwrap();
        ready
            .open_table(super::super::READINESS)
            .unwrap()
            .insert(1, State::Current as u64)
            .unwrap();
        ready.commit().unwrap();
        let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
        let transaction = WriteTransaction::memory(&backend);
        let mut copy: Record<serde_json::Value> = super::super::decode(&bytes).unwrap();
        copy.built_revision = 2;
        let normalized = encode(&copy).unwrap();
        assert_ne!(bytes, normalized);
        transaction
            .open_table(OBJECTS)
            .unwrap()
            .insert(1, normalized.as_slice())
            .unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage(), (0, 0));
        transaction.set_readiness(1, State::Stale).unwrap();
        transaction
            .open_table(OBJECTS)
            .unwrap()
            .insert(1, encode(&copy).unwrap().as_slice())
            .unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage().1, 2);
        assert_eq!(transaction.readiness(1).unwrap(), Some(State::Stale));
        transaction.set_readiness(1, State::Current).unwrap();
        copy.body["value"]["z"] = serde_json::json!(3);
        transaction
            .open_table(OBJECTS)
            .unwrap()
            .insert(1, encode(&copy).unwrap().as_slice())
            .unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage().1, 1);
        transaction
            .open_table(OBJECTS)
            .unwrap()
            .insert(1, normalized.as_slice())
            .unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage(), (0, 0));
        transaction.open_table(OBJECTS).unwrap().remove(1).unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage().1, 1);
    }
    #[test]
    fn sparse_multimap_keeps_membership_order_and_tombstones_at_high_fanout() {
        const TABLE: redb::MultimapTableDefinition<u64, u64> =
            redb::MultimapTableDefinition::new("fanout");
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let saved = disk(database.begin_write().unwrap());
        {
            let mut table = saved.open_multimap_table(TABLE).unwrap();
            for value in [1, 128, 256, 1000] {
                table.insert(7, value).unwrap();
            }
        }
        saved.commit().unwrap();
        let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
        let transaction = WriteTransaction::memory(&backend);
        let mut table = transaction.open_multimap_table(TABLE).unwrap();
        assert!(table.insert(7, 256).unwrap());
        assert!(table.remove(7, 128).unwrap());
        assert!(!table.remove(7, 128).unwrap());
        assert!(!table.insert(7, 128).unwrap());
        for value in (1 << 52)..(1 << 52) + 10_000 {
            assert!(!table.insert(7, value).unwrap());
        }
        assert!(table.insert(7, (1 << 52) + 23).unwrap());
        let values = table
            .get(7)
            .unwrap()
            .map(|v| v.unwrap().value())
            .collect::<Vec<_>>();
        assert_eq!(&values[..4], &[1, 128, 256, 1000]);
        assert_eq!(values.len(), 10_004);
        assert!(values.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(table.remove_all(7).unwrap().len(), 10_004);
        assert!(!table.insert(7, 256).unwrap());
        assert_eq!(
            table
                .get(7)
                .unwrap()
                .map(|v| v.unwrap().value())
                .collect::<Vec<_>>(),
            vec![256]
        );
    }
}

fn changed_keys<V: Clone + PartialEq>(
    old: Option<&super::ordered::Rows<V>>,
    new: &super::ordered::Rows<V>,
) -> Vec<Vec<u8>> {
    use im::ordmap::DiffItem;
    match old {
        None => new.keys().cloned().collect(),
        Some(old) => old
            .diff(new)
            .filter_map(|item| match item {
                DiffItem::Add(k, _) | DiffItem::Update { new: (k, _), .. } => Some(k.clone()),
                DiffItem::Remove(..) => None,
            })
            .collect(),
    }
}

macro_rules! readiness_reader {
    ($tx:ty) => {
        impl $tx {
            pub(super) fn readiness(
                &self,
                id: u64,
            ) -> Result<Option<super::State>, crate::CoreError> {
                let table = self
                    .open_table(super::READINESS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|v| {
                        if v.value() == 0 {
                            super::State::Current
                        } else {
                            super::State::Stale
                        }
                    }))
            }
        }
    };
}
readiness_reader!(ReadTransaction);
readiness_reader!(WriteTransaction);
impl WriteTransaction {
    pub(super) fn set_readiness(
        &self,
        id: u64,
        state: super::State,
    ) -> Result<(), crate::CoreError> {
        self.open_table(super::READINESS)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .insert(id, state as u64)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let mut index = self
            .open_table(super::DIRTY)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        if state == super::State::Stale {
            index
                .insert(id, 1)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        } else {
            index
                .remove(id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        }
        Ok(())
    }
}

impl WriteTransaction {
    pub(super) fn signal_epoch(&self, epoch: u64) {
        if let Self::Memory { state, .. } = self {
            state.borrow_mut().semantic_base_epoch += epoch;
        }
    }
}

#[cfg(test)]
mod signal_tests {
    use super::*;
    #[test]
    fn old_units_cannot_erase_newer_dirty_generations() {
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let tx = database.begin_write().unwrap();
        tx.open_table(super::super::READINESS)
            .unwrap()
            .insert(1, 0)
            .unwrap();
        tx.open_table(super::super::DIRTY).unwrap();
        tx.commit().unwrap();
        let backend = Backend::new(super::super::overlay::Snapshot::new(database).unwrap());
        let pinned = ReadTransaction::memory(&backend);
        for generation in 2..5 {
            let older = WriteTransaction::memory(&backend);
            older
                .set_readiness(1, super::super::State::Current)
                .unwrap();
            let signal = WriteTransaction::memory(&backend);
            signal.set_readiness(1, super::super::State::Stale).unwrap();
            signal
                .open_table(super::super::READINESS)
                .unwrap()
                .insert(1, generation)
                .unwrap();
            signal.signal_epoch(1);
            signal.commit().unwrap();
            assert_eq!(older.read_signal_epoch(), generation - 2);
            older.commit().unwrap();
            let current = ReadTransaction::memory(&backend);
            assert_eq!(current.read_signal_epoch(), generation - 1);
            assert_eq!(
                current.readiness(1).unwrap(),
                Some(super::super::State::Stale)
            );
            assert_eq!(
                current
                    .open_table(super::super::READINESS)
                    .unwrap()
                    .get(1)
                    .unwrap()
                    .unwrap()
                    .value(),
                generation
            );
            assert!(current
                .open_table(super::super::DIRTY)
                .unwrap()
                .get(1)
                .unwrap()
                .is_some());
        }
        assert_eq!(
            pinned.readiness(1).unwrap(),
            Some(super::super::State::Current)
        );
        assert_eq!(pinned.read_signal_epoch(), 0);
        let resolved = WriteTransaction::memory(&backend);
        resolved
            .set_readiness(1, super::super::State::Current)
            .unwrap();
        resolved.commit().unwrap();
        assert_eq!(
            ReadTransaction::memory(&backend).readiness(1).unwrap(),
            Some(super::super::State::Current)
        );
    }
}

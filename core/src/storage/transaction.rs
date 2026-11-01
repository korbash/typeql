//! The same typed tables over a saved redb transaction or a sparse record layer.
//! Private writes never acquire the database writer and never copy a database.
use super::overlay::{Backend, Layer, Multi, Normal};
use redb::{Key, MultimapTableHandle, ReadableMultimapTable, ReadableTable, TableHandle, Value};
use std::{
    borrow::Borrow,
    cell::RefCell,
    cmp::Ordering,
    marker::PhantomData,
    ops::{Bound, RangeBounds},
    rc::Rc,
    sync::Arc,
};
// Build stamps and MessagePack map ordering do not distinguish an object
// from its saved counterpart. Readiness and every payload field still do.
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
    let saved_flags = super::record_field::<super::State>(saved, "state")
        .map_err(|e| E::Corrupted(e.to_string()))?;
    let incoming_flags = super::record_field::<super::State>(incoming, "state")
        .map_err(|e| E::Corrupted(e.to_string()))?;
    if saved_flags.map(|v| v.0) != incoming_flags.map(|v| v.0) {
        return Ok(false);
    }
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
        && saved.state == incoming.state
        && saved.deleted == incoming.deleted
        && saved.semantic_key == incoming.semantic_key
        && saved.semantic_hash == incoming.semantic_hash
        && saved.body == incoming.body)
}
/// Discard rows which became common after a builder publication. Tombstones
/// remain when the replacement base still contains the deleted row.
pub(super) fn compact_layer(
    layer: &mut Layer,
    base: &redb::ReadTransaction,
) -> Result<(), crate::CoreError> {
    compact_since(layer, base, None)
}
fn compact_since(
    layer: &mut Layer,
    base: &redb::ReadTransaction,
    previous: Option<&Layer>,
) -> Result<(), crate::CoreError> {
    fn compact<K: Key + 'static, V: Value + 'static>(
        layer: &mut Layer,
        base: &redb::ReadTransaction,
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
        base: &redb::ReadTransaction,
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
    compact_multi(layer, base, super::DEPENDENCIES, previous)?;
    compact_multi(layer, base, super::DEPENDENTS, previous)?;
    compact(layer, base, super::META, previous)?;
    compact(layer, base, super::OBJECTS, previous)?;
    compact(layer, base, super::FILES, previous)?;
    compact(layer, base, super::FILE_INPUTS, previous)?;
    compact(layer, base, super::FILE_PATHS, previous)?;
    compact(layer, base, super::LOOKUP, previous)?;
    compact(layer, base, super::FORMULAS, previous)?;
    compact(layer, base, super::FORMULA_KEYS, previous)?;
    compact(layer, base, super::SELECTORS, previous)?;
    compact(layer, base, super::TYPE_KEYS, previous)?;
    compact(layer, base, super::checks::CHECKS, previous)?;
    compact(layer, base, super::modules::MODULES, previous)?;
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
fn stale_value<V: Value + 'static>(value: Guard<V>) -> Result<Guard<V>, E> {
    Ok(
        match super::dirty_record(&value.data).map_err(|e| E::Corrupted(e.to_string()))? {
            Some(bytes) => Guard::new(bytes),
            None => value,
        },
    )
}
type Rows<'a, K, V> = Box<dyn Iterator<Item = Result<(Guard<K>, Guard<V>), E>> + 'a>;
type Values<V> = std::vec::IntoIter<Result<Guard<V>, E>>;
type MultiRows<'a, K, V> = Box<dyn Iterator<Item = Result<(Guard<K>, Values<V>), E>> + 'a>;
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
                Ok(result)
            }
            _ => Err(E::Corrupted("read-only layer".into())),
        }
    }
}
pub(super) enum ReadTransaction {
    Disk(redb::ReadTransaction),
    Memory {
        base: Arc<redb::ReadTransaction>,
        state: Arc<Layer>,
    },
}
pub(super) enum WriteTransaction {
    Disk(redb::WriteTransaction),
    Memory {
        backend: Backend,
        base: Arc<redb::ReadTransaction>,
        state: Rc<RefCell<Layer>>,
    },
}
impl ReadTransaction {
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
    pub(super) fn private_bytes(&self) -> u64 {
        match self {
            Self::Memory { state, .. } => state.as_ref().borrow().bytes(),
            _ => 0,
        }
    }
    pub(super) fn is_private_object(&self, id: u64) -> bool {
        match self {
            Self::Memory { state, .. } => state
                .as_ref()
                .borrow()
                .normal
                .get("objects")
                .is_some_and(|table| {
                    // A private readiness flag also belongs to the context.
                    // Its unchanged common body can pass the wave proof.
                    table.stale.contains(&id)
                        || table
                            .rows
                            .contains_key(<u64 as Value>::as_bytes(&id).as_ref())
                }),
            _ => false,
        }
    }
    pub(super) fn private_object_ids(&self) -> std::collections::HashSet<u64> {
        let layer = match self {
            Self::Memory { state, .. } => state.as_ref().borrow(),
            _ => return Default::default(),
        };
        layer
            .normal
            .get("objects")
            .into_iter()
            .flat_map(|table| {
                table
                    .rows
                    .keys()
                    .map(|key| <u64 as Value>::from_bytes(key))
                    .chain(table.stale.iter().copied())
            })
            .collect()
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
            base: view.0.transaction.clone(),
            state: Rc::new(RefCell::new((*view.1).clone())),
        }
    }
    pub(super) fn compact(&self) -> Result<(), crate::CoreError> {
        if let Self::Memory { base, state, .. } = self {
            let previous = match self {
                Self::Memory { backend, .. } => backend.view.read().unwrap().1.clone(),
                _ => unreachable!(),
            };
            compact_since(&mut state.borrow_mut(), base, Some(&previous))?;
        }
        Ok(())
    }
    pub(super) fn open_table<K: Key + 'static, V: Value + 'static>(
        &self,
        definition: redb::TableDefinition<K, V>,
    ) -> Result<Table<'_, K, V>, redb::TableError> {
        match self {
            Self::Disk(tx) => Ok(Table::Write(tx.open_table(definition)?)),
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
            Self::Disk(tx) => Ok(MultiTable::Write(tx.open_multimap_table(definition)?)),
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
            Self::Disk(tx) => tx.delete_table(definition),
            Self::Memory { state, .. } => {
                Arc::make_mut(
                    state
                        .borrow_mut()
                        .normal
                        .entry(definition.name().into())
                        .or_default(),
                )
                .clear();
                Ok(true)
            }
        }
    }
    pub(super) fn delete_multimap_table(
        &self,
        definition: impl MultimapTableHandle,
    ) -> Result<bool, redb::TableError> {
        match self {
            Self::Disk(tx) => tx.delete_multimap_table(definition),
            Self::Memory { state, .. } => {
                Arc::make_mut(
                    state
                        .borrow_mut()
                        .multi
                        .entry(definition.name().into())
                        .or_default(),
                )
                .clear();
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
            Self::Memory { backend, state, .. } => {
                backend.view.write().unwrap().1 = Arc::new(state.as_ref().borrow().clone());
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
    base: &redb::ReadTransaction,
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
    base: &redb::ReadTransaction,
    state: Memory,
    definition: redb::MultimapTableDefinition<K, V>,
    write: bool,
) -> Result<MultiTable<'a, K, V>, redb::TableError> {
    let name = definition.name().to_owned();
    let mut delta = state.multi(&name);
    if delta.dropped && !write {
        return Err(redb::TableError::TableDoesNotExist(name));
    }
    if write && (delta.dropped || !delta.created) {
        drop(delta);
        state
            .multi_write(&name, |d| {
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
    Ok(MultiTable::Memory { base, state, name })
}
pub(super) enum Table<'a, K: Key + 'static, V: Value + 'static> {
    Read(redb::ReadOnlyTable<K, V>),
    Write(redb::Table<'a, K, V>),
    Memory {
        base: Option<redb::ReadOnlyTable<K, V>>,
        state: Memory,
        name: String,
    },
}
impl<K: Key + 'static, V: Value + 'static> Table<'_, K, V> {
    pub(super) fn tombstone<'k>(&self, key: impl Borrow<K::SelfType<'k>>) -> bool {
        match self {
            Self::Memory { state, name, .. } => state
                .normal(name)
                .rows
                .get(K::as_bytes(key.borrow()).as_ref())
                .is_some_and(Option::is_none),
            _ => false,
        }
    }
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
                if name == "objects"
                    && delta
                        .stale
                        .contains(&<u64 as Value>::from_bytes(bytes.as_ref()))
                {
                    value.map(stale_value).transpose()
                } else {
                    Ok(value)
                }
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
            Self::Write(t) => t
                .insert(key, value)
                .map(|v| v.map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()))),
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
                    if name == "objects" {
                        d.stale.remove(&<u64 as Value>::from_bytes(key.as_ref()));
                    }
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
            Self::Write(t) => t
                .remove(key)
                .map(|v| v.map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()))),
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
                    if name == "objects" {
                        d.stale.remove(&<u64 as Value>::from_bytes(key.as_ref()));
                    }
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
                let mut rows = delta
                    .rows
                    .iter()
                    .filter(|(k, _)| in_bounds::<K>(k, &lower, &upper))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect::<Vec<_>>();
                rows.sort_by(|a, b| K::compare(&a.0, &b.0));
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
                let objects = name == "objects";
                Ok(Box::new(rows.map(move |row| {
                    let (key, value) = row?;
                    let value = if objects
                        && delta.stale.contains(&<u64 as Value>::from_bytes(&key.data))
                    {
                        stale_value(value)?
                    } else {
                        value
                    };
                    Ok((key, value))
                })))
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
        inspect: impl FnOnce(&[u8], bool) -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        match self {
            Self::Read(table) => table
                .get(id)?
                .map(|row| inspect(row.value(), false))
                .transpose(),
            Self::Write(table) => table
                .get(id)?
                .map(|row| inspect(row.value(), false))
                .transpose(),
            Self::Memory { base, state, name } => {
                let delta = state.normal(name);
                let stale = delta.stale.contains(&id);
                let key = <u64 as Value>::as_bytes(&id);
                if let Some(row) = delta.rows.get(key.as_ref()) {
                    return row.as_ref().map(|bytes| inspect(bytes, stale)).transpose();
                }
                if delta.cleared {
                    return Ok(None);
                }
                base.as_ref()
                    .map(|t| t.get(id))
                    .transpose()?
                    .flatten()
                    .map(|row| inspect(row.value(), stale))
                    .transpose()
            }
        }
    }
    /// Read headers in place and store only the readiness bit for private views.
    pub(super) fn mark_stale(
        &mut self,
        id: u64,
        mut inspect: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut visit = |bytes: &[u8]| -> Result<bool, E> {
            let current = super::record_field::<super::State>(bytes, "state")
                .map_err(|e| E::Corrupted(e.to_string()))?
                .is_some_and(|(state, _, _)| state == super::State::Current);
            if current {
                inspect(bytes)?;
            }
            Ok(current)
        };
        match self {
            Self::Memory { base, state, name } => {
                if name != "objects" {
                    return Err(E::Corrupted(
                        "readiness flags require the objects table".into(),
                    ));
                }
                // Drop this Arc before mutating: retaining it would copy the
                // growing flag set on every insertion instead of once per view.
                let changed = {
                    let delta = state.normal(name);
                    if delta.stale.contains(&id) {
                        return Ok(false);
                    }
                    let key = <u64 as Value>::as_bytes(&id);
                    if let Some(value) = delta.rows.get(key.as_ref()) {
                        match value {
                            Some(bytes) => visit(bytes)?,
                            None => false,
                        }
                    } else if delta.cleared {
                        false
                    } else {
                        let row = base.as_ref().map(|t| t.get(id)).transpose()?.flatten();
                        match row {
                            Some(row) => visit(row.value())?,
                            None => false,
                        }
                    }
                };
                if changed {
                    state.normal_write(name, |delta| {
                        delta.stale.insert(id);
                    })?;
                }
                Ok(changed)
            }
            Self::Write(table) => {
                let bytes = {
                    let row = table.get(id)?;
                    match row {
                        Some(row) if visit(row.value())? => super::dirty_record(row.value())
                            .map_err(|e| E::Corrupted(e.to_string()))?,
                        _ => None,
                    }
                };
                if let Some(bytes) = bytes {
                    table.insert(id, bytes.as_slice())?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            Self::Read(_) => Err(E::Corrupted("read-only table".into())),
        }
    }
}

fn in_bounds<K: Key>(key: &[u8], lower: &Bound<Vec<u8>>, upper: &Bound<Vec<u8>>) -> bool {
    let lower = match lower {
        Bound::Unbounded => true,
        Bound::Included(k) => K::compare(key, k) != Ordering::Less,
        Bound::Excluded(k) => K::compare(key, k) == Ordering::Greater,
    };
    lower
        && match upper {
            Bound::Unbounded => true,
            Bound::Included(k) => K::compare(key, k) != Ordering::Greater,
            Bound::Excluded(k) => K::compare(key, k) == Ordering::Less,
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
    Write(redb::MultimapTable<'a, K, V>),
    Memory {
        base: Option<redb::ReadOnlyMultimapTable<K, V>>,
        state: Memory,
        name: String,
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
            Self::Memory { base, state, name } => {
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
        if let Self::Memory { base, state, name } = self {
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
            Self::Write(t) => t.insert(key, value),
            Self::Memory { .. } => {
                let bytes = V::as_bytes(value).as_ref().to_vec();
                let exists = self.contains(key, value)?;
                if exists {
                    return Ok(true);
                }
                let Self::Memory { base, state, name } = self else {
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
            Self::Write(t) => t.remove(key, value),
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
            Self::Write(t) => owned_values(t.remove_all(key)?),
            Self::Memory { .. } => {
                let values = self.get(key)?;
                let Self::Memory { base, state, name } = self else {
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
            Self::Memory { base, state, name } => {
                let delta = state.multi(name);
                let mut keys = delta
                    .rows
                    .keys()
                    .filter(|k| in_bounds::<K>(k, &lower, &upper))
                    .cloned()
                    .collect::<Vec<_>>();
                // Only keys are materialized; record bodies and the base remain on disk.
                if !delta.cleared {
                    if let Some(t) = base {
                        for row in t.range(range)? {
                            let (k, _) = row?;
                            keys.push(K::as_bytes(&k.value()).as_ref().to_vec());
                        }
                    }
                }
                keys.sort_by(|a, b| K::compare(a, b));
                keys.dedup();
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
                state: super::super::State::Current,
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
            state: State::Current,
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
        copy.state = State::Stale;
        transaction
            .open_table(OBJECTS)
            .unwrap()
            .insert(1, encode(&copy).unwrap().as_slice())
            .unwrap();
        transaction.compact().unwrap();
        assert_eq!(transaction.layer_usage().1, 1);
        copy.state = State::Current;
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
        let saved = database.begin_write().unwrap();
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
    old: Option<&im::OrdMap<Vec<u8>, V>>,
    new: &im::OrdMap<Vec<u8>, V>,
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

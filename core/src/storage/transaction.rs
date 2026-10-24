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
                Ok(f(Arc::make_mut(s.normal.entry(name.into()).or_default())))
            }
            _ => Err(E::Corrupted("read-only layer".into())),
        }
    }
    fn multi_write<T>(&self, name: &str, f: impl FnOnce(&mut Multi) -> T) -> Result<T, E> {
        match self {
            Self::Write(s) => {
                let mut s = s.borrow_mut();
                Ok(f(Arc::make_mut(s.multi.entry(name.into()).or_default())))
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
    pub(super) fn touch_object(&self, id: u64) {
        if let Self::Memory { state, .. } = self {
            state.touch(<u64 as Value>::as_bytes(&id).as_ref());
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
    pub(super) fn touch_object(&self, id: u64) {
        if let Self::Memory { state, .. } = self {
            state
                .as_ref()
                .borrow()
                .touch(<u64 as Value>::as_bytes(&id).as_ref());
        }
    }
    pub(super) fn private_objects(&self) -> Vec<(u64, Arc<Vec<u8>>, u64)> {
        let Self::Memory { state, .. } = self else {
            return Vec::new();
        };
        let layer = state.as_ref().borrow();
        let used = layer.used.lock().unwrap();
        layer
            .normal
            .get("objects")
            .into_iter()
            .flat_map(|t| t.rows.iter())
            .filter_map(|(key, value)| {
                Some((
                    <u64 as Value>::from_bytes(key),
                    value.as_ref()?.clone(),
                    used.get(key).copied().unwrap_or(0),
                ))
            })
            .collect()
    }
    pub(super) fn memory(backend: &Backend) -> Self {
        let view = backend.view.read().unwrap();
        Self::Memory {
            backend: backend.clone(),
            base: view.0.transaction.clone(),
            state: Rc::new(RefCell::new((*view.1).clone())),
        }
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
                if let Some(value) = delta.rows.get(bytes.as_ref()) {
                    return Ok(value.clone().map(Guard::shared));
                }
                if delta.cleared {
                    return Ok(None);
                }
                match base {
                    Some(t) => t
                        .get(key)
                        .map(|v| v.map(|v| Guard::new(V::as_bytes(&v.value()).as_ref().to_vec()))),
                    None => Ok(None),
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
                let Self::Memory { state, name, .. } = self else {
                    unreachable!()
                };
                state.normal_write(name, |d| {
                    d.rows.insert(
                        K::as_bytes(key).as_ref().to_vec(),
                        Some(Arc::new(V::as_bytes(value).as_ref().to_vec())),
                    );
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
                let Self::Memory { state, name, .. } = self else {
                    unreachable!()
                };
                state.normal_write(name, |d| {
                    d.rows.insert(K::as_bytes(key).as_ref().to_vec(), None);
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
                Ok(Box::new(Merge {
                    base: base.peekable(),
                    delta: rows.into_iter().peekable(),
                }))
            }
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
                let Self::Memory { state, name, .. } = self else {
                    unreachable!()
                };
                state.multi_write(name, |d| {
                    let edits = d
                        .rows
                        .entry(K::as_bytes(key).as_ref().to_vec())
                        .or_default();
                    edits.remove.remove(&bytes);
                    edits.add.insert(bytes);
                })?;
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
                state.multi_write(name, |d| {
                    let edits = d
                        .rows
                        .entry(K::as_bytes(key).as_ref().to_vec())
                        .or_default();
                    edits.add.remove(&bytes);
                    edits.remove.insert(bytes);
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
                let Self::Memory { state, name, .. } = self else {
                    unreachable!()
                };
                state.multi_write(name, |d| {
                    let edits = d
                        .rows
                        .entry(K::as_bytes(key).as_ref().to_vec())
                        .or_default();
                    edits.cleared = true;
                    edits.add.clear();
                    edits.remove.clear();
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

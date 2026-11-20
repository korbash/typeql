//! Typed tables over a saved redb transaction or sparse atomic writer staging.
//! Staging holds changed records until the workspace rebuild commits.
use super::staging::{Layer, Multi, Normal};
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
            ($definition:expr ) => {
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
        macro_rules! multi {
            ($definition:expr ) => {
                match snapshot.transaction.open_multimap_table($definition) {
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
        tables!(normal, multi);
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
#[derive(Clone)]
pub(super) struct Memory(Rc<RefCell<Layer>>);
impl Memory {
    fn normal(&self, name: &str) -> Arc<Normal> {
        self.0
            .as_ref()
            .borrow()
            .normal
            .get(name)
            .cloned()
            .unwrap_or_default()
    }
    fn multi(&self, name: &str) -> Arc<Multi> {
        self.0
            .as_ref()
            .borrow()
            .multi
            .get(name)
            .cloned()
            .unwrap_or_default()
    }
    fn normal_write(&self, name: &str, edit: impl FnOnce(&mut Normal) -> bool) -> Result<(), E> {
        let mut state = self.0.borrow_mut();
        if edit(Arc::make_mut(state.normal.entry(name.into()).or_default())) {
            state.writes = state.writes.wrapping_add(1);
        }
        Ok(())
    }
    fn multi_write(&self, name: &str, edit: impl FnOnce(&mut Multi) -> bool) -> Result<(), E> {
        let mut state = self.0.borrow_mut();
        if edit(Arc::make_mut(state.multi.entry(name.into()).or_default())) {
            state.writes = state.writes.wrapping_add(1);
        }
        Ok(())
    }
}
pub(super) fn disk(inner: redb::WriteTransaction) -> WriteTransaction {
    WriteTransaction::Disk(inner)
}
pub(super) struct ReadTransaction(pub(super) redb::ReadTransaction);
pub(super) enum WriteTransaction {
    Disk(redb::WriteTransaction),
    Memory {
        destination: Arc<redb::Database>,
        completed_pending: std::collections::BTreeMap<String, Option<String>>,
        base: Arc<ReadSnapshot>,
        state: Rc<RefCell<Layer>>,
    },
}
impl ReadTransaction {
    pub(super) fn open_table<K: Key + 'static, V: Value + 'static>(
        &self,
        definition: redb::TableDefinition<K, V>,
    ) -> Result<Table<'_, K, V>, redb::TableError> {
        Ok(Table::Read(self.0.open_table(definition)?))
    }
    pub(super) fn open_multimap_table<K: Key + 'static, V: Key + 'static>(
        &self,
        definition: redb::MultimapTableDefinition<K, V>,
    ) -> Result<MultiTable<'_, K, V>, redb::TableError> {
        Ok(MultiTable::Read(self.0.open_multimap_table(definition)?))
    }
}
impl WriteTransaction {
    pub(super) fn staged_tables(&self) -> std::collections::BTreeMap<String, u64> {
        let Self::Memory { state, .. } = self else {
            return Default::default();
        };
        let state = state.as_ref().borrow();
        state
            .normal
            .iter()
            .map(|(name, t)| (name.clone(), t.rows.len() as u64))
            .chain(state.multi.iter().map(|(name, t)| {
                (
                    name.clone(),
                    t.rows
                        .range(Bound::Unbounded, Bound::Unbounded)
                        .map(|(_, e)| (e.add.len() + e.remove.len()) as u64 + u64::from(e.cleared))
                        .sum(),
                )
            }))
            .filter(|(_, count)| *count > 0)
            .collect()
    }
    pub(super) fn staged_counts(&self) -> (u64, u64) {
        if let Self::Memory { state, .. } = self {
            let state = state.as_ref().borrow();
            let writes = state
                .normal
                .values()
                .map(|t| t.rows.len() as u64)
                .sum::<u64>()
                + state
                    .multi
                    .values()
                    .flat_map(|t| t.rows.range(Bound::Unbounded, Bound::Unbounded))
                    .map(|(_, e)| (e.add.len() + e.remove.len()) as u64 + u64::from(e.cleared))
                    .sum::<u64>();
            let deleted = state.normal.get("cells.formulas").map_or(0, |t| {
                t.rows
                    .range(Bound::Unbounded, Bound::Unbounded)
                    .filter(|(_, v)| v.is_none())
                    .count() as u64
            });
            (writes, deleted)
        } else {
            (0, 0)
        }
    }

    pub(super) fn complete_pending(
        &mut self,
        entries: std::collections::BTreeMap<String, Option<String>>,
    ) {
        if let Self::Memory {
            completed_pending, ..
        } = self
        {
            *completed_pending = entries;
        }
    }

    pub(super) fn staged(database: Arc<redb::Database>) -> Result<Self, crate::CoreError> {
        use redb::ReadableDatabase;
        let base = Arc::new(
            ReadSnapshot::new(
                database
                    .begin_read()
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
            )
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
        );
        Ok(Self::Memory {
            destination: database,
            completed_pending: Default::default(),
            base,
            state: Rc::new(RefCell::new(Layer::default())),
        })
    }

    pub(super) fn write_epoch(&self) -> Option<u64> {
        match self {
            Self::Memory { state, .. } => Some(state.as_ref().borrow().writes),
            Self::Disk(_) => None,
        }
    }

    pub(super) fn open_table<K: Key + 'static, V: Value + 'static>(
        &self,
        definition: redb::TableDefinition<K, V>,
    ) -> Result<Table<'_, K, V>, redb::TableError> {
        match self {
            Self::Disk(tx) => Ok(Table::Write(tx.open_table(definition)?)),
            Self::Memory { base, state, .. } => {
                memory_table(base, Memory(state.clone()), definition, true)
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
                memory_multi(base, Memory(state.clone()), definition, true)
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
                let mut state = state.borrow_mut();
                state.writes = state.writes.wrapping_add(1);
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
            Self::Disk(tx) => tx.delete_multimap_table(definition),
            Self::Memory { state, .. } => {
                let mut state = state.borrow_mut();
                state.writes = state.writes.wrapping_add(1);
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
                destination,
                state,
                completed_pending,
                ..
            } => publish_staged(&destination, &state.as_ref().borrow(), &completed_pending)
                .map_err(|e| E::Corrupted(e.to_string()).into()),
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
                true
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
                true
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
                    .is_some_and(|entry| V::as_bytes(&entry.value()).as_ref() == bytes.as_ref());
                state.normal_write(name, |d| {
                    let key = K::as_bytes(key);
                    if same && !d.cleared {
                        d.rows.remove(key.as_ref()).is_some()
                    } else if d
                        .rows
                        .get(key.as_ref())
                        .and_then(Option::as_deref)
                        .is_some_and(|old| old.as_slice() == bytes.as_ref())
                    {
                        false
                    } else {
                        d.rows.insert(
                            key.as_ref().to_vec(),
                            Some(Arc::new(bytes.as_ref().to_vec())),
                        );
                        true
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
                if old.is_some() {}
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
                        d.rows.insert(key.as_ref().to_vec(), None) != Some(None)
                    } else {
                        d.rows.remove(key.as_ref()).is_some()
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
        base: Option<Arc<redb::ReadOnlyMultimapTable<K, V>>>,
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
    /// Unconditional native-table updates preserve the last staged intent. The
    /// caller does not need membership; only graph owners use known transitions.
    pub(super) fn insert<'k, 'v>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
        value: impl Borrow<V::SelfType<'v>>,
    ) -> Result<(), E> {
        self.change(key.borrow(), value.borrow(), true, false)
    }
    pub(super) fn remove<'k, 'v>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
        value: impl Borrow<V::SelfType<'v>>,
    ) -> Result<(), E> {
        self.change(key.borrow(), value.borrow(), false, false)
    }
    /// A formula, exact Name or execution observation already proves the prior
    /// membership. No search of a dependency's high-fanout reverse list is needed.
    pub(super) fn transition<'k, 'v>(
        &mut self,
        key: impl Borrow<K::SelfType<'k>>,
        value: impl Borrow<V::SelfType<'v>>,
        adding: bool,
    ) -> Result<(), E> {
        self.change(key.borrow(), value.borrow(), adding, true)
    }
    fn change<'k, 'v>(
        &mut self,
        key: &K::SelfType<'k>,
        value: &V::SelfType<'v>,
        adding: bool,
        known: bool,
    ) -> Result<(), E> {
        match self {
            Self::Write(table) => {
                if adding {
                    table.insert(key, value)?;
                } else {
                    table.remove(key, value)?;
                }
                Ok(())
            }
            Self::Memory { state, name, .. } => state.multi_write(name, |delta| {
                let key = K::as_bytes(key);
                let value = V::as_bytes(value).as_ref().to_vec();
                let edits = delta.rows.entry(key.as_ref().to_vec()).or_default();
                let changed = if adding {
                    let cancelled = edits.remove.remove(&value).is_some();
                    let inserted = (!known || !cancelled || edits.cleared || delta.cleared)
                        && edits.add.insert(value).is_none();
                    cancelled || inserted
                } else {
                    let cancelled = edits.add.remove(&value).is_some();
                    let inserted = (!known || !cancelled)
                        && !edits.cleared
                        && !delta.cleared
                        && edits.remove.insert(value).is_none();
                    cancelled || inserted
                };
                if edits.add.is_empty() && edits.remove.is_empty() && !edits.cleared {
                    delta.rows.remove(key.as_ref());
                }
                changed
            }),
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
                        let changed =
                            !edits.cleared || !edits.add.is_empty() || !edits.remove.is_empty();
                        edits.cleared = true;
                        edits.add.clear();
                        edits.remove.clear();
                        changed
                    } else {
                        d.rows.remove(keybytes.as_ref()).is_some()
                    }
                })?;
                Ok(values)
            }
            _ => Err(E::Corrupted("read-only multimap".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_insert_does_not_inspect_untouched_payloads() {
        let database = Arc::new(
            redb::Database::builder()
                .create_with_backend(redb::backends::InMemoryBackend::new())
                .unwrap(),
        );
        let saved = database.begin_write().unwrap();
        saved
            .open_table(super::super::FILES)
            .unwrap()
            .insert("fixture", b"saved".as_slice())
            .unwrap();
        saved.commit().unwrap();
        let first = WriteTransaction::staged(database.clone()).unwrap();
        // An unrelated saved payload may remain opaque bytes.
        let WriteTransaction::Memory { state, .. } = &first else {
            unreachable!()
        };
        Memory(state.clone())
            .normal_write("files", |table| {
                table
                    .rows
                    .insert(b"fixture".to_vec(), Some(Arc::new(b"private".to_vec())));
                true
            })
            .unwrap();
        first.commit().unwrap();
        let next = WriteTransaction::staged(database.clone()).unwrap();
        next.open_table(super::super::FILES)
            .unwrap()
            .insert("one.lua", b"two".as_slice())
            .unwrap();
        assert_eq!(
            next.open_table(super::super::FILES)
                .unwrap()
                .get("fixture")
                .unwrap()
                .unwrap()
                .value(),
            b"private"
        );
    }

    #[test]
    #[ignore = "isolated release timing check: typeql-dev check"]
    fn one_record_commit_scaling_stays_within_twenty_percent() {
        use super::super::FILES;
        let mut layers = Vec::new();
        for size in [2_000, 20_000] {
            let database = Arc::new(
                redb::Database::builder()
                    .create_with_backend(redb::backends::InMemoryBackend::new())
                    .unwrap(),
            );
            let saved = disk(database.begin_write().unwrap());
            {
                let mut edges = saved
                    .open_multimap_table(super::super::cells::users::NAME_USERS)
                    .unwrap();
                for value in 0u64..size {
                    edges
                        .insert(b"fixture!".as_slice(), value.to_be_bytes().as_slice())
                        .unwrap();
                }
            }
            saved.commit().unwrap();
            let first = WriteTransaction::staged(database.clone()).unwrap();
            for id in 0..size {
                first
                    .open_table(FILES)
                    .unwrap()
                    .insert(format!("{id:05}").as_str(), id.to_le_bytes().as_slice())
                    .unwrap();
            }
            first.commit().unwrap();
            layers.push(database);
        }
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..9 {
            for index in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let mut total = std::time::Duration::ZERO;
                for value in 0u64..2_000 {
                    let tx = WriteTransaction::staged(layers[index].clone()).unwrap();
                    tx.open_table(FILES)
                        .unwrap()
                        .insert("00007", value.to_le_bytes().as_slice())
                        .unwrap();
                    let target = if index == 0 { 1_999 } else { 19_999 };
                    {
                        let mut edges = tx
                            .open_multimap_table(super::super::cells::users::NAME_USERS)
                            .unwrap();
                        if value % 2 == 0 {
                            edges
                                .remove(
                                    b"fixture!".as_slice(),
                                    (target as u64).to_be_bytes().as_slice(),
                                )
                                .unwrap();
                        } else {
                            edges
                                .insert(
                                    b"fixture!".as_slice(),
                                    (target as u64).to_be_bytes().as_slice(),
                                )
                                .unwrap();
                        }
                    }
                    let started = std::time::Instant::now();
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
    fn one_record_units_keep_snapshots_and_stage_one_write_at_both_scales() {
        use redb::ReadableDatabase;
        let definition = super::super::FILES;
        for size in [2_000, 20_000] {
            let database = Arc::new(
                redb::Database::builder()
                    .create_with_backend(redb::backends::InMemoryBackend::new())
                    .unwrap(),
            );
            let first = WriteTransaction::staged(database.clone()).unwrap();
            for id in 0u64..size {
                first
                    .open_table(definition)
                    .unwrap()
                    .insert(format!("f{id}").as_str(), id.to_be_bytes().as_slice())
                    .unwrap();
            }
            first.commit().unwrap();
            let reader = ReadTransaction(database.begin_read().unwrap());
            let next = WriteTransaction::staged(database.clone()).unwrap();
            next.open_table(definition)
                .unwrap()
                .insert("f7", 99u64.to_be_bytes().as_slice())
                .unwrap();
            assert_eq!(next.staged_counts().0, 1);
            next.commit().unwrap();
            assert_eq!(
                reader
                    .open_table(definition)
                    .unwrap()
                    .get("f7")
                    .unwrap()
                    .unwrap()
                    .value(),
                7u64.to_be_bytes().as_slice()
            );
            let current = ReadTransaction(database.begin_read().unwrap());
            assert_eq!(
                current
                    .open_table(definition)
                    .unwrap()
                    .get("f7")
                    .unwrap()
                    .unwrap()
                    .value(),
                99u64.to_be_bytes().as_slice()
            );
            let rollback = WriteTransaction::staged(database.clone()).unwrap();
            rollback
                .open_table(definition)
                .unwrap()
                .remove("f7")
                .unwrap();
            rollback.abort().unwrap();
            assert_eq!(
                current
                    .open_table(definition)
                    .unwrap()
                    .get("f7")
                    .unwrap()
                    .unwrap()
                    .value(),
                99u64.to_be_bytes().as_slice()
            );
        }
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
        let transaction = WriteTransaction::staged(database.clone()).unwrap();
        let mut table = transaction.open_multimap_table(TABLE).unwrap();
        table.insert(7, 256).unwrap();
        table.remove(7, 128).unwrap();
        table.remove(7, 128).unwrap();
        table.insert(7, 128).unwrap();
        for value in (1 << 52)..(1 << 52) + 10_000 {
            table.insert(7, value).unwrap();
        }
        table.insert(7, (1 << 52) + 23).unwrap();
        let values = table
            .get(7)
            .unwrap()
            .map(|v| v.unwrap().value())
            .collect::<Vec<_>>();
        assert_eq!(&values[..4], &[1, 128, 256, 1000]);
        assert_eq!(values.len(), 10_004);
        assert!(values.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(table.remove_all(7).unwrap().len(), 10_004);
        table.insert(7, 256).unwrap();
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

fn publish_staged(
    database: &redb::Database,
    layer: &Layer,
    completed: &std::collections::BTreeMap<String, Option<String>>,
) -> Result<(), crate::CoreError> {
    let raw = database
        .begin_write()
        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
    {
        let mut table = raw
            .open_table(super::FILE_PENDING)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        for (path, hash) in completed {
            let matches = table
                .get(path.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| super::decode::<Option<String>>(v.value()))
                .transpose()?
                .is_some_and(|value| &value == hash);
            if matches {
                table
                    .remove(path.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
        }
    }
    let tx = disk(raw);
    macro_rules! normal {
        ($d:expr ) => {
            apply_normal(&tx, $d, layer)?;
        };
    }
    macro_rules! multi {
        ($d:expr ) => {
            apply_multi(&tx, $d, layer)?;
        };
    }
    tables!(normal, multi);
    tx.commit()
        .map_err(|e| crate::CoreError::Storage(e.to_string()))
}
fn apply_normal<K: Key + 'static, V: Value + 'static>(
    tx: &WriteTransaction,
    definition: redb::TableDefinition<K, V>,
    layer: &Layer,
) -> Result<(), crate::CoreError> {
    let Some(delta) = layer.normal.get(definition.name()) else {
        return Ok(());
    };
    let result = (|| -> Result<(), E> {
        if delta.dropped || delta.cleared {
            tx.delete_table(definition)
                .map_err(|e| E::Corrupted(e.to_string()))?;
        }
        if delta.dropped {
            return Ok(());
        }
        let mut table = tx
            .open_table(definition)
            .map_err(|e| E::Corrupted(e.to_string()))?;
        for (key, value) in delta.rows.range(Bound::Unbounded, Bound::Unbounded) {
            let key = K::from_bytes(key);
            if let Some(value) = value {
                table.insert(key, V::from_bytes(value))?;
            } else {
                table.remove(key)?;
            }
        }
        Ok(())
    })();
    result.map_err(|e| crate::CoreError::Storage(e.to_string()))
}
fn apply_multi<K: Key + 'static, V: Key + 'static>(
    tx: &WriteTransaction,
    definition: redb::MultimapTableDefinition<K, V>,
    layer: &Layer,
) -> Result<(), crate::CoreError> {
    let Some(delta) = layer.multi.get(definition.name()) else {
        return Ok(());
    };
    let result = (|| -> Result<(), E> {
        if delta.dropped || delta.cleared {
            tx.delete_multimap_table(definition)
                .map_err(|e| E::Corrupted(e.to_string()))?;
        }
        if delta.dropped {
            return Ok(());
        }
        let mut table = tx
            .open_multimap_table(definition)
            .map_err(|e| E::Corrupted(e.to_string()))?;
        for (key, edits) in delta.rows.range(Bound::Unbounded, Bound::Unbounded) {
            let key = K::from_bytes(key);
            if edits.cleared {
                table.remove_all(&key)?;
            }
            for value in &edits.remove {
                table.remove(&key, V::from_bytes(value))?;
            }
            for value in &edits.add {
                table.insert(&key, V::from_bytes(value))?;
            }
        }
        Ok(())
    })();
    result.map_err(|e| crate::CoreError::Storage(e.to_string()))
}

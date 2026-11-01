//! Persistent byte rows ordered by the table's redb key comparator. Encoded
//! integers are little endian, so bytewise ordering is not redb ordering.
use std::{
    cmp::Ordering,
    ops::{Bound, Index},
};
#[derive(Clone)]
pub(super) struct Key {
    bytes: Vec<u8>,
    compare: fn(&[u8], &[u8]) -> Ordering,
}
impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Key {}
impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.compare)(&self.bytes, &other.bytes)
    }
}
#[derive(Clone)]
pub(super) struct Rows<V: Clone> {
    values: im::OrdMap<Key, V>,
    compare: fn(&[u8], &[u8]) -> Ordering,
}
impl<V: Clone> Default for Rows<V> {
    fn default() -> Self {
        Self {
            values: im::OrdMap::new(),
            compare: <[u8]>::cmp,
        }
    }
}
impl<V: Clone + PartialEq> PartialEq for Rows<V> {
    fn eq(&self, other: &Self) -> bool {
        self.values.diff(&other.values).next().is_none()
    }
}
impl<V: Clone> Rows<V> {
    fn key(&self, bytes: Vec<u8>) -> Key {
        Key {
            bytes,
            compare: self.compare,
        }
    }
    pub fn order(&mut self, compare: fn(&[u8], &[u8]) -> Ordering) {
        if std::ptr::fn_addr_eq(self.compare, compare) {
            return;
        }
        self.compare = compare;
        self.values = self
            .values
            .iter()
            .map(|(k, v)| (self.key(k.bytes.clone()), v.clone()))
            .collect();
    }
    pub fn len(&self) -> usize {
        self.values.len()
    }
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
    pub fn clear(&mut self) {
        self.values.clear()
    }
    pub fn get<Q: AsRef<[u8]> + ?Sized>(&self, key: &Q) -> Option<&V> {
        self.values.get(&self.key(key.as_ref().to_vec()))
    }
    pub fn contains_key<Q: AsRef<[u8]> + ?Sized>(&self, key: &Q) -> bool {
        self.get(key).is_some()
    }
    pub fn insert(&mut self, key: Vec<u8>, value: V) -> Option<V> {
        self.values.insert(self.key(key), value)
    }
    pub fn remove<Q: AsRef<[u8]> + ?Sized>(&mut self, key: &Q) -> Option<V> {
        self.values.remove(&self.key(key.as_ref().to_vec()))
    }
    pub fn entry(&mut self, key: Vec<u8>) -> im::ordmap::Entry<'_, Key, V> {
        let key = self.key(key);
        self.values.entry(key)
    }
    pub fn keys(&self) -> impl Iterator<Item = &Vec<u8>> {
        self.values.keys().map(|k| &k.bytes)
    }
    pub fn range(
        &self,
        lower: Bound<Vec<u8>>,
        upper: Bound<Vec<u8>>,
    ) -> impl Iterator<Item = (&Vec<u8>, &V)> {
        let bound = |b: Bound<Vec<u8>>| match b {
            Bound::Included(k) => Bound::Included(self.key(k)),
            Bound::Excluded(k) => Bound::Excluded(self.key(k)),
            Bound::Unbounded => Bound::Unbounded,
        };
        self.values
            .range((bound(lower), bound(upper)))
            .map(|(k, v)| (&k.bytes, v))
    }
}
impl<V: Clone + PartialEq> Rows<V> {
    pub fn diff<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl Iterator<Item = im::ordmap::DiffItem<'a, Vec<u8>, V>> {
        use im::ordmap::DiffItem;
        self.values.diff(&other.values).map(|d| match d {
            DiffItem::Add(k, v) => DiffItem::Add(&k.bytes, v),
            DiffItem::Remove(k, v) => DiffItem::Remove(&k.bytes, v),
            DiffItem::Update {
                old: (k, v),
                new: (nk, nv),
            } => DiffItem::Update {
                old: (&k.bytes, v),
                new: (&nk.bytes, nv),
            },
        })
    }
}
impl<V: Clone, Q: AsRef<[u8]> + ?Sized> Index<&Q> for Rows<V> {
    type Output = V;
    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("missing layer row")
    }
}

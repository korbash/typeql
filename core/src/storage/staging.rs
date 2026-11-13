//! Sparse staging for the single atomic writer transaction.
use std::{collections::BTreeMap, sync::Arc};
#[derive(Clone, Default, PartialEq)]
pub(super) struct Normal {
    pub rows: super::ordered::Rows<Option<Arc<Vec<u8>>>>,
    // Object readiness is a column of the delta, not a copy of common payloads.
    pub cleared: bool,
    pub dropped: bool,
    pub created: bool,
    pub row_bytes: u64,
}
impl Normal {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.row_bytes = 0;
        self.cleared = true;
        self.dropped = true;
    }
}
#[derive(Clone, Default)]
pub(super) struct Edits {
    pub add: im::OrdSet<Vec<u8>>,
    pub remove: im::OrdSet<Vec<u8>>,
    pub cleared: bool,
}
impl PartialEq for Edits {
    fn eq(&self, other: &Self) -> bool {
        self.cleared == other.cleared
            && self.add.diff(&other.add).next().is_none()
            && self.remove.diff(&other.remove).next().is_none()
    }
}
#[derive(Clone, Default, PartialEq)]
pub(super) struct Multi {
    pub rows: super::ordered::Rows<Edits>,
    pub cleared: bool,
    pub dropped: bool,
    pub created: bool,
    pub row_bytes: u64,
}
impl Multi {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.row_bytes = 0;
        self.cleared = true;
        self.dropped = true;
    }
}
#[derive(Clone, Default, PartialEq)]
pub(super) struct Layer {
    pub writes: u64,
    pub proof_writes: u64,
    pub version_writes: u64,
    pub normal: BTreeMap<String, Arc<Normal>>,
    pub multi: BTreeMap<String, Arc<Multi>>,
}
#[cfg(test)]
impl Layer {
    pub fn records(&self) -> u64 {
        self.normal
            .values()
            .map(|t| t.rows.len() as u64)
            .sum::<u64>()
            + self
                .multi
                .values()
                .map(|t| t.rows.len() as u64)
                .sum::<u64>()
    }
    pub fn bytes(&self) -> u64 {
        self.normal.values().map(|t| t.row_bytes).sum::<u64>()
            + self.multi.values().map(|t| t.row_bytes).sum::<u64>()
    }
}
/// Persistent-map differences skip shared subtrees. Accounting touches only
/// keys changed by the unit, even while older readers retain their snapshots.
pub(super) fn changed_bytes<V: Clone + PartialEq>(
    old: &super::ordered::Rows<V>,
    new: &super::ordered::Rows<V>,
    size: impl Fn(&[u8], &V) -> u64,
) -> i64 {
    use im::ordmap::DiffItem;
    old.diff(new)
        .map(|item| match item {
            DiffItem::Add(k, v) => size(k, v) as i64,
            DiffItem::Remove(k, v) => -(size(k, v) as i64),
            DiffItem::Update {
                old: (k, v),
                new: (nk, nv),
            } => size(nk, nv) as i64 - size(k, v) as i64,
        })
        .sum()
}
impl Normal {
    pub fn account(&mut self, old: &Self) {
        self.row_bytes = (old.row_bytes as i64
            + changed_bytes(&old.rows, &self.rows, |k, v| {
                (k.len() + v.as_ref().map_or(0, |v| v.len()) + 32) as u64
            })) as u64;
    }
}
impl Multi {
    pub fn account(&mut self, old: &Self) {
        use im::ordmap::DiffItem;
        fn size(key: &[u8], edits: &Edits) -> i64 {
            (key.len()
                + 48
                + edits
                    .add
                    .iter()
                    .chain(edits.remove.iter())
                    .map(Vec::len)
                    .sum::<usize>()) as i64
        }
        fn delta(old: &im::OrdSet<Vec<u8>>, new: &im::OrdSet<Vec<u8>>) -> i64 {
            use im::ordset::DiffItem;
            old.diff(new)
                .map(|item| match item {
                    DiffItem::Add(v) => v.len() as i64,
                    DiffItem::Remove(v) => -(v.len() as i64),
                    DiffItem::Update { old, new } => new.len() as i64 - old.len() as i64,
                })
                .sum()
        }
        let change: i64 = old
            .rows
            .diff(&self.rows)
            .map(|item| match item {
                DiffItem::Add(k, v) => size(k, v),
                DiffItem::Remove(k, v) => -size(k, v),
                DiffItem::Update {
                    old: (k, v),
                    new: (nk, nv),
                } => {
                    nk.len() as i64 - k.len() as i64
                        + delta(&v.add, &nv.add)
                        + delta(&v.remove, &nv.remove)
                }
            })
            .sum();
        self.row_bytes = (old.row_bytes as i64 + change) as u64;
    }
}

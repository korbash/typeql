//! Sparse record layers over a pinned redb read transaction. No database file
//! is copied, truncated or created for a context. Publication swaps one Arc.
use redb::ReadableDatabase;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, RwLock},
};
#[derive(Clone, Default)]
pub(super) struct Normal {
    pub rows: BTreeMap<Vec<u8>, Option<Arc<Vec<u8>>>>,
    // Object readiness is a column of the delta, not a copy of common payloads.
    pub stale: BTreeSet<u64>,
    pub cleared: bool,
    pub dropped: bool,
    pub created: bool,
}
impl Normal {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.stale.clear();
        self.cleared = true;
        self.dropped = true;
    }
}
#[derive(Clone, Default)]
pub(super) struct Edits {
    pub add: BTreeSet<Vec<u8>>,
    pub remove: BTreeSet<Vec<u8>>,
    pub cleared: bool,
}
#[derive(Clone, Default)]
pub(super) struct Multi {
    pub rows: BTreeMap<Vec<u8>, Edits>,
    pub cleared: bool,
    pub dropped: bool,
    pub created: bool,
}
impl Multi {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.cleared = true;
        self.dropped = true;
    }
}
#[derive(Clone, Default)]
pub(super) struct Layer {
    pub semantic_base_epoch: u64,
    pub normal: BTreeMap<String, Arc<Normal>>,
    pub multi: BTreeMap<String, Arc<Multi>>,
}
impl Layer {
    pub fn records(&self) -> u64 {
        self.normal
            .values()
            .map(|t| (t.rows.len() + t.stale.len()) as u64)
            .sum::<u64>()
            + self
                .multi
                .values()
                .map(|t| t.rows.len() as u64)
                .sum::<u64>()
    }
    pub fn bytes(&self) -> u64 {
        self.normal
            .values()
            .map(|t| {
                t.rows
                    .iter()
                    .map(|(k, v)| (k.len() + v.as_ref().map_or(0, |v| v.len()) + 32) as u64)
                    .sum::<u64>()
                    + t.stale.len() as u64 * 40
            })
            .sum::<u64>()
            + self
                .multi
                .values()
                .map(|t| {
                    t.rows
                        .iter()
                        .map(|(k, v)| {
                            (k.len()
                                + v.add
                                    .iter()
                                    .chain(v.remove.iter())
                                    .map(Vec::len)
                                    .sum::<usize>()
                                + 48) as u64
                        })
                        .sum::<u64>()
                })
                .sum::<u64>()
    }
}
pub struct Snapshot {
    pub(super) database: Arc<redb::Database>,
    pub(super) transaction: Arc<redb::ReadTransaction>,
    pub(super) revision: u64,
    pub(super) semantic_revision: u64,
}
impl Snapshot {
    pub(super) fn new(database: Arc<redb::Database>) -> Result<Arc<Self>, crate::CoreError> {
        let transaction = Arc::new(
            database
                .begin_read()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
        );
        let (revision, semantic_revision) = transaction
            .open_table(super::META)
            .ok()
            .and_then(|table| {
                table.get("project").ok().flatten().map(|v| {
                    super::decode::<super::Project>(v.value())
                        .map(|p| (p.storage_revision, p.semantic_revision))
                })
            })
            .transpose()?
            .unwrap_or_default();
        Ok(Arc::new(Self {
            database,
            transaction,
            revision,
            semantic_revision,
        }))
    }
    /// Extra disk bytes owned by this snapshot: a read transaction pins pages.
    pub fn bytes(&self) -> u64 {
        0
    }
}
#[derive(Clone)]
pub(crate) struct Backend {
    // The base and its delta are one publication. A reader must never mix a
    // replacement base with the preceding delta while contexts adopt commits.
    pub(super) view: Arc<RwLock<(Arc<Snapshot>, Arc<Layer>)>>,
    pub(super) limit: Arc<std::sync::atomic::AtomicU64>,
}
impl Backend {
    pub(super) fn pinned(&self) -> Self {
        Self {
            view: Arc::new(RwLock::new(self.view.read().unwrap().clone())),
            limit: self.limit.clone(),
        }
    }
    pub(crate) fn semantic_base_epoch(&self) -> u64 {
        self.view.read().unwrap().1.semantic_base_epoch
    }
    pub(super) fn new(base: Arc<Snapshot>) -> Self {
        Self {
            view: Arc::new(RwLock::new((base, Arc::new(Layer::default())))),
            limit: Arc::new(std::sync::atomic::AtomicU64::new(64 * 1024 * 1024)),
        }
    }
    pub(super) fn bytes(&self) -> u64 {
        self.view.read().unwrap().1.bytes()
    }
}

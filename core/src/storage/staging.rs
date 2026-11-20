//! Sparse staging for the single atomic writer transaction.
use std::{collections::BTreeMap, sync::Arc};
#[derive(Clone, Default, PartialEq)]
pub(super) struct Normal {
    pub rows: super::ordered::Rows<Option<Arc<Vec<u8>>>>,
    // Table-wide edits remain sparse rather than copying the saved payloads.
    pub cleared: bool,
    pub dropped: bool,
    pub created: bool,
}
impl Normal {
    pub fn clear(&mut self) {
        self.rows.clear();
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
}
impl Multi {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.cleared = true;
        self.dropped = true;
    }
}
#[derive(Clone, Default, PartialEq)]
pub(super) struct Layer {
    pub writes: u64,
    pub normal: BTreeMap<String, Arc<Normal>>,
    pub multi: BTreeMap<String, Arc<Multi>>,
}

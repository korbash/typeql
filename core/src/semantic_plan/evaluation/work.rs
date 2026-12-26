//! Test-only account of type inference: how often a type is asked for, how
//! often it is computed, and in how many distinct contexts.
use crate::storage::CellId;
use std::{cell::RefCell, collections::HashSet};

#[derive(Default)]
pub(super) struct Work {
    /// Requests for the type of an expression, ordinary or in a branch.
    pub calls: usize,
    /// Requests answered by computing, and by an already solved context.
    pub computed: usize,
    pub hits: usize,
    /// Operation rules applied, including those of a branch computation.
    pub rules: usize,
    /// Solved expressions with their context; `None` is the cell's own type.
    pub solved: HashSet<(CellId, Option<String>)>,
    /// Full keys of the solved branch contexts: the pair and the nesting it was
    /// solved at. One pair is solved again where fewer cases may be opened.
    pub keys: HashSet<(CellId, String, usize, usize)>,
    /// Errors under assumptions that left a type as it was.
    pub undecided: Vec<String>,
    /// Input edges followed to find what an expression reads.
    pub support_edges: usize,
    /// Restrictions, range intersections and population changes.
    pub condition_operations: usize,
    /// Most subjects that one branch context constrained.
    pub largest_context: usize,
    /// Branch computations in progress.
    pub(super) inside: usize,
}

thread_local! {
    static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
}

pub(super) fn note(record: impl FnOnce(&mut Work)) {
    WORK.with(|work| work.borrow_mut().as_mut().map(record));
}

pub(super) fn measured<T>(action: impl FnOnce() -> T) -> (T, Work) {
    let outer = WORK.replace(Some(Work::default()));
    let result = action();
    (result, WORK.replace(outer).expect("work is being measured"))
}

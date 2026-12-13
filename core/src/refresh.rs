//! Published physical contracts for managed tables. No positions or other
//! execution state belong to the semantic model.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fill {
    #[default]
    Unmanaged,
    Changes(Changes),
    Refresh(Refresh),
}

impl Fill {
    pub(crate) fn unmanaged(&self) -> bool {
        matches!(self, Self::Unmanaged)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub database: String,
    pub table: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    pub input: Address,
    pub allow_delete: bool,
    /// Exact physical column names. A missing column is immutable.
    pub mutable: BTreeMap<String, Mutation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mutation {
    Any,
    Graph(TransitionGraph),
}

/// Direct edges, including entries for all sinks. Equality is implicit.
pub type TransitionGraph = BTreeMap<String, BTreeSet<String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refresh {
    pub mode: RefreshMode,
    /// Maximum time between successful completions in seconds. Independent
    /// of the end-to-end maximum lag of ordinary reads.
    pub every: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshMode {
    Full,
    Incremental,
}

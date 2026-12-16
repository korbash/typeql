//! Published physical contracts for managed tables. No positions or other
//! execution state belong to the semantic model.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub use typeql_protocol::refresh::{Address, HistoryContract, SchemaPolicy};

pub mod migration;
mod plan;
pub(crate) use plan::{history_definition, ReadPin};
pub(crate) mod states;
pub mod transitions;

/// Jobs for a single protected publication and the exact physical lookup
/// columns that an executor can index. These are never refresh receipts.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryDelivery {
    pub jobs: Vec<typeql_protocol::refresh::Job>,
    pub lookups: BTreeSet<(Address, Vec<String>)>,
    pub probes: BTreeSet<HistoryProbe>,
}

/// A complete typed tuple of columns to fetch before running delivery
/// checks. Local values come from the patch (changed) or the whole draft.
/// Only inverse probes compare nullable roles and constrain both branches.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryProbe {
    pub address: Address,
    pub columns: Vec<String>,
    pub local_fields: Vec<String>,
    pub changed: bool,
    pub null_safe: bool,
    pub version: Option<i64>,
}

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

    /// The next format decision cannot change accepted rows or the rules
    /// used to reason about their transitions. Keep their fingerprints
    /// identical to publications made before the policy was introduced.
    pub(crate) fn read_contract(&self) -> std::borrow::Cow<'_, Self> {
        use std::borrow::Cow;
        match self {
            Self::Changes(changes) if !changes.on_schema_change.is_compatible() => {
                Cow::Owned(Self::Changes(Changes {
                    on_schema_change: SchemaPolicy::Compatible,
                    ..changes.clone()
                }))
            }
            _ => Cow::Borrowed(self),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    pub input: Address,
    /// Admission of future input formats. Existing rows and transition
    /// rules have the same meaning under either policy.
    #[serde(default, skip_serializing_if = "SchemaPolicy::is_compatible")]
    pub on_schema_change: SchemaPolicy,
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

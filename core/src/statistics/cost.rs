//! Public accounting for the row-work policy. Unknown terms remain symbolic:
//! they can be cancelled only when every candidate has the same multiset.
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::BTreeMap, mem::size_of};

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub struct OperationCost {
    pub kind: String,
    pub table: Option<String>,
    pub population: Option<String>,
    pub left: Option<u64>,
    pub right: Option<u64>,
    pub output: Option<u64>,
    pub cost: Option<u64>,
    pub basis: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub struct PlanCost {
    pub version: u32,
    pub total: Option<u64>,
    /// Finite part, comparable only after cancellation. Invalid on overflow.
    pub known: u64,
    pub unknown: BTreeMap<String, u64>,
    pub overflow: bool,
    pub reads: usize,
    /// Execution order. Each shared producer occurs once in this list.
    pub operations: Vec<OperationCost>,
}

impl Default for PlanCost {
    fn default() -> Self {
        Self {
            version: VERSION,
            total: Some(0),
            known: 0,
            unknown: BTreeMap::new(),
            overflow: false,
            reads: 0,
            operations: Vec::new(),
        }
    }
}

impl PlanCost {
    pub fn estimated_bytes(&self) -> usize {
        size_of::<Self>()
            + self.operations.capacity() * size_of::<OperationCost>()
            + self
                .operations
                .iter()
                .map(|op| {
                    op.kind.capacity()
                        + op.basis.capacity()
                        + op.table.as_ref().map_or(0, String::capacity)
                        + op.population.as_ref().map_or(0, String::capacity)
                })
                .sum::<usize>()
            + self
                .unknown
                .keys()
                .map(|key| key.capacity() + size_of::<(String, u64)>() * 2)
                .sum::<usize>()
    }

    fn tables(&self) -> Vec<&str> {
        let mut names: Vec<_> = self
            .operations
            .iter()
            .filter_map(|op| op.table.as_deref())
            .collect();
        names.sort_unstable();
        names
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonMode {
    Rows,
    Structural,
}

impl ComparisonMode {
    /// Use a common order for the entire comparison block, even if some
    /// individual pairs could be ordered by a stronger rule.
    pub fn for_plans<'a>(plans: impl IntoIterator<Item = &'a PlanCost>) -> Self {
        let mut plans = plans.into_iter();
        let Some(first) = plans.next() else {
            return Self::Rows;
        };
        if first.overflow || plans.any(|plan| plan.overflow || plan.unknown != first.unknown) {
            Self::Structural
        } else {
            Self::Rows
        }
    }

    /// The caller breaks remaining ties by stable recipe identity.
    pub fn compare(self, a: &PlanCost, b: &PlanCost) -> Ordering {
        match self {
            Self::Rows => (a.known, a.reads).cmp(&(b.known, b.reads)),
            Self::Structural => (a.reads, a.operations.len()).cmp(&(b.reads, b.operations.len())),
        }
        .then_with(|| a.tables().cmp(&b.tables()))
    }
}

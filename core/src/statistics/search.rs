//! Public explanation of a physical search. The scope and the cost version
//! describe exactly what an optimality claim applies to.
use super::cost::{ComparisonMode, PlanCost};
use serde::{Deserialize, Serialize};
use std::mem::size_of;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchStatus {
    Optimal,
    BestFound,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Exhausted,
    Time,
    Memory,
    IncompleteDemand,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunnerUp {
    pub cost: PlanCost,
    /// Difference in work units after cancelling identical unknown terms.
    pub difference: Option<u64>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Exclusion {
    pub reason: String,
    pub count: usize,
    pub examples: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchReport {
    pub status: SearchStatus,
    pub stop_reason: StopReason,
    pub scope: String,
    pub comparison: ComparisonMode,
    pub cost: PlanCost,
    pub runner_up: Option<RunnerUp>,
    pub exclusions: Vec<Exclusion>,
    pub budget_ms: u64,
    pub first_us: u64,
    pub elapsed_us: u64,
    /// Attempts include failed and interrupted translations. Feasible
    /// counts only plans that finished normalization, preflight and costing.
    pub attempts: usize,
    pub feasible: usize,
    pub expanded: usize,
    pub pruned: usize,
    pub pending: usize,
    pub peak_queue_bytes: usize,
    pub materialization_misses: u64,
    pub lower_bound: Option<u64>,
    pub relative_gap: Option<f64>,
}

impl SearchReport {
    pub fn best_found(&self) -> bool {
        self.status == SearchStatus::BestFound
    }

    pub(crate) fn weight(&self) -> usize {
        let mut bytes = self.scope.capacity() + self.cost.estimated_bytes();
        if let Some(other) = &self.runner_up {
            bytes += other.cost.estimated_bytes() + other.reason.capacity();
        }
        bytes += self.exclusions.capacity() * size_of::<Exclusion>();
        for rejection in &self.exclusions {
            bytes += rejection.reason.capacity()
                + rejection.examples.capacity() * size_of::<String>()
                + rejection
                    .examples
                    .iter()
                    .map(String::capacity)
                    .sum::<usize>();
        }
        bytes
    }
}

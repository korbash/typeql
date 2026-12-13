//! Data checks and cardinality observations. The consumer executes jobs and
//! persists the completed run. Revalidate it against the current manifest and
//! request context before each compilation. Snapshots cannot be deserialized.
use crate::{datum::Datum, lua_boundary::DeclarationLocation, sql::Parameter};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

mod acceptance;
pub(crate) mod bounds;
pub mod cost;
mod evidence;
pub use evidence::*;
pub mod search;
#[cfg(test)]
mod tests;

pub const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessScope {
    /// Opaque identity of the connection, never credentials.
    pub connection: String,
    pub role: String,
    /// Effective visibility policy, including row filters.
    pub policy: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ObservationKey {
    Physical {
        database: String,
        table: String,
    },
    /// Canonical domain key with resolved inputs, identity and bound parameters.
    /// A static type hash does not identify a population.
    Logical {
        population: String,
    },
}

impl ObservationKey {
    pub(crate) fn weight(&self) -> usize {
        std::mem::size_of::<Self>()
            + match self {
                Self::Physical { database, table } => database.capacity() + table.capacity(),
                Self::Logical { population } => population.capacity(),
            }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatisticsManifest {
    pub version: u32,
    pub compiler: String,
    pub model: String,
    pub dialect: String,
    pub scope: AccessScope,
    /// Opaque identity of the complete set of source versions, when known.
    pub slice: Option<String>,
    pub checks: Vec<Check>,
    pub jobs: Vec<Job>,
    /// Proven inclusions, independent of check outcomes.
    pub subsets: Vec<Subset>,
    /// Proofs required to use physical row counts as logical upper bounds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<Coverage>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    pub database: String,
    pub table: String,
    pub population: String,
    pub prerequisites: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subset {
    pub child: ObservationKey,
    pub parent: ObservationKey,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub kind: CheckKind,
    pub declarations: Vec<DeclarationLocation>,
    pub guarantee: String,
    pub prerequisites: Vec<String>,
    pub unit: Unit,
    pub evidence: Evidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    Schema,
    FactKey,
    RowKey,
    NotNull,
    ValueType,
    Unique,
    Equation,
    Reference,
    Coverage,
    Subset,
    Partition,
    Inverse,
    StoredFormula,
    Aggregate,
    Image,
    Window,
    Freshness,
    ReferenceConsistency,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Rows,
    Facts,
    Keys,
    Groups,
    Values,
    Tables,
    Columns,
    Seconds,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Evidence {
    Schema {
        input: String,
        columns: BTreeMap<String, String>,
    },
    Freshness {
        input: String,
        max_lag: u64,
    },
    /// The query returning counterexamples, for inspection by the consumer.
    Sql {
        sql: String,
        parameters: Vec<Parameter>,
    },
    NoEvidence {
        reason: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(into = "WireJob", try_from = "WireJob")]
pub struct Job {
    pub id: String,
    pub sql: String,
    pub parameters: Vec<Parameter>,
    /// Stable input addresses and fingerprints of their resolved contracts.
    pub inputs: BTreeMap<String, String>,
    /// Ordered, unique aliases of nonnegative integer counters.
    pub columns: Vec<Counter>,
}

impl Job {
    /// Echo this signature with the answer so a stable job ID cannot attach
    /// previous values to a different SQL statement, input or output schema.
    pub fn fingerprint(&self) -> String {
        let fields = (
            &self.id,
            &self.sql,
            &self.parameters,
            &self.inputs,
            &self.columns,
        );
        let bytes = rmp_serde::to_vec_named(&fields).expect("serializable job");
        format!("{:x}", Sha256::digest(bytes))
    }
}

// Adapters echo a signature, they need not reproduce the Rust encoding.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireJob {
    id: String,
    sql: String,
    parameters: Vec<Parameter>,
    inputs: BTreeMap<String, String>,
    columns: Vec<Counter>,
    fingerprint: String,
}

impl From<Job> for WireJob {
    fn from(job: Job) -> Self {
        Self {
            fingerprint: job.fingerprint(),
            id: job.id,
            sql: job.sql,
            parameters: job.parameters,
            inputs: job.inputs,
            columns: job.columns,
        }
    }
}

impl TryFrom<WireJob> for Job {
    type Error = &'static str;

    fn try_from(wire: WireJob) -> Result<Self, Self::Error> {
        let job = Self {
            id: wire.id,
            sql: wire.sql,
            parameters: wire.parameters,
            inputs: wire.inputs,
            columns: wire.columns,
        };
        if wire.fingerprint != job.fingerprint() {
            return Err("invalid job fingerprint");
        }
        Ok(job)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counter {
    pub column: String,
    pub source: CounterSource,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CounterSource {
    /// One calculation can witness several declarations.
    Violations { checks: Vec<String> },
    Observation {
        key: ObservationKey,
        /// Identity of the measured object and its semantic inputs, excluding
        /// display names and the choice of a provider.
        fingerprint: String,
        prerequisites: Vec<String>,
        origin: Origin,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    FullCount,
    ExactMetadata,
    Summary,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompletedRun {
    pub version: u32,
    pub compiler: String,
    pub model: String,
    pub dialect: String,
    pub scope: AccessScope,
    pub slice: Option<String>,
    /// Unix seconds at measurement, not when this run was read from disk.
    pub observed_at: u64,
    #[serde(default)]
    pub sources: BTreeMap<String, SourceEvidence>,
    pub results: Vec<JobResult>,
}

impl CompletedRun {
    /// Correlate a standalone report with the input retained by the consumer.
    /// Not used for plan reuse.
    pub fn id(&self) -> String {
        let bytes = rmp_serde::to_vec_named(self).expect("serializable run");
        format!("{:x}", Sha256::digest(bytes))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobResult {
    pub job: String,
    pub fingerprint: String,
    pub slice: Option<String>,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    /// Keep the raw shape until validation, including duplicate columns and
    /// empty or multiple rows. Only unsigned and nonnegative signed integers fit.
    Summary {
        columns: Vec<String>,
        rows: Vec<Vec<Datum>>,
    },
    Error {
        reason: String,
    },
    NoEvidence {
        reason: String,
    },
}

/// The caller supplies the current effective access policy and data version
/// for every request. Age is in seconds and is used only without a known match.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptanceContext {
    pub scope: AccessScope,
    pub slice: Option<String>,
    pub now: u64,
    pub max_age: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AcceptanceReport {
    pub run_id: String,
    /// A rejected envelope publishes no numbers. A complete run may still
    /// contain individual failed checks or missing observations.
    pub rejection: Option<Rejection>,
    pub jobs: BTreeMap<String, Rejection>,
    pub checks: BTreeMap<String, CheckResult>,
    pub freshness: BTreeMap<String, FreshnessMeasurement>,
    pub observations: Vec<Measurement>,
    #[serde(skip)]
    pub snapshot: StatisticsSnapshot,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Rejection {
    InvalidManifest { reason: String },
    Version,
    Model,
    Dialect,
    Scope,
    Slice,
    Future,
    Expired,
    UnknownAgePolicy,
    MissingJob { job: String },
    UnknownJob { job: String },
    Fingerprint,
    Shape,
    InvalidCount,
    InconsistentRetry,
    Error { reason: String },
    NoEvidence { reason: String },
    Prerequisite { check: String },
    Conflict,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CheckResult {
    Pass { violations: u64 },
    Fail { violations: u64 },
    Error { reason: Rejection },
    NoEvidence { reason: Rejection },
}

#[derive(Clone, Debug, Serialize)]
pub struct Measurement {
    pub job: String,
    pub column: String,
    pub key: ObservationKey,
    pub origin: Origin,
    pub fingerprint: String,
    pub prerequisites: Vec<String>,
    pub value: Option<u64>,
    pub estimated: bool,
    pub rejection: Option<Rejection>,
}

/// Equality covers all cost-relevant conditions. An identical measurement in
/// a second run need not invalidate a cached choice. Expiration changes Some to None.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Observation {
    pub value: u64,
    pub estimated: bool,
    conditions: [u8; 32],
    // A counterexample can disprove R(table) >= N(population) without
    // invalidating R itself. Include this input in the plan manifest's Eq.
    uncovered: std::collections::BTreeSet<String>,
}

impl Observation {
    fn bounds(&self, population: impl ToString) -> bool {
        self.uncovered.is_empty() || !self.uncovered.contains(&population.to_string())
    }

    pub(crate) fn weight(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.uncovered.len() * 2 * std::mem::size_of::<String>()
            + self.uncovered.iter().map(String::capacity).sum::<usize>()
    }
}

#[derive(Clone, Debug, Default)]
pub struct StatisticsSnapshot(Arc<BTreeMap<ObservationKey, Observation>>);

impl StatisticsSnapshot {
    /// Restrict a validated snapshot for a comparison on the same data.
    pub fn retaining(&self, mut keep: impl FnMut(&ObservationKey) -> bool) -> Self {
        Self(Arc::new(
            self.0
                .iter()
                .filter(|(key, _)| keep(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ))
    }

    pub fn observation(&self, key: &ObservationKey) -> Option<&Observation> {
        self.0.get(key)
    }

    pub fn get(&self, key: &ObservationKey) -> Option<u64> {
        self.observation(key).map(|observation| observation.value)
    }

    #[cfg(test)]
    pub(crate) fn fixture(values: impl IntoIterator<Item = (ObservationKey, u64)>) -> Self {
        Self(Arc::new(
            values
                .into_iter()
                .map(|(key, value)| {
                    (
                        key,
                        Observation {
                            value,
                            estimated: false,
                            conditions: [0; 32],
                            uncovered: Default::default(),
                        },
                    )
                })
                .collect(),
        ))
    }
}

#[derive(Clone, Debug, Default)]
pub struct PlanningOptions {
    pub snapshot: StatisticsSnapshot,
    pub budget_ms: u64,
}

impl PlanningOptions {
    pub fn get(&self, key: &ObservationKey) -> Option<u64> {
        self.snapshot.get(key)
    }

    pub fn observation(&self, key: &ObservationKey) -> Option<&Observation> {
        self.snapshot.observation(key)
    }
}

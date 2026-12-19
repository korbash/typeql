//! Versioned exchange between the planner and a consumer-owned executor.
//! Discovery and recovery are read-only. Execution requires a bound plan.
//! Timestamps are Unix seconds and durations are seconds. Rows, keys and
//! credentials stay with the executor.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const VERSION: u32 = 1;
/// Immutable state deliveries use a separate wire version, including their
/// schema fingerprints and unordered, typed content hashes.
pub const HISTORY_VERSION: u32 = 4;

/// Call with deterministic inputs (ordered collections, stable field order).
pub fn fingerprint(value: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(value).expect("serializable refresh metadata");
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AdapterRequest {
    Discover(RefreshPlan),
    Execute(RefreshPlan),
    Recover(RecoveryRequest),
    InspectRelease(ReleaseRequest),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AdapterResponse {
    Discovered(Discovery),
    /// Only discovery may decline a particular cut and allow replanning.
    Unavailable {
        plan_id: String,
        scope: AccessScope,
        reason: InputIssue,
    },
    Published(RefreshReceipt),
    Recovered {
        plan: Box<RefreshPlan>,
        receipt: RefreshReceipt,
    },
    Release(ReleaseSnapshot),
    Error(String),
}

/// Look up a committed run by its bound ID. There is deliberately no
/// execution payload and no option to fall back to the current head.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRequest {
    pub version: u32,
    pub plan_id: String,
    pub target: String,
    pub scope: AccessScope,
    pub dialect: String,
}

impl RecoveryRequest {
    /// Validate the original plan against the caller's ID before trusting
    /// its pins, predecessor, definition or receipt. No new discovery.
    pub fn accept(&self, plan: &RefreshPlan, receipt: &RefreshReceipt) -> Result<(), String> {
        if !(self.version == HISTORY_VERSION
            || (self.version == VERSION && plan.version == VERSION))
            || self.plan_id != plan.plan_id
            || self.target != plan.request.target
            || Some(&self.scope) != plan.request.scope.as_ref()
            || self.dialect != plan.request.dialect
        {
            return Err("refresh recovery does not match the requested run".into());
        }
        plan.accept(receipt)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadStrategy {
    /// Also used for v1 plans without explicit routing metadata.
    #[default]
    Automatic,
    /// The chosen implementation reads at least one derived publication.
    Managed,
    /// The search explicitly excluded all derived publications.
    BaseOnly,
}

impl ReadStrategy {
    fn automatic(&self) -> bool {
        *self == Self::Automatic
    }
}

/// Reasons to discard the whole proposal and discover a new independent cut.
/// Missing evidence, invalid metadata and execution errors are never retryable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputIssue {
    MissingInput,
    InconsistentLineage,
    StaleDefinition,
    StaleEquations,
    ExcessiveLag,
}

impl std::fmt::Display for InputIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingInput => "refresh: upstream unavailable",
            Self::InconsistentLineage => "refresh: upstream unavailable, inconsistent lineage",
            Self::StaleDefinition => "refresh: stale input definition",
            Self::StaleEquations => "refresh: stale input equations",
            Self::ExcessiveLag => "refresh: input freshness not established",
        })
    }
}

impl std::error::Error for InputIssue {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessScope {
    /// Opaque identity of the connection, never credentials.
    pub connection: String,
    pub role: String,
    /// Effective visibility policy, including row filters.
    pub policy: String,
}

mod address;
mod history;
pub mod publish;
pub use address::Address;
pub use history::{
    HistoryBatch, HistoryContract, HistoryEvidence, HistoryPart, HistoryRegistry, HistorySchema,
};
mod schema;
pub use schema::{
    SchemaChange, SchemaColumn, SchemaDecision, SchemaPolicy, SchemaProfile, SchemaRef,
    BATCHES_SUFFIX,
};
mod stage;
pub use stage::Stage;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshRequest {
    pub target: String,
    pub scope: Option<AccessScope>,
    pub dialect: String,
    pub full: bool,
    pub reset: bool,
    pub discovery: Option<Discovery>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    /// Named-slot view. Its publication records a validated input cut, not stored results.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub view: bool,
    pub target: String,
    /// Omit on legacy documents so their sealed plan IDs remain verifiable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_semantics: Option<RefreshSemantics>,
    pub address: Address,
    /// Physical row address within the current generation.
    pub key: Vec<String>,
    /// Fingerprint of a tuple role recovered from a literal filter instead
    /// of a physical column. This proof belongs to the physical row key,
    /// independently of the equations used for first-ingestion history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_key_role: Option<String>,
    /// Proof for a direct scalar key on a filtered domain. Omit on legacy
    /// publications to preserve their sealed plan IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_proof: Option<KeyProof>,
    /// Domain cardinality, including when an explicit key names physical
    /// columns. Older publications may omit this proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub single_row: Option<SingleRow>,
    /// Fingerprint of the resolved domain.
    pub domain: String,
    pub slots: Vec<Slot>,
    /// Fingerprint of the source transition rules.
    pub contract: String,
    /// Fingerprints of literal catalogues used by this definition.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub catalogs: std::collections::BTreeMap<String, String>,
    /// Stable source name for ingestion, independent of delivery formats.
    pub input: Option<Address>,
    /// Admission of future formats is independent of row transition rules.
    #[serde(default, skip_serializing_if = "SchemaPolicy::is_compatible")]
    pub on_schema_change: SchemaPolicy,
    /// State histories have immutable revisions and no operation stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryContract>,
    pub mode: Mode,
    pub every: Option<u64>,
    pub max_lag: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyProof {
    /// Fingerprint of the selected injection before restriction to the filter.
    pub identity: String,
    /// Exact key slot equation on the domain of this publication.
    pub formula: String,
}

/// Whether the represented set is all of Unit or a possibly empty subset.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SingleRow {
    Required,
    Optional,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshSemantics {
    /// Preserve observable numeric values and propagate changes through
    /// nested reads. A legacy publication cannot certify these properties.
    V2,
}

impl Definition {
    /// A NULL role of a tuple is a value, even if it is the only stored role.
    pub fn is_scalar_key(&self) -> bool {
        self.key.len() == 1 && self.fixed_key_role.is_none()
    }

    pub fn same_row_key(&self, other: &Self) -> bool {
        self.key == other.key && self.fixed_key_role == other.fixed_key_role
    }

    fn key_identity(&self, slot: &Slot) -> Option<&str> {
        let proof = self.key_proof.as_ref()?;
        (self.mode != Mode::Ingest
            && self.single_row.is_none()
            && self.is_scalar_key()
            && self.key[0] == slot.name
            && !slot.nullable
            && !proof.identity.trim().is_empty()
            && !proof.formula.trim().is_empty()
            && proof.formula == slot.formula)
            .then_some(proof.identity.as_str())
    }

    /// Restricting the same injection to another set preserves the key on
    /// common rows. The migration must still recheck membership separately.
    pub fn same_key_formula(&self, old: &Self, slot: &Slot, previous: &Slot) -> bool {
        slot.formula == previous.formula
            || (self.domain != old.domain
                && slot.name == previous.name
                && slot.ty == previous.ty
                && self
                    .key_identity(slot)
                    .is_some_and(|identity| old.key_identity(previous) == Some(identity)))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub name: String,
    pub ty: String,
    pub nullable: bool,
    /// Fingerprint including resolved inputs.
    pub formula: String,
}

impl Slot {
    /// SQLite can preserve both INTEGER and REAL for these slots. Numeric
    /// identity alone does not determine the result of a native text cast.
    pub fn has_numeric_classes(&self) -> bool {
        matches!(self.ty.as_str(), "decimal" | "double" | "variant")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Ingest,
    Full,
    Incremental,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    pub version: u32,
    /// ID of the submitted static plan.
    pub plan_id: String,
    pub scope: AccessScope,
    pub capabilities: Capabilities,
    /// Opaque token for revalidating all pins before reading and publishing.
    pub pin: String,
    pub now: u64,
    pub previous: Option<RefreshReceipt>,
    pub intervals: Vec<Interval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryRegistry>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub transactions: bool,
    pub atomic_switch: bool,
    pub pinned_reads: bool,
    pub consistent_inputs: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub address: Address,
    pub generation: String,
    pub version: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedInput {
    pub publication: Position,
    pub definition: Definition,
    /// Only immediate inputs. The enclosing interval stores each managed
    /// publication once, including at a diamond in the derivation.
    pub positions: Vec<Position>,
    pub read_equations: Vec<ReadEquation>,
    /// Positive evidence for this calculation's direct ordinary reads.
    /// Missing on legacy runs, including their sealed plan IDs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub order_independent: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interval {
    /// Exclusive lower bound, absent for a new input.
    pub from: Option<Position>,
    pub to: Position,
    /// Transitive inputs included in the upper bound.
    pub ancestors: Vec<Position>,
    pub definition: Option<Definition>,
    /// Exact applied equations at the upper cut, without nested receipts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub publications: Vec<AppliedInput>,
    pub history: bool,
    pub breaking: bool,
    pub lag: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<InputVolume>,
    /// Registry entries for a raw input only.
    pub batches: Vec<Batch>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub batch_id: u64,
    pub breaking: bool,
    pub rows: u64,
    pub published_at: u64,
    /// Fractional part of published_at for exact first-arrival timestamps.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub published_at_nanos: u32,
    pub fingerprint: String,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadEquation {
    pub used: bool,
    pub address: Address,
    pub formula: String,
    pub columns: Vec<String>,
    /// Interpretation of the columns actually used for this formula.
    pub fingerprint: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshPlan {
    /// A compiler-produced SELECT with logical relation operands for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_query: Option<String>,
    /// Counterexamples among downstream readers of a formula view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_check: Option<String>,
    pub version: u32,
    pub plan_id: String,
    pub request: RefreshRequest,
    pub definition: Definition,
    // Omit defaults so archived v1 plans preserve their original plan_id.
    #[serde(default, skip_serializing_if = "ReadStrategy::automatic")]
    pub read_strategy: ReadStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_issue: Option<InputIssue>,
    /// Static ownership checks that need the executor's current database.
    /// These are assumptions, not reads or members of the input cut.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub potential_aliases: Vec<(Address, Address)>,
    pub reads: Vec<Address>,
    /// Typed slots read for integrity only. A writer may check its own
    /// history in the publication transaction without pinning a second input.
    pub check_reads: Vec<(Address, Vec<Slot>)>,
    #[serde(default)]
    pub read_equations: Vec<ReadEquation>,
    /// Positive evidence for this calculation's direct ordinary reads.
    /// Missing on legacy runs, including their sealed plan IDs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub order_independent: bool,
    pub compiler: String,
    pub migration: Migration,
    /// Decisions in delivery order for this exact pinned prefix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schema_changes: Vec<SchemaChange>,
    pub schedule: Option<Schedule>,
    pub mode: Mode,
    pub action: Action,
    pub jobs: Vec<Job>,
    pub diagnostics: Vec<String>,
    pub estimates: Estimates,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Ingest,
    Initial,
    Reset,
    Full,
    Incremental,
    Verify,
    MigrationRequired,
    FullRequired,
    Unavailable,
    BudgetExceeded,
}

mod estimates;
pub use estimates::{Estimates, InputVolume, RowRange, Work};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    pub role: JobRole,
    pub sql: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairScope {
    Delivery,
    /// Equality on both key components across all accepted generations.
    Archive,
    // These two scopes remain decodable for archived receipts.
    Maximum,
    Earlier,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum JobRole {
    Check,
    /// Batch keys at or below their accepted maximum. Empty skips both lookups.
    PairCandidates,
    PairCheck(PairScope),
    Candidates {
        slot: Option<String>,
    },
    Patch {
        batch: Option<u64>,
    },
}

impl JobRole {
    /// Ordered proof required for each history batch, including empty ones.
    pub const PAIR_CHECKS: [Self; 2] = [
        Self::PairCheck(PairScope::Delivery),
        Self::PairCheck(PairScope::Archive),
    ];

    pub(crate) const LEGACY_PAIR_CHECKS: [Self; 4] = [
        Self::PairCheck(PairScope::Delivery),
        Self::PairCandidates,
        Self::PairCheck(PairScope::Maximum),
        Self::PairCheck(PairScope::Earlier),
    ];
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshReceipt {
    pub version: u32,
    pub plan_id: String,
    pub scope: AccessScope,
    pub definition: Definition,
    #[serde(default)]
    pub read_equations: Vec<ReadEquation>,
    /// Positive evidence for this calculation's direct ordinary reads.
    /// Missing on legacy runs, including their sealed plan IDs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub order_independent: bool,
    pub predecessor: Option<Position>,
    pub publication: Position,
    pub positions: Vec<Position>,
    pub ancestors: Vec<Position>,
    pub breaking: bool,
    pub completed_at: u64,
    pub counters: Counters,
    pub results: Vec<JobResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryEvidence>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counters {
    pub operations: u64,
    pub inserted: u64,
    pub updated: u64,
    pub deleted: u64,
    pub written: u64,
    pub rows_before: u64,
    pub rows_after: u64,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobResult {
    pub duration_us: Option<u64>,
    pub id: String,
    /// Output rows. A check must return zero violations.
    pub rows: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    pub added: Vec<String>,
    pub backfill: Vec<String>,
    /// For added copies of an existing source value, the compiler selects
    /// the retained column to copy before checking the migrated state.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub copies: std::collections::BTreeMap<String, String>,
    /// Old inputs unavailable for these slots. The planner must cover
    /// membership independently and recompute each slot on the new domain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_history: Vec<(Address, Vec<String>)>,
    pub membership: bool,
    pub transitions: bool,
    pub incompatible: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub deadline: Option<u64>,
    pub due: bool,
    pub overdue: bool,
    pub lag: Option<u64>,
}

impl Action {
    pub fn executable(self) -> bool {
        matches!(
            self,
            Self::Ingest
                | Self::Initial
                | Self::Full
                | Self::Incremental
                | Self::Reset
                | Self::Verify
        )
    }
}

impl RefreshPlan {
    /// Includes the compiler, SQL, input definitions, pins and predecessor.
    pub fn seal(&mut self) {
        self.plan_id.clear();
        self.plan_id = fingerprint(self);
    }
}

mod acceptance;
pub use acceptance::release::{ReleaseRequest, ReleaseSnapshot};
pub use acceptance::{validate_batches, Lineage};
#[cfg(test)]
mod tests;

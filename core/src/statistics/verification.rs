//! Verification is about an immutable slice. Never trust a previous verdict,
//! a serialized snapshot, or SQL supplied by a history file. Replay raw answers
//! against jobs regenerated from this publication, beginning with a full run.
use super::*;
use crate::{data_tests::batch::address, CoreError, PublishedModel};
use std::collections::BTreeSet;
use typeql_protocol::refresh::{Address, Position, ReadStrategy, RefreshPlan, RefreshReceipt};

mod publications;
#[cfg(test)]
mod tests;
pub use publications::{TransitionCheck, TransitionReport};

type Result<T> = std::result::Result<T, CoreError>;

/// Never accept the inner manifest or run through the standalone v1 protocol.
pub const VERIFICATION_VERSION: u32 = 2;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullVerification {
    pub manifest: StatisticsManifest,
    pub run: CompletedRun,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationHistory {
    pub baseline: FullVerification,
    #[serde(default)]
    pub steps: Vec<VerificationStep>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationStep {
    pub interval: VerificationInterval,
    pub answer: VerificationAnswer,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationRequest {
    pub history: VerificationHistory,
    pub interval: VerificationInterval,
}

/// Executor attestations, bound by the echoed plan ID. Each old relation is
/// the entire visible input at `from`, including duplicates. New relations
/// retain their normal physical names within the pinned transaction.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationInterval<E = Publication> {
    pub scope: AccessScope,
    pub from: String,
    pub to: String,
    pub inputs: BTreeMap<String, VerificationInput<E>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationInput<E = Publication> {
    pub previous: Address,
    /// False for an untrusted journal, a dependent copy, or partial snapshots.
    pub independent: bool,
    pub single_writer: bool,
    /// Omit when either snapshot's comparison semantics are unknown.
    pub comparison: Option<Comparison>,
    /// Optional. Without this evidence R still requires an unfiltered count.
    pub publications: Option<Publications<E>>,
}

/// Executor fingerprints include the physical value carriers, collations
/// and session settings that determine the results of these checks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Comparison {
    pub previous: String,
    pub current: String,
    /// Equality on both sides preserves every observable difference, including
    /// binary text distinctions and exact numeric values.
    pub exact: bool,
}

impl Comparison {
    fn stable(&self, prior: Option<&String>) -> bool {
        self.exact
            && !self.current.trim().is_empty()
            && self.previous == self.current
            && prior.is_none_or(|fingerprint| fingerprint == &self.previous)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publications<E = Publication> {
    pub from: Position,
    pub to: Position,
    /// All changed rows and both physical counters use exactly this visibility.
    pub same_visibility: bool,
    pub entries: Vec<E>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    pub plan: RefreshPlan,
    pub receipt: RefreshReceipt,
}

impl VerificationInterval {
    fn pins(&self) -> VerificationInterval<RefreshReceipt> {
        VerificationInterval {
            scope: self.scope.clone(),
            from: self.from.clone(),
            to: self.to.clone(),
            inputs: self
                .inputs
                .iter()
                .map(|(name, input)| {
                    (
                        name.clone(),
                        VerificationInput {
                            previous: input.previous.clone(),
                            independent: input.independent,
                            single_writer: input.single_writer,
                            comparison: input.comparison.clone(),
                            publications: input.publications.as_ref().map(|history| Publications {
                                from: history.from.clone(),
                                to: history.to.clone(),
                                same_visibility: history.same_visibility,
                                entries: history
                                    .entries
                                    .iter()
                                    .map(|entry| entry.receipt.clone())
                                    .collect(),
                            }),
                        },
                    )
                })
                .collect(),
        }
    }
}

/// The executor confirms the pinned old and new sides by echoing plan_id.
/// Previous check answers and archived SQL are never sent to the executor.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationManifest {
    pub version: u32,
    pub plan_id: String,
    pub previous_run: String,
    pub interval: VerificationInterval<RefreshReceipt>,
    pub scoped_jobs: BTreeSet<String>,
    pub manifest: StatisticsManifest,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationAnswer {
    pub plan_id: String,
    pub run: CompletedRun,
}

#[derive(Clone, Debug, Serialize)]
pub struct VerificationReport {
    pub plan_id: String,
    pub scoped_jobs: BTreeSet<String>,
    pub transitions: Vec<TransitionReport>,
    pub acceptance: AcceptanceReport,
}

fn digest(data: &impl Serialize) -> String {
    crate::contract_fingerprint::statistics(data)
}

fn missing(reason: &str) -> CoreError {
    CoreError::Invalid(format!("no_evidence: {reason}. Run a full verification"))
}

fn accepted(
    manifest: &StatisticsManifest,
    run: &CompletedRun,
    now: u64,
    version: u32,
    observations: Vec<Measurement>,
) -> Result<AcceptanceReport> {
    let context = AcceptanceContext {
        scope: manifest.scope.clone(),
        slice: manifest.slice.clone(),
        now,
        max_age: None,
    };
    let report = manifest
        .validate(run, &context, version, observations)
        .map_err(|_| missing("incomplete or inconsistent verification run"))?;
    if report.jobs.values().any(|reason| {
        !matches!(
            reason,
            Rejection::Error { .. } | Rejection::NoEvidence { .. }
        )
    }) {
        return Err(missing("incomplete or inconsistent verification run"));
    }
    Ok(report)
}

/// Only generated jobs can enter this state. Retain the last accepted results,
/// not a database of proof flags in the model.
struct Chain<'a> {
    full: StatisticsManifest,
    run: &'a CompletedRun,
    head: String,
    report: VerificationReport,
    receipts: BTreeMap<String, RefreshReceipt>,
    comparisons: BTreeMap<String, String>,
    publication_profile: Option<typeql_protocol::refresh::SchemaProfile>,
}

impl<'a> Chain<'a> {
    fn start(full: StatisticsManifest, baseline: &'a FullVerification, now: u64) -> Result<Self> {
        if full.slice.is_none() || digest(&full) != digest(&baseline.manifest) {
            return Err(missing(
                "changed full verification contract or unknown slice",
            ));
        }
        let acceptance = accepted(&full, &baseline.run, now, FORMAT_VERSION, Vec::new())?;
        Ok(Self {
            full,
            run: &baseline.run,
            head: digest(baseline),
            report: VerificationReport {
                plan_id: String::new(),
                scoped_jobs: BTreeSet::new(),
                transitions: Vec::new(),
                acceptance,
            },
            receipts: BTreeMap::new(),
            comparisons: BTreeMap::new(),
            publication_profile: None,
        })
    }

    fn prepare(&self, model: &PublishedModel, interval: &VerificationInterval) -> Result<Prepared> {
        if self.full.scope != interval.scope
            || self.run.slice.as_ref() != Some(&interval.from)
            || interval.to.trim().is_empty()
            || interval.from == interval.to
        {
            return Err(missing(
                "scope changed or verification history is discontinuous",
            ));
        }
        let mut current = self.full.clone();
        current.slice = Some(interval.to.clone());
        let mut previous = BTreeMap::new();
        let mut counters = publications::Counters::default();
        let inputs = current
            .jobs
            .iter()
            .flat_map(|job| job.inputs.keys())
            .collect::<BTreeSet<_>>();
        let mut old = BTreeSet::new();
        for (name, input) in &interval.inputs {
            let relation = &input.previous;
            let key = address(&relation.database, &relation.table);
            if !inputs.contains(name)
                || inputs.contains(&key)
                || !old.insert(key)
                || relation.database.trim().is_empty()
                || relation.table.trim().is_empty()
            {
                return Err(missing("unknown or aliased verification input"));
            }
            if !input.independent
                || !input.single_writer
                || !pinned(self.run, name)
                || !input
                    .comparison
                    .as_ref()
                    .is_some_and(|c| c.stable(self.comparisons.get(name)))
            {
                continue;
            }
            previous.insert(
                name.clone(),
                (relation.database.clone(), relation.table.clone()),
            );
            if let Some(chain) = &input.publications {
                counters.verify(name, chain, self, interval)?;
                for publication in &chain.entries {
                    let plan = &publication.plan;
                    let expected = match plan.read_strategy {
                        ReadStrategy::BaseOnly => model.refresh_base_plan(&plan.request)?,
                        ReadStrategy::Automatic | ReadStrategy::Managed => {
                            model.refresh_plan(&plan.request)?
                        }
                    };
                    if &expected != plan {
                        return Err(missing("publication uses an obsolete refresh plan"));
                    }
                }
            }
        }
        let eligible = current
            .jobs
            .iter()
            .filter(|job| {
                job.inputs.keys().all(|input| previous.contains_key(input))
                    && job.columns.iter().all(|counter| match &counter.source {
                        CounterSource::Violations { checks } => checks.iter().all(|id| {
                            matches!(
                                self.report.acceptance.checks.get(id),
                                Some(CheckResult::Pass { .. })
                            )
                        }),
                        CounterSource::Observation { .. } => true,
                    })
            })
            .map(|job| job.id.clone())
            .collect::<BTreeSet<_>>();
        let (mut manifest, scoped_jobs) =
            model.scoped_data_tests(&current, &previous, &eligible)?;
        if !scoped_jobs.is_subset(&eligible)
            || manifest.jobs.iter().any(|job| {
                scoped_jobs.contains(&job.id)
                    && job
                        .columns
                        .iter()
                        .any(|c| matches!(c.source, CounterSource::Observation { .. }))
            })
        {
            return Err(CoreError::Internal(
                "invalid observation or scope in partial verification".into(),
            ));
        }
        counters.plan_counts(&current, &mut manifest, &scoped_jobs)?;
        let version = VERIFICATION_VERSION;
        manifest.version = version;
        let plan_id = digest(&(version, &self.head, interval, &manifest, &scoped_jobs));
        Ok(Prepared {
            plan: VerificationManifest {
                version,
                plan_id,
                previous_run: self.report.acceptance.run_id.clone(),
                interval: interval.pins(),
                scoped_jobs,
                manifest,
            },
            counters,
        })
    }

    fn advance(
        &mut self,
        prepared: Prepared,
        answer: &'a VerificationAnswer,
        now: u64,
    ) -> Result<()> {
        let Prepared { plan, counters } = prepared;
        if answer.plan_id != plan.plan_id || answer.run.observed_at < self.run.observed_at {
            return Err(missing("wrong verification plan or out of order result"));
        }
        for job in &plan.manifest.jobs {
            // Version 2 binds every result to the destination slice, including
            // a single physical count produced by a full fallback job.
            if !job.inputs.keys().all(|input| pinned(&answer.run, input)) {
                return Err(missing("unconfirmed current input versions"));
            }
        }
        counters.check_slice(&answer.run)?;
        let acceptance = accepted(
            &plan.manifest,
            &answer.run,
            now,
            VERIFICATION_VERSION,
            counters.observations,
        )?;
        self.head = digest(&(&plan.plan_id, &acceptance.run_id));
        self.run = &answer.run;
        // A Verify changes the published receipt even when the version stays
        // fixed. Never bridge a missing receipt by matching version and size.
        self.receipts.extend(counters.receipts);
        self.publication_profile = counters.profile.or(self.publication_profile);
        self.comparisons = plan
            .interval
            .inputs
            .into_iter()
            .filter_map(|(name, input)| {
                let current = input.comparison?.current;
                (!current.trim().is_empty()).then_some((name, current))
            })
            .collect();
        self.report = VerificationReport {
            plan_id: plan.plan_id,
            scoped_jobs: plan.scoped_jobs,
            transitions: counters.transitions,
            acceptance,
        };
        Ok(())
    }
}

fn pinned(run: &CompletedRun, name: &str) -> bool {
    run.sources
        .get(name)
        .is_some_and(|s| s.slice.is_some() && s.slice == run.slice)
}

struct Prepared {
    plan: VerificationManifest,
    counters: publications::Counters,
}

impl PublishedModel {
    fn replay_verification<'a>(
        &self,
        history: &'a VerificationHistory,
        context: &AcceptanceContext,
    ) -> Result<Chain<'a>> {
        let full =
            self.statistics_manifest(context.scope.clone(), history.baseline.run.slice.clone())?;
        let mut chain = Chain::start(full, &history.baseline, context.now)?;
        let mut slices = BTreeSet::from([chain.run.slice.as_deref()]);
        for step in &history.steps {
            if !slices.insert(Some(&step.interval.to)) {
                return Err(missing("repeated slice in verification history"));
            }
            let prepared = chain.prepare(self, &step.interval)?;
            chain.advance(prepared, &step.answer, context.now)?;
        }
        Ok(chain)
    }

    pub fn verification_manifest(
        &self,
        request: &VerificationRequest,
        context: &AcceptanceContext,
    ) -> Result<VerificationManifest> {
        if context.slice.as_ref() != Some(&request.interval.to)
            || context.slice == request.history.baseline.run.slice
            || request
                .history
                .steps
                .iter()
                .any(|s| s.interval.to == request.interval.to)
        {
            return Err(missing(
                "verification requires a distinct pinned destination slice",
            ));
        }
        let chain = self.replay_verification(&request.history, context)?;
        Ok(chain.prepare(self, &request.interval)?.plan)
    }

    /// A replayed report is also the only path from a history archive to a
    /// planning snapshot. Age estimates never bridge unknown slices here.
    pub fn accept_verification(
        &self,
        history: &VerificationHistory,
        context: &AcceptanceContext,
    ) -> Result<VerificationReport> {
        if history.steps.is_empty() || context.slice.is_none() {
            return Err(missing(
                "verification history requires a step and an exact slice",
            ));
        }
        let chain = self.replay_verification(history, context)?;
        if context.slice != chain.run.slice {
            return Err(missing("verification ended at another slice"));
        }
        Ok(chain.report)
    }
}

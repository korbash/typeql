//! A verification publishes the measurement, not just its verdict. The
//! private baseline stays in the server schema and never enters HTTP.
use super::{
    api::{self, Change},
    scheduler::{self, CheckOutcome, CheckReport},
    Bridge, Build, Record, Result, Server,
};
use crate::{data_test_runner, release::Opened};
use serde::{Deserialize, Serialize};
use typeql_core::statistics::{verification::FullVerification, AcceptanceReport, HistoryInput};
use typeql_protocol::refresh::{fingerprint, ReleaseRequest, ReleaseSnapshot};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Checked {
    pub report: CheckReport,
    pub generation: String,
    pub finished_at: u64,
    pub archive: String,
    digest: String,
}

#[derive(Serialize)]
struct Evidence {
    baseline: FullVerification,
    registries: Vec<HistoryInput>,
    acceptance: AcceptanceReport,
}

#[derive(Serialize)]
struct Observation<'a> {
    issues: &'a [String],
    revision: u64,
    candidate: bool,
    build: &'a Build,
    generation: &'a str,
    snapshot: &'a ReleaseSnapshot,
    finished_at: u64,
    report: &'a CheckReport,
    evidence: Option<Evidence>,
}

/// A candidate verification or a scheduled check of an open release. The
/// revision preceding every manifest and registry read fences the archive.
pub(super) struct Cut<'a, M> {
    pub model: &'a M,
    pub build: &'a Build,
    pub generation: &'a str,
    pub request: &'a ReleaseRequest,
    pub snapshot: &'a ReleaseSnapshot,
    pub candidate: bool,
}

impl<B: Bridge> Server<B> {
    fn evidence(
        &self,
        cut: &Cut<'_, B::Model>,
        revision: u64,
        runs: Option<&str>,
        phase: &mut &'static str,
    ) -> Result<Option<Evidence>> {
        let request = cut.request;
        let snapshot = cut.snapshot;
        request.accept(snapshot)?;
        if self
            .bridge
            .release(cut.model, cut.build, Some(snapshot.clone()))?
            != *request
            || self.bridge.inspect(request, runs)? != *snapshot
        {
            return Err("stale: verification input changed".into());
        }
        // A release may legitimately contain lagging heads. Full data
        // tests require the versions those heads actually consumed.
        // Reading the registries already verifies the full archive on
        // both sides. A separate empty pass over the same cut is redundant.
        *phase = "history inputs and dependent versions";
        let Some(registries) = self
            .bridge
            .history_inputs(snapshot, revision, runs, request)?
        else {
            return Ok(None);
        };
        let slice = fingerprint(snapshot);
        *phase = "verification manifest";
        let manifest = self
            .bridge
            .statistics(cut.model, &slice, registries.clone())?;
        if manifest.scope != self.config.scope
            || manifest.slice.as_ref() != Some(&slice)
            || manifest.dialect != request.dialect
        {
            return Err(
                "server: verification manifest does not describe the selected slice".into(),
            );
        }
        *phase = "execution of pinned data checks";
        let mut run = self
            .bridge
            .data_tests(&manifest, revision, snapshot, runs, request)?;
        *phase = "acceptance of check results";
        let acceptance = data_test_runner::accept(&manifest, &mut run)?;
        *phase = "final verification of release and slice";
        if self.bridge.release(cut.model, cut.build, None)? != *request
            || self.bridge.inspect(request, runs)? != *snapshot
        {
            return Err("stale: verification slice changed during the checks".into());
        }
        Ok(Some(Evidence {
            baseline: FullVerification { manifest, run },
            registries,
            acceptance,
        }))
    }

    /// The caller can advance only to the exact CAS revision written here.
    /// This also applies to a negative result, so the queue can persist a
    /// rejection without re-running checks on a candidate it did not read.
    pub(super) fn measure_cut(
        &self,
        revision: &mut u64,
        mut record: Record,
        cut: Cut<'_, B::Model>,
    ) -> Result<Checked> {
        if record.operation.is_some() {
            return Err("stale: unsettled Snowflake refresh".into());
        }
        let writer = record.writer(cut.generation)?;
        let runs = api::layout(&self.config, writer)?.runs_schema.as_deref();
        let mut phase = "initial verification of release and slice";
        let (evidence, outcome, issues) = match self.evidence(&cut, *revision, runs, &mut phase) {
            Ok(Some(evidence)) => {
                let outcome = CheckOutcome::from_report(&evidence.acceptance);
                let issues =
                    scheduler::check_issues(&evidence.baseline.manifest, &evidence.acceptance);
                (Some(evidence), outcome, issues)
            }
            Ok(None) => (
                None,
                CheckOutcome::NoEvidence,
                vec!["dependent input versions differ".into()],
            ),
            // Never retain driver text, credentials, rows or SQL.
            Err(error) => {
                let category = if error.starts_with("stale:") {
                    "stale"
                } else {
                    "failed"
                };
                (
                    None,
                    CheckOutcome::Error,
                    vec![format!("{phase}: {category}")],
                )
            }
        };
        let report = CheckReport {
            build_id: cut.build.build_id.clone(),
            slice_id: fingerprint(cut.snapshot),
            outcome,
            run_id: evidence
                .as_ref()
                .map(|result| result.acceptance.run_id.clone()),
        };
        let finished_at = scheduler::now()?;
        let body = serde_json::to_string(&Observation {
            issues: &issues,
            revision: *revision,
            candidate: cut.candidate,
            build: cut.build,
            generation: cut.generation,
            snapshot: cut.snapshot,
            finished_at,
            report: &report,
            evidence,
        })
        .map_err(|_| "server: cannot serialize the verified measurement")?;
        let checked = Checked {
            report,
            generation: cut.generation.into(),
            finished_at,
            // The acceptance ID identifies identical answers, while every
            // measurement, including a failed one, needs a unique archive row.
            archive: uuid::Uuid::new_v4().simple().to_string(),
            digest: fingerprint(&body),
        };
        if cut.candidate {
            record.candidate_check = Some(checked.clone());
        } else {
            record.checks = Some(checked.clone());
        }
        if !self.commit(*revision, &record, Change::Check(&checked.archive, &body))? {
            return Err("stale: verification lost its writer revision".into());
        }
        *revision = revision
            .checked_add(1)
            .ok_or("server: verification revision overflow")?;
        Ok(checked)
    }
}

impl<B: api::Store> Server<B> {
    /// Only --status reads failure details. Do not copy the archive into
    /// the controller journal or a loader/HTTP response.
    pub(super) fn check_issues(&self, checked: &Checked) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Details {
            #[serde(default)]
            issues: Vec<String>,
        }
        let body = self
            .bridge
            .check_record(&checked.archive)?
            .filter(|s| fingerprint(s) == checked.digest)
            .ok_or("server: missing or changed private verification archive")?;
        serde_json::from_str::<Details>(&body)
            .map(|details| details.issues)
            .map_err(|_| "server: invalid verification details".into())
    }

    pub(super) fn confirm_check(&self, record: &Record, opened: &Opened) -> Result<()> {
        let current = if record.active.as_ref() == Some(opened) {
            &record.opening
        } else {
            &record.candidate_check
        };
        let checked = current
            .as_ref()
            .ok_or("server: candidate was never measured")?;
        let archive = self
            .bridge
            .check_record(&checked.archive)?
            .ok_or("server: verification archive disappeared")?;
        if !checked.report.outcome.permits_release()
            || checked.report.run_id.as_ref() != Some(&opened.run_id)
            || checked.report.slice_id != opened.slice_id
            || checked.report.build_id != opened.build.build_id
            || checked.generation != opened.generation
            || checked.digest != fingerprint(&archive)
        {
            return Err("server: candidate verification differs from the stored evidence".into());
        }
        Ok(())
    }
}

impl Checked {
    pub(super) fn accepted(&self) -> Result<String> {
        if self.report.outcome == CheckOutcome::NoEvidence && self.report.run_id.is_none() {
            return Err("stale: verified inputs no longer match all dependent heads".into());
        }
        if !self.report.outcome.permits_release() {
            return Err(format!(
                "server: data checks refused release ({:?})",
                self.report.outcome
            ));
        }
        self.report
            .run_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| "server: missing verification run".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_passed_matching_run_can_open_a_release() {
        let mut check = Checked {
            report: CheckReport {
                build_id: "a".into(),
                slice_id: "b".into(),
                outcome: CheckOutcome::Passed,
                run_id: Some("receipt".into()),
            },
            generation: "c".into(),
            archive: "d".into(),
            digest: "e".into(),
            finished_at: 99,
        };
        assert_eq!(check.accepted().unwrap(), "receipt");
        for outcome in [
            CheckOutcome::Violation,
            CheckOutcome::NoEvidence,
            CheckOutcome::Error,
        ] {
            check.report.outcome = outcome;
            assert!(check
                .accepted()
                .unwrap_err()
                .contains(&format!("{outcome:?}")));
        }
        check.report.outcome = CheckOutcome::Passed;
        check.report.run_id = None;
        assert!(check.accepted().is_err());
    }
}

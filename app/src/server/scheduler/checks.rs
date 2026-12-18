//! Every measurement starts a complete, replayable baseline. A verification
//! interval is unsafe without an independently retained previous input cut.
use super::{now, release, Build, Config, ModelBuilder, Result, Runner};
use crate::{
    data_test_runner,
    saved::{SavedReply, SavedRequest},
};
use rusqlite::{params, Connection, OpenFlags, Transaction};
use serde::{Deserialize, Serialize};
use std::path::Path;
use typeql_core::statistics::{
    verification::FullVerification, AcceptanceReport, CheckResult, HistoryInput, Rejection,
};
use typeql_protocol::refresh::{fingerprint, ReleaseSnapshot};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Passed,
    Violation,
    NoEvidence,
    Error,
}

impl CheckOutcome {
    pub fn permits_release(self) -> bool {
        self == Self::Passed
    }

    pub(crate) fn from_report(report: &AcceptanceReport) -> Self {
        if report.rejection.is_some()
            || report
                .jobs
                .values()
                .any(|r| !matches!(r, Rejection::NoEvidence { .. }))
            || report
                .checks
                .values()
                .any(|r| matches!(r, CheckResult::Error { .. }))
        {
            Self::Error
        } else if report
            .checks
            .values()
            .any(|r| matches!(r, CheckResult::Fail { .. }))
        {
            Self::Violation
        } else if !report.jobs.is_empty()
            || report
                .checks
                .values()
                .any(|r| !matches!(r, CheckResult::Pass { violations: 0 }))
        {
            Self::NoEvidence
        } else {
            Self::Passed
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CheckReport {
    pub build_id: String,
    pub slice_id: String,
    pub outcome: CheckOutcome,
    pub run_id: Option<String>,
}

fn init(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS tq_server_checks(
             id INTEGER PRIMARY KEY,
             build_id TEXT NOT NULL, generation TEXT NOT NULL, slice_id TEXT NOT NULL,
             candidate INTEGER NOT NULL, finished_at INTEGER NOT NULL,
             report TEXT NOT NULL, baseline TEXT, acceptance TEXT, registries TEXT);
         CREATE INDEX IF NOT EXISTS tq_server_checks_latest
             ON tq_server_checks(build_id, generation, candidate, id);",
    )
    .map_err(|e| e.to_string())
}

/// Operator-facing diagnoses use compiler-owned subjects. SQL and adapter
/// errors remain private, even when a check has failed.
pub(crate) fn check_issues(
    manifest: &typeql_core::statistics::StatisticsManifest,
    report: &AcceptanceReport,
) -> Vec<String> {
    let mut issues = Vec::new();
    for check in &manifest.checks {
        let reason = match report.checks.get(&check.id) {
            Some(CheckResult::Pass { .. }) => continue,
            Some(CheckResult::Fail { violations }) => format!("{violations} violations"),
            Some(CheckResult::NoEvidence { .. }) => match &check.evidence {
                typeql_core::statistics::Evidence::NoEvidence { reason } => reason.clone(),
                _ => "no independent evidence for this slice".into(),
            },
            Some(CheckResult::Error { .. }) => "check execution failed".into(),
            None => "no accepted result".into(),
        };
        issues.push(format!(
            "{:?} {} {} — {reason}",
            check.kind, check.id, check.guarantee
        ));
    }
    issues
}

struct Measurement {
    baseline: FullVerification,
    acceptance: AcceptanceReport,
    registries: Vec<HistoryInput>,
}

fn save(
    tx: &Transaction<'_>,
    build_id: &str,
    db: &Path,
    slice_id: String,
    candidate: bool,
    measurement: Option<Measurement>,
) -> Result<CheckReport> {
    let report = CheckReport {
        build_id: build_id.into(),
        slice_id,
        outcome: measurement.as_ref().map_or(CheckOutcome::Error, |m| {
            CheckOutcome::from_report(&m.acceptance)
        }),
        run_id: measurement.as_ref().map(|m| m.acceptance.run_id.clone()),
    };
    let m = measurement.as_ref();
    tx.execute(
        "INSERT INTO tq_server_checks
         (build_id,generation,slice_id,candidate,finished_at,report,baseline,acceptance,registries)
         VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            report.build_id,
            db.to_str().ok_or("invalid generation path")?,
            report.slice_id,
            candidate,
            now()?,
            encode(&report)?,
            m.map(|m| encode(&m.baseline)).transpose()?,
            m.map(|m| encode(&m.acceptance)).transpose()?,
            m.map(|m| encode(&m.registries)).transpose()?
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(report)
}

fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

fn history_inputs(db: &Path, snapshot: &ReleaseSnapshot) -> Result<Vec<HistoryInput>> {
    crate::server::refresh_sqlite::Settings::server(db, &snapshot.scope)?.history_inputs(snapshot)
}

fn pin(file: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|_| "cannot open verification input")?;
    db.execute_batch("PRAGMA trusted_schema = OFF; BEGIN IMMEDIATE;")
        .map_err(|_| "cannot pin verification input")?;
    Ok(db)
}

fn measure(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    snapshot: &ReleaseSnapshot,
    db: &Path,
    slice: &str,
) -> Result<Measurement> {
    let program = config
        .data_tests
        .as_deref()
        .ok_or("data-tests adapter is not configured")?;
    let request = release(config, model, build, Some(snapshot.clone()))?;
    let runner = Runner::new(config, Some(db))?;
    if runner.inspect_release(&request)? != *snapshot {
        return Err("data-tests: generation changed before execution".into());
    }
    // A read-only adapter can observe all pinned files, while no publisher
    // can append batches or mutate drafts during registry and SQL checks.
    let raw = std::env::var_os("TYPEQL_REFRESH_RAW");
    let _guard = raw.as_deref().map(|p| pin(Path::new(p))).transpose()?;
    let registries = history_inputs(db, snapshot)?;
    let query = SavedRequest::StatisticsManifest {
        scope: config.scope.clone(),
        slice: Some(slice.to_owned()),
        registries: registries.clone(),
    };
    let SavedReply::StatisticsManifest(manifest) = model.execute_saved(query, || false)? else {
        return Err("unexpected data-tests manifest reply".into());
    };
    if manifest.scope != config.scope
        || manifest.slice.as_deref() != Some(slice)
        || release(config, model, build, None)? != request
    {
        return Err("data-tests: saved build or scope changed".into());
    }
    let mut run = data_test_runner::exchange_at(config, db, &manifest, program)?;
    let acceptance = data_test_runner::accept(&manifest, &mut run)?;
    if release(config, model, build, None)? != request
        || runner.inspect_release(&request)? != *snapshot
    {
        return Err("data-tests: saved build or slice changed".into());
    }
    Ok(Measurement {
        baseline: FullVerification {
            manifest: *manifest,
            run,
        },
        acceptance,
        registries,
    })
}

/// An accepted answer is only evidence for its original build and snapshot.
/// Save the refusal too, in a short journal transaction outside the adapter.
pub struct PreparedVerification {
    build_id: String,
    db: std::path::PathBuf,
    slice_id: String,
    measurement: Option<Measurement>,
}

impl PreparedVerification {
    pub(crate) fn issues(&self) -> Vec<String> {
        self.measurement.as_ref().map_or_else(
            || vec!["verification did not produce an accepted measurement".into()],
            |m| check_issues(&m.baseline.manifest, &m.acceptance),
        )
    }

    pub fn save(self, tx: &Transaction<'_>) -> Result<CheckReport> {
        init(tx)?;
        self.record(tx, true)
    }

    fn record(self, tx: &Transaction<'_>, candidate: bool) -> Result<CheckReport> {
        save(
            tx,
            &self.build_id,
            &self.db,
            self.slice_id,
            candidate,
            self.measurement,
        )
    }
}

/// Caller pins the checked generation while its read-only jobs execute.
pub fn prepare_verification(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    snapshot: &ReleaseSnapshot,
    db: &Path,
) -> Result<PreparedVerification> {
    let slice_id = fingerprint(snapshot);
    let result = measure(config, model, build, snapshot, db, &slice_id);
    // Neither raw adapter replies nor errors containing SQL, rows or
    // connection details may reach the operator journal.
    Ok(PreparedVerification {
        build_id: build.build_id.clone(),
        db: db.to_owned(),
        slice_id,
        measurement: result.ok(),
    })
}

pub(super) fn scheduled(
    journal: &super::Journal,
    config: &Config,
    model: &ModelBuilder,
    selection: &super::Selection,
    runner: &Runner,
    active: &dyn super::ActiveRelease,
) -> Result<Option<CheckReport>> {
    let super::Selection { build, db, .. } = selection;
    let Some(interval) = config.data_tests_every else {
        return Ok(None);
    };
    let due = |tx: &Transaction<'_>| -> Result<bool> {
        if super::current(tx, config, active)?.as_ref() != Some(selection) {
            return Err("stale: release changed during verification".into());
        }
        init(tx)?;
        let previous: Option<u64> = tx
            .query_row(
                "SELECT max(finished_at) FROM tq_server_checks
             WHERE build_id=? AND generation=? AND candidate=0",
                params![
                    build.build_id,
                    db.to_str().ok_or("invalid generation path")?
                ],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        match previous {
            Some(last) => Ok(now()?
                >= last
                    .checked_add(interval)
                    .ok_or("data-tests deadline overflow")?),
            None => Ok(true),
        }
    };
    if !journal.transaction(due)? {
        return Ok(None);
    }
    let prepared = {
        let _guard = pin(db)?;
        let request = release(config, model, build, None)?;
        let snapshot = runner.inspect_release(&request)?;
        prepare_verification(config, model, build, &snapshot, db)?
    };
    // Two instances can race to read. A concurrent committed check or a
    // pointer switch prevents this attempt from advancing the schedule.
    journal.transaction(|tx| {
        if !due(tx)? {
            return Ok(None);
        }
        prepared.record(tx, false).map(Some)
    })
}
#[cfg(test)]
pub(in crate::server) mod tests {
    use super::*;
    use typeql_core::{
        datum::Datum,
        statistics::{
            AccessScope, Check, CheckKind, CompletedRun, Counter, CounterSource, Evidence, Job,
            JobResult, Outcome, StatisticsManifest, Unit, FORMAT_VERSION,
        },
    };

    pub(in crate::server) fn packet(outcome: Outcome) -> FullVerification {
        let job = Job {
            id: "keys".into(),
            sql: "SELECT COUNT(*) AS duplicates FROM duplicates".into(),
            columns: vec![Counter {
                column: "duplicates".into(),
                source: CounterSource::Violations {
                    checks: vec!["key".into()],
                },
            }],
            parameters: vec![],
            inputs: [("dwh.USERS".into(), "fixture".into())].into(),
        };
        let manifest = StatisticsManifest {
            version: FORMAT_VERSION,
            compiler: typeql_core::ENGINE_HASH.into(),
            model: "fixture".into(),
            dialect: "sqlite".into(),
            scope: AccessScope {
                connection: "sqlite".into(),
                role: "writer".into(),
                policy: "all".into(),
            },
            slice: Some("slice".into()),
            checks: vec![Check {
                id: "key".into(),
                kind: CheckKind::RowKey,
                declarations: vec![],
                guarantee: "unique ID".into(),
                prerequisites: vec![],
                unit: Unit::Keys,
                evidence: Evidence::Sql {
                    sql: "SELECT ID FROM dwh.USERS GROUP BY ID HAVING COUNT(*) > 1".into(),
                    parameters: vec![],
                },
            }],
            jobs: vec![job.clone()],
            subsets: vec![],
            coverage: vec![],
        };
        let run = CompletedRun {
            version: manifest.version,
            compiler: manifest.compiler.clone(),
            model: manifest.model.clone(),
            dialect: manifest.dialect.clone(),
            scope: manifest.scope.clone(),
            slice: manifest.slice.clone(),
            observed_at: now().unwrap(),
            sources: Default::default(),
            results: vec![JobResult {
                job: job.id.clone(),
                fingerprint: job.fingerprint(),
                slice: manifest.slice.clone(),
                outcome,
            }],
        };
        FullVerification { manifest, run }
    }

    fn summary(violations: u64) -> Outcome {
        Outcome::Summary {
            columns: vec!["duplicates".into()],
            rows: vec![vec![Datum::Unsigned(violations)]],
        }
    }

    #[test]
    fn archived_baselines_bind_all_outcomes_to_the_run_and_slice() {
        let mut connection = Connection::open_in_memory().unwrap();
        let db = Path::new("generation");
        let tx = connection.transaction().unwrap();
        init(&tx).unwrap();
        for (outcome, expected) in [
            (summary(0), CheckOutcome::Passed),
            (summary(1), CheckOutcome::Violation),
            (
                Outcome::NoEvidence {
                    reason: "private evidence".into(),
                },
                CheckOutcome::NoEvidence,
            ),
            (
                Outcome::Error {
                    reason: "private driver error".into(),
                },
                CheckOutcome::Error,
            ),
        ] {
            let mut baseline = packet(outcome);
            let acceptance =
                data_test_runner::accept(&baseline.manifest, &mut baseline.run).unwrap();
            let saved = save(
                &tx,
                "build",
                db,
                "slice".into(),
                true,
                Some(Measurement {
                    baseline,
                    acceptance,
                    registries: vec![],
                }),
            )
            .unwrap();
            assert_eq!(saved.outcome, expected);
            assert_eq!(
                saved.outcome.permits_release(),
                expected == CheckOutcome::Passed
            );
            let json: String = tx
                .query_row(
                    "SELECT baseline FROM tq_server_checks WHERE candidate=1 AND build_id='build'
                   AND slice_id='slice' ORDER BY id DESC LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(!json.contains("private"));
            let mut replay: FullVerification = serde_json::from_str(&json).unwrap();
            assert_eq!(saved.run_id, Some(replay.run.id()));
            assert_eq!(
                CheckOutcome::from_report(
                    &data_test_runner::accept(&replay.manifest, &mut replay.run).unwrap()
                ),
                expected
            );
        }
        let failed = save(&tx, "build", db, "next".into(), false, None).unwrap();
        assert_eq!(failed.outcome, CheckOutcome::Error);
        assert!(failed.run_id.is_none());
        let (total, completed): (usize, usize) = tx
            .query_row(
                "SELECT count(*), count(baseline) FROM tq_server_checks",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((total, completed), (5, 4));
    }

    #[test]
    fn another_cut_or_incomplete_execution_never_produces_a_verdict() {
        let FullVerification { manifest, mut run } = packet(summary(0));
        run.slice = Some("later".into());
        assert!(data_test_runner::accept(&manifest, &mut run).is_err());
        run.slice = manifest.slice.clone();
        run.results.clear();
        assert!(data_test_runner::accept(&manifest, &mut run).is_err());
    }
}

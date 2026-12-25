//! Exercise the actual first-open controller against a deterministic bridge.
//! Every database commit in this fixture drops the response.
use super::super::{
    scheduler::{self, Task, Writer},
    Bridge,
};
use super::*;
use crate::connectors::snowflake::reread::Slot;
use typeql_core::{
    datum::Datum,
    statistics::{CompletedRun, HistoryInput, Outcome, StatisticsManifest},
};
use typeql_protocol::refresh::{AppliedInput, ReleaseRequest};

#[derive(Clone)]
pub(super) struct Model {
    build: Build,
    plan: RefreshPlan,
    manifest: ReadManifest,
}

impl Memory {
    pub(super) fn inspect_snapshot(&self, request: ReleaseRequest) -> Result<AdapterResponse> {
        let mut db = self.0.lock().unwrap();
        let receipt = db.archive.as_ref().ok_or("missing receipt")?.1.clone();
        db.inspections += 1;
        let pin = if db.move_on == Some(db.inspections) {
            "changed ordinary source"
        } else {
            "original"
        };
        Ok(AdapterResponse::Release(ReleaseSnapshot {
            version: VERSION,
            request_id: fingerprint(&request),
            scope: request.scope,
            pin: pin.into(),
            publications: vec![AppliedInput {
                publication: receipt.publication.clone(),
                definition: receipt.definition.clone(),
                positions: vec![],
                read_equations: vec![],
                order_independent: false,
            }],
            heads: vec![receipt],
        }))
    }
}

impl Bridge for Memory {
    type Model = Model;
    fn proposal(&self, model: &Model, target: &str) -> Result<RefreshPlan> {
        let mut plan = model.plan.clone();
        assert_eq!(target, plan.definition.target);
        plan.request.discovery = None;
        plan.seal();
        Ok(plan)
    }
    fn main(&self) -> Result<Build> {
        if self.0.lock().unwrap().first_pr {
            return Err("no attested main".into());
        }
        self.initial_build()
    }
    fn initial_build(&self) -> Result<Build> {
        Ok(self.0.lock().unwrap().model.as_ref().unwrap().build.clone())
    }
    fn model(&self, build: &Build) -> Result<Model> {
        let model = self.0.lock().unwrap().model.clone().unwrap();
        assert_eq!(&model.build, build);
        Ok(model)
    }
    fn release(
        &self,
        model: &Model,
        build: &Build,
        snapshot: Option<ReleaseSnapshot>,
    ) -> Result<ReleaseRequest> {
        let plan = &model.plan;
        let request = ReleaseRequest {
            version: VERSION,
            dialect: plan.request.dialect.clone(),
            compiler: plan.compiler.clone(),
            build: build.build_id.clone(),
            scope: plan.request.scope.clone().unwrap(),
            targets: [(
                plan.definition.target.clone(),
                plan.definition.address.clone(),
            )]
            .into(),
            ordinary: Default::default(),
        };
        if let Some(snapshot) = snapshot {
            request.accept(&snapshot)?;
        }
        Ok(request)
    }
    fn refresh(
        &self,
        model: &Model,
        _: &Build,
        _: &ReleaseRequest,
        writer: &dyn Writer,
        candidate: bool,
        _: Option<&str>,
    ) -> Result<Vec<Task>> {
        assert!(!writer.bootstrap());
        if self.0.lock().unwrap().archive.is_none() {
            assert!(candidate);
            assert_eq!(writer.write(&model.plan)?, receipt(&model.plan));
        }
        let head = receipt(&model.plan);
        Ok(vec![Task {
            target: head.definition.target,
            plan_id: Some(head.plan_id),
            completed_at: Some(head.completed_at),
            deadline: None,
            overdue_seconds: None,
            error: None,
        }])
    }
    fn manifest(
        &self,
        model: &Model,
        _: &Build,
        release: &str,
        _: &ReleaseRequest,
    ) -> Result<ReadManifest> {
        assert_eq!(model.manifest.release, release);
        Ok(model.manifest.clone())
    }
    fn inputs(&self, build: &Build, release: Option<&str>) -> Result<Vec<Input>> {
        let db = self.0.lock().unwrap();
        let mut inputs = Vec::new();
        for input in db.status.as_ref().unwrap().inputs.values() {
            inputs.push(Input {
                contract: release.unwrap_or(&build.build_id).to_owned(),
                bootstrap: release.is_none(),
                ..input.clone()
            });
        }
        Ok(inputs)
    }
    fn reread(&self, old: Slot<'_>, new: Slot<'_>, last: u64) -> Result<Vec<Difference>> {
        assert!(new.definition.rereads(old.definition));
        let mut db = self.0.lock().unwrap();
        let runs = |slot: Slot<'_>| slot.runs.map(str::to_owned);
        db.compared.push((runs(old), runs(new), last));
        Ok(db.differences.clone())
    }
    fn history_inputs(
        &self,
        snapshot: &ReleaseSnapshot,
        revision: u64,
        runs: Option<&str>,
        request: &ReleaseRequest,
    ) -> Result<Option<Vec<HistoryInput>>> {
        request.accept(snapshot)?;
        assert_eq!(runs, Some("ARCHIVE"));
        let db = self.0.lock().unwrap();
        assert_eq!(db.revision, revision);
        Ok((!db.lagging).then(Vec::new))
    }
    fn statistics(
        &self,
        model: &Model,
        slice: &str,
        registries: Vec<HistoryInput>,
    ) -> Result<StatisticsManifest> {
        assert!(registries.is_empty());
        let mut manifest = measurement(0).manifest;
        manifest.scope = model.plan.request.scope.clone().unwrap();
        manifest.dialect = "snowflake".into();
        manifest.slice = Some(slice.to_string());
        Ok(manifest)
    }
    fn data_tests(
        &self,
        manifest: &StatisticsManifest,
        revision: u64,
        snapshot: &ReleaseSnapshot,
        runs: Option<&str>,
        request: &ReleaseRequest,
    ) -> Result<CompletedRun> {
        self.history_inputs(snapshot, revision, runs, request)?;
        assert_eq!(manifest.slice, Some(fingerprint(snapshot)));
        assert!(!self.0.lock().unwrap().lagging);
        let violations = self.0.lock().unwrap().violations;
        let mut run = measurement(violations).run;
        run.scope = manifest.scope.clone();
        run.dialect = manifest.dialect.clone();
        run.slice = manifest.slice.clone();
        run.results[0].slice = run.slice.clone();
        Ok(run)
    }
}

fn measurement(violations: u64) -> typeql_core::statistics::verification::FullVerification {
    scheduler::packet(Outcome::Summary {
        columns: vec!["duplicates".into()],
        rows: vec![vec![Datum::Unsigned(violations)]],
    })
}

fn prepared() -> Fixture {
    let f = Fixture::new();
    let service = f.server();
    let (revision, mut record) = service.initialized().unwrap();
    // This synthetic model has just a derived target.
    record.inputs.clear();
    assert!(service.commit(revision, &record, Change::Inputs).unwrap());
    f.write_owner(f.owner());
    f.db.change(|db| {
        db.model = Some(Model {
            build: f.build.clone(),
            plan: f.plan(),
            manifest: f.manifest(),
        })
    });
    f
}

#[test]
fn idle_tick_reads_one_cut_and_readiness_does_not_wait_for_a_refresh() {
    let mut f = prepared();
    f.config.data_tests_every = Some(86400);
    let service = f.server();
    let opened = service.open_first().unwrap();
    let (_, mut record) = service.initialized().unwrap();
    let observed = record.schedule().unwrap();
    let head = &opened.snapshot.heads[0];
    assert_eq!(observed["tasks"][0]["plan_id"], head.plan_id);
    assert_eq!(observed["tasks"][0]["completed_at"], head.completed_at);
    let before = f.db.0.lock().unwrap().revision;
    f.db.change(|db| db.status_reads = 0);
    let mut tasks = service.tick(None).unwrap();
    assert_eq!(tasks.len(), 1);
    tasks[0].plan_id = Some("superseded".into());
    record.opening_tasks(&opened, &tasks).unwrap();
    assert_eq!(record.schedule().unwrap()["tasks"], json!([]));
    f.db.change(|db| {
        assert_eq!(db.status_reads, 1);
        assert_eq!(db.revision, before);
    });

    // The real scheduler holds its control mutex throughout a refresh.
    let _busy = service.lock().unwrap();
    let _fence = service
        .dispatch(
            &opened.build,
            &opened.generation,
            Some(&opened.manifest.release),
            &f.plan(),
        )
        .unwrap();
    f.db.change(|db| {
        db.status_reads = 0;
    });
    let ready = service.probe().unwrap();
    assert_eq!(ready["status"], "ready");
    assert_eq!(ready["revision"], before + 1);
    f.db.change(|db| {
        assert_eq!(db.status_reads, 1);
        assert!(db.status.as_ref().unwrap().fence.is_some());
        db.recovery_offline = true;
    });
    drop(_busy);
    assert!(service.pass(None).is_err());
    assert_eq!(service.probe().unwrap()["status"], "ready");
    f.db.change(|db| {
        assert!(db.status.as_ref().unwrap().fence.is_some());
        db.reader = None;
    });
    assert!(service.probe().is_err());
}

#[test]
fn ingest_status_overlays_the_archive_after_restart_without_changing_the_opening_record() {
    let f = prepared();
    let opened = f.server().open_first().unwrap();
    let original = &opened.snapshot.heads[0];
    let mut next = original.clone();
    next.plan_id = "2".repeat(64);
    next.completed_at += 23;
    next.publication.version = 2;
    let expected = || {
        [(
            original.definition.target.clone(),
            original.definition.clone(),
        )]
        .into()
    };
    for _ in 0..2 {
        let (_, mut record) = f.server().initialized().unwrap();
        assert_eq!(
            record.schedule().unwrap()["tasks"][0]["plan_id"],
            original.plan_id
        );
        record
            .observe_ingest(expected(), vec![next.clone()])
            .unwrap();
        let task = &record.schedule().unwrap()["tasks"][0];
        assert_eq!(task["plan_id"], next.plan_id);
        assert_eq!(task["completed_at"], next.completed_at);
        assert!(task["deadline"].is_null());
        assert!(record.observe_ingest(expected(), vec![]).is_err());
        assert!(record
            .observe_ingest(expected(), vec![next.clone(), next.clone()])
            .is_err());
    }
}

#[test]
fn first_open_survives_lost_replies_and_checks_private_evidence_on_restart() {
    let f = prepared();
    let opened = f.server().open_first().unwrap();
    let again = f.server().open_first().unwrap();
    assert_eq!(opened, again);
    f.server().start().unwrap();
    f.db.change(|db| {
        assert_eq!((db.grants, db.writes, db.evidence.len()), (1, 1, 1));
        assert_eq!(db.reader.as_ref(), Some(&opened.manifest));
        let body: Value = serde_json::from_str(db.evidence.values().next().unwrap()).unwrap();
        assert_eq!(body["evidence"]["acceptance"]["run_id"], opened.run_id);
        assert!(body["evidence"]["baseline"].is_object());
        assert_eq!(body["evidence"]["registries"], json!([]));
        db.evidence.clear();
    });
    assert!(f.server().start().is_err());
    assert!(f.server().open_first().is_err());
}

#[test]
fn empty_install_pins_the_approved_candidate_without_a_main_file() {
    let f = prepared();
    let service = f.server();
    let (rev, mut record) = service.initialized().unwrap();
    record.pinned = None;
    assert!(service.commit(rev, &record, Change::Inputs).unwrap());
    f.db.change(|db| db.first_pr = true);
    service.start().unwrap();
    assert_eq!(
        service.initialized().unwrap().1.pinned.as_ref(),
        Some(&f.build)
    );
    assert!(service.open_first().is_err());
    f.db.change(|db| assert!(db.reader.is_none()));
    let opened = service
        .open_checked(Some(&f.build), |tested| {
            f.db.change(|db| db.first_pr = false);
            Ok(tested.build.clone())
        })
        .unwrap();
    assert_eq!(opened.build, f.build);
}

#[test]
fn first_pr_only_confirms_a_verified_cut_and_allows_only_a_commit_change() {
    let f = prepared();
    f.db.change(|db| db.violations = 1);
    assert!(f
        .server()
        .open_checked(Some(&f.build), |_| panic!("bad cut"))
        .is_err());
    let f = prepared();
    assert!(f
        .server()
        .open_checked(Some(&f.build), |_| {
            let mut wrong = f.build.clone();
            wrong.tree = "unrelated".into();
            Ok(wrong)
        })
        .is_err());
    f.db.change(|db| assert!(db.reader.is_none()));
    let f = prepared();
    let service = f.server();
    let opened = service
        .open_checked(Some(&f.build), |tested| {
            let mut actual = tested.build.clone();
            actual.commit = "merged".into();
            f.db.change(|db| {
                assert!(db.reader.is_none());
                assert!(!db.evidence.is_empty());
                let model = db.model.as_mut().unwrap();
                model.build = actual.clone();
                model.manifest.commit = actual.commit.clone();
            });
            Ok(actual)
        })
        .unwrap();
    assert_eq!(opened.build.commit, "merged");
    assert_eq!(opened.manifest.commit, "merged");
    assert_eq!(
        service
            .open_checked(Some(&f.build), |_| panic!("second merge"))
            .unwrap(),
        opened
    );
    service.start().unwrap();
}

#[test]
fn a_lagging_head_archives_no_evidence_and_retries_without_another_write() {
    let f = prepared();
    f.db.change(|db| db.lagging = true);
    let error = f.server().open_first().unwrap_err();
    assert!(error.starts_with("stale:"), "{error}");
    let (_, record) = f.server().initialized().unwrap();
    let outcome = record.candidate_check.unwrap().report;
    assert_eq!(outcome.outcome, scheduler::CheckOutcome::NoEvidence);
    assert!(outcome.run_id.is_none());
    f.db.change(|db| {
        assert!(db.reader.is_none());
        db.lagging = false;
    });
    f.server().open_first().unwrap();
    f.db.change(|db| assert_eq!((db.writes, db.evidence.len()), (1, 2)));
}

#[test]
fn changed_cut_or_failed_checks_never_open_the_reader() {
    // First pin, before and after the long data tests, and immediately
    // before activation. A changed ordinary input alone invalidates the cut.
    for move_on in [Some(2), Some(3), Some(4), None] {
        let f = prepared();
        f.db.change(|db| {
            db.move_on = move_on;
            db.violations = u64::from(move_on.is_none());
        });
        assert!(f.server().open_first().is_err());
        let status = f.server().status().unwrap();
        if move_on != Some(4) {
            assert!(!status["candidate_checks"]["issues"]
                .as_array()
                .unwrap()
                .is_empty());
        }
        assert!(status["candidate_checks"].get("evidence").is_none());
        f.db.change(|db| {
            assert_eq!((db.writes, db.evidence.len()), (1, 1));
            assert!(db.reader.is_none());
            assert!(db.status.as_ref().unwrap().current.is_none());
        });
    }
}

#[test]
fn opting_in_keeps_the_open_release_and_rejects_a_sync_only_replica() {
    let mut f = prepared();
    let old = f.server();
    old.open_first().unwrap();
    let (_, original) = old.initialized().unwrap();
    assert!(!original.publish_queue);
    f.config.snowflake_queue = true;
    let enabled = f.server();
    enabled.start().unwrap();
    let (_, upgraded) = enabled.initialized().unwrap();
    assert!(upgraded.publish_queue);
    assert_eq!(upgraded.active, original.active);
    assert!(old.start().is_err());
    enabled.start().unwrap();
}

/// The open slot goes on accepting deliveries after its release, so the
/// comparison covers its archive head and not the released position.
#[test]
fn changed_readings_are_compared_up_to_the_last_accepted_delivery() {
    use crate::server::{
        deploy::snowflake::tests::{opened, spec},
        snowflake::authority,
    };
    let mut f = Fixture::new();
    let mut second = f.layout().clone();
    second.writer = "DATA_2".into();
    second.reader = "READ_2".into();
    second.runs_schema = Some("ARCHIVE_2".into());
    f.config.snowflake.as_mut().unwrap().push(second.clone());
    let service = f.server();
    let (_, mut record) = service.initialized().unwrap();
    let next = "d".repeat(32);
    record.used.push(authority::slot(&second, &next));
    let release = |layout: &Layout, id: &str, change: bool, sdk: &str, batch| {
        let mut spec = spec(&f.build, id, layout.clone());
        spec.manifest.sdk = sdk.into();
        if change {
            let input = spec.definitions.get_mut("dwh.Input").unwrap();
            input.history.as_mut().unwrap().decoding = "another order".into();
        }
        opened(&f.build, &spec, id, batch)
    };
    record.active = Some(release(f.layout(), &f.generation, false, "sdk", 1));
    let mut head = release(f.layout(), &f.generation, false, "sdk", 5).snapshot.heads;
    head.retain(|h| h.definition.input.is_some());
    f.db.change(|db| db.accepted = head.clone());
    let keep = |change, sdk, batch| {
        let new = release(&second, &next, change, sdk, batch);
        service.keep_accepted(&record, &next, &new.manifest, &new.snapshot)
    };
    let compared = || f.db.0.lock().unwrap().compared.len();
    // A new SDK on a shared generation has a new release but no new slot.
    let shared = release(f.layout(), &"e".repeat(32), false, "next", 5);
    service.keep_accepted(&record, &f.generation, &shared.manifest, &shared.snapshot).unwrap();

    keep(false, "sdk", 5).unwrap();
    assert_eq!(compared(), 0);
    // Another compiler may decode the same definition in another way.
    keep(false, "next", 5).unwrap();
    keep(true, "sdk", 6).unwrap();
    f.db.change(|db| {
        let pair = (Some("ARCHIVE".to_owned()), Some("ARCHIVE_2".to_owned()), 5);
        assert_eq!(db.compared, [pair.clone(), pair]);
    });
    assert!(keep(true, "sdk", 4).unwrap_err().starts_with("stale:"));
    assert_eq!(compared(), 2);

    f.db.change(|db| {
        db.differences = vec![Difference { kind: "another branch".into(), states: 3, batch: 2 }]
    });
    let error = keep(true, "sdk", 5).unwrap_err();
    for witness in ["dwh.Input", "another meaning", "another branch (3 from batch 2)"] {
        assert!(error.contains(witness), "{error}");
    }
    assert!(!error.contains("stale:"));
    // An unknown head of the open slot proves nothing.
    f.db.change(|db| db.accepted.push(db.accepted[0].clone()));
    assert!(keep(true, "sdk", 5).is_err());
}

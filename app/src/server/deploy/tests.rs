//! Local consumer fixture. Every step reopens the durable server journal.
//! Changes in the repository survive a rollback of the pointer transaction.
use super::*;
use rusqlite::params;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stop {
    None,
    BeforeMerge,
    AfterMerge,
    BeforePointer,
    AfterPointer,
    Status,
    WrongTree,
    NewBatch,
    ChangedAtMerge,
    RefreshInProgress,
    InputAdvanced,
    MissingGeneration,
}

struct Fixture {
    dir: PathBuf,
    config: Config,
    main: RefCell<Build>,
    pulls: RefCell<BTreeMap<u64, Proposal>>,
    merged: RefCell<Vec<Proposal>>,
    events: RefCell<BTreeMap<i64, Report>>,
    stop: Cell<Stop>,
    fail_tests: Cell<bool>,
    fail_checks: Cell<bool>,
    // Revisions of one fact. None is a Deleted revision.
    raw: RefCell<Vec<(u64, Option<i64>)>>,
    builds: Cell<usize>,
    copies: Cell<usize>,
}

fn build(commit: &str, formula: i64) -> Build {
    Build {
        commit: commit.into(),
        tree: format!("tree_{commit}"),
        sdk: "sdk1".into(),
        build_id: format!("formula_{formula}"),
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("deploy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let config: Config = serde_json::from_value(json!({
            "project":"test", "profile":"sqlite", "scope":{"connection":"sqlite","role":"writer","policy":"all"},
            "repository":dir.join("main.json"),"journal":dir.join("typeql-server.sqlite"),
            "adapter":dir.join("adapter"),"listen":"127.0.0.1:0","loaders":[]
        })).unwrap();
        Journal::initialize(&config).unwrap();
        let f = Self {
            dir,
            config,
            main: RefCell::new(build("initial", 1)),
            pulls: RefCell::default(),
            merged: RefCell::default(),
            events: RefCell::default(),
            stop: Cell::new(Stop::None),
            fail_tests: Cell::default(),
            fail_checks: Cell::default(),
            raw: RefCell::new(vec![(1, Some(3))]),
            builds: Cell::default(),
            copies: Cell::default(),
        };
        f.journal().transaction(|tx| {
            tx.execute_batch("CREATE TABLE fixture(release TEXT PRIMARY KEY,build TEXT,slice TEXT,generation TEXT);
                CREATE TABLE fixture_data(generation TEXT PRIMARY KEY,value INTEGER);
                INSERT INTO fixture_data VALUES('initial',3);").unwrap();
            tx.execute("INSERT INTO fixture VALUES('initial',?,'slice0','initial')",[serde_json::to_string(&f.main().unwrap()).unwrap()]).unwrap();
            Ok(())
        }).unwrap();
        f
    }

    fn journal(&self) -> Journal {
        Journal::open(&self.config).unwrap()
    }
    fn queue<'a>(&'a self, journal: &'a Journal) -> Queue<'a, Self> {
        Queue {
            config: &self.config,
            journal,
            repository: self,
        }
    }
    fn propose(&self, n: u64, head: &str, formula: i64) {
        let p = Proposal {
            number: n,
            base: self.main().unwrap(),
            head: head.into(),
            merge: build(&format!("merge_{head}"), formula),
        };
        self.pulls.borrow_mut().insert(n, p);
    }
    fn enqueue(&self, n: u64) -> i64 {
        self.queue(&self.journal()).enqueue(n).unwrap()
    }
    fn step(&self) -> Report {
        self.queue(&self.journal()).advance(self).unwrap().unwrap()
    }
    fn verified(&self) -> Report {
        assert_eq!(self.step().phase, Phase::Preparing);
        let report = self.step();
        assert_eq!(report.phase, Phase::Verified, "{report:?}");
        report
    }
    fn finish(&self) {
        for _ in 0..6 {
            if self.step().phase == Phase::Deployed {
                return;
            }
        }
        panic!("queue did not open")
    }
    fn fail(&self, point: Stop) -> Result<()> {
        if self.stop.get() == point {
            self.stop.set(Stop::None);
            return Err(format!("interrupted at {point:?}"));
        }
        Ok(())
    }
    fn opened(&self) -> (i64, Option<i64>) {
        self.journal().transaction(|tx| {
            Ok(tx.query_row("SELECT (SELECT count(*) FROM fixture),value FROM fixture JOIN fixture_data USING(generation) ORDER BY fixture.rowid DESC LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap())
        }).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl ConsumerRepository for Fixture {
    fn main(&self) -> Result<Build> {
        Ok(self.main.borrow().clone())
    }
}

impl PullRequests for Fixture {
    fn approved(&self, n: u64) -> Result<Option<Proposal>> {
        Ok(self.pulls.borrow().get(&n).cloned())
    }
    fn review(&self, p: &Proposal) -> Result<Review> {
        Ok(if self.merged.borrow().contains(p) {
            Review::Merged
        } else if self.approved(p.number)?.as_ref() == Some(p) && self.main()? == p.base {
            Review::Current
        } else {
            Review::Changed
        })
    }
    fn merge_if_current(&self, p: &Proposal) -> Result<()> {
        self.fail(Stop::BeforeMerge)?;
        if self.stop.get() == Stop::ChangedAtMerge {
            self.stop.set(Stop::None);
            self.propose(p.number, "concurrent", 4);
        }
        if self.review(p)? != Review::Current {
            return Err("deploy: merge compare-and-set lost".into());
        }
        self.merged.borrow_mut().push(p.clone());
        self.pulls.borrow_mut().remove(&p.number);
        let mut actual = p.merge.clone();
        if self.stop.get() == Stop::WrongTree {
            actual.tree = "other".into()
        }
        self.main.replace(actual);
        self.fail(Stop::AfterMerge)
    }
    fn project_tests(&self, p: &Proposal) -> Result<String> {
        if self.fail_tests.get() {
            return Err("project tests failed".into());
        }
        Ok(format!("test_{}", p.merge.commit))
    }
    fn publish(&self, id: i64, report: &Report) -> Result<()> {
        if let Some(old) = self.events.borrow_mut().insert(id, report.clone()) {
            assert_eq!(old, *report);
        }
        self.fail(Stop::Status)
    }
}

impl Releases for Fixture {
    fn active(&self, tx: &Transaction<'_>) -> Result<Active> {
        self.fail(Stop::MissingGeneration)?;
        let (release, build, slice_id, generation): (String, String, String, String) = tx
            .query_row(
                "SELECT release,build,slice,generation FROM fixture ORDER BY rowid DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        Ok(Active {
            release,
            generation,
            data_run: slice_id.replace("slice", "data_"),
            build: serde_json::from_str(&build).unwrap(),
            slice_id,
        })
    }
    fn inputs(&self, _: &Transaction<'_>) -> Result<BTreeMap<String, u64>> {
        Ok([("raw.HISTORY".into(), self.raw.borrow().len() as u64)].into())
    }
    fn prepare(
        &self,
        b: &Build,
        prior: &str,
        tests: String,
        planned: impl FnOnce(Plan) -> Result<()>,
    ) -> Result<Intent> {
        let (active, inputs) = self
            .journal()
            .transaction(|tx| Ok((self.active(tx)?, self.inputs(tx)?)))?;
        assert_eq!(active.release, prior);
        let mut plan = Plan::default();
        if active.build.build_id == b.build_id {
            plan.reused.push("dwh.total".into());
        } else {
            plan.affected.push("dwh.total".into());
            plan.isolated = plan.affected.clone();
            self.copies.set(self.copies.get() + 1);
        }
        let reused = !plan.reused.is_empty();
        planned(plan)?;
        match self.stop.get() {
            Stop::RefreshInProgress => {
                return Err("refresh dwh.total: server: refresh in progress".into())
            }
            Stop::InputAdvanced => {
                return Err(
                    "cannot prepare dwh.total: stale: publication predecessor changed, replan"
                        .into(),
                )
            }
            _ => {}
        }
        self.builds.set(self.builds.get() + 1);
        let release = format!("rel{}", self.builds.get());
        let generation = if reused {
            active.generation
        } else {
            let formula = b
                .build_id
                .strip_prefix("formula_")
                .unwrap()
                .parse::<i64>()
                .unwrap();
            let value = self
                .raw
                .borrow()
                .iter()
                .max_by_key(|r| r.0)
                .unwrap()
                .1
                .map(|v| v * formula);
            self.journal().transaction(|tx| {
                tx.execute(
                    "INSERT INTO fixture_data VALUES(?,?)",
                    params![release, value],
                )
                .unwrap();
                Ok(())
            })?;
            release.clone()
        };
        if self.stop.get() == Stop::NewBatch {
            self.stop.set(Stop::None);
            self.raw.borrow_mut().push((2, Some(12)));
        }
        if self.fail_checks.get() {
            return Err("data-tests: no_evidence".into());
        }
        Ok(Intent {
            release,
            slice_id: format!("slice{}", self.builds.get()),
            generation,
            reused,
            project_run: tests,
            data_run: format!("data_{}", self.builds.get()),
            inputs,
        })
    }
    fn switch(
        &self,
        b: &Build,
        i: &Intent,
        before: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        self.journal().transaction(|tx| {
            before(tx)?;
            self.fail(Stop::BeforePointer)?;

            tx.execute(
                "INSERT INTO fixture VALUES(?,?,?,?)",
                params![
                    i.release,
                    serde_json::to_string(b).unwrap(),
                    i.slice_id,
                    i.generation
                ],
            )
            .unwrap();
            Ok(())
        })?;
        self.fail(Stop::AfterPointer)
    }
}

#[test]
fn helm_handoff_holds_an_opened_generation_until_the_matching_server_starts() {
    let f = Fixture::new();
    f.propose(1, "model", 2);
    let journal = f.journal();
    let queue = f.queue(&journal);
    let target = helm::Target {
        number: 1,
        head: "model",
        sdk: "sdk1",
    };
    queue.stage_target(&f, &target).unwrap();
    assert_eq!(f.opened(), (2, Some(6)));
    assert!(f.journal().read(paused).unwrap());
    f.queue(&f.journal()).stage_target(&f, &target).unwrap();
    assert_eq!(f.merged.borrow().len(), 1);
    assert!(queue.acknowledge(&f, "other", "sdk1").is_err());
    assert!(queue.acknowledge(&f, "model", "sdk2").is_err());
    assert!(f.journal().read(paused).unwrap());
    queue.acknowledge(&f, "model", "sdk1").unwrap();
    assert!(!f.journal().read(paused).unwrap());
    queue.acknowledge(&f, "model", "sdk1").unwrap();
    assert_eq!(f.builds.get(), 1);
}

#[test]
fn helm_refuses_an_unreviewed_head_or_different_sdk_before_preparation() {
    for (head, sdk) in [("changed", "sdk1"), ("model", "other")] {
        let f = Fixture::new();
        f.propose(1, "model", 2);
        let target = helm::Target {
            number: 1,
            head,
            sdk,
        };
        assert!(f.queue(&f.journal()).stage_target(&f, &target).is_err());
        assert!(!f.journal().read(paused).unwrap());
        assert!(f.merged.borrow().is_empty());
        assert_eq!(f.builds.get(), 0);
    }
}

#[test]
fn pause_drains_inflight_writers_and_survives_reopen() {
    use crate::server::scheduler::{self, ActiveRelease};
    struct NoRefresh;
    impl ActiveRelease for NoRefresh {
        fn current(&self, _: &Transaction<'_>) -> Result<Option<(Build, String)>> {
            panic!("a paused pass must not select an active release")
        }
        fn model(
            &self,
            _: &Config,
            _: &Build,
        ) -> Result<std::sync::Arc<crate::model_builder::ModelBuilder>> {
            panic!("a paused pass must not rebuild the model")
        }
    }

    let f = Fixture::new();
    let journal = f.journal();
    assert!(!journal.read(paused).unwrap());
    let active = journal.admit_increment().unwrap().unwrap();
    let other = f.journal();
    let drain = std::thread::spawn(move || other.drain_increments().unwrap());
    // Prove the existing reader excludes a transition without sleeping.
    assert!(matches!(
        std::fs::File::open(f.config.journal.with_extension("increments"))
            .unwrap()
            .try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(active);
    let held = drain.join().unwrap();
    assert!(journal.admit_increment().unwrap().is_none());
    drop(held);

    f.propose(1, "change", 2);
    f.enqueue(1);
    assert!(!f.journal().read(paused).unwrap());
    assert_eq!(f.step().phase, Phase::Preparing);
    assert!(f.journal().read(paused).unwrap());
    assert!(scheduler::tick(&f.config, &NoRefresh).unwrap().is_empty());
    assert!(scheduler::run_explicit(&f.config, "dwh.total", &NoRefresh)
        .unwrap_err()
        .contains("paused"));
    assert_eq!(f.step().phase, Phase::Verified);
    assert!(f.journal().read(paused).unwrap());
    f.finish();
    assert!(!f.journal().read(paused).unwrap());
}

#[test]
fn push_is_inert_and_report_reuses_data_even_after_duplicate_delivery() {
    let f = Fixture::new();
    f.propose(1, "report", 1);
    assert_eq!(f.opened(), (1, Some(3)));
    assert!(f.events.borrow().is_empty());
    let ticket = f.enqueue(1);
    assert_eq!(ticket, f.enqueue(1));
    f.stop.set(Stop::Status);
    assert!(f.queue(&f.journal()).advance(&f).is_err());
    let report = f.verified();
    assert_eq!(report.plan.unwrap().reused, ["dwh.total"]);
    assert_eq!(f.copies.get(), 0);
    assert_eq!(report.intent.unwrap().generation, "initial");
    f.finish();
    assert_eq!(
        f.queue(&f.journal()).report(ticket).unwrap().phase,
        Phase::Deployed
    );
    assert_eq!(f.opened(), (2, Some(3)));
    assert_eq!(f.merged.borrow().len(), 1);
}

#[test]
fn changed_tree_or_base_requires_a_fresh_plan_and_tests() {
    for base in [false, true] {
        let f = Fixture::new();
        f.propose(1, "first", 2);
        f.enqueue(1);
        let first = f.verified();
        if base {
            f.main.replace(build("other", 1));
        }
        f.propose(1, "second", 3);
        assert_eq!(f.step().phase, Phase::Queued);
        assert!(f.merged.borrow().is_empty());
        let next = f.verified();
        assert_ne!(first.intent, next.intent);
        f.finish();
        assert_eq!(f.opened(), (2, Some(9)));
    }
}

#[test]
fn repository_cas_rechecks_the_head_inside_the_writer_fence() {
    let f = Fixture::new();
    f.propose(1, "first", 2);
    f.enqueue(1);
    f.verified();
    f.stop.set(Stop::ChangedAtMerge);
    assert!(f.step().diagnostic.unwrap().contains("compare-and-set"));
    assert_eq!(f.step().phase, Phase::Queued);
    assert!(f.merged.borrow().is_empty());
    assert_eq!(f.opened(), (1, Some(3)));
    f.finish();
    assert_eq!(f.opened(), (2, Some(12)));
    assert_eq!(f.merged.borrow()[0].head, "concurrent");
}

#[test]
fn missing_generation_after_lost_pointer_ack_blocks_confirmation() {
    let f = Fixture::new();
    f.propose(1, "formula", 2);
    f.enqueue(1);
    f.verified();
    f.stop.set(Stop::AfterPointer);
    f.step();
    f.stop.set(Stop::MissingGeneration);
    let status = f.step();
    assert_eq!(status.phase, Phase::Verified);
    assert!(status.diagnostic.is_some());
    f.finish();
    assert_eq!(f.merged.borrow().len(), 1);
    assert_eq!(f.opened(), (2, Some(6)));
}

#[test]
fn active_writer_race_holds_the_report_pr_at_the_front_for_retry() {
    for fault in [Stop::RefreshInProgress, Stop::InputAdvanced] {
        let f = Fixture::new();
        f.propose(1, "report", 1);
        f.propose(2, "next", 2);
        f.enqueue(1);
        let next = f.enqueue(2);
        assert_eq!(f.step().phase, Phase::Preparing);
        f.stop.set(fault);
        let pending = f.step();
        assert_eq!(pending.phase, Phase::Checking);
        assert!(pending.diagnostic.is_some());
        assert_eq!(
            f.queue(&f.journal()).report(next).unwrap().phase,
            Phase::Queued
        );
        assert!(f.merged.borrow().is_empty());
        f.stop.set(Stop::None);
        f.finish();
        assert_eq!(f.merged.borrow()[0].number, 1);
        assert_eq!(f.copies.get(), 0);
    }
}

#[test]
fn refusal_leaves_pull_open_and_keeps_old_release() {
    for tests in [false, true] {
        let f = Fixture::new();
        f.propose(1, "bad", 2);
        f.fail_tests.set(tests);
        f.fail_checks.set(!tests);
        f.enqueue(1);
        f.step();
        assert!(f.journal().read(paused).unwrap());
        let rejected = f.step();
        assert_eq!(rejected.phase, Phase::Rejected);
        assert!(!f.journal().read(paused).unwrap());
        assert!(rejected.diagnostic.unwrap().contains(if tests {
            "project tests"
        } else {
            "no_evidence"
        }));
        assert!(f.approved(1).unwrap().is_some());
        assert_eq!(f.opened(), (1, Some(3)));
        assert!(f.merged.borrow().is_empty());
    }
}

#[test]
fn recover_each_cross_system_boundary_without_duplicate_merge_or_pointer() {
    for fault in [
        Stop::BeforeMerge,
        Stop::AfterMerge,
        Stop::BeforePointer,
        Stop::AfterPointer,
    ] {
        let f = Fixture::new();
        f.propose(1, "change", 2);
        f.enqueue(1);
        let checked = f.verified();
        assert_eq!(checked.plan.unwrap().affected, ["dwh.total"]);
        f.stop.set(fault);
        assert!(f.step().diagnostic.is_some());
        assert!(f.journal().read(paused).unwrap());
        if fault != Stop::AfterPointer {
            assert_eq!(f.opened(), (1, Some(3)));
        }
        f.finish();
        assert_eq!(f.opened(), (2, Some(6)));
        assert_eq!(f.merged.borrow().len(), 1);
        assert_eq!(f.builds.get(), 1);
    }
}

#[test]
fn changed_inputs_repeat_checks_before_or_after_merge_and_revert_uses_new_history() {
    for merged in [false, true] {
        let f = Fixture::new();
        f.propose(1, "change", 2);
        f.enqueue(1);
        let first = f.verified();
        if merged {
            f.stop.set(Stop::AfterMerge);
            f.step();
        }
        f.raw.borrow_mut().push((4, Some(6)));
        assert_eq!(f.step().phase, Phase::Preparing);
        if merged {
            f.fail_checks.set(true);
            assert!(f.step().diagnostic.is_some());
            assert_eq!(f.opened(), (1, Some(3)));
            f.fail_checks.set(false);
        }
        let second = f.step();
        assert_ne!(first.intent, second.intent);
        f.finish();
        assert_eq!(f.opened(), (2, Some(12)));
        assert_eq!(f.merged.borrow().len(), 1);
        f.propose(2, "revert", 1);
        f.enqueue(2);
        f.verified();
        f.raw.borrow_mut().extend([(5, None), (3, Some(7))]);
        f.finish();
        assert_eq!(f.opened(), (3, None));
        assert_eq!(f.merged.borrow().len(), 2);
    }
}

#[test]
fn delivery_during_preparation_cannot_be_skipped_by_an_older_verified_cut() {
    let f = Fixture::new();
    f.propose(1, "formula", 2);
    f.enqueue(1);
    f.stop.set(Stop::NewBatch);
    let initial = f.verified();
    assert_eq!(initial.intent.unwrap().inputs["raw.HISTORY"], 1);
    assert_eq!(f.step().phase, Phase::Preparing);
    assert!(f.merged.borrow().is_empty());
    assert_eq!(f.opened(), (1, Some(3)));
    f.finish();
    assert_eq!(f.opened(), (2, Some(24)));
    assert_eq!(f.builds.get(), 2);
}

#[test]
fn mismatched_actual_commit_holds_fifo_and_stale_worker_cannot_write() {
    let f = Fixture::new();
    f.propose(1, "change", 2);
    f.propose(2, "other", 3);
    f.enqueue(1);
    let next = f.enqueue(2);
    let mut stale = log::front(&f.journal()).unwrap().unwrap();
    f.verified();
    assert!(stale.record(&f.journal(), &Report::queued(1)).is_err());
    f.stop.set(Stop::WrongTree);
    for _ in 0..3 {
        let blocked = f.step();
        assert!(blocked.diagnostic.is_some());
        assert_eq!(blocked.number, 1);
    }
    assert_eq!(
        f.queue(&f.journal()).report(next).unwrap().phase,
        Phase::Queued
    );
    assert_eq!(f.opened(), (1, Some(3)));
    assert_eq!(f.merged.borrow().len(), 1);
}

//! Local consumer and control journal. Re-encode the queue at every CAS.
//! The repository state lives independently of the simulated database.
use super::*;
use crate::server::{Build, ConsumerRepository};
use std::cell::{Cell, RefCell};
use typeql_protocol::{
    read_manifest::{self, ReadBinding},
    refresh::{
        fingerprint, AccessScope, Address, AppliedInput, Mode, Position, RefreshReceipt,
        ReleaseSnapshot, SchemaProfile, Slot, VERSION,
    },
};

fn layout(n: u64) -> Layout {
    Layout {
        database: "DB".into(),
        control: "CONTROL".into(),
        source: "RAW".into(),
        writer: format!("DATA_{n}"),
        reader: format!("READ_{n}"),
        runs_schema: (n != 1).then(|| format!("RUNS_{n}")),
    }
}

fn address(schema: &str, table: &str) -> Address {
    Address {
        database: schema.into(),
        table: table.into(),
    }
}

fn build(n: u64, formula: &str) -> Build {
    Build {
        commit: format!("commit{n}"),
        tree: format!("tree{n}"),
        sdk: "sdk".into(),
        build_id: formula.into(),
    }
}

pub(in crate::server) fn spec(build: &Build, release: &str, layout: Layout) -> Spec {
    let scope = |role: &str| AccessScope {
        connection: "test".into(),
        role: role.into(),
        policy: "all".into(),
    };
    let mut request = ReleaseRequest {
        version: VERSION,
        dialect: "snowflake".into(),
        compiler: typeql_core::ENGINE_HASH.into(),
        build: build.build_id.clone(),
        scope: scope("writer"),
        targets: BTreeMap::new(),
        ordinary: BTreeSet::new(),
    };
    let mut manifest = ReadManifest {
        version: read_manifest::VERSION,
        sdk: typeql_core::ENGINE_HASH.into(),
        profile: SchemaProfile::Snowflake,
        scope: scope("reader"),
        release: release.into(),
        commit: build.commit.clone(),
        bindings: vec![],
    };
    let mut definitions = BTreeMap::new();
    for (name, table, input) in [
        ("dwh.Input", "INPUT", Some(address("RAW", "CHANGES"))),
        ("dwh.Result", "RESULT", None),
    ] {
        let managed = address(&layout.writer, table);
        request.targets.insert(name.to_owned(), managed.clone());
        let formula = if input.is_some() {
            "source"
        } else {
            &build.build_id
        };
        let mut def: Definition = serde_json::from_value(serde_json::json!({
            "target": name, "address": managed, "key": ["ID"], "domain":"items",
            "slots": [Slot{name:"ID".into(),ty:"int".into(),nullable:false,formula:formula.into()}],
            "contract":"stable","input":input,"mode": if input.is_some() { Mode::Ingest } else { Mode::Full }
        })).unwrap();
        if def.input.is_some() {
            def.key = vec!["id".into(), "revision".into()];
            def.slots = [
                ("id", "int", false),
                ("revision", "int", false),
                ("VER", "int", true),
                ("GEN", "text", false),
                ("BATCH", "int", false),
            ]
            .into_iter()
            .map(|(name, ty, nullable)| Slot {
                name: name.into(),
                ty: ty.into(),
                nullable,
                formula: name.into(),
            })
            .collect();
            let branches = BTreeMap::from([(typeql_protocol::refresh::DELETED, BTreeMap::new()), (1, BTreeMap::new())]);
            def.history = Some(typeql_protocol::refresh::HistoryContract {
                family: false,
                targets: Vec::new(),
                identity: "items".into(),
                key: vec!["id".into()],
                revision: "revision".into(),
                version: "VER".into(),
                generation: "GEN".into(),
                batch_id: "BATCH".into(),
                branches,
                branch_formulas: BTreeMap::from([(typeql_protocol::refresh::DELETED, BTreeMap::new()), (1, BTreeMap::new())]),
                decoding: "in declaration order".into(),
            });
        }
        manifest.bindings.push(ReadBinding {
            readers: Default::default(),
            name: name.into(),
            definition: fingerprint(&def),
            population: "items".into(),
            equations: BTreeMap::new(),
            managed: true,
            max_lag: None,
            address: managed,
            physical: address(&format!("DB.{}", layout.reader), table),
        });
        definitions.insert(name.into(), def);
    }
    Spec {
        layout,
        request,
        manifest,
        definitions,
    }
}

pub(in crate::server) fn opened(build: &Build, spec: &Spec, generation: &str, batch: u64) -> Opened {
    let scope = &spec.request.scope;
    let mut snapshot = ReleaseSnapshot {
        version: VERSION,
        request_id: fingerprint(&spec.request),
        scope: scope.clone(),
        pin: format!("prefix{batch}"),
        heads: vec![],
        publications: vec![],
    };
    for d in spec.definitions.values() {
        let publication = Position {
            address: d.address.clone(),
            generation: generation.into(),
            version: batch,
        };
        let (positions, ancestors) = match &d.input {
            Some(input) => (
                vec![Position {
                    address: input.clone(),
                    generation: fingerprint(input),
                    version: batch,
                }],
                vec![],
            ),
            None => (
                vec![snapshot.heads[0].publication.clone()],
                snapshot.heads[0].positions.clone(),
            ),
        };
        snapshot.publications.push(AppliedInput {
            publication: publication.clone(),
            definition: d.clone(),
            positions: positions.clone(),
            read_equations: vec![],
            order_independent: false,
        });
        snapshot.heads.push(RefreshReceipt {
            version: d.protocol_version(),
            plan_id: format!("plan_{}", d.target),
            scope: scope.clone(),
            definition: d.clone(),
            read_equations: vec![],
            order_independent: false,
            predecessor: None,
            publication,
            positions,
            ancestors,
            breaking: false,
            completed_at: 1,
            counters: Default::default(),
            results: vec![],
            history: d
                .history
                .as_ref()
                .map(|_| typeql_protocol::refresh::HistoryEvidence {
                    version: d.protocol_version(),
                    digest: fingerprint(&(generation, batch)),
                }),
        });
    }
    spec.request.accept(&snapshot).unwrap();
    Opened {
        build: build.clone(),
        generation: generation.into(),
        manifest: spec.manifest.clone(),
        slice_id: fingerprint(&snapshot),
        snapshot,
        run_id: format!("check{batch}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Stop {
    #[default]
    None,
    BeforeMerge,
    AfterMerge,
    BeforePointer,
    AfterPointer,
    Advanced,
    Invalid,
    Project,
    Data,
    Meaning,
    WrongTree,
    LostStatus,
    Busy,
    Stale,
    Withdraw,
}

struct Fixture {
    state: RefCell<View>,
    main: RefCell<Build>,
    proposed: RefCell<BTreeMap<u64, (Proposal, Layout)>>,
    merges: RefCell<Vec<Proposal>>,
    published: RefCell<Vec<Opened>>,
    events: RefCell<BTreeMap<i64, Report>>,
    stop: Cell<Stop>,
    writes: Cell<u64>,
    checks: Cell<u64>,
    redecoded: Cell<Option<&'static str>>,
}

impl Fixture {
    fn new() -> Self {
        let main = build(1, "original");
        let active = opened(&main, &spec(&main, "initial", layout(1)), "initial", 1);
        Self {
            state: RefCell::new(View {
                revision: 1,
                active: active.clone(),
                queue: Queue::default(),
                inputs: BTreeMap::from([("RAW.CHANGES".into(), 1)]),
                layout: layout(1),
            }),
            main: RefCell::new(main),
            proposed: Default::default(),
            merges: Default::default(),
            published: RefCell::new(vec![active]),
            events: Default::default(),
            stop: Default::default(),
            writes: Default::default(),
            checks: Default::default(),
            redecoded: Default::default(),
        }
    }

    fn driver(&self) -> Driver<'_, Self, Self> {
        Driver {
            storage: self,
            repository: self,
        }
    }

    fn propose(&self, n: u64, slot: u64, formula: &str) -> Proposal {
        let p = Proposal {
            number: n,
            base: self.main().unwrap(),
            head: format!("head{n}"),
            merge: build(n, formula),
        };
        self.proposed
            .borrow_mut()
            .insert(n, (p.clone(), layout(slot)));
        p
    }

    fn step(&self) -> Report {
        self.driver().step().unwrap().unwrap()
    }

    fn next(&self) -> i64 {
        self.propose(2, 2, "new");
        let ticket = self.driver().enqueue(2).unwrap();
        assert_eq!(self.step().phase, Phase::Preparing);
        assert_eq!(self.step().phase, Phase::Checking);
        ticket
    }

    fn verified(&self) -> Report {
        let r = self.step();
        assert_eq!(r.phase, Phase::Verified, "{:?}", r.diagnostic);
        r
    }

    fn finish(&self) {
        for _ in 0..10 {
            if self.step().phase == Phase::Deployed {
                return;
            }
        }
        panic!("no release");
    }

    fn batch(&self) {
        let mut v = self.state.borrow_mut();
        *v.inputs.get_mut("RAW.CHANGES").unwrap() += 1;
        v.revision += 1;
    }

    fn hit(&self, p: Stop) -> bool {
        if self.stop.get() == p {
            self.stop.set(Stop::None);
            return true;
        }
        false
    }
}

impl ConsumerRepository for Fixture {
    fn main(&self) -> Result<Build> {
        Ok(self.main.borrow().clone())
    }
}

impl PullRequests for Fixture {
    fn approved(&self, n: u64) -> Result<Option<Proposal>> {
        Ok(self.proposed.borrow().get(&n).map(|p| p.0.clone()))
    }
    fn review(&self, p: &Proposal) -> Result<Review> {
        if self.main.borrow().commit == "actual" && !self.merges.borrow().is_empty() {
            return Ok(if p.merge.commit == "actual" {
                Review::Merged
            } else {
                Review::MergedWithNewSha
            });
        }
        if self.merges.borrow().contains(p) {
            return Ok(Review::Merged);
        }
        if self.approved(p.number)?.as_ref() == Some(p) {
            return Ok(Review::Current);
        }
        Ok(Review::Changed)
    }
    fn merge_if_current(&self, p: &Proposal) -> Result<()> {
        let state = self.state.borrow();
        let pending = state.queue.pending.as_ref().unwrap();
        assert_eq!(pending.candidate.proposal, *p);
        assert!(pending.verified.is_some());
        assert_eq!(
            state.queue.reports[state.queue.front().unwrap()].phase,
            Phase::Verified
        );
        drop(state);
        if self.hit(Stop::Withdraw) {
            self.proposed.borrow_mut().remove(&p.number);
        }
        if self.hit(Stop::BeforeMerge)
            || self.main()? != p.base
            || self.review(p)? != Review::Current
        {
            return Err("unconfirmed merge".into());
        }
        *self.main.borrow_mut() = p.merge.clone();
        self.merges.borrow_mut().push(p.clone());
        if self.hit(Stop::WrongTree) {
            self.main.borrow_mut().tree = "different".into();
        }
        if self.hit(Stop::Advanced) {
            self.batch();
        }
        if self.hit(Stop::AfterMerge) {
            return Err("lost merge reply".into());
        }
        Ok(())
    }
    fn project_tests(&self, _: &Proposal) -> Result<String> {
        if self.hit(Stop::Project) {
            return Err("project tests failed".into());
        }
        Ok("project".into())
    }
    fn publish(&self, id: i64, r: &Report) -> Result<()> {
        if let Some(old) = self.events.borrow_mut().insert(id, r.clone()) {
            assert_eq!(old, *r);
        }
        if self.hit(Stop::LostStatus) {
            return Err("lost status reply".into());
        }
        Ok(())
    }
}

impl Storage for Fixture {
    fn load(&self) -> Result<View> {
        let mut view = self.state.borrow().clone();
        view.queue = serde_json::from_str(&serde_json::to_string(&view.queue).unwrap()).unwrap();
        Ok(view)
    }
    fn save(&self, revision: u64, next: &Queue) -> Result<()> {
        let mut state = self.state.borrow_mut();
        if state.revision != revision {
            return Err("stale: CAS".into());
        }
        state.revision += 1;
        state.queue = next.clone();
        Ok(())
    }
    fn plan(&self, _: &View, p: &Proposal, release: &str) -> Result<Spec> {
        let layout = self.proposed.borrow()[&p.number].1.clone();
        let mut planned = spec(&p.merge, release, layout);
        if let Some(change) = self.redecoded.get() {
            let input = planned.definitions.get_mut("dwh.Input").unwrap();
            let history = input.history.as_mut().unwrap();
            match change {
                "order" => history.decoding = "another order".into(),
                "family" => history.identity = "others".into(),
                other => panic!("unknown change {other}"),
            }
        }
        Ok(planned)
    }
    fn stage(&self, c: &Candidate) -> Result<()> {
        let mut state = self.state.borrow_mut();
        assert_eq!(state.queue.candidate(), Some(c));
        if self.hit(Stop::Busy) {
            return Err("stale: writer busy".into());
        }
        if !c.reused {
            assert_ne!(state.layout.writer, c.spec.layout.writer);
            self.writes.set(self.writes.get() + 1);
            state.revision += 1;
        }
        Ok(())
    }
    fn verify(&self, v: &mut View, c: &Candidate) -> Result<Opened> {
        self.save(v.revision, &v.queue)?;
        v.revision += 1;
        self.checks.set(self.checks.get() + 1);
        if self.hit(Stop::Data) {
            return Err("Violation".into());
        }
        if self.hit(Stop::Meaning) {
            return Err("deploy: dwh.Input: accepted revisions another meaning".into());
        }
        let mut result = opened(
            &c.proposal.merge,
            &c.spec,
            &c.generation,
            v.inputs["RAW.CHANGES"],
        );
        if self.hit(Stop::Invalid) {
            result.slice_id = "wrong".into();
        }
        Ok(result)
    }
    fn expect(&self, v: &View, _: &Candidate, _: &Opened) -> Result<()> {
        if self.hit(Stop::Stale) || self.state.borrow().revision != v.revision {
            return Err("stale: changed cut".into());
        }
        Ok(())
    }
    fn open(&self, v: &View, c: &Candidate, o: &Opened, next: &Queue) -> Result<()> {
        let mut state = self.state.borrow_mut();
        if self.hit(Stop::BeforePointer) || state.revision != v.revision || state.active != v.active
        {
            return Err("unconfirmed open".into());
        }
        assert_eq!(self.main()?, c.proposal.merge);
        assert_eq!(self.review(&c.proposal)?, Review::Merged);
        assert_eq!(next, &state.queue);
        self.published.borrow_mut().push(o.clone());
        state.active = o.clone();
        state.layout = c.spec.layout.clone();
        state.revision += 1;
        if self.hit(Stop::AfterPointer) {
            return Err("lost open reply".into());
        }
        Ok(())
    }
}

#[test]
fn queued_stage_survives_lost_ack_and_rejects_another_test_merge() {
    let f = Fixture::new();
    let p = f.propose(2, 2, "new");
    let mut report = Report::queued(p.number);
    report.stage = Some(serde_json::from_value(serde_json::json!({
        "admission":{"request":11,"base":p.base.commit,"head":p.head,"test":p.merge.commit,"tree":"tree"},
        "sdk":p.merge.sdk,"previous":null
    })).unwrap());
    let ticket = f.driver().enqueue_report(report.clone()).unwrap();
    assert_eq!(f.driver().report(ticket).unwrap(), report);
    assert!(f.driver().enqueue_report(report.clone()).is_err());
    let target = super::super::helm::Target {
        number: 2,
        head: "head2",
        sdk: "sdk",
    };
    target.check(&f.driver().report(ticket).unwrap()).unwrap();
    f.proposed.borrow_mut().get_mut(&2).unwrap().0.merge.commit = "different".into();
    assert!(f.driver().stage_front(&target).is_err());
    assert_eq!(f.driver().report(ticket).unwrap().phase, Phase::Rejected);
    assert_eq!(f.load().unwrap().queue.reports.len(), 1);
    assert!(f.merges.borrow().is_empty());
    assert_eq!(f.writes.get(), 0);
    assert!(!f.load().unwrap().queue.paused());
}

impl Queue {
    // Measure the contribution of the delivered audit trail to a normal
    // journal update. Keep one reservation per completed deployment.
    pub(in crate::server) fn completed_history(count: usize) -> Self {
        let f = Fixture::new();
        let ticket = f.next();
        f.finish();
        let mut sample = f.driver().report(ticket).unwrap();
        assert_eq!(sample.phase, Phase::Deployed);
        let mut queue = Self::default();
        for n in 1..=count {
            sample.number = n as u64;
            sample.proposal.as_mut().unwrap().number = n as u64;
            queue.reserved.insert(format!("{n:032x}"));
            queue.record(n - 1, sample.clone()).unwrap();
            queue.outbox.clear();
        }
        queue
    }
}

#[test]
fn named_slots_bind_logical_targets_without_reusing_a_writer() {
    let slot = |id: u64| {
        serde_json::from_value::<Layout>(serde_json::json!({
        "input":{"database":"DB","schema":"RAW"},"models":{"database":"DB","schema":"MODELS"},"tech":{"database":"DB","schema":"TECH"},"slot":format!("{id:032x}")
    })).unwrap()
    };
    let (a, b) = (slot(1), slot(2));
    Layout::validate_all(&[a.clone(), b.clone()]).unwrap();
    assert!(Layout::validate_all(&[a.clone(), a.clone()]).is_err());
    let mut wrong = b.clone();
    wrong.source = "DB.TECH".into();
    assert!(wrong.validate().is_err());
    let named = |build: &Build, layout: &Layout| {
        let mut spec = spec(build, layout.slot().unwrap(), layout.clone());
        for binding in &mut spec.manifest.bindings {
            binding.physical.table = layout.reader_table(&binding.address.table).unwrap();
        }
        spec
    };
    let f = Fixture::new();
    let mut view = f.load().unwrap();
    let p = f.propose(2, 2, "new");
    view.layout = a.clone();
    view.active = opened(&p.base, &named(&p.base, &a), a.slot().unwrap(), 1);
    let valid = named(&p.merge, &b);
    let mut broken = valid.clone();
    broken.manifest.bindings[0].physical = view.active.manifest.bindings[0].physical.clone();
    assert!(broken.assign(&view, &p, b.slot().unwrap()).is_err());
    let (candidate, plan) = valid.assign(&view, &p, b.slot().unwrap()).unwrap();
    assert_eq!(plan.isolated.len(), 2);
    view.queue.reserved.extend(b.schemas());
    candidate.check(&view, &p).unwrap();
    let mut changed = named(&p.merge, &b);
    changed.definitions.get_mut("dwh.Result").unwrap().slots[0].nullable = true;
    assert!(changed
        .assign(&view, &p, b.slot().unwrap())
        .unwrap_err()
        .contains("incompatible stable"));
    let mut incompatible = named(&p.merge, &b);
    incompatible
        .definitions
        .get_mut("dwh.Input")
        .unwrap()
        .domain = "wrong".into();
    view.queue.reserved.clear();
    let refused = incompatible.assign(&view, &p, b.slot().unwrap()).unwrap_err();
    assert!(refused.contains("cannot be compared"), "{refused}");
}

#[test]
fn helm_only_the_exact_new_pod_can_resume_after_a_lost_open_reply() {
    let f = Fixture::new();
    f.propose(2, 2, "new");
    f.proposed.borrow_mut().get_mut(&2).unwrap().0.merge.sdk = "next".into();
    let target = super::super::helm::Target {
        number: 2,
        head: "head2",
        sdk: "next",
    };
    f.stop.set(Stop::AfterPointer);
    assert!(f.driver().stage_target(&target).is_err());
    assert!(f.load().unwrap().queue.paused());
    f.driver().stage_target(&target).unwrap();
    assert!(f.driver().acknowledge("head2", "sdk").is_err());
    assert!(f.driver().acknowledge("wrong", "next").is_err());
    assert!(f.load().unwrap().queue.paused());
    f.driver().acknowledge("head2", "next").unwrap();
    f.driver().acknowledge("head2", "next").unwrap();
    assert!(!f.load().unwrap().queue.paused());
    assert_eq!(f.merges.borrow().len(), 1);
    assert_eq!(f.writes.get(), 1);
}

#[test]
fn helm_rejection_restores_the_previous_release() {
    for stop in [Stop::Project, Stop::Data] {
        let f = Fixture::new();
        let p = f.propose(2, 2, "new");
        f.stop.set(stop);
        let target = super::super::helm::Target {
            number: 2,
            head: &p.head,
            sdk: &p.merge.sdk,
        };
        assert!(f.driver().stage_target(&target).is_err());
        let view = f.load().unwrap();
        assert_eq!(view.active.build, p.base);
        assert!(!view.queue.paused());
        assert!(f.merges.borrow().is_empty());
    }
}

#[test]
fn durable_pause_tracks_only_the_front_deployment() {
    let f = Fixture::new();
    f.propose(2, 2, "original");
    f.driver().enqueue(2).unwrap();
    assert!(!f.state.borrow().queue.paused());
    for phase in [Phase::Preparing, Phase::Checking, Phase::Verified] {
        assert_eq!(f.step().phase, phase);
        assert!(f.state.borrow().queue.paused());
    }
    f.propose(2, 3, "changed");
    assert_eq!(f.step().phase, Phase::Queued);
    assert!(!f.state.borrow().queue.paused());
    f.finish();
    assert!(!f.state.borrow().queue.paused());
}

#[test]
fn report_only_keeps_the_active_writer_and_physical_reader() {
    let f = Fixture::new();
    assert!(f.driver().enqueue(2).is_err());
    assert!(f.driver().step().unwrap().is_none());
    f.propose(2, 1, "original");
    let ticket = f.driver().enqueue(2).unwrap();
    assert_eq!(f.driver().enqueue(2).unwrap(), ticket);
    f.finish();
    let report = f.driver().report(ticket).unwrap();
    assert_eq!(report.plan.unwrap().reused, ["dwh.Input", "dwh.Result"]);
    let intent = report.intent.unwrap();
    assert!(intent.reused);
    assert_eq!(intent.generation, "initial");
    assert_ne!(intent.release, "initial");
    let opened = f.published.borrow();
    assert_eq!(opened[0].manifest.bindings, opened[1].manifest.bindings);
    assert_eq!(f.writes.get(), 0);
    assert_eq!(f.checks.get(), 1);
}

#[test]
fn new_formula_rebuilds_every_target_and_a_rollback_keeps_new_inputs() {
    let f = Fixture::new();
    let ticket = f.next();
    let verified = f.verified();
    assert_eq!(verified.plan.unwrap().isolated, ["dwh.Input", "dwh.Result"]);
    f.batch();
    assert_eq!(f.step().phase, Phase::Checking);
    assert!(f.merges.borrow().is_empty());
    assert_eq!(f.load().unwrap().active.manifest.release, "initial");
    f.finish();
    let prior = f.load().unwrap().active;
    let report = f.driver().report(ticket).unwrap();
    let intent = report.intent.unwrap();
    assert_eq!(intent.inputs["RAW.CHANGES"], 2);
    assert_eq!(intent.release, intent.generation);
    assert_eq!(f.checks.get(), 2);

    f.batch();
    // A revert is a new build, never a pointer back to the retired archive.
    f.propose(3, 3, "original");
    f.driver().enqueue(3).unwrap();
    f.finish();
    let opened = f.published.borrow();
    assert_eq!(opened[1], prior);
    assert_eq!(opened[2].snapshot.heads[0].positions[0].version, 3);
    assert_eq!(opened[2].build.build_id, "original");
    for (n, item) in opened.iter().enumerate() {
        let binding = &item.manifest.bindings[1];
        assert_eq!(binding.physical.database, format!("DB.READ_{}", n + 1));
        assert_eq!(binding.address.database, format!("DATA_{}", n + 1));
    }
}

#[test]
fn github_final_commit_preserves_the_checked_snowflake_generation() {
    let f = Fixture::new();
    let ticket = f.next();
    let checked = f.verified();
    f.stop.set(Stop::AfterMerge);
    f.step();
    f.main.borrow_mut().commit = "actual".to_owned();
    let bound = f.verified();
    assert_eq!(bound.intent, checked.intent);
    assert_eq!(bound.proposal.unwrap().merge.commit, "actual");
    f.finish();
    assert_eq!(f.merges.borrow().len(), 1);
    assert_eq!(f.driver().report(ticket).unwrap().phase, Phase::Deployed);
    let opened = f.load().unwrap().active;
    assert_eq!(opened.manifest.commit, "actual");
    assert_eq!(opened.build.commit, "actual");
    assert_eq!(opened.generation, checked.intent.unwrap().generation);
}

#[test]
fn crashes_read_back_the_merged_tree_and_real_pointer_before_releasing_fifo() {
    for point in [
        Stop::BeforeMerge,
        Stop::AfterMerge,
        Stop::BeforePointer,
        Stop::AfterPointer,
    ] {
        let f = Fixture::new();
        let ticket = f.next();
        f.verified();
        f.propose(3, 3, "later");
        let later = f.driver().enqueue(3).unwrap();
        f.stop.set(point);
        let _lost = f.driver().step();
        assert_eq!(f.driver().report(ticket).unwrap().phase, Phase::Verified);
        assert_eq!(f.driver().report(later).unwrap().phase, Phase::Queued);
        f.finish();
        assert_eq!(f.merges.borrow().len(), 1);
        assert_eq!(f.published.borrow().len(), 2);
        assert_eq!(f.driver().report(later).unwrap().phase, Phase::Queued);
        assert_eq!(f.driver().report(ticket).unwrap().phase, Phase::Deployed);
    }
}

#[test]
fn a_new_batch_during_merge_requires_catchup_and_failing_checks_after_merge_never_skip() {
    let f = Fixture::new();
    f.next();
    f.verified();
    f.stop.set(Stop::Advanced);
    assert!(f.driver().step().is_err()); // Both the open and the old journal CAS lost.
    assert_eq!(f.published.borrow().len(), 1);
    assert_eq!(f.step().phase, Phase::Checking);
    f.stop.set(Stop::Data);
    let held = f.step();
    assert_eq!(held.phase, Phase::Checking);
    assert_eq!(held.diagnostic.as_deref(), Some("Violation"));
    assert!(held.intent.is_some());
    f.finish();
    assert_eq!(f.merges.borrow().len(), 1);
    assert_eq!(f.checks.get(), 3);
    assert_eq!(f.load().unwrap().active.run_id, "check2");
}

#[test]
fn a_stale_measurement_or_busy_writer_retries_the_same_candidate() {
    let f = Fixture::new();
    let ticket = f.next();
    f.stop.set(Stop::Busy);
    assert_eq!(f.step().phase, Phase::Checking);
    let initial = f.verified().intent.unwrap();
    f.stop.set(Stop::Stale);
    assert_eq!(f.step().phase, Phase::Checking);
    assert!(f.merges.borrow().is_empty());
    f.finish();
    assert_eq!(f.driver().report(ticket).unwrap().intent.unwrap(), initial);
    assert_eq!(f.checks.get(), 2);
}

#[test]
fn changed_head_abandons_partial_writes_and_burns_the_occupied_slot() {
    let f = Fixture::new();
    f.next();
    f.verified();
    f.proposed.borrow_mut().get_mut(&2).unwrap().0.head = "revised".into();
    assert_eq!(f.step().phase, Phase::Queued);
    assert_eq!(f.step().phase, Phase::Preparing);
    assert_eq!(f.step().phase, Phase::Rejected);
    assert!(f.merges.borrow().is_empty());
    f.propose(2, 3, "corrected");
    f.driver().enqueue(2).unwrap();
    f.finish();
    assert_eq!(f.load().unwrap().layout, layout(3));
}

#[test]
fn changed_base_or_withdrawal_cannot_merge_the_old_commit() {
    for withdraw in [false, true] {
        let f = Fixture::new();
        f.next();
        f.verified();
        if withdraw {
            f.stop.set(Stop::Withdraw);
            assert!(f.step().diagnostic.is_some());
        } else {
            *f.main.borrow_mut() = build(9, "another");
            f.propose(2, 3, "replanned");
        }
        assert_eq!(f.step().phase, Phase::Queued);
        assert!(f.merges.borrow().is_empty());
        if withdraw {
            assert_eq!(f.step().phase, Phase::Rejected);
        } else {
            f.finish();
            assert_eq!(f.merges.borrow()[0].base.commit, "commit9");
        }
    }
}

#[test]
fn premerge_failures_leave_the_previous_release_and_no_success() {
    for point in [Stop::Project, Stop::Data, Stop::Invalid] {
        let f = Fixture::new();
        f.propose(2, 2, "new");
        f.driver().enqueue(2).unwrap();
        f.stop.set(point);
        assert_eq!(f.step().phase, Phase::Preparing);
        if point != Stop::Project {
            assert_eq!(f.step().phase, Phase::Checking);
        }
        assert_eq!(f.step().phase, Phase::Rejected);
        assert!(f.merges.borrow().is_empty());
        assert_eq!(f.published.borrow().len(), 1);
    }
}

#[test]
fn an_unconfirmed_main_holds_the_verified_intent_and_replays_undelivered_status() {
    let f = Fixture::new();
    f.propose(2, 2, "new");
    f.driver().enqueue(2).unwrap();
    f.stop.set(Stop::LostStatus);
    assert!(f.driver().step().is_err());
    assert_eq!(f.step().phase, Phase::Preparing);
    assert_eq!(f.step().phase, Phase::Checking);
    let expected = f.verified();
    f.stop.set(Stop::WrongTree);
    for _ in 0..2 {
        let report = f.step();
        assert_eq!(report.intent, expected.intent);
        assert_eq!(report.phase, Phase::Verified);
        assert!(report.diagnostic.is_some());
        assert_eq!(f.published.borrow().len(), 1);
    }
    *f.main.borrow_mut() = expected.proposal.unwrap().merge;
    f.finish();
    assert_eq!(f.merges.borrow().len(), 1);
    assert_eq!(
        f.events.borrow().last_key_value().unwrap().1.phase,
        Phase::Deployed
    );
}

#[test]
fn placement_rejects_aliases_archive_collisions_and_incompatible_sources() {
    let f = Fixture::new();
    let v = f.load().unwrap();
    let p = f.propose(2, 2, "new");
    let ok = spec(&p.merge, "next", layout(2));
    assert!(ok.clone().assign(&v, &p, "next").is_ok());
    let refuse = |s: Spec| assert!(s.assign(&v, &p, "next").is_err());
    refuse(spec(&p.merge, "next", layout(1)));
    for schema in ["DATA_1", "CONTROL", "RAW", "READ_2"] {
        let mut s = ok.clone();
        s.layout.runs_schema = Some(schema.into());
        refuse(s);
    }
    for scan in [
        address("DATA_2", "INPUT"),
        address("OTHER.READ_2", "INPUT"),
        address("DB.READ_1", "INPUT"),
        address("DB.READ_2", "OTHER"),
    ] {
        let mut s = ok.clone();
        s.manifest.bindings[0].physical = scan;
        refuse(s);
    }
    for table in ["INPUT_CHANGES", "INPUT__typeql_batches", "_TQ_RUNS"] {
        let mut s = ok.clone();
        let b = &mut s.manifest.bindings[1];
        b.address = address("DB.DATA_2", table);
        b.physical = address("READ_2", table);
        s.request.targets.insert(b.name.clone(), b.address.clone());
        s.definitions.get_mut(&b.name).unwrap().address = b.address.clone();
        refuse(s);
    }
    let mut s = ok.clone();
    s.definitions.get_mut("dwh.Input").unwrap().domain = "breaking".into();
    refuse(s);
    let mut s = ok;
    s.definitions.get_mut("dwh.Input").unwrap().input = Some(address("RAW", "NEW"));
    refuse(s);
}

#[test]
fn a_regressing_source_never_allows_the_checked_merge() {
    let f = Fixture::new();
    f.batch();
    f.next();
    f.verified();
    f.state.borrow_mut().inputs.insert("RAW.CHANGES".into(), 1);
    let status = f.step();
    assert_eq!(status.phase, Phase::Verified);
    assert!(status.diagnostic.unwrap().contains("backwards"));
    assert!(f.merges.borrow().is_empty());
}

#[test]
fn post_commit_confirmation_uses_the_opening_even_when_more_data_arrived() {
    let f = Fixture::new();
    f.next();
    f.verified();
    f.stop.set(Stop::AfterPointer);
    let _lost = f.driver().step();
    f.batch();
    let confirmed = f.step();
    assert_eq!(confirmed.phase, Phase::Deployed);
    assert_eq!(confirmed.intent.unwrap().inputs["RAW.CHANGES"], 1);
    assert_eq!(f.checks.get(), 1);
    assert_eq!(f.published.borrow().len(), 2);
}

/// The opened release, its position and the main branch stay as they are,
/// whether the definitions or the rows refuse the new reading.
#[test]
fn another_meaning_of_accepted_rows_never_opens_through_the_driver() {
    for (change, writes) in [("family", 0), ("order", 1)] {
        let f = Fixture::new();
        f.batch();
        let active = f.state.borrow().active.clone();
        let inputs = f.state.borrow().inputs.clone();
        f.redecoded.set(Some(change));
        f.stop.set(Stop::Meaning);
        f.propose(2, 2, "new");
        f.driver().enqueue(2).unwrap();
        let mut reports = vec![];
        for _ in 0..4 {
            reports.extend(f.driver().step().unwrap());
        }
        let last = reports.last().unwrap();
        assert_eq!(last.phase, Phase::Rejected, "{reports:?}");
        assert!(last.diagnostic.as_ref().unwrap().contains("dwh.Input"), "{reports:?}");
        assert!(!reports.iter().any(|r| r.phase == Phase::Verified));
        assert_eq!((f.writes.get(), f.merges.borrow().len()), (writes, 0));
        assert_eq!(f.state.borrow().active, active);
        assert_eq!(f.state.borrow().inputs, inputs);
        assert_eq!(f.published.borrow().len(), 1);
        assert!(!f.state.borrow().queue.paused());
    }
}

#[test]
fn another_decoding_that_keeps_the_accepted_rows_opens() {
    let f = Fixture::new();
    f.redecoded.set(Some("order"));
    f.next();
    f.finish();
    assert_eq!(f.published.borrow().len(), 2);
}

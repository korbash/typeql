//! Offline controller tests share the persisted journal across restarts.
mod catalog;
mod opening;

use super::{
    api::{self, Change, Reply, Store},
    Build, Config, Result, Server,
};
use crate::{
    connectors::snowflake::{
        publish::{Fence, Input, Release, Status},
        reread::Difference,
        NO_COMMITTED_RUN,
    },
    release::Opened,
    server::deploy::snowflake::Layout,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use typeql_protocol::{
    read_manifest::ReadManifest,
    refresh::{
        fingerprint, AdapterRequest, AdapterResponse, Address, Counters, Migration, RefreshPlan,
        RefreshReceipt, ReleaseSnapshot, VERSION,
    },
};

#[derive(Default)]
struct Database {
    status_reads: usize,
    model: Option<opening::Model>,
    first_pr: bool,
    inspections: usize,
    move_on: Option<usize>,
    violations: u64,
    lagging: bool,
    revision: u64,
    status: Option<Status>,
    reader: Option<ReadManifest>,
    archive: Option<(RefreshPlan, RefreshReceipt)>,
    writes: usize,
    grants: usize,
    revocations: usize,
    offline: bool,
    recovery_offline: bool,
    lose_reply: bool,
    drop_pointer: bool,
    drop_evidence: bool,
    evidence: std::collections::BTreeMap<String, String>,
    /// The heads of the open slot and what the next one reads differently.
    accepted: Vec<RefreshReceipt>,
    differences: Vec<Difference>,
    compared: Vec<(Option<String>, Option<String>, u64)>,
}

#[derive(Default, Clone)]
struct Memory(Arc<Mutex<Database>>);

impl Memory {
    fn change(&self, edit: impl FnOnce(&mut Database)) {
        edit(&mut self.0.lock().unwrap());
    }
}

impl Store for Memory {
    fn ingest_heads(&self, runs: Option<&str>, targets: &[&str]) -> Result<Vec<RefreshReceipt>> {
        assert_eq!(runs, Some("ARCHIVE"));
        let db = self.0.lock().unwrap();
        if !db.accepted.is_empty() {
            assert_eq!(targets, ["dwh.Input"]);
            return Ok(db.accepted.clone());
        }
        assert_eq!(targets, ["shop.Events"]);
        Ok(vec![db
            .archive
            .as_ref()
            .ok_or("missing receipt")?
            .1
            .clone()])
    }

    fn status(&self) -> Result<(u64, Option<Status>)> {
        let mut db = self.0.lock().unwrap();
        db.status_reads += 1;
        if db.offline {
            return Err("unavailable".into());
        }
        let mut stored = db.status.clone();
        if let Some(status) = &mut stored {
            status.active = db.reader.clone();
        } else if db.reader.is_some() {
            return Err("orphaned pointer".into());
        }
        Ok((db.revision, stored))
    }

    fn check_record(&self, id: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().evidence.get(id).cloned())
    }

    fn upper_bounds(&self, _: u64) -> Result<std::collections::BTreeMap<String, u64>> {
        panic!("no scheduler in a writer transition")
    }

    fn apply(&self, revision: u64, next: &Status, change: Change<'_>) -> Result<Reply> {
        let mut db = self.0.lock().unwrap();
        if db.revision != revision || db.offline {
            return Err("stale: another commit".into());
        }
        assert_eq!(next.revision, db.revision + 1);
        let pending = db.status.as_ref().and_then(|s| s.fence.clone());
        match change {
            Change::Pin(slot, _) => {
                assert!(db.status.is_none());
                assert_eq!(next.candidate.as_ref(), Some(slot));
                assert_eq!(next.used, [slot.clone()]);
                assert!(next.current.is_none());
            }
            Change::Inputs => {
                assert!(pending.is_none() && next.inputs.values().all(|i| i.bootstrap))
            }
            Change::Grant(fence) => {
                assert!(pending.is_none());
                assert_eq!(fence.revision, revision + 1);
                assert_eq!(next.fence.as_ref(), Some(fence));
                db.grants += 1;
            }
            Change::End(fence, plan, outcome) => {
                assert_eq!(pending.as_ref(), Some(fence));
                assert_eq!(fence.operation.plan_id, plan.plan_id);
                assert_eq!(db.archive.as_ref().map(|(_, r)| r), outcome);
                assert!(next.fence.is_none());
                db.revocations += usize::from(outcome.is_none());
            }
            Change::Open(release, _) => {
                assert!(pending.is_none());
                assert_eq!(release.expected, db.reader.as_ref());
                assert_eq!(Some(release.generation), next.generation.as_deref());
                assert!(next.inputs.values().all(|i| !i.bootstrap));
                if !db.drop_pointer {
                    db.reader = Some(release.manifest.clone());
                }
            }
            Change::Check(id, body) => {
                if !db.drop_evidence {
                    assert!(db.evidence.insert(id.to_owned(), body.to_owned()).is_none());
                }
            }
            Change::Save => {
                let previous = db.status.as_ref().unwrap();
                let mut journal: Value = serde_json::from_str(&previous.journal).unwrap();
                assert!(journal.get("publish_queue").is_none());
                journal["publish_queue"] = json!(true);
                assert_eq!(
                    serde_json::from_str::<Value>(&next.journal).unwrap(),
                    journal
                );
            }
            Change::Abandon(_) => {
                panic!("unexpected control transition")
            }
        }
        db.status = Some(next.clone());
        db.revision += 1;
        if db.lose_reply {
            return Err("lost commit response".into());
        }
        Ok(Reply::Applied)
    }

    fn execute(&self, fence: &Fence, plan: &RefreshPlan) -> Result<RefreshReceipt> {
        let mut db = self.0.lock().unwrap();
        if db.status.as_ref().and_then(|s| s.fence.as_ref()) != Some(fence)
            || fence.operation.plan_id != plan.plan_id
            || db.archive.is_some()
        {
            return Err("revoked".into());
        }
        let receipt = receipt(plan);
        db.writes += 1;
        db.archive = Some((plan.clone(), receipt.clone()));
        if db.lose_reply {
            return Err("lost execute response".into());
        }
        Ok(receipt)
    }

    fn read(&self, request: AdapterRequest, runs: Option<&str>) -> Result<AdapterResponse> {
        assert_eq!(runs, Some("ARCHIVE"));
        if let AdapterRequest::InspectRelease(request) = request {
            return self.inspect_snapshot(request);
        }
        assert!(matches!(request, AdapterRequest::Recover(_)));
        let db = self.0.lock().unwrap();
        if db.offline || db.recovery_offline {
            return Err("unknown".into());
        }
        Ok(match db.archive.clone() {
            Some((plan, receipt)) => AdapterResponse::Recovered {
                plan: Box::new(plan),
                receipt,
            },
            None => AdapterResponse::Error(NO_COMMITTED_RUN.into()),
        })
    }
}

struct Fixture {
    config: Config,
    db: Memory,
    build: Build,
    generation: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(path) = self.config.snowflake_owner.as_ref() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Fixture {
    fn new() -> Self {
        let owner =
            std::env::temp_dir().join(format!("typeql-owner-{}.json", uuid::Uuid::new_v4()));
        let config: Config = serde_json::from_value(json!({
            "profile":"snowflake", "project":"test",
            "scope":{"connection":"private","role":"writer","policy":"internal"},
            "read_scope":{"connection":"client","role":"reader","policy":"restricted"},
            "repository":"/exports/main", "journal":"/control/local", "adapter":"/control/adapter",
            "listen":"127.0.0.1:0", "snowflake_owner":owner,
            "snowflake":[{"database":"SANDBOX","control":"META","source":"RAW",
                "writer":"DATA","reader":"READ","runs_schema":"ARCHIVE"}]
        }))
        .unwrap();
        let db = Memory::default();
        db.change(|d| d.lose_reply = true);
        let build = Build {
            commit: "approved".into(),
            tree: "tree".into(),
            sdk: "sdk".into(),
            build_id: "saved".into(),
        };
        let mut fixture = Self {
            config,
            db,
            build,
            generation: String::new(),
        };
        let server = fixture.server();
        fixture.generation = server.initialize().unwrap()["generation"]
            .as_str()
            .unwrap()
            .into();
        assert_eq!(fixture.generation.len(), 32);
        let (revision, mut pinned) = server.initialized().unwrap();
        pinned.pinned = Some(fixture.build.clone());
        pinned.bind(&[fixture.input(None)]).unwrap();
        assert!(server.commit(revision, &pinned, Change::Inputs).unwrap());
        fixture
    }

    fn layout(&self) -> &Layout {
        &self.config.snowflake.as_ref().unwrap()[0]
    }

    fn server(&self) -> Server<Memory> {
        Server::with(&self.config, self.layout().clone(), self.db.clone())
    }

    fn input(&self, release: Option<&str>) -> Input {
        let address = Address {
            database: "RAW".into(),
            table: "SOURCE".into(),
        };
        Input {
            generation: fingerprint(&address),
            address,
            bootstrap: release.is_none(),
            contract: release.unwrap_or(&self.build.build_id).into(),
            plan_id: "c".repeat(64),
            target: "shop.Events".into(),
        }
    }

    fn plan(&self) -> RefreshPlan {
        let mut operation: RefreshPlan = serde_json::from_value(json!({
            "version":VERSION,"compiler":typeql_core::ENGINE_HASH,"plan_id":"",
            "definition":{
                "target":"shop.Events","domain":"event_domain","contract":"event_contract",
                "address":{"database":"DATA","table":"EVENTS"},"key":["EVENT_ID"],
                "slots":[{"name":"EVENT_ID","ty":"int","formula":"event_id","nullable":false}],
                "mode":"full"},
            "request":{
                "target":"shop.Events","scope":self.config.scope,"dialect":"snowflake",
                "full":false,"reset":false,
                "discovery":{"version":VERSION,"plan_id":"static","scope":self.config.scope,
                    "capabilities":{"transactions":true,"atomic_switch":false,"pinned_reads":true,
                        "consistent_inputs":true},"intervals":[],"pin":"initial_cut","now":100}
            },
            "reads":[],"check_reads":[],"migration":Migration::default(),
            "mode":"full","action":"initial",
            "jobs":[{"id":"events","role":{"patch":{"batch":null}},"sql":"SELECT 81"}],
            "diagnostics":[],"estimates":{}
        }))
        .unwrap();
        operation.seal();
        operation.validate().unwrap();
        operation
    }

    fn begin(&self) -> (Fence, RefreshPlan) {
        let plan = self.plan();
        let grant = self
            .server()
            .dispatch(&self.build, &self.generation, None, &plan)
            .unwrap();
        (grant, plan)
    }

    fn owner(&self) -> Value {
        json!([{"layout":self.layout(),"generation":self.generation,"bindings":[{
            "writer":{"database":"DATA","table":"EVENTS"},
            "reader":{"database":"READ","table":"EVENTS"},"history_registry":false
        }]}])
    }

    fn write_owner(&self, owner: Value) {
        std::fs::write(
            self.config.snowflake_owner.as_ref().unwrap(),
            owner.to_string(),
        )
        .unwrap();
    }

    fn manifest(&self) -> ReadManifest {
        serde_json::from_value(json!({
            "version":typeql_protocol::read_manifest::VERSION, "sdk":typeql_core::ENGINE_HASH,
            "scope":self.config.read_scope, "profile":"snowflake","release":self.generation,
            "commit":self.build.commit,
            "bindings":[{"name":"shop.Events","address":{"database":"DATA","table":"EVENTS"},
                "physical":{"database":"READ","table":"EVENTS"},"managed":true,
                "definition":"events","population":"events","equations":{}}]
        }))
        .unwrap()
    }

    fn open(&self) -> Result<()> {
        self.open_head(receipt(&self.plan()))
    }

    fn open_head(&self, head: RefreshReceipt) -> Result<()> {
        let server = self.server();
        let (revision, mut next) = server.initialized()?;
        let manifest = self.manifest();
        let snapshot = ReleaseSnapshot {
            version: VERSION,
            request_id: "request".into(),
            scope: self.config.scope.clone(),
            pin: "pin".into(),
            heads: vec![head],
            publications: vec![],
        };
        next.active = Some(Opened {
            build: self.build.clone(),
            generation: self.generation.clone(),
            manifest: manifest.clone(),
            slice_id: fingerprint(&snapshot),
            snapshot,
            run_id: "verified".into(),
        });
        next.pinned = None;
        next.retain_owner(&self.config)?;
        next.bind(&[self.input(Some(&manifest.release))])?;
        let release = Release {
            manifest: &manifest,
            expected: None,
            generation: &self.generation,
        };
        if !server.commit(
            revision,
            &next,
            Change::Open(release, &next.active.as_ref().unwrap().snapshot),
        )? {
            return Err("unexpected conflict".into());
        }
        Ok(())
    }
}

fn receipt(plan: &RefreshPlan) -> RefreshReceipt {
    let output: RefreshReceipt = serde_json::from_value(json!({
        "version":VERSION, "scope":plan.request.scope, "definition":plan.definition,
        "plan_id":plan.plan_id, "publication":{
            "address":plan.definition.address, "generation":"events", "version":1},
        "positions":[],"ancestors":[],"breaking":false,"completed_at":105,
        "results":[{"id":"events","rows":0}], "counters":Counters::default()
    }))
    .unwrap();
    plan.accept(&output).unwrap();
    output
}

#[test]
fn restart_recovers_the_exact_grant_after_a_lost_reply() {
    let f = Fixture::new();
    let (fence, plan) = f.begin();
    assert!(f.db.execute(&fence, &plan).is_err());
    let restarted = f.server();
    assert!(restarted.initialize().is_err());
    assert!(restarted
        .dispatch(&f.build, &f.generation, None, &plan)
        .is_err());
    restarted.reconcile().unwrap();
    restarted.reconcile().unwrap();
    let recovered = f
        .server()
        .settle(&fence, &plan, Err("reply lost".into()))
        .unwrap();
    assert_eq!(recovered, receipt(&plan));
    let (_, record) = restarted.initialized().unwrap();
    assert!(record.operation.is_none());
    assert_eq!(record.completed.unwrap().attempt, fence.operation.id);
    assert!(f.db.execute(&fence, &plan).is_err());
    f.db.change(|d| assert_eq!((d.grants, d.writes, d.revocations), (1, 1, 0)));
}

#[test]
fn only_confirmed_absence_can_revoke_an_unanswered_grant() {
    let f = Fixture::new();
    let (fence, plan) = f.begin();
    f.db.change(|d| d.offline = true);
    assert!(f.server().reconcile().is_err());
    f.db.change(|d| {
        assert_eq!(d.status.as_ref().unwrap().fence.as_ref(), Some(&fence));
        d.offline = false;
    });
    f.server().reconcile().unwrap();
    assert!(f.db.execute(&fence, &plan).is_err());
    assert!(f
        .server()
        .settle(&fence, &plan, Ok(receipt(&plan)))
        .is_err());
    let (retry, _) = f.begin();
    assert_ne!(retry.operation.id, fence.operation.id);
    assert!(f.db.execute(&fence, &plan).is_err());
    let sent = f.db.execute(&retry, &plan);
    assert_eq!(
        f.server().settle(&retry, &plan, sent).unwrap(),
        receipt(&plan)
    );
    f.db.change(|d| assert_eq!((d.grants, d.writes, d.revocations), (2, 1, 1)));
}

#[test]
fn a_different_plan_or_receipt_never_confirms_this_attempt() {
    let f = Fixture::new();
    let (fence, plan) = f.begin();
    let mut other = plan.clone();
    other.jobs[0].sql = "SELECT 82".into();
    other.seal();
    f.db.change(|d| d.archive = Some((other.clone(), receipt(&other))));
    assert!(f.server().reconcile().is_err());
    let mut wrong = receipt(&plan);
    wrong.plan_id = other.plan_id;
    f.db.change(|d| d.archive = Some((plan.clone(), wrong.clone())));
    assert!(f.server().reconcile().is_err());
    f.db.change(|d| {
        assert_eq!(d.status.as_ref().unwrap().fence.as_ref(), Some(&fence));
        d.archive = Some((plan.clone(), receipt(&plan)));
    });
    assert!(f.server().settle(&fence, &plan, Ok(wrong)).is_err());
}

#[test]
fn reject_status_that_matches_the_journal_text_only() {
    let f = Fixture::new();
    let _ = f.begin();
    let (_, saved) = f.db.status().unwrap();
    let saved = saved.unwrap();
    let edits: [fn(&mut Status); 8] = [
        |s| s.inputs.clear(),
        |s| s.generation = Some("foreign".into()),
        |s| s.used.clear(),
        |s| s.candidate = None,
        |s| s.fence = None,
        |s| s.fence.as_mut().unwrap().revision -= 1,
        |s| s.fence.as_mut().unwrap().operation.plan_id = "0".repeat(64),
        |s| s.fence.as_mut().unwrap().operation.runs_schema = None,
    ];
    for edit in edits {
        let mut changed = saved.clone();
        edit(&mut changed);
        f.db.change(|d| d.status = Some(changed));
        assert!(f.server().initialized().is_err());
        assert!(f.server().reconcile().is_err());
    }
}

#[test]
fn operator_reloads_ingest_from_the_active_archive_even_when_the_journal_did_not_advance() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner[0]["bindings"][0]["history_registry"] = json!(true);
    f.write_owner(owner);
    let plan = f.plan();
    let mut head = receipt(&plan);
    head.definition.mode = typeql_protocol::refresh::Mode::Ingest;
    head.definition.input = Some(f.input(None).address);
    head.definition.history = Some(
        serde_json::from_value(json!({
            "identity":"events","key":["EVENT_ID"],"revision":"R","version":"V","generation":"G",
            "batch_id":"B","branches":{"-1":{},"1":{}},"branch_formulas":{"-1":{},"1":{}},
            "decoding":"in declaration order"
        }))
        .unwrap(),
    );
    f.open_head(head.clone()).unwrap();
    f.db.change(|db| db.archive = Some((plan.clone(), head.clone())));
    let first = f.server().status().unwrap();
    assert_eq!(first["tasks"][0]["plan_id"], head.plan_id);
    head.plan_id = "d".repeat(64);
    head.completed_at += 50;
    head.publication.version = 2;
    f.db.change(|db| db.archive = Some((plan.clone(), head.clone())));
    for _ in 0..2 {
        let current = f.server().status().unwrap();
        assert_eq!(current["revision"], first["revision"]);
        assert_eq!(current["tasks"][0]["plan_id"], head.plan_id);
        assert_eq!(current["tasks"][0]["completed_at"], head.completed_at);
    }
    head.definition.contract = "different".into();
    f.db.change(|db| db.archive = Some((plan, head)));
    assert!(f.server().status().is_err());
}

#[test]
fn a_lost_open_reply_needs_the_actual_reader_pointer_and_complete_mapping() {
    let f = Fixture::new();
    f.write_owner(f.owner());
    f.db.change(|d| d.drop_pointer = true);
    assert!(f.open().is_err());
    assert!(f.server().initialized().is_err());

    let f = Fixture::new();
    f.write_owner(f.owner());
    f.open().unwrap();
    let (_, active) = f.server().initialized().unwrap();
    assert_eq!(active.active.unwrap().manifest.release, f.generation);
    f.db.change(|d| d.reader.as_mut().unwrap().bindings[0].physical.table = "OTHER".into());
    assert!(f.server().initialized().is_err());
}

#[test]
fn server_requires_owner_evidence_for_every_managed_reader_address() {
    let f = Fixture::new();
    assert!(f.open().is_err());
    let edits: [fn(&mut Value); 6] = [
        |v| v[0]["bindings"] = json!([]),
        |v| v[0]["bindings"][0]["history_registry"] = json!(true),
        |v| v[0]["bindings"][0]["writer"]["database"] = json!("OTHER.DATA"),
        |v| v[0]["bindings"][0]["reader"]["table"] = json!("OTHER"),
        |v| v[0]["layout"]["reader"] = json!("FOREIGN"),
        |v| v[0]["generation"] = json!("another"),
    ];
    for edit in edits {
        let mut owner = f.owner();
        edit(&mut owner);
        f.write_owner(owner);
        assert!(f.open().is_err());
    }
    f.write_owner(f.owner());
    f.open().unwrap();
    f.write_owner(json!([]));
    assert!(f.server().initialized().is_err());
}

#[test]
fn a_stale_build_or_foreign_slot_never_gets_a_grant() {
    let f = Fixture::new();
    let mut build = f.build.clone();
    build.commit = "unreviewed".into();
    let plan = f.plan();
    let server = f.server();
    assert!(server.dispatch(&build, &f.generation, None, &plan).is_err());
    assert!(server.dispatch(&f.build, "other", None, &plan).is_err());
    for schema in ["RAW", "META", "READ", "OTHER.DATA"] {
        let mut changed = plan.clone();
        changed.definition.address.database = schema.into();
        changed.seal();
        assert!(api::validate(&f.config, f.layout(), &changed).is_err());
        assert!(server
            .dispatch(&f.build, &f.generation, None, &changed)
            .is_err());
    }
    f.db.change(|d| assert_eq!(d.grants, 0));
}

#[test]
fn production_needs_its_own_layout_mode_and_exact_owner_mapping() {
    let mut f = Fixture::new();
    let id = "f".repeat(32);
    let slot = json!({"input":{"database":"SOURCE","schema":"RAW"},"models":{"database":"SERVING","schema":"DATA"},"tech":{"database":"SANDBOX","schema":"META"},"slot":id});
    f.config.snowflake = Some(vec![serde_json::from_value(slot.clone()).unwrap()]);
    let vars = |key: &str| match key {
        super::MODE => Some("production".into()),
        "SNOWFLAKE_DATABASE" => Some("SANDBOX".into()),
        "SNOWFLAKE_SCHEMA" => Some("META".into()),
        "TYPEQL_REFRESH_BATCHES" => Some("SOURCE.RAW.BATCHES".into()),
        _ => None,
    };
    let schema = super::authority::admit(&f.config, vars).unwrap();
    assert_eq!(serde_json::to_value(&schema).unwrap(), slot);
    let mut request = typeql_protocol::refresh::ReleaseRequest {
        version: VERSION,
        dialect: "snowflake".into(),
        compiler: typeql_core::ENGINE_HASH.into(),
        build: "tree".into(),
        scope: f.config.scope.clone(),
        targets: [(
            "shop.Events".into(),
            Address {
                database: "SERVING.DATA".into(),
                table: "EVENTS".into(),
            },
        )]
        .into(),
        ordinary: [Address {
            database: "SOURCE.RAW".into(),
            table: "INCOMING".into(),
        }]
        .into(),
    };
    let layouts = std::slice::from_ref(&schema);
    assert_eq!(
        super::deploy::for_release(layouts, &request, &id).unwrap(),
        &schema
    );
    request.ordinary.insert(Address {
        database: "UNRELATED.RAW".into(),
        table: "OLD".into(),
    });
    assert!(super::deploy::placement(layouts, &request)
        .unwrap_err()
        .contains("ordinary binding UNRELATED.RAW.OLD"));
    assert!(super::authority::admit(&f.config, |k| if k == super::MODE {
        Some("test".into())
    } else {
        vars(k)
    })
    .is_err());
    let mut manifest = f.manifest();
    manifest.release = id.clone();
    let binding = &mut manifest.bindings[0];
    binding.address.database = "SERVING.DATA".into();
    binding.physical = Address {
        database: "SANDBOX.META".into(),
        table: format!("TQ_{id}__EVENTS"),
    };
    let mut def = f.plan().definition;
    def.address = binding.address.clone();
    let definitions = std::collections::BTreeMap::from([(binding.name.clone(), def)]);
    let owner = json!([{"layout":slot,"generation":id,"bindings":[{
        "writer":binding.address,"reader":binding.physical,"history_registry":false
    }]}]);
    f.write_owner(owner.clone());
    super::authority::authorize(&f.config, &schema, &manifest, &definitions).unwrap();
    let mut wrong = owner;
    wrong[0]["bindings"][0]["reader"]["table"] = json!("EVENTS");
    f.write_owner(wrong);
    assert!(super::authority::authorize(&f.config, &schema, &manifest, &definitions).is_err());
}

#[test]
fn the_profile_rejects_an_implicit_or_mismatched_target() {
    let f = Fixture::new();
    let env = |name: &str| match name {
        super::MODE => Some("test".into()),
        "SNOWFLAKE_DATABASE" => Some("SANDBOX".into()),
        "SNOWFLAKE_SCHEMA" => Some("META".into()),
        "TYPEQL_REFRESH_BATCHES" => Some("SANDBOX.RAW.BATCHES".into()),
        _ => None,
    };
    assert_eq!(
        super::authority::admit(&f.config, env).unwrap(),
        *f.layout()
    );
    for name in [
        super::MODE,
        "SNOWFLAKE_DATABASE",
        "SNOWFLAKE_SCHEMA",
        "TYPEQL_REFRESH_BATCHES",
    ] {
        assert!(super::authority::admit(&f.config, |key| if key == name {
            None
        } else {
            env(key)
        })
        .is_err());
    }
    let mut config = f.config.clone();
    config.read_scope.as_mut().unwrap().role = config.scope.role.to_ascii_uppercase();
    assert!(super::authority::admit(&config, env).is_err());
    let mut config = f.config.clone();
    config.snowflake_owner = None;
    assert!(super::authority::admit(&config, env).is_err());
}

#[test]
fn opening_the_same_build_supersedes_a_bootstrap_job() {
    let f = Fixture::new();
    f.write_owner(f.owner());
    f.open().unwrap();
    let prior = f.server();
    let plan = f.plan();
    assert!(prior
        .dispatch(&f.build, &f.generation, None, &plan)
        .is_err());
    assert!(prior
        .dispatch(&f.build, &f.generation, Some("foreign"), &plan)
        .is_err());
    let grant = prior
        .dispatch(&f.build, &f.generation, Some(&f.generation), &plan)
        .unwrap();
    let reply = f.db.execute(&grant, &plan);
    assert_eq!(prior.settle(&grant, &plan, reply).unwrap(), receipt(&plan));
    f.db.change(|db| assert_eq!((db.grants, db.writes), (1, 1)));
}

#[test]
fn a_check_acknowledgement_needs_the_private_archive_too() {
    let f = Fixture::new();
    let server = f.server();
    let (revision, record) = server.initialized().unwrap();
    // Model a response lost after the durable transition.
    let check = Change::Check("first", "verified");
    assert!(server.commit(revision, &record, check).unwrap());
    f.db.change(|db| db.drop_evidence = true);
    let (revision, record) = server.initialized().unwrap();
    // Even the exact expected journal would be insufficient on its own.
    let check = Change::Check("second", "verified");
    assert!(server.commit(revision, &record, check).is_err());
}

#[test]
fn placement_rejects_managed_and_ordinary_names_from_other_slots() {
    let f = Fixture::new();
    let layouts = f.config.snowflake.as_deref().unwrap();
    let mut request = typeql_protocol::refresh::ReleaseRequest {
        version: VERSION,
        dialect: "snowflake".into(),
        compiler: typeql_core::ENGINE_HASH.into(),
        build: f.build.build_id.clone(),
        scope: f.config.scope.clone(),
        targets: [("shop.Events".into(), f.plan().definition.address)].into(),
        ordinary: Default::default(),
    };
    assert_eq!(
        super::deploy::placement(layouts, &request).unwrap(),
        f.layout()
    );
    request.ordinary.insert(Address {
        database: "READ".into(),
        table: "prior".into(),
    });
    assert!(super::deploy::placement(layouts, &request).is_err());
    request.ordinary.clear();
    for table in ["EVENTS_CHANGES", "EVENTS__typeql_batches", "_TQ_RUNS"] {
        request.targets.insert(
            "shop.Alias".into(),
            Address {
                database: "SANDBOX.DATA".into(),
                table: table.into(),
            },
        );
        assert!(super::deploy::placement(layouts, &request).is_err());
    }
    request.targets.remove("shop.Alias");
    request.targets.insert(
        "shop.Foreign".into(),
        Address {
            database: "OTHER.DATA".into(),
            table: "t".into(),
        },
    );
    assert!(super::deploy::placement(layouts, &request).is_err());
}

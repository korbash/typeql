//! Offline checks with synthetic deliveries. Closures stand in for the
//! guarded adapter. Plans come from the saved compiler of a checkout model.
use super::*;
use crate::{
    server::{batches::status, BatchPublisher},
    workspace::Workspace,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use typeql_protocol::refresh::Address;

const REV: u64 = 17;
fn generation() -> String {
    fingerprint(&users())
}

fn users() -> Address {
    Address {
        database: "raw".into(),
        table: "USERS".into(),
    }
}

fn no_bindings(_: &Config, _: u64, _: &Status) -> Result<Bindings> {
    panic!("a replay or early refusal must not load the current build")
}

fn configured(profile: &str) -> Config {
    serde_json::from_value(json!({
        "project": "store", "profile": profile,
        "scope": {"connection": "snowflake", "role": "writer", "policy": "all"},
        "repository": "/nonexistent/main.json", "journal": "/nonexistent/journal.sqlite",
        "adapter": "/nonexistent/adapter", "listen": "127.0.0.1:0"
    }))
    .unwrap()
}

fn loader_body(source: &str, generation: &str) -> Value {
    json!({
        "source": source, "generation": generation, "batch_id": 1, "rows": 2
    })
}

fn loader_request(source: &str, generation: &str) -> PublishRequest {
    let body = loader_body(source, generation).to_string();
    PublishRequest::parse(body.as_bytes()).unwrap()
}

/// Early refusals and replays never resolve a model.
fn unused(_: &Config, _: &Build) -> Result<Arc<ModelBuilder>> {
    panic!("no model may be resolved here")
}

/// The registry row that the adapter reads back, with the server's time.
fn receipt(delivery: &Request<'_>) -> Batch {
    let d = delivery.delivery;
    Batch::registered(&users(), d.batch_id, d.breaking, 20, 123_000_000, d.rows)
}

fn outcome(reply: &PublishReply) -> (u16, Value) {
    (status(reply), json!(reply))
}

#[test]
fn a_replay_forwards_the_request_and_skips_controller_and_model() {
    let request = loader_request("raw.USERS", &generation());
    let reply = respond(
        &configured("snowflake"),
        &unused,
        &request,
        no_bindings,
        |delivery, _| {
            assert_eq!(delivery.project, "store");
            assert_eq!(delivery.delivery, &request);
            Ok(receipt(delivery))
        },
    );
    let (http, json) = outcome(&reply);
    assert_eq!(
        (http, &json),
        (
            200,
            &json!({
                "status": "published", "source": "raw.USERS", "generation": generation(),
                "batch_id": 1, "breaking": false, "rows": 2,
                "published_at": "1970-01-01T00:00:20.123000000Z"
            })
        )
    );
    assert_eq!(serde_json::from_value::<PublishReply>(json).unwrap(), reply);
}

#[test]
fn sqlite_generation_is_not_a_snowflake_fingerprint() {
    let reply = respond(
        &configured("snowflake"),
        &unused,
        &loader_request("raw.USERS", "initial"),
        no_bindings,
        |_, _| panic!("the adapter must not receive another generation"),
    );
    assert_eq!(outcome(&reply), (409, json!({"status": "conflict"})));
}

#[test]
fn other_profiles_never_reach_the_snowflake_adapter() {
    let reply = respond(
        &configured("sqlite"),
        &unused,
        &loader_request("raw.USERS", &generation()),
        no_bindings,
        |_, _| panic!("a SQLite server must not reach the Snowflake adapter"),
    );
    assert_eq!(outcome(&reply), (503, json!({"status": "unavailable"})));
}

#[test]
fn the_http_publisher_routes_snowflake_after_parsing_and_authorization() {
    let publisher = super::super::Publisher {
        families: Default::default(),
        config: configured("snowflake"),
        resolve: Box::new(unused),
    };
    let sources = ["raw.USERS".to_owned()];
    let body = loader_body("raw.USERS", "g2").to_string();
    // The SQLite branch answers 503 for this profile, so 409 proves routing.
    let conflict = publisher.publish(&sources, body.as_bytes());
    assert_eq!(conflict, (409, json!({"status": "conflict"})));
    let forbidden = publisher.publish(&[], body.as_bytes());
    assert_eq!(forbidden, (403, json!({"status": "forbidden"})));
    let invalid = publisher.publish(&sources, b"{}");
    assert_eq!(invalid, (400, json!({"status": "invalid"})));
}

#[test]
fn adapter_refusals_keep_their_reasons_private() {
    let request = loader_request("raw.USERS", &generation());
    let rejected = |violations: Value| {
        json!({"status": "rejected", "reason":"rejected","source": "raw.USERS", "generation": generation(),
               "batch_id": 1, "violations": violations})
    };
    let row = json!({"error": "misfit", "version": 9, "id": [17], "revision": 3, "path": "buyer"});
    for (error, expected) in [
        (PublishError::Conflict, (409, json!({"status": "conflict"}))),
        (
            PublishError::Unavailable,
            (503, json!({"status": "unavailable"})),
        ),
        (
            PublishError::Rejected,
            (
                422,
                rejected(json!([{"error": INVALID}])),
            ),
        ),
        (
            PublishError::Row(serde_json::from_value(row.clone()).unwrap()),
            (422, rejected(json!([row]))),
        ),
    ] {
        let reply = respond(
            &configured("snowflake"),
            &unused,
            &request,
            no_bindings,
            |_, _| Err(error),
        );
        assert_eq!(outcome(&reply), expected);
    }
}

#[test]
fn a_receipt_that_differs_from_the_request_is_never_acknowledged() {
    let request = loader_request("raw.USERS", &generation());
    let edits: [(fn(&mut Batch), u16); 4] = [
        (|b: &mut Batch| b.rows = 3, 409),
        (|b: &mut Batch| b.breaking = true, 409),
        (|b: &mut Batch| b.batch_id = 2, 409),
        (|b: &mut Batch| b.published_at = u64::MAX, 503),
    ];
    for (edit, code) in edits {
        let reply = respond(
            &configured("snowflake"),
            &unused,
            &request,
            no_bindings,
            |delivery, _| {
                let mut batch = receipt(delivery);
                edit(&mut batch);
                Ok(batch)
            },
        );
        assert_eq!(status(&reply), code);
    }
}

/// The SQLite publication model with its input and output databases as
/// parameters.
fn history_model(raw: &str, dwh: &str) -> String {
    format!(
        r#"
local history = tq.namespace("history")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
local family = tq.history{{id=tq.Integer, revision=tq.Integer}}
local V = family(1)
V:declare("name",tq.String)
history.User = tq.one_of{{V, family("deleted")}}
local U = history.User
local t = U:materialized_as {{database="{dwh}", table="USER_HISTORY",
    changes = {{input = {{database = "{raw}", table = "USERS"}}}}}}
t.id=U.key.id.key[1]
t.revision=U.revision
t.VERSION=U.version
t.GENERATION=U.batch.generation
t.BATCH_ID=U.batch.batch_id
t.NAME=U.name
dwh.USER_HISTORY=t
"#
    )
}

/// A checkout model in its own project, retained when a test fails.
struct Checkout(PathBuf, Arc<ModelBuilder>);

impl Checkout {
    fn new(raw: &str, dwh: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("typeql-snowflake-batches-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library": sdk}).to_string(),
        )
        .unwrap();
        fs::write(root.join("model.lua"), history_model(raw, dwh)).unwrap();
        let model = ModelBuilder::owned(Workspace::load(&root).unwrap()).unwrap();
        Self(root, model)
    }

    fn build(&self, config: &Config) -> Build {
        Build {
            commit: "main1".into(),
            sdk: "checkout".into(),
            tree: "export".into(),
            build_id: release::request(config, &self.1, None).unwrap().build,
        }
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        self.1.shutdown();
        if std::thread::panicking() {
            eprintln!("Snowflake batches fixture retained at {}", self.0.display());
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn snapshot(input: &Input) -> Status {
    Status {
        revision: REV,
        runs_schema: None,
        current: None,
        active: None,
        candidate: None,
        used: vec![],
        predecessors: vec![],
        inputs: [(input.address.scan(), input.clone())].into(),
        journal: "pinned".into(),
        generation: None,
        release: None,
        fence: None,
    }
}

fn state(build: &Build, input: &Input, release: Option<&str>) -> Bindings {
    Bindings {
        revision: REV,
        build: build.clone(),
        release: release.map(str::to_owned),
        targets: release
            .iter()
            .map(|_| (input.address.scan(), input.target.clone()))
            .collect(),
        inputs: [(input.address.scan(), input.clone())].into(),
    }
}

fn changed(input: &Input, change: impl FnOnce(&mut Input)) -> Input {
    let mut copy = input.clone();
    change(&mut copy);
    copy
}

#[test]
fn inputs_pin_the_whole_build_and_only_a_pinned_input_supplies_plans() {
    let checkout = Checkout::new("raw", "dwh");
    let model = &checkout.1;
    let config = configured("snowflake");
    let build = checkout.build(&config);
    let resolve = |_: &Config, actual: &Build| -> Result<Arc<ModelBuilder>> {
        if *actual != build {
            return Err("server: untrusted build".into());
        }
        Ok(model.clone())
    };

    let bootstrap = inputs(&config, model, &build, None).unwrap();
    let [input] = bootstrap.as_slice() else {
        panic!("expected one history input, got {bootstrap:?}");
    };
    assert_eq!(input.address.scan(), "raw.USERS");
    assert_eq!(input.generation, generation());
    assert_eq!(input.generation, fingerprint(&input.address));
    assert_ne!(input.generation, fingerprint(&input.address.scan()));
    assert!(input.bootstrap);
    assert!(input.plan_id.len() == 64 && input.plan_id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(input.contract, build.build_id);

    let opened = inputs(&config, model, &build, Some("r1")).unwrap();
    let [reopened] = opened.as_slice() else {
        panic!("expected one history input, got {opened:?}");
    };
    assert!(!reopened.bootstrap);
    assert_eq!(
        (&reopened.address, &reopened.generation, &reopened.plan_id),
        (&input.address, &input.generation, &input.plan_id)
    );
    assert_eq!(reopened.contract, "r1");

    // No binding for a malformed release, a foreign or malformed build or
    // another profile.
    let long = "r".repeat(257);
    for release_id in ["", "r 1", "r1\n", "r1\"", long.as_str()] {
        let refused = inputs(&config, model, &build, Some(release_id));
        assert!(refused.is_err(), "{release_id:?}");
    }
    let mut foreign = build.clone();
    foreign.build_id = "other".into();
    let mut malformed = build.clone();
    malformed.commit = "main 1".into();
    for wrong in [&foreign, &malformed] {
        assert!(inputs(&config, model, wrong, None).is_err(), "{wrong:?}");
    }
    assert!(inputs(&configured("sqlite"), model, &build, None).is_err());

    // The adapter gets both the sealed proposal and its delivery compiler
    // from one guarded snapshot and one resolution of the attested build.
    let request = loader_request("raw.USERS", &generation());
    for (pinned, release_id) in [(input, None), (reopened, Some("r1"))] {
        let reply = respond(
            &config,
            &resolve,
            &request,
            |_, rev, checked| {
                assert_eq!(rev, REV);
                assert_eq!(checked, &snapshot(pinned));
                Ok(state(&build, pinned, release_id))
            },
            |delivery, planner| {
                let Proposal { plan, jobs, .. } = planner(REV, pinned, &snapshot(pinned)).unwrap();
                assert_eq!(plan.plan_id, pinned.plan_id);
                assert_eq!(plan.request.target, pinned.target);
                assert_eq!(plan.request.dialect, "snowflake");
                assert_eq!(plan.definition.input.as_ref(), Some(&pinned.address));
                assert!(plan.request.discovery.is_none());
                let batch = receipt(delivery);
                let checks = jobs(&plan, &pinned.generation, &batch).unwrap();
                assert!(!checks.jobs.is_empty());
                Ok(batch)
            },
        );
        assert_eq!(status(&reply), 200, "{pinned:?}");
    }

    let missing = changed(input, |i| i.target.clear());
    assert!(plan(
        &config,
        &unused,
        &state(&build, &missing, None),
        REV,
        &missing
    )
    .is_err());
    let mut previous = state(&build, reopened, Some("r1"));
    previous.targets.clear();
    assert!(plan(&config, &unused, &previous, REV, reopened).is_err());
    let mut changed_owner = state(&build, reopened, Some("r1"));
    changed_owner
        .targets
        .insert(reopened.address.scan(), "dwh.OTHER".into());
    assert!(plan(&config, &unused, &changed_owner, REV, reopened).is_err());

    // A forged proposal fails even if the journal and the callback both
    // contain the same forgery. An additional unbound source fails as well.
    let forged = [
        changed(input, |i| i.target = "dwh.OTHER".into()),
        changed(input, |i| i.bootstrap = false),
        changed(input, |i| i.generation = "0".repeat(64)),
        changed(input, |i| i.plan_id = "0".repeat(64)),
        changed(input, |i| {
            i.contract = serde_json::to_string(&(&build, None::<&str>)).unwrap()
        }),
        changed(input, |i| i.contract = "trusted".into()),
        changed(input, |i| i.address.table = "DEALS".into()),
        changed(reopened, |i| i.bootstrap = true),
    ];
    for forgery in &forged {
        let pinned = state(&build, forgery, None);
        assert!(plan(&config, &resolve, &pinned, REV, forgery).is_err());
    }
    let mut extra = state(&build, input, None);
    extra.inputs.insert("raw.DEALS".into(), input.clone());
    assert!(plan(&config, &resolve, &extra, REV, input).is_err());

    // A stale journal and disagreement with the requested supplier are
    // rejected before resolving any checkout, with a generic HTTP failure.
    for (actual, revision) in [(input, REV + 1), (reopened, REV)] {
        let reply = respond(
            &config,
            &unused,
            &request,
            |_, _, _| Ok(state(&build, input, None)),
            |delivery, planner| {
                planner(revision, actual, &snapshot(actual))
                    .map_err(|_| PublishError::Unavailable)?;
                Ok(receipt(delivery))
            },
        );
        assert_eq!(outcome(&reply), (503, json!({"status":"unavailable"})));
    }
}

/// Opt-in acceptance on a fresh disposable schema prepared as for the
/// docs/typeql-server-snowflake.md with the empty service tables and no row in `_TQ_GUARDS`, with
/// that document's server environment. It changes only the service state,
/// issues no DDL and publishes nothing, since an unguarded source is closed.
#[test]
#[ignore = "requires an explicitly provisioned disposable Snowflake schema"]
fn live_snowflake_pinned_inputs_keep_an_unguarded_source_closed() {
    use crate::connectors::snowflake::{publish as adapter, query};
    use std::env;
    let database = env::var("TYPEQL_REFRESH_TEST_DATABASE").expect("test database");
    let schema = env::var("TYPEQL_SERVER_TEST_SCHEMA").expect("test schema");
    assert!(
        !database.is_empty()
            && database
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    );
    assert!(schema
        .strip_prefix("TQ_SERVER_TEST_")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())));
    assert_eq!(env::var("SNOWFLAKE_DATABASE").unwrap(), database);
    assert_eq!(env::var("SNOWFLAKE_SCHEMA").unwrap(), schema);
    let mut config = configured("snowflake");
    config.project = schema.clone();
    config.scope = serde_json::from_str(&env::var("TYPEQL_REFRESH_SCOPE").unwrap()).unwrap();
    let checkout = Checkout::new(&schema, &schema);
    let model = &checkout.1;
    let build = checkout.build(&config);
    let resolve = |_: &Config, actual: &Build| -> Result<Arc<ModelBuilder>> {
        if *actual != build {
            return Err("server: untrusted build".into());
        }
        Ok(model.clone())
    };
    let (scope, project) = (&config.scope, config.project.as_str());
    assert_eq!(adapter::load(scope, project).unwrap(), (0, None));
    let pinned = inputs(&config, model, &build, None).unwrap();
    assert_eq!(pinned.len(), 1);
    adapter::save_with_inputs(scope, project, 0, "bootstrap", &pinned).unwrap();
    let state = (1, Some("bootstrap".to_owned()));
    assert_eq!(adapter::load(scope, project).unwrap(), state);
    let source = pinned[0].address.scan();
    for (generation, code) in [("g2", 409), (pinned[0].generation.as_str(), 503)] {
        let reply = respond(
            &config,
            &resolve,
            &loader_request(&source, generation),
            no_bindings,
            |delivery, planner| adapter::publish(scope, delivery, planner),
        );
        assert_eq!(status(&reply), code, "{generation}");
    }
    assert_eq!(adapter::load(scope, project).unwrap(), state);
    let logged = query("SELECT COUNT(*) FROM _TQ_BATCH_LOG").unwrap();
    assert_eq!(logged, [vec![Some("0".to_owned())]]);
}

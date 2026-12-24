//! Explicit live test on a dedicated, pre-provisioned S6 database. Only the
//! server's isolated role is used here. The owner provisions the registries,
//! grants and guard, then the restricted loader stages one user in SOURCE.USERS.
//! No private models, credentials or administrator commands in this fixture.
//!
//! Follow docs/typeql-server-snowflake.md with CONTROL as the service schema,
//! SOURCE.BATCHES as registry, and the OUTPUT tables for MODEL below. Use a
//! TQ_S6_<12 to 32 hex digits> database and its <database>_SERVER role with
//! policy "synthetic". Guard SOURCE.USERS with generation fingerprint(address).
//! The input has the columns of docs/history-input.md with a NUMBER(38,0) id.
//! The sole draft is a single version 1 row {"name": ...} for batch 1.
//! The live test retains the header and receipt so a rerun exercises recovery.
use super::*;
use crate::{
    model_builder::tests::Fixture,
    saved::{SavedReply, SavedRequest},
};
use std::env;

const MODEL: &str = r#"
local history = tq.namespace("history")
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local V1 = State(1)
V1:declare("name", tq.String)
history.User = tq.one_of{V1, State("deleted")}
local U = history.User
local users = U:materialized_as {
    database = "OUTPUT", table = "USER_HISTORY",
    changes = {input = {database = "SOURCE", table = "USERS"}},
}
users.id = U.key.id.key[1]
users.revision = U.revision
users.VERSION = U.version
users.GENERATION = U.batch.generation
users.BATCH_ID = U.batch.batch_id
users.NAME = U.name
dwh.USER_HISTORY = users
"#;

fn model() -> Fixture {
    let f = Fixture::new();
    let path = f.root.join("project.lua");
    std::fs::write(&path, MODEL).unwrap();
    f.model.did_save(&path).unwrap();
    f
}

fn plan(f: &Fixture, scope: &AccessScope, discovery: Option<Discovery>) -> RefreshPlan {
    let request = RefreshRequest {
        target: "dwh.USER_HISTORY".into(),
        dialect: "snowflake".into(),
        full: false,
        reset: false,
        scope: Some(scope.clone()),
        discovery,
    };
    let operation = SavedRequest::RefreshPlan {
        request: Box::new(request.clone()),
        base_only: false,
    };
    let SavedReply::RefreshPlan(plan) = f.model.execute_saved(operation, || false).unwrap() else {
        panic!("expected refresh plan")
    };
    plan.validate().unwrap();
    assert_eq!(plan.request, request);
    assert_eq!(plan.compiler, typeql_core::ENGINE_HASH);
    *plan
}

fn contract(f: &Fixture, scope: &AccessScope) -> Input {
    let proposal = plan(f, scope, None);
    assert_eq!(proposal.action, Action::Ingest);
    assert_eq!(proposal.definition.address.scan(), "OUTPUT.USER_HISTORY");
    let address = proposal.definition.input.unwrap();
    assert_eq!(address.scan(), "SOURCE.USERS");
    Input {
        generation: fingerprint(&address),
        address,
        contract: fingerprint(&MODEL),
        bootstrap: true,
        plan_id: proposal.plan_id,
        target: proposal.request.target,
    }
}

#[test]
fn guarded_snapshot_model_plans_offline() {
    let scope = AccessScope {
        connection: "s6".into(),
        role: "fixture".into(),
        policy: "synthetic".into(),
    };
    let f = model();
    assert_eq!(contract(&f, &scope), contract(&f, &scope));
}

fn test_scope() -> AccessScope {
    let db = env::var("TYPEQL_REFRESH_TEST_DATABASE").unwrap();
    let suffix = db.strip_prefix("TQ_S6_").expect("dedicated S6 database");
    assert!((12..=32).contains(&suffix.len()) && suffix.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(env::var("SNOWFLAKE_DATABASE").unwrap(), db);
    assert_eq!(env::var("SNOWFLAKE_SCHEMA").unwrap(), "CONTROL");
    assert_eq!(
        env::var("TYPEQL_REFRESH_BATCHES").unwrap(),
        "SOURCE.BATCHES"
    );
    let scope: AccessScope =
        serde_json::from_str(&env::var("TYPEQL_REFRESH_SCOPE").unwrap()).unwrap();
    assert_eq!(scope.role, format!("{db}_SERVER"));
    assert_eq!(scope.policy, "synthetic");
    scope
}

#[test]
#[ignore = "requires a dedicated Snowflake database, restricted server role and guarded draft"]
fn live_snowflake_guarded_snapshot() {
    let scope = test_scope();
    let f = model();
    let input = contract(&f, &scope);
    let source = input.address.scan();
    let project = "s6-guarded-snapshot";
    let (rev, old) = load(&scope, project).unwrap();
    if let Some(state) = old {
        assert_eq!(state, input.contract);
    } else {
        save_with_inputs(
            &scope,
            project,
            rev,
            &input.contract,
            std::slice::from_ref(&input),
        )
        .unwrap();
    }
    let delivery = PublishRequest {
        source: source.clone(),
        generation: input.generation.clone(),
        batch_id: 1,
        breaking: false,
        rows: 1,
    };
    let request = Request {
        project,
        delivery: &delivery,
    };
    let receipt = publish(&scope, &request, |_, p, _| {
        assert_eq!(p, &input);
        let model = f.model.clone();
        Ok(Proposal {
            checks: vec![],
            plan: plan(&f, &scope, None),
            jobs: Box::new(move |preview, generation, batch| {
                model.history_delivery(preview, generation, batch)
            }),
        })
    })
    .unwrap();
    assert_eq!(receipt.rows, 1);
    assert!(receipt.published_at > 0);
    let committed = load(&scope, project).unwrap();
    let repeat = || {
        publish(&scope, &request, |_, _, _| {
            panic!("retry must use the durable receipt")
        })
    };
    std::thread::scope(|s| {
        let other = s.spawn(repeat);
        assert_eq!(repeat().unwrap(), receipt);
        assert_eq!(other.join().unwrap().unwrap(), receipt);
    });
    let mut different = delivery.clone();
    different.rows += 1;
    let changed = Request {
        project,
        delivery: &different,
    };
    assert_eq!(
        publish(&scope, &changed, |_, _, _| panic!(
            "changed retry must not plan"
        )),
        Err(PublishError::Conflict)
    );
    assert_eq!(load(&scope, project).unwrap(), committed);
    let db = state::open(&scope).unwrap();
    let manifest = db
        .query(
            "SELECT COUNT(*),COUNT(PUBLISHED_AT) FROM SOURCE.BATCHES
             WHERE SOURCE='SOURCE.USERS' AND BATCH_ID=1",
        )
        .unwrap();
    assert_eq!(manifest, [row(&["1", "1"])]);
    assert_eq!(
        db.query("SELECT COUNT(*) FROM _TQ_BATCH_LOG WHERE SOURCE='SOURCE.USERS' AND BATCH_ID=1")
            .unwrap(),
        [row(&["1"])]
    );
}

//! Exercise the real history manifest, query translator and admission checks.
//! Each job sees the immutable raw branches and the candidate on one cut.
use super::{accepted, interrupt, Project};
use crate::sql_execution;
use rusqlite::Connection;
use serde_json::json;
use typeql_core::statistics::{
    AcceptanceContext, AccessScope, CheckKind, CheckResult, Evidence, HistoryInput,
    StatisticsManifest,
};
use typeql_protocol::refresh::SchemaProfile;

#[path = "../../../../examples/support/data_tests.rs"]
mod data_tests;
#[path = "../../../../examples/support/history_hash.rs"]
mod history_hash;

fn input(raw: &Connection, source: &str) -> HistoryInput {
    // The supplier's recorded digest is fixed independently of the read.
    let (column, ty, published) = match source {
        "USERS" => (
            "NAME",
            "TEXT",
            "a8656d0cbde185db431e7b4ab8d2262ebca2e4ee47137299dfd35f0cb10629f4",
        ),
        "ORDERS" => (
            "BUYER_ID",
            "INTEGER",
            "71df1091ab3bc538b0d0d93e4c6691c93e03039ed97f92784a4ca3255a3e87c8",
        ),
        _ => unreachable!(),
    };
    let empty = history_hash::Part::default().digest();
    let mut part = history_hash::Part::default();
    let row = raw
        .query_row(
            &format!("SELECT {column},_batch_id,id,revision FROM {source}_V1"),
            [],
            |row| {
                let tags = [ty, "INTEGER", "INTEGER", "INTEGER"].map(history_hash::affinity_tag);
                let fields = (0..4).map(|i| row.get_ref_unwrap(i));
                Ok(history_hash::row(
                    &tags.into_iter().collect::<String>(),
                    fields,
                ))
            },
        )
        .unwrap();
    part.push(&row);
    let digest = part.digest();
    let format = |version: u64, name: &str| {
        let mut layout = json!({
            "_batch_id":{"ty":"INTEGER","nullable":false},
            "id":{"ty":"INTEGER","nullable":false},
            "revision":{"ty":"INTEGER","nullable":false}
        });
        let mut columns = json!({"id":"id"});
        if version == 1 {
            layout[column] = json!({"ty":ty,"nullable":false});
            columns[column] = json!(column);
        }
        json!({"version":version,"address":{"database":"raw","table":name},"layout":layout,"columns":columns})
    };
    serde_json::from_value(json!({
        "profile":"sqlite",
        "source":{"address":{"database":"raw","table":source},"generation":"g","version":1},
        "registry":{
            "formats":{"10":format(0,&format!("{source}_DELETED")),"11":format(1,&format!("{source}_V1"))},
            "previous":{},"confirmations":[],
            "batches":[{"batch_id":1,"kind":"snapshot","breaking":false,"published_at":1,"published_at_nanos":1,
            "parts":[{"version":0,"schema_version":10,"rows":0,"content_hash":empty},
                     {"version":1,"schema_version":11,"rows":1,"content_hash":published}]}]
        },
        "observed":{"1":{"0":empty,"1":digest}}
    })).unwrap()
}

#[test]
fn sqlite_server_compares_candidate_against_supplier_even_for_one_empty_branch() {
    let mut project = Project::new();
    let source = include_str!("../../../../../docs/materialization-refresh.md")
        .split_once("```lua history\n")
        .unwrap()
        .1
        .split_once("local H = history.Deal")
        .unwrap()
        .0;
    let source = format!(
        r#"{source}
local current = shop.User:materialized_as {{
    database = "dwh", table = "USERS", refresh = {{mode = "incremental"}},
}}
current.ID = shop.User.id
current.NAME = shop.User.name
dwh.USERS = current

local key = shop.User.name
local Names = key:image{{"name"}}
Names.users = shop.User:count{{by = key}}
shop.Names = Names
local totals = shop.Names:materialized_as {{
    database = "dwh", table = "NAMES", refresh = {{mode = "incremental"}},
}}
totals.NAME = shop.Names.name
totals.USERS = shop.Names.users
dwh.NAMES = totals

local Order = tq.history{{id=tq.Integer, revision=tq.Integer}}
local Live = Order(1)
Live:declare("buyer", identity.User)
history.Order = tq.one_of{{Live, Order("deleted")}}
local H = history.Order
local orders = H:materialized_as {{
    database = "dwh", table = "ORDER_HISTORY",
    changes = {{input = {{database = "raw", table = "ORDERS"}}}},
}}
orders.id = H.id
orders.revision = H.revision
orders.VERSION = H.version
orders.GENERATION = H.batch.generation
orders.BATCH_ID = H.batch.id
orders.BUYER_ID = H.buyer.id
dwh.ORDER_HISTORY = orders
"#
    );
    project.write("history.lua", Some(&source));
    let model = accepted(&mut project);
    let scope = AccessScope {
        connection: "sqlite".into(),
        role: "writer".into(),
        policy: "all".into(),
    };
    let raw = project.root.join("supplier#%.db");
    let managed = project.root.join("managed.db");
    let supplier = Connection::open(&raw).unwrap();
    supplier.execute_batch("CREATE TABLE USERS_DELETED(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL);
        CREATE TABLE USERS_V1(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,NAME TEXT NOT NULL);
        INSERT INTO USERS_V1 VALUES(1,17,5,'Ann');
        CREATE TABLE ORDERS_DELETED(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL);
        CREATE TABLE ORDERS_V1(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,BUYER_ID INTEGER NOT NULL);
        INSERT INTO ORDERS_V1 VALUES(1,32,1,17);").unwrap();
    let candidate = Connection::open(&managed).unwrap();
    candidate.execute_batch("CREATE TABLE _tq_heads(address,plan_id);
        CREATE TABLE _tq_runs(plan_id,receipt);
        CREATE TABLE USER_HISTORY(id INTEGER NOT NULL, revision INTEGER NOT NULL, VERSION INTEGER, GENERATION TEXT, BATCH_ID INTEGER, NAME TEXT) STRICT;
        INSERT INTO USER_HISTORY VALUES(17,5,1,'g',1,'Ann');
        CREATE TABLE ORDER_HISTORY(id INTEGER NOT NULL, revision INTEGER NOT NULL, VERSION INTEGER, GENERATION TEXT, BATCH_ID INTEGER, BUYER_ID INTEGER) STRICT;
        INSERT INTO ORDER_HISTORY VALUES(32,1,1,'g',1,17);
        CREATE TABLE USERS(ID INTEGER NOT NULL, NAME TEXT) STRICT;
        INSERT INTO USERS VALUES(17,'Ann');
        CREATE TABLE NAMES(NAME TEXT NOT NULL, USERS INTEGER) STRICT;
        INSERT INTO NAMES VALUES('Ann',1);
        CREATE TABLE USER_HISTORY__typeql_batches(GENERATION TEXT,BATCH_ID INTEGER,PUBLISHED_AT TEXT,BREAKING INTEGER,KIND TEXT);
        INSERT INTO USER_HISTORY__typeql_batches VALUES('g',1,'1970-01-01T00:00:01.000000001Z',0,'snapshot');
        CREATE TABLE ORDER_HISTORY__typeql_batches AS SELECT * FROM USER_HISTORY__typeql_batches;").unwrap();

    let build = |inputs: &[HistoryInput], slice: &str| {
        interrupt::with_engine_work(|| {
            model.history_statistics_manifest(scope.clone(), Some(slice.into()), inputs)
        })
        .unwrap()
    };
    let execute = |manifest: &StatisticsManifest| {
        let slice = manifest.slice.as_deref().unwrap();
        let run =
            data_tests::server(manifest.clone(), &managed, Some(&raw), &scope, slice).unwrap();
        assert!(run
            .sources
            .values()
            .all(|s| s.slice == manifest.slice && s.complete_through.is_none()));
        let report = manifest.accept(
            &run,
            &AcceptanceContext {
                scope: scope.clone(),
                slice: manifest.slice.clone(),
                now: run.observed_at,
                max_age: None,
            },
        );
        assert!(report.rejection.is_none(), "{:?}", report.rejection);
        report
    };
    let registry = input(&supplier, "USERS");
    let orders = input(&supplier, "ORDERS");
    let both = [registry.clone(), orders.clone()];
    let manifest = build(&both, "clean");
    assert!(data_tests::server(manifest.clone(), &managed, None, &scope, "clean").is_err());
    let report = execute(&manifest);
    assert!(report.jobs.is_empty(), "{:?}", report.jobs);
    assert!(manifest
        .checks
        .iter()
        .any(|c| c.kind == CheckKind::HistoryConflict));
    let failed = manifest
        .checks
        .iter()
        .filter_map(|check| {
            let result = &report.checks[&check.id];
            (!matches!(result, CheckResult::Pass { .. })).then_some((
                check.kind,
                &check.guarantee,
                result,
            ))
        })
        .collect::<Vec<_>>();
    assert!(failed.is_empty(), "{failed:#?}");
    for kind in [
        CheckKind::Reference,
        CheckKind::Aggregate,
        CheckKind::Current,
        CheckKind::HistoryBatch,
    ] {
        assert!(manifest
            .checks
            .iter()
            .any(|c| c.kind == kind && matches!(c.evidence, Evidence::Sql { .. })));
    }
    candidate
        .execute("UPDATE ORDER_HISTORY SET BUYER_ID=99", [])
        .unwrap();
    let manifest = build(&both, "dangling");
    let report = execute(&manifest);
    assert!(manifest
        .checks
        .iter()
        .any(|c| c.kind == CheckKind::Reference
            && matches!(report.checks[&c.id], CheckResult::Fail { violations: 1 })));
    candidate
        .execute("UPDATE ORDER_HISTORY SET BUYER_ID=17", [])
        .unwrap();
    let manifest = build(&both, "clean");
    assert!(data_tests::server(manifest.clone(), &managed, Some(&raw), &scope, "stale").is_err());
    assert!(
        data_tests::server(manifest.clone(), &managed, Some(&managed), &scope, "clean").is_err()
    );
    let mut reader = scope.clone();
    reader.role = "reader".into();
    assert!(data_tests::server(manifest.clone(), &managed, Some(&raw), &reader, "clean").is_err());
    let mut alias = registry.clone();
    let address = &mut alias.registry.formats.get_mut(&11).unwrap().address;
    address.database = "DWH".into();
    address.table = "user_history".into();
    assert!(
        interrupt::with_engine_work(|| model.history_statistics_manifest(
            scope.clone(),
            Some("clean".into()),
            &[alias]
        ))
        .is_err()
    );

    let mut missing = registry.clone();
    missing.observed.get_mut(&1).unwrap().remove(&0);
    let manifest = build(&[missing, orders], "clean");
    let report = execute(&manifest);
    assert!(manifest
        .checks
        .iter()
        .any(|c| c.kind == CheckKind::Reference
            && matches!(report.checks[&c.id], CheckResult::NoEvidence { .. })));
    assert!(manifest.checks.iter().any(|c| c.kind == CheckKind::Equation
        && matches!(report.checks[&c.id], CheckResult::NoEvidence { .. })));
    assert!(manifest
        .checks
        .iter()
        .any(|c| c.kind == CheckKind::HistoryConflict
            && matches!(report.checks[&c.id], CheckResult::NoEvidence { .. })));

    let mut wrong_profile = registry.clone();
    wrong_profile.profile = SchemaProfile::Snowflake;
    let manifest = build(&[wrong_profile], "clean");
    assert!(data_tests::server(manifest.clone(), &managed, None, &scope, "clean").is_ok());
    let report = execute(&manifest);
    assert!(manifest.checks.iter().any(|c| c.kind == CheckKind::Coverage
        && matches!(report.checks[&c.id], CheckResult::NoEvidence { .. })));

    candidate
        .execute("UPDATE USER_HISTORY SET NAME='corrupt'", [])
        .unwrap();
    let manifest = build(std::slice::from_ref(&registry), "changed");
    let report = execute(&manifest);
    assert!(manifest
        .checks
        .iter()
        .any(|c| c.kind == CheckKind::StoredFormula
            && matches!(report.checks[&c.id], CheckResult::Fail { violations: 1 })));

    // Equality of two modified copies is not evidence that the supplier
    // still has the same physical rows it originally published.
    supplier
        .execute("UPDATE USERS_V1 SET NAME='corrupt'", [])
        .unwrap();
    let manifest = build(&[input(&supplier, "USERS")], "both_changed");
    let report = execute(&manifest);
    assert!(manifest
        .checks
        .iter()
        .any(|c| c.kind == CheckKind::HistoryPart
            && matches!(report.checks[&c.id], CheckResult::NoEvidence { .. })));

    candidate.execute("DROP TABLE USER_HISTORY", []).unwrap();
    let manifest = build(&[input(&supplier, "USERS")], "lost");
    let report = execute(&manifest);
    assert!(report
        .checks
        .values()
        .any(|v| matches!(v, CheckResult::Error { .. })));

    // Two equations can read the same physical column but require
    // different logical values. Never let a projection attest both.
    let mut project = Project::new();
    let duplicate = r#"
local duplicate = shop.User:materialized_as {database="dwh", table="DUPLICATE"}
local row = duplicate:row{ID=tq.Integer,X=tq.String}
duplicate[row.ID] = shop.User.id
duplicate[row.X] = shop.User.name
duplicate[row.X] = shop.User.name:lower()
dwh.DUPLICATE = duplicate
"#;
    project.write("history.lua", Some(&(source + duplicate)));
    let model = accepted(&mut project);
    let manifest = interrupt::with_engine_work(|| {
        model.history_statistics_manifest(scope, Some("clean".into()), &both)
    })
    .unwrap();
    assert!(manifest.checks.iter().any(|c| c.kind == CheckKind::Equation
        && c.guarantee.contains("DUPLICATE.[X]")
        && matches!(c.evidence, Evidence::NoEvidence { .. })));
}

//! Exercise the real history manifest, query translator and admission checks.
//! Each job sees the immutable raw branches and the candidate on one cut.
use super::{accepted, interrupt, Project};
use crate::connectors::sqlite::{data_tests, history_hash};
use rusqlite::Connection;
use serde_json::json;
use typeql_core::statistics::{
    AcceptanceContext, AccessScope, CheckKind, CheckResult, Evidence, HistoryInput,
    StatisticsManifest,
};
use typeql_protocol::refresh::SchemaProfile;

#[test]
fn current_case_is_checked_against_independent_readings_in_priority_order() {
    use crate::server::scheduler::CheckOutcome;
    let mut project = Project::new();
    project.write(
        "readings.lua",
        Some(
            r#"
local n = tq.namespace("probe")
local db = tq.namespace("lab")
tq.use(n)
tq.set_default_namespace(n)
local family = tq.history{id=tq.Integer, revision=tq.Integer}
local V = family(1)
V:declare("primary", tq.Integer | nil)
V:declare("backup", tq.Integer | nil)
n.Log = tq.one_of{V, family("deleted")}
local H = n.Log
local t = H:materialized_as{database="dwh", table="LOG",
    changes={input={database="raw",table="READINGS"}}}
t.id=H.key.id.key[1]
t.revision=H.revision
t.V=H.version
t.G=H.batch.generation
t.B=H.batch.batch_id
t.P=H.primary
t.Q=H.backup
db.Log=t
n.Live=H:current()
local D=n.Live
local s=D:materialized_as{database="dwh",table="LIVE",refresh={mode="incremental"}}
s.K=D.id.key[1]
s.P=D.primary
s.Q=D.backup
db.Live=s
local out=D:materialized_as{database="dwh",table="PICK",refresh={mode="full"}}
local p,q=D.primary,D.backup
local first=p:is_not():and_(p:ne(0))
local second=q:is_not():and_(q:ne(0))
out.K=D.id.key[1]
out.READING=D:case{{first,p},{second,q}}
out.SENSOR=D:case{{first,"main"},{second,"aux"}}
db.Pick=out
"#,
        ),
    );
    let model = accepted(&mut project);
    let scope = AccessScope {
        connection: "sqlite".into(),
        role: "writer".into(),
        policy: "all".into(),
    };
    let raw = project.root.join("readings.db");
    let managed = project.root.join("lab.db");
    let supplier = Connection::open(&raw).unwrap();
    supplier.execute_batch("CREATE TABLE DELETED(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL);
        CREATE TABLE V1(_batch_id INTEGER NOT NULL,id INTEGER NOT NULL,revision INTEGER NOT NULL,P INTEGER,Q INTEGER);
        INSERT INTO V1 VALUES(1,1,1,7,9),(1,2,1,0,4),(1,3,1,NULL,-5),(1,4,1,NULL,NULL),(1,5,1,0,0);").unwrap();
    let mut part = history_hash::Part::default();
    let mut stmt = supplier
        .prepare("SELECT P,Q,_batch_id,id,revision FROM V1")
        .unwrap();
    let mut rows = stmt.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        part.push(&history_hash::row(
            "IIIII",
            (0..5).map(|i| row.get_ref_unwrap(i)),
        ));
    }
    let empty = history_hash::Part::default().digest();
    let digest = part.digest();
    let layout = |v| {
        let mut format = json!({"version":v,"address":{"database":"raw","table":if v == 0 {"DELETED"} else {"V1"}},
            "columns":{"id":"id"},"layout":{
                "_batch_id":{"ty":"INTEGER","nullable":false},
                "id":{"ty":"INTEGER","nullable":false},
                "revision":{"ty":"INTEGER","nullable":false}}});
        if v == 1 {
            for key in ["P", "Q"] {
                format["columns"][key] = json!(key);
                format["layout"][key] = json!({"ty":"INTEGER","nullable":true});
            }
        }
        format
    };
    let input: HistoryInput = serde_json::from_value(json!({
        "profile":"sqlite","source":{"address":{"database":"raw","table":"READINGS"},"generation":"g","version":1},
        "registry":{"formats":{"10":layout(0),"11":layout(1)},"previous":{},"confirmations":[],
            "batches":[{"batch_id":1,"breaking":false,"published_at":1,"published_at_nanos":1,
                "parts":[{"version":0,"schema_version":10,"rows":0,"content_hash":empty},
                         {"version":1,"schema_version":11,"rows":5,"content_hash":digest}]}]},
        "observed":{"1":{"0":empty,"1":digest}}
    })).unwrap();
    let db = Connection::open(&managed).unwrap();
    db.execute_batch("CREATE TABLE _tq_heads(address,plan_id);
        CREATE TABLE _tq_runs(plan_id,receipt);
        CREATE TABLE LOG(id INTEGER NOT NULL, revision INTEGER NOT NULL, V INTEGER, G TEXT, B INTEGER, P INTEGER, Q INTEGER) STRICT;
        CREATE TABLE LOG__typeql_batches(GENERATION TEXT,BATCH_ID INTEGER,PUBLISHED_AT TEXT,BREAKING INTEGER);
        INSERT INTO LOG__typeql_batches VALUES('g',1,'1970-01-01T00:00:01.000000001Z',0);
        CREATE TABLE LIVE(K INTEGER NOT NULL, P INTEGER, Q INTEGER) STRICT;
        INSERT INTO LIVE VALUES(1,7,9),(2,0,4),(3,NULL,-5),(4,NULL,NULL),(5,0,0);
        INSERT INTO LOG SELECT K,1,1,'g',1,P,Q FROM LIVE;
        CREATE TABLE PICK(K INTEGER NOT NULL, READING INTEGER, SENSOR TEXT) STRICT;
        INSERT INTO PICK VALUES(1,7,'main'),(2,4,'aux'),(3,-5,'aux'),(4,NULL,NULL),(5,NULL,NULL);").unwrap();
    for (slice, change, expected) in [
        ("clean", "", CheckOutcome::Passed),
        (
            "wrong-value",
            "UPDATE PICK SET READING=9 WHERE K=1",
            CheckOutcome::Violation,
        ),
        (
            "wrong-label",
            "UPDATE PICK SET SENSOR='main' WHERE K=3",
            CheckOutcome::Violation,
        ),
        (
            "wrong-null",
            "UPDATE PICK SET READING=0 WHERE K=4",
            CheckOutcome::Violation,
        ),
        (
            "missing-label",
            "UPDATE PICK SET SENSOR=NULL WHERE K=1",
            CheckOutcome::Violation,
        ),
    ] {
        db.execute_batch(change).unwrap();
        let m = interrupt::with_engine_work(|| {
            model.history_statistics_manifest(
                scope.clone(),
                Some(slice.into()),
                std::slice::from_ref(&input),
            )
        })
        .unwrap();
        let run = data_tests::server(m.clone(), &managed, Some(&raw), &scope, slice).unwrap();
        let report = m.accept(
            &run,
            &AcceptanceContext {
                scope: scope.clone(),
                slice: m.slice.clone(),
                now: run.observed_at,
                max_age: None,
            },
        );
        let failed = m
            .checks
            .iter()
            .filter_map(|c| {
                let result = report.checks.get(&c.id);
                (!matches!(result, Some(CheckResult::Pass { .. }))).then_some((
                    c.kind,
                    &c.guarantee,
                    result,
                ))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            CheckOutcome::from_report(&report),
            expected,
            "{slice} {:?} {:?} {failed:#?}",
            report.rejection,
            report.jobs
        );
        if expected == CheckOutcome::Violation {
            for kind in [CheckKind::Equation, CheckKind::StoredFormula] {
                assert!(
                    failed.iter().any(|(k, _, result)| *k == kind
                        && matches!(result, Some(CheckResult::Fail { .. }))),
                    "{failed:?}"
                );
            }
        }
        db.execute_batch(
            "UPDATE PICK SET READING=7,SENSOR='main' WHERE K=1;
                          UPDATE PICK SET SENSOR='aux' WHERE K=3;
                          UPDATE PICK SET READING=NULL WHERE K=4;",
        )
        .unwrap();
    }
}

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
            "batches":[{"batch_id":1,"breaking":false,"published_at":1,"published_at_nanos":1,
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
current.ID = shop.User.id.key[1]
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
orders.id = H.key.id.key[1]
orders.revision = H.revision
orders.VERSION = H.version
orders.GENERATION = H.batch.generation
orders.BATCH_ID = H.batch.batch_id
orders.BUYER_ID = H.buyer.id.key[1]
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
        CREATE TABLE USER_HISTORY__typeql_batches(GENERATION TEXT,BATCH_ID INTEGER,PUBLISHED_AT TEXT,BREAKING INTEGER);
        INSERT INTO USER_HISTORY__typeql_batches VALUES('g',1,'1970-01-01T00:00:01.000000001Z',0);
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
    // The same accepted cut in trusted Snowflake has no observed digests.
    // Every independent history check must still be executable.
    let mut trusted = both.clone();
    for input in &mut trusted {
        input.profile = SchemaProfile::Snowflake;
        input.registry.trusted = true;
        input.observed.clear();
        for batch in &mut input.registry.batches {
            batch.trust_counts();
        }
        for schema in input.registry.formats.values_mut() {
            for field in schema.layout.values_mut() {
                field.ty = match field.ty.as_str() {
                    "INTEGER" => "NUMBER(38,0)",
                    "TEXT" => "VARCHAR",
                    _ => unreachable!(),
                }
                .into();
            }
        }
    }
    let checks = build(&trusted, "trusted").checks;
    for kind in [
        CheckKind::HistoryPart,
        CheckKind::HistoryBatch,
        CheckKind::HistoryConflict,
        CheckKind::Current,
    ] {
        let matching = checks.iter().filter(|c| c.kind == kind).collect::<Vec<_>>();
        assert!(!matching.is_empty(), "{kind:?}: {checks:?}");
        for check in matching {
            assert!(matches!(check.evidence, Evidence::Sql { .. }), "{check:?}");
        }
    }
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
duplicate[row.ID] = shop.User.id.key[1]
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

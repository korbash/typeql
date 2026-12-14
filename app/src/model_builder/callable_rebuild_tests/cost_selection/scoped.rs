//! Exercise the actual counterexample and summary SQL generated for two
//! pinned snapshots. Protocol acceptance and chain eligibility are separate.
use super::*;
use crate::sql_execution::{fixture_database, prepare_data_test};
use rusqlite::types::Value as Cell;
use std::collections::{BTreeMap, BTreeSet};
use typeql_core::statistics::Evidence;

mod fact_contracts;

const SOURCE: &str = r#"
local n = tq.namespace("shop")
local w = tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User
User:declare("id", tq.Number, {inverse = true})
User:declare("code", tq.String, {inverse = true})
local u = User:materialized_as{database = "dwh", table = "USERS", key = {"ID"}}
u.ID = User.id
u.CODE = User.code
w.USERS = u
n.Deal = tq.dimension()
local Deal = n.Deal
Deal:declare("id", tq.Number, {inverse = true})
Deal:declare("buyer", User)
Deal:declare("status", tq.String)
Deal:declare("category", tq.String)
Deal:declare("amount", tq.Number | nil)
local d = Deal:materialized_as{database = "dwh", table = "DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.CODE = Deal.buyer.code
d.STATUS = Deal.status
d.CATEGORY = Deal.category
d.AMOUNT = Deal.amount
d.PAID = Deal.status:eq("paid")
w.DEALS = d
local key = Deal.category
local groups = key:image{"category"}
groups.total = Deal.amount:sum{by=key}
n.Groups = groups
local function totals(name)
    local t = n.Groups:materialized_as{database = "dwh", table = name}
    t.CATEGORY = n.Groups.category
    t.TOTAL = n.Groups.total
    return t
end
w.TOTALS = totals("TOTALS")
w.COPY = totals("COPY")
return true
"#;

fn fixture() -> (Project, Model, Connection) {
    let mut project = Project::new();
    project.write("model.lua", Some(SOURCE));
    let model = Model::new(&mut project);
    let db = fixture_database();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         ATTACH ':memory:' AS earlier;
         CREATE TABLE dwh.USERS(ID INTEGER,CODE TEXT);
         CREATE TABLE dwh.DEALS(ID INTEGER,BUYER_ID INTEGER,CODE TEXT,STATUS TEXT,CATEGORY TEXT,AMOUNT INTEGER,PAID INTEGER);
         CREATE TABLE dwh.TOTALS(CATEGORY TEXT,TOTAL INTEGER);
         INSERT INTO dwh.USERS VALUES (1,'one'),(2,'two'),(3,'three');
         INSERT INTO dwh.DEALS VALUES
           (11,1,'one','paid','A',12,1), (12,1,'one','pending','A',2,0),
           (13,2,'two','paid','B',NULL,1), (14,3,'three','paid','C',10,1);
         INSERT INTO dwh.TOTALS VALUES ('A',14),('B',NULL),('C',10);
         CREATE TABLE dwh.COPY AS SELECT * FROM dwh.TOTALS;
         CREATE TABLE earlier.USERS AS SELECT * FROM dwh.USERS;
         CREATE TABLE earlier.DEALS AS SELECT * FROM dwh.DEALS;
         CREATE TABLE earlier.TOTALS AS SELECT * FROM dwh.TOTALS;
         CREATE TABLE earlier.COPY AS SELECT * FROM dwh.COPY;",
    ).unwrap();
    (project, model, db)
}

fn plan(model: &Model, sources: &[&str]) -> (StatisticsManifest, BTreeSet<String>) {
    let prior = sources
        .iter()
        .map(|name| {
            (
                format!("dwh.{name}"),
                ("earlier".to_string(), name.to_string()),
            )
        })
        .collect();
    let jobs = model
        .manifest
        .jobs
        .iter()
        .map(|job| job.id.clone())
        .collect();
    interrupt::with_engine_work(|| {
        model
            .saved
            .scoped_data_tests(&model.manifest, &prior, &jobs)
    })
    .unwrap()
}

fn rows(db: &Connection, sql: &str) -> Vec<Vec<Cell>> {
    let mut statement = prepare_data_test(db, sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
    let width = statement.column_count();
    let mut result = statement
        .query_map([], |row| {
            (0..width)
                .map(|i| row.get::<_, Cell>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap_or_else(|e| panic!("{e}\n{sql}"));
    result.sort_by_cached_key(|row| format!("{row:?}"));
    result
}

fn evidence(check: &Check) -> Option<&str> {
    match &check.evidence {
        Evidence::Sql { sql, .. } => Some(sql),
        _ => None,
    }
}

fn verify(
    model: &Model,
    db: &Connection,
    manifest: &StatisticsManifest,
) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for check in &manifest.checks {
        let baseline = model
            .manifest
            .checks
            .iter()
            .find(|c| c.id == check.id)
            .unwrap();
        let Some(sql) = evidence(check) else {
            assert!(evidence(baseline).is_none());
            continue;
        };
        let observed = rows(db, sql);
        assert_eq!(
            observed,
            rows(db, evidence(baseline).unwrap()),
            "{}\n{sql}",
            check.guarantee
        );
        counts.insert(check.id.clone(), observed.len());
    }
    for job in &manifest.jobs {
        let summary = rows(db, &job.sql);
        assert_eq!(summary.len(), 1);
        assert_eq!(summary[0].len(), job.columns.len());
        for (i, column) in job.columns.iter().enumerate() {
            if let CounterSource::Violations { checks } = &column.source {
                for id in checks {
                    assert_eq!(
                        summary[0][i],
                        Cell::Integer(counts[id] as i64),
                        "{}",
                        job.sql
                    );
                }
            }
        }
    }
    counts
}

#[test]
fn scoped_checks_keep_conflicts_preimages_and_counterexample_multiplicity() {
    let (_project, model, db) = fixture();
    let (partial, applied) = plan(&model, &["USERS", "DEALS", "TOTALS", "COPY"]);
    assert_ne!(partial.version, model.manifest.version);
    for job in &partial.jobs {
        if applied.contains(&job.id) {
            assert!(job
                .columns
                .iter()
                .all(|c| matches!(c.source, CounterSource::Violations { .. })));
        }
    }
    assert!(verify(&model, &db, &partial).values().all(|&n| n == 0));
    // Two unchanged deals lose their buyer. A newly inserted code collides
    // with an old row. The same incorrect receipt occurs twice physically.
    db.execute_batch(
        "DELETE FROM dwh.USERS WHERE ID=1;
         INSERT INTO dwh.USERS VALUES (4,'two');
         UPDATE dwh.DEALS SET PAID=0 WHERE ID=13;
         INSERT INTO dwh.DEALS SELECT * FROM dwh.DEALS WHERE ID=13;
         UPDATE dwh.DEALS SET AMOUNT=15 WHERE ID=11;
         UPDATE dwh.TOTALS SET TOTAL=88 WHERE CATEGORY='A';
         DELETE FROM dwh.TOTALS WHERE CATEGORY='B';
         DELETE FROM dwh.COPY;
         INSERT INTO dwh.COPY SELECT * FROM dwh.TOTALS;",
    )
    .unwrap();
    let counts = verify(&model, &db, &partial);
    for (kind, expected) in [
        (CheckKind::Unique, 1),
        (CheckKind::RowKey, 1),
        (CheckKind::Reference, 2),
        (CheckKind::Equation, 2),
        (CheckKind::Image, 1),
        (CheckKind::Aggregate, 1),
    ] {
        assert!(
            partial.checks.iter().any(|check| check.kind == kind
                && counts.get(&check.id) == Some(&expected)
                && evidence(check).is_some_and(|sql| sql.contains("earlier"))),
            "no scoped {kind:?} with {expected} violations, counts {counts:?}"
        );
    }
    // Both copies agree on a wrong sum and the same missing NULL-valued group.
    // The independently recomputed definition refutes both.
    for kind in [CheckKind::Image, CheckKind::Aggregate] {
        assert_eq!(
            partial
                .checks
                .iter()
                .filter(|c| c.kind == kind && counts.get(&c.id) == Some(&1))
                .count(),
            2
        );
    }
    let missing = partial
        .checks
        .iter()
        .find(|c| c.kind == CheckKind::Image && counts.get(&c.id) == Some(&1))
        .unwrap();
    assert_eq!(
        rows(&db, evidence(missing).unwrap())[0][0],
        Cell::Text("B".into())
    );
}

#[test]
fn incomplete_or_aliased_snapshots_leave_full_independent_jobs() {
    let (_project, model, db) = fixture();
    let (partial, applied) = plan(&model, &["DEALS"]);
    assert!(!applied.is_empty());
    for (job, original) in partial.jobs.iter().zip(&model.manifest.jobs) {
        if job.inputs.keys().any(|k| k != "dwh.DEALS") {
            assert!(!applied.contains(&job.id));
            assert_eq!(original.fingerprint(), job.fingerprint());
        }
    }
    let eligible = model.manifest.jobs.iter().map(|j| j.id.clone()).collect();
    let aliases = BTreeMap::from([(
        "dwh.DEALS".to_string(),
        ("DWH".to_string(), "users".to_string()),
    )]);
    let (full, applied) = model
        .saved
        .scoped_data_tests(&model.manifest, &aliases, &eligible)
        .unwrap();
    assert!(applied.is_empty());
    assert!(verify(&model, &db, &full).values().all(|&n| n == 0));
}

#[test]
fn two_materialized_copies_without_base_rows_cannot_certify_the_formula() {
    let mut project = Project::new();
    project.write("model.lua", Some(&SOURCE.replace("w.DEALS = d", "")));
    let model = Model::new(&mut project);
    let (partial, _) = plan(&model, &["TOTALS", "COPY", "USERS"]);
    for kind in [CheckKind::Image, CheckKind::Aggregate] {
        let claims = partial
            .checks
            .iter()
            .filter(|check| check.kind == kind)
            .collect::<Vec<_>>();
        assert_eq!(claims.len(), 2);
        for claim in claims {
            assert!(
                matches!(&claim.evidence, Evidence::NoEvidence { reason } if !reason.is_empty()),
                "{claim:?}"
            );
        }
    }
}

#[test]
fn unchanged_strings_still_require_full_checks_when_collation_changes() {
    let (_project, model, db) = fixture();
    db.execute_batch(
        "INSERT INTO earlier.USERS VALUES (4, 'ONE');
         DROP TABLE dwh.USERS;
         CREATE TABLE dwh.USERS(ID INTEGER, CODE TEXT COLLATE NOCASE);
         INSERT INTO dwh.USERS SELECT * FROM earlier.USERS;",
    )
    .unwrap();
    // Different comparison contexts invalidate the previous uniqueness
    // proof. The verifier withholds eligibility even with both versions.
    let prior = BTreeMap::from([("dwh.USERS".into(), ("earlier".into(), "USERS".into()))]);
    let (full, applied) = model
        .saved
        .scoped_data_tests(&model.manifest, &prior, &BTreeSet::new())
        .unwrap();
    assert!(applied.is_empty());
    let check = full
        .checks
        .iter()
        .find(|c| c.kind == CheckKind::Unique && c.guarantee.contains("CODE"))
        .unwrap();
    let conflicts = rows(&db, evidence(check).unwrap());
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0][1], Cell::Integer(2));
}

const GRAPH: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)
shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Number, {inverse = true})
Deal:declare("version", tq.Integer)
Deal:declare("ingested_at", tq.Time)
Deal:declare("status", tq.String)
local d = Deal:materialized_as{
    database = "dwh", table = "DEALS",
    changes = {
        input = {database = "raw", table = "DEALS"},
        mutable = {STATUS = {pending = {"paid"}, paid = {}, ["can't"] = {}}},
    },
}
d.ID = Deal.id
d.V = Deal.version
d.RECEIVED = Deal.ingested_at
d.STATUS = Deal.status
dwh.DEALS = d
"#;

fn table_model(source: &str) -> (Project, Model) {
    let mut project = Project::new();
    project.write("model.lua", Some(source));
    let model = Model::new(&mut project);
    (project, model)
}

fn managed_database() -> Connection {
    let db = fixture_database();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         ATTACH ':memory:' AS earlier;
         CREATE TABLE dwh.DEALS(ID INTEGER, STATUS TEXT, V INTEGER DEFAULT 1,
            RECEIVED TEXT DEFAULT '2026-01-01T00:00:00.000000000Z');
         INSERT INTO dwh.DEALS(ID, STATUS) VALUES (1,'paid'), (2,'paid'), (3,'pending'), (4,'can''t');
         CREATE TABLE earlier.DEALS AS SELECT * FROM dwh.DEALS;",
    ).unwrap();
    db
}

fn vertex_check(manifest: &StatisticsManifest) -> &Check {
    manifest
        .checks
        .iter()
        .find(|c| c.kind == CheckKind::ValueType && c.guarantee.contains("STATUS"))
        .expect("physical STATUS vertex membership")
}

#[test]
fn graph_state_checks_observe_external_writes_without_claiming_edges() {
    let (_project, model) = table_model(GRAPH);
    let (partial, scoped) = plan(&model, &["DEALS"]);
    let check = vertex_check(&partial);
    assert!(evidence(check).unwrap().contains("earlier"));
    assert!(partial.jobs.iter().any(|job| scoped.contains(&job.id)
        && job.columns.iter().any(|c| matches!(&c.source,
            CounterSource::Violations { checks } if checks.contains(&check.id)))));
    let db = managed_database();
    assert!(verify(&model, &db, &partial).values().all(|&n| n == 0));
    // No journal is involved. Both endpoints of paid -> pending are
    // vertices, even though the edge would be forbidden during ingest.
    db.execute_batch(
        "UPDATE dwh.DEALS SET STATUS='pending' WHERE ID=1;
         UPDATE dwh.DEALS SET STATUS='bogus' WHERE ID=2;
         UPDATE dwh.DEALS SET STATUS=NULL WHERE ID=3;
         INSERT INTO dwh.DEALS(ID, STATUS) VALUES (5,'PAID');",
    )
    .unwrap();
    let counts = verify(&model, &db, &partial);
    assert_eq!(counts[&check.id], 2);
    let missing = partial
        .checks
        .iter()
        .find(|c| c.kind == CheckKind::NotNull && c.guarantee.contains("STATUS"))
        .unwrap();
    assert_eq!(counts[&missing.id], 1);
    let expected = vec![
        vec![Cell::Integer(2), Cell::Text("bogus".into())],
        vec![Cell::Integer(5), Cell::Text("PAID".into())],
    ];
    assert_eq!(rows(&db, evidence(check).unwrap()), expected);
    // An incompatible collation requires a full check. It still must not
    // silently equate vertex names differing in case.
    db.execute_batch(
        "ALTER TABLE dwh.DEALS RENAME TO OLD;
         CREATE TABLE dwh.DEALS(ID INTEGER, STATUS TEXT COLLATE NOCASE, V INTEGER, RECEIVED TEXT);
         INSERT INTO dwh.DEALS SELECT * FROM dwh.OLD;",
    )
    .unwrap();
    let full = vertex_check(&model.manifest);
    assert_eq!(rows(&db, evidence(full).unwrap()), expected);
    assert_eq!(verify(&model, &db, &model.manifest)[&full.id], 2);
}

#[test]
fn vertex_list_binds_the_check_and_its_physical_input() {
    let fingerprints = |source: &str| {
        let (_project, model) = table_model(source);
        let check = vertex_check(&model.manifest);
        let input = model
            .manifest
            .jobs
            .iter()
            .find_map(|job| job.inputs.get("dwh.DEALS"))
            .unwrap();
        (check.id.clone(), input.clone())
    };
    let original = fingerprints(GRAPH);
    let extra = fingerprints(&GRAPH.replace("paid = {}", "paid = {}, refunded = {}"));
    assert_ne!(original.0, extra.0);
    assert_ne!(original.1, extra.1);
    assert_eq!(
        original,
        fingerprints(&GRAPH.replace("pending = {\"paid\"}", "pending = {}"))
    );
}

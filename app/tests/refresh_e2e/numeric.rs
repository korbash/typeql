//! SQLite distinguishes numeric storage classes in native casts, even
//! when the values identify the same fact. Compare the stored values and
//! the cast results with a complete calculation at the same input cut.
use super::fixture::{rows, Case, Run};
use rusqlite::{
    params,
    types::Value::{Integer, Real, Text},
};
use typeql_protocol::refresh::{Action, JobRole, RefreshSemantics};

const USER: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("buyer", tq.Integer)
User:declare("amount", tq.Number)
"#;

const COLUMNS: &str = r#"
u.ID = User.id
u.G = User.buyer
u.AMOUNT = User.amount
dwh.U = u
"#;

fn managed_source() -> String {
    USER.to_owned()
        + r#"
User:declare("version", tq.Integer)
User:declare("ingested_at", tq.Time)
local u = User:materialized_as{
    database="dwh", table="U",
    changes={input={database="raw",table="U"},mutable={AMOUNT=true}}}
u.VERSION = User.version
u.INGESTED_AT = User.ingested_at
"# + COLUMNS
}

fn unmanaged_source() -> String {
    USER.to_owned()
        + r#"
local u = User:materialized_as{database="dwh", table="U"}
"# + COLUMNS
}

const COPY: &str = r#"
local t = User:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = User.id
t.TXT = User.amount:to_string()
t.N = User.amount
dwh.T = t
"#;

fn fixture(model: &str) -> Case {
    let c = Case::new(model);
    c.raw
        .execute_batch(
            "CREATE TABLE U(
                 _batch_id INTEGER, _seq INTEGER, _op TEXT,
                 ID ANY, G INTEGER, AMOUNT ANY, VERSION INTEGER DEFAULT 1) STRICT;",
        )
        .unwrap();
    c
}

fn publish(c: &Case, batch: u64, values: &str) {
    publish_columns(c, batch, "ID,G,AMOUNT", values);
}

fn publish_columns(c: &Case, batch: u64, columns: &str, values: &str) {
    c.raw
        .execute_batch(&format!(
            "INSERT INTO U(_batch_id,_seq,_op,{columns}) VALUES {values}"
        ))
        .unwrap();
    c.publish(
        "U",
        batch,
        if batch == 1 { "snapshot" } else { "delta" },
        false,
    );
}

// Seed the disposable database with a sealed pre-V2 plan and its receipt.
// In this fixture batch 2 was acknowledged but 1 IS 1.0 suppressed its patch.
fn legacy(
    c: &Case,
    Run {
        mut plan,
        mut receipt,
    }: Run,
) {
    let id = plan.plan_id.clone();
    assert_eq!(
        plan.definition.refresh_semantics.take(),
        Some(RefreshSemantics::V2)
    );
    if let Some(patch) = plan
        .jobs
        .iter_mut()
        .find(|job| matches!(job.role, JobRole::Patch { batch: Some(2) }))
    {
        patch.sql = format!(
            "SELECT * FROM ({}) WHERE old_AMOUNT IS NOT new_AMOUNT",
            patch.sql
        );
        receipt
            .results
            .iter_mut()
            .find(|r| r.id == patch.id)
            .unwrap()
            .rows = 0;
        receipt.counters.updated = 0;
        receipt.counters.written = 0;
        c.dwh
            .execute_batch("UPDATE U SET AMOUNT=1; DELETE FROM U_CHANGES WHERE version=2;")
            .unwrap();
    }
    plan.seal();
    receipt.plan_id.clone_from(&plan.plan_id);
    receipt.definition.clone_from(&plan.definition);
    plan.accept(&receipt).unwrap();
    let json = serde_json::to_string(&receipt).unwrap();
    assert!(!json.contains("refresh_semantics"));
    let counts = &receipt.counters;
    c.dwh
        .execute(
            "UPDATE _tq_runs SET plan_id=?,plan=?,receipt=? WHERE plan_id=?",
            params![
                plan.plan_id,
                serde_json::to_string(&plan).unwrap(),
                json,
                id
            ],
        )
        .unwrap();
    c.dwh
        .execute(
            "UPDATE _tq_heads SET plan_id=? WHERE plan_id=?",
            params![plan.plan_id, id],
        )
        .unwrap();
    c.dwh
        .execute(
            "UPDATE _tq_publications SET receipt=?,logical_rows=? WHERE target=? AND version=?",
            params![
                json,
                counts.inserted + counts.updated + counts.deleted,
                receipt.definition.target,
                receipt.publication.version
            ],
        )
        .unwrap();
}

fn legacy_delta() -> Case {
    let c = fixture(&(managed_source() + COPY));
    publish(&c, 1, "(1,1,'update',1,77,1)");
    legacy(&c, c.run("U", &[]));
    publish(&c, 2, "(2,1,'update',1,77,1.0)");
    legacy(&c, c.run("U", &[]));
    assert_eq!(
        rows(&c.raw, "SELECT AMOUNT FROM U WHERE _batch_id=2"),
        [vec![Real(1.0)]]
    );
    assert_eq!(rows(&c.dwh, "SELECT AMOUNT FROM U"), [vec![Integer(1)]]);
    assert!(rows(&c.dwh, "SELECT * FROM U_CHANGES WHERE version=2").is_empty());
    c
}

#[test]
fn legacy_numeric_delta_blocks_reads_until_the_next_confirmed_snapshot() {
    let c = legacy_delta();
    let history = || {
        rows(
            &c.dwh,
            "SELECT * FROM _tq_publications WHERE target='dwh.U' AND version<=2 ORDER BY version",
        )
    };
    let old = history();
    assert_eq!(c.preview("U").action, Action::MigrationRequired);
    assert!(c.reject("U", None).contains("confirmed snapshot"));
    assert!(!c.invoke("T", &["--full"], None).status.success());

    c.raw
        .execute_batch(
            "INSERT INTO U(_batch_id,_seq,_op,ID,G,AMOUNT) VALUES(3,1,'update',1,77,1.0)",
        )
        .unwrap();
    assert_eq!(c.preview("U").action, Action::MigrationRequired);
    c.publish("U", 3, "snapshot", false);
    let source = c.run("U", &[]);
    assert_eq!(source.plan.action, Action::Ingest);
    assert_eq!(source.receipt.counters.updated, 1);
    assert_eq!(source.position("U"), 3);
    assert_eq!(history(), old);
    assert_eq!(c.run("U", &[]).plan.action, Action::Verify);
    c.run("T", &["--full"]);
    assert_eq!(
        rows(&c.dwh, "SELECT TXT FROM T"),
        [vec![Text("1.0".into())]]
    );
}

#[test]
fn legacy_delta_cannot_be_skipped_to_reach_a_later_snapshot() {
    let c = legacy_delta();
    publish(&c, 3, "(3,1,'update',1,77,2)");
    c.raw
        .execute_batch(
            "INSERT INTO U(_batch_id,_seq,_op,ID,G,AMOUNT) VALUES(4,1,'update',1,77,3.0)",
        )
        .unwrap();
    c.publish("U", 4, "snapshot", false);
    assert_eq!(c.preview("U").action, Action::MigrationRequired);
    assert!(c.reject("U", None).contains("--reset"));
    assert_eq!(
        rows(&c.dwh, "SELECT max(batch_id) FROM _tq_batches"),
        [vec![Integer(2)]]
    );
    c.revise(&(managed_source() + COPY).replace(
        r#"database="raw",table="U""#,
        r#"database="raw",table="U2""#,
    ));
    c.raw
        .execute_batch(
            "CREATE TABLE U2(
                 _batch_id INTEGER, _seq INTEGER, _op TEXT,
                 ID ANY, G INTEGER, AMOUNT ANY, VERSION INTEGER DEFAULT 1) STRICT;
             INSERT INTO U2(_batch_id,_seq,_op,ID,G,AMOUNT) VALUES(1,1,'update',1,77,3.0);",
        )
        .unwrap();
    c.publish("U2", 1, "snapshot", false);
    let reset = c.run("U", &["--reset"]);
    assert_eq!(reset.plan.action, Action::Reset);
    assert_eq!(reset.position("U2"), 1);
    assert_eq!(rows(&c.dwh, "SELECT AMOUNT FROM U"), [vec![Real(3.0)]]);
}

#[test]
fn a_single_legacy_snapshot_only_needs_metadata_but_a_derived_result_needs_full() {
    let c = fixture(&(managed_source() + COPY));
    publish(&c, 1, "(1,1,'update',1,77,1.0)");
    legacy(&c, c.run("U", &[]));
    let upgraded = c.run("U", &[]);
    assert_eq!(upgraded.plan.action, Action::Ingest);
    assert_eq!(upgraded.receipt.counters.written, 0);
    assert_eq!(upgraded.position("U"), 1);
    legacy(&c, c.run("T", &[]));
    assert_eq!(c.preview("T").action, Action::FullRequired);
    let full = c.run("T", &["--full"]);
    assert_eq!(full.plan.action, Action::Full);
    assert_eq!(full.receipt.counters.updated, 0);
    assert_eq!(c.run("T", &[]).plan.action, Action::Verify);
}

#[test]
fn sqlite_integer_sources_do_not_require_a_numeric_migration() {
    let c = fixture(&managed_source().replace("tq.Number", "tq.Integer"));
    publish(&c, 1, "(1,1,'update',1,77,1)");
    let initial = c.run("U", &[]);
    // Versioned sources establish the numeric semantics at the first
    // snapshot even when all their numeric columns are integers.
    assert_eq!(
        initial.receipt.definition.refresh_semantics,
        Some(RefreshSemantics::V2)
    );
    publish(&c, 2, "(2,1,'update',1,77,2)");
    let delta = c.run("U", &[]);
    assert_eq!(
        delta.receipt.definition.refresh_semantics,
        Some(RefreshSemantics::V2)
    );
    assert_eq!(delta.plan.action, Action::Ingest);
    assert_eq!(delta.position("U"), 2);
    assert_eq!(delta.receipt.counters.updated, 1);
    assert_eq!(c.run("U", &[]).plan.action, Action::Verify);
}

#[test]
fn skipped_versions_and_pending_batches_cancel_only_observationally_equal_endpoints() {
    let c = fixture(&(managed_source() + COPY));
    publish(
        &c,
        1,
        "(1,1,'update',1,77,1),(1,2,'update',2,77,1.0),(1,3,'update',3,77,9007199254740993)",
    );
    c.run("U", &[]);
    c.run("T", &[]);
    publish(
        &c,
        2,
        "(2,1,'update',1,77,2),(2,2,'update',2,77,2),(2,3,'update',3,77,9007199254740992)",
    );
    c.run("U", &[]);
    publish(&c, 3, "(3,1,'update',1,77,1.0),(3,2,'update',2,77,1.0)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.position("U"), 3);
    assert_eq!(run.candidates(Some("N")), 2);
    assert_eq!(run.candidates(Some("TXT")), 2);
    assert_eq!(run.receipt.counters.updated, 2);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,N,TXT FROM T ORDER BY ID"),
        [
            vec![Integer(1), Real(1.0), Text("1.0".into())],
            vec![Integer(2), Real(1.0), Text("1.0".into())],
            vec![
                Integer(3),
                Integer(9007199254740992),
                Text("9007199254740992".into())
            ],
        ]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);

    // In one ingestion run compose real -> 2 -> integer and real -> 2 -> real.
    publish(&c, 4, "(4,1,'update',1,77,2),(4,2,'update',2,77,2)");
    publish(&c, 5, "(5,1,'update',1,77,1),(5,2,'update',2,77,1.0)");
    let source = c.run("U", &[]);
    assert_eq!(source.receipt.counters.updated, 1);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT key_ID,old_AMOUNT,new_AMOUNT,changed_AMOUNT
             FROM U_CHANGES WHERE version=4"
        ),
        [vec![Integer(1), Real(1.0), Integer(1), Integer(1)]]
    );
    assert_eq!(c.run("T", &[]).receipt.counters.updated, 1);

    // A direct class-only transition changes the same two target slots.
    publish(&c, 6, "(6,1,'update',1,77,1.0)");
    assert_eq!(c.run("U", &[]).receipt.counters.updated, 1);
    assert_eq!(c.run("T", &[]).receipt.counters.updated, 1);
    assert_eq!(
        rows(&c.dwh, "SELECT N,TXT FROM T WHERE ID=1"),
        [vec![Real(1.0), Text("1.0".into())]]
    );
}

#[test]
fn filtered_constant_group_appears_and_disappears() {
    let model = managed_source().replace("AMOUNT=true", "G=true")
        + r#"
local F = User:filter(User.buyer:eq(77))
shop.F = F
local key = F.buyer
local Groups = key:image{"buyer_id"}
Groups.total = F.amount:sum{by=key}
Groups.mean = F.amount:avg{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TOTAL = shop.Groups.total
t.MEAN = shop.Groups.mean
dwh.T = t
"#;
    let c = fixture(&model);
    publish(&c, 1, "(1,1,'update',1,20,4)");
    c.run("U", &[]);
    assert_eq!(c.run("T", &[]).receipt.counters.rows_after, 0);

    publish(&c, 2, "(2,1,'update',1,77,4),(2,2,'update',2,77,5)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TOTAL,MEAN FROM T"),
        [vec![Integer(77), Integer(9), Real(4.5)]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);

    publish(&c, 3, "(3,1,'update',1,20,4),(3,2,'update',2,20,5)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.receipt.counters.deleted, 1);
    assert_eq!(c.run("T", &["--full"]).receipt.counters.rows_after, 0);
}

#[test]
fn full_and_incremental_sum_publish_the_numeric_observation_to_a_dependent_filter() {
    let model = managed_source()
        + r#"
local key = User.buyer
local Buyers = key:image{"buyer_id"}
Buyers.total = User.amount:sum{by=key}
shop.Buyers = Buyers
local totals = shop.Buyers:materialized_as{
    database="dwh",table="BUYER_TOTALS",refresh={mode="incremental"}}
totals.ID = shop.Buyers.buyer_id
totals.TOTAL = shop.Buyers.total
dwh.BUYER_TOTALS = totals

local Pos = shop.Buyers:filter(shop.Buyers.total:gt(0))
local t = Pos:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = Pos.buyer_id
t.TXT = Pos.total:to_string()
dwh.T = t
"#;
    let c = fixture(&model);
    publish(&c, 1, "(1,1,'update',1,77,1)");
    c.run("U", &[]);
    c.run("BUYER_TOTALS", &[]);
    assert_eq!(c.run("T", &[]).position("BUYER_TOTALS"), 1);

    for (batch, values, full, total) in [
        (
            2,
            "(2,1,'update',1,77,0.5),(2,2,'update',2,77,0.5)",
            true,
            Real(1.0),
        ),
        (
            3,
            "(3,1,'update',1,77,1),(3,2,'update',2,77,0)",
            false,
            Integer(1),
        ),
        (4, "(4,1,'update',1,77,1.0)", false, Real(1.0)),
    ] {
        publish(&c, batch, values);
        c.run("U", &[]);
        let sums = c.run("BUYER_TOTALS", if full { &["--full"] } else { &[] });
        assert_eq!(sums.position("U"), batch);
        assert_eq!(sums.receipt.counters.updated, 1);
        let journal = format!(
            "SELECT new_TOTAL,changed_TOTAL FROM BUYER_TOTALS_CHANGES WHERE version={batch}"
        );
        assert_eq!(rows(&c.dwh, &journal), [vec![total, Integer(1)]]);
        let run = c.run("T", &[]);
        assert_eq!(run.plan.action, Action::Incremental);
        assert_eq!(run.receipt.positions.len(), 1);
        assert_eq!(run.position("BUYER_TOTALS"), batch);
        assert_eq!(run.receipt.counters.updated, 1);
        assert_eq!(
            rows(&c.dwh, "SELECT ID,TXT FROM T"),
            rows(
                &c.dwh,
                "SELECT G,CAST(SUM(AMOUNT) AS TEXT) FROM U GROUP BY G"
            )
        );
        assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
    }
}

#[test]
fn numeric_key_observation_changes_without_replacing_the_fact() {
    let model = (managed_source() + COPY)
        .replace("tq.Integer, {inverse", "tq.Number, {inverse")
        .replace("User.amount:to_string()", "User.id:to_string()");
    let c = fixture(&model);
    publish(&c, 1, "(1,1,'update',1,77,5)");
    c.run("U", &[]);
    let fact = || rows(&c.dwh, "SELECT VERSION,INGESTED_AT FROM U");
    let original = fact();
    assert!(matches!(original[0].as_slice(), [Integer(1), Text(_)]));
    c.run("T", &[]);
    publish(&c, 2, "(2,1,'update',1.0,77,5)");
    for table in ["U", "T"] {
        let cts = c.run(table, &[]).receipt.counters;
        assert_eq!((cts.inserted, cts.deleted, cts.updated), (0, 0, 1));
        assert_eq!(
            rows(
                &c.dwh,
                &format!(
                    "SELECT key_ID,old_ID,new_ID,changed_ID FROM {table}_CHANGES WHERE version=2"
                )
            ),
            [vec![Integer(1), Integer(1), Real(1.0), Integer(1)]]
        );
    }
    assert_eq!(fact(), original);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT FROM T"),
        [vec![Real(1.0), Text("1.0".into())]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn reordered_equal_image_keys_keep_one_fact_and_refresh_its_observable_value() {
    let model = managed_source().replace("AMOUNT=true", "G=true")
        + r#"
local key = User.amount
local Groups = key:image{"value"}
Groups.total = User.buyer:sum{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.value
t.TXT = shop.Groups.value:to_string()
t.TOTAL = shop.Groups.total
dwh.T = t
"#;
    let c = fixture(&model);
    publish(
        &c,
        1,
        "(1,1,'update',1,77,1),(1,2,'update',2,77,1.0),(1,3,'update',3,20,3)",
    );
    c.run("U", &[]);
    c.run("T", &[]);
    let unchanged = rows(&c.dwh, "SELECT updated_at FROM T WHERE ID=3");
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT FROM T WHERE ID=1"),
        [vec![Integer(1), Text("1".into())]]
    );

    // Updating only the measure moves the first observation past its
    // equal peer. Neither observation changed its own grouping key.
    publish(&c, 2, "(2,1,'update',1,78,1)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.candidates(None), 2);
    let counters = &run.receipt.counters;
    assert_eq!(
        (
            counters.inserted,
            counters.deleted,
            counters.updated,
            counters.written
        ),
        (0, 0, 1, 1)
    );
    assert_eq!(
        rows(&c.dwh, "SELECT updated_at FROM T WHERE ID=3"),
        unchanged
    );
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT,TOTAL FROM T ORDER BY ID"),
        rows(
            &c.dwh,
            "SELECT AMOUNT, CAST(AMOUNT AS TEXT), SUM(G) FROM U GROUP BY AMOUNT ORDER BY AMOUNT"
        )
    );
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT old_ID,new_ID,changed_ID,changed_TXT FROM T_CHANGES WHERE version=2"
        ),
        [vec![Integer(1), Real(1.0), Integer(1), Integer(1)]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn reordered_equal_extrema_only_expand_their_consumers() {
    let model = managed_source()
        .replace("local u =", "User:declare(\"note\", tq.Integer)\nlocal u =")
        .replace("AMOUNT=true", "NOTE=true")
        .replace("u.ID =", "u.NOTE = User.note\nu.ID =")
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.low = User.amount:min{by=key}
Groups.high = User.amount:max{by=key}
Groups.n = User:count{by=key}
shop.Groups = Groups

local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.LOW = shop.Groups.low
t.TXT = shop.Groups.high:to_string()
t.N = shop.Groups.n
dwh.T = t
"#;
    let c = fixture(&model);
    c.raw
        .execute_batch("ALTER TABLE U ADD COLUMN NOTE INTEGER")
        .unwrap();
    publish_columns(
        &c,
        1,
        "ID,G,AMOUNT,NOTE",
        "(1,1,'update',1,77,1,1),(1,2,'update',2,77,1.0,1),(1,3,'update',3,20,3,1)",
    );
    c.run("U", &[]);
    c.run("T", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT LOW,TXT FROM T WHERE ID=77"),
        [vec![Integer(1), Text("1".into())]]
    );

    // NOTE is absent from every formula. The two observations remain
    // equal as numbers, but SQLite now reads the real observation first.
    publish_columns(&c, 2, "ID,G,AMOUNT,NOTE", "(2,1,'update',1,77,1,2)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.candidates(None), 0);
    assert_eq!(run.candidates(Some("N")), 0);
    assert_eq!(run.candidates(Some("LOW")), 2);
    assert_eq!(run.candidates(Some("TXT")), 2);
    assert_eq!(run.receipt.counters.written, 1);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,LOW,TXT,N FROM T ORDER BY ID"),
        rows(
            &c.dwh,
            "SELECT G,MIN(AMOUNT),CAST(MAX(AMOUNT) AS TEXT),COUNT(*) FROM U GROUP BY G ORDER BY G"
        )
    );
    assert_eq!(
        rows(&c.dwh, "SELECT key_ID,old_LOW,new_LOW,changed_LOW,changed_TXT,changed_N FROM T_CHANGES WHERE version=2"),
        [vec![Integer(77),Integer(1), Real(1.0), Integer(1), Integer(1), Integer(0)]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn sum_and_avg_use_fact_order_only_within_their_candidate_groups() {
    let model = managed_source()
        .replace("local u =", "User:declare(\"note\", tq.Integer)\nlocal u =")
        .replace("AMOUNT=true", "AMOUNT=true,NOTE=true")
        .replace("u.ID =", "u.NOTE = User.note\nu.ID =")
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.total = User.amount:sum{by=key}
Groups.mean = User.amount:avg{by=key}
Groups.n = User:count{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TOTAL = shop.Groups.total
t.MEAN = shop.Groups.mean
t.N = shop.Groups.n
dwh.T = t
"#;
    let c = fixture(&model);
    c.raw
        .execute_batch("ALTER TABLE U ADD COLUMN NOTE INTEGER")
        .unwrap();
    publish_columns(
        &c,
        1,
        "ID,G,AMOUNT,NOTE",
        "(1,1,'update',1,77,1e34,1),(1,2,'update',2,77,1e17,1),
         (1,3,'update',3,77,1.0,1),(1,4,'update',4,77,-1e17,1),
         (1,5,'update',5,77,-1e34,1),(1,6,'update',6,20,8.0,1)",
    );
    let verify = || {
        assert_eq!(
            rows(&c.dwh, "SELECT ID,TOTAL,MEAN,N FROM T ORDER BY ID"),
            rows(
                &c.dwh,
                "SELECT G,SUM(AMOUNT ORDER BY ID),AVG(AMOUNT ORDER BY ID),COUNT(*)
                           FROM U GROUP BY G ORDER BY G"
            )
        );
    };
    c.run("U", &[]);
    c.run("T", &[]);
    verify();

    // The adapter rewrites the row at the end. Native accumulation in
    // this new scan order would lose a different low-order contribution.
    publish_columns(&c, 2, "ID,G,AMOUNT,NOTE", "(2,1,'update',3,77,1.0,2)");
    c.run("U", &[]);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT ID FROM U WHERE G=77 ORDER BY rowid DESC LIMIT 1"
        ),
        [vec![Integer(3)]]
    );
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    for slot in [None, Some("N"), Some("TOTAL"), Some("MEAN")] {
        assert_eq!(run.candidates(slot), 0);
    }
    assert_eq!(run.receipt.counters.written, 0);
    verify();
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);

    // Two skipped publications cancel on group 77. Only the other
    // group's contribution changes between the consumer's two cuts.
    publish_columns(&c, 3, "ID,G,AMOUNT,NOTE", "(3,1,'update',1,77,2.0,1)");
    c.run("U", &[]);
    publish_columns(
        &c,
        4,
        "ID,G,AMOUNT,NOTE",
        "(4,1,'update',1,77,1e34,1),(4,2,'update',6,20,12.0,1)",
    );
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.candidates(None), 0);
    assert_eq!(run.candidates(Some("N")), 0);
    assert_eq!(run.candidates(Some("TOTAL")), 1);
    assert_eq!(run.candidates(Some("MEAN")), 1);
    assert_eq!(run.receipt.counters.written, 1);
    verify();
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn sum_does_not_require_a_computed_key_that_sqlite_cannot_read() {
    let model = unmanaged_source()
        .replace("tq.Integer, {inverse", "tq.String, {inverse")
        .replace(r#"table="U""#, r#"table="U",key={"ID"}"#)
        .replace(
            "u.ID = User.id",
            "local r = u:row{ID=tq.String}\nu[r.ID:lower()] = User.id",
        )
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.total = User.amount:sum{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TXT = shop.Groups.total:to_string()
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID TEXT, G INTEGER, AMOUNT);
             INSERT INTO U VALUES('A',77,1.0),('B',77,2.0);",
        )
        .unwrap();
    c.run("T", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT FROM T"),
        [vec![Integer(77), Text("3.0".into())]]
    );
    assert_eq!(c.run("T", &[]).plan.action, Action::Verify);
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn changing_only_a_filtered_facts_alternative_key_keeps_sums_in_sync() {
    let model = managed_source()
        .replace(
            "local u =",
            "User:declare(\"alt\", tq.Integer, {inverse=true})\nlocal u =",
        )
        .replace(r#"table="U","#, r#"table="U",key={"ID"},"#)
        .replace("AMOUNT=true", "AMOUNT=true,ALT=true")
        .replace("u.ID =", "u.ALT = User.alt\nu.ID =")
        + r#"
local F = User:filter(User.buyer:gt(0))
shop.F = F
local f = F:materialized_as{
    database="dwh",table="F",key={"ALT"},refresh={mode="incremental"}}
f.ALT = F.alt
f.G = F.buyer
f.AMOUNT = F.amount
dwh.F = f
local key = F.buyer
local Groups = key:image{"buyer_id"}
Groups.total = F.amount:sum{by=key}
Groups.mean = F.amount:avg{by=key}
Groups.n = User:count{by=User.buyer}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TOTAL = shop.Groups.total
t.MEAN = shop.Groups.mean
t.N = shop.Groups.n
dwh.T = t
"#;
    // Both metrics are injective. Exercise both rankings of the two
    // declarations for U, while F supplies only the ALT column.
    let swapped = model
        .replace("u.ALT = User.alt", "u.ALT = User.id")
        .replace("u.ID = User.id", "u.ID = User.alt")
        .replace("f.ALT = F.alt", "f.ALT = F.id");
    for model in [model, swapped] {
        let c = fixture(&model);
        c.raw
            .execute_batch("ALTER TABLE U ADD COLUMN ALT INTEGER")
            .unwrap();
        publish_columns(
            &c,
            1,
            "ID,G,AMOUNT,ALT",
            "(1,1,'update',1,77,1e34,1),(1,2,'update',2,77,1e17,2),
             (1,3,'update',3,77,1.0,3),(1,4,'update',4,77,-1e17,4),
             (1,5,'update',5,77,-1e34,5),(1,6,'update',6,20,8.0,6)",
        );
        for table in ["U", "F", "T"] {
            c.run(table, &[]);
        }
        publish_columns(&c, 2, "ID,G,AMOUNT,ALT", "(2,1,'update',3,77,1.0,8)");
        c.run("U", &[]);
        c.run("F", &[]);
        let run = c.run("T", &[]);
        assert_eq!(run.plan.action, Action::Incremental);
        assert!(run.candidates(Some("TOTAL")) > 0);
        assert!(run.candidates(Some("MEAN")) > 0);
        assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
    }
}

#[test]
fn verify_checks_unmanaged_numeric_representatives_before_recording_success() {
    let model = unmanaged_source()
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.low = User.amount:min{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TXT = shop.Groups.low:to_string()
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID INTEGER, G INTEGER, AMOUNT);
         INSERT INTO U VALUES(1,77,1),(2,77,1.0);",
        )
        .unwrap();
    let first = c.run("T", &[]);
    let state = || rows(&c.dwh, "SELECT ID,TXT,updated_at FROM T");
    let stored = state();
    assert_eq!(stored[0][1], Text("1".into()));

    let verified = c.run("T", &[]);
    assert_eq!(verified.plan.action, Action::Verify);
    assert_eq!(verified.plan.jobs.len(), 1);
    assert_eq!(
        verified.plan.jobs[0].role,
        typeql_protocol::refresh::JobRole::Check
    );
    assert_eq!(verified.receipt.publication, first.receipt.publication);
    assert_eq!(verified.receipt.counters.written, 0);
    assert_eq!(state(), stored);

    // Reordering preserves the ordinary table's content fingerprint.
    // Equal positions can no longer certify the old text projection.
    c.dwh
        .execute_batch("DELETE FROM U; INSERT INTO U VALUES(2,77,1.0),(1,77,1);")
        .unwrap();
    let error = c.reject("T", None);
    assert!(error.contains("use --full"), "{error}");
    assert!(!error.contains("old_TXT"), "{error}");
    assert_eq!(state(), stored);
    assert_eq!(
        rows(&c.dwh, "SELECT plan_id,(SELECT COUNT(*) FROM _tq_publications) FROM _tq_heads WHERE target='dwh.T'"),
        [vec![Text(verified.receipt.plan_id),Integer(1)]]
    );

    let refreshed = c.run("T", &["--full"]);
    assert_eq!(refreshed.receipt.positions, first.receipt.positions);
    assert_eq!(refreshed.receipt.counters.updated, 1);
    assert_eq!(state()[0][1], Text("1.0".into()));
    assert_eq!(
        c.run("T", &[]).receipt.publication,
        refreshed.receipt.publication
    );

    // The verification path remains read-only at the protocol boundary.
    let mut invalid = verified.plan;
    invalid.jobs[0].role = typeql_protocol::refresh::JobRole::Patch { batch: None };
    invalid.seal();
    assert!(invalid.validate().is_err());
}

#[test]
fn independent_observations_of_one_unmanaged_minimum_need_one_input_cut() {
    let model = unmanaged_source()
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
local txt = User.amount:min{by=key}:to_string()
Groups.low = txt:eq("1")
Groups.high = txt:eq("1.0")
shop.Groups = Groups
local m = shop.Groups:materialized_as{
    database="dwh",table="M",refresh={mode="incremental"}}
m.ID = shop.Groups.buyer_id
m.LOW = shop.Groups.low
dwh.M = m
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.LOW_TXT = shop.Groups.low
t.HIGH_TXT = shop.Groups.high
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID INTEGER, G INTEGER, AMOUNT);
         INSERT INTO U VALUES(1,77,1),(2,77,1.0);",
        )
        .unwrap();
    let m = c.run("M", &[]);
    assert!(!m.receipt.order_independent);
    assert_eq!(rows(&c.dwh, "SELECT LOW FROM M"), [vec![Integer(1)]]);

    // One expression cannot be equal to two different strings. A mixed
    // implementation using LOW from M and HIGH directly from U yields (1,1).
    c.dwh
        .execute_batch("DELETE FROM U; INSERT INTO U VALUES(2,77,1.0),(1,77,1);")
        .unwrap();
    assert!(c.reject("M", None).contains("use --full"));
    for (flags, action) in [
        (&[][..], Action::Initial),
        (&["--full"][..], Action::Full),
        (&[][..], Action::Verify),
    ] {
        let run = c.run("T", flags);
        assert_eq!(run.plan.action, action);
        assert_eq!(
            run.plan.read_strategy,
            typeql_protocol::refresh::ReadStrategy::BaseOnly
        );
        assert_eq!(run.receipt.positions, m.receipt.positions);
        assert_eq!(
            rows(&c.dwh, "SELECT ID, LOW_TXT, HIGH_TXT FROM T"),
            [vec![Integer(77), Integer(0), Integer(1)]]
        );
    }
}

#[test]
fn order_evidence_belongs_to_the_writing_run() {
    let model = unmanaged_source() + COPY;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID INTEGER, G INTEGER, AMOUNT);
         INSERT INTO U VALUES(1,77,1),(2,77,1.0);",
        )
        .unwrap();
    let first = c.run("T", &[]);
    assert!(first.receipt.order_independent);
    let mut invalid = first.receipt;
    invalid.order_independent = false;
    assert!(first.plan.accept(&invalid).is_err());
    let verified = c.run("T", &[]);
    assert_eq!(verified.plan.action, Action::Verify);
    assert!(verified.receipt.order_independent);

    // Neither Verify nor a partial migration can promote an unproven
    // predecessor, even if the current projection is independent of order.
    let reject_promotion = |mut plan: typeql_protocol::refresh::RefreshPlan| {
        let discovery = plan.request.discovery.as_mut().unwrap();
        discovery.previous.as_mut().unwrap().order_independent = false;
        plan.seal();
        assert!(plan.validate().is_err());
    };
    reject_promotion(verified.plan);
    c.revise(&model.replace("t.N = User.amount", "t.N = User.amount\nt.B = User.buyer"));
    let migrated = c.run("T", &[]).plan;
    assert_eq!(migrated.action, Action::Incremental);
    assert!(migrated.order_independent);
    reject_promotion(migrated);
}

#[test]
fn a_case_alias_cannot_circumvent_an_uninitialized_sqlite_writer() {
    let model = managed_source()
        + r#"
User:declare("label", tq.String)
local alias = User:materialized_as{database="dwh", table="u"}
alias.ID = User.id
alias.LABEL = User.label
dwh.A = alias
local t = User:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = User.id
t.LABEL = User.label
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE u(ID INTEGER, G INTEGER, AMOUNT, LABEL TEXT);
         INSERT INTO u VALUES(1,77,1,'unexpected');",
        )
        .unwrap();
    let plan = c.preview("T");
    assert_eq!(plan.action, Action::Unavailable);
    assert!(plan.jobs.is_empty());
    assert!(
        plan.diagnostics
            .iter()
            .any(|d| d.contains("aliases a SQLite writer")),
        "{plan:?}"
    );
}

//! The registry, the approval file and the two refresh processes belong to
//! the test consumer. Use the actual plan ID for recovery and the per-change
//! ID from --plan for one input schema transition.
use super::{fact_contracts::documented_lua, fixture::Run, recovery, rows, Action, Case, Integer};
use rusqlite::params;
use std::{fs, path::Path};
use typeql_protocol::refresh::{RefreshPlan, SchemaChange, SchemaDecision};

const PAYLOAD: &str = "ID INTEGER, VERSION INTEGER, AMOUNT REAL, DISCOUNT REAL, CURRENCY TEXT";
const MAPPING: &str = r#"{"ID":"ID","VERSION":"VERSION","AMOUNT":"AMOUNT","DISCOUNT":"DISCOUNT","CURRENCY":"CURRENCY"}"#;

fn model(policy: &str) -> String {
    let source = documented_lua(0)
        .replace("Deal:declare(\"version\", tq.Integer)", documented_lua(1))
        .replace("on_schema_change = \"compatible\",", "");
    if policy.is_empty() {
        source
    } else {
        source.replace(
            "changes = {",
            &format!("changes = {{ on_schema_change = \"{policy}\","),
        )
    }
}

fn raw(c: &Case, sql: &str) {
    c.trace(sql);
    c.raw.execute_batch(sql).unwrap();
}

fn register(c: &Case, schema: u64, payload: &str, mapping: &str) {
    let table = format!("DEALS_V{schema}");
    raw(
        c,
        &format!(
            "CREATE TABLE {table}(_batch_id INTEGER, _seq INTEGER, _op TEXT, {payload},
                              PRIMARY KEY(_batch_id,_seq));"
        ),
    );
    c.register_schema("raw.DEALS", schema, &table, mapping);
}

fn add_comment(c: &Case) {
    register(c, 3, &format!("{PAYLOAD}, COMMENT TEXT"), MAPPING);
}

fn publish(c: &Case, batch: u64, schema: u64, kind: &str, breaking: bool) {
    let sql = format!(
        "INSERT INTO BATCHES(source,batch_id,schema_version,kind,breaking,rows,published_at)
         SELECT 'raw.DEALS',?1,?2,?3,?4,count(*),1700000000+?1
         FROM DEALS_V{schema} WHERE _batch_id=?1"
    );
    c.raw
        .execute(&sql, params![batch, schema, kind, breaking])
        .unwrap();
}

fn initial(policy: &str, through: u64) -> Case {
    let c = Case::new(&model(policy));
    c.enable_schemas();
    register(&c, 2, PAYLOAD, MAPPING);
    // Materialize the whole accepted prefix, including all empty deliveries.
    raw(
        &c,
        &format!(
            "INSERT INTO DEALS_V2 VALUES (1,1,'update',17,2,100,0,NULL);
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<{through})
         INSERT INTO BATCHES(source,batch_id,schema_version,kind,breaking,rows,published_at)
         SELECT 'raw.DEALS',i,2,CASE i WHEN 1 THEN 'snapshot' ELSE 'delta' END,0,i=1,1700000000+i
         FROM n;"
        ),
    );
    let run = c.run("DEALS", &[]);
    assert_eq!(run.position("DEALS"), through);
    assert!(run.plan.schema_changes.is_empty());
    c
}

fn approve(c: &mut Case, ids: &[&str]) {
    let path = Path::new(c.dwh.path().unwrap()).with_file_name("approvals.json");
    fs::write(&path, serde_json::to_vec(ids).unwrap()).unwrap();
    c.schema_approvals = Some(path);
}

// Both databases must stay untouched by previews, blocked attempts and
// historical recovery, including first arrivals and publication metadata.
fn read_only<T>(c: &Case, operation: impl FnOnce() -> T) -> T {
    let stamp = || {
        (
            [&c.raw, &c.dwh].map(|db| rows(db, "PRAGMA data_version")),
            c.schema_approvals
                .as_ref()
                .map(|path| fs::read(path).unwrap()),
        )
    };
    let before = stamp();
    let result = operation();
    assert_eq!(stamp(), before);
    result
}

fn preview(c: &Case) -> RefreshPlan {
    read_only(c, || c.preview("DEALS"))
}

fn reject(c: &Case, diagnostic: &str) {
    let error = read_only(c, || c.reject("DEALS", None));
    assert!(error.contains(diagnostic), "expected {diagnostic}: {error}");
}

fn one(plan: &RefreshPlan, decision: SchemaDecision) -> &SchemaChange {
    let [change] = plan.schema_changes.as_slice() else {
        panic!("expected one change: {:?}", plan.schema_changes);
    };
    assert_eq!(change.decision, decision);
    assert!(!change.id.is_empty());
    assert_eq!(change.from.address.database, "raw");
    assert_eq!(change.from.address.table, "DEALS");
    assert_eq!(change.from.version + 1, change.batch_id);
    assert_ne!(change.previous.format, change.current.format);
    if matches!(
        decision,
        SchemaDecision::Stop | SchemaDecision::Incompatible
    ) {
        assert_eq!(plan.action, Action::MigrationRequired);
        assert!(plan.jobs.is_empty());
        assert!(!change.reason.is_empty());
    }
    change
}

fn comment_boundary(c: &Case, decision: SchemaDecision) -> String {
    let plan = preview(c);
    let change = one(&plan, decision);
    assert_eq!(
        (
            change.batch_id,
            change.previous.schema_version,
            change.current.schema_version
        ),
        (42, 2, 3)
    );
    assert!(
        change.differences.iter().any(|d| d.contains("COMMENT")),
        "{change:?}"
    );
    change.id.clone()
}

fn comment(c: &Case) {
    raw(
        c,
        "INSERT INTO DEALS_V3 VALUES(42,1,'update',17,2,100,0,NULL,'first note')",
    );
    publish(c, 42, 3, "delta", false);
}

fn amount(c: &Case) {
    raw(
        c,
        "INSERT INTO DEALS_V3 VALUES(43,1,'update',17,2,120,0,NULL,'new amount')",
    );
    publish(c, 43, 3, "delta", false);
}

fn through_43(c: &Case) {
    c.compare(
        "DEALS",
        "ID,VERSION,AMOUNT,DISCOUNT,CURRENCY,unixepoch(INGESTED_AT)",
        1,
        "SELECT 17,2,120.0,0.0,NULL,1700000001",
    );
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT count(*),count(DISTINCT batch_id),min(batch_id),max(batch_id) FROM _tq_batches"
        ),
        [vec![Integer(43), Integer(43), Integer(1), Integer(43)]]
    );
    assert_eq!(
        rows(&c.dwh, "SELECT count(*) FROM DEALS_CHANGES"),
        [vec![Integer(2)]]
    );
}

#[test]
fn default_policy_accepts_comment_without_a_logical_change() {
    let c = initial("", 41);
    add_comment(&c);
    assert!(preview(&c).schema_changes.is_empty());
    let state = || {
        (
            rows(&c.dwh, "SELECT * FROM DEALS"),
            rows(&c.dwh, "SELECT * FROM DEALS_CHANGES"),
        )
    };
    let before = state();
    comment(&c);
    let id = comment_boundary(&c, SchemaDecision::Compatible);
    let run = c.run("DEALS", &[]);
    assert_eq!(one(&run.plan, SchemaDecision::Compatible).id, id);
    assert_eq!(run.position("DEALS"), 42);
    assert_eq!(run.receipt.counters.written, 0);
    assert_eq!(state(), before);
    assert!(rows(
        &c.dwh,
        "SELECT name FROM pragma_table_info('DEALS') WHERE name='COMMENT'"
    )
    .is_empty());

    amount(&c);
    let next = c.run("DEALS", &[]);
    assert!(next.plan.schema_changes.is_empty());
    assert_eq!(next.position("DEALS"), 43);
    through_43(&c);
}

#[test]
fn one_approval_survives_rollback_and_lost_reply_but_not_the_next_boundary() {
    let mut c = initial("stop", 41);
    add_comment(&c);
    let registered = preview(&c);
    assert_eq!(registered.action, Action::Verify);
    assert!(registered.schema_changes.is_empty());

    comment(&c);
    let id = comment_boundary(&c, SchemaDecision::Stop);
    let blocked = read_only(&c, || c.reject("DEALS", None));
    for field in ["raw.DEALS", "42", "COMMENT", "stop", &id] {
        assert!(blocked.contains(field), "missing {field}: {blocked}");
    }
    amount(&c);
    assert_eq!(comment_boundary(&c, SchemaDecision::Stop), id);
    reject(&c, &id);
    assert_eq!(
        rows(&c.dwh, "SELECT max(batch_id) FROM _tq_batches"),
        [vec![Integer(41)]]
    );

    approve(&mut c, &[&id]);
    assert_eq!(comment_boundary(&c, SchemaDecision::Confirmed), id);
    let failure = read_only(&c, || c.reject("DEALS", Some("before_commit")));
    assert!(failure.contains("interrupted before_commit"), "{failure}");
    assert_eq!(comment_boundary(&c, SchemaDecision::Confirmed), id);
    let run = recovery::after_commit(&c, "DEALS", &[]);
    assert_eq!(run.position("DEALS"), 43);
    assert_eq!(one(&run.plan, SchemaDecision::Confirmed).id, id);
    through_43(&c);

    // Query the sealed receipt without any external approval. Repeated
    // ingestion must not reissue the transition or duplicate the journal.
    let path = c.schema_approvals.take().unwrap();
    let recovered = read_only(&c, || c.run("DEALS", &["--recover", &run.plan.plan_id]));
    assert_eq!(recovered.receipt, run.receipt);
    assert_eq!(recovered.plan.schema_changes, run.plan.schema_changes);
    let replay = c.run("DEALS", &[]);
    assert_eq!(replay.plan.action, Action::Verify);
    assert!(replay.plan.schema_changes.is_empty());
    through_43(&c);

    c.schema_approvals = Some(path);
    publish(&c, 44, 2, "delta", false);
    let plan = preview(&c);
    let next = one(&plan, SchemaDecision::Stop);
    assert_ne!(next.id, id);
    assert_eq!(
        (
            next.batch_id,
            next.previous.schema_version,
            next.current.schema_version
        ),
        (44, 3, 2)
    );
    reject(&c, &next.id);
    through_43(&c);
}

#[test]
fn the_prefix_stops_before_two_empty_deliveries_requiring_separate_approvals() {
    let mut c = initial("stop", 40);
    add_comment(&c);
    publish(&c, 41, 2, "delta", false);
    publish(&c, 42, 3, "delta", false);
    // Even a breaking snapshot with no rows must acknowledge its format.
    publish(&c, 43, 2, "snapshot", true);
    let queued = preview(&c);
    assert_eq!(queued.action, Action::MigrationRequired);
    assert_eq!(queued.schema_changes.len(), 2);

    c.max_batches = Some(1);
    let prefix = c.invoke("DEALS", &[], None);
    assert_eq!(prefix.status.code(), Some(3), "{prefix:?}");
    let accepted: Run = serde_json::from_slice(&prefix.stdout).unwrap();
    accepted.plan.accept(&accepted.receipt).unwrap();
    assert_eq!(accepted.plan.continuation(), Some((41, 43)));
    assert_eq!(accepted.position("DEALS"), 41);
    assert!(accepted.plan.schema_changes.is_empty());
    c.max_batches = None;

    let pending = preview(&c);
    let [first, second] = pending.schema_changes.as_slice() else {
        panic!("{:?}", pending.schema_changes);
    };
    assert_eq!((first.batch_id, second.batch_id), (42, 43));
    assert_ne!(first.id, second.id);
    approve(&mut c, &[&first.id]);
    let partial = preview(&c);
    assert_eq!(
        partial.schema_changes[0].decision,
        SchemaDecision::Confirmed
    );
    assert_eq!(partial.schema_changes[1].decision, SchemaDecision::Stop);
    reject(&c, &second.id);
    approve(&mut c, &[&first.id, &second.id]);
    let run = c.run("DEALS", &[]);
    assert_eq!(run.position("DEALS"), 43);
    assert_eq!(run.plan.schema_changes.len(), 2);
    assert!(run
        .plan
        .schema_changes
        .iter()
        .all(|change| change.decision == SchemaDecision::Confirmed));
    assert_eq!(run.receipt.counters.operations, 0);
    assert_eq!(run.receipt.counters.deleted, 1);
    assert!(rows(&c.dwh, "SELECT ID FROM DEALS").is_empty());
}

#[test]
fn policy_only_edits_apply_to_pending_boundaries_while_preserving_the_delivery() {
    let c = initial("stop", 1);
    add_comment(&c);
    publish(&c, 2, 3, "delta", false);
    let stopped = preview(&c);
    let id = &one(&stopped, SchemaDecision::Stop).id;
    let state = || {
        (
            rows(&c.dwh, "SELECT * FROM DEALS"),
            rows(&c.dwh, "SELECT * FROM DEALS_CHANGES"),
            rows(
                &c.dwh,
                "SELECT generation,batch FROM _tq_batches WHERE batch_id=1",
            ),
        )
    };
    let before = state();
    c.revise(&model("compatible"));
    let next = c.run("DEALS", &[]);
    assert_ne!(&one(&next.plan, SchemaDecision::Compatible).id, id);
    assert_eq!(next.position("DEALS"), 2);
    assert_eq!(state(), before);

    publish(&c, 3, 2, "delta", false);
    c.revise(&model("stop"));
    let pending = preview(&c);
    let blocked = one(&pending, SchemaDecision::Stop);
    assert_eq!(blocked.batch_id, 3);
    reject(&c, &blocked.id);
    assert_eq!(state(), before);
}

#[test]
fn physical_integer_in_a_number_slot_keeps_values_outside_the_exact_real_range() {
    let c = initial("compatible", 1);
    register(
        &c,
        3,
        &PAYLOAD.replace("AMOUNT REAL", "AMOUNT INTEGER"),
        MAPPING,
    );
    raw(
        &c,
        "INSERT INTO DEALS_V3 VALUES(2,1,'update',17,2,9007199254740993,0,NULL)",
    );
    publish(&c, 2, 3, "delta", false);
    let plan = preview(&c);
    let change = one(&plan, SchemaDecision::Compatible);
    let differences = change.differences.join(" ").to_ascii_uppercase();
    for field in ["AMOUNT", "INTEGER", "REAL"] {
        assert!(differences.contains(field), "{differences}");
    }
    let next = c.run("DEALS", &[]);
    assert_eq!(next.position("DEALS"), 2);
    assert_eq!(
        rows(&c.dwh, "SELECT AMOUNT FROM DEALS"),
        [vec![Integer(9_007_199_254_740_993)]]
    );
}

#[test]
fn approval_and_breaking_cannot_override_an_incompatible_type_or_a_closed_version_set() {
    for policy in ["compatible", "stop"] {
        let mut c = initial(policy, 1);
        register(
            &c,
            3,
            &PAYLOAD.replace("AMOUNT REAL", "AMOUNT TEXT"),
            MAPPING,
        );
        // No observations to sample. Compatibility must cover all possible values.
        publish(&c, 2, 3, "delta", true);
        let plan = preview(&c);
        let invalid = one(&plan, SchemaDecision::Incompatible);
        assert!(invalid.reason.contains("AMOUNT"), "{invalid:?}");
        approve(&mut c, &[&invalid.id]);
        one(&preview(&c), SchemaDecision::Incompatible);
        reject(&c, "AMOUNT");

        let mut c = initial(policy, 1);
        add_comment(&c);
        raw(
            &c,
            "INSERT INTO DEALS_V3 VALUES(2,1,'update',18,4,50,5,'EUR','valid format')",
        );
        publish(&c, 2, 3, "delta", true);
        let plan = preview(&c);
        if policy == "stop" {
            approve(&mut c, &[&one(&plan, SchemaDecision::Stop).id]);
            one(&preview(&c), SchemaDecision::Confirmed);
        } else {
            one(&plan, SchemaDecision::Compatible);
        }
        reject(&c, "invalid version for VERSION");
    }
}

#[test]
fn a_new_schema_must_describe_the_key_version_and_even_nullable_condition_values() {
    for missing in ["ID", "VERSION", "DISCOUNT"] {
        let c = initial("compatible", 1);
        let payload = PAYLOAD
            .split(", ")
            .filter(|s| !s.starts_with(missing))
            .collect::<Vec<_>>()
            .join(", ");
        let mut mapping: serde_json::Value = serde_json::from_str(MAPPING).unwrap();
        mapping.as_object_mut().unwrap().remove(missing);
        register(&c, 3, &payload, &mapping.to_string());
        publish(&c, 2, 3, "snapshot", true);
        reject(&c, missing);
    }
}

#[test]
fn a_previously_approved_plan_cannot_cover_a_missing_or_mismatched_schema() {
    let mut c = initial("stop", 1);
    add_comment(&c);
    publish(&c, 2, 3, "delta", true);
    let plan = preview(&c);
    approve(&mut c, &[&one(&plan, SchemaDecision::Stop).id]);
    one(&preview(&c), SchemaDecision::Confirmed);

    // Simulate supplier damage, including a change to an unused column.
    raw(&c, "DELETE FROM SCHEMAS WHERE schema_version=3");
    reject(&c, "missing schema 3");
    c.register_schema("raw.DEALS", 3, "DEALS_V3", MAPPING);
    raw(&c, "ALTER TABLE DEALS_V3 ADD COLUMN NOTE TEXT");
    reject(&c, "physical layout differs from SCHEMAS");

    // A replacement that now matches the table also changes the approved
    // fingerprint. The old file must no longer acknowledge this boundary.
    raw(&c, "DELETE FROM SCHEMAS WHERE schema_version=3");
    c.register_schema("raw.DEALS", 3, "DEALS_V3", MAPPING);
    let replanned = preview(&c);
    let changed = one(&replanned, SchemaDecision::Stop);
    assert_ne!(changed.id, plan.schema_changes[0].id);
    reject(&c, &changed.id);
}

#[test]
fn even_consistent_physical_and_registry_edits_cannot_replace_an_accepted_schema() {
    let mut c = initial("stop", 1);
    add_comment(&c);
    publish(&c, 2, 3, "delta", true);
    let plan = preview(&c);
    approve(&mut c, &[&one(&plan, SchemaDecision::Stop).id]);
    // The modified description now agrees with the physical table, but it
    // disagrees with the immutable fingerprint already stored for batch 1.
    raw(
        &c,
        "ALTER TABLE DEALS_V2 ADD COLUMN LEGACY TEXT;
            DELETE FROM SCHEMAS WHERE schema_version=2",
    );
    c.register_schema("raw.DEALS", 2, "DEALS_V2", MAPPING);
    reject(&c, "replay fingerprint mismatch");
}

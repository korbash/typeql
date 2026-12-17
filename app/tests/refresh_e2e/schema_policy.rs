//! The registry, the approval file and the two refresh processes belong to
//! the test consumer. Use the actual plan ID for recovery and the per-change
//! ID from --plan for one input schema transition.
use super::{example, recovery, rows, Action, Case, Deal, Integer};
use std::{fs, path::Path};
use typeql_protocol::refresh::{RefreshPlan, SchemaChange, SchemaDecision};

const PAYLOAD:&str="id INTEGER NOT NULL, revision INTEGER NOT NULL, BUYER_ID INTEGER NOT NULL, AMOUNT REAL, STATUS TEXT NOT NULL";
const MAPPING: &str = r#"{"id":"id","BUYER_ID":"BUYER_ID","AMOUNT":"AMOUNT","STATUS":"STATUS"}"#;
fn model(policy: &str) -> String {
    let source = example::model();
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
    c.raw.execute_batch(sql).unwrap();
}
fn register(c: &Case, id: u64, payload: &str, mapping: &str) {
    raw(
        c,
        &format!("CREATE TABLE DEALS_V{id}(_batch_id INTEGER NOT NULL,{payload})"),
    );
    c.register_schema("DEALS", id, 1, &format!("DEALS_V{id}"), Some(mapping));
}
fn add_comment(c: &Case) {
    register(c, 3, &format!("{PAYLOAD}, COMMENT TEXT"), MAPPING);
}
fn publish(c: &Case, batch: u64, schema: u64, breaking: bool) {
    if schema == 2 {
        c.stage(batch, &[Deal(17, 7, Some(100), "paid")]);
    } else {
        raw(
            c,
            &format!("INSERT INTO DEALS_V3 VALUES({batch},17,{batch},7,100,'paid','note')"),
        );
    }
    c.draft("DEALS", batch, breaking);
}
fn initial(policy: &str, through: u64) -> Case {
    let c = Case::new(&model(policy));
    c.users(7..=7);
    c.stage(1, &[Deal(17, 7, Some(100), "paid")]);
    for i in 1..=through {
        c.draft("DEALS", i, false);
    }
    let run = c.run("DEALS_HISTORY", &[]);
    assert_eq!(run.position("DEALS"), through);
    assert!(run.plan.schema_changes.is_empty());
    c.run("DEALS", &[]);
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
    read_only(c, || c.preview("DEALS_HISTORY"))
}

fn reject(c: &Case) {
    read_only(c, || c.reject("DEALS_HISTORY", None));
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
    publish(c, 42, 3, false);
}
fn amount(c: &Case) {
    raw(
        c,
        "INSERT INTO DEALS_V3 VALUES(43,17,43,7,120,'paid','new amount')",
    );
    c.draft("DEALS", 43, false);
}
fn through_43(c: &Case) {
    c.run("DEALS", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,CAST(AMOUNT AS INTEGER) FROM DEALS"),
        [vec![Integer(17), Integer(120)]]
    );
    assert_eq!(
        rows(
            &c.raw,
            "SELECT count(*),min(batch_id),max(batch_id) FROM BATCHES WHERE source='raw.DEALS'"
        ),
        [vec![Integer(43), Integer(1), Integer(43)]]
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
    let run = c.run("DEALS_HISTORY", &[]);
    assert_eq!(one(&run.plan, SchemaDecision::Compatible).id, id);
    assert_eq!(run.position("DEALS"), 42);
    assert_eq!(run.receipt.counters.inserted, 1);
    assert_eq!(c.run("DEALS", &[]).receipt.counters.written, 0);
    assert_eq!(state(), before);
    assert!(rows(
        &c.dwh,
        "SELECT name FROM pragma_table_info('DEALS') WHERE name='COMMENT'"
    )
    .is_empty());

    amount(&c);
    let next = c.run("DEALS_HISTORY", &[]);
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
    let blocked = read_only(&c, || c.reject("DEALS_HISTORY", None));
    for field in ["raw.DEALS", "42", "COMMENT", "stop", &id] {
        assert!(blocked.contains(field), "missing {field}: {blocked}");
    }
    amount(&c);
    assert_eq!(comment_boundary(&c, SchemaDecision::Stop), id);
    reject(&c);
    assert_eq!(
        rows(
            &c.raw,
            "SELECT max(batch_id) FROM BATCHES WHERE source='raw.DEALS'"
        ),
        [vec![Integer(41)]]
    );

    approve(&mut c, &[&id]);
    assert_eq!(comment_boundary(&c, SchemaDecision::Confirmed), id);
    let failure = read_only(&c, || c.reject("DEALS_HISTORY", Some("before_commit")));
    assert!(failure.contains("interrupted before_commit"), "{failure}");
    assert_eq!(comment_boundary(&c, SchemaDecision::Confirmed), id);
    let run = recovery::after_commit(&c, "DEALS_HISTORY", &[]);
    assert_eq!(run.position("DEALS"), 43);
    assert_eq!(one(&run.plan, SchemaDecision::Confirmed).id, id);
    through_43(&c);

    // Query the sealed receipt without any external approval. Repeated
    // ingestion must not reissue the transition or duplicate the journal.
    let path = c.schema_approvals.take().unwrap();
    let recovered = read_only(&c, || {
        c.run("DEALS_HISTORY", &["--recover", &run.plan.plan_id])
    });
    assert_eq!(recovered.receipt, run.receipt);
    assert_eq!(recovered.plan.schema_changes, run.plan.schema_changes);
    let replay = c.run("DEALS_HISTORY", &[]);
    assert_eq!(replay.plan.action, Action::Verify);
    assert!(replay.plan.schema_changes.is_empty());
    through_43(&c);

    c.schema_approvals = Some(path);
    publish(&c, 44, 2, false);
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
    reject(&c);
    through_43(&c);
}

#[test]
fn policy_only_edits_apply_at_the_next_boundary() {
    let c = initial("stop", 1);
    add_comment(&c);
    publish(&c, 2, 3, false);
    let id = one(&preview(&c), SchemaDecision::Stop).id.clone();
    let original = rows(&c.dwh, "SELECT * FROM DEALS_HISTORY WHERE BATCH_ID=1");
    c.revise(&model("compatible"));
    let next = c.run("DEALS_HISTORY", &[]);
    assert_ne!(one(&next.plan, SchemaDecision::Compatible).id, id);
    assert_eq!(next.position("DEALS"), 2);
    assert_eq!(
        rows(&c.dwh, "SELECT * FROM DEALS_HISTORY WHERE BATCH_ID=1"),
        original
    );
    publish(&c, 3, 2, false);
    c.revise(&model("stop"));
    one(&preview(&c), SchemaDecision::Stop);
    reject(&c);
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
        "INSERT INTO DEALS_V3 VALUES(2,17,2,7,9007199254740993,'paid')",
    );
    c.draft("DEALS", 2, false);
    let plan = preview(&c);
    one(&plan, SchemaDecision::Compatible);
    c.run("DEALS_HISTORY", &[]);
    c.run("DEALS", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT AMOUNT FROM DEALS"),
        [vec![Integer(9007199254740993)]]
    );
}
#[test]
fn approval_and_breaking_cannot_override_an_incompatible_type() {
    for policy in ["stop", "compatible"] {
        let mut c = initial(policy, 1);
        register(
            &c,
            3,
            &PAYLOAD.replace("AMOUNT REAL", "AMOUNT TEXT"),
            MAPPING,
        );
        raw(&c, "INSERT INTO DEALS_V3 VALUES(2,17,2,7,'100','paid')");
        c.draft("DEALS", 2, true);
        let plan = preview(&c);
        let invalid = one(&plan, SchemaDecision::Incompatible);
        approve(&mut c, &[&invalid.id]);
        one(&preview(&c), SchemaDecision::Incompatible);
        reject(&c);
    }
}
#[test]
fn a_new_schema_must_describe_the_key_revision_and_even_nullable_values() {
    for missing in ["id", "revision", "AMOUNT"] {
        let c = initial("compatible", 1);
        add_comment(&c);
        publish(&c, 2, 3, true);
        raw(&c,&format!("UPDATE SCHEMAS SET columns=json_remove(columns,'$.{missing}'),layout=json_remove(layout,'$.{missing}') WHERE input_table='DEALS_V3'"));
        reject(&c);
    }
}
#[test]
fn a_previously_approved_plan_cannot_cover_a_missing_or_mismatched_schema() {
    let mut c = initial("stop", 1);
    add_comment(&c);
    publish(&c, 2, 3, true);
    let plan = preview(&c);
    approve(&mut c, &[&one(&plan, SchemaDecision::Stop).id]);
    one(&preview(&c), SchemaDecision::Confirmed);

    // Simulate supplier damage, including a change to an unused column.
    raw(
        &c,
        "DELETE FROM SCHEMAS WHERE source='raw.DEALS' AND schema_version=3",
    );
    reject(&c);
    c.register_schema("DEALS", 3, 1, "DEALS_V3", Some(MAPPING));
    raw(&c, "ALTER TABLE DEALS_V3 ADD COLUMN NOTE TEXT");
    reject(&c);

    // A replacement that now matches the table also changes the approved
    // fingerprint. The old file must no longer acknowledge this boundary.
    raw(
        &c,
        "DELETE FROM SCHEMAS WHERE source='raw.DEALS' AND schema_version=3",
    );
    c.register_schema("DEALS", 3, 1, "DEALS_V3", Some(MAPPING));
    raw(
        &c,
        "DELETE FROM _TQ_DRAFTS WHERE source='raw.DEALS' AND batch_id=2",
    );
    c.draft("DEALS", 2, true);
    let replanned = preview(&c);
    let changed = one(&replanned, SchemaDecision::Stop);
    assert_ne!(changed.id, plan.schema_changes[0].id);
    reject(&c);
}

#[test]
fn even_consistent_physical_and_registry_edits_cannot_replace_an_accepted_schema() {
    let mut c = initial("stop", 1);
    add_comment(&c);
    publish(&c, 2, 3, true);
    let plan = preview(&c);
    approve(&mut c, &[&one(&plan, SchemaDecision::Stop).id]);
    // The modified description now agrees with the physical table, but it
    // disagrees with the immutable fingerprint already stored for batch 1.
    raw(
        &c,
        "ALTER TABLE DEALS ADD COLUMN LEGACY TEXT;
            DELETE FROM SCHEMAS WHERE source='raw.DEALS' AND schema_version=2",
    );
    c.register_schema("DEALS", 2, 1, "DEALS", Some(MAPPING));
    reject(&c);
}

#[test]
fn consecutive_boundaries_require_separate_approvals_and_apply_together() {
    let mut c = initial("stop", 40);
    add_comment(&c);
    publish(&c, 41, 2, false);
    publish(&c, 42, 3, false);
    // A breaking return to the first format is a third boundary of the same kind.
    publish(&c, 43, 2, true);
    let queued = preview(&c);
    assert_eq!(queued.action, Action::MigrationRequired);
    assert_eq!(queued.schema_changes.len(), 2);
    let ids = queued
        .schema_changes
        .iter()
        .map(|change| (change.batch_id, change.id.clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        ids.iter().map(|(batch, _)| *batch).collect::<Vec<_>>(),
        [42, 43]
    );
    assert_ne!(ids[0].1, ids[1].1);
    approve(&mut c, &[&ids[0].1]);
    let partial = preview(&c);
    assert_eq!(
        partial.schema_changes[0].decision,
        SchemaDecision::Confirmed
    );
    assert_eq!(partial.schema_changes[1].decision, SchemaDecision::Stop);
    reject(&c);
    approve(&mut c, &[&ids[0].1, &ids[1].1]);
    let run = c.run("DEALS_HISTORY", &[]);
    assert_eq!(run.position("DEALS"), 43);
    assert_eq!(run.plan.schema_changes.len(), 2);
    assert!(run
        .plan
        .schema_changes
        .iter()
        .all(|change| change.decision == SchemaDecision::Confirmed));
    assert_eq!(run.receipt.counters.inserted, 3);
}

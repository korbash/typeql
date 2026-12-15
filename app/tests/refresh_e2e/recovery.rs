//! Exercise rollback and generation changes through both production entry points.
use super::{
    example,
    fixture::{deliveries, Run, DEAL_COLUMNS},
    initial, rows, Action, Case, Deal,
};
use rusqlite::types::Value;
use std::process::Output;
use typeql_protocol::refresh::RefreshReceipt;

// Include schema and publication metadata. A failed reset must roll back
// table renames as well as rows, receipts, input positions and head pointers.
fn state(c: &Case) -> Vec<(String, Vec<Vec<Value>>)> {
    let mut snapshot = vec![(
        "schema".into(),
        rows(
            &c.dwh,
            "SELECT type,name,sql FROM sqlite_schema ORDER BY type,name",
        ),
    )];
    // Include per-source first-seen tables and archived generations as well
    // as the current targets, journals and publication metadata.
    let mut tables = c
        .dwh
        .prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name")
        .unwrap();
    for table in tables.query_map([], |r| r.get::<_, String>(0)).unwrap() {
        let table = table.unwrap();
        let sql = format!(
            "SELECT * FROM \"{}\" ORDER BY rowid",
            table.replace('"', "\"\"")
        );
        snapshot.push((table, rows(&c.dwh, &sql)));
    }
    snapshot
}

fn plan_id(output: &Output) -> &str {
    std::str::from_utf8(&output.stderr)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("refresh plan_id="))
        .unwrap_or_else(|| panic!("missing recovery ID: {output:?}"))
}

pub(super) fn interrupted(c: &Case, target: &str, flags: &[&str], phase: &str) {
    let output = c.invoke(target, flags, Some(phase));
    assert!(!output.status.success(), "{target} {phase}: {output:?}");
    assert!(output.stdout.is_empty(), "unexpected receipt: {output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(&format!("interrupted {phase}")),
        "did not reach {phase}: {output:?}"
    );
    let recover = c.invoke(target, &["--recover", plan_id(&output)], None);
    assert!(
        !recover.status.success() && recover.stdout.is_empty(),
        "{recover:?}"
    );
    assert!(String::from_utf8_lossy(&recover.stderr).contains("no committed run"));
}

fn before_commit(c: &Case, target: &str, flags: &[&str]) {
    let before = state(c);
    for phase in ["before_prepare", "during_prepare", "before_commit"] {
        interrupted(c, target, flags, phase);
        assert_eq!(state(c), before, "{target} {phase}");
    }
}

fn head(c: &Case, target: &str) -> RefreshReceipt {
    let json: String = c
        .dwh
        .query_row(
            "SELECT receipt FROM _tq_heads JOIN _tq_runs USING(plan_id) WHERE target=?",
            [format!("dwh.{target}")],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&json).unwrap()
}

pub(super) fn after_commit(c: &Case, target: &str, flags: &[&str]) -> Run {
    let output = c.invoke(target, flags, Some("after_commit"));
    assert!(output.status.success(), "{output:?}");
    let run: Run = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan_id(&output), run.plan.plan_id);
    assert_eq!(run.receipt, head(c, target));
    run.plan.accept(&run.receipt).unwrap();
    run
}

#[test]
fn interrupted_processing_keeps_metadata_and_rows_at_the_same_cut() {
    let c = initial();
    c.stage(2, &[Deal(20, 9, Some(90), "paid")]);
    c.publish("DEALS", 2, "delta", false);
    before_commit(&c, "DEALS", &[]);

    // Loss of the reply after commit is different: the complete receipt
    // must already be durable and retry must not publish the same delta.
    let committed = after_commit(&c, "DEALS", &[]).receipt;
    assert_eq!(committed.publication.version, 2);
    assert_eq!(committed.positions[0].version, 2);
    assert_eq!(committed.counters.updated, 1);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT (SELECT count(*) FROM DEALS_CHANGES WHERE version=2),
                    (SELECT count(*) FROM _tq_batches WHERE target='dwh.DEALS' AND batch_id=2),
                    (SELECT count(*) FROM _tq_publications WHERE target='dwh.DEALS' AND version=2)"
        ),
        vec![vec![Value::Integer(1); 3]]
    );
    c.check_deals();
    let history = || {
        ["DEALS", "DEALS_CHANGES", "_tq_batches", "_tq_publications"]
            .map(|table| rows(&c.dwh, &format!("SELECT * FROM {table} ORDER BY rowid")))
    };
    let before = state(&c);
    let recovered = c.run("DEALS", &["--recover", &committed.plan_id]);
    assert_eq!(recovered.receipt, committed);
    assert_eq!(state(&c), before);
    let applied = history();
    let fresh = c.run("DEALS", &[]);
    assert_eq!(fresh.plan.action, Action::Verify);
    assert_eq!(fresh.receipt.publication, committed.publication);
    assert_eq!(fresh.receipt.positions, committed.positions);
    assert_eq!(history(), applied);
    before_commit(&c, "BUYER_TOTALS", &[]);
    let totals = c.run("BUYER_TOTALS", &[]);
    assert!(totals.receipt.positions.contains(&committed.publication));
    c.check_totals();
}

#[test]
fn full_recovery_survives_process_loss_and_later_publications() {
    let c = initial();
    let target = "BUYER_TOTALS";
    let automatic = after_commit(&c, target, &["--full"]);
    assert_eq!(automatic.plan.action, Action::Full);
    assert_eq!(automatic.receipt.publication.version, 2);

    // Both the executing adapter and the first recovery process exit.
    // The caller has only the ID logged before sending Execute.
    let lost = c.invoke(target, &["--full"], Some("after_commit_offline"));
    assert!(!lost.status.success() && lost.stdout.is_empty(), "{lost:?}");
    let id = plan_id(&lost);
    assert!(String::from_utf8_lossy(&lost.stderr).contains(&format!("--recover {id}")));
    let original = head(&c, target);
    assert_eq!(original.plan_id, id);
    assert_eq!(original.publication.version, 3);

    // A genuinely new --full is a new publication. Lookups still return
    // the historical run, even without the corresponding Lua definition.
    let fresh = c.run(target, &["--full"]);
    assert_eq!(fresh.receipt.publication.version, 4);
    c.revise("error('the current model must not be used by recovery')");
    let before = state(&c);
    for _ in 0..2 {
        let run = c.run(target, &["--recover", id]);
        assert_eq!(run.receipt, original);
        assert_eq!(run.plan.plan_id, id);
        run.plan.accept(&run.receipt).unwrap();
    }
    let wrong = c.invoke("DEALS", &["--recover", id], None);
    assert!(!wrong.status.success() && wrong.stdout.is_empty());
    assert_eq!(state(&c), before);
}

#[test]
fn mismatched_reply_is_rejected_even_when_recovery_could_succeed() {
    let c = initial();
    let output = c.invoke("BUYER_TOTALS", &["--full"], Some("wrong_receipt"));
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "{output:?}"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("receipt does not match"));
    let before = state(&c);
    let run = c.run("BUYER_TOTALS", &["--recover", plan_id(&output)]);
    assert_eq!(run.receipt, head(&c, "BUYER_TOTALS"));
    assert_eq!(state(&c), before);
}

#[test]
fn recovery_rejects_an_inconsistent_saved_cut_without_republishing() {
    let c = initial();
    let mut damaged = head(&c, "DEALS");
    damaged.positions[0].version += 1;
    c.dwh
        .execute(
            "UPDATE _tq_runs SET receipt=? WHERE plan_id=?",
            [
                serde_json::to_string(&damaged).unwrap(),
                damaged.plan_id.clone(),
            ],
        )
        .unwrap();
    let before = state(&c);
    let output = c.invoke("DEALS", &["--recover", &damaged.plan_id], None);
    assert!(!output.status.success() && output.stdout.is_empty());
    assert_eq!(state(&c), before);
}

#[test]
fn source_reset_requires_a_new_snapshot_and_explicit_dependent_rebuild() {
    let c = initial();
    let old_deals = head(&c, "DEALS");
    let old_totals = head(&c, "BUYER_TOTALS");
    let before = state(&c);
    let same_input = c.invoke("DEALS", &["--reset"], None);
    assert!(!same_input.status.success() && same_input.stdout.is_empty());
    assert!(String::from_utf8_lossy(&same_input.stderr).contains("new input address"));

    c.revise(&example::model().replace(
        r#"database = "raw", table = "DEALS""#,
        r#"database = "raw", table = "DEALS_V2""#,
    ));
    c.raw
        .execute_batch(
            "CREATE TABLE DEALS_V2 AS SELECT * FROM DEALS WHERE 0;
         INSERT INTO DEALS_V2(_batch_id,_seq,_op,ID,BUYER_ID,AMOUNT,STATUS,VERSION)
         VALUES (1,1,'update',17,12,70,'paid',1), (1,2,'update',30,8,NULL,'paid',1);",
        )
        .unwrap();
    let unconfirmed = c.invoke("DEALS", &["--reset"], None);
    assert!(!unconfirmed.status.success() && unconfirmed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&unconfirmed.stderr).contains("snapshot"));
    // Changing the buyer of 17 and removing old deals requires a breaking snapshot.
    // The new address starts at batch 1 again, but its snapshot arrived later.
    c.raw
        .execute_batch(
            "INSERT INTO BATCHES(source,batch_id,kind,breaking,rows,published_at)
             VALUES ('raw.DEALS_V2',1,'snapshot',1,2,1700000042)",
        )
        .unwrap();
    let implicit = c.invoke("DEALS", &[], None);
    assert!(!implicit.status.success() && implicit.stdout.is_empty());
    assert!(String::from_utf8_lossy(&implicit.stderr).contains("explicit reset"));
    assert_eq!(state(&c), before);

    before_commit(&c, "DEALS", &["--reset"]);
    let source = after_commit(&c, "DEALS", &["--reset"]);
    assert_eq!(source.plan.action, Action::Reset);
    assert_eq!(
        source.receipt.predecessor.as_ref(),
        Some(&old_deals.publication)
    );
    let cut = &source.receipt.publication;
    assert_ne!(cut.generation, old_deals.publication.generation);
    assert_eq!(cut.version, 1);
    assert_eq!(source.position("DEALS_V2"), 1);
    c.compare(
        "DEALS",
        DEAL_COLUMNS,
        1,
        &format!(
            "SELECT d.ID,d.BUYER_ID,d.AMOUNT,d.STATUS,d.VERSION,
                    coalesce(old.INGESTED_AT,d.INGESTED_AT)
             FROM ({}) d LEFT JOIN live_deals old ON old.ID=d.ID",
            deliveries("main", "DEALS_V2")
        ),
    );

    // Both versions are numbered one. The changed generation still blocks
    // ordinary incremental processing, including an explicit apply attempt.
    let after_reset = state(&c);
    let restored = c.run("DEALS", &["--recover", &source.plan.plan_id]);
    assert_eq!(restored.plan, source.plan);
    assert_eq!(restored.receipt, source.receipt);
    assert_eq!(state(&c), after_reset);
    assert_eq!(c.preview("BUYER_TOTALS").action, Action::FullRequired);
    let blocked = c.invoke("BUYER_TOTALS", &[], None);
    assert!(!blocked.status.success());
    let report: serde_json::Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(report["plan"]["action"], "full_required");
    assert!(report["receipt"].is_null());
    assert_eq!(state(&c), after_reset);

    before_commit(&c, "BUYER_TOTALS", &["--full"]);
    let child = after_commit(&c, "BUYER_TOTALS", &["--full"]);
    assert_eq!(child.plan.action, Action::Reset);
    assert_eq!(
        child.receipt.predecessor.as_ref(),
        Some(&old_totals.publication)
    );
    assert_ne!(
        child.receipt.publication.generation,
        old_totals.publication.generation
    );
    assert_eq!(child.receipt.publication.version, 1);
    assert!(child.receipt.positions.contains(cut));
    c.compare(
        "BUYER_TOTALS",
        "BUYER_ID,TOTAL,DEALS",
        1,
        "SELECT BUYER_ID,SUM(AMOUNT),COUNT(*) FROM DEALS_V2 WHERE STATUS='paid' GROUP BY BUYER_ID",
    );
    for receipt in [old_deals, old_totals] {
        let table = receipt.publication.address.table;
        for suffix in ["", "_CHANGES"] {
            let name = format!("{table}{suffix}");
            let archive = format!("_tq_archive_{}{suffix}", receipt.publication.generation);
            let archived = rows(
                &c.dwh,
                &format!("SELECT * FROM \"{archive}\" ORDER BY rowid"),
            );
            assert_eq!(archived, before.iter().find(|(t, _)| t == &name).unwrap().1);
        }
    }
}

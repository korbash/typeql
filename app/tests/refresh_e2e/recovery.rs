//! Exercise rollback and generation changes through both production entry points.
use super::{example, initial, rows, Action, Case, Deal};
use rusqlite::types::Value;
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
    for table in [
        "USERS",
        "USERS_CHANGES",
        "DEALS",
        "DEALS_CHANGES",
        "BUYER_TOTALS",
        "BUYER_TOTALS_CHANGES",
        "_tq_heads",
        "_tq_publications",
        "_tq_runs",
        "_tq_batches",
    ] {
        snapshot.push((
            table.into(),
            rows(&c.dwh, &format!("SELECT * FROM {table} ORDER BY rowid")),
        ));
    }
    snapshot
}

fn interrupted(c: &Case, target: &str, flags: &[&str], phase: &str) {
    let output = c.invoke(target, flags, Some(phase));
    assert!(!output.status.success(), "{target} {phase}: {output:?}");
    assert!(output.stdout.is_empty(), "unexpected receipt: {output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(&format!("interrupted {phase}")),
        "did not reach {phase}: {output:?}"
    );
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

#[test]
fn interrupted_processing_keeps_metadata_and_rows_at_the_same_cut() {
    let c = initial();
    c.stage(2, &[Deal(20, 9, Some(90), "paid")]);
    c.publish("DEALS", 2, "delta", false);
    before_commit(&c, "DEALS", &[]);

    // Loss of the reply after commit is different: the complete receipt
    // must already be durable and retry must not publish the same delta.
    interrupted(&c, "DEALS", &[], "after_commit");
    let committed = head(&c, "DEALS");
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
    let applied = history();
    let retry = c.run("DEALS", &[]);
    assert_eq!(retry.plan.action, Action::Verify);
    assert_eq!(retry.receipt.publication, committed.publication);
    assert_eq!(retry.receipt.positions, committed.positions);
    assert_eq!(history(), applied);
    before_commit(&c, "BUYER_TOTALS", &[]);
    let totals = c.run("BUYER_TOTALS", &[]);
    assert!(totals.receipt.positions.contains(&committed.publication));
    c.check_totals();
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
         INSERT INTO DEALS_V2(_batch_id,_seq,_op,ID,BUYER_ID,AMOUNT,STATUS)
         VALUES (1,1,'update',17,12,70,'paid'), (1,2,'update',30,8,NULL,'paid');",
        )
        .unwrap();
    let unconfirmed = c.invoke("DEALS", &["--reset"], None);
    assert!(!unconfirmed.status.success() && unconfirmed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&unconfirmed.stderr).contains("snapshot"));
    c.publish("DEALS_V2", 1, "snapshot", false);
    let implicit = c.invoke("DEALS", &[], None);
    assert!(!implicit.status.success() && implicit.stdout.is_empty());
    assert!(String::from_utf8_lossy(&implicit.stderr).contains("explicit reset"));
    assert_eq!(state(&c), before);

    before_commit(&c, "DEALS", &["--reset"]);
    let source = c.run("DEALS", &["--reset"]);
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
        "ID,BUYER_ID,AMOUNT,STATUS",
        1,
        "SELECT ID,BUYER_ID,AMOUNT,STATUS FROM DEALS_V2",
    );

    // Both versions are numbered one. The changed generation still blocks
    // ordinary incremental processing, including an explicit apply attempt.
    let after_reset = state(&c);
    assert_eq!(c.preview("BUYER_TOTALS").action, Action::FullRequired);
    let blocked = c.invoke("BUYER_TOTALS", &[], None);
    assert!(!blocked.status.success());
    let report: serde_json::Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(report["plan"]["action"], "full_required");
    assert!(report["receipt"].is_null());
    assert_eq!(state(&c), after_reset);

    before_commit(&c, "BUYER_TOTALS", &["--full"]);
    let child = c.run("BUYER_TOTALS", &["--full"]);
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

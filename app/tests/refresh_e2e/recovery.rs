//! Exercise rollback and generation changes through both production entry points.
use super::{fixture::Run, initial, rows, Action, Case, Deal};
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
    c.publish("DEALS", 2, false);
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
                    (SELECT count(*) FROM DEALS_HISTORY WHERE BATCH_ID=2),
                    (SELECT count(*) FROM _tq_publications WHERE target='dwh.DEALS' AND version=2)"
        ),
        vec![vec![Value::Integer(1); 3]]
    );
    c.check_deals();
    let history = || {
        [
            "DEALS",
            "DEALS_CHANGES",
            "DEALS_HISTORY",
            "_tq_publications",
        ]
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
fn committed_write_timeout_recovers_once_and_releases_the_next_writer() {
    let c = initial();
    let target = "BUYER_TOTALS";
    let output = c.invoke(target, &["--full"], Some("after_commit_timeout"));
    assert!(output.status.success(), "{output:?}");
    let run: Run = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan_id(&output), run.plan.plan_id);
    run.plan.accept(&run.receipt).unwrap();
    assert_eq!(run.receipt, head(&c, target));
    assert_eq!(run.receipt.publication.version, 2);

    let next = c.run(target, &["--full"]);
    assert_eq!(next.receipt.publication.version, 3);
    assert_eq!(
        c.run(target, &["--recover", &run.plan.plan_id]).receipt,
        run.receipt
    );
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

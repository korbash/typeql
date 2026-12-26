//! Run the published two-family example through Lua, the compiler, the
//! external SQLite adapter and recovery, including both orders of a cycle.
use super::{fixture::Run, rows, Case, Integer, Null};
use typeql_protocol::refresh::{JobRole, RefreshPlan, RefreshReceipt};

fn example() -> (&'static str, &'static str) {
    let section = include_str!("../../../docs/materialization-refresh-history.md")
        .split_once("```lua families\n")
        .unwrap()
        .1;
    let (model, rest) = section.split_once("```").unwrap();
    let sql = rest
        .split_once("raw.db <<'SQL'\n")
        .unwrap()
        .1
        .split_once("\nSQL\n")
        .unwrap()
        .0;
    (model, sql)
}

fn setup(model: &str, sql: &str) -> Case {
    let c = Case::empty(model);
    c.raw.execute_batch(sql).unwrap();
    c
}

fn pair(c: &Case, left: &str, right: &str) {
    let output = c.invoke(left, &["--with", right], None);
    assert!(output.status.success(), "{output:?}");
    #[derive(serde::Deserialize)]
    struct Group {
        plans: Vec<RefreshPlan>,
        receipts: Vec<RefreshReceipt>,
    }
    let result: Group = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!((result.plans.len(), result.receipts.len()), (2, 2));
    for (plan, receipt) in result.plans.iter().zip(result.receipts) {
        plan.accept(&receipt).unwrap();
        assert_eq!(
            plan.jobs
                .iter()
                .filter(|j| matches!(j.role, JobRole::Decode { .. }))
                .count(),
            1
        );
        let recovered = c.invoke(
            &plan.definition.address.table,
            &["--recover", &plan.plan_id],
            None,
        );
        assert!(recovered.status.success(), "{recovered:?}");
        let saved: Run = serde_json::from_slice(&recovered.stdout).unwrap();
        assert_eq!((&saved.plan, saved.receipt), (plan, receipt));
    }
}

fn rejected(c: &Case, table: &str, flags: &[&str]) {
    let state = || {
        (
            rows(&c.dwh, "PRAGMA data_version"),
            rows(&c.raw, "SELECT * FROM BATCHES ORDER BY source, batch_id"),
            rows(&c.raw, "SELECT * FROM _TQ_DRAFTS ORDER BY source, batch_id"),
        )
    };
    let before = state();
    let out = c.invoke(table, flags, None);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("family_reference_"),
        "{out:?}"
    );
    assert_eq!(state(), before);
}

#[test]
fn the_documented_cycle_is_one_delivery_in_either_order() {
    let (model, sql) = example();
    for (left, right) in [("A", "dwh.B"), ("B", "dwh.A")] {
        let c = setup(model, sql);
        rejected(&c, "A", &[]);
        rejected(&c, "B", &[]);
        pair(&c, left, right);
        assert_eq!(rows(&c.dwh, "SELECT A.id,B.id,A.VERSION,B.VERSION FROM A JOIN B ON A.PEER_ID=B.id AND B.PEER_ID=A.id"),
            [vec![Integer(10), Integer(20), Integer(1), Integer(1)]]);
        c.raw
            .execute_batch(
                r#"INSERT INTO A VALUES(2,11,4,'{"peer":21}');
                              INSERT INTO B VALUES(2,22,9,'{"peer":11}');
                              INSERT INTO B VALUES(3,21,9,'{"peer":11}');"#,
            )
            .unwrap();
        for (name, id) in [("A", 2), ("B", 2), ("B", 3)] {
            c.draft(name, id, false);
        }
        rejected(&c, left, &["--with", right]);
        assert_eq!(
            rows(&c.dwh, "SELECT count(*) FROM _tq_runs"),
            [vec![Integer(2)]]
        );
    }
}

#[test]
fn optional_waiting_absent_reference_and_self_references() {
    let (model, sql) = example();
    let waiting = model.replace("name = \"demo.B\"", "name = \"demo.B\", versions = {1, 0}");
    let c = setup(&waiting, sql);
    c.run("A", &[]);
    assert_eq!(rows(&c.dwh, "SELECT PEER_ID FROM A"), [vec![Integer(20)]]);
    let nullable = model.replace("B.objects)", "B.objects | nil)");
    let c = setup(&nullable, &sql.replace(r#"{"peer":20}"#, "{}"));
    c.run("A", &[]);
    assert_eq!(rows(&c.dwh, "SELECT PEER_ID FROM A"), [vec![Null]]);
    let recursive = model.replace("B.objects)", "A.objects)");
    let c = setup(&recursive, &sql.replace(r#"{"peer":20}"#, r#"{"peer":10}"#));
    c.run("A", &[]);
    let c = setup(&recursive, sql);
    rejected(&c, "A", &[]);
}

#[test]
fn a_deleted_target_has_history_and_a_reference_failure_cannot_choose_another_format() {
    let (model, sql) = example();
    let deleted = model
        .replace("name = \"demo.B\"", "name = \"demo.B\", versions = {-1, 1}")
        .replace(
            "B.states:declare(\"peer\", A.objects)",
            r#"
B.states:declare("deleted", tq.True, {when = B.states.version:eq(-1)})
B.states:declare("peer", A.objects, {when = B.states.version:eq(1)})"#,
        )
        .replace(
            "dwh[name] = t",
            r#"if name == "B" then t.DELETED = H.deleted end
    dwh[name] = t"#,
        );
    let c = setup(
        &deleted,
        &sql.replace(r#"{"peer":10}"#, r#"{"deleted":true,"peer":99}"#),
    );
    c.run("B", &[]);
    c.run("A", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT VERSION,PEER_ID FROM B"),
        [vec![Integer(-1), Null]]
    );
    let fallback = model
        .replace("name = \"demo.A\"", "name = \"demo.A\", versions = {1, -2}")
        .replace("B.objects)", "B.objects, {when = A.states.version:eq(1)})");
    let c = setup(&fallback, sql);
    rejected(&c, "A", &[]);
}

//! A consumer prepares a closed copy, compares its ID under the cutover
//! lock and only then exposes that exact pair of model and database.
use super::{catalog_fk, example, initial, migrations, rows, Case, Deal, BEFORE};
use serde_json::Value;
use std::process::Output;

fn inspect(c: &Case, expected: Option<&str>) -> Output {
    match expected {
        Some(id) => c.invoke_refresh("--verify-release", &["--expect", id], None),
        None => c.invoke_refresh("--verify-release", &[], None),
    }
}

fn verified(c: &Case, expected: Option<&str>, count: usize) -> String {
    let output = inspect(c, expected);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["heads"].as_array().unwrap().len(), count);
    assert_eq!(report["scope"]["connection"], "sqlite");
    assert_eq!(report["dialect"], "sqlite");
    let id = report["release_id"].as_str().unwrap();
    assert_eq!(id.len(), 64);
    id.into()
}

fn blocked(c: &Case, expected: Option<&str>) {
    let output = inspect(c, expected);
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "{output:?}"
    );
}

#[test]
fn sqlite_release_rejects_another_profile_even_with_the_same_scope() {
    let c = initial();
    let id = verified(&c, None, 3);
    let inspect = |profile: &str| {
        c.invoke_refresh(
            "--verify-release",
            &["--dialect", profile, "--expect", &id],
            None,
        )
    };
    assert!(inspect("sqlite").status.success());
    let rejected = inspect("snowflake");
    assert!(
        !rejected.status.success() && rejected.stdout.is_empty(),
        "{rejected:?}"
    );
    assert_eq!(verified(&c, Some(&id), 3), id);
}

#[test]
fn interrupted_migration_cannot_expose_either_build_on_a_mixed_database() {
    let original = migrations::source();
    let c = Case::new(&original);
    c.users(7..=12);
    c.ingest(1, "snapshot", false, BEFORE);
    c.run("BUYER_TOTALS", &[]);
    blocked(&c, None); // The saved build includes the missing LEDGER.
    c.run("LEDGER", &[]);
    let old = verified(&c, None, 4);

    let revised = original.replace("status:eq", "status:ne");
    c.revise(&revised);
    c.run("BUYER_TOTALS", &[]);
    c.reject("LEDGER", Some("before_commit"));
    blocked(&c, None);
    c.revise(&original);
    blocked(&c, None);

    c.revise(&revised);
    c.run("LEDGER", &[]);
    let runs = || rows(&c.dwh, "SELECT plan_id FROM _tq_runs ORDER BY plan_id");
    let before = runs();
    let ready = verified(&c, None, 4);
    assert_ne!(ready, old);
    blocked(&c, Some(&old));
    assert_eq!(verified(&c, Some(&ready), 4), ready);
    assert_eq!(runs(), before);
}

#[test]
fn different_cuts_are_valid_but_a_new_head_or_changed_rows_invalidate_the_id() {
    let c = initial();
    let original = verified(&c, None, 3);
    // The total still uses DEALS@1, which remains a valid historical cut.
    c.ingest(2, "delta", false, &[Deal(22, 11, Some(25), "paid")]);
    let next = verified(&c, None, 3);
    assert_ne!(original, next);
    blocked(&c, Some(&original));
    // Verify records a new head without changing generation or version.
    c.run("DEALS", &[]);
    blocked(&c, Some(&next));
    let ready = verified(&c, None, 3);

    c.revise(&(example::model() + "\n-- another saved build\n"));
    blocked(&c, Some(&ready));
    c.revise(&example::model());
    assert_eq!(verified(&c, None, 3), ready);
    c.dwh
        .execute_batch(
            "CREATE TEMP TABLE saved AS SELECT * FROM _tq_publications
                WHERE target='dwh.DEALS' AND version=1;
             DELETE FROM _tq_publications WHERE target='dwh.DEALS' AND version=1",
        )
        .unwrap();
    blocked(&c, None);
    c.dwh
        .execute_batch("INSERT INTO _tq_publications SELECT * FROM saved")
        .unwrap();
    assert_eq!(verified(&c, None, 3), ready);
    c.dwh
        .execute_batch("UPDATE BUYER_TOTALS SET TOTAL=TOTAL+1")
        .unwrap();
    blocked(&c, Some(&ready));
    c.dwh
        .execute_batch("ALTER TABLE BUYER_TOTALS RENAME COLUMN TOTAL TO OLD_TOTAL")
        .unwrap();
    blocked(&c, None);
}

#[test]
fn ordinary_readers_of_active_writers_must_fit_the_physical_columns() {
    let model = example::model();
    let users = model.split_once("shop.Deal =").unwrap().0;
    let c = Case::new(users);
    c.users(7..=12);
    let definition = c.preview("USERS").definition;
    for column in ["EXTRA", "updated_at"] {
        c.revise(&format!(
            r#"{users}
User:declare("extra", tq.Integer)
local alias = User:materialized_as{{database = "dwh", table = "USERS"}}
alias.ID = User.id
alias.{column} = User.extra
dwh.READ = alias
"#
        ));
        // A valid ordinary reader neither claims ownership nor changes the writer.
        assert_eq!(c.preview("USERS").definition, definition);
        let output = inspect(&c, None);
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(column),
            "{output:?}"
        );
    }

    let inputs = model.split_once("local Paid =").unwrap().0;
    c.revise(inputs);
    c.ingest(1, "snapshot", false, BEFORE);
    let alias = |ty: &str| {
        format!(
            r#"{inputs}
Deal:declare("also_amount", {ty})
local alias = Deal:materialized_as{{database = "DWH", table = "deals"}}
alias.id = Deal.id
alias.amount = Deal.also_amount
alias.version = Deal.version
alias.ingested_at = Deal.ingested_at
dwh.READ = alias
"#
        )
    };
    // The sample contains no NULL amounts. It still cannot guarantee a
    // non-null physical slot to another publication.
    for ty in ["tq.Number", "tq.String | nil"] {
        c.revise(&alias(ty));
        blocked(&c, None);
    }
    c.revise(&alias("tq.Number | nil"));
    let ready = verified(&c, None, 2);
    assert_eq!(verified(&c, Some(&ready), 2), ready);
}

#[test]
fn refresh_checks_only_requested_columns_of_a_managed_read_alias() {
    let model = example::model();
    let users = model.split_once("shop.Deal =").unwrap().0;
    let c = Case::new(users);
    c.users(7..=8);
    let reader = |equations: &str| {
        format!(
            r#"{users}
User:declare("extra", tq.Number)
local alias = User:materialized_as{{database = "dwh", table = "USERS"}}
{equations}
dwh.READ = alias
local copy = User:materialized_as{{database = "dwh", table = "COPY", refresh = {{mode = "full"}}}}
copy.ID = User.id
copy.X = User.extra
dwh.COPY = copy
"#
        )
    };
    for (column, equations) in [
        (
            "updated_at",
            "alias.ID = User.id\nalias.updated_at = User.extra",
        ),
        (
            "Updated_At",
            r#"
local row = alias:row{ID = tq.Integer, Updated_At = tq.Integer}
alias.ID = User.id
alias[row.ID + row.Updated_At] = User.extra"#,
        ),
    ] {
        c.revise(&reader(equations));
        assert!(c.preview("USERS").action.executable());
        let plan = c.preview("COPY");
        assert_eq!(plan.action, super::Action::Unavailable, "{plan:?}");
        assert!(plan.jobs.is_empty());
        assert!(
            plan.diagnostics.iter().any(|d| d.contains(column)),
            "{plan:?}"
        );
    }

    // The full equation for X uses just ID. A separate invalid alias
    // column is outside the refresh projection but still blocks release.
    c.revise(&reader(
        r#"
User:declare("other", tq.Integer)
local row = alias:row{ID = tq.Integer}
alias.ID = User.id
alias[row.ID + 1] = User.extra
alias.updated_at = User.other"#,
    ));
    c.run("COPY", &[]);
    let count: i64 = c
        .dwh
        .query_row("SELECT count(*) FROM COPY WHERE X=ID+1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
    blocked(&c, None);
}

#[test]
fn retired_heads_cannot_return_as_unmanaged_aliases() {
    let c = initial();
    let model = example::model();
    c.revise(model.split_once("local totals =").unwrap().0);
    verified(&c, None, 2);
    c.revise(&model.replace(
        "refresh = {mode = \"incremental\", every = tq.hours(1)},",
        "",
    ));
    blocked(&c, None);
}

#[test]
fn applied_catalog_and_read_equations_must_still_match() {
    let c = Case::new(catalog_fk::MODEL);
    c.ingest(1, "snapshot", false, &[Deal(17, 7, None, "east")]);
    verified(&c, None, 1);
    c.revise(&catalog_fk::MODEL.replace("\"east\"", "\"north\""));
    blocked(&c, None);

    let model = r#"
local dwh=tq.namespace("dwh")
tq.use(dwh)
tq.set_default_namespace(dwh)
dwh.Order=tq.dimension()
local D=dwh.Order
D:declare("id",tq.Integer,{inverse=true})
D:declare("amount",tq.Integer)
D:declare("tax",tq.Integer)
local t=D:materialized_as{database="dwh",table="ORDERS"}
t.ID=D.id
t.A=D.amount
t.B=D.tax
dwh.ORDERS=t
local copy=D:materialized_as{database="dwh",table="COPY",refresh={mode="full"}}
copy.ID=D.id
copy.VALUE=D.amount
dwh.COPY=copy
"#;
    let c = Case::new(model);
    c.dwh
        .execute_batch(
            "CREATE TABLE ORDERS(ID INTEGER PRIMARY KEY,A INTEGER,B INTEGER);
         INSERT INTO ORDERS VALUES(1,80,10)",
        )
        .unwrap();
    c.run("COPY", &[]);
    verified(&c, None, 1);
    c.revise(&model.replace("t.A=D.amount\nt.B=D.tax", "t.B=D.amount\nt.A=D.tax"));
    blocked(&c, None);
}

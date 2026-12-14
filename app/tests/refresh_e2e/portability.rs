//! Execute both printers on the same published formulas and input cuts.
//! The Snowflake side uses the repository's verified subset emulator;
//! this test does not connect to a live Snowflake account.
use super::{
    fixture::{deliveries, rows, Case, Deal, DEAL_COLUMNS, USER_COLUMNS},
    initial,
};
use crate::declarations_api::sql_execution;
use rusqlite::{types::Value, Connection};
use serde_json::json;
use std::path::Path;
use typeql_core::{Engine, PublishedModel};
use typeql_protocol::refresh::{
    Action, Address, Definition, Discovery, JobRole, RefreshPlan, SchemaProfile, Stage,
};

// The rows and their order are identical. The direct physical layout and its
// fingerprint belong to the receiving dialect, including the previous batch.
fn snowflake_input(d: &Definition, cut: &mut Discovery) {
    let source = d.input.as_ref().unwrap();
    let registry = cut.schemas.as_mut().unwrap();
    assert!(registry.direct);
    for schema in registry.formats.values_mut() {
        for (name, column) in &mut schema.columns {
            let carrier = match name.as_str() {
                "_batch_id" | "_seq" | "_updated_at" => "int",
                "_op" => "text",
                _ => &d.slots.iter().find(|s| s.name == *name).unwrap().ty,
            };
            column.ty = SchemaProfile::snowflake_type(carrier).unwrap().to_owned();
        }
    }
    let raw = cut
        .intervals
        .iter_mut()
        .find(|i| &i.to.address == source)
        .unwrap();
    for batch in registry.previous.iter_mut().chain(&mut raw.batches) {
        let version = batch.schema_version.unwrap();
        batch.format = Some(registry.formats[&version].fingerprint(source, version));
    }
}

fn plan(
    model: &PublishedModel,
    source: &RefreshPlan,
    dialect: &str,
    action: Action,
) -> RefreshPlan {
    let mut request = source.request.clone();
    request.dialect = dialect.into();
    request.full = action == Action::Full;
    let mut cut = request.discovery.take().unwrap();
    // Discovery is bound to the dialect-specific static plan. This local
    // replay reuses the same immutable fixture positions for each variant.
    let preview = model.refresh_plan(&request).unwrap();
    assert_eq!(preview.reads, source.reads);
    // Both dialects use the same semantics for these versioned sources.
    assert_eq!(preview.definition, source.definition);
    if dialect == "snowflake" && action == Action::Ingest {
        snowflake_input(&preview.definition, &mut cut);
    }
    cut.plan_id = preview.plan_id;
    request.discovery = Some(cut);
    let result = model.refresh_plan(&request).unwrap();
    assert_eq!(result.action, action, "{dialect}: {:?}", result.diagnostics);
    assert!(!result.jobs.is_empty());
    result
}

fn inputs(c: &Case, plan: &RefreshPlan) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    if plan.request.dialect == "snowflake" {
        // This registers a Snowflake TYPEOF, so keep the native SQLite
        // executor on its own connection with SQLite storage classes.
        sql_execution::register(&db);
    }
    db.execute("ATTACH ?1 AS raw", [c.raw.path().unwrap()])
        .unwrap();
    db.execute("ATTACH ?1 AS dwh", [c.dwh.path().unwrap()])
        .unwrap();
    let deals = Address {
        database: "dwh".into(),
        table: "DEALS".into(),
    };
    let before = Stage::Before(&deals).name();
    let changed = Stage::Changed(&deals).name();
    let users = Address {
        database: "dwh".into(),
        table: "USERS".into(),
    };
    let buyers = Stage::Before(&users).name();
    let changed_buyers = Stage::Changed(&users).name();
    let old = Stage::Old.name();
    let delivery = Stage::Delivery(2).name();
    let published = deliveries("raw", "DEALS");
    // The documented cut consists of one snapshot and one operation
    // per changed ID. Recreate the prior input directly from that snapshot.
    db.execute_batch(&format!(
        "CREATE TEMP VIEW {buyers} AS SELECT {USER_COLUMNS} FROM dwh.USERS;
         CREATE TEMP TABLE {changed_buyers} (ID INTEGER);
         CREATE TEMP TABLE {before} AS
             SELECT {DEAL_COLUMNS} FROM ({published}) WHERE _batch_id=1;
         CREATE TEMP TABLE {delivery} AS
             SELECT _batch_id,_seq,_op,{DEAL_COLUMNS} FROM ({published}) WHERE _batch_id=2;
         CREATE TEMP TABLE {changed} AS SELECT ID FROM {delivery};"
    ))
    .unwrap();
    let previous = if plan.action == Action::Ingest {
        format!("SELECT * FROM {before}")
    } else {
        format!(
            "SELECT BUYER_ID,SUM(AMOUNT) AS TOTAL,COUNT(*) AS DEALS FROM {before}
                 WHERE STATUS='paid' GROUP BY BUYER_ID"
        )
    };
    db.execute_batch(&format!("CREATE TEMP TABLE {old} AS {previous}"))
        .unwrap();
    db
}

#[derive(Debug, PartialEq)]
struct Output {
    role: JobRole,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
}

fn execute(c: &Case, plan: RefreshPlan) -> Vec<Output> {
    let db = inputs(c, &plan);
    let mut output = Vec::new();
    let old = Stage::Old.name();
    for job in plan.jobs {
        let sql = if plan.request.dialect == "snowflake" {
            sql_execution::validate_grouped_projections(&job.sql);
            sql_execution::translate(&job.sql, &json!([]), &json!({}))
        } else {
            job.sql
        };
        match &job.role {
            JobRole::Check => {
                let violations = rows(&db, &sql);
                assert!(violations.is_empty(), "{}: {violations:?}", job.id);
                if job.id.ends_with("_transitions") {
                    // A terminal state cannot transition to paid. Change
                    // the private staging copy only, then restore it.
                    db.execute_batch(&format!(
                        "SAVEPOINT invalid_edge; UPDATE {old} SET STATUS='cancelled' WHERE ID=17;"
                    ))
                    .unwrap();
                    let bad = rows(&db, &sql);
                    db.execute_batch("ROLLBACK TO invalid_edge; RELEASE invalid_edge;")
                        .unwrap();
                    assert_eq!(bad.len(), 1);
                    assert_eq!(bad[0][0], Value::Text("forbidden edge for STATUS".into()));
                    output.push(Output {
                        role: job.role,
                        columns: vec![],
                        rows: bad,
                    });
                }
            }
            JobRole::Candidates { slot } => {
                let name = Stage::Candidates(slot.as_deref()).name();
                db.execute(&format!("CREATE TEMP TABLE {name} AS {sql}"), [])
                    .unwrap_or_else(|e| panic!("{}: {e}\n{sql}", job.id));
                let keys = rows(&db, &format!("SELECT BUYER_ID FROM {name} ORDER BY 1"));
                let expected = if slot.as_deref() == Some("TOTAL") {
                    vec![7, 8, 9, 11, 12]
                } else {
                    vec![7, 8, 12]
                };
                assert_eq!(
                    keys,
                    expected
                        .into_iter()
                        .map(|k| vec![Value::Integer(k)])
                        .collect::<Vec<_>>()
                );
                output.push(Output {
                    role: job.role,
                    columns: vec!["BUYER_ID".into()],
                    rows: keys,
                });
            }
            JobRole::Patch { batch } => {
                db.execute(&format!("CREATE TEMP TABLE patch AS {sql}"), [])
                    .unwrap_or_else(|e| panic!("{}: {e}\n{sql}", job.id));
                let key = if batch.is_some() { "ID" } else { "BUYER_ID" };
                let query = format!("SELECT * FROM patch ORDER BY coalesce(old_{key},new_{key})");
                let columns = db
                    .prepare(&query)
                    .unwrap()
                    .column_names()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                let patch = rows(&db, &query);
                let keys = rows(
                    &db,
                    &format!("SELECT coalesce(old_{key},new_{key}) FROM patch ORDER BY 1"),
                );
                let expected = match plan.action {
                    Action::Ingest => vec![17, 19, 20, 21, 22, 23, 24],
                    Action::Incremental => vec![7, 8, 9, 12],
                    Action::Full => vec![7, 8, 9, 11, 12],
                    _ => unreachable!(),
                };
                assert_eq!(
                    keys,
                    expected
                        .into_iter()
                        .map(|k| vec![Value::Integer(k)])
                        .collect::<Vec<_>>()
                );
                if batch.is_some() {
                    // The following integrity jobs check the post-delivery
                    // state, including references from newly inserted facts.
                    db.execute_batch(&format!(
                        "DELETE FROM {old} WHERE ID IN (SELECT old_ID FROM patch WHERE was_present);
                         INSERT INTO {old}({DEAL_COLUMNS})
                         SELECT new_ID,new_BUYER_ID,new_AMOUNT,new_STATUS,new_VERSION,new_INGESTED_AT
                         FROM patch WHERE is_present;"
                    ))
                    .unwrap();
                    assert_eq!(
                        rows(&db, &format!("SELECT * FROM {old} ORDER BY ID")),
                        rows(
                            &db,
                            &format!("SELECT {DEAL_COLUMNS} FROM dwh.DEALS ORDER BY ID")
                        )
                    );
                } else {
                    let result = format!(
                        "SELECT BUYER_ID,TOTAL,DEALS FROM {old}
                         WHERE BUYER_ID NOT IN (SELECT old_BUYER_ID FROM patch WHERE was_present)
                         UNION ALL SELECT new_BUYER_ID,new_TOTAL,new_DEALS FROM patch WHERE is_present
                         ORDER BY 1"
                    );
                    assert_eq!(
                        rows(&db, &result),
                        rows(
                            &db,
                            "SELECT BUYER_ID,TOTAL,DEALS FROM dwh.BUYER_TOTALS ORDER BY BUYER_ID"
                        )
                    );
                }
                output.push(Output {
                    role: job.role,
                    columns,
                    rows: patch,
                });
            }
        }
    }
    assert!(matches!(
        output.last().map(|o| &o.role),
        Some(JobRole::Patch { .. })
    ));
    output
}

#[test]
fn documented_buyer_jobs_match_across_sqlite_and_emulated_snowflake() {
    let c = initial();
    let deals = c.ingest(
        2,
        "delta",
        false,
        &[
            Deal(17, 7, Some(100), "paid"),
            Deal(19, 8, Some(50), "refunded"),
            Deal(20, 9, Some(70), "paid"),
            Deal(21, 10, Some(9), "cancelled"),
            Deal(22, 11, Some(30), "paid"),
            Deal(23, 11, Some(30), "paid"),
            Deal(24, 12, None, "paid"),
        ],
    );
    let totals = c.run("BUYER_TOTALS", &[]);
    c.check_totals();
    // Close only this fixture's disposable CLI owner before reopening
    // the same saved model for the two in-process compiles.
    let root = Path::new(c.raw.path().unwrap()).parent().unwrap();
    let workspace = typeql_lsp::workspace::Workspace::load(root).unwrap();
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    let model = Engine::open(root.join(".typeql/model.redb"))
        .unwrap()
        .published()
        .unwrap();
    for (source, action) in [
        (&deals.plan, Action::Ingest),
        (&totals.plan, Action::Incremental),
        (&totals.plan, Action::Full),
    ] {
        let sqlite = execute(&c, plan(&model, source, "sqlite", action));
        let emulated = execute(&c, plan(&model, source, "snowflake", action));
        // Preserve storage classes, keys and duplicate rows. Compare both
        // presence bits and the logical and physical masks for every slot.
        assert_eq!(sqlite, emulated, "{action:?}");
    }
}

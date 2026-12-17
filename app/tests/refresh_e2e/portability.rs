//! Execute both printers on the same published formulas and input cuts.
//! The Snowflake side uses the repository's verified subset emulator;
//! this test does not connect to a live Snowflake account.
use super::{
    fixture::{live, rows, Case, Deal, DEAL_COLUMNS, USER_COLUMNS},
    initial,
};
use crate::declarations_api::sql_execution;
use rusqlite::{types::Value, Connection};
use serde_json::json;
use std::path::Path;
use typeql_core::{Engine, PublishedModel};
use typeql_protocol::refresh::{Action, Address, JobRole, RefreshPlan, Stage};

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
    if dialect == "snowflake" {
        if let Some(registry) = &mut cut.history {
            // The evidence binds physical types on both sides of this cut.
            let input = preview.definition.input.as_ref().unwrap();
            for schema in registry.formats.values_mut() {
                for column in schema.layout.values_mut() {
                    column.ty = match column.ty.as_str() {
                        "INTEGER" => "NUMBER(38,0)",
                        "REAL" => "DECFLOAT",
                        "TEXT" => "VARCHAR",
                        other => panic!("unexpected fixture type {other}"),
                    }
                    .into();
                }
            }
            for reference in registry.previous.values_mut() {
                let v = reference.schema_version;
                *reference = registry.formats[&v].reference(input, v);
            }
            cut.previous
                .as_mut()
                .unwrap()
                .history
                .as_mut()
                .unwrap()
                .latest = registry.previous.clone();
            cut.intervals[0].batches = registry.summaries(input).unwrap();
        }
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
    if plan.action == Action::Ingest {
        db.execute("ATTACH ?1 AS accepted", [c.dwh.path().unwrap()])
            .unwrap();
        let delivery = Stage::Delivery(2).name();
        // Recreate the prefix before batch 2 and its normalized delivery.
        // Every key in the first batch occurs exactly once.
        db.execute_batch(&format!("ATTACH ':memory:' AS dwh;
            CREATE TABLE dwh.DEALS_HISTORY AS SELECT * FROM accepted.DEALS_HISTORY WHERE BATCH_ID=1;
            CREATE TABLE dwh.DEALS_HISTORY__typeql_keys AS
                SELECT id,revision,VERSION,BATCH_ID FROM dwh.DEALS_HISTORY;
            CREATE TEMP TABLE {delivery} AS SELECT BATCH_ID AS _batch_id,* FROM accepted.DEALS_HISTORY WHERE BATCH_ID=2;")).unwrap();
        return db;
    }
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
    let published = live("raw", "DEALS", "1");
    db.execute_batch(&format!(
        "CREATE TEMP VIEW {buyers} AS SELECT {USER_COLUMNS} FROM dwh.USERS;
         CREATE TEMP TABLE {changed_buyers} (ID INTEGER);
         CREATE TEMP TABLE {before} AS
             SELECT {DEAL_COLUMNS} FROM ({published}) WHERE _batch_id=1;
         CREATE TEMP TABLE {changed} AS SELECT ID FROM raw.DEALS WHERE _batch_id=2;"
    ))
    .unwrap();
    let previous=format!("SELECT BUYER_ID,SUM(AMOUNT) AS TOTAL,COUNT(*) AS DEALS FROM {before} WHERE STATUS='paid' GROUP BY BUYER_ID");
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
            JobRole::PairCandidates => {
                let name = Stage::PairCandidates.name();
                db.execute_batch(&format!("CREATE TEMP TABLE {name} AS {sql}"))
                    .unwrap();
            }
            JobRole::Check | JobRole::PairCheck(_) => {
                let violations = rows(&db, &sql);
                assert!(violations.is_empty(), "{}: {violations:?}", job.id);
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
            JobRole::Patch { .. } => {
                db.execute(&format!("CREATE TEMP TABLE patch AS {sql}"), [])
                    .unwrap_or_else(|e| panic!("{}: {e}\n{sql}", job.id));
                if plan.action == Action::Ingest {
                    let query = "SELECT * FROM patch ORDER BY new_id,new_revision";
                    let columns = db
                        .prepare(query)
                        .unwrap()
                        .column_names()
                        .into_iter()
                        .map(str::to_owned)
                        .collect();
                    let patch = rows(&db, query);
                    assert_eq!(patch.len(), 7);
                    output.push(Output {
                        role: job.role,
                        columns,
                        rows: patch,
                    });
                    continue;
                }
                let key = "BUYER_ID";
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
                {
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

fn published(c: &Case) -> PublishedModel {
    let root = Path::new(c.raw.path().unwrap()).parent().unwrap();
    let workspace = typeql_lsp::workspace::Workspace::load(root).unwrap();
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    Engine::open(root.join(".typeql/model.redb"))
        .unwrap()
        .published()
        .unwrap()
}

#[test]
fn a_derived_plan_requires_the_selected_history_definition_even_without_a_journal() {
    let c = Case::new(&super::example::model());
    c.users(7..=12);
    let initial = c.ingest(1, false, super::BEFORE);
    let next = c.ingest(2, false, &[Deal(17, 7, Some(107), "paid")]);
    let model = published(&c);
    for run in [initial, next] {
        let mut req = run.plan.request;
        let cut = req.discovery.as_mut().unwrap();
        let input = cut
            .intervals
            .iter_mut()
            .find(|i| i.to.address.table == "DEALS_HISTORY")
            .unwrap();
        input.history = false;
        if let Some(volume) = &mut input.volume {
            volume.journal_rows = None;
        }
        let def = input.definition.as_mut().unwrap();
        def.slots
            .iter_mut()
            .find(|s| s.name == "AMOUNT")
            .unwrap()
            .formula
            .push('x');
        let published = input
            .publications
            .iter_mut()
            .find(|p| p.publication == input.to)
            .unwrap();
        published.definition = def.clone();
        let result = model.refresh_plan(&req).unwrap();
        assert_eq!(
            result.action,
            Action::Unavailable,
            "{:?}",
            result.diagnostics
        );
        assert!(result.jobs.is_empty());
    }
}

#[test]
fn documented_buyer_jobs_match_across_sqlite_and_emulated_snowflake() {
    let c = initial();
    c.stage(
        2,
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
    c.draft("DEALS", 2, false);
    let history = c.run("DEALS_HISTORY", &[]);
    c.run("DEALS", &[]);
    let totals = c.run("BUYER_TOTALS", &[]);
    c.check_totals();
    // Close only this fixture's disposable CLI owner before reopening
    // the same saved model for the two in-process compiles.
    let model = published(&c);
    for (source, action) in [
        (&history.plan, Action::Ingest),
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

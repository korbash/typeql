//! Statistics can change a physical implementation without changing a row.
//! Use the public acceptance boundary for large synthetic counts and execute
//! each winning query separately against the small, independent SQLite data.
use super::*;
use rusqlite::Connection;
use typeql_core::datum::Datum;
use typeql_core::read_model::{CompiledProjection, ExplorerOutput};
use typeql_core::statistics::{
    search::SearchStatus, AcceptanceContext, AccessScope, Check, CheckKind, CompletedRun,
    CounterSource, JobResult, ObservationKey, Outcome, PlanningOptions, StatisticsManifest,
    StatisticsSnapshot, Subset,
};
use typeql_core::{interrupt, CoreError, PublishedModel};

#[path = "cost_profile.rs"]
mod cost_profile;
mod country_checks;
mod reference_keys;
mod scoped;
mod type_inference;
mod without_users;

const MODEL: &str = include_str!("../../../tests/fixtures/data_cost/model.lua");
const PAID: &str = include_str!("../../../tests/fixtures/data_cost/paid.lua");
const IDS: &str = include_str!("../../../tests/fixtures/data_cost/id.lua");
const DATA: &str = include_str!("../../../tests/fixtures/data_cost/clean.json");
const EXTRA: &str = r#"
local n=tq.use("unrelated")
n.Tag=tq.dimension{key=tq.Integer}
local t=n.Tag:materialized_as{database="dwh",table="TAGS"}
t.ID=t.id.key[1]
n.TAGS=t
"#;

fn shop(source: &str) -> Project {
    let p = Project::new();
    p.write("model.lua", Some(source));
    p.write("paid.lua", Some(PAID));
    p.write("id.lua", Some(IDS));
    p.write("tags.lua", Some(EXTRA));
    p
}

struct Model {
    root: PathBuf,
    saved: PublishedModel,
    manifest: StatisticsManifest,
}

impl Model {
    fn new(project: &mut Project) -> Self {
        let root = project.root.clone();
        let builder = project.model();
        builder.wait(|| false).unwrap();
        assert_eq!(builder.diagnostics().unwrap(), json!([]));
        let saved = builder.host.published().unwrap();
        Self::from_saved(root, saved)
    }

    fn from_saved(root: PathBuf, saved: PublishedModel) -> Self {
        let scope = AccessScope {
            connection: "fixture".into(),
            role: "reader".into(),
            policy: "all".into(),
        };
        let manifest =
            interrupt::with_engine_work(|| saved.statistics_manifest(scope, Some("load".into())))
                .unwrap();
        Self {
            root,
            saved,
            manifest,
        }
    }

    fn compile(
        &self,
        file: &str,
        stats: &StatisticsSnapshot,
        lag_minutes: Option<u64>,
    ) -> Result<Box<CompiledProjection>, CoreError> {
        self.compile_with_budget(file, stats, lag_minutes, 5000)
    }

    fn compile_with_budget(
        &self,
        file: &str,
        stats: &StatisticsSnapshot,
        lag_minutes: Option<u64>,
        budget_ms: u64,
    ) -> Result<Box<CompiledProjection>, CoreError> {
        let plan = self.read(
            file,
            lag_minutes,
            Some(PlanningOptions {
                snapshot: stats.clone(),
                budget_ms,
            }),
        )?;
        let search = plan.query.search.as_ref().expect("costed plan");
        assert_eq!(search.status, SearchStatus::Optimal, "{search:?}");
        Ok(plan)
    }

    fn read(
        &self,
        file: &str,
        lag_minutes: Option<u64>,
        options: Option<PlanningOptions>,
    ) -> Result<Box<CompiledProjection>, CoreError> {
        let path = crate::platform::normalized(&self.root.join(file));
        let request = ExplorerRequest::Compile(DisplayRequest {
            selector: DisplayTarget::File { path },
            scope: None,
            max_lag: lag_minutes.map(|m| m * 60),
        });
        let result = interrupt::with_engine_work(|| match options {
            Some(options) => self.saved.explorer_with_cost(request, options),
            None => self.saved.explorer(request),
        })?;
        let ExplorerOutput::Compiled(plan) = result else {
            panic!("expected a compiled projection");
        };
        Ok(plan)
    }

    fn snapshot(&self, paid: Option<u64>, wide: u64, tags: u64) -> StatisticsSnapshot {
        self.snapshot_for(paid, |table: &str| match table {
            "DEALS" => 1_000_000,
            "USERS" => 100_000,
            "EVENTS_WIDE" => wide,
            "TAGS" => tags,
            "MT_DEALS" => 10_000,
            "MT_DAILY" => 10,
            "MT_REPORT" | "MT_USERS" => 100,
            _ => panic!("missing fixture for {table}"),
        })
    }

    // In the shop fixture HAS_RECEIPT is the single checked Boolean
    // equation on DEALS. Its observation names both the filter and, via
    // the subset proof, the population shared by all Deal providers.
    fn receipt(&self) -> Option<(&Subset, &Check)> {
        let m = &self.manifest;
        let mut receipt = None;
        for job in m.jobs.iter().filter(|j| j.inputs.contains_key("dwh.DEALS")) {
            for column in &job.columns {
                let CounterSource::Observation {
                    key, prerequisites, ..
                } = &column.source
                else {
                    continue;
                };
                let Some(edge) = m.subsets.iter().find(|edge| &edge.child == key) else {
                    continue;
                };
                let equation = m
                    .checks
                    .iter()
                    .find(|c| c.kind == CheckKind::Equation && prerequisites.contains(&c.id))
                    .expect("receipt count requires its equation");
                assert!(receipt.is_none(), "ambiguous receipt count");
                receipt = Some((edge, equation));
            }
        }
        receipt
    }

    fn snapshot_for(&self, paid: Option<u64>, sizes: impl Fn(&str) -> u64) -> StatisticsSnapshot {
        let receipt = self.receipt();
        let report = self.synthetic_run(|job, column| match &column.source {
            CounterSource::Violations { checks } => u64::from(
                paid.is_none() && receipt.is_some_and(|(_, check)| checks.contains(&check.id)),
            ),
            CounterSource::Observation {
                key: ObservationKey::Physical { table, .. },
                ..
            } => sizes(table),
            CounterSource::Observation { key, .. } => {
                if let Some((edge, _)) = receipt {
                    if key == &edge.child {
                        return paid.unwrap_or(20_000);
                    }
                    // EVENTS_WIDE counts Deal after its row inverse. Its
                    // physical count is in a separate, unfiltered job.
                    if key == &edge.parent {
                        return sizes("DEALS");
                    }
                }
                // The remaining fixture tables enumerate their domains directly.
                assert_eq!(job.inputs.len(), 1, "unexpected population job: {job:?}");
                let address = job.inputs.keys().next().unwrap();
                let (_, table) = address.split_once('.').expect("fixture table address");
                sizes(table)
            }
        });
        if self.root.join("paid.lua").exists() {
            for table in ["DEALS", "USERS", "EVENTS_WIDE", "TAGS"] {
                let key = ObservationKey::Physical {
                    database: "dwh".into(),
                    table: table.into(),
                };
                assert_eq!(report.snapshot.get(&key), Some(sizes(table)), "{report:?}");
            }
            let (edge, _) = receipt.expect("receipt predicate");
            assert_eq!(report.snapshot.get(&edge.child), paid, "{report:?}");
            assert_eq!(
                report.snapshot.get(&edge.parent),
                Some(sizes("DEALS")),
                "conflicting Deal counts: {report:?}"
            );
        }
        report.snapshot
    }

    fn synthetic_run(
        &self,
        count: impl Fn(&typeql_core::statistics::Job, &typeql_core::statistics::Counter) -> u64,
    ) -> typeql_core::statistics::AcceptanceReport {
        let m = &self.manifest;
        let results = m
            .jobs
            .iter()
            .map(|job| JobResult {
                job: job.id.clone(),
                fingerprint: job.fingerprint(),
                slice: m.slice.clone(),
                outcome: Outcome::Summary {
                    columns: job.columns.iter().map(|c| c.column.clone()).collect(),
                    rows: vec![job
                        .columns
                        .iter()
                        .map(|column| Datum::Unsigned(count(job, column)))
                        .collect()],
                },
            })
            .collect();
        use typeql_core::statistics::{Evidence, SchemaEvidence, SourceEvidence};
        let mut sources = BTreeMap::<String, SourceEvidence>::new();
        for input in m.jobs.iter().flat_map(|job| job.inputs.keys()) {
            sources.entry(input.clone()).or_default().slice = m.slice.clone();
        }
        // The synthetic catalog exposes the declared carriers at this load.
        for check in &m.checks {
            match &check.evidence {
                Evidence::Schema { input, columns } => {
                    sources
                        .entry(input.clone())
                        .or_default()
                        .schema
                        .get_or_insert_with(|| SchemaEvidence {
                            exists: true,
                            columns: BTreeMap::new(),
                        })
                        .columns
                        .extend(columns.clone());
                }
                Evidence::Freshness { input, .. } => {
                    sources.entry(input.clone()).or_default().complete_through = Some(100);
                }
                _ => {}
            }
        }
        let run = CompletedRun {
            version: m.version,
            compiler: m.compiler.clone(),
            model: m.model.clone(),
            dialect: m.dialect.clone(),
            scope: m.scope.clone(),
            slice: m.slice.clone(),
            observed_at: 100,
            sources,
            results,
        };
        let context = AcceptanceContext {
            scope: m.scope.clone(),
            slice: m.slice.clone(),
            now: 101,
            max_age: Some(60),
        };
        let report = m.accept(&run, &context);
        assert_eq!(report.rejection, None, "{report:?}");
        assert!(report.jobs.is_empty(), "{report:?}");
        report
    }
}

fn sql(plan: &CompiledProjection) -> String {
    crate::web::bind_sql(&json!(plan.query), &json!({})).unwrap()
}

fn shop_db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS dwh").unwrap();
    let data: Value = serde_json::from_str(DATA).unwrap();
    for table in data.as_array().unwrap() {
        let fields = table["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let name = f["name"].as_str().unwrap();
                format!("json_extract(value,'$.{name}') AS \"{name}\"")
            })
            .collect::<Vec<_>>()
            .join(",");
        let name = table["name"].as_str().unwrap();
        db.execute(
            &format!("CREATE TABLE dwh.{name} AS SELECT {fields} FROM json_each(?1)"),
            [table["rows"].to_string()],
        )
        .unwrap();
    }
    db
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PathChoice {
    Lookup,
    Wide,
}

fn verify(
    plan: &CompiledProjection,
    path: PathChoice,
    total: u64,
    expected: &[(i64, Option<&str>)],
) {
    let q = &plan.query;
    let search = q.search.as_ref().unwrap();
    assert_eq!(search.cost.total, Some(total), "{search:?}\n{}", q.sql);
    for (name, selected) in [
        ("DEALS", path == PathChoice::Lookup),
        ("USERS", path == PathChoice::Lookup),
        ("EVENTS_WIDE", path == PathChoice::Wide),
    ] {
        assert_eq!(
            q.sql.contains(&format!("\"{name}\"")),
            selected,
            "{}",
            q.sql
        );
    }
    let db = shop_db();
    let mut stmt = db.prepare(&sql(plan)).unwrap();
    assert_eq!(stmt.column_count(), 2);
    let mut rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>("identifier")?,
                r.get::<_, Option<String>>("country")?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.sort();
    assert_eq!(
        rows,
        expected
            .iter()
            .map(|(id, country)| (*id, country.map(str::to_owned)))
            .collect::<Vec<_>>()
    );
}

const PAID_ROWS: &[(i64, Option<&str>)] = &[(1, Some("DE")), (2, None), (3, None), (4, Some("DE"))];

fn observe(model: &Model, stats: &StatisticsSnapshot, hit: bool) -> Box<CompiledProjection> {
    let work = WorkCounters::with_cells();
    let _scope = work.enter();
    let plan = model.compile("paid.lua", stats, None).unwrap();
    assert_eq!(work.take_cells().evaluations, 0);
    assert_eq!(work.count(WorkKind::SqlPlanHits), u64::from(hit));
    assert!(work.count(WorkKind::SqlPrintedNodes) > 0);
    if hit {
        assert_eq!(work.count(WorkKind::SqlTranslations), 0);
        assert_eq!(work.count(WorkKind::SqlNodes), 0);
    } else {
        assert!(work.count(WorkKind::SqlTranslations) > 0);
    }
    plan
}

fn same(a: &CompiledProjection, b: &CompiledProjection) {
    assert_eq!(a.query.sql, b.query.sql);
    assert_eq!(json!(a.query.parameters), json!(b.query.parameters));
    assert_eq!(json!(a.query.result_columns), json!(b.query.result_columns));
    assert_eq!(
        a.query.search.as_ref().unwrap().cost.total,
        b.query.search.as_ref().unwrap().cost.total
    );
}

#[test]
fn the_receipt_counter_changes_the_winner_and_revalidates_both_alternatives() {
    use PathChoice::*;
    let mut p = shop(MODEL);
    let model = Model::new(&mut p);
    let unknown = model.snapshot(None, 1_500_000, 7);
    let b = observe(&model, &unknown, false);
    verify(&b, Wide, 3_000_000, PAID_ROWS);
    same(&b, &observe(&model, &unknown, true));
    let measured = model.snapshot(Some(20_000), 1_500_000, 7);
    let a = observe(&model, &measured, false);
    verify(&a, Lookup, 2_220_000, PAID_ROWS);
    assert_eq!(json!(a.query.result_columns), json!(b.query.result_columns));
    assert_eq!(json!(a.query.parameters), json!(b.query.parameters));
    same(&a, &observe(&model, &measured, true));
    same(
        &a,
        &observe(&model, &model.snapshot(Some(20_000), 1_500_000, 8), true),
    );
    // The previously losing table became cheaper, with the same paid count.
    let cheaper = model.snapshot(Some(20_000), 1_050_000, 8);
    verify(
        &observe(&model, &cheaper, false),
        Wide,
        2_100_000,
        PAID_ROWS,
    );
    // Compare the two complete alternatives independently around the tie.
    for paid in [799_999, 800_000, 800_001] {
        let stats = model.snapshot(Some(paid), 1_500_000, 8);
        let plan = observe(&model, &stats, false);
        let lookup_cost = 2_200_000 + paid;
        let wide_cost = 3_000_000;
        verify(
            &plan,
            if lookup_cost < wide_cost {
                Lookup
            } else {
                Wide
            },
            lookup_cost.min(wide_cost),
            PAID_ROWS,
        );
        if paid == 800_000 {
            let other = plan
                .query
                .search
                .as_ref()
                .unwrap()
                .runner_up
                .as_ref()
                .expect("an equal-cost alternative");
            assert_eq!(other.cost.total, Some(3_000_000));
            assert_eq!(other.difference, Some(0));
        }
    }
    same(&b, &model.compile("paid.lua", &unknown, None).unwrap());
    // Force lookup alone to see the fallback cost even if a different
    // implementation is the nearest competitor in the unconstrained search.
    let fallback = model.compile("paid.lua", &unknown, Some(15)).unwrap();
    verify(&fallback, Lookup, 3_200_000, PAID_ROWS);
    assert!(matches!(
        model.compile("paid.lua", &measured, Some(5)),
        Err(CoreError::Invalid(_) | CoreError::Read(typeql_core::ReadFailure::SqlLowering { .. }))
    ));
    let ids = model.compile("id.lua", &measured, Some(5)).unwrap();
    assert!(
        ids.query.sql.contains("\"DEALS\"")
            && !ids.query.sql.contains("\"USERS\"")
            && !ids.query.sql.contains("\"EVENTS_WIDE\"")
    );
    let db = shop_db();
    let mut stmt = db.prepare(&sql(&ids)).unwrap();
    assert_eq!(stmt.column_count(), 1);
    let mut rows = stmt
        .query_map([], |r| r.get::<_, i64>("identifier"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.sort();
    assert_eq!(rows, [1, 2, 3, 4]);
}

#[test]
fn covering_read_survives_unknown_counts_and_freshness_rejects_a_lagging_copy() {
    let mut p = Project::new();
    p.write(
        "gauges.lua",
        Some(
            r#"
local n=tq.namespace("lab")
tq.use(n)
tq.set_default_namespace(n)
n.Gauge=tq.dimension{key=tq.Integer}
local g=n.Gauge
g.identifier = g.id.key[1]
g:declare("scale",tq.Integer | nil)
local keys=g:materialized_as{database="dwh",table="A_KEYS"}
keys.ID=g.id.key[1]
n.AKeys=keys
local cache=g:materialized_as{database="dwh",table="B_CACHE",max_lag=tq.minutes(30)}
cache.ID=g.id.key[1]
cache.SCALE=g.scale
n.BCache=cache
local live=g:materialized_as{database="dwh",table="C_LIVE",max_lag=tq.minutes(1)}
live.ID=g.id.key[1]
live.SCALE=g.scale
n.CLive=live
return g
"#,
        ),
    );
    let model = Model::new(&mut p);
    let stats = StatisticsSnapshot::default();
    let ordinary = model.read("gauges.lua", None, None).unwrap();
    let costed = model.compile("gauges.lua", &stats, None).unwrap();
    let fresh = model.compile("gauges.lua", &stats, Some(1)).unwrap();
    for plan in [&ordinary, &costed, &fresh] {
        assert!(!plan.query.sql.contains("JOIN"), "{}", plan.query.sql);
        assert!(!plan.query.sql.contains("A_KEYS"));
    }
    assert_eq!(costed.query.search.as_ref().unwrap().cost.reads, 1);
    assert!(fresh.query.sql.contains("C_LIVE"));
    assert!(!fresh.query.sql.contains("B_CACHE"));
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
        CREATE TABLE dwh.A_KEYS(ID INTEGER);
        CREATE TABLE dwh.B_CACHE(ID INTEGER,SCALE INTEGER);
        CREATE TABLE dwh.C_LIVE(ID INTEGER,SCALE INTEGER);
        INSERT INTO dwh.A_KEYS VALUES(1);
        INSERT INTO dwh.B_CACHE VALUES(1,NULL);
        INSERT INTO dwh.C_LIVE VALUES(1,NULL);",
    )
    .unwrap();
    let read = |plan: &CompiledProjection| {
        let mut rows = db
            .prepare(&sql(plan))
            .unwrap()
            .query_map([], |r| {
                Ok((r.get::<_, i64>("identifier")?, r.get::<_, Option<i64>>("scale")?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows.sort();
        rows
    };
    assert_eq!(read(&ordinary), [(1, None)]);
    assert_eq!(read(&ordinary), read(&costed));
    db.execute_batch("INSERT INTO dwh.C_LIVE VALUES(2,7)")
        .unwrap();
    assert_eq!(read(&fresh), [(1, None), (2, Some(7))]);
    db.execute_batch("INSERT INTO dwh.B_CACHE VALUES(2,7)")
        .unwrap();
    assert_eq!(read(&ordinary), read(&fresh));
    assert_eq!(read(&costed), read(&fresh));
}

#[test]
fn no_budget_reports_incomplete_before_the_first_plan_even_after_a_different_success() {
    let mut p = shop(MODEL);
    let model = Model::new(&mut p);
    let stats = model.snapshot(None, 1_500_000, 7);
    let stopped = |minutes| match model.compile_with_budget("paid.lua", &stats, minutes, 0) {
        Err(
            CoreError::Invalid(message)
            | CoreError::Read(typeql_core::ReadFailure::SqlLowering { message, .. }),
        ) => {
            assert!(message.contains("search_incomplete"), "{message}");
        }
        Err(other) => panic!("unexpected failure: {other:?}"),
        Ok(plan) => panic!("unexpected winner: {}", plan.query.sql),
    };
    stopped(None);
    let ids = model.compile("id.lua", &stats, None).unwrap();
    assert_eq!(ids.query.result_columns.len(), 1);
    stopped(None);
    let full = model.compile("paid.lua", &stats, None).unwrap();
    verify(&full, PathChoice::Wide, 3_000_000, PAID_ROWS);
    stopped(Some(15));
    let fresh = model.compile("paid.lua", &stats, Some(15)).unwrap();
    verify(&fresh, PathChoice::Lookup, 3_200_000, PAID_ROWS);
    same(&full, &model.compile("paid.lua", &stats, None).unwrap());
}

#[test]
fn edits_to_predicate_and_freshness_agree_with_a_cold_search() {
    use PathChoice::*;
    let mut p = shop(MODEL);
    let original = Model::new(&mut p);
    let stats = original.snapshot(Some(20_000), 1_500_000, 7);
    let before = original.compile("paid.lua", &stats, None).unwrap();
    verify(&before, Lookup, 2_220_000, PAID_ROWS);
    // The receipt column and its measurement still refer to "paid".
    let changed = MODEL.replace(
        "shop.Paid = Deal:filter(Deal.status:eq(\"paid\"))",
        "shop.Paid = Deal:filter(Deal.status:eq(\"pending\"))",
    );
    let fresh = MODEL.replace("tq.hours(2)", "tq.minutes(5)");
    for (source, lag, path, total, rows) in [
        (changed.as_str(), None, Wide, 3_000_000, &[(6, None)][..]),
        (fresh.as_str(), Some(5), Wide, 3_000_000, PAID_ROWS),
        (MODEL, None, Lookup, 2_220_000, PAID_ROWS),
    ] {
        p.write("model.lua", Some(source));
        let warm = Model::new(&mut p);
        let mut copy = shop(source);
        let cold = Model::new(&mut copy);
        let query = warm.compile("paid.lua", &stats, lag).unwrap();
        verify(&query, path, total, rows);
        same(&query, &cold.compile("paid.lua", &stats, lag).unwrap());
    }
    same(
        &before,
        &original.compile("paid.lua", &stats, None).unwrap(),
    );
    // A broad population bound makes the new table a winner when it
    // becomes available. The measurements themselves have not changed.
    let unknown = original.snapshot(None, 1_500_000, 7);
    let absent = MODEL.replace("dwh.EVENTS_WIDE = w", "");
    for (source, path, total) in [
        (absent.as_str(), Lookup, 3_200_000),
        (MODEL, Wide, 3_000_000),
    ] {
        p.write("model.lua", Some(source));
        let query = Model::new(&mut p)
            .compile("paid.lua", &unknown, None)
            .unwrap();
        verify(&query, path, total, PAID_ROWS);
        let mut copy = shop(source);
        same(
            &query,
            &Model::new(&mut copy)
                .compile("paid.lua", &unknown, None)
                .unwrap(),
        );
    }
}

const STAGE: &str = include_str!("../../../../spec/probes/materializations/t_o_withdrawn.lua");

fn stage_plan(model: &Model, stored: bool) -> Box<CompiledProjection> {
    let stats = model.snapshot(None, 0, 0);
    let plan = model.compile("stage.lua", &stats, None).unwrap();
    let text = &plan.query.sql;
    assert!(text.contains("\"MT_DEALS\""), "{text}");
    assert_eq!(text.contains("\"MT_DAILY\""), stored, "{text}");
    assert_eq!(
        text.to_uppercase().matches("GROUP BY").count(),
        usize::from(!stored),
        "{text}"
    );
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("
        ATTACH ':memory:' AS fixture;
        CREATE TABLE fixture.MT_DEALS(ID INTEGER, BUYER_ID INTEGER, AMOUNT REAL, DAY TEXT, COUNTRY TEXT, PAID INTEGER);
        INSERT INTO fixture.MT_DEALS VALUES (1,NULL,3,'A','DE',1),(2,NULL,7,'A','DE',0),(3,NULL,NULL,'B',NULL,0);
        CREATE TABLE fixture.MT_DAILY(DAY TEXT, COUNTRY TEXT, REVENUE REAL, DEALS INTEGER);
        INSERT INTO fixture.MT_DAILY VALUES ('A','DE',10,2),('B',NULL,NULL,1);
    ").unwrap();
    let mut stmt = db.prepare(&sql(&plan)).unwrap();
    assert_eq!(stmt.column_count(), if stored { 3 } else { 4 });
    let mut rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>("identifier")?,
                r.get::<_, Option<f64>>("a_sum")?,
                r.get::<_, i64>("z_count")?,
                if stored {
                    None
                } else {
                    r.get::<_, Option<f64>>("z_max")?
                },
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.sort_by_key(|r| r.0);
    let max = (!stored).then_some(7.0);
    assert_eq!(
        rows,
        [
            (1, Some(10.0), 2, max),
            (2, Some(10.0), 2, max),
            (3, None, 1, None)
        ]
    );
    plan
}

#[test]
fn an_unstored_third_measure_reopens_the_whole_group_stage() {
    let two = STAGE.replace(
        "o.z_max = Deal.amount:max{by = key}:at(key)",
        "o.z_count = n.Deal:count{by = key}:at(key)",
    );
    let three = two.replace(
        "return o\n",
        "o.z_max = Deal.amount:max{by = key}:at(key)\nreturn o\n",
    );
    let mut p = Project::new();
    for (source, stored) in [(&two, true), (&three, false), (&two, true)] {
        p.write("stage.lua", Some(source));
        let warm = Model::new(&mut p);
        let mut copy = Project::new();
        copy.write("stage.lua", Some(source));
        let cold = Model::new(&mut copy);
        same(&stage_plan(&warm, stored), &stage_plan(&cold, stored));
    }
}

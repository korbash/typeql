//! Run in isolation with --ignored --nocapture --test-threads=1 and a cost_profile filter.
//! Run each scenario once by default. Set TYPEQL_COST_SAMPLES to request independent repeats.
//! Times are not pass criteria.
use super::*;
use std::time::Instant;

#[derive(Default)]
struct Series {
    values: BTreeMap<&'static str, Vec<u64>>,
    searches: usize,
    best_found: usize,
    wins: usize,
    comparisons: usize,
}

type Results = BTreeMap<String, Series>;

#[cfg(target_os = "linux")]
fn process_ns() -> Option<u64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes one timespec to this live stack slot.
    (unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) } == 0)
        .then(|| time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

#[cfg(not(target_os = "linux"))]
fn process_ns() -> Option<u64> {
    None
}

fn rss_kib() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find(|line| line.starts_with("VmRSS:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

impl Series {
    fn record(&mut self, field: &'static str, n: u64) {
        self.values.entry(field).or_default().push(n);
    }

    fn measure<T>(&mut self, run: impl FnOnce() -> T) -> (T, u64) {
        let cpu = process_ns();
        let start = Instant::now();
        let result = run();
        let wall = start.elapsed().as_nanos() as u64;
        if let (Some(a), Some(b)) = (cpu, process_ns()) {
            self.record("process_cpu_ns", b.saturating_sub(a));
        }
        self.record("wall_ns", wall);
        if let Some(rss) = rss_kib() {
            self.record("process_rss_after_kib", rss);
        }
        (result, wall)
    }

    fn report(mut self, name: String) {
        let mut summary = json!({"case":name});
        for (field, values) in &mut self.values {
            values.sort_unstable();
            let n = values.len();
            let median = values[(n - 1) / 2] as f64 / 2.0 + values[n / 2] as f64 / 2.0;
            summary[field] = json!({"samples":n,"median":median,"p95":values[(95*n).div_ceil(100)-1],"max":values[n-1]});
        }
        if self.searches > 0 {
            summary["best_found_share"] = json!(self.best_found as f64 / self.searches as f64);
        }
        if self.comparisons > 0 {
            summary["fastest_share"] = json!(self.wins as f64 / self.comparisons as f64);
        }
        eprintln!("TYPEQL_COST_PROFILE {summary}");
    }
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Structural,
    R,
    RN,
}

const MODES: [Mode; 3] = [Mode::Structural, Mode::R, Mode::RN];

fn publish(out: &mut Results, name: &str, project: &mut Project) -> Model {
    let series = out
        .entry(format!("{name}/publish_and_manifest"))
        .or_default();
    let (model, _) = series.measure(|| Model::new(project));
    let m = &model.manifest;
    // Serialized statistics description, not retained plan memory.
    series.record(
        "statistics_manifest_json_bytes",
        serde_json::to_vec(m).unwrap().len() as u64,
    );
    series.record("generated_jobs", m.jobs.len() as u64);
    series.record("checks", m.checks.len() as u64);
    series.record(
        "counters",
        m.jobs.iter().map(|j| j.columns.len() as u64).sum(),
    );
    model
}

fn read(
    out: &mut Results,
    name: &str,
    model: &Model,
    file: &str,
    mode: Mode,
    stats: &StatisticsSnapshot,
    lag: Option<u64>,
) -> (Box<CompiledProjection>, u64) {
    let options = match mode {
        Mode::Structural => None,
        Mode::R | Mode::RN => Some(PlanningOptions {
            snapshot: match mode {
                Mode::R => stats.retaining(|key| matches!(key, ObservationKey::Physical { .. })),
                _ => stats.clone(),
            },
            budget_ms: 5000,
        }),
    };
    let series = out.entry(format!("{name}/{mode:?}")).or_default();
    let work = WorkCounters::default();
    let (plan, elapsed) = {
        let _counts = work.enter();
        series.measure(|| model.read(file, lag, options).unwrap())
    };
    let hits = work.count(WorkKind::SqlPlanHits);
    series.record("plan_hits", hits);
    series.record("plan_misses", u64::from(hits == 0));
    series.record("plan_stores", work.count(WorkKind::SqlPlanStores));
    series.record("plan_candidate_bytes", work.count(WorkKind::SqlPlanBytes));
    series.record(
        "materialization_misses",
        work.count(WorkKind::MaterializationMisses),
    );
    series.record(
        "reader_condition_misses",
        work.count(WorkKind::ReaderConditionMisses),
    );
    series.record("sql_bytes", plan.query.sql.len() as u64);
    series.record(
        "group_by_clauses",
        plan.query.sql.matches("GROUP BY").count() as u64,
    );
    series.record("translations", work.count(WorkKind::SqlTranslations));
    if hits == 0 {
        if let Some(search) = &plan.query.search {
            series.searches += 1;
            series.best_found += usize::from(search.status == SearchStatus::BestFound);
            series.record("first_us", search.first_us);
            series.record("search_us", search.elapsed_us);
            series.record("expanded", search.expanded as u64);
            series.record("pruned", search.pruned as u64);
            series.record("attempts", search.attempts as u64);
            series.record("feasible", search.feasible as u64);
            series.record("pending", search.pending as u64);
            series.record("peak_queue_bytes", search.peak_queue_bytes as u64);
            series.record("search_misses", search.materialization_misses);
            if let Some(cost) = search.cost.total {
                series.record("predicted_cost", cost);
            }
        }
    }
    (plan, elapsed)
}

// Alternate providers store the same expression with different table identities.
fn providers(count: usize) -> String {
    let block =
        &MODEL[MODEL.find("local w =").unwrap()..MODEL.find("Deal:with_namespace").unwrap()];
    let extra = (1..count)
        .map(|i| {
            let copy = block.replace("EVENTS_WIDE", &format!("EVENTS_WIDE_{i}"));
            format!("do\n{copy}\nend\n")
        })
        .collect::<String>();
    MODEL.replace("return true", &format!("{extra}return true"))
}

fn shop_counts(model: &Model, wide: u64) -> StatisticsSnapshot {
    model.snapshot_for(Some(20_000), |table| match table {
        "DEALS" => 1_000_000,
        "USERS" => 100_000,
        "TAGS" => 7,
        "EVENTS_WIDE" => wide,
        _ if table.starts_with("EVENTS_WIDE_") => 1_010_000,
        _ => panic!("missing shop input {table}"),
    })
}

fn shops(out: &mut Results, mode: Mode) {
    for count in [1, 2, 4] {
        let name = format!("providers/{count}/{mode:?}");
        let mut p = shop(&providers(count));
        let m = publish(out, &name, &mut p);
        let (stats, _) = out
            .entry(format!("{name}/synthetic_run_and_accept"))
            .or_default()
            .measure(|| shop_counts(&m, 1_500_000));
        let phase = |out: &mut Results, step: &str, data: &StatisticsSnapshot, lag| {
            read(
                out,
                &format!("providers/{count}/{step}"),
                &m,
                "paid.lua",
                mode,
                data,
                lag,
            )
            .0
        };
        let first = phase(out, "first", &stats, None);
        let repeat = phase(out, "repeat", &stats, None);
        assert_eq!(
            json!(first.query.result_columns),
            json!(repeat.query.result_columns)
        );
        phase(out, "freshness", &stats, Some(15));
        if count == 1 {
            phase(out, "resize", &shop_counts(&m, 1_050_000), None);
            p.write("model.lua", Some(&providers(2)));
            let edited = publish(out, &format!("add_table/{mode:?}"), &mut p);
            read(
                out,
                "add_table",
                &edited,
                "paid.lua",
                mode,
                &shop_counts(&edited, 1_050_000),
                None,
            );
        }
    }
}

// Vary the number of readers of one shared population independently of
// the number of distinct grouping keys. Each key is defined on Deal.
fn groups(out: &mut Results, mode: Mode) {
    for axis in ["shared", "groupings"] {
        let mut p = Project::new();
        for width in [0, 1, 2, 4] {
            let measures = (1..=width)
                .map(|i| {
                    let key = if axis == "shared" {
                        "key".to_owned()
                    } else {
                        format!("(Deal.id.key[1] + {i})")
                    };
                    format!("o.m{i} = (Deal.amount + {i}):sum{{by = {key}}}:at({key})\n")
                })
                .collect::<String>();
            let src = STAGE.replace("o.z_max = Deal.amount:max{by = key}:at(key)", &measures);
            p.write("stage.lua", Some(&src));
            let name = format!("{axis}/{width}");
            let m = publish(out, &format!("{name}/{mode:?}"), &mut p);
            let stats = m.snapshot(None, 0, 0);
            let (plan, _) = read(out, &name, &m, "stage.lua", mode, &stats, None);
            assert_eq!(plan.query.result_columns.len(), width + 2);
            read(
                out,
                &format!("{name}/repeat"),
                &m,
                "stage.lua",
                mode,
                &stats,
                None,
            );
        }
    }
}

// Four independent predicates per batch. Only the availability of their
// logical counts changes between the three coverage levels.
fn coverage(out: &mut Results) {
    for covered in [0, 2, 4] {
        for i in 0..4 {
            let src = MODEL.replace("\"paid\"", &format!("\"paid{i}\""));
            let mut p = shop(&src);
            let m = Model::new(&mut p);
            let stats = shop_counts(&m, 1_500_000);
            let (filter, _) = m.receipt().expect("receipt predicate");
            let available = stats.retaining(|key| i < covered || key != &filter.child);
            assert_eq!(available.get(&filter.child).is_some(), i < covered);
            read(
                out,
                &format!("filter_coverage/{covered}_of_4"),
                &m,
                "paid.lua",
                Mode::RN,
                &available,
                None,
            );
        }
    }
}

// Separate execution experiment. The synthetic population is regenerated
// per repetition. Prepare statements afresh, prime both paths and alternate
// order on the same connection. Read and validate every result row.
fn database() -> Connection {
    let db = shop_db();
    db.execute_batch("
        DELETE FROM dwh.DEALS;
        DELETE FROM dwh.USERS;
        DELETE FROM dwh.EVENTS_WIDE;
        CREATE TABLE dwh.TAGS (ID INTEGER);
        CREATE TEMP TABLE ids AS WITH RECURSIVE seq(i) AS (
          SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<15000
        ) SELECT i FROM seq;
        INSERT INTO dwh.USERS SELECT i, CASE WHEN i%3=0 THEN NULL ELSE 'DE' END FROM ids WHERE i<=1000;
        INSERT INTO dwh.DEALS SELECT i, CASE WHEN i%50=0 THEN 'paid' ELSE 'failed' END,
            i%50=0, 1+i%1000, i, 'web' FROM ids WHERE i<=10000;
        INSERT INTO dwh.EVENTS_WIDE SELECT d.ID,'deal',d.STATUS,u.COUNTRY
            FROM dwh.DEALS d JOIN dwh.USERS u ON u.ID=d.BUYER_ID;
        INSERT INTO dwh.EVENTS_WIDE SELECT i,'other','paid',NULL FROM ids WHERE i>10000;
    ").unwrap();
    db
}

fn execute(db: &Connection, query: &str) -> Vec<(i64, Option<String>)> {
    let mut statement = db.prepare(query).unwrap();
    let rows = statement
        .query_map([], |row| Ok((row.get("identifier")?, row.get("country")?)))
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn sqlite(out: &mut Results, flip: bool) {
    let db = database();
    let unsigned = |value: i64| u64::try_from(value).expect("negative SQLite count");
    // An isolated counter experiment, not the execution of the whole data
    // test manifest. Use an identical full scan for both summaries.
    let count = |extra| {
        let q = if extra {
            "SELECT count(ID),sum(HAS_RECEIPT != (STATUS='paid')),sum(STATUS='paid') FROM dwh.DEALS"
        } else {
            "SELECT count(ID),sum(HAS_RECEIPT != (STATUS='paid')),NULL FROM dwh.DEALS"
        };
        db.query_row(q, [], |row| {
            Ok((
                unsigned(row.get::<_, i64>(0)?),
                unsigned(row.get::<_, i64>(1)?),
                row.get::<_, Option<i64>>(2)?.map(unsigned),
            ))
        })
        .unwrap()
    };
    let mut paid = None;
    for extra in [flip, !flip] {
        let series = out
            .entry(format!("sqlite/summary/with_n={extra}"))
            .or_default();
        let ((rows, bad, n), _) = series.measure(|| count(extra));
        assert_eq!((rows, bad), (10_000, 0));
        series.record("executed_jobs", 1);
        series.record("input_rows", rows);
        paid = paid.or(n);
    }
    let physical = out.entry("sqlite/physical_counts".to_owned()).or_default();
    let (sizes, _) = physical.measure(|| {
        ["DEALS", "USERS", "EVENTS_WIDE", "TAGS"].map(|name| {
            let n = db
                .query_row(&format!("SELECT COUNT(*) FROM dwh.{name}"), [], |r| {
                    r.get::<_, i64>(0).map(unsigned)
                })
                .unwrap();
            (name, n)
        })
    });
    physical.record("executed_jobs", sizes.len() as u64);
    physical.record("population_rows", sizes.iter().map(|(_, n)| *n).sum());
    let mut p = shop(MODEL);
    let m = Model::new(&mut p);
    let stats = m.snapshot_for(paid, |table| {
        sizes.iter().find(|(t, _)| *t == table).unwrap().1
    });
    let mut modes = [Mode::R, Mode::RN];
    if flip {
        modes.reverse();
    }
    let paths = modes.map(|mode| {
        let (plan, planning) = read(out, "sqlite/plan", &m, "paid.lua", mode, &stats, None);
        (mode, sql(&plan), planning)
    });
    // The pair is comparable only when the two modes selected different plans.
    let mut expected = (1_i64..=200)
        .map(|i| {
            let id = i * 50;
            (id, ((1 + id % 1000) % 3 != 0).then(|| "DE".to_owned()))
        })
        .collect::<Vec<_>>();
    expected.sort();
    for (_, query, _) in &paths {
        let mut rows = execute(&db, query);
        rows.sort();
        assert_eq!(rows, expected);
    }
    let timings = paths.each_ref().map(|(mode, query, planning)| {
        let series = out.entry(format!("sqlite/execute/{mode:?}")).or_default();
        let (mut rows, ns) = series.measure(|| execute(&db, query));
        rows.sort();
        assert_eq!(rows, expected);
        series.record("plan_and_execute_ns", planning + ns);
        ns
    });
    if paths[0].1 != paths[1].1 {
        let fastest = *timings.iter().min().unwrap();
        for ((mode, _, _), ns) in paths.iter().zip(timings) {
            let series = out.get_mut(&format!("sqlite/execute/{mode:?}")).unwrap();
            series.wins += usize::from(ns == fastest);
            series.comparisons += 1;
            if fastest > 0 {
                series.record(
                    "slowdown_milli",
                    (ns as u128 * 1000 / fastest as u128) as u64,
                );
            }
        }
    }
}

#[test]
#[ignore = "synthetic cost and SQLite execution profile"]
fn synthetic_cost_profile() {
    let repetitions = std::env::var("TYPEQL_COST_SAMPLES")
        .map(|s| s.parse::<usize>().expect("positive sample count"))
        .unwrap_or(1);
    assert!(repetitions > 0);
    let mut out = Results::new();
    for i in 0..repetitions {
        for offset in 0..MODES.len() {
            let mode = MODES[(i + offset) % MODES.len()];
            shops(&mut out, mode);
            groups(&mut out, mode);
        }
        coverage(&mut out);
        sqlite(&mut out, i % 2 == 1);
    }
    for (name, data) in out {
        data.report(name);
    }
}

//! Small, opt-in measurement of the saved owner. The test binary hosts the
//! engine. One child per size keeps Linux VmHWM independent across sizes.
use super::*;
use std::{process::Command, time::Instant};

const SIZE: &str = "TYPEQL_QUICK_EVALUATION_SIZE";
const SIZES: [usize; 3] = [8, 16, 32];

#[test]
#[ignore = "optional saved-owner evaluation, see README"]
fn profile() {
    if let Ok(size) = std::env::var(SIZE) {
        let n = size.parse().unwrap();
        assert!(SIZES.contains(&n));
        measure(n);
        return;
    }
    for n in SIZES {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "quick_evaluation::profile",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SIZE, n.to_string())
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .status()
            .unwrap();
        assert!(status.success(), "evaluation failed at size {n}");
    }
}

fn owner_vm_hwm_kib() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix("VmHWM:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

const SCHEMA: &str = r#"
local ns = tq.namespace('sales')
ns.Deal = tq.dimension{key=tq.Integer}
local row = ns.Deal:with_namespace(ns)
row:declare('amount', tq.Number)
row:declare('fee', tq.Number)
"#;

const FORMULA: &str = r#"
local sales = tq.use('sales')
local metrics = tq.namespace('metrics')
sales.Deal:with_namespace(metrics).total = sales.Deal.amount * 2 + sales.Deal.fee
"#;

// The table that stores fee alone covers the full query. Both tables
// enumerate the same set and the logical declarations stay unchanged.
fn storage(shift: bool) -> String {
    format!(
        r#"
local sales = tq.use('sales')
local db = tq.namespace('storage')
local a = sales.Deal:materialized_as{{database='fixture', table='QUICK_A'}}
a.ID = a.id.key[1]
a.AMOUNT = a.amount
{}
db.A = a
local b = sales.Deal:materialized_as{{database='fixture', table='QUICK_B'}}
b.ID = b.id.key[1]
b.AMOUNT = b.amount
{}
db.B = b
"#,
        if shift { "" } else { "a.FEE = a.fee" },
        if shift { "b.FEE = b.fee" } else { "" },
    )
}

fn fixture(n: usize) -> Project {
    let project = Project::new();
    project.write("schema.lua", Some(SCHEMA));
    project.write("storage.lua", Some(&storage(false)));
    project.write("formula.lua", Some(FORMULA));
    project.write(
        "project.lua",
        Some(&format!(
            r#"
local sales = tq.use('sales')
tq.use('metrics')
local row = sales.Deal
local views = tq.namespace('views')
tq.use(views)
for i=1,{n} do row:with_namespace(views)['variant'..i] = row.total + i end
return row
"#
        )),
    );
    for i in 0..n {
        project.write(
            &format!("extra{i}.lua"),
            Some(&format!(
                r#"
local ns = tq.namespace('extra{i}')
ns.Item = tq.dimension{{key=tq.Integer}}
local item = ns.Item:with_namespace(ns)
for i=1,8 do item:declare('field'..i, tq.String) end
"#
            )),
        );
    }
    project
}

fn measure(n: usize) {
    let work = WorkCounters::with_cells().with_timings();
    let _scope = work.enter();
    let mut project = fixture(n);
    let path = crate::platform::normalized(&project.root.join("project.lua"));
    let mut peak = None;
    let mut phase = |name: &str, edit: Option<(&str, &str)>, physical: &str| {
        let request = SavedRequest::Explorer(Box::new(ExplorerRequest::Compile(DisplayRequest {
            max_lag: None,
            selector: DisplayTarget::File { path: path.clone() },
            scope: None,
        })));
        let before = [
            ("engine_steps", WorkKind::EngineSteps),
            ("sql_plan_steps", WorkKind::SqlPlanSteps),
            ("wave_visits", WorkKind::CellWaveVisits),
            ("source_recipes", WorkKind::SourceRecipes),
            ("recovery_terms", WorkKind::RecoveryTerms),
            ("source_directories", WorkKind::SourceDirectories),
            ("source_entries", WorkKind::SourceEntries),
            ("saved_hash_reads", WorkKind::SavedHashReads),
            ("saved_source_reads", WorkKind::SavedSourceReads),
            ("modules_scheduled", WorkKind::ModuleSchedule),
            ("module_scans", WorkKind::ModuleScans),
            ("module_lookups", WorkKind::ModuleLookups),
            ("module_decodes", WorkKind::ModuleDecodes),
            ("sql_plan_hits", WorkKind::SqlPlanHits),
            ("sql_plan_stores", WorkKind::SqlPlanStores),
            ("sql_plan_bytes", WorkKind::SqlPlanBytes),
            ("sql_translations", WorkKind::SqlTranslations),
            ("sql_nodes", WorkKind::SqlNodes),
            ("sql_printed_nodes", WorkKind::SqlPrintedNodes),
            ("temporary_evaluations", WorkKind::TemporaryEvaluations),
            ("temporary_stored_hits", WorkKind::TemporaryStoredHits),
            ("temporary_local_hits", WorkKind::TemporaryLocalHits),
            ("temporary_retained_hits", WorkKind::TemporaryRetainedHits),
        ]
        .map(|(key, kind)| (key, kind, work.count(kind)));
        let parses = project
            .model
            .as_ref()
            .map_or(0, |model| model.host.parse_work().parser_runs());
        let start = Instant::now();
        if let Some((file, source)) = edit {
            project.write(file, Some(source));
        }
        let model = project.model();
        let reply = model.execute_saved(request, || false);
        let elapsed = start.elapsed();
        let phase_ns = work.take_timings();
        let cells = work.take_cells();
        let vm_hwm = owner_vm_hwm_kib();
        peak = peak.max(vm_hwm);
        assert_eq!(work.take_cells(), Default::default());
        let counts = before
            .into_iter()
            .map(|(key, kind, prior)| (key, work.count(kind) - prior))
            .collect::<BTreeMap<_, _>>();
        let SavedReply::Explorer(result) = reply.unwrap() else {
            panic!("expected compiled SQL")
        };
        let sql = result["sql"].as_str().unwrap();
        let repeated = cells.evaluations - cells.unique_evaluations;
        let fraction = cells
            .touched_before
            .zip(cells.graph_before)
            .filter(|&(_, total)| total != 0)
            .map(|(touched, total)| touched as f64 / total as f64);
        let attempt = model.shared.status.lock().unwrap().report.clone();
        assert_eq!(model.diagnostics().unwrap(), json!([]), "{name}");
        let columns = result["result_columns"].as_array().unwrap();
        let last = format!("variant{n}");
        assert!(
            columns.iter().any(|column| column["name"] == last),
            "{name}: {columns:?}"
        );
        assert_eq!(sql.contains("QUICK_A"), physical == "QUICK_A");
        assert_eq!(sql.contains("QUICK_B"), physical == "QUICK_B");
        if name == "formula" {
            assert!(cells.touched_before.is_some_and(|count| count > 0));
        }
        if name == "noop" {
            assert_eq!(attempt["status"], "noop");
            assert_eq!(repeated, 0);
        }
        if name == "unrelated" {
            assert_eq!(attempt["status"], "success");
        }
        assert!(counts["sql_printed_nodes"] > 0, "{name}");
        if matches!(name, "noop" | "unrelated") {
            assert!(counts["sql_plan_hits"] > 0, "{name}");
            for key in ["sql_plan_stores", "sql_translations", "sql_nodes"] {
                assert_eq!(counts[key], 0, "{name}: {key}");
            }
        } else {
            assert!(counts["sql_plan_stores"] > 0, "{name}");
            assert!(counts["sql_translations"] > 0, "{name}");
        }
        let mut sample = json!({
            "size": n, "phase": name, "owner_response_us": elapsed.as_micros(),
            "owner_vm_hwm_kib": vm_hwm, "owner_peak_rss_kib": peak,
            "sql_bytes": sql.len(), "columns": columns.len(), "table": physical,
            "graph_before": cells.graph_before, "touched_before": cells.touched_before,
            "touched_fraction": fraction, "evaluations": cells.evaluations,
            "unique_evaluations": cells.unique_evaluations,
            "repeated_evaluations": repeated, "cell_cache_hits": cells.cache_hits,
            "factory_memo_hits": attempt["memo_hits"], "new_cells": attempt["new_cells"],
            "modules_executed": attempt["modules_executed"],
            "parser_runs": model.host.parse_work().parser_runs() - parses,
            "phase_ns": phase_ns
        });
        for (key, count) in counts {
            sample[key] = count.into();
        }
        eprintln!("{sample}");
        sql.to_owned()
    };
    let cold = phase("cold", None, "QUICK_A");
    assert_eq!(phase("noop", None, "QUICK_A"), cold);
    let formula = FORMULA.replace("* 2", "* 3");
    let changed = phase("formula", Some(("formula.lua", &formula)), "QUICK_A");
    assert_ne!(changed, cold);
    let rebound = phase("binding", Some(("storage.lua", &storage(true))), "QUICK_B");
    let extra = "local ns = tq.namespace('aside')\nns.Other = tq.dimension{key=tq.Integer}";
    assert_eq!(
        phase("unrelated", Some(("aside.lua", extra)), "QUICK_B"),
        rebound
    );
}

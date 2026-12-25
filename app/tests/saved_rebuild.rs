use super::saved_lsp::{model, string_hover, Lsp, SOURCE};
use crate::diagnostic_messages::has_error;
use crate::executions::{module_executions, wait_worker_running, worker_processes, worker_units};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    time::{Duration, Instant},
};
use typeql_lsp::platform::file_uri;

#[test]
fn did_change_without_save_uses_disk_hover() {
    let mut lsp = Lsp::baseline();
    let before = lsp.builds();
    lsp.change(
        2,
        &SOURCE.replace("tq.namespace('demo').Item.field", "true"),
    );
    string_hover(&lsp.hover_ready(3));
    assert_eq!(lsp.builds(), before);
    let r = lsp.report();
    assert_eq!(r["attempt"]["modules_executed"], 0);
    assert_eq!(r["attempt"]["new_cells"], 0);
}
#[test]
fn save_records_pending_without_parse_or_lua() {
    let mut lsp = Lsp::baseline();
    let before = lsp.report();
    let runs = lsp.builds();
    lsp.saved("demo/model.lua", &model(0., "Bool"));
    let after = lsp.report();
    assert_eq!(after["parse_work"], before["parse_work"]);
    assert_eq!(after["attempt"], before["attempt"]);
    assert_eq!(lsp.builds(), runs);
    assert!(!after["pending"].as_object().unwrap().is_empty());
}
#[test]
fn first_request_after_save_rebuilds_and_waits() {
    let mut lsp = Lsp::baseline();
    let before = lsp.report();
    lsp.saved("demo/model.lua", &model(0., "Bool"));
    let reply = lsp.hover_ready(3);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("Bool") || s.contains("true")),
        "{reply}"
    );
    let after = lsp.report();
    assert!(after["revision"].as_u64() > before["revision"].as_u64());
    assert_eq!(after["attempt"]["status"], "success");
    assert!(lsp.cli("check").status.success());
}
#[test]
fn two_saves_coalesce_until_one_request() {
    let mut lsp = Lsp::baseline();
    let before = lsp.report();
    let runs = lsp.builds();
    lsp.saved("demo/model.lua", &model(0., "Bool"));
    lsp.saved("demo/model.lua", &model(0., "Number"));
    let reply = lsp.hover_ready(3);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("Number")),
        "{reply}"
    );
    let after = lsp.report();
    assert_eq!(
        after["builds"].as_u64().unwrap(),
        before["builds"].as_u64().unwrap() + 1
    );
    assert_eq!(lsp.builds(), runs + 1);
    assert_eq!(after["attempt"]["modules_executed"], 1);
}
#[test]
fn request_without_save_reports_zero_rebuild_work() {
    let mut lsp = Lsp::baseline();
    let runs = lsp.builds();
    let inventory = lsp.report();
    let cells = inventory["cells"].clone();
    let names = inventory["names"].clone();
    for id in 3..6 {
        string_hover(&lsp.hover_ready(id));
        let r = lsp.report();
        assert_eq!(
            r["cells"], cells,
            "a query must not add model cells or names"
        );
        assert_eq!(
            r["names"], names,
            "query must preserve current model name metadata"
        );
        for key in ["modules_executed", "new_cells", "writes", "deleted_cells"] {
            assert_eq!(r["attempt"][key], 0, "{key}: {r}");
        }
    }
    assert_eq!(lsp.builds(), runs);
}
/// Keeps the gated module busy for about a second, far below the execution
/// budget. Model code cannot stop its own process (no os, semantics §3.3):
/// the test stops the worker from outside while this loop runs.
fn gate() -> String {
    "local n=0 while n<1e8 do n=n+1 end;".into()
}
fn stopped_executor(lsp: &Lsp) -> i32 {
    wait_worker_running(&lsp.root, "module", Duration::from_secs(15));
    // The unit has started; let it read its source and enter the gate loop,
    // which runs for about a second, before the executor is stopped.
    std::thread::sleep(Duration::from_millis(300));
    let workers = worker_processes(&lsp.root);
    assert_eq!(workers.len(), 1, "{workers:?}");
    let pid = workers[0];
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        if stat
            .rsplit_once(") ")
            .is_some_and(|(_, tail)| tail.starts_with('T'))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "fixture executor did not acknowledge SIGSTOP"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        worker_units(&lsp.root, "module").last(),
        Some(&None),
        "the gated module finished before the worker stopped"
    );
    pid
}
fn continue_executor(pid: i32) {
    assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
}
#[test]
fn save_during_rebuild_waits_for_the_next_revision() {
    for kind in ["Bool", "String"] {
        let mut lsp = Lsp::baseline();
        let before = lsp.report();
        let gated = model(0., "Number").replace(
            "local ns=tq.namespace('demo');",
            &(gate() + "local ns=tq.namespace('demo');"),
        );
        lsp.saved("demo/model.lua", &gated);
        lsp.hover(3);
        let pid = stopped_executor(&lsp);
        eprintln!("A6 {kind}: executor stopped");
        lsp.saved("demo/model.lua", &model(0., kind));
        eprintln!("A6 {kind}: save acknowledged");
        let during = lsp.report();
        eprintln!("A6 {kind}: control report acknowledged");
        assert_eq!(during["building"], true);
        assert!(!during["pending"].as_object().unwrap().is_empty());
        lsp.hover(4);
        continue_executor(pid);
        let first = lsp.response(3);
        eprintln!("A6 {kind}: Q1 response");
        assert!(first.get("error").is_none(), "{first}");
        let second = lsp.response(4);
        eprintln!("A6 {kind}: Q2 response");
        assert!(
            second["result"]["contents"]["value"]
                .as_str()
                .is_some_and(|s| s.contains(kind) || kind == "Bool" && s.contains("true")),
            "{second}"
        );
        let after = lsp.report();
        assert_eq!(
            after["builds"].as_u64().unwrap(),
            before["builds"].as_u64().unwrap() + 2
        );
    }
}
#[test]
fn rebuild_and_check_build_saved_files_and_check_fails() {
    let mut lsp = Lsp::new(0.);
    let rebuilt = lsp.cli("rebuild");
    assert!(
        rebuilt.status.success(),
        "{}",
        String::from_utf8_lossy(&rebuilt.stderr)
    );
    let r: Value = serde_json::from_slice(&rebuilt.stdout).unwrap();
    assert_eq!(r["attempt"]["status"], "success");
    lsp.saved(
        "demo/model.lua",
        "local broken = )
",
    );
    assert!(!lsp.cli("check").status.success());
    lsp.saved(
        "demo/model.lua",
        "error('semantic factory failure')",
    );
    let semantic = lsp.cli("check");
    assert!(
        !semantic.status.success(),
        "a semantic factory error must fail check"
    );
    let report: Value = serde_json::from_slice(&semantic.stdout).unwrap();
    assert!(has_error(&report, "semantic factory failure"), "{report}");
    lsp.saved("demo/model.lua", &model(0., "String"));
    assert!(lsp.cli("check").status.success());
}
#[test]
fn failed_rebuild_rolls_back_and_next_request_retries_pending() {
    let mut lsp = Lsp::baseline();
    let first = |kind: &str, table: &str| {
        format!(
            r#"
local ns=tq.namespace('first');ns.First=tq.dimension{{key=tq.Number}};tq.use(ns)
local first=ns.First:with_namespace(ns)
first.identifier=first.id.key[1]
first:declare('value',tq.{kind})
local source=ns.First:materialized_as{{database='main',table='{table}'}}
source.id=source.id.key[1];source.value=source.value
tq.namespace('dwh').FIRST=source
ns.First:require_storage{{from={{tq.namespace('dwh').FIRST}}}}
return first"#
        )
    };
    let entry = |model_source: String| {
        "local a=tq.namespace('first').First:with_namespace(tq.namespace('first'));".to_owned()
            + &model_source.replace("return true", "return a")
    };
    fs::write(
        lsp.root.join("demo/first.lua"),
        first("String", "first_old"),
    )
    .unwrap();
    lsp.saved("demo/model.lua", &entry(model(0., "String")));
    string_hover(&lsp.hover_ready(3));
    let sql = lsp.cli("sql");
    assert!(
        sql.status.success(),
        "{}",
        String::from_utf8_lossy(&sql.stderr)
    );
    assert!(String::from_utf8_lossy(&sql.stdout).contains("\"main\".\"first_old\""));
    let before = lsp.report();
    let first_runs = module_executions(&lsp.root, "demo.first");
    lsp.saved("demo/first.lua", &first("Bool", "first_new"));
    let gated = model(0., "Number").replace(
        "local ns=tq.namespace('demo');",
        &(gate() + "local ns=tq.namespace('demo');"),
    );
    lsp.saved("demo/model.lua", &entry(gated));
    lsp.hover(4);
    let deadline = Instant::now() + Duration::from_secs(15);
    while module_executions(&lsp.root, "demo.first") == first_runs {
        assert!(
            Instant::now() < deadline,
            "the first module did not execute"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let pid = stopped_executor(&lsp);
    eprintln!("A8: executor stopped after first module");
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let failed = lsp.response(4);
    eprintln!("A8: failure response");
    assert!(failed.get("error").is_some(), "{failed}");
    let report = lsp.report();
    eprintln!("A8: rollback report acknowledged");
    assert_eq!(report["revision"], before["revision"]);
    assert_eq!(
        report["cells"], before["cells"],
        "a module completed before the crash must not publish names or cells"
    );
    assert_eq!(report["attempt"]["status"], "failed");
    assert_eq!(
        report["names"], before["names"],
        "all name metadata must roll back with the wave"
    );
    assert!(
        report["pending"].as_object().unwrap().len() >= 2,
        "{report}"
    );
    let retried = lsp.hover_ready(5);
    eprintln!("A8: retry response");
    assert!(
        retried["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("Number")),
        "{retried}"
    );
    assert!(lsp.report()["pending"].as_object().unwrap().is_empty());
    let sql = lsp.cli("sql");
    assert!(
        sql.status.success(),
        "{}",
        String::from_utf8_lossy(&sql.stderr)
    );
    let sql = String::from_utf8_lossy(&sql.stdout);
    let shape = crate::declarations_api::sql_execution::profile(&sql);
    assert!(
        shape.occurrences(r#"table:"main"."first_new""#) > 0
            && shape.occurrences(r#"table:"main"."first_old""#) == 0,
        "{sql}"
    );
}
fn twenty() -> Lsp {
    let lsp = Lsp::new(0.);
    for i in 0..20 {
        let mut source=format!("\nlocal ns=tq.namespace('m{i}');ns.Item=tq.dimension{{key=tq.Integer}};tq.use(ns)\n");
        for j in 0..100 {
            source += &format!("ns.Item:with_namespace(ns):declare('field{j}',tq.String)\n");
        }
        source += "local field0=ns.Item.field0\nreturn true\n";
        fs::write(lsp.root.join(format!("demo/m{i}.lua")), source).unwrap();
    }
    fs::write(lsp.root.join("demo/model.lua"), "return true\n").unwrap();
    let mut lsp = lsp;
    lsp.open(&SOURCE);
    let path = lsp.root.join("demo/m0.lua");
    let source = fs::read_to_string(&path).unwrap();
    let offset = source.rfind("ns.Item.field0").unwrap() + 9;
    let line = source[..offset].matches('\n').count();
    let character = offset - source[..offset].rfind('\n').map_or(0, |i| i + 1);
    lsp.target = Some((path, line, character));
    string_hover(&lsp.hover_ready(2));
    lsp
}

fn edited_twenty_module_model() -> (Lsp, Value, Value) {
    let cold = Instant::now();
    let mut lsp = twenty();
    eprintln!("2k cold model build: {:?}", cold.elapsed());
    let before = lsp.report();
    let path = lsp.root.join("demo/m0.lua");
    let source = fs::read_to_string(path).unwrap().replacen(
        "declare('field0',tq.String)",
        "declare('field0',tq.Bool)",
        1,
    );
    let edit = Instant::now();
    lsp.saved("demo/m0.lua", &source);
    let reply = lsp.hover_ready(3);
    eprintln!("2k saved edit-to-hover: {:?}", edit.elapsed());
    assert!(reply.get("error").is_none(), "{reply}");
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("**metric:** [`Bool`]")),
        "{reply}"
    );
    let report = lsp.report();
    eprintln!("2k rebuild counters: {}", report["attempt"]);
    (lsp, before, report)
}

fn field0_cells(report: &Value) -> ([&str; 3], u64) {
    let rows = report["names"].as_array().unwrap();
    let one = |matches: fn(&Value) -> bool| {
        let mut selected = rows.iter().filter(|row| matches(row));
        let row = selected.next().expect("missing demo.m0 binding");
        assert!(selected.next().is_none(), "duplicate binding for {row}");
        assert_eq!(row[2]["metadata"]["declared_by"], "demo.m0");
        row
    };
    let declaration =
        one(|row| row[0] == "m0" && row[1].as_str().is_some_and(|s| s.starts_with("field0\0")));
    let validation = one(|row| {
        let key = &row[0]["value"];
        row[0]["kind"] == "metric_validation"
            && key["module"] == "demo.m0"
            && key["namespace"] == "m0"
            && key["name"] == "field0"
    });
    let read = one(|row| {
        let key = &row[0]["value"]["value"];
        row[0]["kind"] == "project"
            && row[0]["value"]["kind"] == "member_read"
            && key["module"] == "demo.m0"
            && key["path"] == "demo/m0.lua"
            && key["member_path"] == json!([])
    });
    let key = &read[0]["value"]["value"];
    assert_eq!(key["cell"], read[2]["cell"]);
    let local =
        one(|row| row[0]["kind"] == "local_validation" && row[0]["value"]["module"] == "demo.m0");
    assert_eq!(local[0]["value"]["check"], read[2]["cell"]);
    assert_eq!(local[2]["cell"], read[2]["cell"]);
    let cells = [declaration, validation, read].map(|row| row[2]["cell"].as_str().unwrap());
    assert_eq!(BTreeSet::from(cells).len(), 3);
    (cells, key["field"].as_u64().unwrap())
}

fn named_cells(report: &Value) -> BTreeSet<&str> {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[2]["cell"].as_str().unwrap())
        .collect()
}

#[test]
fn one_of_twenty_saved_modules_executes_and_rebuilds_only_users() {
    let (mut lsp, before, report) = edited_twenty_module_model();
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.m0"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["modules_executed"], 1);
    assert_eq!(report["attempt"]["new_cells"], 3, "{}", report["attempt"]);
    // The declaration and its metric family still account for two deletions.
    // The unused ns.Item.field0 now has a navigation root and a local check,
    // so the old Member survives the cold build and must also be collected.
    assert_eq!(
        report["attempt"]["deleted_cells"], 3,
        "{}",
        report["attempt"]
    );
    let (old, old_field) = field0_cells(&before);
    let (new, new_field) = field0_cells(&report);
    assert_eq!(old_field, new_field);
    let previous = named_cells(&before);
    let current = named_cells(&report);
    assert_eq!(&previous - &current, BTreeSet::from(old));
    assert_eq!(&current - &previous, BTreeSet::from(new));

    let mut inspect = |cell: &str| {
        lsp.send(json!({"id":4,"method":"typeql/inspect","params":{"cell":cell}}));
        let reply = lsp.response(4);
        assert!(reply.get("error").is_none(), "{reply}");
        reply.get("result").unwrap().clone()
    };
    for cell in old {
        assert!(inspect(cell).is_null(), "old cell {cell} survived GC");
    }
    let [source, family, member] = new.map(&mut inspect);
    assert_eq!(source["formula"]["operation"], "source-field");
    assert_eq!(family["formula"]["operation"], "metric-family");
    assert_eq!(member["formula"]["operation"], "member");
    assert_eq!(member["formula"]["inputs"][1]["Cell"], new[0]);
    for i in 1..20 {
        let name = format!("demo.m{i}");
        assert_eq!(report["cells"][&name], before["cells"][&name], "{name}");
        assert!(!report["cells"][&name].is_null());
    }
}
#[test]
fn saved_trivia_produces_zero_module_or_cell_work() {
    let mut lsp = twenty();
    let source = fs::read_to_string(lsp.root.join("demo/m0.lua")).unwrap();
    lsp.saved(
        "demo/m0.lua",
        &(String::from(
            "-- ordinary comment

",
        ) + &source),
    );
    lsp.target.as_mut().unwrap().1 += 2;
    string_hover(&lsp.hover_ready(3));
    let report = lsp.report();
    assert_eq!(report["attempt"]["modules_executed"], 0);
    assert_eq!(report["attempt"]["new_cells"], 0);
}
#[test]
fn moving_saved_declaration_only_rewrites_name_locations() {
    let mut lsp = twenty();
    let before = lsp.report();
    let source = fs::read_to_string(lsp.root.join("demo/m0.lua")).unwrap();
    lsp.saved(
        "demo/m0.lua",
        &(String::from(
            "


",
        ) + &source),
    );
    lsp.target.as_mut().unwrap().1 += 3;
    string_hover(&lsp.hover_ready(3));
    let report = lsp.report();
    assert_eq!(report["attempt"]["modules_executed"], 0);
    assert_eq!(report["attempt"]["new_cells"], 0);
    assert_eq!(report["cells"], before["cells"]);
    // Tables holding semantic cells (formulas, results, types, users, errors).
    // A moved declaration rewrites name/position records only.
    const SEMANTIC_CELL_TABLES: &[&str] = &[
        "cells.formulas",
        "cells.results",
        "cells.users",
        "cells.refcount",
        "cells.inferred_types",
        "calls",
    ];
    let written = report["attempt"]["write_tables"].as_object().unwrap();
    for table in SEMANTIC_CELL_TABLES {
        assert!(
            !written.contains_key(*table),
            "position edit wrote semantic table {table}: {report}"
        );
    }
    let (_, line, character) = lsp.target.as_ref().unwrap();
    lsp.send(json!({"id":4,"method":"textDocument/definition","params":{"textDocument":{"uri":lsp.uri()},"position":{"line":line,"character":character}}}));
    let definition = lsp.response(4);
    assert!(
        definition["result"]["range"]["start"]["line"]
            .as_u64()
            .is_some_and(|n| n >= 3),
        "{definition}"
    );
}
#[test]
fn unchanged_owner_restart_creates_no_cells() {
    let mut lsp = Lsp::baseline();
    let before = lsp.report();
    let info: Value =
        serde_json::from_slice(&fs::read(lsp.root.join(".typeql/workspace-owner.json")).unwrap())
            .unwrap();
    let workspace = typeql_lsp::workspace::Workspace::load(&lsp.root).unwrap();
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    string_hover(&lsp.hover_ready(3));
    let after = lsp.report();
    let next: Value =
        serde_json::from_slice(&fs::read(lsp.root.join(".typeql/workspace-owner.json")).unwrap())
            .unwrap();
    assert_ne!(info["pid"], next["pid"]);
    assert_eq!(after["attempt"]["new_cells"], 0);
    assert_eq!(after["attempt"]["modules_executed"], 0);
    assert_eq!(after["cells"], before["cells"]);
}
#[test]
fn a_created_module_is_discovered_and_built_on_the_next_request() {
    let mut lsp = Lsp::baseline();
    let extra = lsp.root.join("demo/extra.lua");
    fs::write(&extra, "local ns=tq.namespace('extra');ns.Extra=tq.dimension{key=tq.Integer};ns.Extra:with_namespace(ns):declare('tag',tq.String);return true\n").unwrap();
    lsp.send(json!({"method":"workspace/didChangeWatchedFiles","params":{"changes":[{"uri":file_uri(&extra),"type":1}]}}));
    let pending = lsp.report();
    let pending = pending["pending"].as_object().unwrap();
    assert!(
        pending.keys().any(|path| path.ends_with("extra.lua")),
        "{pending:?}"
    );
    string_hover(&lsp.hover_ready(3));
    let report = lsp.report();
    assert_eq!(report["attempt"]["status"], "success", "{report}");
    assert_eq!(report["attempt"]["modules"], json!(["demo.extra"]));
    assert!(report["cells"]["demo.extra"].is_object(), "{report}");
    assert!(
        report["pending"].as_object().unwrap().is_empty(),
        "{report}"
    );
}

/// Measurement scenario beside the historical 2k and 20k fixtures: one module
/// with 3000 one-line metric publications, checked cold. It reports the time
/// and has no budget yet.
#[test]
#[ignore = "measurement: release cold check of 3000 one-line publications"]
fn three_thousand_one_line_publications_cold_check() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let root = std::env::temp_dir().join(format!("typeql-3000-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library": sdk}).to_string(),
    )
    .unwrap();
    let mut source = String::from(
        "\nlocal ns=tq.namespace('wide')\ntq.set_default_namespace(ns)\ntq.use(ns)\nns.Item=tq.dimension{key=tq.Integer}\nlocal Item=ns.Item\nItem:declare('amount',tq.Number)\n",
    );
    for i in 0..3000 {
        source += &format!("Item.m{i}=Item.amount+{i}\n");
    }
    source += "return Item\n";
    fs::write(root.join("model.lua"), source).unwrap();
    let started = Instant::now();
    let output = std::process::Command::new(crate::lsp_binary::lsp_test_binary())
        .arg("check")
        .current_dir(&root)
        .env("TYPEQL_SELECTED_LAUNCHER", "measurement")
        .env("TYPEQL_STORE_FILE", ":memory:")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .output()
        .unwrap();
    let elapsed = started.elapsed();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["errors"], json!([]));
    let published = report["cells"]["model"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|key| key.starts_with("wide::m"))
        .count();
    assert_eq!(published, 3000);
    eprintln!("3000 one-line publications cold check: {elapsed:?}");
    eprintln!("3000 one-line publications counters: {}", report["attempt"]);
    fs::remove_dir_all(root).unwrap();
}

/// Measurement scenario beside the historical 2k and 20k fixtures: a shared
/// provider with 400 readers in two layers. After the owner restarted, an
/// edit of one leaf executes only the modules whose closures its call needs.
/// It reports the times and counters and has no time budget yet.
#[test]
#[ignore = "measurement: leaf edit after an owner restart, 400 readers of one provider"]
fn leaf_edit_after_owner_restart_with_four_hundred_readers() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let root = std::env::temp_dir().join(format!("typeql-readers-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let write = |name: &str, source: String| fs::write(root.join(name), source).unwrap();
    write("typeql.json", json!({"library": sdk}).to_string());
    write(
        "fam.lua",
        "tq.namespace('h').families=function(f) return f(1) end\n".into(),
    );
    // A function argument is never memoized: every execution of this
    // provider needs the closure published by fam.lua.
    write(
        "hist.lua",
        "local h=tq.namespace('h')\ntq.use(h)\nlocal function family(x) return x+1 end\nlocal v=h.families(family)\nh.cur=function(x) return x+v end\n".into(),
    );
    for i in 0..200 {
        write(
            &format!("c{i:03}.lua"),
            format!("local h=tq.use('h'); local a=h.cur({i})\ntq.namespace('c{i:03}').get=function(x) return a+x end\n"),
        );
        write(
            &format!("d{i:03}.lua"),
            format!("local a=tq.use('c{i:03}').get({i}); return tq.Unit\n"),
        );
    }
    let leaf = |argument: u32| format!("local h=tq.use('h'); local a=h.cur({argument}); return tq.Unit\n");
    write("leaf.lua", leaf(1000));
    let check = |phase: &str| {
        let started = Instant::now();
        let output = std::process::Command::new(crate::lsp_binary::lsp_test_binary())
            .arg("check")
            .current_dir(&root)
            .env("TYPEQL_SELECTED_LAUNCHER", "measurement")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{phase}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["errors"], json!([]), "{phase}");
        let mut attempt = report["attempt"].clone();
        let modules = attempt["modules"].take();
        eprintln!("400 readers {phase}: {:?}, counters: {attempt}", started.elapsed());
        modules
    };
    let stop = || {
        let workspace = typeql_lsp::workspace::Workspace::load(&root).unwrap();
        typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    };
    let cold = check("cold");
    let distinct = cold.as_array().unwrap().iter().map(|module| module.as_str().unwrap());
    assert_eq!(distinct.collect::<BTreeSet<_>>().len(), 403);
    write("leaf.lua", leaf(1001));
    assert_eq!(check("leaf edit, live owner"), json!(["leaf"]));
    stop();
    write("leaf.lua", leaf(1002));
    assert_eq!(
        check("leaf edit, restarted owner"),
        json!(["leaf", "hist", "fam", "hist", "leaf"])
    );
    stop();
    fs::remove_dir_all(root).unwrap();
}

use super::saved_lsp::{model, string_hover, Lsp, SOURCE};
use serde_json::{json, Value};
use std::{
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
        for key in [
            "modules_executed",
            "new_cells",
            "writes",
            "deleted_cells",
            "barriers",
        ] {
            assert_eq!(r["attempt"][key], 0, "{key}: {r}");
        }
    }
    assert_eq!(lsp.builds(), runs);
}
fn gate() -> String {
    r#"local f=assert(io.open('executor-pid','w'));local p=assert(io.open('/proc/self/stat'));local pid=p:read('*l'):match('^%d+');p:close();f:write(pid);f:close();os.execute('if mkdir gate-once 2>/dev/null; then kill -STOP '..pid..'; fi');"#.into()
}
fn stopped_executor(lsp: &Lsp) -> i32 {
    lsp.wait_file("executor-pid");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(pid) = fs::read_to_string(lsp.root.join("executor-pid"))
            .unwrap_or_default()
            .parse::<i32>()
        {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if stat
                .rsplit_once(") ")
                .is_some_and(|(_, tail)| tail.starts_with('T'))
            {
                return pid;
            }
        }
        assert!(
            Instant::now() < deadline,
            "fixture executor did not acknowledge SIGSTOP"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn continue_executor(lsp: &Lsp) {
    let pid = stopped_executor(lsp);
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
        stopped_executor(&lsp);
        eprintln!("A6 {kind}: executor stopped");
        lsp.saved("demo/model.lua", &model(0., kind));
        eprintln!("A6 {kind}: save acknowledged");
        let during = lsp.report();
        eprintln!("A6 {kind}: control report acknowledged");
        assert_eq!(during["building"], true);
        assert!(!during["pending"].as_object().unwrap().is_empty());
        lsp.hover(4);
        continue_executor(&lsp);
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
        "local tq=require('typeql');error('semantic factory failure')",
    );
    let semantic = lsp.cli("check");
    assert!(
        !semantic.status.success(),
        "a semantic factory error must fail check"
    );
    let report: Value = serde_json::from_slice(&semantic.stdout).unwrap();
    assert!(
        report["errors"]
            .to_string()
            .contains("semantic factory failure"),
        "{report}"
    );
    lsp.saved("demo/model.lua", &model(0., "String"));
    assert!(lsp.cli("check").status.success());
}
#[test]
fn failed_rebuild_rolls_back_and_next_request_retries_pending() {
    let mut lsp = Lsp::baseline();
    let first = |kind: &str, table: &str| {
        format!(
            r#"local tq=require('typeql')
local ns=tq.namespace('first');ns.First=tq.dimension(tq.Number)
local first=ns.First.with_namespace(ns)
first:declare('id',tq.Number,{{inverse=true}})
first:declare('value',tq.{kind})
local source=first:materialized_as{{database='main',table='{table}'}}
local decoded=tq.file_namespace('decoded')
first:from(source,function(read)
 local raw=read.with_namespace(source.columns);local out=read.with_namespace(decoded)
 out.id=raw.id;out.value=raw.value;return out
end,{{identity='id'}})
return first"#
        )
    };
    let entry = |model_source: String| {
        "local a=require('demo.first');".to_owned()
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
    lsp.saved("demo/first.lua", &first("Bool", "first_new"));
    let gated = model(0., "Number").replace(
        "local ns=tq.namespace('demo');",
        &(gate() + "local ns=tq.namespace('demo');"),
    );
    lsp.saved("demo/model.lua", &entry(gated));
    lsp.hover(4);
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
    assert!(
        sql.contains("\"main\".\"first_new\"") && !sql.contains("first_old"),
        "{sql}"
    );
}
fn twenty() -> Lsp {
    let lsp = Lsp::new(0.);
    let mut entry = String::new();
    for i in 0..20 {
        entry += &format!("require('demo.m{i}');\n");
        let mut source=format!("local tq=require('typeql')\nlocal ns=tq.namespace('m{i}');ns.Item=tq.dimension(tq.Number);tq.use(ns)\n");
        for j in 0..100 {
            source += &format!("ns.Item.with_namespace(ns):declare('field{j}',tq.String)\n");
        }
        source += "local field0=ns.Item.field0\nreturn true\n";
        fs::write(lsp.root.join(format!("demo/m{i}.lua")), source).unwrap();
    }
    entry += "return true\n";
    fs::write(lsp.root.join("demo/model.lua"), entry).unwrap();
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
            .is_some_and(|text| text.contains("**metric:** [`false | true`]")),
        "{reply}"
    );
    let report = lsp.report();
    eprintln!("2k rebuild counters: {}", report["attempt"]);
    (lsp, before, report)
}

#[test]
fn one_of_twenty_saved_modules_executes_and_rebuilds_only_users() {
    let (_lsp, before, report) = edited_twenty_module_model();
    assert_eq!(report["attempt"]["modules"], json!(["demo.m0"]), "{report}");
    assert_eq!(report["attempt"]["modules_executed"], 1);
    assert_eq!(report["attempt"]["new_cells"], 3, "{}", report["attempt"]);
    assert_eq!(
        report["attempt"]["deleted_cells"], 2,
        "{}",
        report["attempt"]
    );
    assert_eq!(report["attempt"]["barriers"], 0, "{}", report["attempt"]);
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
    fs::write(&extra, "local tq=require('typeql');local ns=tq.namespace('extra');ns.Extra=tq.dimension(tq.Number);ns.Extra.with_namespace(ns):declare('tag',tq.String);return true\n").unwrap();
    // The entry point now requires the new module; only the created file is
    // reported, so the edited entry point must be found by rehashing known paths.
    fs::write(
        lsp.root.join("demo/model.lua"),
        model(0., "String").replace("return true", "require('demo.extra');return true"),
    )
    .unwrap();
    lsp.send(json!({"method":"workspace/didChangeWatchedFiles","params":{"changes":[{"uri":file_uri(&extra),"type":1}]}}));
    let pending = lsp.report();
    let pending = pending["pending"].as_object().unwrap();
    assert!(
        pending.keys().any(|path| path.ends_with("extra.lua")),
        "{pending:?}"
    );
    assert!(
        pending.keys().any(|path| path.ends_with("model.lua")),
        "{pending:?}"
    );
    string_hover(&lsp.hover_ready(3));
    let report = lsp.report();
    assert_eq!(report["attempt"]["status"], "success", "{report}");
    assert!(report["cells"]["demo.extra"].is_object(), "{report}");
    assert!(
        report["pending"].as_object().unwrap().is_empty(),
        "{report}"
    );
}

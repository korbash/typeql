use super::saved_lsp::{model, string_hover, Lsp, SOURCE};
use serde_json::{json, Value};
use std::{
    fs,
    time::{Duration, Instant},
};
use typeql_lsp::platform::file_uri;

#[test]
fn namespace_hover_and_definition_follow_current_publications() {
    let mut lsp = Lsp::new(0.0);
    let source = r#"local api = tq.namespace("demo")
local imported = tq.use('demo', {only = {'field'}})
local item = imported.Item
local copy = tq.use(api)
local unrelated = "demo"
local function shadow(tq) return tq.namespace("demo") end
local own = tq.file_namespace("local_only")
own.Row = tq.dimension{key=tq.Integer}
local sdk = tq
local alias = sdk.use(api:only{"field"})
"#;
    lsp.open(source);
    lsp.saved(
        "demo/extra.lua",
        "local function make() end\ntq.namespace('demo').make = make\ntq.namespace('demo').more = function() end\n",
    );
    lsp.saved(
        "demo/metrics.lua",
        "local n = tq.use('demo')\nn.Item:with_namespace(n):declare('cost', tq.Number)\n",
    );
    let request = |lsp: &mut Lsp, method: &str, line: usize, token: &str| {
        let line_text = source.lines().nth(line).unwrap();
        let character = line_text.find(token).unwrap() + 1;
        lsp.send(json!({"id":10,"method":format!("textDocument/{method}"),
            "params":{"textDocument":{"uri":lsp.uri()},"position":{"line":line,"character":character}}}));
        let reply = lsp.response(10);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    };
    let files = [("extra", 2), ("metrics", 2), ("model", 4)];
    for (line, token) in [
        (0, "api"),
        (0, "namespace"),
        (0, "demo"),
        (1, "use"),
        (1, "demo"),
        (2, "imported"),
        (3, "use"),
        (3, "copy"),
        (9, "use"),
        (9, "alias"),
    ] {
        let hover = request(&mut lsp, "hover", line, token);
        let text = hover["contents"]["value"].as_str().unwrap_or_default();
        assert!(text.contains("**namespace:** `demo`"), "{token}: {hover}");
        assert!(!text.contains("view.lua"), "{text}");
        for (file, first) in files {
            let path = format!("demo/{file}.lua");
            let uri = file_uri(&lsp.root.join(&path));
            let link = format!("[`{path}:{first}`]({uri}#L{first})");
            assert_eq!(text.matches(&link).count(), 1, "{token}: {text}");
        }
        if token == "namespace" || token == "use" {
            let description = if token == "use" {
                "Импортирует метрики"
            } else {
                "Возвращает общее пространство имён"
            };
            assert!(text.contains(description), "{text}");
            assert!(text.contains("namespaces.lua#L"), "{text}");
        }
    }
    for (line, token) in [(0, "demo"), (1, "imported"), (2, "imported")] {
        let result = request(&mut lsp, "definition", line, token);
        assert_eq!(result.as_array().unwrap().len(), files.len(), "{result}");
        for (index, (file, first)) in files.into_iter().enumerate() {
            let uri = file_uri(&lsp.root.join(format!("demo/{file}.lua")));
            assert_eq!(result[index]["uri"], uri);
            assert_eq!(result[index]["range"]["start"]["line"], first - 1);
        }
    }
    let function = request(&mut lsp, "definition", 1, "use");
    assert!(function["uri"]
        .as_str()
        .unwrap()
        .ends_with("/namespaces.lua"));
    let own = request(&mut lsp, "definition", 6, "local_only");
    assert_eq!(own["uri"], lsp.uri(), "{own}");
    assert_eq!(own["range"]["start"]["line"], 7);
    let item = request(&mut lsp, "definition", 2, "Item");
    assert_eq!(item["uri"], file_uri(&lsp.root.join("demo/model.lua")));
    for (line, token) in [(1, "field"), (4, "demo"), (5, "demo"), (9, "field")] {
        assert!(request(&mut lsp, "hover", line, token).is_null());
    }
    lsp.saved("demo/extra.lua", "local n = tq.namespace('demo')\n");
    lsp.saved("demo/metrics.lua", "tq.use('demo')\n");
    let changed = request(&mut lsp, "definition", 1, "demo");
    assert_eq!(changed["uri"], item["uri"], "{changed}");
    let hover = request(&mut lsp, "hover", 0, "namespace");
    let text = hover["contents"]["value"].as_str().unwrap();
    assert!(text.contains("demo/model.lua:4"), "{text}");
    assert!(
        !text.contains("extra.lua") && !text.contains("metrics.lua"),
        "{text}"
    );
    lsp.stop();
}

#[test]
fn saved_input_change_during_build_restarts_once_for_the_new_version() {
    let mut lsp = Lsp::baseline();
    let before = lsp.report();
    lsp.saved("demo/model.lua", &model(0.0, "Bool"));
    let reply = lsp.hover_ready(3);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("Bool") || s.contains("true")),
        "{reply}"
    );
    assert_eq!(
        lsp.report()["builds"].as_u64().unwrap(),
        before["builds"].as_u64().unwrap() + 1
    );
    lsp.stop();
}
#[cfg(target_os = "linux")]
#[test]
fn restricted_query_deadline_does_not_limit_the_saved_builder() {
    let started = Instant::now();
    let mut lsp = Lsp::policy(1.5, true);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2));
    assert!(started.elapsed() >= Duration::from_millis(1400));
    assert_eq!(lsp.report()["attempt"]["status"], "success");
    lsp.stop();
}
#[test]
fn shutdown_of_one_client_preserves_the_owner_and_other_client() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2));
    let root = lsp.root.clone();
    let mut second = Lsp::connect(root.clone(), false);
    let start = Instant::now();
    lsp.stop();
    assert!(start.elapsed() < Duration::from_secs(2));
    second.open(SOURCE);
    string_hover(&second.hover_ready(2));
    assert_eq!(
        second.builds(),
        1,
        "second connection reuses the owner's build"
    );
    second.stop();
}

#[test]
fn a_saved_dependency_uses_the_new_snapshot() {
    let mut lsp = Lsp::configured(0.0, false, true);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2));
    lsp.saved(
        "demo/types.lua",
        "tq.namespace('type_fixture').field = function() return tq.Bool end",
    );
    let reply = lsp.hover_ready(3);
    assert!(
        reply["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("**metric:** [`Bool`]")),
        "{reply}"
    );
    assert_eq!(lsp.report()["attempt"]["status"], "success");
    lsp.stop();
}

#[test]
fn pull_diagnostics_are_scoped_to_connection_and_all_inputs() {
    let mut first = Lsp::new(0.0);
    first.open(SOURCE);
    let diagnostic = |lsp: &mut Lsp, id: i64, previous: Value| {
        lsp.send(json!({"id":id,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":lsp.uri()},"previousResultId":previous}}));
        lsp.response(id)
    };
    let clean = diagnostic(&mut first, 2, Value::Null);
    assert_eq!(clean["result"]["items"], json!([]), "{clean}");
    let id = clean["result"]["resultId"].clone();
    assert_eq!(
        diagnostic(&mut first, 3, id.clone())["result"]["kind"],
        "unchanged"
    );
    let before = first.report();
    let mut second = Lsp::connect(first.root.clone(), false);
    second.open(SOURCE);
    assert_eq!(
        diagnostic(&mut second, 2, id.clone())["result"]["kind"],
        "unchanged"
    );
    let same = second.report();
    assert_eq!(same["revision"], before["revision"]);
    assert_eq!(same["builds"], before["builds"]);
    first.saved("view.lua", SOURCE);
    assert_eq!(
        diagnostic(&mut first, 7, id.clone())["result"]["kind"],
        "unchanged"
    );
    let same = first.report();
    assert_eq!(same["revision"], before["revision"]);
    assert_eq!(same["attempt"]["modules_executed"], 0);
    assert_eq!(same["attempt"]["new_cells"], 0);
    first.saved("demo/model.lua", &model(0.0, "Bool"));
    let changed = diagnostic(&mut first, 4, id.clone());
    assert_eq!(changed["result"]["kind"], "full", "{changed}");
    assert_ne!(changed["result"]["resultId"], id);
    first.saved("view.lua", "local broken = )");
    let broken = diagnostic(&mut first, 5, Value::Null);
    assert!(
        !broken["result"]["items"].as_array().unwrap().is_empty(),
        "{broken}"
    );
    // The saved view belongs to the project and reports runtime failures.
    first.saved("view.lua", "error('semantic saved failure')");
    let semantic = diagnostic(&mut first, 6, broken["result"]["resultId"].clone());
    let items = semantic["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{semantic}");
    assert_eq!(items[0]["message"], "semantic saved failure", "{semantic}");
    first.stop();
    second.stop();
}

#[test]
fn shutdown_of_an_idle_builder_cannot_lose_an_input_notification() {
    for _ in 0..5 {
        let mut lsp = Lsp::new(0.0);
        lsp.open(SOURCE);
        string_hover(&lsp.hover_ready(2));
        lsp.send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":file_uri(&lsp.root.join("demo/model.lua"))}}}));
        let started = Instant::now();
        lsp.stop();
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[cfg(unix)]
#[test]
fn root_alias_reuses_owner_and_incompatible_peer_cannot_stop_it() {
    use std::{io::BufReader, os::unix::net::UnixStream};
    use typeql_lsp::protocol::{read_message, write_message};
    let mut first = Lsp::new(0.0);
    first.open(SOURCE);
    string_hover(&first.hover_ready(2));
    let metadata = || {
        serde_json::from_slice::<Value>(
            &fs::read(first.root.join(".typeql/workspace-owner.json")).unwrap(),
        )
        .unwrap()
    };
    let original = metadata();
    let alias = std::env::temp_dir().join(format!("typeql-owner-alias-{}", uuid::Uuid::new_v4()));
    std::os::unix::fs::symlink(&first.root, &alias).unwrap();
    let mut second = Lsp::connect(alias, false);
    second.open(SOURCE);
    string_hover(&second.hover_ready(2));
    assert_eq!(metadata()["pid"], original["pid"]);
    let mut socket = UnixStream::connect(original["address"].as_str().unwrap()).unwrap();
    write_message(
        &mut socket,
        &json!({"token":original["token"],"compatibility":["unsupported"],"method":"hold"}),
    )
    .unwrap();
    let rejection = read_message(&mut BufReader::new(socket)).unwrap().unwrap();
    assert_eq!(
        rejection["error"],
        "Incompatible workspace owner protocol, engine or SDK. Close clients and stop the owner explicitly before upgrading."
    );
    string_hover(&first.hover_ready(3));
    first.stop();
    second.stop();
}

#[cfg(unix)]
#[test]
fn owner_crash_reconnects_and_resynchronizes_the_open_client() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    // The hover is read from the model (demo/model.lua), not by executing Lua.
    let before = lsp.hover_ready(2);
    string_hover(&before);
    for id in 3..=5 {
        let metadata: Value = serde_json::from_slice(
            &fs::read(lsp.root.join(".typeql/workspace-owner.json")).unwrap(),
        )
        .unwrap();
        unsafe {
            assert_eq!(
                libc::kill(metadata["pid"].as_i64().unwrap() as i32, libc::SIGKILL),
                0
            );
        }
        std::thread::sleep(Duration::from_millis(50));
        let after = lsp.hover_ready(id);
        // Reconnection must preserve the complete documentation.
        assert_eq!(after["result"]["contents"], before["result"]["contents"]);
    }
    lsp.stop();
}

#[test]
fn invalid_cold_definition_is_a_request_error_and_the_server_keeps_serving() {
    let mut lsp = Lsp::new(0.0);
    lsp.open("local value=1\nreturn value\n");
    for (id, position) in [
        (2, json!({"line":100,"character":0})),
        (3, json!({"line":0,"character":100})),
    ] {
        lsp.send(json!({"id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":lsp.uri()},"position":position}}));
        let reply = lsp.response(id);
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    lsp.send(json!({"id":4,"method":"textDocument/definition","params":{"textDocument":{"uri":lsp.uri()},"position":{"line":1,"character":9}}}));
    let reply = lsp.response(4);
    assert_eq!(reply["result"]["range"]["start"]["line"], 0, "{reply}");
    lsp.stop();
}

#[test]
fn a_closed_dependency_changed_on_disk_recalculates_without_reopening() {
    let mut lsp = Lsp::configured(0.0, false, true);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2));
    let path = lsp.root.join("demo/types.lua");
    let uri = file_uri(&path);
    lsp.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":fs::read_to_string(&path).unwrap()}}}));
    lsp.send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}));
    fs::write(
        &path,
        "tq.namespace('type_fixture').field = function() return tq.Number end",
    )
    .unwrap();
    lsp.send(json!({"method":"workspace/didChangeWatchedFiles","params":{"changes":[{"uri":uri,"type":2}]}}));
    // Watched-file notifications start asynchronous work. Wait for its new
    // result, rather than treating the preceding publication as completion.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let response = lsp.hover_ready(3);
        if response["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("Number"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the closed dependency never recalculated: {response}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // Diagnostics must also finish without reopening the dependency.
    loop {
        lsp.send(json!({"id":4,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":lsp.uri()}}}));
        let response = lsp.response(4);
        if response["error"]["code"] == -32802 {
            assert!(
                Instant::now() < deadline,
                "diagnostics never completed: {response}"
            );
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        assert_eq!(response["result"]["items"], json!([]), "{response}");
        break;
    }
    lsp.stop();
}

#[test]
fn saved_diagnostics_move_after_a_comment_edit() {
    let mut lsp = Lsp::new(0.0);
    let source = "local value=)\nreturn value\n";
    lsp.open(source);
    let diagnostic = |lsp: &mut Lsp, id: i64| {
        lsp.send(json!({"id":id,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":lsp.uri()}}}));
        lsp.response(id)["result"]["items"].clone()
    };
    let previous = diagnostic(&mut lsp, 2);
    assert!(!previous.as_array().unwrap().is_empty());
    lsp.saved("view.lua", &format!("-- comment\n{source}"));
    let current = diagnostic(&mut lsp, 3);
    assert_eq!(current[0]["message"], previous[0]["message"]);
    assert_eq!(
        current[0]["range"]["start"]["line"].as_u64(),
        previous[0]["range"]["start"]["line"]
            .as_u64()
            .map(|n| n + 1)
    );
    assert_eq!(lsp.report()["attempt"]["modules_executed"], 0);
    lsp.stop();
}

#[test]
fn independent_modules_progress_and_cyclic_calls_finish_with_diagnostics() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    string_hover(&lsp.hover_ready(2));
    let independent = "\nlocal value=tq.String\nlocal result=value\n";
    lsp.saved("demo/model.lua", "error('broken project')");
    lsp.saved("view.lua", independent);
    // A broken module does not block saved SDK facts in another file.
    lsp.target = Some((lsp.root.join("view.lua"), 2, 16));
    let hover = lsp.hover_ready(3);
    assert_eq!(
        hover["result"]["range"],
        json!({"start":{"line":2,"character":13},"end":{"line":2,"character":18}})
    );
    let value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(value.starts_with("**dimension:** `String`"), "{hover}");
    assert!(
        value.contains("**Binding:** [`typeql.String`](file://")
            && value.contains("/lua/typeql/dimensions/builtins.lua#L4)"),
        "{hover}"
    );
    lsp.target = None;
    fs::write(lsp.root.join("cycle_a.lua"), "local b=tq.use('cycle_b');tq.namespace('cycle_a').build=function() return b.build() end").unwrap();
    fs::write(lsp.root.join("cycle_b.lua"), "local a=tq.use('cycle_a');tq.namespace('cycle_b').build=function() return a.build() end").unwrap();
    lsp.saved("demo/model.lua", "local a=tq.use('cycle_a');return a.build()\n");
    // The closing exported function call owns the cycle diagnostic.
    let model = file_uri(&lsp.root.join("cycle_b.lua"));
    let started = Instant::now();
    let mut report = Value::Null;
    for id in 4..9 {
        lsp.send(json!({"id":id,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":model}}}));
        report = lsp.response(id);
        if report["error"]["code"] != -32802 {
            break;
        }
        assert_eq!(report["error"]["data"]["retriggerRequest"], true);
    }
    assert!(started.elapsed() < Duration::from_secs(15));
    assert!(
        report["result"]["items"]
            .as_array()
            .is_some_and(|items| items
                .iter()
                .any(|item| item["message"]
                    == "cyclic exported Lua call")),
        "{report}"
    );
    lsp.stop();
}

#[test]
fn failed_notifications_leave_lsp_requests_available() {
    let mut lsp = Lsp::new(0.0);
    lsp.open(SOURCE);
    lsp.send(
        json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":"not-a-file-uri"}}}),
    );
    lsp.send(json!({"method":"workspace/didRenameFiles","params":{"files":[{"oldUri":"not-a-file-uri"}]}}));
    lsp.send(json!({"id":31,"method":"textDocument/hover","params":{"textDocument":{"uri":lsp.uri()},"position":{"line":999,"character":0}}}));
    let invalid = lsp.response(31);
    assert_eq!(invalid["error"]["code"], -32602, "{invalid}");
    string_hover(&lsp.hover_ready(32));
    lsp.stop();
}

#[test]
fn hover_links_the_explorer_unless_autostart_is_disabled() {
    for autostart in [true, false] {
        let mut lsp = Lsp::explorer(autostart);
        lsp.open(SOURCE);
        // The Explorer client starts in the background; hovers never wait for it long.
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut id = 2;
        let text = loop {
            let reply = lsp.hover_ready(id);
            string_hover(&reply);
            let text = reply["result"]["contents"]["value"]
                .as_str()
                .unwrap()
                .to_owned();
            if !autostart || text.contains("#typeql-token=") || Instant::now() > deadline {
                break text;
            }
            id += 1;
            std::thread::sleep(Duration::from_millis(100));
        };
        assert_eq!(text.contains("[Открыть в TypeQL]("), autostart);
        assert_eq!(text.contains("[Весь проект]("), autostart);
        assert_eq!(
            text.contains("http://localhost:") && text.contains("?inspect=1#typeql-token="),
            autostart,
            "{text}"
        );
        if autostart {
            assert!(text.contains("/metric/demo/field#typeql-token="));
            // The new client can have the same port, but must have a fresh token.
            let web = |action| {
                let output = std::process::Command::new(super::lsp_binary::lsp_test_binary())
                    .current_dir(&lsp.root)
                    .env("TYPEQL_SELECTED_LAUNCHER", "test")
                    .env("TYPEQL_SNOWFLAKE_OWNER", lsp.root.join("owner.json"))
                    .env_remove("TYPEQL_ROOT")
                    .env_remove("TYPEQL_STORE_FILE")
                    .arg(action)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                output.stdout
            };
            let running: Value = serde_json::from_slice(&web("--web-start")).unwrap();
            assert!(text.contains(running["access_token"].as_str().unwrap()));
            web("--web-stop");
            let fresh: Value = serde_json::from_slice(&web("--web-start")).unwrap();
            let token = fresh["access_token"].as_str().unwrap();
            assert!(!text.contains(token));
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                id += 1;
                let reply = lsp.hover_ready(id);
                if reply["result"]["contents"]["value"].as_str().unwrap().contains(token) {
                    break;
                }
                assert!(Instant::now() < deadline, "hover did not refresh the link");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        lsp.stop();
    }
}

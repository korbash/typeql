use serde_json::json;
use std::{
    fs,
    io::BufReader,
    path::Path,
    process::{Command, Stdio},
};
use typeql_lsp::protocol::{read_message, write_message};

#[test]
fn large_saved_models_ignore_unsaved_text_with_default_and_overridden_disk_stores() {
    saved_model_inputs(false, false);
}

#[test]
fn large_saved_models_complete_fields_with_default_and_overridden_disk_stores() {
    saved_model_inputs(true, false);
}

#[test]
fn saved_namespace_helpers_are_not_inferred_from_the_caller_file() {
    // Namespace call-output replay is a separate boundary; this fixture never
    // saves or rebuilds the helper, and only checks its saved editor answer.
    saved_model_inputs(false, true);
}

fn saved_model_inputs(check_completion: bool, helper_namespace: bool) {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for durable in [false, true] {
        let root =
            std::env::temp_dir().join(format!("typeql large inputs {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("demo")).unwrap();
        let absent = "\nif false then\nlocal absent=tq.file_namespace()\nlocal value=absent.Item\nend\nreturn true\n";
        fs::write(root.join("demo/empty.lua"), absent).unwrap();
        fs::write(root.join("demo/helper.lua"), "\ntq.namespace('file_helper').item=function() local ns=tq.file_namespace();ns.Item=tq.dimension{key=tq.Integer};return ns end\n").unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk}).to_string(),
        )
        .unwrap();
        let model = format!(
            "--{}\n{}",
            "padding".repeat(40000),
            r#"

local ns=tq.namespace('inputs');ns.Item=tq.dimension{key=tq.Integer};ns.Item:with_namespace(ns):declare('field',tq.String,{doc='Saved field documentation'});ns.Item:with_namespace(ns):declare('number_field',tq.Number)
tq.use('inputs');tq.use('inputs',{rename={field='renamed'}});local model=ns.Item;tq.namespace('file:demo/model')
local file=tq.file_namespace()
file.Item=ns.Item
local file_view=ns.Item;tq.use(file,{prefix='saved_'});for i=1,2 do ns.Item:with_namespace(file)['short_'..i]=model.field end
local first_value=file.Item
local file_alias=tq.file_namespace()
local chained=file_alias.Item
local chain_again=chained
local file_value=file_alias.Item
local repeated_value=file_view.saved_short_1

-- helper namespace scenario
local chain_value=chain_again.renamed
local standard_value=ns.Item
local short=tq.namespace('inputs')
local short_value=short.Item
if false then
  local emoji='😀';local numeric=model.number_field:abs()
  local bad=model.field:abs()
  local unknown=model.number_field:missing_method()
  local anonymous=(function() return model.number_field end)():abs()
  local textual=file_view.saved_short_1:upper()
  local dynamic=file_view.saved_short_1:abs()
  local missing_ns=tq.namespace('missing.saved')
  local missing_value=missing_ns.Item
end
local imported=tq.namespace('inputs').Item
local imported_alias=imported
local imported_value=imported_alias.renamed
if false then
  local missing=tq.namespace('no.such.provider').Item
  local missing_value=missing.field
end
  local value = model.field
return true
"#
        );
        let model = model.replace(
            "-- helper namespace scenario",
            if helper_namespace {
                "local foreign=tq.use('file_helper').item()\nlocal foreign_value=foreign.Item"
            } else {
                ""
            },
        );
        fs::write(root.join("demo/model.lua"), &model).unwrap();
        let source = "\n\n\nlocal outside=tq.namespace('inputs')\nlocal ref=outside.Item\n";
        fs::write(root.join("view.lua"), source).unwrap();
        let uri = typeql_lsp::platform::file_uri(&root.join("view.lua"));
        let mut input = Vec::new();
        let mut send = |message| input.push(message);
        send(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}));
        send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
        send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"lua","version":1,"text":source}}}),
        );
        // Queries read only the model (architecture §7); view.lua is outside it.
        let model_uri = typeql_lsp::platform::file_uri(&root.join("demo/model.lua"));
        let line = model[..model.find("local chain_value=chain_again.renamed").unwrap()]
            .matches('\n')
            .count();
        let position = json!({"line":line,"character":"local chain_value=chain_again.ren".len()});
        send(
            json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":position}}),
        );
        // Unsaved editor text, even larger than Linux's per-string exec limit,
        // is ignored: the next hover still answers from the saved file.
        let unsaved = model
            .replace("tq.String", "tq.Number")
            .replace("Saved field documentation", "Client-only documentation");
        send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":typeql_lsp::platform::file_uri(&root.join("demo/model.lua")),"languageId":"lua","version":1,"text":unsaved}}}),
        );
        send(
            json!({"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":position}}),
        );
        if check_completion {
            let completion_line = model[..model.find("  local value = model.field").unwrap()]
                .matches('\n')
                .count();
            send(
                json!({"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":model_uri},"position":{"line":completion_line,"character":"  local value = model.".len()}}}),
            );
        }
        if check_completion {
            let namespace_line = model[..model.find("tq.use('inputs');").unwrap()]
                .matches('\n')
                .count();
            // Both namespace and dimension aliases read the same saved Names.
            for id in [6, 7] {
                send(
                    json!({"jsonrpc":"2.0","id":id,"method":"textDocument/completion","params":{"textDocument":{"uri":model_uri},"position":{"line":namespace_line,"character":model.lines().nth(namespace_line).unwrap().find("ns.Item").unwrap()+3}}}),
                );
            }
            let value_line = model[..model.find("  local value = model.field").unwrap()]
                .matches('\n')
                .count();
            send(
                json!({"jsonrpc":"2.0","id":8,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":value_line,"character":17}}}),
            );
            send(
                json!({"jsonrpc":"2.0","id":9,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":namespace_line,"character":model.lines().nth(namespace_line).unwrap().find("ns.Item").unwrap()+1}}}),
            );
        }
        if check_completion {
            for (id, needle, character, method) in [
                (
                    13,
                    "local file_value=file_alias.Item",
                    "local file_value=file_alias.".len(),
                    "textDocument/completion",
                ),
                (
                    14,
                    "local file_value=file_alias.Item",
                    "local file_value=file_".len(),
                    "textDocument/hover",
                ),
                (
                    15,
                    "local chain_value=chain_again.renamed",
                    "local chain_value=chain_again.".len(),
                    "textDocument/completion",
                ),
                (
                    16,
                    "local chain_value=chain_again.renamed",
                    "local chain_value=chain_again.ren".len(),
                    "textDocument/hover",
                ),
                (
                    17,
                    "local imported_value=imported_alias.renamed",
                    "local imported_value=imported_alias.".len(),
                    "textDocument/completion",
                ),
                (
                    18,
                    "local imported_value=imported_alias.renamed",
                    "local imported_value=imported_alias.ren".len(),
                    "textDocument/hover",
                ),
                (
                    19,
                    "  local missing_value=missing.field",
                    "  local missing_value=missing.".len(),
                    "textDocument/completion",
                ),
                (
                    20,
                    "local first_value=file.Item",
                    "local first_value=file.".len(),
                    "textDocument/completion",
                ),
                (
                    21,
                    "local first_value=file.Item",
                    "local first_value=fi".len(),
                    "textDocument/hover",
                ),
                (
                    22,
                    "local file_value=file_alias.Item",
                    "local file_value=file_alias.It".len(),
                    "textDocument/definition",
                ),
                (
                    23,
                    "local first_value=file.Item",
                    "local first_value=file.It".len(),
                    "textDocument/definition",
                ),
            ] {
                let line = model[..model.find(needle).unwrap()].matches('\n').count();
                send(
                    json!({"id":id,"method":method,"params":{"textDocument":{"uri":model_uri},"position":{"line":line,"character":character}}}),
                );
            }
            for (id, needle, token, method) in [
                (29, "local short_value=short.Item", "Item", "hover"),
                (30, "local short_value=short.Item", "Item", "definition"),
                (31, "local short_value=short.Item", "Item", "completion"),
                (32, "local numeric=model.number_field:abs()", "abs", "hover"),
                (33, "local bad=model.field:abs()", "abs", "hover"),
                (
                    34,
                    "local unknown=model.number_field:missing_method()",
                    "missing_method",
                    "hover",
                ),
                (
                    35,
                    "local dynamic=file_view.saved_short_1:abs()",
                    "abs",
                    "hover",
                ),
                (36, "local missing_value=missing_ns.Item", "Item", "hover"),
                (
                    38,
                    "local missing_value=missing_ns.Item",
                    "Item",
                    "definition",
                ),
                (
                    39,
                    "local missing_value=missing_ns.Item",
                    "Item",
                    "completion",
                ),
                (
                    40,
                    "local anonymous=(function() return model.number_field end)():abs()",
                    "abs",
                    "hover",
                ),
                (41, "local short_value=short.Item", "short.Item", "hover"),
                (42, "local standard_value=ns.Item", "Item", "definition"),
                (
                    43,
                    "local textual=file_view.saved_short_1:upper()",
                    "upper",
                    "hover",
                ),
            ] {
                let line = model[..model.find(needle).unwrap()].matches('\n').count();
                let text = model.lines().nth(line).unwrap();
                let character = text[..text.find(token).unwrap()].encode_utf16().count();
                send(
                    json!({"id":id,"method":format!("textDocument/{method}"),"params":{"textDocument":{"uri":model_uri},"position":{"line":line,"character":character}}}),
                );
            }
            for (id, method) in [(45, "hover"), (46, "definition"), (47, "completion")] {
                send(
                    json!({"id":id,"method":format!("textDocument/{method}"),"params":{"textDocument":{"uri":uri},"position":{"line":4,"character":"local ref=outside.".len()}}}),
                );
            }
            let empty_uri = typeql_lsp::platform::file_uri(&root.join("demo/empty.lua"));
            send(
                json!({"id":27,"method":"textDocument/completion","params":{"textDocument":{"uri":empty_uri},"position":{"line":3,"character":"local value=absent.".len()}}}),
            );
            send(
                json!({"id":28,"method":"textDocument/hover","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":15}}}),
            );
            let line = model[..model.find("tq.use('inputs');").unwrap()]
                .matches('\n')
                .count();
            let character = model.lines().nth(line).unwrap().find("ns.Item").unwrap();
            send(
                json!({"id":10,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":line+2,"character":character+1}}}),
            );
            send(
                json!({"id":11,"method":"textDocument/completion","params":{"textDocument":{"uri":model_uri},"position":{"line":line+2,"character":character+3}}}),
            );
            let repeated_line = model[..model
                .find("local repeated_value=file_view.saved_short_1")
                .unwrap()]
                .matches('\n')
                .count()
                + 2;
            send(
                json!({"id":24,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":repeated_line,"character":"local repeated_value=file_view.saved_short".len()}}}),
            );
            send(
                json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":model_uri}}}),
            );
            send(
                json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":model_uri,"languageId":"lua","version":2,"text":"ignored unsaved text"}}}),
            );
            send(
                json!({"id":25,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":repeated_line,"character":"local repeated_value=file_view.saved_short".len()}}}),
            );
            let line = model[..model
                .find("local dynamic=file_view.saved_short_1:abs()")
                .unwrap()]
                .matches('\n')
                .count()
                + 2;
            let character = model.lines().nth(line - 2).unwrap().find("abs").unwrap();
            send(
                json!({"id":37,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":line,"character":character}}}),
            );
            let line = model[..model
                .find("local textual=file_view.saved_short_1:upper()")
                .unwrap()]
                .matches('\n')
                .count()
                + 2;
            let character = model.lines().nth(line - 2).unwrap().find("upper").unwrap();
            send(
                json!({"id":44,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":line,"character":character}}}),
            );
            send(json!({"id":12,"method":"typeql/rebuildReport","params":{}}));
        }
        if helper_namespace {
            let line = model[..model.find("local foreign_value=foreign.Item").unwrap()]
                .matches('\n')
                .count();
            send(
                json!({"id":26,"method":"textDocument/completion","params":{"textDocument":{"uri":model_uri},"position":{"line":line,"character":"local foreign_value=foreign.".len()}}}),
            );
            send(json!({"id":12,"method":"typeql/rebuildReport","params":{}}));
        }
        send(json!({"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}));
        send(json!({"jsonrpc":"2.0","method":"exit","params":null}));
        let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
        command
            .arg("--stdio")
            .current_dir(&root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_INPUTS")
            .env_remove("TYPEQL_STORE_INPUTS_FILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if durable {
            command.env("TYPEQL_STORE_FILE", root.join(".typeql/graph.redb"));
        } else {
            command.env_remove("TYPEQL_STORE_FILE");
        }
        let mut child = command.spawn().unwrap();
        let mut writer = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut replies = Vec::new();
        for message in input {
            if message["id"] == 10 {
                // A saved rebind replaces the current dynamic Name; neither
                // the original alias nor reopening may keep its old Cell.
                let changed = model.replace(
                    "ns.Item:with_namespace(file)['short_'..i]=model.field",
                    "ns.Item:with_namespace(file)['short_'..i]=model.number_field",
                );
                fs::write(
                    root.join("demo/model.lua"),
                    format!("-- shifted constructor\n\n{changed}"),
                )
                .unwrap();
                write_message(&mut writer,&json!({"jsonrpc":"2.0","method":"textDocument/didSave","params":{"textDocument":{"uri":model_uri}}})).unwrap();
            }
            write_message(&mut writer, &message).unwrap();
            if message.get("id").is_some() {
                let reply = loop {
                    let value = read_message(&mut reader).unwrap().expect("LSP exited");
                    if value["id"].is_number() {
                        assert_eq!(value["id"], message["id"]);
                        break value;
                    }
                };
                assert_eq!(reply["id"], message["id"]);
                replies.push(reply);
            }
        }
        drop(writer);
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&root).unwrap())
            .unwrap();
        for (id, expected) in [(2, "String"), (3, "String")] {
            let reply = replies.iter().find(|r| r["id"] == id).unwrap();
            assert!(
                reply["result"]["contents"]["value"]
                    .as_str()
                    .is_some_and(|s| s.contains(expected)),
                "durable={durable}: {reply}; {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let contents = reply["result"]["contents"]["value"].as_str().unwrap();
            assert!(contents.contains("Saved field documentation"), "{reply}");
            assert!(!contents.contains("Client-only documentation"), "{reply}");
        }
        if check_completion {
            let completion = replies.iter().find(|r| r["id"] == 4).unwrap();
            assert!(
                completion["result"]["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["label"] == "field"),
                "{completion}"
            );
        }
        if check_completion {
            let result = |id| &replies.iter().find(|r| r["id"] == id).unwrap()["result"];
            assert!(
                result(29)["contents"]["value"]
                    .as_str()
                    .is_some_and(|s| s.contains("dimension") && s.contains("Number")),
                "{}",
                result(29)
            );
            assert!(!result(30).is_null(), "{}", result(30));
            assert_eq!(result(30), result(42));
            assert_eq!(result(31), result(6));
            for (id, needle, shift) in [
                (32, "local numeric=model.number_field:abs()", 0),
                (37, "local dynamic=file_view.saved_short_1:abs()", 2),
            ] {
                let line = model[..model.find(needle).unwrap()].matches('\n').count();
                let text = model.lines().nth(line).unwrap();
                let start = text[..text.find("abs").unwrap()].encode_utf16().count();
                assert_eq!(
                    result(id)["range"],
                    json!({"start":{"line":line+shift,"character":start},"end":{"line":line+shift,"character":start+3}})
                );
                let value = result(id)["contents"]["value"].as_str().unwrap_or("");
                assert!(
                    value.contains("abs()")
                        && value.contains("Number")
                        && value.contains("typeql.number")
                        && value.contains("**Arguments:** 0"),
                    "{}",
                    result(id)
                );
                assert_eq!(
                    result(id)["range"]["end"]["character"].as_u64().unwrap()
                        - result(id)["range"]["start"]["character"].as_u64().unwrap(),
                    3
                );
            }
            // The same namespace under a loop variable: one description, each
            // at its own token.
            assert_eq!(result(41)["contents"], result(9)["contents"]);
            assert!(!result(41)["contents"].is_null(), "{}", result(41));
            assert_eq!(
                [result(41), result(9)].map(|hover| hover["range"]["start"]["line"].as_u64()),
                ["local short_value=short.Item", "local model=ns.Item"].map(|needle| {
                    Some(model[..model.find(needle).unwrap()].matches('\n').count() as u64)
                })
            );
            assert_eq!(result(39), &json!({"isIncomplete":false,"items":[]}));
            assert_eq!(
                result(47),
                &json!({"isIncomplete":false,"items":[{"label":"Item","kind":7,"detail":"Item","sortText":"1_Item"}]})
            );
            assert_eq!(
                result(45)["range"],
                json!({"start":{"line":4,"character":18},"end":{"line":4,"character":22}})
            );
            let outside_hover = result(45)["contents"]["value"].as_str().unwrap();
            assert!(
                outside_hover.starts_with("**dimension:** `Item`"),
                "{outside_hover}"
            );
            assert!(
                outside_hover.contains(&format!("Declared at [`Item`]({model_uri}#L4)")),
                "{outside_hover}"
            );
            assert!(
                outside_hover.contains(&format!("**Binding:** [`inputs.Item`]({model_uri}#L4)")),
                "{outside_hover}"
            );
            assert!(!outside_hover.contains("**Metrics**"), "{outside_hover}");
            assert_eq!(
                result(46),
                &json!({"uri":model_uri,"range":{"start":{"line":3,"character":0},"end":{"line":3,"character":0}}})
            );
            assert!(
                result(43)["contents"]["value"]
                    .as_str()
                    .is_some_and(|s| s.contains("upper()")
                        && s.contains("String")
                        && s.contains("typeql.string")),
                "{}",
                result(43)
            );
            for id in [33, 34, 35, 36, 38, 40, 44] {
                assert!(result(id).is_null(), "{}", result(id));
            }
            let items = &replies.iter().find(|r| r["id"] == 4).unwrap()["result"]["items"];
            assert!(
                items
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["label"] == "renamed"),
                "{items}"
            );
            for id in [6, 7, 11] {
                let reply = replies.iter().find(|r| r["id"] == id).unwrap();
                let items = reply["result"]["items"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{reply}"));
                assert!(items.iter().any(|i| i["label"] == "Item"), "{reply}");
                assert!(!items.iter().any(|i| i["label"] == "field"), "{reply}");
                assert!(!items.iter().any(|i| i["label"] == "renamed"), "{reply}");
            }
            for (id, expected) in [(8, "dimension"), (9, "namespace"), (10, "namespace")] {
                let reply = replies.iter().find(|r| r["id"] == id).unwrap();
                assert!(
                    reply["result"]["contents"]["value"]
                        .as_str()
                        .is_some_and(|v| v.contains(expected)),
                    "{reply}"
                );
            }
        }
        if check_completion {
            assert_eq!(
                replies.iter().find(|r| r["id"] == 13).unwrap()["result"],
                replies.iter().find(|r| r["id"] == 20).unwrap()["result"]
            );
            // Two aliases of one namespace: one description, each at its own token.
            let hover = |id: u64| &replies.iter().find(|r| r["id"] == id).unwrap()["result"];
            assert_eq!(hover(14)["contents"], hover(21)["contents"]);
            for (id, declaration, token) in [
                (14, "local file_value=file_alias.Item", "file_alias"),
                (21, "local first_value=file.Item", "file"),
            ] {
                let start = model.find(declaration).unwrap();
                let line = model[..start].matches('\n').count();
                let column = "local ".len() + declaration["local ".len()..].find('=').unwrap() + 1;
                assert_eq!(
                    hover(id)["range"],
                    json!({
                        "start":{"line":line,"character":column},
                        "end":{"line":line,"character":column + token.len()}
                    })
                );
            }
            let definition = &replies.iter().find(|r| r["id"] == 22).unwrap()["result"];
            assert!(!definition.is_null(), "{definition}");
            assert_eq!(
                definition,
                &replies.iter().find(|r| r["id"] == 23).unwrap()["result"]
            );
            for (id, expected) in [
                (14, "namespace"),
                (16, "String"),
                (18, "String"),
                (24, "Number"),
                (25, "Number"),
            ] {
                let reply = replies.iter().find(|r| r["id"] == id).unwrap();
                assert!(
                    reply["result"]["contents"]["value"]
                        .as_str()
                        .is_some_and(|s| s.contains(expected)),
                    "{reply}"
                );
            }
            for (id, expected) in [(13, "Item"), (15, "renamed"), (17, "renamed")] {
                let reply = replies.iter().find(|r| r["id"] == id).unwrap();
                assert!(
                    reply["result"]["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|i| i["label"] == expected),
                    "{reply}"
                );
            }
            for id in [19, 27] {
                let missing = &replies.iter().find(|r| r["id"] == id).unwrap()["result"];
                assert!(
                    missing["items"]
                        .as_array()
                        .is_none_or(|items| items.is_empty()),
                    "{missing}"
                );
            }
            assert!(replies.iter().find(|r| r["id"] == 28).unwrap()["result"].is_null());
            let items = &replies.iter().find(|r| r["id"] == 17).unwrap()["result"]["items"];
            assert!(
                !items
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["label"] == "short_1"),
                "file_namespace exports do not implicitly import names: {items}"
            );
            let report = &replies.iter().find(|r| r["id"] == 12).unwrap()["result"];
            assert_eq!(report["attempt"]["modules_executed"], 0, "{report}");
            assert_eq!(report["attempt"]["new_cells"], 0, "{report}");
        }
        if helper_namespace {
            let reply = replies.iter().find(|r| r["id"] == 26).unwrap();
            assert!(reply.get("error").is_none(), "{reply}");
            assert!(
                reply["result"]["items"].as_array().unwrap().is_empty(),
                "{reply}"
            );
            let report = &replies.iter().find(|r| r["id"] == 12).unwrap()["result"];
            assert_eq!(report["attempt"]["modules_executed"], 0, "{report}");
            assert_eq!(report["attempt"]["new_cells"], 0, "{report}");
        }
        assert_eq!(
            crate::executions::module_executions(&root, "demo.model"),
            if check_completion { 2 } else { 1 },
            "only initial construction and the saved rebind execute model Lua"
        );
        assert_eq!(root.join(".typeql/graph.redb").is_file(), durable);
        assert_eq!(root.join(".typeql/model.redb").is_file(), !durable);
        if durable {
            assert!(!fs::read_dir(root.join(".typeql"))
                .unwrap()
                .any(|entry| entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("worker-inputs-")));
        }
        fs::remove_dir_all(root).unwrap();
    }
}

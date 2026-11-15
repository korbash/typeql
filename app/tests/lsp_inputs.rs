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
    saved_model_inputs(false);
}

#[test]
fn large_saved_models_complete_fields_with_default_and_overridden_disk_stores() {
    saved_model_inputs(true);
}

fn saved_model_inputs(check_completion: bool) {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for durable in [false, true] {
        let root =
            std::env::temp_dir().join(format!("typeql large inputs {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("demo")).unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
        )
        .unwrap();
        let model = format!(
            "--{}\n{}",
            "padding".repeat(40000),
            r#"
local tq = require('typeql')
local builds=assert(io.open('builds','a'));builds:write('x');builds:close()
local ns=tq.namespace('inputs');ns.Item=tq.dimension(tq.Number);ns.field=tq.metric(ns.Item,tq.String)
tq.use('inputs');tq.use('inputs',{rename={field='renamed'}});local model=ns.Item
local file=tq.file_namespace()
file.Item=ns.Item
for i=1,2 do file['short_'..i]=ns.field end
local file_alias=file
local chained=file_alias.Item
local chain_again=chained
local file_value=file_alias.Item
local chain_value=chain_again.renamed
local imported=tq.import('inputs','Item')
local imported_alias=imported
local imported_value=imported_alias.renamed
if false then
  local missing=tq.import('no.such.provider','Item')
  local missing_value=missing.field
end
  local value = model.field
return true
"#
        );
        fs::write(root.join("demo/model.lua"), &model).unwrap();
        let source = "local s = require('demo.model')()\nlocal value = s.Model.field\n";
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
        let line = model[..model.find("local ns=tq.namespace").unwrap()]
            .matches('\n')
            .count();
        let position = json!({"line":line,"character":"local ns=tq.namespace('inputs');ns.Item=tq.dimension(tq.Number);ns.f".len()});
        send(
            json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":position}}),
        );
        // Unsaved editor text, even larger than Linux's per-string exec limit,
        // is ignored: the next hover still answers from the saved file.
        let unsaved = model.replace("tq.String", "tq.Number");
        send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":typeql_lsp::platform::file_uri(&root.join("demo/model.lua")),"languageId":"lua","version":1,"text":unsaved}}}),
        );
        send(
            json!({"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":position}}),
        );
        if check_completion {
            let completion_line = model[..model.find("  local value = model.field").unwrap()]
                .matches('\n').count();
            send(
                json!({"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":model_uri},"position":{"line":completion_line,"character":"  local value = model.".len()}}}),
            );
        }
        if check_completion {
            let namespace_line=model[..model.find("tq.use('inputs');").unwrap()].matches('\n').count();
            // Both namespace and dimension aliases read the same saved Names.
            for id in [6, 7] {
                send(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/completion","params":{"textDocument":{"uri":model_uri},"position":{"line":namespace_line,"character":model.lines().nth(namespace_line).unwrap().find("ns.Item").unwrap()+3}}}));
            }
            let value_line=model[..model.find("  local value = model.field").unwrap()].matches('\n').count();
            send(json!({"jsonrpc":"2.0","id":8,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":value_line,"character":17}}}));
            send(json!({"jsonrpc":"2.0","id":9,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":namespace_line,"character":model.lines().nth(namespace_line).unwrap().find("ns.Item").unwrap()+1}}}));
        }
        if check_completion {
            for (id,needle,character,method) in [
                (13,"local file_value=file_alias.Item","local file_value=file_alias.".len(),"textDocument/completion"),
                (14,"local file_value=file_alias.Item","local file_value=file_".len(),"textDocument/hover"),
                (15,"local chain_value=chain_again.renamed","local chain_value=chain_again.".len(),"textDocument/completion"),
                (16,"local chain_value=chain_again.renamed","local chain_value=chain_again.ren".len(),"textDocument/hover"),
                (17,"local imported_value=imported_alias.renamed","local imported_value=imported_alias.".len(),"textDocument/completion"),
                (18,"local imported_value=imported_alias.renamed","local imported_value=imported_alias.ren".len(),"textDocument/hover"),
                (19,"  local missing_value=missing.field","  local missing_value=missing.".len(),"textDocument/completion"),
            ] {
                let line=model[..model.find(needle).unwrap()].matches('\n').count();
                send(json!({"id":id,"method":method,"params":{"textDocument":{"uri":model_uri},"position":{"line":line,"character":character}}}));
            }
            let line=model[..model.find("tq.use('inputs');").unwrap()].matches('\n').count();
            let character=model.lines().nth(line).unwrap().find("ns.Item").unwrap();
            send(json!({"id":10,"method":"textDocument/hover","params":{"textDocument":{"uri":model_uri},"position":{"line":line+2,"character":character+1}}}));
            send(json!({"id":11,"method":"textDocument/completion","params":{"textDocument":{"uri":model_uri},"position":{"line":line+2,"character":character+3}}}));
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
            if message["id"]==10 {
                fs::write(root.join("demo/model.lua"),format!("-- shifted constructor\n\n{model}")).unwrap();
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
        for (id, expected) in [(2, "String"), (3, "String")] {
            let reply = replies.iter().find(|r| r["id"] == id).unwrap();
            assert!(
                reply["result"]["contents"]["value"]
                    .as_str()
                    .is_some_and(|s| s.contains(expected)),
                "durable={durable}: {reply}; {}",
                String::from_utf8_lossy(&output.stderr)
            );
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
            let items=&replies.iter().find(|r|r["id"]==4).unwrap()["result"]["items"];
            assert!(items.as_array().unwrap().iter().any(|i|i["label"]=="renamed"),"{items}");
            for id in [6,7,11] {
                let reply=replies.iter().find(|r|r["id"]==id).unwrap();
                let items=reply["result"]["items"].as_array().unwrap();
                assert!(items.iter().any(|i|i["label"]=="Item"),"{reply}");
                assert!(items.iter().any(|i|i["label"]=="field"),"{reply}");
                assert!(!items.iter().any(|i|i["label"]=="renamed"),"{reply}");
            }
            for (id,expected) in [(8,"dimension"),(9,"namespace"),(10,"namespace")] {
                let reply=replies.iter().find(|r|r["id"]==id).unwrap();
                assert!(reply["result"]["contents"]["value"].as_str().is_some_and(|v|v.contains(expected)),"{reply}");
            }
        }
        if check_completion {
            for (id,expected) in [(14,"namespace"),(16,"String"),(18,"String")] {
                let reply=replies.iter().find(|r|r["id"]==id).unwrap();
                assert!(reply["result"]["contents"]["value"].as_str().is_some_and(|s|s.contains(expected)),"{reply}");
            }
            for (id,expected) in [(13,"short_1"),(13,"short_2"),(15,"renamed"),(17,"renamed")] {
                let reply=replies.iter().find(|r|r["id"]==id).unwrap();
                assert!(reply["result"]["items"].as_array().unwrap().iter().any(|i|i["label"]==expected),"{reply}");
            }
            let missing=&replies.iter().find(|r|r["id"]==19).unwrap()["result"];
            assert!(missing["items"].as_array().is_none_or(|items|items.is_empty()),"{missing}");
            let items=&replies.iter().find(|r|r["id"]==17).unwrap()["result"]["items"];
            assert!(!items.as_array().unwrap().iter().any(|i|i["label"]=="short_1"),"file_namespace exports do not implicitly import names: {items}");
            let report=&replies.iter().find(|r|r["id"]==12).unwrap()["result"];
            assert_eq!(report["attempt"]["modules_executed"],0,"{report}");
            assert_eq!(report["attempt"]["new_cells"],0,"{report}");
        }
        assert_eq!(fs::read(root.join("builds")).unwrap(),b"x","editor requests must not execute model Lua");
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
        typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&root).unwrap())
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}

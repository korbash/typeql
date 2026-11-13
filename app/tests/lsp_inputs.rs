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
return function()
  local p = tq.project {name='large_inputs'}
  local model = p:dimension {name='Item', identity=tq.Number, metrics={field=tq.returns(tq.String)}}
  return {project=p, Model=model}
end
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
        let position = json!({"line":1,"character":"local value = s.Model.f".len()});
        send(
            json!({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":uri},"position":position}}),
        );
        // Framed buffer messages also carry unsaved input larger than Linux's
        // per-string exec limit and invalidate the previous overlay graph.
        let unsaved = model.replace("tq.String", "tq.Number");
        send(
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":typeql_lsp::platform::file_uri(&root.join("demo/model.lua")),"languageId":"lua","version":1,"text":unsaved}}}),
        );
        send(
            json!({"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":uri},"position":position}}),
        );
        send(
            json!({"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":"local value = s.Model.".len()}}}),
        );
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
            write_message(&mut writer, &message).unwrap();
            if message.get("id").is_some() {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                let reply = loop {
                    let value = read_message(&mut reader).unwrap().expect("LSP exited");
                    if value["id"].is_number() {
                        assert_eq!(value["id"], message["id"]);
                        if matches!(
                            value["result"]["data"]["freshness"]["state"].as_str(),
                            Some("preparing" | "stale")
                        ) {
                            assert!(std::time::Instant::now() < deadline, "{value}");
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            write_message(&mut writer, &message).unwrap();
                            continue;
                        }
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
        let completion = replies.iter().find(|r| r["id"] == 4).unwrap();
        assert!(
            completion["result"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == "field"),
            "{completion}"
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
        typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&root).unwrap())
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}

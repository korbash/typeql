//! Full-position compatibility capture against the fixed public-example golden.
//! Generated artifacts stay outside the SDK; tests never update the golden.
use super::*;
use crate::syntax::{self, Position};
use std::collections::BTreeMap;
use std::path::PathBuf;
const DIMENSIONS_MODEL: &str = "return function() local m=require('examples.dimensions.main');return {project=m.schema.project,base={Human=m.schema.Human,Bot=m.schema.Bot,User=m.schema.User,Deal=m.schema.Deal},queries=m.queries,tables=m.storage} end\n";

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == ".typeql" {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}
fn example_workspace(root: &Path) {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    copy_tree(&repository.join("lua/typeql"), &root.join("lua/typeql"));
    copy_tree(&repository.join("examples"), &root.join("examples"));
    fs::create_dir_all(root.join("app/target/release")).unwrap();
    let binary = format!("typeql-lsp{}", std::env::consts::EXE_SUFFIX);
    fs::copy(
        repository.join("app/target/release").join(&binary),
        root.join("app/target/release").join(&binary),
    )
    .unwrap();
    fs::write(
        root.join("typeql.json"),
        r#"{"entrypoint":"examples.project","library":"."}"#,
    )
    .unwrap();
}

#[test]
fn dimensions_entrypoint_replay_keeps_registered_declarations_current() {
    let root = std::env::temp_dir().join(format!(
        "typeql-dimensions-entrypoint-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    example_workspace(&root);
    let path = root.join("examples/dimensions/main.lua");
    let mut source = fs::read_to_string(&path).unwrap();
    // Keep branch/loop inspection coverage independent of the example's
    // separate executable verification phase.
    let branch = "for _, name in ipairs {'profiles'} do\n  if arg and arg[1]~='--check' then print('-- '..name) end\nend\n";
    let end = source.find("return { schema =").unwrap();
    source.insert_str(end, branch);
    fs::write(&path, &source).unwrap();
    let at = |needle: &str, inside: usize| {
        let offset = source.find(needle).unwrap() + inside;
        let prefix = &source[..offset];
        json!({"line":prefix.bytes().filter(|b|*b==b'\n').count(),
            "character":prefix.rsplit('\n').next().unwrap().encode_utf16().count()})
    };
    fs::write(root.join("project.lua"), DIMENSIONS_MODEL).unwrap();
    fs::write(
        root.join("typeql.json"),
        r#"{"entrypoint":"project","library":"."}"#,
    )
    .unwrap();
    let mut worker = Worker::default();
    worker.configure_editor_policy();
    worker
        .evaluate(&root, "model", json!({}), json!([]), None)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    worker
        .runtime
        .as_ref()
        .unwrap()
        .wait(|| Instant::now() >= deadline)
        .unwrap();
    let uri = file_uri(&path);
    let documents = std::collections::HashMap::from([(
        uri.clone(),
        crate::requests::Document {
            probe_offsets: syntax::probe_offsets(&source).unwrap(),
            text: source.clone(),
            version: Some(1),
        },
    )]);
    let diagnostics = crate::requests::evaluate_diagnostic(
        &mut worker,
        &root,
        &documents,
        &json!({"textDocument":{"uri":uri}}),
    )
    .unwrap();
    assert_eq!(diagnostics, json!([]), "fixture {}", root.display());
    let mut reader = Worker::default();
    reader.attach(worker.runtime.as_ref().unwrap().clone());
    reader.context_pool(worker.pool.unwrap());
    reader.snapshot_reads();
    reader.prepare(&root, None);
    let sdk_hover = crate::requests::evaluate_request(
        &mut reader,
        &root,
        &documents,
        "hover",
        &json!({"textDocument":{"uri":uri},"position":at("tq.defined",1)}),
        None,
    )
    .unwrap();
    assert!(sdk_hover.is_null(), "SDK table hover: {sdk_hover}");
    let completion = crate::requests::evaluate_request(
        &mut reader,
        &root,
        &documents,
        "completion",
        &json!({"textDocument":{"uri":uri},"position":at("tq.defined",3)}),
        None,
    )
    .unwrap();
    assert!(
        completion["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "{completion}"
    );
    for position in [
        at("WithConfirmation.confirmed", "WithConfirmation.".len() + 1),
        at("{'id', User.id}", "{'id', User.".len() + 1),
        at(
            "'upper_name', OnlyBots.upper_name",
            "'upper_name', OnlyBots.".len() + 1,
        ),
    ] {
        let hover = crate::requests::evaluate_request(
            &mut reader,
            &root,
            &documents,
            "hover",
            &json!({"textDocument":{"uri":uri},"position":position}),
            None,
        )
        .unwrap();
        assert!(!hover.is_null(), "{hover}");
        assert!(
            !matches!(
                hover["data"]["freshness"]["state"].as_str(),
                Some("preparing" | "stale")
            ),
            "{hover}"
        );
    }
    for position in [at("User:filter", 6), at("User:in_", 6)] {
        let hover = crate::requests::evaluate_request(
            &mut reader,
            &root,
            &documents,
            "hover",
            &json!({"textDocument":{"uri":uri},"position":position}),
            None,
        )
        .unwrap();
        let markdown = hover["contents"]["value"].as_str().unwrap();
        let metrics = markdown
            .split("**Metrics**\n")
            .nth(1)
            .unwrap()
            .split("\n\n")
            .next()
            .unwrap();
        assert_eq!(metrics.lines().count(), 7, "{hover}");
        for (name, line) in [
            ("id", 15),
            ("name", 16),
            ("email", 11),
            ("registration_date", 12),
            ("kind", 13),
            ("confirmed", 14),
            ("upper_name", 17),
        ] {
            assert!(
                metrics.contains(&format!(
                    "[`{name}`](file://{}#L{line})",
                    crate::platform::normalized(&root.join("examples/dimensions/schema.lua"))
                )),
                "{hover}"
            );
        }
    }
    let hover = crate::requests::evaluate_request(
        &mut reader,
        &root,
        &documents,
        "hover",
        &json!({"textDocument":{"uri":uri},"position":at("print('-- '..name)",1)}),
        None,
    )
    .unwrap();
    assert!(
        !hover.is_null(),
        "standard function in a conditional branch: {hover}"
    );
    assert_ne!(hover["data"]["freshness"]["state"], "preparing", "{hover}");
    let hover = crate::requests::evaluate_request(
        &mut reader,
        &root,
        &documents,
        "hover",
        &json!({"textDocument":{"uri":uri},"position":at("print('-- '..name)","print('-- '..".len()+1)}),
        None,
    )
    .unwrap();
    assert!(
        hover.is_null(),
        "a loop string in a conditional branch: {hover}"
    );
    reader.pool = None;
    drop(reader);
    drop(worker);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn changing_only_realization_refreshes_sql_with_the_same_result_type() {
    let root = std::env::temp_dir().join(format!(
        "typeql-realization-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    example_workspace(&root);
    let path = root.join("examples/project.lua");
    let original = fs::read_to_string(&path).unwrap();
    let source = original.replace("local Items = p:table(\"items\", { id = Item.id, label = Item.label })",
        "local ItemsA = p:table(\"items_a\", { id = Item.id, label = Item.label })\nlocal ItemsB = p:table(\"items_b\", { id = Item.id, label = Item.label })\nlocal Items = ItemsA");
    assert_ne!(source, original);
    fs::write(&path, &source).unwrap();
    let mut worker = Worker::default();
    worker.configure_editor_policy();
    worker
        .evaluate(&root, "model", json!({}), json!([]), None)
        .unwrap();
    let compile = |worker: &mut Worker| {
        worker.evaluate(&root, "explorer",
        json!({"args":["--compile",json!({"selector":{"path":"queries.items"}}).to_string()]}), json!([]), None).unwrap()
    };
    let before = compile(&mut worker);
    assert!(
        before["sql"].as_str().unwrap().contains("\"items_a\""),
        "{before}"
    );
    fs::write(
        &path,
        source.replace("local Items = ItemsA", "local Items = ItemsB"),
    )
    .unwrap();
    let runtime = worker.runtime.as_ref().unwrap();
    runtime.did_save(&path);
    runtime.wait(|| false).unwrap();
    worker
        .evaluate(&root, "model", json!({}), json!([]), None)
        .unwrap();
    let after = compile(&mut worker);
    let sql = after["sql"].as_str().unwrap();
    assert!(
        sql.contains("\"items_b\"") && !sql.contains("\"items_a\""),
        "{after}"
    );
    assert!(
        before["configuration"]["signature"]["typeLabel"]
            .as_str()
            .is_some_and(|label| !label.is_empty()),
        "{before}"
    );
    assert_eq!(
        before["configuration"]["signature"]["typeLabel"],
        after["configuration"]["signature"]["typeLabel"]
    );
    drop(worker);
    fs::remove_dir_all(root).unwrap();
}
fn first_difference(a: &Value, b: &Value, path: &str) -> Option<String> {
    if a == b {
        return None;
    }
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys()) {
                let difference = first_difference(
                    a.get(key).unwrap_or(&Value::Null),
                    b.get(key).unwrap_or(&Value::Null),
                    &format!("{path}/{key}"),
                );
                if difference.is_some() {
                    return difference;
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Some(format!("{path}/length"));
            }
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                if let Some(path) = first_difference(a, b, &format!("{path}/{index}")) {
                    return Some(path);
                }
            }
        }
        _ => return Some(path.to_owned()),
    }
    Some(path.to_owned())
}
fn canonical_sdk_function(text: &str, root: Option<&str>) -> String {
    if !text.starts_with("**function:**") {
        return text.to_owned();
    }
    // SDK code moves during the migration. Compare its callable address by
    // exported name, while verifying that each live link still targets an
    // actual function start. Model declaration positions remain byte-exact.
    let links = regex::Regex::new(
        r"Declared at \[`([^`]+)`\]\(file://\$SDK_ROOT/(lua/typeql/[^#)]+)#L(\d+)\)",
    )
    .unwrap();
    let text = links.replace_all(text, |capture: &regex::Captures<'_>| {
        if let Some(root) = root {
            let source = fs::read_to_string(Path::new(root).join(&capture[2])).unwrap();
            let line = capture[3].parse::<u64>().unwrap();
            let bindings =
                serde_json::to_value(syntax::callable_bindings(&source).unwrap()).unwrap();
            assert!(
                bindings
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|binding| binding["first"] == line),
                "SDK function link is not a callable start: {capture:?}"
            );
        }
        format!(
            "Declared at [`{}`](file://$SDK_ROOT/{}#function:{})",
            &capture[1], &capture[2], &capture[1]
        )
    });
    // mlua names the embedded print wrapper after the Rust call to load().
    let embedded = regex::Regex::new(r"(file://\$SDK_ROOT/src/lua_worker\.rs):\d+#L1").unwrap();
    embedded
        .replace_all(&text, "$1#embedded-function")
        .into_owned()
}
fn canonical_snapshot(value: &mut Value, root: &str) {
    match value {
        Value::String(text) => {
            let hex = |value: &str| {
                value
                    .as_bytes()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            };
            let uri = crate::platform::file_uri(Path::new(root));
            *text = text
                .replace(root, "$SDK_ROOT")
                .replace(&hex(root), &hex("$SDK_ROOT"))
                .replace(&hex(&uri), &hex("file://$SDK_ROOT"));
            *text = canonical_sdk_function(text, Some(root));
        }
        Value::Array(items) => {
            for item in items {
                canonical_snapshot(item, root);
            }
        }
        Value::Object(fields) => {
            // Currentness is asserted before capture. Publication revisions
            // and the choice of reader are not editor semantics.
            if let Some(Value::Object(data)) = fields.get_mut("data") {
                data.remove("freshness");
                if data.is_empty() {
                    fields.remove("data");
                }
            }
            for value in fields.values_mut() {
                canonical_snapshot(value, root);
            }
        }
        _ => {}
    }
}
fn editor_semantics(mut snapshot: Value) -> Value {
    fn functions(value: &mut Value) {
        match value {
            Value::String(text) => *text = canonical_sdk_function(text, None),
            Value::Array(items) => items.iter_mut().for_each(functions),
            Value::Object(fields) => fields.values_mut().for_each(functions),
            _ => {}
        }
    }
    functions(&mut snapshot);
    for model in snapshot.as_object_mut().unwrap().values_mut() {
        model
            .as_object_mut()
            .unwrap()
            .retain(|key, _| key == "diagnostics" || key == "requests");
        for request in model["requests"].as_array_mut().unwrap() {
            if request.is_object() {
                *request = json!([
                    request["path"],
                    request["operation"],
                    request["position"]["line"],
                    request["position"]["character"],
                    request["response"]["result"]
                ]);
            }
        }
    }
    snapshot
}
struct Editor {
    stream: std::net::TcpStream,
    replies: mpsc::Receiver<Value>,
    server: Option<std::thread::JoinHandle<Result<i32, String>>>,
    reader: Option<std::thread::JoinHandle<()>>,
    next: u64,
}
impl Editor {
    fn start(root: &Path) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let root = root.to_owned();
        let server = std::thread::spawn(move || {
            crate::lsp::serve(
                root,
                &mut BufReader::new(server.try_clone().unwrap()),
                server,
            )
        });
        let mut input = BufReader::new(stream.try_clone().unwrap());
        let (send, replies) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            while let Ok(Some(value)) = crate::protocol::read_message(&mut input) {
                if send.send(value).is_err() {
                    break;
                }
            }
        });
        let mut editor = Self {
            stream,
            replies,
            server: Some(server),
            reader: Some(reader),
            next: 0,
        };
        editor.request(
            "initialize",
            json!({"capabilities":{"textDocument":{"diagnostic":{}}}}),
            Instant::now() + Duration::from_secs(30),
        );
        editor.notify("initialized", json!({}));
        editor
    }
    fn notify(&mut self, method: &str, params: Value) {
        crate::protocol::write_message(
            &mut self.stream,
            &json!({"jsonrpc":"2.0","method":method,"params":params}),
        )
        .unwrap();
    }
    fn request(&mut self, method: &str, params: Value, deadline: Instant) -> Value {
        if std::env::var_os("TYPEQL_EDITOR_TRACE").is_some() {
            eprintln!("editor-request: {method} {params}");
        }
        self.next += 1;
        let id = self.next;
        crate::protocol::write_message(
            &mut self.stream,
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )
        .unwrap();
        loop {
            let value = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!("LSP response deadline for {method} {params}: {error}")
                });
            if value["id"] == id {
                return value;
            }
            assert!(
                !(value["method"] == "window/logMessage" && value["params"]["type"] == 1)
                    && !(value["method"] == "textDocument/publishDiagnostics"
                        && value["params"]["diagnostics"]
                            .as_array()
                            .is_some_and(|rows| rows.iter().any(|row| row["severity"] == 1))),
                "LSP background failure: {value}"
            );
            if value["id"].is_number() || value["id"].is_string() {
                crate::protocol::write_message(
                    &mut self.stream,
                    &json!({"jsonrpc":"2.0","id":value["id"],"result":null}),
                )
                .unwrap();
            }
        }
    }
    fn current(&mut self, method: &str, params: Value) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let reply = self.request(method, params.clone(), deadline);
            let transient = matches!(reply["error"]["code"].as_i64(), Some(-32801 | -32802))
                || reply["error"]["data"]["retriggerRequest"] == true
                || matches!(
                    reply["result"]["data"]["freshness"]["state"].as_str(),
                    Some("preparing" | "stale")
                );
            assert!(
                Instant::now() < deadline,
                "LSP never became current: {reply}"
            );
            if transient {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            assert!(
                reply.get("error").is_none(),
                "LSP {method} {params}: {reply}"
            );
            return reply["result"].clone();
        }
    }
    fn finish(&mut self) {
        let reply = self.request(
            "shutdown",
            Value::Null,
            Instant::now() + Duration::from_secs(10),
        );
        assert!(reply.get("error").is_none(), "{reply}");
        self.notify("exit", Value::Null);
        assert_eq!(self.server.take().unwrap().join().unwrap().unwrap(), 0);
        self.stream.shutdown(std::net::Shutdown::Both).unwrap();
        self.reader.take().unwrap().join().unwrap();
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        let _ = crate::protocol::write_message(
            &mut self.stream,
            &json!({"jsonrpc":"2.0","method":"exit"}),
        );
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
fn capture(root: &Path, files: &[&str]) -> Value {
    let mut editor = Editor::start(root);
    let mut requests = Vec::new();
    let mut positions = Vec::new();
    let mut seen = BTreeMap::new();
    let mut diagnostics = BTreeMap::new();
    for &relative in files {
        if std::env::var("TYPEQL_EDITOR_FILE").is_ok_and(|selected| selected != relative) {
            continue;
        }
        let path = root.join(relative);
        let source = fs::read_to_string(&path).unwrap();
        let uri = file_uri(&path);
        editor.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"languageId":"lua","version":1,"text":source}}),
        );
        let diagnostic = editor.current(
            "textDocument/diagnostic",
            json!({"textDocument":{"uri":uri}}),
        )["items"]
            .clone();
        assert_eq!(
            diagnostic,
            json!([]),
            "Baseline example {relative} must have no diagnostics"
        );
        diagnostics.insert(relative.to_owned(), json!({"result":diagnostic}));
        for (line, text) in source.split('\n').enumerate() {
            let mut columns = vec![0];
            let mut utf16 = 0;
            for character in text.chars() {
                utf16 += character.len_utf16();
                columns.push(utf16);
            }
            for character in columns {
                let position = Position { line, character };
                let mut at =
                    json!({"path":relative,"position":position,"hover":null,"completion":null});
                for operation in ["hover", "completion"] {
                    let syntax = if operation == "hover" {
                        serde_json::to_value(syntax::hover(&source, position).unwrap()).unwrap()
                    } else {
                        serde_json::to_value(syntax::completion(&source, position).unwrap())
                            .unwrap()
                    };
                    if syntax.is_null() {
                        continue;
                    }
                    // Hover inside one identifier has identical syntax and
                    // usage context. Completion prefixes remain distinct.
                    let key =
                        serde_json::to_string(&json!([relative, operation, line, syntax])).unwrap();
                    let index = if let Some(&index) = seen.get(&key) {
                        index
                    } else {
                        let result = json!({"result":editor.current(&format!("textDocument/{operation}"),json!({"textDocument":{"uri":uri},"position":position}))});
                        assert!(!result["result"]["contents"]["value"].as_str().is_some_and(|text| text.starts_with("**TypeQL error**")),"Valid example {relative} has a semantic {operation} failure at {position:?}: {result}");
                        assert!(!matches!(result["result"]["data"]["freshness"]["state"].as_str(),Some("preparing"|"stale")),"Baseline {operation} is not current for {relative} at {position:?}: {result}");
                        let index = requests.len();
                        requests.push(json!({"path":relative,"operation":operation,"position":position,"syntax":syntax,"response":result}));
                        seen.insert(key, index);
                        index
                    };
                    at[operation] = json!(index);
                }
                positions.push(at);
            }
        }
        eprintln!(
            "editor-snapshot: {relative}, {} positions, {} distinct requests",
            positions.len(),
            requests.len()
        );
        editor.notify("textDocument/didClose", json!({"textDocument":{"uri":uri}}));
    }
    editor.finish();
    let errors = requests
        .iter()
        .filter(|request| request["response"]["error"].is_string())
        .count();
    json!({"positions":positions,"requests":requests,"diagnostics":diagnostics,"request_errors":errors})
}

#[test]
fn saved_example_and_open_document_share_no_private_declarations() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let root = std::env::temp_dir().join(format!(
        "typeql-example-contexts-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    copy_tree(&repository.join("lua/typeql"), &root.join("lua/typeql"));
    copy_tree(&repository.join("examples"), &root.join("examples"));
    fs::create_dir_all(root.join("app/target/release")).unwrap();
    let binary = format!("typeql-lsp{}", std::env::consts::EXE_SUFFIX);
    fs::copy(
        repository.join("app/target/release").join(&binary),
        root.join("app/target/release").join(&binary),
    )
    .unwrap();
    fs::write(
        root.join("typeql.json"),
        r#"{"entrypoint":"examples.project"}"#,
    )
    .unwrap();
    let mut worker = Worker::default();
    worker.configure_editor_policy();
    let model = worker
        .evaluate(&root, "model", json!({}), json!([]), None)
        .unwrap();
    assert_ne!(model["freshness"]["state"], "preparing", "{model}");
    for relative in [
        "examples/project.lua",
        "examples/dimensions/schema.lua",
        "examples/dimensions/storage.lua",
        "examples/dimensions/main.lua",
    ] {
        let path = root.join(relative);
        let source = fs::read_to_string(&path).unwrap();
        let uri = file_uri(&path);
        let documents = std::collections::HashMap::from([(
            uri.clone(),
            crate::requests::Document {
                probe_offsets: syntax::probe_offsets(&source).unwrap(),
                text: source,
                version: Some(1),
            },
        )]);
        let diagnostics = crate::requests::evaluate_diagnostic(
            &mut worker,
            &root,
            &documents,
            &json!({"textDocument":{"uri":uri}}),
        )
        .unwrap();
        assert_eq!(
            diagnostics,
            json!([]),
            "{relative}, fixture {}",
            root.display()
        );
        if relative == "examples/project.lua" || relative == "examples/dimensions/storage.lua" {
            let mut reader = Worker::default();
            reader.attach(worker.runtime.as_ref().unwrap().clone());
            reader.context_pool(worker.pool.unwrap());
            reader.snapshot_reads();
            reader.prepare(&root, None);
            let hover = crate::requests::evaluate_request(
                &mut reader,
                &root,
                &documents,
                "hover",
                &json!({"textDocument":{"uri":uri},"position":{"line":0,"character":6}}),
                None,
            )
            .unwrap();
            assert_eq!(
                hover,
                Value::Null,
                "a module table is not an unpublished declaration"
            );
            let positions: &[(usize, usize)] = if relative == "examples/project.lua" {
                &[(2, 16), (2, 27), (3, 4), (3, 17), (3, 26), (9, 43), (9, 65)]
            } else {
                &[(13, 24), (19, 1), (23, 12)]
            };
            let captured_modules = reader.wave.get("modules_executed").copied().unwrap_or(0);
            for &(line, character) in positions {
                let hover = crate::requests::evaluate_request(&mut reader, &root, &documents,
                    "hover", &json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}}), None).unwrap();
                assert!(
                    !hover.is_null(),
                    "constructor/type hover at {line}:{character}: {hover}"
                );
                assert!(
                    !hover["contents"]["value"]
                        .as_str()
                        .is_some_and(|text| text.starts_with("**TypeQL error**")),
                    "{line}:{character}: {hover}"
                );
                assert!(
                    !matches!(
                        hover["data"]["freshness"]["state"].as_str(),
                        Some("preparing" | "stale")
                    ),
                    "{hover}"
                );
                assert_eq!(
                    reader.wave.get("modules_executed").copied().unwrap_or(0),
                    captured_modules,
                    "unchanged private scopes replayed modules at {relative}:{line}:{character}"
                );
            }
            reader.pool = None;
        }
    }
    drop(worker);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn private_capture_survives_fresh_vms_and_rejects_unsaved_old_types() {
    let root = std::env::temp_dir().join(format!(
        "typeql-private-capture-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    example_workspace(&root);
    fs::write(
        root.join("project.lua"),
        "return function() local p=require('typeql').project();return {project=p} end",
    )
    .unwrap();
    fs::write(
        root.join("typeql.json"),
        r#"{"entrypoint":"project","library":"."}"#,
    )
    .unwrap();
    let source = "local tq=require('typeql')\nlocal p=tq.project()\nlocal D=p:dimension('Private',tq.Number)\nlocal value=p:metric(D,'value',tq.Number)\nreturn value\n";
    let path = root.join("consumer.lua");
    fs::write(&path, source).unwrap();
    let uri = file_uri(&path);
    let mut writer = Worker::default();
    writer.configure_editor_policy();
    writer
        .evaluate(&root, "model", json!({}), json!([]), None)
        .unwrap();
    let mut reader = Worker::default();
    reader.configure_editor_policy();
    reader.attach(writer.runtime.as_ref().unwrap().clone());
    reader.context_pool(writer.pool.unwrap());
    reader.snapshot_reads();
    reader.prepare(&root, None);
    for (version, dtype, modules) in [
        (1, "Number", 1),
        (1, "Number", 1),
        (2, "String", 2),
        (2, "String", 2),
    ] {
        // The saved file remains Number; only the open buffer changes.
        let text = source.replacen("'value',tq.Number", &format!("'value',tq.{dtype}"), 1);
        let documents = std::collections::HashMap::from([(
            uri.clone(),
            crate::requests::Document {
                probe_offsets: syntax::probe_offsets(&text).unwrap(),
                text,
                version: Some(version),
            },
        )]);
        let hover = crate::requests::evaluate_request(
            &mut reader,
            &root,
            &documents,
            "hover",
            &json!({"textDocument":{"uri":uri},"position":{"line":4,"character":8}}),
            None,
        )
        .unwrap();
        assert!(
            !matches!(
                hover["data"]["freshness"]["state"].as_str(),
                Some("preparing" | "stale")
            ),
            "{hover}"
        );
        let title = hover["contents"]["value"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .unwrap();
        assert!(title.contains(&format!("`{dtype}`")), "{hover}");
        assert_eq!(
            reader.wave.get("modules_executed").copied().unwrap_or(0),
            modules,
            "{hover}"
        );
    }
    reader.pool = None;
    drop(reader);
    drop(writer);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "full-position release editor gate; optional TYPEQL_EDITOR_SNAPSHOT and TYPEQL_EDITOR_BASELINE"]
fn public_examples_editor_snapshot_equivalence() {
    let output = std::env::var_os("TYPEQL_EDITOR_SNAPSHOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!(
                "typeql-editor-snapshot-{}-{}.json",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
        });
    assert!(output.is_absolute());
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    assert!(
        !output.starts_with(repository),
        "Snapshot artifacts belong outside the public SDK"
    );
    let artifacts = output.parent().unwrap();
    let base = artifacts.join(format!(
        "workspace-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    // Each workspace has one entrypoint. Independent example projects must
    // not be evaluated as buffers belonging to examples.project's model.
    // Keep these names in sync with EDITOR_MODELS in tools/typeql-dev/src/gate.rs.
    let models: &[(&str, &str, Option<&str>, &[&str])] = &[
        (
            "project",
            "examples.project",
            None,
            &["examples/project.lua"],
        ),
        (
            "dimensions",
            "project",
            Some(DIMENSIONS_MODEL),
            &[
                "examples/dimensions/schema.lua",
                "examples/dimensions/storage.lua",
                "examples/dimensions/main.lua",
            ],
        ),
        (
            "builtins",
            "project",
            Some("return function() return require('examples.dimensions.builtins') end\n"),
            &["examples/dimensions/builtins.lua"],
        ),
        (
            "reverse",
            "project",
            Some("return function() return require('examples.reverse_sources') end\n"),
            &["examples/reverse_sources.lua"],
        ),
    ];
    let mut snapshot = serde_json::Map::new();
    for &(name, entrypoint, wrapper, files) in models {
        if std::env::var("TYPEQL_EDITOR_MODEL").is_ok_and(|selected| selected != name)
            || std::env::var("TYPEQL_EDITOR_FILE")
                .is_ok_and(|selected| !files.contains(&selected.as_str()))
        {
            continue;
        }
        let root = base.join(name);
        example_workspace(&root);
        if let Some(wrapper) = wrapper {
            fs::write(root.join("project.lua"), wrapper).unwrap();
        }
        fs::write(
            root.join("typeql.json"),
            serde_json::to_vec(&json!({"entrypoint":entrypoint,"library":"."})).unwrap(),
        )
        .unwrap();
        let mut model = capture(&root, files);
        canonical_snapshot(&mut model, &crate::platform::normalized(&root));
        snapshot.insert(name.into(), model);
    }
    assert!(!snapshot.is_empty(), "No selected example model");
    let snapshot = Value::Object(snapshot);
    fs::write(&output, serde_json::to_vec(&snapshot).unwrap()).unwrap();
    eprintln!("editor snapshot written to {}", output.display());
    let baseline = std::env::var_os("TYPEQL_EDITOR_BASELINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| repository.join("spec/golden/editor"));
    let baseline = if baseline.is_dir() {
        Value::Object(
            models
                .iter()
                .map(|(name, _, _, _)| {
                    let value = serde_json::from_slice(
                        &fs::read(baseline.join(format!("{name}.json"))).unwrap(),
                    )
                    .unwrap();
                    ((*name).to_owned(), value)
                })
                .collect(),
        )
    } else {
        serde_json::from_slice(&fs::read(baseline).unwrap()).unwrap()
    };
    // TYPEQL_EDITOR_MODEL/FILE select a subset (the gate compares models in
    // parallel); compare only the captured models against their baselines.
    let baseline = match baseline {
        Value::Object(models) => Value::Object(
            models
                .into_iter()
                .filter(|(name, _)| snapshot.get(name).is_some())
                .collect(),
        ),
        other => other,
    };
    let baseline = editor_semantics(baseline);
    let actual = editor_semantics(snapshot);
    assert!(
        baseline == actual,
        "Editor snapshot differs at {}",
        first_difference(&baseline, &actual, "").unwrap()
    );
}

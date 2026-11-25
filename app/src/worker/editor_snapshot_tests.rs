//! Full-position compatibility capture against the fixed public-example golden.
//! Generated artifacts stay outside the SDK; tests never update the golden.
use super::*;
use crate::syntax::{self, Position};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
const DIMENSIONS_MODEL: &str = "return require('examples.dimensions.main')\n";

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
    fs::copy(repository.join("sdk.json"), root.join("sdk.json")).unwrap();
    copy_tree(&repository.join("examples"), &root.join("examples"));
    fs::create_dir_all(root.join("app/target/release")).unwrap();
    let binary = format!("typeql-lsp{}", std::env::consts::EXE_SUFFIX);
    fs::copy(
        std::env::var_os("TYPEQL_TEST_LSP_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| repository.join("app/target/release").join(&binary)),
        root.join("app/target/release").join(&binary),
    )
    .unwrap();
    fs::write(
        root.join("typeql.json"),
        r#"{"entrypoint":"examples.project","library":"."}"#,
    )
    .unwrap();
}

struct SnapshotWorkspaces {
    root: PathBuf,
    logs: PathBuf,
}

impl SnapshotWorkspaces {
    fn cleanup(&self) -> Result<(), Box<dyn std::error::Error>> {
        for model in fs::read_dir(&self.root)? {
            let model = model?;
            let root = model.path();
            let state = root.join(".typeql");
            if state.join("workspace-owner-start.lock").try_exists()? {
                let workspace = crate::workspace::Workspace::load(&root)?;
                crate::workspace_owner::stop(&workspace)?;
            }
            let logs = self.logs.join(model.file_name());
            for name in ["logs", "workspace-owner.log"] {
                let source = state.join(name);
                if source.try_exists()? {
                    fs::create_dir_all(&logs)?;
                    fs::rename(source, logs.join(name))?;
                }
            }
        }
        fs::remove_dir_all(&self.root)?;
        if self.logs.is_dir() {
            eprintln!("editor snapshot logs retained at {}", self.logs.display());
        }
        Ok(())
    }
}

impl Drop for SnapshotWorkspaces {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            let message = format!(
                "editor snapshot workspace cleanup failed at {}: {error}",
                self.root.display()
            );
            if std::thread::panicking() {
                eprintln!("{message}");
            } else {
                panic!("{message}");
            }
        }
    }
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
            let line = capture[3].parse::<usize>().unwrap();
            assert!(
                syntax::tests::function_starts_on_line(&source, line).unwrap(),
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
            for value in fields.values_mut() {
                canonical_snapshot(value, root);
            }
        }
        _ => {}
    }
}
fn write_snapshot(path: &Path, snapshot: &mut Value) {
    snapshot.sort_all_objects();
    let mut bytes = serde_json::to_vec_pretty(snapshot).unwrap();
    bytes.push(b'\n');
    fs::write(path, bytes).unwrap();
}

fn editor_semantics(model: &mut Value) {
    fn functions(value: &mut Value) {
        match value {
            Value::String(text) => *text = canonical_sdk_function(text, None),
            Value::Array(items) => items.iter_mut().for_each(functions),
            Value::Object(fields) => fields.values_mut().for_each(functions),
            _ => {}
        }
    }
    functions(model);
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
        let reply = self.request(method, params.clone(), deadline);
        assert!(
            reply.get("error").is_none(),
            "LSP {method} {params}: {reply}"
        );
        reply["result"].clone()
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
    crate::workspace_owner::stop(&crate::workspace::Workspace::load(root).unwrap()).unwrap();
    let errors = requests
        .iter()
        .filter(|request| request["response"]["error"].is_string())
        .count();
    json!({"positions":positions,"requests":requests,"diagnostics":diagnostics,"request_errors":errors})
}

/// The canonical response of `operation` at the `offset`-th character after
/// `needle` on the first line of `path` containing `line`.
fn response_at(
    model: &Value,
    root: &Path,
    path: &str,
    operation: &str,
    (line, needle, offset): (&str, &str, usize),
) -> Value {
    let source = fs::read_to_string(root.join(path)).unwrap();
    let (number, text) = source
        .split('\n')
        .enumerate()
        .find(|(_, text)| text.contains(line))
        .unwrap_or_else(|| panic!("{path} has no line with {line:?}"));
    let character = text.find(line).unwrap() + line.find(needle).unwrap() + offset;
    let at = model["positions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|at| {
            at["path"] == path
                && at["position"]["line"] == number
                && at["position"]["character"] == character
        })
        .unwrap_or_else(|| panic!("{path}:{number}:{character} was not captured"));
    match at[operation].as_u64() {
        Some(index) => model["requests"][index as usize]["response"]["result"].clone(),
        None => Value::Null,
    }
}
/// Tables: `t.name` reads the metric of the stored set, `t.` and `ns.` complete
/// and `t:with_inverse` is described (semantics §5.3). Exact responses, also
/// where the minimums above count only nonempty ones.
fn assert_table_positions(name: &str, model: &Value, root: &Path) {
    let places: &[(&str, &str, (&str, &str, usize))] = match name {
        "reverse" => &[
            ("hover", "old.amount", ("old.UNITS=old.amount", "amount", 0)),
            (
                "hover",
                "current.id.native_id",
                ("current.EVENT_UUID=current.id.native_id", "native_id", 0),
            ),
            ("hover", "local old", ("local old=", "old", 0)),
            ("completion", "old.", ("old.UNITS=old.amount", "amount", 0)),
            ("completion", "dwh.", ("Event:from{dwh.OLD", "OLD", 0)),
            ("hover", "dwh.OLD", ("Event:from{dwh.OLD", "OLD", 0)),
        ],
        "dimensions" => &[
            (
                "hover",
                "bots:with_inverse",
                ("bots:with_inverse", "with_inverse", 0),
            ),
            (
                "completion",
                "bots:",
                ("bots:with_inverse", "with_inverse", 0),
            ),
        ],
        _ => return,
    };
    let (path, expected) = match name {
        "reverse" => ("examples/reverse_sources.lua", REVERSE_TABLES),
        _ => ("examples/dimensions/storage.lua", DIMENSIONS_TABLES),
    };
    let actual = places
        .iter()
        .map(|(operation, label, place)| {
            let result = response_at(model, root, path, operation, *place);
            let shown = if *operation == "hover" {
                result["contents"]["value"].clone()
            } else {
                json!(result["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["label"].clone())
                    .collect::<Vec<_>>())
            };
            json!([operation, label, shown])
        })
        .collect::<Vec<_>>();
    let expected: Value = serde_json::from_str(expected).unwrap();
    assert!(
        Value::Array(actual.clone()) == expected,
        "{name}: table positions differ; actual:\n{}",
        serde_json::to_string_pretty(&actual).unwrap()
    );
}
const REVERSE_TABLES: &str = r#"[
 [
  "hover",
  "old.amount",
  "**metric:** [`Number`](file://$SDK_ROOT/lua/typeql/dimensions/builtins.lua#L5)\n\n**Domain:** [`Event`](file://$SDK_ROOT/examples/reverse_sources.lua#L8) → [`Number`](file://$SDK_ROOT/lua/typeql/dimensions/builtins.lua#L5)\n\nDeclared at [`old.amount`](file://$SDK_ROOT/examples/reverse_sources.lua#L14)\n\n**Binding:** [`reverse_sources.amount`](file://$SDK_ROOT/examples/reverse_sources.lua#L14)\n\n**Imported in:** [`$SDK_ROOT/examples/reverse_sources.lua`](file://$SDK_ROOT/examples/reverse_sources.lua#L1)\n\n**Functions**\n`abs()`, `ceil()`, `floor()`, `round()`, `to_datetime()`, `to_string()`\n\n**Common functions**\n`*()`, `+()`, `-()`, `/()`, `as_type()`, `asof()`, `at()`, `avg()`, `coalesce()`, `count()`, `defined()`, `eq()`, `gt()`, `gte()`, `image()`, `is()`, `is_not()`, `lag()`, `literal()`, `lt()`, `lte()`, `max()`, `min()`, `ne()`, `parameter()`, `row_number()`, `sum()`, `top()`, `unary -()`, `uniq()`, `with_namespace()`"
 ],
 [
  "hover",
  "current.id.native_id",
  "**metric:** [`String`](file://$SDK_ROOT/lua/typeql/dimensions/builtins.lua#L4)\n\n**Domain:** [`Event`](file://$SDK_ROOT/examples/reverse_sources.lua#L8) → [`String`](file://$SDK_ROOT/lua/typeql/dimensions/builtins.lua#L4)\n\n**Functions**\n`contains()`, `lower()`, `regexp_like()`, `split_part()`, `strip()`, `substring()`, `to_boolean()`, `to_date()`, `to_datetime()`, `to_number()`, `to_time()`, `upper()`\n\n**Common functions**\n`..()`, `as_type()`, `asof()`, `at()`, `coalesce()`, `count()`, `defined()`, `eq()`, `gt()`, `gte()`, `image()`, `is()`, `is_not()`, `lag()`, `literal()`, `lt()`, `lte()`, `max()`, `min()`, `ne()`, `parameter()`, `row_number()`, `top()`, `uniq()`, `with_namespace()`"
 ],
 [
  "hover",
  "local old",
  "**table:** `DEFAULT.OldEvents`\n\n**Rows:** [`Event`](file://$SDK_ROOT/examples/reverse_sources.lua#L8)\n\n`t.name` reads the metric `name` of the rows.\n\n**Metrics**\n- [`amount`](file://$SDK_ROOT/examples/reverse_sources.lua#L14): `Number` — full · reverse_sources.amount\n- [`comment`](file://$SDK_ROOT/examples/reverse_sources.lua#L15): `Null | String` — full · reverse_sources.comment\n- [`enabled`](file://$SDK_ROOT/examples/reverse_sources.lua#L16): `Bool | Null` — full · reverse_sources.enabled\n- [`id`](file://$SDK_ROOT/examples/reverse_sources.lua#L12): `{ native_id: String, source: \"current\" | \"old\" }` — full · reverse_sources.id\n- [`native_id`](file://$SDK_ROOT/examples/reverse_sources.lua#L18): `String` — full · reverse_sources.native_id\n- [`source`](file://$SDK_ROOT/examples/reverse_sources.lua#L17): `\"current\" | \"old\"` — full · reverse_sources.source\n- [`time`](file://$SDK_ROOT/examples/reverse_sources.lua#L13): `Time` — full · reverse_sources.time\n\n**Functions**\n`with_inverse()`"
 ],
 [
  "completion",
  "old.",
  [
   "amount",
   "comment",
   "enabled",
   "id",
   "native_id",
   "source",
   "time"
  ]
 ],
 [
  "completion",
  "dwh.",
  [
   "CURRENT",
   "OLD"
  ]
 ],
 [
  "hover",
  "dwh.OLD",
  "**table:** `DEFAULT.OldEvents`\n\n**Rows:** [`Event`](file://$SDK_ROOT/examples/reverse_sources.lua#L8)\n\n**Binding:** [`reverse_sources.dwh.OLD`](file://$SDK_ROOT/examples/reverse_sources.lua#L28)\n\n**Columns**\n`LEGACY_ID`, `RECORDED_AT`, `UNITS`, `NOTE`, `ENABLED`\n\n`t.name` reads the metric `name` of the rows.\n\n**Metrics**\n- [`amount`](file://$SDK_ROOT/examples/reverse_sources.lua#L14): `Number` — full · reverse_sources.amount\n- [`comment`](file://$SDK_ROOT/examples/reverse_sources.lua#L15): `Null | String` — full · reverse_sources.comment\n- [`enabled`](file://$SDK_ROOT/examples/reverse_sources.lua#L16): `Bool | Null` — full · reverse_sources.enabled\n- [`id`](file://$SDK_ROOT/examples/reverse_sources.lua#L12): `{ native_id: String, source: \"current\" | \"old\" }` — full · reverse_sources.id\n- [`native_id`](file://$SDK_ROOT/examples/reverse_sources.lua#L18): `String` — full · reverse_sources.native_id\n- [`source`](file://$SDK_ROOT/examples/reverse_sources.lua#L17): `\"current\" | \"old\"` — full · reverse_sources.source\n- [`time`](file://$SDK_ROOT/examples/reverse_sources.lua#L13): `Time` — full · reverse_sources.time\n\n**Functions**\n`with_inverse()`"
 ]
]"#;
const DIMENSIONS_TABLES: &str = r#"[
 [
  "hover",
  "bots:with_inverse",
  "**method:** `with_inverse(...)`\n\n**Capability:** `typeql.tables`\n\n**Result:** `table`\n\n**Arguments:** 1"
 ],
 [
  "completion",
  "bots:",
  [
   "with_inverse"
  ]
 ]
]"#;

#[test]
#[ignore = "full-position release editor gate"]
fn public_examples_editor_snapshot_equivalence() {
    let output = std::env::var_os("TYPEQL_EDITOR_SNAPSHOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!(
                "typeql-editor-snapshot-{}-{}",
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
    let fixture_id = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = output.join(format!("workspace-{fixture_id}"));
    fs::create_dir_all(&output).unwrap();
    fs::create_dir(&root).unwrap();
    let workspaces = SnapshotWorkspaces {
        root,
        logs: output.join(format!("typeql-editor-logs-{fixture_id}")),
    };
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
            "schema",
            "project",
            Some("local tq=require('typeql');require('examples.dimensions.schema');tq.use('core');return tq.namespace('core').User\n"),
            &["examples/dimensions/schema.lua"],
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
            Some("return require('examples.dimensions.builtins')\n"),
            &["examples/dimensions/builtin_schema.lua","examples/dimensions/builtins.lua"],
        ),
        (
            "reverse",
            "project",
            Some("return require('examples.reverse_sources')\n"),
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
        let root = workspaces.root.join(name);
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
        if std::env::var_os("TYPEQL_EDITOR_FILE").is_none() {
            let minimum = match name {
                "builtins" => Some((258, 54)),
                "dimensions" => Some((244, 69)),
                "reverse" => Some((105, 29)),
                _ => None,
            };
            if let Some((hover, completion)) = minimum {
                let requests = model["requests"].as_array().unwrap();
                let actual_hover = requests
                    .iter()
                    .filter(|r| {
                        r["operation"] == "hover"
                            && r["response"]["result"]["contents"]["value"]
                                .as_str()
                                .is_some_and(|v| !v.trim().is_empty())
                    })
                    .count();
                let actual_completion = requests
                    .iter()
                    .filter(|r| {
                        r["operation"] == "completion"
                            && r["response"]["result"]["items"]
                                .as_array()
                                .is_some_and(|v| !v.is_empty())
                    })
                    .count();
                eprintln!("editor-snapshot: {name} nonempty hover/completion {actual_hover}/{actual_completion}");
                assert!(actual_hover>=hover && actual_completion>=completion,"{name}: nonempty hover/completion {actual_hover}/{actual_completion}, baseline minimum {hover}/{completion}");
            }
        }
        canonical_snapshot(&mut model, &crate::platform::normalized(&root));
        if std::env::var_os("TYPEQL_EDITOR_FILE").is_none() {
            assert_table_positions(name, &model, &root);
        }
        editor_semantics(&mut model);
        write_snapshot(&output.join(format!("{name}.json")), &mut model);
        snapshot.insert(name.into(), model);
    }
    assert!(!snapshot.is_empty(), "No selected example model");
    let actual = Value::Object(snapshot);
    eprintln!("editor goldens written to {}", output.display());
    let baseline = std::env::var_os("TYPEQL_EDITOR_BASELINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| repository.join("spec/golden/editor"));
    let baseline = if baseline.is_dir() {
        Value::Object(
            models
                .iter()
                .filter(|(name, _, _, _)| actual.get(*name).is_some())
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
    let mut baseline = match baseline {
        Value::Object(models) => Value::Object(
            models
                .into_iter()
                .filter(|(name, _)| actual.get(name).is_some())
                .collect(),
        ),
        other => other,
    };
    baseline
        .as_object_mut()
        .unwrap()
        .values_mut()
        .for_each(editor_semantics);
    assert!(
        baseline == actual,
        "Editor snapshot differs at {}",
        first_difference(&baseline, &actual, "").unwrap()
    );
}

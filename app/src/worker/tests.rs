use super::*;
use crate::protocol::Explorer;
use crate::{
    saved::EditorOperation,
    syntax::{self, Position},
};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use typeql_core::read_model::{InspectTarget, Inspection};

#[path = "access_tests.rs"]
mod access_tests;
#[path = "../../tests/support/executions.rs"]
mod executions;

mod formula_views;
mod sdk_resources;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
#[derive(Clone)]
struct EditorFixture {
    path: PathBuf,
    source: String,
    position: Position,
}

impl EditorFixture {
    fn evaluate(
        self,
        worker: &mut Worker,
        root: &Path,
        operation: EditorOperation,
        explorer: Option<&Explorer>,
    ) -> Result<Value, String> {
        let Some(hover) = syntax::hover(&self.source, self.position)? else {
            return Ok(operation.empty());
        };
        let request =
            EditorRead::hover_or_definition(operation, &hover, &self.path, &self.source, explorer);
        worker
            .evaluate_saved(root, SavedRequest::Editor(request))?
            .wire()
    }
}

fn diagnostic(worker: &mut Worker, root: &Path, path: &Path) -> Value {
    worker
        .evaluate_saved(
            root,
            SavedRequest::Diagnostic {
                path: crate::platform::normalized(path),
            },
        )
        .unwrap()
        .wire()
        .unwrap()
}

fn cell_result(host: &Host, cell: &str) -> Value {
    let Inspection::Cell(Some(cell)) = host
        .published()
        .unwrap()
        .inspect(InspectTarget::Cell { cell: cell.into() })
        .unwrap()
    else {
        panic!("missing Cell {cell}");
    };
    serde_json::to_value(cell.result).unwrap()
}

struct Fixture {
    root: PathBuf,
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

impl Fixture {
    fn worker(&self) -> Worker {
        let workspace = Workspace::load(&self.root).unwrap();
        let mut worker = Worker::default();
        worker.attach(ModelBuilder::owned(workspace).unwrap());
        worker
    }

    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "typeql-worker-test-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        copy_tree(&repository.join("lua/typeql"), &root.join("lua/typeql"));
        fs::copy(repository.join("sdk.json"), root.join("sdk.json")).unwrap();
        // Use the matching debug helper prepared for app tests.
        // Copy it only into this fixture's isolated SDK.
        fs::create_dir_all(root.join("app/target/debug")).unwrap();
        fs::copy(
            repository.join(format!(
                "app/target/debug/typeql-lsp{}",
                std::env::consts::EXE_SUFFIX
            )),
            root.join(format!(
                "app/target/debug/typeql-lsp{}",
                std::env::consts::EXE_SUFFIX
            )),
        )
        .unwrap();
        fs::create_dir_all(root.join("lua/sample")).unwrap();
        fs::write(root.join("typeql.json"), r#"{}"#).unwrap();
        fs::write(
            root.join("external.lua"),
            "tq.namespace('fixture_types').name=function() return 'String' end",
        )
        .unwrap();
        fs::write(
            root.join("lua/sample/project.lua"),
            r#"

local field_type = tq.use("fixture_types").name()

print("builder diagnostic")
local ns=tq.namespace('fixture')
ns.Model=tq.dimension{key=tq.Integer}
tq.use(ns)
ns.Model:with_namespace(ns):declare('field',tq[field_type])
local field=ns.Model.field
return true
"#,
        )
        .unwrap();
        Self { root }
    }

    fn builds(&self) -> usize {
        executions::module_executions(&self.root, "lua.sample.project")
    }

    fn hover(&self, worker: &mut Worker, source: &str, saved_inputs: Value) -> Value {
        for file in saved_inputs.as_array().into_iter().flatten() {
            if let (Some(uri), Some(source)) = (file["uri"].as_str(), file["source"].as_str()) {
                let path = crate::platform::uri_path(uri).unwrap();
                fs::write(&path, source).unwrap();
                if let Some(runtime) = &worker.runtime {
                    runtime.did_save(&path).unwrap();
                }
            }
        }
        // An unchanged consumer is not saved again: saving registers a new
        // input revision even though no query reads it.
        let path = self.root.join(".typeql/consumer.lua");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if fs::read_to_string(&path).ok().as_deref() != Some(source) {
            fs::write(&path, source).unwrap();
            if let Some(runtime) = &worker.runtime {
                runtime.did_save(&path).unwrap();
            }
        }
        self.model_hover()
            .evaluate(worker, &self.root, EditorOperation::Hover, None)
            .unwrap()
    }
    fn hover_at(&self, worker: &mut Worker, file: &str, needle: &str) -> Value {
        self.request_at(file, needle)
            .evaluate(worker, &self.root, EditorOperation::Hover, None)
            .unwrap()
    }

    /// The consumer in the service directory is outside the saved model. Hover the dimension `model` returned by the saved builder;
    /// its metric list shows the current `field` type.
    fn model_hover(&self) -> EditorFixture {
        let file = if self.root.join("lua/sample/project.lua").is_file() {
            "lua/sample/project.lua"
        } else {
            "sample/project.lua"
        };
        self.request_at(file, "Model=tq.dimension")
    }
    /// A request at the second character of `needle` in a saved model file.
    fn request_at(&self, file: &str, needle: &str) -> EditorFixture {
        let path = self.root.join(file);
        let source = fs::read_to_string(&path).unwrap();
        let offset = source.find(needle).unwrap() + 1;
        let prefix = &source[..offset];
        let position = Position {
            line: prefix.matches('\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        EditorFixture {
            path,
            source,
            position,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("worker fixture retained at {}", self.root.display());
            return;
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn saved_name_documentation_refreshes_without_executing_modules() {
    saved_name_documentation(false);
}

#[test]
fn saved_name_documentation_keeps_explorer_links_after_metadata_edits() {
    saved_name_documentation(true);
}

fn saved_name_documentation(editor_links: bool) {
    let fixture = Fixture::new();
    fs::remove_file(fixture.root.join("external.lua")).unwrap();
    let file = "lua/sample/project.lua";
    let path = fixture.root.join(file);
    let source = "\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension{key=tq.Integer}\nlocal Row=ns.Model:with_namespace(ns);Row:declare('raw',tq.String);local metric=Row.raw\n--- First export\nRow.first=metric\n--- Second export\nRow.second=metric\n--- Source fallback\nRow:declare('explicit',tq.Bool,{doc='Explicit parameter'})\nRow:declare('base',tq.Number)\ntq.use(ns)\nlocal calculated=ns.Model.base+1\n--- Calculated export\nRow.calculated=calculated\n--- Calculation alias\nRow.calculated_alias=calculated\n--- Multiline export\nRow:declare('multiline',\n tq.Number\n)\nfor i=1,2 do Row:declare(\"dynamic_\"..i,tq.String,{doc=\"Dynamic \"..i}) end\nRow.applied=ns.Model.first\nlocal explicit_doc=ns.Model.explicit\nreturn true\n";
    fs::write(&path, source).unwrap();
    let mut worker = fixture.worker();
    let explorer = Explorer {
        url: "http://localhost:4311".into(),
        directory: String::new(),
        access_token: None,
    };
    let first = fixture
        .request_at(file, "first\n")
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Hover,
            Some(&explorer),
        )
        .unwrap();
    assert!(
        first["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("First export"),
        "{first}"
    );
    let hex = first["contents"]["value"]
        .as_str()
        .unwrap()
        .split("/c/")
        .nth(1)
        .unwrap()
        .split('?')
        .next()
        .unwrap();
    let bytes = hex
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect::<Vec<_>>();
    let address: Value = serde_json::from_slice(&bytes).unwrap();
    let open = json!({"args":["--explorer",json!({"method":"open","selector":{"saved":address}}).to_string()]});
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let lookup = |name: &str| {
        host.published()
            .unwrap()
            .names()
            .unwrap()
            .into_iter()
            .find(|(namespace, key, _)| {
                namespace == &typeql_core::read_model::InventoryScope::Namespace("fixture".into())
                    && key.split('\0').next() == Some(name)
            })
            .unwrap()
            .2
    };
    let original = lookup("first");
    let cells = host.published().unwrap().cells().unwrap();
    let result = cell_result(&host, &original.cell.to_string());
    assert_eq!(original.cell.to_string(), lookup("second").cell.to_string());
    assert_eq!(
        lookup("calculated").cell.to_string(),
        lookup("calculated_alias").cell.to_string()
    );
    assert_eq!(
        lookup("calculated").metadata.doc(),
        Some("Calculated export")
    );
    assert_eq!(
        lookup("calculated_alias").metadata.doc(),
        Some("Calculation alias")
    );
    assert_eq!(
        lookup("explicit").metadata.doc(),
        Some("Explicit parameter")
    );
    assert_eq!(lookup("multiline").metadata.doc(), Some("Multiline export"));
    for i in 1..=2 {
        assert_eq!(
            lookup(&format!("dynamic_{i}")).metadata.doc(),
            Some(format!("Dynamic {i}").as_str())
        );
    }
    for (saved, expected) in [
        (
            source.replace("--- First export", "--- Изменено 🐾\n--- Second line"),
            json!("Изменено 🐾\nSecond line"),
        ),
        (source.replace("--- First export\n", ""), Value::Null),
        (
            source.replace("--- First export", "--- Added again"),
            json!("Added again"),
        ),
        (
            format!(
                "-- moved line\n\n{}",
                source.replace("--- First export", "--- 0")
            ),
            json!("0"),
        ),
        (source.replace("--- First export", "--- 1"), json!("1")),
        (
            source.replace("--- First export", "--- Detached\n"),
            Value::Null,
        ),
        (
            source.replace("--- Source fallback", "--- Changed ignored fallback"),
            json!("First export"),
        ),
        (
            source.replace("--- Source fallback\n", ""),
            json!("First export"),
        ),
    ] {
        fs::write(&path, &saved).unwrap();
        publish_saved_change(&worker, &path).unwrap();
        let report = rebuild_report(&worker);
        let hover = fixture.hover_at(&mut worker, file, "first\n");
        assert_eq!(report["modules_executed"], 0, "{report}");
        assert_eq!(report["new_cells"], 0, "{report}");
        assert_eq!(report["factory_calls"], 0, "{report}");
        assert_eq!(report["constructor_calls"], 0, "{report}");
        assert_eq!(lookup("first").metadata.doc(), expected.as_str(), "{saved}");
        assert_eq!(lookup("second").metadata.doc(), Some("Second export"));
        assert_eq!(
            lookup("explicit").metadata.doc(),
            Some("Explicit parameter")
        );
        assert_eq!(lookup("multiline").metadata.doc(), Some("Multiline export"));
        for i in 1..=2 {
            assert_eq!(
                lookup(&format!("dynamic_{i}")).metadata.doc(),
                Some(format!("Dynamic {i}").as_str())
            );
        }
        let before_reads = host.stats().unwrap()["calls"].clone();
        if editor_links {
            let opened =
                crate::requests::evaluate_explorer(&mut worker, &fixture.root, &open).unwrap();
            assert_eq!(opened["document"]["description"], expected);
            assert_eq!(
                opened["document"]["definition"]["line"],
                saved[..saved.find("Row.first=metric").unwrap()]
                    .matches('\n')
                    .count()
                    + 1
            );
        }
        let offset = saved.find("ns.Model.first").unwrap() + "ns.Model.".len();
        let prefix = &saved[..offset];
        let position = Position {
            line: prefix.matches('\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let completion = EditorRead::completion(
            syntax::completion(&saved, position).unwrap().unwrap(),
            &path,
            &saved,
            None,
        );
        let completion = worker
            .evaluate_saved(&fixture.root, SavedRequest::Editor(completion))
            .unwrap()
            .wire()
            .unwrap();
        let item = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "first")
            .unwrap();
        if let Some(doc) = expected.as_str() {
            assert!(
                item["documentation"]["value"]
                    .as_str()
                    .unwrap()
                    .contains(doc),
                "{completion}"
            );
        }
        assert_eq!(
            before_reads,
            host.stats().unwrap()["calls"],
            "saved readers executed Lua operations"
        );
        if let Some(doc) = expected.as_str() {
            assert!(
                hover["contents"]["value"].as_str().unwrap().contains(doc),
                "{hover}"
            );
        }
        assert_eq!(cells, host.published().unwrap().cells().unwrap());
        assert_eq!(result, cell_result(&host, &original.cell.to_string()));
    }
    let explicit_cell = lookup("explicit").cell.to_string();
    let explicit_result = cell_result(&host, &explicit_cell);
    let edited = source.replace("Explicit parameter", "Changed explicit parameter");
    fs::write(&path, &edited).unwrap();
    publish_saved_change(&worker, &path).unwrap();
    fixture.hover_at(&mut worker, file, "explicit\nreturn");
    assert_eq!(
        lookup("explicit").metadata.doc(),
        Some("Changed explicit parameter")
    );
    assert_eq!(lookup("explicit").cell.to_string(), explicit_cell);
    assert_eq!(cell_result(&host, &explicit_cell), explicit_result);
    let mut unsaved = fixture.request_at(file, "explicit\nreturn");
    unsaved.source = edited.replace("Changed explicit parameter", "Unsaved explicit parameter");
    let before_reads = host.stats().unwrap()["calls"].clone();
    // The client sends a position. The editor reads and validates the saved
    // source, even if a different literal is visible in the client.
    let hover = crate::requests::evaluate_request(
        &mut worker,
        &fixture.root,
        EditorOperation::Hover,
        &file_uri(&path),
        unsaved.position,
        Some(&crate::web::settings::hash(edited.as_bytes())),
        editor_links.then_some(&explorer),
    )
    .unwrap();
    let contents = hover["contents"]["value"].as_str().unwrap();
    assert!(contents.contains("Changed explicit parameter"), "{hover}");
    assert!(!contents.contains("Unsaved explicit parameter"), "{hover}");
    assert_eq!(contents.contains("/c/"), editor_links, "{hover}");
    // A prebuilt request with different semantic tokens cannot be matched
    // with an execution of the saved source, even at the same position.
    let stale = unsaved
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap();
    assert!(stale.is_null(), "{stale}");
    assert_eq!(before_reads, host.stats().unwrap()["calls"]);
    assert_eq!(
        lookup("explicit").metadata.doc(),
        Some("Changed explicit parameter")
    );
}

#[test]
fn saved_explorer_link_uses_selected_name_and_reads_without_lua_or_bindings() {
    let fixture = Fixture::new();
    let file = "lua/sample/project.lua";
    let source="\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension{key=tq.Integer}\nns.Model:with_namespace(ns):declare('raw',tq.String)\nlocal metric=ns.Model:with_namespace(ns).raw\n--- First export\nns.Model:with_namespace(ns).first=metric\n--- Second export\nns.Model:with_namespace(ns).second=metric\ntq.use(ns)\nns.applied=ns.Model.first\nreturn true\n";
    fs::write(fixture.root.join(file), source).unwrap();
    let explorer = Explorer {
        url: "http://localhost:4311".into(),
        directory: String::new(),
        access_token: None,
    };
    let mut worker = fixture.worker();
    let mut addresses = Vec::new();
    for (name, needle) in [
        ("first", "first=metric"),
        ("second", "second=metric"),
        ("first", "first\nreturn"),
    ] {
        let hover = fixture
            .request_at(file, needle)
            .evaluate(
                &mut worker,
                &fixture.root,
                EditorOperation::Hover,
                Some(&explorer),
            )
            .unwrap();
        let text = hover["contents"]["value"].as_str().unwrap_or("");
        let hex = text
            .split("/c/")
            .nth(1)
            .unwrap_or_else(|| panic!("missing saved link: {hover}"))
            .split('?')
            .next()
            .unwrap();
        let bytes = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let address: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(address["name"], name);
        addresses.push(address);
    }
    assert_eq!(addresses[0]["cell"], addresses[1]["cell"]);
    assert_eq!(
        addresses[0], addresses[2],
        "receiver application links the selected declaration"
    );
    let host = worker.runtime.as_ref().unwrap().host.clone();
    let before = host.published().unwrap().cells().unwrap();
    let calls = host.stats().unwrap()["calls"].clone();
    let open = |address: &Value| json!({"args":["--explorer",json!({"method":"open","selector":{"saved":address},"options":{"kind":"graph","direction":"out","depth":1}}).to_string()]});
    for (address, line) in [(&addresses[0], 7), (&addresses[1], 9)] {
        let opened =
            crate::requests::evaluate_explorer(&mut worker, &fixture.root, &open(address)).unwrap();
        assert_eq!(opened["document"]["saved"], *address);
        assert_eq!(
            opened["document"]["description"],
            if line == 7 {
                "First export"
            } else {
                "Second export"
            },
            "documentation belongs to the selected Name"
        );
        assert_eq!(opened["document"]["definition"]["line"], line);
        assert_eq!(opened["document"]["typeLabel"], "String");
        assert!(opened["document"]["source"]["name"].as_str().is_some());
    }
    assert_eq!(before, host.published().unwrap().cells().unwrap());
    assert_eq!(
        calls,
        host.stats().unwrap()["calls"],
        "saved reads executed Lua engine operations"
    );
    assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
    // This is recorded by the old raw Lua path and stays untouched by reads.
    assert!(
        worker.process.is_none(),
        "saved reads launched a Lua request process"
    );
    let locator = json!({"locator":{"uri":"file:///old.lua","position":{"line":0,"character":0},"anchor":"0000000000000000"}});
    let old =
        json!({"args":["--explorer",json!({"method":"open","selector":locator}).to_string()]});
    assert_eq!(
        crate::requests::evaluate_explorer(&mut worker, &fixture.root, &old)
            .unwrap_err()
            .message,
        crate::requests::EXPLORER_NEEDS_SAVED
    );
    let ambiguous = json!({"args":["--explorer",json!({"method":"open","selector":{"saved":addresses[0],"path":"fixture.first"}}).to_string()]});
    assert_eq!(
        crate::requests::evaluate_explorer(&mut worker, &fixture.root, &ambiguous)
            .unwrap_err()
            .message,
        "Неоднозначная ссылка на сохранённое имя"
    );
    let compile =
        json!({"args":["--compile",json!({"selector":{"saved":addresses[0]}}).to_string()]});
    assert_eq!(
        crate::requests::evaluate_explorer(&mut worker, &fixture.root, &compile)
            .unwrap_err()
            .message,
        "dimension display requires the request file scope"
    );
    fs::write(fixture.root.join(".typeql/consumer.lua"), source).unwrap();
    assert!(fixture
        .request_at(".typeql/consumer.lua", "first=metric")
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Hover,
            Some(&explorer)
        )
        .unwrap()
        .is_null());
    let edited = source.replace(".first=metric", ".first=true");
    fs::write(fixture.root.join(file), edited).unwrap();
    publish_saved_change(&worker, &fixture.root.join(file)).unwrap();
    assert_eq!(
        crate::requests::evaluate_explorer(&mut worker, &fixture.root, &open(&addresses[0]))
            .unwrap_err()
            .message,
        "Сохранённое имя удалено или изменено. Откройте новую ссылку из редактора."
    );
    assert_eq!(
        crate::requests::evaluate_explorer(&mut worker, &fixture.root, &open(&addresses[1]))
            .unwrap()["document"]["typeLabel"],
        "String"
    );
}

const SOURCE: &str =
    "local p = tq.use('fixture')\nlocal value = p.Model.field\nlocal result = value\n";

fn publish_saved_change(worker: &Worker, path: &Path) -> Result<(), String> {
    let runtime = worker.runtime.as_ref().expect("initialized saved builder");
    runtime.did_save(path).unwrap();
    Ok(runtime.wait(|| false)?)
}

fn save_and_rebuild(
    worker: &mut Worker,
    root: &Path,
    documents: &std::collections::HashMap<String, crate::requests::Document>,
) -> Result<(), String> {
    for (uri, document) in documents {
        let path = crate::platform::uri_path(uri)?;
        fs::write(&path, &document.text).map_err(|e| e.to_string())?;
        if let Some(runtime) = &worker.runtime {
            runtime.did_save(&path).unwrap();
        }
    }
    worker
        .saved_runtime(root)
        .and_then(|runtime| runtime.rebuild(|| worker.cancelled()))
        .map(|_| ())
        .map_err(String::from)
}
fn rebuild_report(worker: &Worker) -> Value {
    worker.runtime.as_ref().unwrap().report().unwrap()["attempt"].clone()
}
#[test]
fn completed_reply_wins_at_the_deadline_and_cancellation_is_explicit() {
    let (send, receive) = mpsc::channel();
    let expired = Instant::now() - Duration::from_millis(1);
    send.send(Ok(Some(json!({"ok":true})))).unwrap();
    assert_eq!(
        receive_reply(
            &receive,
            None,
            Some(Deadline {
                at: expired,
                reason: "budget"
            })
        )
        .unwrap(),
        json!({"ok":true})
    );
    assert_eq!(
        receive_reply(
            &receive,
            None,
            Some(Deadline {
                at: expired,
                reason: "budget"
            })
        )
        .unwrap_err()
        .message,
        "budget"
    );
    send.send(Ok(Some(json!({"ok":true})))).unwrap();
    let cancel = Arc::new(AtomicBool::new(true));
    assert_eq!(
        receive_reply(&receive, Some(&cancel), None)
            .unwrap_err()
            .reason,
        FailureReason::Cancelled
    );
}

#[test]
fn live_lua_worker_rebuilds_after_a_transient_cli_command() {
    let fixture = Fixture::new();
    let workspace = Workspace {
        library: Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .into(),
        ..Workspace::load(&fixture.root).unwrap()
    };
    let project = fixture.root.join("lua/sample/project.lua");
    let cli = fixture.root.join("lua/sample/transient.lua");
    let observe = "local f=assert(io.open('generations','a')); f:write(require('typeql.native').reference_generation(),'\\n'); f:close()\n";
    // Model code cannot reach the SDK host; the trusted spec command observes it.
    fs::write(&cli, format!("{observe} return true")).unwrap();
    fs::write(&project, "return true").unwrap();
    let host = Host::start_owned(workspace.clone()).unwrap();
    let files = host.saved_files().unwrap();
    let mut worker = Worker::builder(host.clone());
    let rebuild = |worker: &mut Worker| {
        files.record(&project, None).unwrap();
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker
            .build_model(&workspace, &files.pending().unwrap())
            .unwrap();
        assert!(
            host.rebuild_finish(true, files.pending().unwrap())
                .unwrap()
                .committed
        );
    };
    let observe_generation = |worker: &mut Worker, client: &str| {
        worker
            .run_cli(
                &workspace,
                &host,
                CliRequest::Request {
                    client: client.into(),
                    request: json!({"op":"spec_load","module":"sample.transient"}),
                },
            )
            .unwrap();
    };
    rebuild(&mut worker);
    let executor = worker.process.as_ref().unwrap().session;
    observe_generation(&mut worker, "transient-between-rebuilds");
    fs::write(&project, "return false").unwrap();
    rebuild(&mut worker);
    assert_eq!(worker.process.as_ref().unwrap().session, executor);
    observe_generation(&mut worker, "transient-after-rebuild");
    let generations = fs::read_to_string(fixture.root.join("generations")).unwrap();
    let generations = generations
        .lines()
        .map(|line| line.parse::<u64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(generations.len(), 2, "{generations:?}");
    assert_eq!(generations[1], generations[0] + 1);
}

#[test]
fn restricted_background_model_times_out_and_the_queue_can_continue() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("lua/sample/project.lua"),
        "while true do end",
    )
    .unwrap();
    let workspace = Workspace::load(&fixture.root).unwrap();
    let host = Host::start_owned(workspace.clone()).unwrap();
    let files = host.saved_files().unwrap();
    let source = fixture.root.join("lua/sample/project.lua");
    files.record(&source, None).unwrap();
    let mut worker = Worker::builder(host.clone());
    worker.restricted = true;
    host.rebuild_begin().unwrap();
    host.refresh(workspace.clone()).recv().unwrap().unwrap();
    worker.deadline = Some(Deadline {
        at: Instant::now() + Duration::from_secs(1),
        reason: "Lua worker timed out",
    });
    assert_eq!(
        worker
            .build_model(&workspace, &files.pending().unwrap())
            .unwrap_err()
            .message,
        "Lua worker timed out"
    );
    host.rebuild_finish(false, Default::default()).unwrap();
    fs::write(
        fixture.root.join("lua/sample/project.lua"),
        "tq.namespace('fixture');return true",
    )
    .unwrap();
    host.rebuild_begin().unwrap();
    host.refresh(workspace.clone()).recv().unwrap().unwrap();
    files.record(&source, None).unwrap();
    worker.deadline = None;
    worker
        .build_model(&workspace, &files.pending().unwrap())
        .unwrap();
    host.rebuild_finish(true, Default::default()).unwrap();
}

#[test]
fn saved_failure_before_late_import_keeps_original_cause_and_repairs() {
    for (failure, cause) in [
        (
            "error('failure before late import')",
            "failure before late import",
        ),
        ("Row.field=Row.field", "duplicate export fixture.field"),
    ] {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/sample/project.lua");
        let valid = "\n\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension{key=tq.Integer}\nlocal Row=ns.Model:with_namespace(ns);Row:declare('field',tq.String)\nRow.applied=ns.Model.field\ntq.use(ns)\ntq.use(ns,{only={'field'}})\nreturn true\n";
        fs::write(&path, valid).unwrap();
        let mut worker = fixture.worker();
        let initial = fixture.hover_at(
            &mut worker,
            "lua/sample/project.lua",
            "applied=ns.Model.field",
        );
        assert!(initial.to_string().contains("String"), "{initial}");
        assert_eq!(fixture.builds(), 1);
        let broken = valid.replace("tq.use(ns)", &format!("{failure}\ntq.use(ns)"));
        fs::write(&path, &broken).unwrap();
        publish_saved_change(&worker, &path).unwrap();
        let rebuilt = worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap();
        assert_eq!(fixture.builds(), 2);
        let diagnostics = diagnostic(&mut worker, &fixture.root, &path);
        let messages = |diagnostics: &Value| {
            diagnostics
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["message"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(messages(&rebuilt["errors"]), [cause], "{rebuilt}");
        assert_eq!(messages(&diagnostics["items"]), [cause], "{diagnostics}");
        let unavailable = fixture
            .request_at("lua/sample/project.lua", "applied=ns.Model.field")
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None);
        if failure.starts_with("error") {
            assert_eq!(unavailable.unwrap_err(), cause);
            let saved = diagnostic(&mut worker, &fixture.root, &path);
            assert_eq!(messages(&saved["items"]), [cause], "{saved}");
        } else {
            assert!(unavailable.unwrap().to_string().contains("String"));
        }
        fs::write(
            &path,
            valid.replace("declare('field',tq.String)", "declare('field',tq.Number)"),
        )
        .unwrap();
        publish_saved_change(&worker, &path).unwrap();
        let repaired = fixture.hover_at(
            &mut worker,
            "lua/sample/project.lua",
            "applied=ns.Model.field",
        );
        assert_eq!(fixture.builds(), 3);
        assert!(repaired.to_string().contains("Number"), "{repaired}");
        let diagnostics = diagnostic(&mut worker, &fixture.root, &path);
        assert_eq!(diagnostics["items"], json!([]), "{diagnostics}");
    }
}

#[test]
fn repaired_disk_module_is_not_poisoned_by_previous_wave_failure() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    fixture.hover(&mut worker, SOURCE, json!([]));
    let path = fixture.root.join("external.lua");
    fs::write(&path, "error('broken module')").unwrap();
    publish_saved_change(&worker, &path).unwrap();
    let rebuilt = worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap();
    assert_eq!(
        rebuilt["errors"],
        json!([
            {"code":"module_failure","line":1,"message":"broken module","path":crate::platform::normalized(&path)},
            {"code":"module_failure","line":3,"message":"no exported Lua function fixture_types.name","path":crate::platform::normalized(&fixture.root.join("lua/sample/project.lua"))},
        ]),
        "{rebuilt}"
    );
    let independent = fixture.root.join("independent.lua");
    fs::write(&independent, "local value=1\nreturn value").unwrap();
    assert_eq!(
        diagnostic(&mut worker, &fixture.root, &independent)["items"],
        json!([])
    );
    fs::write(
        &path,
        "tq.namespace('fixture_types').name=function() return 'Number' end",
    )
    .unwrap();
    publish_saved_change(&worker, &path).unwrap();
    let repaired = fixture.hover(&mut worker, SOURCE, json!([]));
    assert!(
        repaired["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"),
        "{repaired}"
    );
}

#[test]
fn saved_rethrown_lua_error_has_one_cell_after_shifting_both_files() {
    let run = |shift: usize| {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("lua/sample/project.lua"),
            format!(
                "{}local ext=tq.use('external');local ok,cause=pcall(function() ext.fail() end)\nif not ok then error(cause,0) end\n",
                "\n".repeat(shift)
            ),
        )
        .unwrap();
        fs::write(
            fixture.root.join("external.lua"),
            format!(
                "{}tq.namespace('external').fail=function()\nerror('nested failure')\nend\n",
                "\n".repeat(shift)
            ),
        )
        .unwrap();
        let worker = fixture.worker();
        worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap();
        let published = worker.read_handle().unwrap().published().unwrap();
        let Inspection::Names(names) = published
            .inspect(InspectTarget::Diagnostics {
                module: "lua.sample.project".into(),
            })
            .unwrap()
        else {
            panic!("expected project diagnostics");
        };
        let errors = names.values().flatten().collect::<Vec<_>>();
        assert_eq!(errors.len(), 1);
        (
            errors[0].cell.clone(),
            errors[0].message.clone(),
            serde_json::to_value(&errors[0].location).unwrap()["line"].clone(),
        )
    };
    let before = run(0);
    let after = run(2);
    assert_eq!(before.0, after.0);
    assert_eq!(before.1.as_deref(), Some("nested failure"));
    assert_eq!(after.1, before.1);
    assert_eq!(before.2, 2);
    assert_eq!(after.2, 4);
}

#[test]
fn user_object_cannot_be_published_into_sdk_namespace() {
    let fixture = Fixture::new();
    let path = fixture.root.join("lua/sample/project.lua");
    fs::write(
        &path,
        "\nlocal ns=tq.namespace('@sdk')\nns.User=tq.dimension{key=tq.Integer}\nreturn true\n",
    )
    .unwrap();
    let mut worker = fixture.worker();
    let errors = diagnostic(&mut worker, &fixture.root, &path);
    let items = errors["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{errors}");
    assert_eq!(
        items[0]["message"],
        "namespace @sdk is reserved for the SDK"
    );
}

#[test]
fn unit_literal_rejects_the_string_unit() {
    let fixture = Fixture::new();
    let path = fixture.root.join("lua/sample/project.lua");
    fs::write(&path, "\nreturn tq.unit:literal('unit',tq.Unit)\n").unwrap();
    let mut worker = fixture.worker();
    let errors = diagnostic(&mut worker, &fixture.root, &path);
    let items = errors["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{errors}");
    assert_eq!(
        items[0]["message"],
        "literal does not belong to the declared dimension: invalid literal for Unit: 'unit'"
    );
}

#[test]
fn completion_uses_the_view_of_each_receiver_once() {
    let fixture = Fixture::new();
    let path = fixture.root.join("lua/sample/project.lua");
    let source = r#"
local shop = tq.namespace("shop")
local a = tq.namespace("a")
local b = tq.namespace("b")
shop.Deal = tq.dimension{key=tq.Integer}
shop.User = tq.dimension{key=tq.Integer}
shop.Other = tq.dimension{key=tq.Integer}
local Deal = shop.Deal
Deal:with_namespace(a):declare("buyer", shop.User)
Deal:with_namespace(b):declare("buyer", shop.Other)
shop.User:with_namespace(a):declare("email", tq.Integer)
shop.User:with_namespace(a):declare("secret", tq.Integer)
shop.User:with_namespace(b):declare("email", tq.String)
shop.Other:with_namespace(a):declare("email", tq.Bool)
tq.use(b)
local people = a:only{"buyer"}:rename{buyer="customer"}
local mail = a:hide{"secret"}:rename{["email"]="address"}:prefix("my_"):suffix("_id")
local first = Deal:with_namespace(a).buyer.email
local second = Deal.buyer:with_namespace(a).email
local third = Deal:with_namespace(people).customer:with_namespace(mail).my_address_id
local fourth = Deal:with_namespace(a):with_namespace(b).buyer:with_namespace(a).email
"#;
    fs::write(&path, source).unwrap();
    let mut worker = fixture.worker();
    for (variable, name, ty) in [
        ("first", "email", "String"),
        ("second", "email", "Bool"),
        ("third", "customer", "User"),
        ("third", "my_address_id", "Integer"),
        ("fourth", "email", "Bool"),
    ] {
        let (line, value) = source
            .lines()
            .enumerate()
            .find(|(_, value)| value.starts_with(&format!("local {variable} = ")))
            .unwrap();
        let character = value.find(&format!(".{name}")).unwrap() + 1;
        let syntax = syntax::completion(source, Position { line, character })
            .unwrap()
            .unwrap();
        let request = EditorRead::completion(syntax, &path, source, None);
        let result = worker
            .evaluate_saved(&fixture.root, SavedRequest::Editor(request))
            .unwrap()
            .wire()
            .unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 2, "{variable}: {result}");
        let entry = items.iter().find(|item| item["label"] == name).unwrap();
        assert!(items.iter().any(|item| item["label"] == "id"), "{result}");
        assert!(
            entry["detail"]
                .as_str()
                .unwrap()
                .split('·')
                .next()
                .unwrap()
                .contains(ty),
            "{variable}: {result}"
        );
    }
}

#[test]
fn completion_tracks_the_system_id_and_its_named_key_through_saved_references() {
    let fixture = Fixture::new();
    let path = fixture.root.join("lua/sample/project.lua");
    let source = r#"
local n = tq.namespace("items")
n.Item = tq.dimension{key=tq.product{region=tq.String, sequence=tq.Integer}}
local key = n.Item.id.key
local region = n.Item.id.key.region
local kind = n.Item.id.type
"#;
    fs::write(&path, source).unwrap();
    let mut worker = fixture.worker();
    for (field, expected) in [
        ("key", ["id", "key", "type"]),
        ("region", ["id", "region", "sequence"]),
        ("type", ["id", "key", "type"]),
    ] {
        let suffix = format!(".{field}");
        let (line, value) = source
            .lines()
            .enumerate()
            .find(|(_, value)| value.ends_with(&suffix))
            .unwrap();
        let character = value.len() - field.len();
        let syntax = syntax::completion(source, Position { line, character })
            .unwrap()
            .unwrap();
        let request = EditorRead::completion(syntax, &path, source, None);
        let result = worker
            .evaluate_saved(&fixture.root, SavedRequest::Editor(request))
            .unwrap()
            .wire()
            .unwrap();
        let items = result["items"].as_array().unwrap();
        let names = items
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, expected, "{result}");
        if field == "region" {
            assert!(
                items[1]["detail"].as_str().unwrap().starts_with("String"),
                "{result}"
            );
        }
    }
}

#[test]
fn declare_completion_follows_the_receiver_declaration() {
    let fixture = Fixture::new();
    let path = fixture.root.join("lua/sample/project.lua");
    let source = r#"
local ns=tq.namespace('fixture')
ns.User=tq.dimension{key=tq.Integer}
ns.Subset=tq.dimension(ns.User)
ns.Alias=ns.User
ns.Union=ns.User | ns.User
local base=ns.User
local alias=ns.Alias:with_namespace(ns)
local subset=ns.Subset
local filtered=base:filter(true)
local union=ns.Union
local builtin=tq.String
local a=base:with_namespace(ns)
local b=alias:with_namespace(ns)
local c=subset:with_namespace(ns)
local d=filtered:with_namespace(ns)
local e=union:with_namespace(ns)
local f=builtin:with_namespace(ns)
return base
"#;
    fs::write(&path, source).unwrap();
    let mut worker = fixture.worker();
    for (receiver, has_declare) in [
        ("base", true),
        ("alias", true),
        ("subset", true),
        ("filtered", false),
        ("union", false),
        ("builtin", false),
    ] {
        let at = source.rfind(&format!("{receiver}:with_namespace")).unwrap() + receiver.len() + 1;
        let prefix = &source[..at];
        let position = Position {
            line: prefix.matches('\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let syntax = syntax::completion(source, position).unwrap().unwrap();
        let request = EditorRead::completion(syntax, &path, source, None);
        let result = worker
            .evaluate_saved(&fixture.root, SavedRequest::Editor(request))
            .unwrap()
            .wire()
            .unwrap();
        let methods = result["items"].as_array().unwrap();
        assert!(
            methods.iter().any(|item| item["label"] == "with_namespace"),
            "{receiver}: {result}"
        );
        assert_eq!(
            methods.iter().any(|item| item["label"] == "declare"),
            has_declare,
            "{receiver}: {result}"
        );
    }
}

#[test]
fn local_table_hover_links_rows_to_the_exact_unimported_dimension() {
    let fixture = Fixture::new();
    let schema = fixture.root.join("lua/sample/schema.lua");
    fs::write(
        &schema,
        r#"local core=tq.namespace('core')
core.User=tq.dimension{key=tq.Integer}
core.Bot=tq.dimension(core.User)
core.Event=tq.dimension{key=tq.Integer}
core.Event:with_namespace(tq.namespace('scores')):declare('level',tq.Integer)
"#,
    )
    .unwrap();
    let file = "lua/sample/project.lua";
    fs::write(
        fixture.root.join(file),
        r#"local core=tq.namespace('core')
tq.use('scores')
local User,Bot=core.User,core.Bot
local users=User:materialized_as{database='DEFAULT',table='Users'}
local bots=Bot:materialized_as{database='DEFAULT',table='Users'}
local again=bots
local Event=core.Event
local stored=Event:materialized_as{database='DEFAULT',table='Events'}
return true
"#,
    )
    .unwrap();
    let mut worker = fixture.worker();
    let uri = file_uri(&schema);
    for (needle, name, line) in [
        ("users=", "User", 2),
        ("bots=", "Bot", 3),
        ("bots\n", "Bot", 3),
        ("stored=", "Event", 4),
    ] {
        let hover = fixture.hover_at(&mut worker, file, needle);
        let text = hover["contents"]["value"].as_str().unwrap_or_default();
        let rows = text.lines().find(|line| line.starts_with("**Rows:**"));
        let expected = format!("**Rows:** [`{name}`]({uri}#L{line})");
        assert_eq!(rows, Some(expected.as_str()), "{needle}: {hover}");
        if name == "Event" {
            assert!(text.contains(&format!("[`level`]({uri}#L5)")), "{hover}");
        }
    }
}

#[test]
fn saved_editor_roles_and_derived_provenance_use_declarations() {
    let fixture = Fixture::new();
    let path = fixture.root.join("lua/sample/project.lua");
    let source = "\nlocal ns=tq.namespace('fixture')\nns.Model=tq.dimension{key=tq.Integer}\ntq.use(ns)\nlocal model=ns.Model:with_namespace(ns)\nmodel:declare('field',tq.String)\nns.View=model:filter(model.field:eq('x'))\nlocal value=ns.View.field\nreturn ns.View\n";
    fs::write(&path, source).unwrap();
    let mut worker = fixture.worker();
    for (needle, expected) in [
        ("Model=tq.dimension", "**dimension:**"),
        ("field\nreturn", "**Binding:** [`fixture.field`]"),
    ] {
        let offset = source.find(needle).unwrap() + 1;
        let prefix = &source[..offset];
        let position = Position {
            line: prefix.bytes().filter(|b| *b == b'\n').count(),
            character: prefix.rsplit('\n').next().unwrap().encode_utf16().count(),
        };
        let request = EditorFixture {
            path: path.clone(),
            source: source.to_owned(),
            position,
        };
        let hover = request
            .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
            .unwrap();
        assert!(
            hover["contents"]["value"]
                .as_str()
                .is_some_and(|text| text.contains(expected)),
            "{needle}: {hover}"
        );
    }
}

#[test]
fn ready_declarations_and_dependency_edits_invalidate_presentations() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    let request = fixture.model_hover();
    let expected = request
        .clone()
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Definition,
            None,
        )
        .unwrap();
    assert!(!expected.is_null());
    let before = worker.runtime.as_ref().unwrap().report().unwrap()["revision"].clone();
    let direct = request
        .evaluate(
            &mut worker,
            &fixture.root,
            EditorOperation::Definition,
            None,
        )
        .unwrap();
    assert_eq!(direct, expected);
    assert_eq!(
        worker.runtime.as_ref().unwrap().report().unwrap()["revision"],
        before
    );
    assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
    let first = fixture.hover(&mut worker, SOURCE, json!([]));
    assert!(first["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("String"));
    let repeated = fixture.hover(&mut worker, SOURCE, json!([]));
    assert_eq!(first, repeated);
    fs::write(
        fixture.root.join("external.lua"),
        "tq.namespace('fixture_types').name=function() return 'Number' end",
    )
    .unwrap();
    publish_saved_change(&worker, &fixture.root.join("external.lua")).unwrap();
    assert!(
        fixture.hover(&mut worker, SOURCE, json!([]))["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"),
        "{}",
        fixture.hover(&mut worker, SOURCE, json!([]))
    );
}

#[test]
fn cancellation_kills_only_the_request_and_preserves_the_saved_engine() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    fixture.hover(&mut worker, SOURCE, json!([]));
    let model = worker.runtime.as_ref().unwrap().clone();
    let before = model.host.published().unwrap();
    let cancel = Arc::new(AtomicBool::new(true));
    worker.set_cancellation(cancel.clone());
    let path = fixture.root.join("consumer.lua");
    let position = Position {
        line: 2,
        character: 17,
    };
    let hover = syntax::hover(SOURCE, position).unwrap().unwrap();
    let request =
        EditorRead::hover_or_definition(EditorOperation::Hover, &hover, &path, SOURCE, None);
    let failure = worker
        .evaluate_saved(&fixture.root, SavedRequest::Editor(request))
        .err()
        .expect("cancelled request");
    assert_eq!(failure.reason, FailureReason::Cancelled);
    cancel.store(false, Ordering::Release);
    fixture.hover(&mut worker, SOURCE, json!([]));
    assert_eq!(
        before.cells().unwrap(),
        model.host.published().unwrap().cells().unwrap()
    );
    assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
}

#[test]
fn reuses_transport_and_module_functions_without_rebuilding_model() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    worker.prepare(&fixture.root);
    worker.runtime.as_ref().unwrap().wait(|| false).unwrap();
    let request = fixture.model_hover();
    let result = request
        .clone()
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap();
    assert!(result["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("String"));
    // Cached module implementations remain available in the worker VM.
    assert_eq!(fixture.builds(), 1);
    worker.prepare(&fixture.root);
    assert!(worker.process.is_none());
    let repeated = request
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap();
    assert_eq!(result["contents"], repeated["contents"]);
    assert!(worker.process.is_none());
    assert_eq!(fixture.builds(), 1);
}

#[test]
fn consumer_edits_and_unrelated_lua_changes_do_not_rebuild_the_saved_model() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    fs::write(fixture.root.join("unused.lua"), "return 1").unwrap();
    fixture.hover(&mut worker, SOURCE, json!([]));
    assert_eq!(fixture.builds(), 1);
    fs::write(fixture.root.join("unused.lua"), "return 2").unwrap();
    fixture.hover(&mut worker, SOURCE, json!([]));
    assert_eq!(fixture.builds(), 1);
    let changed = SOURCE.replace("local result = value", "local another = value");
    fixture.hover(&mut worker, &changed, json!([]));
    assert_eq!(fixture.builds(), 1);
    let sessions = worker.runtime.as_ref().unwrap().host.stats().unwrap()["sessions"].clone();
    let changed = SOURCE.replace("local result = value", "local yet_another = value");
    fixture.hover(&mut worker, &changed, json!([]));
    assert_eq!(fixture.builds(), 1);
    assert_eq!(
        worker.runtime.as_ref().unwrap().host.stats().unwrap()["sessions"],
        sessions
    );
}
#[test]
fn modules_loaded_before_the_model_keep_their_dependency_in_the_registry() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    let source = format!("local preload=tq.use('fixture_types').name();{SOURCE}");
    assert!(
        fixture.hover(&mut worker, &source, json!([]))["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String")
    );
    fs::write(
        fixture.root.join("external.lua"),
        "tq.namespace('fixture_types').name=function() return 'Number' end",
    )
    .unwrap();
    publish_saved_change(&worker, &fixture.root.join("external.lua")).unwrap();
    assert!(
        fixture.hover(&mut worker, &source, json!([]))["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number")
    );
    assert_eq!(worker.runtime.as_ref().unwrap().builds(), 2);
    assert_eq!(fixture.builds(), 2); // The client adopts the newly committed common model.
}
#[test]
fn cached_hover_rejects_a_lock_changed_without_the_manifest() {
    let fixture = Fixture::new();
    let revision = "0123456789abcdef0123456789abcdef01234567";
    let manifest_path = fixture.root.join("sdk.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["revision"] = revision.into();
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    fs::write(
        fixture.root.join("typeql.json"),
        json!({
            "sdk": {
                "source":"https://example.test/typeql", "version":"0.3.0",
                "revision":revision
            }
        })
        .to_string(),
    )
    .unwrap();
    let workspace = crate::workspace::Workspace::load(&fixture.root).unwrap();
    workspace.lock(false).unwrap();
    let mut worker = fixture.worker();
    let original = fixture.hover(&mut worker, SOURCE, json!([]));
    fs::write(fixture.root.join("typeql.lock"), "{}").unwrap();
    let position = Position {
        line: 2,
        character: 17,
    };
    let request = EditorFixture {
        path: PathBuf::from("/tmp/consumer.lua"),
        source: SOURCE.into(),
        position,
    };
    let error = request
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap_err();
    assert_eq!(
        error,
        "typeql.lock does not match the SDK dependency in typeql.json; run typeql lock"
    );
    assert_eq!(fixture.builds(), 1);
    workspace.lock(false).unwrap();
    let restored = fixture.hover(&mut worker, SOURCE, json!([]));
    assert_eq!(original["contents"], restored["contents"]);
}
#[test]
fn reuses_project_and_invalidates_disk_dependencies_even_at_the_same_length() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    for _ in 0..3 {
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
    }
    assert_eq!(fixture.builds(), 1);
    // external.lua lies outside lua/, and both file versions have the same
    // length: invalidation must follow dependencies and file contents.
    fs::write(
        fixture.root.join("external.lua"),
        "tq.namespace('fixture_types').name=function() return 'Number' end",
    )
    .unwrap();
    publish_saved_change(&worker, &fixture.root.join("external.lua")).unwrap();
    let result = fixture.hover(&mut worker, SOURCE, json!([]));
    assert!(result["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("Number"));
    assert_eq!(worker.runtime.as_ref().unwrap().builds(), 2);
    assert_eq!(fixture.builds(), 2);
}

#[test]
fn opening_and_closing_saved_builders_preserves_the_graph() {
    for directory in ["lua/sample", "sample"] {
        let fixture = Fixture::new();
        if directory == "sample" {
            fs::rename(fixture.root.join("lua/sample"), fixture.root.join("sample")).unwrap();
        }
        let mut worker = fixture.worker();
        fixture.hover(&mut worker, SOURCE, json!([]));
        let module = if directory == "sample" {
            "sample.project"
        } else {
            "lua.sample.project"
        };
        let builds = || executions::module_executions(&fixture.root, module);
        assert_eq!(builds(), 1);

        let path = fixture.root.join(directory).join("project.lua");
        let source = fs::read_to_string(&path).unwrap();
        let offset = source.find("ns.Model.field").unwrap() + "ns.Model.".len();
        let prefix = &source[..offset];
        let position = Position {
            line: prefix.bytes().filter(|byte| *byte == b'\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let result = EditorFixture {
            path: path.clone(),
            source: source.to_owned(),
            position,
        }
        .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
        .unwrap();
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        assert_eq!(builds(), 1);

        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(builds(), 1);
    }
}

#[test]
fn a_saved_constructor_binding_is_read_without_executing_modules() {
    let fixture = Fixture::new();
    let path = fixture.root.join("lua/sample/project.lua");
    let source = fs::read_to_string(&path).unwrap();
    let mut worker = fixture.worker();
    worker
        .saved_runtime(&fixture.root)
        .and_then(|runtime| runtime.rebuild(|| worker.cancelled()))
        .unwrap();
    let prefix = &source[..source.find("ns.Model.field").unwrap() + "ns.Model.".len()];
    let position = Position {
        line: prefix.bytes().filter(|b| *b == b'\n').count(),
        character: prefix.rsplit('\n').next().unwrap().len(),
    };
    let result = EditorFixture {
        path,
        source,
        position,
    }
    .evaluate(&mut worker, &fixture.root, EditorOperation::Hover, None)
    .unwrap();
    assert!(result.get("contents").is_some(), "{result}");
    assert_eq!(rebuild_report(&worker)["modules_executed"], 0);
}

fn generated_change_propagation(
    modules: usize,
    current_response_limit: Option<Duration>,
) -> (Duration, Value) {
    let fixture = Fixture::new();
    for module in 0..modules {
        let mut source=format!("\nlocal helper=tq.String\nlocal ns=tq.namespace('m{module}');ns.Model=tq.dimension{{key=tq.Integer}};tq.use(ns)\n");
        for field in 0..100 {
            let kind = if field < 2 { "helper" } else { "tq.String" };
            source.push_str(&format!(
                "ns.Model:with_namespace(ns):declare('field{field}',{kind})\n"
            ));
        }
        source.push_str("local field99=ns.Model.field99 -- hover99\nreturn true\n");
        fs::write(
            fixture.root.join(format!("lua/sample/m{module}.lua")),
            source,
        )
        .unwrap();
    }
    fs::write(fixture.root.join("lua/sample/project.lua"), "return true").unwrap();
    let module = format!("lua/sample/m{}.lua", modules - 1);
    let mut worker = fixture.worker();
    let initial = fixture.hover_at(&mut worker, &module, "field99 -- hover99");
    assert!(
        initial["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("String")),
        "{initial}"
    );
    let path = fixture
        .root
        .join(format!("lua/sample/m{}.lua", modules - 1));
    let original = fs::read_to_string(&path).unwrap();
    let edited = original.replace("declare('field99',tq.String)", "declare('field99',tq.Bool)");
    fs::write(&path, &edited).unwrap();
    worker.runtime.as_ref().unwrap().did_save(&path).unwrap();
    let started = Instant::now();
    let updated = fixture.hover_at(&mut worker, &module, "field99 -- hover99");
    let elapsed = started.elapsed();
    assert!(
        updated["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("Bool") || s.contains("true")),
        "{updated}"
    );
    let report = rebuild_report(&worker);
    assert!(report["new_cells"].as_u64().unwrap() > 0, "{report}");
    if let Some(limit) = current_response_limit {
        assert!(elapsed <= limit, "{elapsed:?} exceeds {limit:?}");
    }
    (elapsed, report)
}
#[test]
fn change_propagation_one_module() {
    generated_change_propagation(1, None);
}

#[test]
#[ignore = "step 7: isolated release 20k budget acceptance"]
fn change_propagation_full_twenty_thousand_declarations() {
    let (elapsed, report) = generated_change_propagation(200, Some(Duration::from_secs(1)));
    eprintln!("20k hover after did_save: {elapsed:?}");
    eprintln!("20k rebuild counters: {report}");
}

#[test]
fn editing_a_saved_module_refreshes_declarations() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.root.join("external.lua")).unwrap();
    let model = "\nlocal ns=tq.namespace('first');ns.Model=tq.dimension{key=tq.Integer}\nns.Model:with_namespace(ns):declare('field',tq.String)\ntq.use(ns)\nlocal field=ns.Model.field\nreturn ns.Model\n";
    let path = fixture.root.join("lua/sample/first.lua");
    fs::write(&path, model).unwrap();
    fs::write(fixture.root.join("lua/sample/project.lua"), "return true\n").unwrap();
    let mut worker = fixture.worker();
    let first = fixture.hover_at(&mut worker, "lua/sample/first.lua", "field\nreturn");
    assert!(
        first["contents"]["value"]
            .as_str()
            .unwrap_or("")
            .contains("String"),
        "{first}"
    );
    let edited = model.replace("tq.String", "tq.Bool");
    let documents = std::collections::HashMap::from([(
        file_uri(&path),
        crate::requests::Document {
            text: edited.clone(),
            version: Some(1),
        },
    )]);
    save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
    assert_eq!(rebuild_report(&worker)["modules_executed"], 1);
    let result = fixture.hover_at(&mut worker, "lua/sample/first.lua", "field\nreturn");
    assert!(
        result["contents"]["value"]
            .as_str()
            .unwrap_or("")
            .contains("**metric:** [`Bool`]"),
        "{result}"
    );
    let trivia = format!("-- moved declaration\n{edited}");
    for (version, text) in [
        (2, trivia.clone()),
        (3, trivia.replace("tq.Bool", "tq['Bool']")),
    ] {
        let documents = std::collections::HashMap::from([(
            file_uri(&path),
            crate::requests::Document {
                text,
                version: Some(version),
            },
        )]);
        save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
        let report = rebuild_report(&worker);
        if version == 2 {
            assert_eq!(report["new_cells"], 0, "{report}");
        }
        assert_eq!(
            report["modules_executed"].as_u64().unwrap_or(0),
            if version == 2 { 0 } else { 1 },
            "{:?}",
            worker.wave
        );
    }
}

fn changed_constructor_outputs() -> (Fixture, Worker) {
    let fixture = Fixture::new();
    let first_path = fixture.root.join("lua/sample/first.lua");
    let first = "\ntq.namespace('fixture_constructors').first=function() local ns=tq.namespace('first');ns.Row=tq.dimension{key=tq.Integer};local Row=ns.Row:with_namespace(ns);Row:declare('raw',tq.String);Row.field=Row.raw;return Row.field end\n";
    fs::write(&first_path, first).unwrap();
    fs::write(fixture.root.join("lua/sample/second.lua"), "\ntq.namespace('fixture_constructors').second=function() local ns=tq.namespace('second');ns.Row=tq.dimension{key=tq.Integer};local Row=ns.Row:with_namespace(ns);Row:declare('raw',tq.String);Row.field=Row.raw;return Row.field end\n").unwrap();
    fs::write(fixture.root.join("lua/sample/project.lua"), "local constructors=tq.use('fixture_constructors');constructors.first();constructors.second();return true\n").unwrap();
    let mut worker = fixture.worker();
    let initial = fixture.hover_at(&mut worker, "lua/sample/first.lua", ".field=Row.raw");
    assert!(
        initial["contents"]["value"]
            .as_str()
            .unwrap_or("")
            .contains("String"),
        "{initial}"
    );
    let edited = first.replace("declare('raw',tq.String)", "declare('raw',tq.Bool)");
    let documents = std::collections::HashMap::from([(
        file_uri(&first_path),
        crate::requests::Document {
            text: edited.clone(),
            version: Some(1),
        },
    )]);
    save_and_rebuild(&mut worker, &fixture.root, &documents).unwrap();
    (fixture, worker)
}

#[test]
fn unchanged_module_constructors_reuse_saved_cell_outputs() {
    let (fixture, mut worker) = changed_constructor_outputs();
    let hover = fixture.hover_at(&mut worker, "lua/sample/first.lua", ".field=Row.raw");
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap_or("")
            .contains("**metric:** [`Bool`]"),
        "{hover}"
    );
}

#[test]
fn a_failed_generation_is_not_retained_after_the_dependency_is_repaired() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    fixture.hover(&mut worker, SOURCE, json!([]));
    let external = fixture.root.join("external.lua");
    fs::write(&external, "error('broken dependency')").unwrap();
    publish_saved_change(&worker, &external).unwrap();
    assert!(
        !worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap()["errors"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fs::write(
        &external,
        "tq.namespace('fixture_types').name=function() return 'Number' end",
    )
    .unwrap();
    publish_saved_change(&worker, &external).unwrap();
    let repaired = fixture.hover(&mut worker, SOURCE, json!([]));
    assert!(
        repaired["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"),
        "{repaired}"
    );
}
#[test]
fn explorer_keeps_sources_when_parent_pwd_is_another_workspace() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    let path = fixture.root.join("lua/sample/project.lua");
    let report = worker
        .saved_runtime(&fixture.root)
        .and_then(|runtime| runtime.rebuild(|| worker.cancelled()))
        .unwrap();
    let host = &worker.runtime.as_ref().unwrap().host;
    let names = host.published().unwrap().names().unwrap();
    let entry = names
        .iter()
        .find(|(namespace, name, _)| {
            namespace == &typeql_core::read_model::InventoryScope::Namespace("fixture".into())
                && name == "Model"
        })
        .unwrap_or_else(|| panic!("missing saved Name: {report}"));
    let saved = json!({"namespace":"fixture","name":"Model","cell":entry.2.cell.to_string()});
    let request = json!({"method":"open","selector":{"saved":saved}});
    let opened = crate::requests::evaluate_explorer(
        &mut worker,
        &fixture.root,
        &json!({"args":["--explorer",request.to_string()]}),
    )
    .unwrap();
    let document = &opened["document"];
    assert_eq!(document["saved"], saved);
    let relative = document["definition"]["path"].as_str().unwrap();
    assert_eq!(fixture.root.join(relative), path, "{document}");
    assert_eq!(document["definition"]["line"], 7, "{document}");
}

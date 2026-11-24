//! Syntax recovery through real Lua modules and the published semantic reader.
use crate as typeql_lsp;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use typeql_lsp::{
    model_builder::ModelBuilder,
    platform::file_uri,
    saved::{EditorOperation, EditorRead, SavedRequest},
    syntax::{self, Position},
    worker::Worker,
    workspace::Workspace,
};

struct Fixture(PathBuf, Arc<ModelBuilder>);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "typeql-syntax-propagation-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(root.join("lua/sample")).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"sample.project"}).to_string(),
        )
        .unwrap();
        fs::write(root.join("lua/sample/project.lua"),"local tq=require('typeql')\nlocal build=require('sample.alias')\nbuild.left();build.right();return true\n").unwrap();
        fs::write(
            root.join("lua/sample/alias.lua"),
            "return require('sample.models')\n",
        )
        .unwrap();
        fs::write(root.join("lua/sample/models.lua"), MODELS).unwrap();
        let model = ModelBuilder::owned(Workspace::load(&root).unwrap()).unwrap();
        Self(root, model)
    }
    fn worker(&self) -> Worker {
        let mut worker = Worker::default();
        worker.attach(self.1.clone());
        worker
    }
    fn save(&self, text: &str) {
        let path = self.0.join("lua/sample/models.lua");
        fs::write(&path, text).unwrap();
        self.1.did_save(&path).unwrap();
    }
    /// Queries read only the model (architecture §7): hover the published metric
    /// at its namespace assignment; local return values are not editor bindings.
    fn hover(&self, worker: &mut Worker, name: &str) -> Value {
        let path = self.0.join("lua/sample/models.lua");
        let source = fs::read_to_string(&path).unwrap();
        let namespace = if name == "Right" { "r" } else { "l" };
        let offset =
            source.find(&format!("{namespace}field.field=")).unwrap() + namespace.len() + 8;
        let prefix = &source[..offset];
        let position = Position {
            line: prefix.matches('\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let probe = syntax::hover(&source, position).unwrap().unwrap();
        let request =
            EditorRead::hover_or_definition(EditorOperation::Hover, &probe, &path, &source, None);
        worker
            .evaluate_saved(&self.0, SavedRequest::Editor(request))
            .unwrap()
            .wire()
            .unwrap()
    }
    fn counts(&self) -> Value {
        self.1.report().unwrap()["attempt"].clone()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.1.shutdown();
        if std::thread::panicking() {
            eprintln!("syntax fixture retained at {}", self.0.display());
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
const MODELS:&str="local tq=require('typeql');tq.use('left');tq.use('right')\nlocal function left(p) local Left=tq.dimension();local l=tq.namespace('left');l.Left=Left;local lfield=Left:with_namespace(l);lfield:declare('raw',tq.String);lfield.field=lfield.raw;return Left end\nlocal function right(p) local Right=tq.dimension();local r=tq.namespace('right');r.Right=Right;local rfield=Right:with_namespace(r);rfield:declare('raw',tq.String);rfield.field=rfield.raw;return Right end\nreturn {left=left,right=right}\n";

#[test]
fn another_declaration_in_the_changed_file_is_current_after_saved_rebuild() {
    let fixture = Fixture::new();
    let path = fixture.0.join("lua/sample/models.lua");
    let source = "local tq=require('typeql');tq.use('left');tq.use('right')\nlocal function left(p)\n local Left=tq.dimension();local l=tq.namespace('left');l.Left=Left;local lfield=Left:with_namespace(l);lfield:declare('raw',tq.String);lfield.field=lfield.raw\n return Left\nend\nlocal function right(p)\n local Right=tq.dimension();local r=tq.namespace('right');r.Right=Right;local rfield=Right:with_namespace(r);rfield:declare('raw',tq.String);rfield.field=rfield.raw\n return Right\nend\nreturn {left=left,right=right}\n";
    fs::write(&path, source).unwrap();
    let mut writer = fixture.worker();
    current(&fixture.hover(&mut writer, "Right"), "String");
    let host = writer.read_handle().unwrap();
    let query = |source: &str| {
        let offset = source.find("rfield.field=").unwrap();
        let line = source[..offset].matches('\n').count();
        typeql_core::read_model::ExpressionRead {
            path: crate::platform::normalized(&path),
            expression: "rfield.field".into(),
            declaration: Some(typeql_core::read_model::ExportSite {
                name: "field".into(),
                line,
            }),
            reference: None,
            sdk_callables: vec![],
            sdk_exports: vec![],
        }
    };
    let before =
        serde_json::to_value(host.published().unwrap().expression(query(source)).unwrap()).unwrap();
    assert_eq!(before["kind"], "metric", "{before}");
    let edited = source.replacen("tq.String", "tq.Bool", 1);
    fs::write(&path, &edited).unwrap();
    fixture.1.did_save(&path).unwrap();
    fixture.1.wait(|| false).unwrap();
    let result = host
        .published()
        .unwrap()
        .expression(query(&edited))
        .unwrap();
    let result = serde_json::to_value(result).unwrap();
    assert_eq!(result["kind"], "metric", "{result}");
    assert_eq!(result["type"], before["type"]);
}

fn current(value: &Value, expected: &str) {
    assert!(
        value["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains(expected)),
        "{value}"
    );
}
#[test]
fn a_broken_constructor_invalidates_the_whole_module_without_replay() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    current(&fixture.hover(&mut worker, "Right"), "String");
    let broken = MODELS
        .replace("lfield.field=lfield.raw", "lfield.field=foo.")
        .replace(
            "rfield:declare('raw',tq.String)",
            "rfield:declare('raw',tq.Bool)",
        );
    fixture.save(&broken);
    assert!(fixture.hover(&mut worker, "Right").is_null());
    let counts = fixture.counts();
    assert_eq!(counts["status"], "success", "{counts}");
    assert_eq!(counts["factory_calls"], 0, "{counts}");
    // A failed required module executes its requirers again (§4.3); they
    // stop at the require and inherit the original syntax error.
    assert_eq!(
        counts["modules"],
        json!(["sample.alias", "sample.project"]),
        "{counts}"
    );

    let host = worker.read_handle().unwrap();
    for name in ["sample.models", "sample.alias", "sample.project"] {
        let errors = host
            .published()
            .unwrap()
            .inspect(typeql_core::read_model::InspectTarget::Diagnostics {
                module: name.to_owned(),
            })
            .unwrap();
        let errors = serde_json::to_value(errors).unwrap();
        let messages = errors
            .as_object()
            .unwrap()
            .values()
            .flat_map(|group| group.as_array().unwrap())
            .map(|error| error["message"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            messages,
            ["Expected identifier in module sample.models"],
            "{name}: {errors}"
        );
    }
    fixture.save(&broken.replace("lfield.field=foo.", "lfield.field=lfield.raw"));
    current(&fixture.hover(&mut worker, "Right"), "**metric:** [`Bool`]");
}

#[test]
fn an_unclosed_comment_replaces_the_previous_module_result_with_an_error() {
    let fixture = Fixture::new();
    let mut worker = fixture.worker();
    current(&fixture.hover(&mut worker, "Right"), "String");
    fixture.save(&format!("{MODELS}--[[ unfinished"));
    assert!(fixture.hover(&mut worker, "Right").is_null());
    let counts = fixture.counts();
    // A failed required module executes its requirers again (§4.3); they
    // stop at the require and inherit the original syntax error.
    assert_eq!(
        counts["modules"],
        json!(["sample.alias", "sample.project"]),
        "{counts}"
    );
    let diagnostics = typeql_lsp::requests::diagnostic_report(
        &mut worker,
        &fixture.0,
        &json!({"textDocument":{"uri":file_uri(&fixture.0.join("lua/sample/models.lua"))}}),
    )
    .unwrap();
    assert!(!diagnostics.items.is_empty());
}

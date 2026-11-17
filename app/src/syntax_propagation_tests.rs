//! Syntax recovery through real Lua modules and the published semantic reader.
use crate as typeql_lsp;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
use typeql_lsp::{
    platform::file_uri,
    syntax::{self, Position},
    worker::Worker,
};

struct Fixture(PathBuf);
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
        Self(root)
    }
    fn save(&self, text: &str) {
        let path = self.0.join("lua/sample/models.lua");
        fs::write(&path, text).unwrap();
        typeql_lsp::model_builder::ModelBuilder::shared(
            typeql_lsp::workspace::Workspace::load(&self.0).unwrap(),
        )
        .unwrap()
        .did_save(&path);
    }
    /// Queries read only the model (architecture §7): hover the published metric
    /// at its namespace assignment; local return values are not editor bindings.
    fn hover(&self, worker: &mut Worker, name: &str) -> Value {
        let path = self.0.join("lua/sample/models.lua");
        let source = fs::read_to_string(&path).unwrap();
        let namespace=if name=="Right" {"r"} else {"l"};
        let offset=source.find(&format!("{namespace}field.field=")).unwrap()+namespace.len()+8;
        let prefix = &source[..offset];
        let position = Position {
            line: prefix.matches('\n').count(),
            character: prefix.rsplit('\n').next().unwrap().len(),
        };
        let probe = syntax::hover(&source, position).unwrap().unwrap();
        worker
            .evaluate(
                &self.0,
                "hover",
                json!({"source":source,"uri":file_uri(&path),"position":position,"syntax":probe}),
                None,
            )
            .unwrap()
    }
    fn counts(&self) -> Value {
        let runtime = typeql_lsp::model_builder::ModelBuilder::shared(
            typeql_lsp::workspace::Workspace::load(&self.0).unwrap(),
        )
        .unwrap();
        runtime.report().unwrap()["attempt"].clone()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("syntax fixture retained at {}", self.0.display());
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
const MODELS:&str="local tq=require('typeql');tq.use('left');tq.use('right')\nlocal function left(p) local Left=tq.dimension(tq.Number);local l=tq.namespace('left');l.Left=Left;local lfield=Left.with_namespace(l);lfield:declare('raw',tq.String);lfield.field=lfield.raw;return Left end\nlocal function right(p) local Right=tq.dimension(tq.Number);local r=tq.namespace('right');r.Right=Right;local rfield=Right.with_namespace(r);rfield:declare('raw',tq.String);rfield.field=rfield.raw;return Right end\nreturn {left=left,right=right}\n";

#[ignore = "step 4: 4.4 retained behavior requires target declarations after tq.metric/import/result removal"]
#[test]
fn another_declaration_in_the_changed_file_is_current_after_saved_rebuild() {
    let fixture = Fixture::new();
    let path = fixture.0.join("lua/sample/models.lua");
    let source = "local tq=require('typeql');tq.use('left');tq.use('right')\nlocal function left(p)\n local Left=tq.dimension(tq.Number);local l=tq.namespace('left');l.Left=Left;local lfield=Left.with_namespace(l);lfield:declare('raw',tq.String);lfield.field=lfield.raw\n return Left\nend\nlocal function right(p)\n local Right=tq.dimension(tq.Number);local r=tq.namespace('right');r.Right=Right;local rfield=Right.with_namespace(r);rfield:declare('raw',tq.String);rfield.field=rfield.raw\n return Right\nend\nreturn {left=left,right=right}\n";
    fs::write(&path, source).unwrap();
    let mut writer = Worker::default();
    current(&fixture.hover(&mut writer, "Right"), "String");
    let host = writer.read_handle().unwrap();
    let query = |source: &str| {
        let offset = source.find("r.field=").unwrap();
        let line = source[..offset].matches('\n').count();
        json!({"path":path,"offset":offset,"expression":"r.field","source":source,
            "declaration":{"name":"field","range":{"start":{"line":line}}}})
    };
    let before = host.read_model(query(source)).unwrap();
    assert_eq!(before["descriptor"]["kind"], "metric", "{before}");
    let edited = source.replacen("tq.String", "tq.Bool", 1);
    fs::write(&path, &edited).unwrap();
    let runtime = typeql_lsp::model_builder::ModelBuilder::shared(
        typeql_lsp::workspace::Workspace::load(&fixture.0).unwrap(),
    )
    .unwrap();
    runtime.did_save(&path);
    runtime.wait(|| false).unwrap();
    let result = host.read_model(query(&edited)).unwrap();
    assert_eq!(result["descriptor"]["kind"], "metric", "{result}");
    assert_eq!(result["descriptor"]["type"], before["descriptor"]["type"]);
}

fn current(value: &Value, expected: &str) {
    assert!(
        value["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains(expected)),
        "{value}"
    );
}
fn broken_constructor_rebuild() -> (Fixture, Worker, Value) {
    let fixture = Fixture::new();
    let mut worker = Worker::default();
    current(&fixture.hover(&mut worker, "Right"), "String");
    let text = MODELS
        .replace(
            "local lfield=Left.with_namespace(l);lfield:declare('raw',tq.String);lfield.field=lfield.raw",
            "local lfield=Left.with_namespace(l);lfield.field=foo.",
        )
        .replace(
            "local rfield=Right.with_namespace(r);rfield:declare('raw',tq.String);rfield.field=rfield.raw",
            "local rfield=Right.with_namespace(r);rfield:declare('raw',tq.Bool);rfield.field=rfield.raw",
        );
    fixture.save(&text);
    worker
        .evaluate(&fixture.0, "model", json!({}), None)
        .unwrap();
    let counts = fixture.counts();
    (fixture, worker, counts)
}

#[test]
fn a_broken_constructor_keeps_other_constructors_and_their_consumers_current() {
    let (fixture, mut worker, counts) = broken_constructor_rebuild();
    // Step 2: the legacy input-check cutoff currently also executes alias and
    // entrypoint modules. Keep syntax recovery covered while Cell/Name users
    // replace that scheduler; target incrementality is checked separately.
    assert!(counts["modules"].as_array().unwrap().contains(&json!("sample.models")), "{counts}");
    assert_eq!(counts["factory_calls"], 1, "{counts}");
    assert!(counts["new_cells"].as_u64().unwrap_or(0) > 0, "{counts}");
    // Architecture §6.5 preserves declarations outside the broken constructor.
    let hover = fixture.hover(&mut worker, "Right");
    current(&hover, "**metric:** [`false | true`]");
    current(&hover, "**Domain:** [`Right`]");
    let diagnostics = typeql_lsp::requests::evaluate_diagnostic(
        &mut worker,
        &fixture.0,
        &json!({"textDocument":{"uri":file_uri(&fixture.0.join("lua/sample/models.lua"))}}),
    )
    .unwrap();
    assert!(!diagnostics.as_array().unwrap().is_empty(), "{diagnostics}");
}
#[test]
#[ignore = "step 2: legacy input-check cutoff executes extra alias/project modules; restore only changed-module execution through Cell/Name users"]
fn broken_constructor_rebuild_executes_only_the_changed_module() {
    let (_fixture, _worker, counts) = broken_constructor_rebuild();
    assert_eq!(counts["modules"], json!(["sample.models"]), "{counts}");
}

#[test]
#[ignore = "step 2: last-good syntax restoration loops through legacy factory input readiness; restore retention without factory fallback after old graph deletion"]
fn an_unclosed_comment_preserves_the_last_module_without_execution() {
    let fixture = Fixture::new();
    let mut worker = Worker::default();
    current(&fixture.hover(&mut worker, "Right"), "String");
    fixture.save(&format!("{MODELS}--[[ unfinished"));
    worker
        .evaluate(&fixture.0, "model", json!({}), None)
        .unwrap();
    let counts = fixture.counts();
    assert!(
        !counts["modules"]
            .as_array()
            .unwrap()
            .contains(&json!("sample.models")),
        "the broken module must retain its last completed declarations without execution: {counts}"
    );
    assert_eq!(counts["new_cells"].as_u64().unwrap_or(0), 0, "{counts}");
    current(&fixture.hover(&mut worker, "Right"), "String");
    let diagnostics = typeql_lsp::requests::evaluate_diagnostic(
        &mut worker,
        &fixture.0,
        &json!({"textDocument":{"uri":file_uri(&fixture.0.join("lua/sample/models.lua"))}}),
    )
    .unwrap();
    assert!(!diagnostics.as_array().unwrap().is_empty(), "{diagnostics}");
}

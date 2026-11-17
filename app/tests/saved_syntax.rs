use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
use typeql_lsp::{
    model_builder::ModelBuilder,
    platform::file_uri,
    requests,
    syntax::{self, Position},
    worker::Worker,
    workspace::Workspace,
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Ok(workspace) = Workspace::load(&self.0) {
            let _ = typeql_lsp::workspace_owner::stop(&workspace);
        }
        if std::thread::panicking() {
            eprintln!("saved syntax fixture retained at {}", self.0.display());
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
/// Queries read only the model (architecture §7): hover the field that saved
/// models.lua publishes; local return values are not editor bindings.
fn hover(worker: &mut Worker, root: &Path) -> Value {
    let path = root.join("models.lua");
    let source = fs::read_to_string(&path).unwrap();
    let offset = source.find("rfield.field=").unwrap() + "rfield.f".len();
    let prefix = &source[..offset];
    let position = Position {
        line: prefix.matches('\n').count(),
        character: prefix.rsplit('\n').next().unwrap().len(),
    };
    worker.evaluate(root, "hover", json!({"source":source,"uri":file_uri(&path),"position":position,"syntax":syntax::hover(&source,position).unwrap().unwrap()}), None).unwrap()
}
fn current(value: &Value, expected: &str) {
    assert!(
        value["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains(expected)),
        "{value}"
    );
}
#[test]
fn saved_broken_constructor_keeps_other_models_available_to_a_cold_lua_vm() {
    let fixture =
        Fixture(std::env::temp_dir().join(format!("typeql-saved-syntax-{}", uuid::Uuid::new_v4())));
    let root = &fixture.0;
    fs::create_dir_all(root).unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"project"}).to_string(),
    )
    .unwrap();
    fs::write(root.join("project.lua"),"local tq=require('typeql')\nlocal build=require('models')\nbuild.left();build.right();return true\n").unwrap();
    let models="local tq=require('typeql');tq.use('left');tq.use('right')\nlocal function left(p) local Left=tq.dimension(tq.Number);local l=tq.namespace('left');l.Left=Left;local lfield=Left.with_namespace(l);lfield:declare('raw',tq.String);lfield.field=lfield.raw;return Left end\nlocal function right(p) local Right=tq.dimension(tq.Number);local r=tq.namespace('right');r.Right=Right;local rfield=Right.with_namespace(r);rfield:declare('raw',tq.String);rfield.field=rfield.raw;return Right end\nreturn {left=left,right=right}\n";
    let path = root.join("models.lua");
    fs::write(&path, models).unwrap();
    let mut writer = Worker::default();
    current(&hover(&mut writer, root), "String");
    let runtime = ModelBuilder::shared(Workspace::load(root).unwrap()).unwrap();
    let broken = models
        .replace(
            "local lfield=Left.with_namespace(l);lfield:declare('raw',tq.String);lfield.field=lfield.raw",
            "local lfield=Left.with_namespace(l);lfield.field=foo.",
        )
        .replace(
            "local rfield=Right.with_namespace(r);rfield:declare('raw',tq.String);rfield.field=rfield.raw",
            "local rfield=Right.with_namespace(r);rfield:declare('raw',tq.Bool);rfield.field=rfield.raw",
        );
    fs::write(&path, broken).unwrap();
    runtime.did_save(&path);
    runtime.wait(|| false).unwrap();
    // Architecture §6.5 preserves the current declaration outside broken Left.
    let warm = hover(&mut writer, root);
    current(&warm, "**metric:** [`false | true`]");
    current(&warm, "**Domain:** [`Right`]");
    drop(writer);
    let mut cold = Worker::default();
    cold.attach(runtime);
    let restored = hover(&mut cold, root);
    current(&restored, "**metric:** [`false | true`]");
    current(&restored, "**Domain:** [`Right`]");
    let diagnostics = requests::evaluate_diagnostic(
        &mut cold,
        root,
        &json!({"textDocument":{"uri":file_uri(&path)}}),
    )
    .unwrap();
    assert!(
        diagnostics.as_array().is_some_and(|rows| !rows.is_empty()),
        "{diagnostics}"
    );
}

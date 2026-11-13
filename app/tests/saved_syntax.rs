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
fn hover(worker: &mut Worker, root: &Path) -> Value {
    let source =
        "local p=require('project')()\nlocal value=p.base.Right.field\nlocal result = value\n";
    let position = Position {
        line: 2,
        character: 17,
    };
    fs::write(root.join("consumer.lua"), source).unwrap();
    worker.evaluate(root, "hover", json!({"source":source,"uri":file_uri(&root.join("consumer.lua")),"position":position,"syntax":syntax::hover(source,position).unwrap().unwrap()}), None).unwrap()
}
fn current(value: &Value, expected: &str) {
    assert_ne!(value["data"]["freshness"]["state"], "preparing", "{value}");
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
    fs::write(root.join("project.lua"),"local tq=require('typeql')\nlocal build=require('models')\nreturn function() local p=tq.project();return {project=p,base={Left=build.left(p),Right=build.right(p)}} end\n").unwrap();
    let models="local tq=require('typeql')\nlocal function left(p) return p:dimension{name='Left',metrics={field=tq.returns(tq.String)}} end\nlocal function right(p) return p:dimension{name='Right',metrics={field=tq.returns(tq.String)}} end\nreturn {left=left,right=right}\n";
    let path = root.join("models.lua");
    fs::write(&path, models).unwrap();
    let mut writer = Worker::default();
    current(&hover(&mut writer, root), "String");
    let runtime = ModelBuilder::shared(Workspace::load(root).unwrap()).unwrap();
    let broken = models
        .replace(
            "name='Left',metrics={field=tq.returns(tq.String)}",
            "name='Left',metrics={field=foo.}",
        )
        .replace(
            "name='Right',metrics={field=tq.returns(tq.String)}",
            "name='Right',metrics={field=tq.returns(tq.Bool)}",
        );
    fs::write(&path, broken).unwrap();
    runtime.did_save(&path);
    runtime.wait(|| false).unwrap();
    current(&hover(&mut writer, root), "not_()");
    drop(writer);
    let mut cold = Worker::default();
    cold.attach(runtime);
    current(&hover(&mut cold, root), "not_()");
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

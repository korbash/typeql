//! Syntax recovery through real Lua modules and the published semantic reader.
use crate as typeql_lsp;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
use typeql_lsp::{
    platform::file_uri,
    requests::Document,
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
        fs::write(root.join("lua/sample/project.lua"),"local tq=require('typeql')\nlocal build=require('sample.alias')\nreturn function() local p=tq.project();return {project=p,base={Left=build.left(p),Right=build.right(p)}} end\n").unwrap();
        fs::write(
            root.join("lua/sample/alias.lua"),
            "return require('sample.models')\n",
        )
        .unwrap();
        fs::write(root.join("lua/sample/models.lua"), MODELS).unwrap();
        Self(root)
    }
    fn documents(&self, text: &str) -> HashMap<String, Document> {
        HashMap::from([(
            file_uri(&self.0.join("lua/sample/models.lua")),
            Document {
                text: text.into(),
                version: Some(1),
                probe_offsets: syntax::probe_offsets(text).unwrap_or_default(),
            },
        )])
    }
    fn hover(
        &self,
        worker: &mut Worker,
        name: &str,
        documents: &HashMap<String, Document>,
    ) -> Value {
        let source=format!("local p = require('sample.project')()\nlocal value = p.base.{name}.field\nlocal result = value\n");
        let position = Position {
            line: 2,
            character: 17,
        };
        let probe = syntax::hover(&source, position).unwrap().unwrap();
        let overlays = json!(documents
            .iter()
            .map(
                |(uri, doc)| json!({"uri":uri,"source":doc.text,"probe_offsets":doc.probe_offsets})
            )
            .collect::<Vec<_>>());
        worker.evaluate(&self.0,"hover",json!({"source":source,"uri":file_uri(&self.0.join("consumer.lua")),"position":position,"syntax":probe}),overlays,None).unwrap()
    }
    fn counts(&self) -> Value {
        let logs = self.0.join(".typeql/logs");
        let mut files = fs::read_dir(logs)
            .unwrap()
            .map(|f| f.unwrap().path())
            .collect::<Vec<_>>();
        files.sort();
        let rows = files
            .into_iter()
            .flat_map(|p| {
                fs::read_to_string(p)
                    .unwrap()
                    .lines()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .filter_map(|s| serde_json::from_str::<Value>(&s).ok())
            .collect::<Vec<_>>();
        rows.into_iter()
            .rev()
            .find(|v| v["event"] == "wave.end")
            .unwrap()["details"]["counts"]
            .clone()
    }
    fn published(&self, name: &str) -> Value {
        let runtime = typeql_lsp::model_builder::ModelBuilder::shared(
            typeql_lsp::workspace::Workspace::load(&self.0).unwrap(),
        )
        .unwrap();
        let stats = runtime.host.stats().unwrap();
        let pool = stats["contexts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["pool"].as_u64())
            .find(|&pool| pool != 0)
            .unwrap();
        let source="local p = require('sample.project')()\nlocal value = p.base.Right.field\nlocal result = value\n";
        runtime.host.read_model(pool,json!({"path":self.0.join("consumer.lua"),"offset":source.find("local value").unwrap(),"expression":format!("p.base.{name}.field"),"source":source})).unwrap()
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
const MODELS:&str="local tq=require('typeql')\nlocal function left(p) return p:dimension{name='Left',metrics={field=tq.returns(tq.String)}} end\nlocal function right(p) return p:dimension{name='Right',metrics={field=tq.returns(tq.String)}} end\nreturn {left=left,right=right}\n";

#[test]
fn another_declaration_in_the_changed_file_is_current_before_recalculation() {
    let fixture = Fixture::new();
    let path = fixture.0.join("lua/sample/models.lua");
    let source = "local tq=require('typeql')\nlocal function left(p)\n local Left=p:dimension{name='Left',metrics={field=tq.returns(tq.String)}}\n return Left\nend\nlocal function right(p)\n local Right=p:dimension{name='Right',metrics={field=tq.returns(tq.String)}}\n return Right\nend\nreturn {left=left,right=right}\n";
    fs::write(&path, source).unwrap();
    let mut writer = Worker::default();
    current(
        &fixture.hover(&mut writer, "Right", &HashMap::new()),
        "String",
    );
    let (host, pool) = writer.read_handle().unwrap();
    let query = |source: &str| json!({"path":path,"offset":source.find("return Right").unwrap(),"expression":"Right.field","source":source});
    let before = host.read_model(pool, query(source)).unwrap();
    assert_eq!(before["freshness"]["state"], "current", "{before}");
    assert_eq!(before["descriptor"]["kind"], "metric", "{before}");
    let edited = source.replacen("tq.String", "tq.Bool", 1);
    host.signal_buffers(
        pool,
        json!({"changed":true,"buffers":[{"uri":file_uri(&path),"source":edited}]}),
    )
    .unwrap();
    let result = host.read_model(pool, query(&edited)).unwrap();
    assert_eq!(result["freshness"]["state"], "current", "{result}");
    assert_eq!(result["descriptor"]["kind"], "metric", "{result}");
    assert_eq!(result["descriptor"]["type"], before["descriptor"]["type"]);
}

fn current(value: &Value, expected: &str) {
    assert_ne!(value["data"]["freshness"]["state"], "preparing", "{value}");
    assert!(
        value["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains(expected)),
        "{value}"
    );
}
#[test]
fn a_broken_constructor_keeps_other_constructors_and_their_consumers_current() {
    let fixture = Fixture::new();
    let mut worker = Worker::default();
    current(
        &fixture.hover(&mut worker, "Right", &HashMap::new()),
        "String",
    );
    let text = MODELS
        .replace(
            "name='Left',metrics={field=tq.returns(tq.String)}",
            "name='Left',metrics={field=foo.}",
        )
        .replace(
            "name='Right',metrics={field=tq.returns(tq.String)}",
            "name='Right',metrics={field=tq.returns(tq.Bool)}",
        );
    let documents = fixture.documents(&text);
    worker.recalculate(&fixture.0, &documents).unwrap();
    let counts = fixture.counts();
    assert_eq!(counts["modules_executed"], 1, "{counts}");
    assert_eq!(counts["factories_executed"], 1, "{counts}");
    assert_eq!(counts["model_writes"], 1, "{counts}");
    current(&fixture.hover(&mut worker, "Right", &documents), "not_()");
    let broken = fixture.published("Left");
    assert_eq!(broken["freshness"]["state"], "preparing", "{broken}");
    let diagnostics = typeql_lsp::requests::evaluate_diagnostic(
        &mut worker,
        &fixture.0,
        &documents,
        &json!({"textDocument":{"uri":file_uri(&fixture.0.join("lua/sample/models.lua"))}}),
    )
    .unwrap();
    assert!(!diagnostics.as_array().unwrap().is_empty(), "{diagnostics}");
}
#[test]
fn an_unclosed_comment_preserves_the_last_module_without_execution() {
    let fixture = Fixture::new();
    let mut worker = Worker::default();
    current(
        &fixture.hover(&mut worker, "Right", &HashMap::new()),
        "String",
    );
    let documents = fixture.documents(&format!("{MODELS}--[[ unfinished"));
    worker.recalculate(&fixture.0, &documents).unwrap();
    let counts = fixture.counts();
    assert_eq!(counts["modules_executed"], 0, "{counts}");
    assert_eq!(counts["model_writes"], 0, "{counts}");
    current(&fixture.hover(&mut worker, "Right", &documents), "String");
    let diagnostics = typeql_lsp::requests::evaluate_diagnostic(
        &mut worker,
        &fixture.0,
        &documents,
        &json!({"textDocument":{"uri":file_uri(&fixture.0.join("lua/sample/models.lua"))}}),
    )
    .unwrap();
    assert!(!diagnostics.as_array().unwrap().is_empty(), "{diagnostics}");
}

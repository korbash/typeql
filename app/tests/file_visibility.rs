//! Active file-scope/namespace acceptance against the matching executable.
use crate::diagnostic_messages::{has_error, messages};
use crate::executions::{constructor_executions, module_executions};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
struct Model(PathBuf);
impl Model {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("typeql-file-scope-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
        for (path, source) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
        Self(root)
    }
    fn command(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(args)
            .current_dir(&self.0)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .output()
            .unwrap()
    }
    fn rebuild(&self) -> Value {
        let output = self.command(&["rebuild"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn rpc(&self, method: &str, params: Value) -> Value {
        let reply = self.rpc_response(method, params);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }
    fn rpc_response(&self, method: &str, params: Value) -> Value {
        use std::io::BufReader;
        use std::process::Stdio;
        use typeql_lsp::protocol::{read_message, write_message};
        let mut child = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .arg("--stdio")
            .current_dir(&self.0)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        write_message(
            &mut input,
            &json!({"id":1,"method":"initialize","params":{}}),
        )
        .unwrap();
        loop {
            let reply = read_message(&mut output)
                .unwrap()
                .expect("initialize reply");
            if reply["id"] == 1 {
                break;
            }
        }
        write_message(&mut input, &json!({"method":"initialized","params":{}})).unwrap();
        write_message(&mut input, &json!({"id":2,"method":method,"params":params})).unwrap();
        let reply = loop {
            let reply = read_message(&mut output).unwrap().expect("request reply");
            if reply["id"] == 2 {
                break reply;
            }
            if reply["method"] == "window/workDoneProgress/create" {
                write_message(&mut input, &json!({"id":reply["id"],"result":null})).unwrap();
            }
        };
        let _ = child.kill();
        let _ = child.wait();
        reply
    }
    fn save(&self, path: &str, source: &str) -> Value {
        fs::write(self.0.join(path), source).unwrap();
        self.rpc("typeql/rebuild", json!({}))
    }
}
impl Drop for Model {
    fn drop(&mut self) {
        let _ = self.command(&["owner", "stop"]);
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        } else {
            eprintln!("retained {}", self.0.display());
        }
    }
}
const BASE:&str="local ns=tq.namespace('demo');ns.Item=tq.dimension{key=tq.Integer};local Item=ns.Item;(Item):with_namespace(ns):declare('a',tq.Number);";
fn named(report: &Value, namespace: &str, name: &str) -> String {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row[0] == namespace
                && row[1]
                    .as_str()
                    .is_some_and(|key| key.split('\0').next() == Some(name))
        })
        .unwrap_or_else(|| panic!("missing {namespace}.{name}: {}", report["errors"]))[2]["cell"]
        .as_str()
        .unwrap()
        .to_owned()
}
// Receiver publication keeps the original expression as its second input.
fn published_body(model: &Model, publication: Value) -> Value {
    assert_eq!(
        publication["formula"]["operation"], "formula",
        "{publication}"
    );
    assert_eq!(
        publication["formula"]["literals"],
        json!({"unique":false}),
        "{publication}"
    );
    assert_eq!(
        publication["formula"]["inputs"].as_array().unwrap().len(),
        2,
        "{publication}"
    );
    let body = model.rpc(
        "typeql/inspect",
        json!({"cell":publication["formula"]["inputs"][1]["Cell"]}),
    );
    assert_eq!(
        publication["result"]["type"], body["result"]["type"],
        "{publication}: {body}"
    );
    body
}
#[test]
fn whole_file_use_before_and_after_expression_has_the_same_cell() {
    let before = format!("{BASE}Item:with_namespace(ns).total=Item.a+1;tq.use('demo')");
    let after = format!("{BASE}tq.use('demo');Item:with_namespace(ns).total=Item.a+1");
    let a = Model::new(&[("demo/model.lua", &before)]).rebuild();
    let b = Model::new(&[("demo/model.lua", &after)]).rebuild();
    assert_eq!(a["errors"], json!([]));
    assert_eq!(b["errors"], json!([]));
    assert_eq!(named(&a, "demo", "a"), named(&b, "demo", "a"));
    assert_eq!(named(&a, "demo", "total"), named(&b, "demo", "total"));
    assert!(
        a["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0]["kind"] == "file_scope")
            .count()
            == 1
    );
}
#[test]
fn own_export_without_use_is_not_visible_and_equal_domains_have_no_priority() {
    let source = format!("{BASE}Item:with_namespace(ns).total=Item.a+1");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert!(has_error(&report, "no metric a"), "{}", report["errors"]);
    let source=format!("{BASE}local other=tq.namespace('other');(Item):with_namespace(other):declare('a',tq.Number);tq.use('demo');tq.use('other');Item:with_namespace(ns).total=Item.a+1");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    crate::diagnostic_messages::assert_errors(&report, &["ambiguous metric a"]);
    assert!(
        report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|error| error["related"]
                .as_array()
                .is_some_and(|places| places.len() >= 2)),
        "{}",
        report["errors"]
    );
}
#[test]
fn independent_virtual_declarations_conflict_but_alias_and_structural_cse_survive() {
    let source = format!("{BASE}(Item):with_namespace(ns):declare('a',tq.Number)");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert!(
        has_error(&report, "duplicate export demo.a"),
        "{}",
        report["errors"]
    );
    let source=format!("{BASE}tq.use('demo');local x=Item.a+1;Item:with_namespace(ns).one=x;Item:with_namespace(ns).two=x;Item:with_namespace(ns).three=Item.a+1;local other=tq.namespace('other');Item:with_namespace(other).a=Item:with_namespace(ns).a");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    assert_eq!(named(&report, "demo", "one"), named(&report, "demo", "two"));
    assert_eq!(
        named(&report, "demo", "one"),
        named(&report, "demo", "three")
    );
    let alias = published_body(
        &model,
        model.rpc("typeql/inspect", json!({"cell":named(&report,"other","a")})),
    );
    assert!(
        alias["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|input| input["Cell"] == named(&report, "demo", "a")),
        "{alias}"
    );
}
#[test]
fn top_level_use_checks_the_actual_frame_including_tail_calls_and_aliases() {
    for (code, line) in [
        ("tq.use 'demo'", None),
        ("local use=tq.use\nreturn use('demo')", None),
        (
            "local function f()\n  tq.use('demo')\n  return true\nend\nf()\nreturn true",
            Some(3),
        ),
        (
            "local use=tq.use\nlocal function f()\n  return use('demo')\nend\nf()\nreturn true",
            Some(4),
        ),
    ] {
        let source = format!("\n{code}");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        let errors = report["errors"].as_array().unwrap();
        if let Some(line) = line {
            let [error] = errors.as_slice() else {
                panic!("{code}: {errors:?}")
            };
            assert_eq!(error["message"], "tq.use must be called at file top level");
            assert_eq!(error["line"], line);
            assert!(error["path"].as_str().unwrap().ends_with("/demo/model.lua"));
        } else {
            assert!(errors.is_empty(), "{code}: {errors:?}");
        }
    }
}
#[test]
fn file_namespace_is_an_ordinary_global_namespace_with_dynamic_exports() {
    let source=format!("{BASE}tq.use('demo');local loc=tq.file_namespace();for i=1,3 do Item:with_namespace(loc)['share_'..i]=Item.a/i end;tq.use(loc);Item:with_namespace(ns).answer=Item.share_2+1");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert_eq!(report["errors"], json!([]));
    assert!(report["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row[0] == "file:demo/model"
            && row[1]
                .as_str()
                .is_some_and(|key| key.split('\0').next() == Some("share_2"))));
    let shifted = Model::new(&[("demo/model.lua", &format!("\n\n-- shifted\n{source}"))]).rebuild();
    assert_eq!(
        named(&report, "file:demo/model", "share_2"),
        named(&shifted, "file:demo/model", "share_2")
    );
}
#[test]
fn explicit_views_and_include_preserve_the_chosen_object() {
    let source=format!("{BASE}local other=tq.namespace('other');(Item):with_namespace(other):declare('a',tq.Number);tq.use(tq.namespace('demo'):only{{'a'}}:suffix('_demo'));tq.use('other',{{rename={{a='a_other'}}}});local all=tq.namespace('all');all:include(tq.namespace('demo'):only{{'a'}}:prefix('shared_'));tq.use('all');Item:with_namespace(ns).one=Item.a_demo;Item:with_namespace(ns).two=Item.a_other;Item:with_namespace(ns).three=Item.shared_a");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert_eq!(report["errors"], json!([]));
    assert_ne!(named(&report, "demo", "a"), named(&report, "other", "a"));
    let rows = report["names"].as_array().unwrap();
    // Reexport is a view fact, not copied metric candidates in all.a.
    assert!(!rows
        .iter()
        .any(|row| row[0] == "all" && row[1] == "shared_a"));
    assert!(rows
        .iter()
        .any(|row| row[0]["kind"] == "include" && row[0]["value"]["namespace"] == "all"));
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row[0].as_str(), Some("all" | "demo" | "other")) && row[1] == "*"),
        "direct namespace exports live only in Names"
    );
}
#[test]
fn namespace_import_does_not_require_a_file_and_mutual_use_is_not_a_loading_cycle() {
    let common = "local core=tq.namespace('core');core.Input=tq.dimension{key=tq.Integer};return true";
    let left="tq.use('right');local core=tq.namespace('core');local left=tq.namespace('left');(tq.namespace('core').Input):with_namespace(left):declare('a',tq.Number);return true";
    let right="tq.use('left');local right=tq.namespace('right');(tq.namespace('core').Input):with_namespace(right):declare('b',tq.Number);return true";
    let model="tq.use('left');tq.use('right');local User=tq.namespace('core').Input;local ns=tq.namespace('result');User:with_namespace(ns).total=User.a+User.b";
    let report = Model::new(&[
        ("demo/model.lua", model),
        ("demo/common.lua", common),
        ("demo/left.lua", left),
        ("demo/right.lua", right),
    ])
    .rebuild();
    assert_eq!(report["errors"], json!([]));
    let modules = report["attempt"]["modules"].as_array().unwrap();
    assert_eq!(modules.len(), 4, "{modules:?}");
}
#[test]
fn history_publications_recover_after_a_save_with_mutual_imports() {
    let provider = r#"local catalog=tq.namespace('catalog')
local raw=tq.namespace('states')
tq.set_default_namespace(catalog)
tq.use('reports')
local S=tq.history{id=tq.Integer,revision=tq.Integer}
local V1=S(1)
V1:declare('amount',tq.Number)
local H=tq.one_of{V1,S('deleted')}
raw.Item=H
raw.Alias=H
raw.NamedAlias=raw.Item
catalog.Item=raw.Item:current()
"#;
    let reader = r#"local reports=tq.namespace('reports')
local Item=tq.use('catalog').Item
Item:with_namespace(reports).doubled=Item.amount*2
return Item
"#;
    for (first, second) in [("a.lua", "z.lua"), ("z.lua", "a.lua")] {
        let model = Model::new(&[(first, provider), (second, reader)]);
        let initial = model.rebuild();
        assert_eq!(initial["errors"], json!([]), "{initial}");
        let before = named(&initial, "reports", "doubled");
        let invalid = model.save(first, &provider.replace("S(1)", "S(0)"));
        assert_ne!(invalid["errors"], json!([]), "{invalid}");
        let restored = model.save(first, provider);
        assert_eq!(restored["errors"], json!([]), "{restored}");
        assert_eq!(named(&restored, "reports", "doubled"), before);
    }
}

#[test]
fn a_helper_uses_its_definition_file_scope_including_tail_returns() {
    let helper="tq.use('foreign');local helper=tq.namespace('fixture_helper');helper.read=function(x) return x.a end;helper.loc=function() return tq.file_namespace() end";
    let source=format!("{BASE}local foreign=tq.namespace('foreign');(Item):with_namespace(foreign):declare('a',tq.String);tq.use('demo');local helper=tq.use('fixture_helper');Item:with_namespace(ns).answer=helper.read(Item);local loc=helper.loc();Item:with_namespace(loc).saved=Item:with_namespace(ns).answer;Item:with_namespace(ns).caller=Item.a");
    let model = Model::new(&[("demo/model.lua", &source), ("demo/helper.lua", helper)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert!(report["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row[0] == "file:demo/helper"
            && row[1]
                .as_str()
                .is_some_and(|key| key.split('\0').next() == Some("saved"))));
    for (name, kind) in [("answer", "String"), ("caller", "Number")] {
        let cell = named(&report, "demo", name);
        let view = model.rpc("typeql/inspect", json!({"cell":cell}));
        assert_eq!(
            view["result"]["type"]["Metric"]["result"],
            json!({"Base":{"Builtin":kind}}),
            "{name}"
        );
    }
}
#[test]
fn dot_only_api_rejects_named_local_signature_brackets_and_metric_calls() {
    let source=format!("{BASE}tq.use('demo');local bad_key=Item[Item.a];local bad_declare=tq.metric(Item,'named',tq.Number);local bad=Item.a(1);local missing=Item:a();local retired=tq.project;return true");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert_eq!(report["attempt"]["status"], "success", "{report}");
    let errors = report["errors"].as_array().unwrap();
    for message in [
        "metric name must be a string",
        "tq.metric is not part of the API",
        "metric call has been removed; apply metrics through receiver.name",
        "no method a for receiver",
        "tq.project is not part of the API",
    ] {
        assert!(
            errors.iter().any(|error| error["message"] == message),
            "{report}"
        );
    }
}

#[test]
fn saved_namespace_diagnostics_preserve_the_declaration_locations() {
    let source = r#"
local raw=tq.namespace('raw')
local core=tq.namespace('core')
local report=tq.namespace('report')
raw.Value=tq.Number
raw.Value=tq.String
raw.Row=tq.dimension{key=tq.Integer}
local Row=raw.Row
Row:with_namespace(raw):declare('value',tq.Number)
Row:with_namespace(core):declare('value',tq.String)
report:include(raw:only{'value'})
tq.use(report,{only={'value'},rename={value='conflicting_value'}})
tq.use(core,{only={'value'},rename={value='conflicting_value'}})
local bad=Row.conflicting_value
return true
"#;
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    let errors = report["errors"].as_array().unwrap();
    let actual = |message: &str| {
        errors
            .iter()
            .find(|error| error["message"] == message)
            .unwrap_or_else(|| panic!("missing {message}: {report}"))["related"]
            .as_array()
            .unwrap()
    };
    let line_of =
        |declaration: &str| source.lines().position(|line| line == declaration).unwrap() + 1;
    let check = |locations: &[Value], name: Option<&str>, declaration: &str| {
        assert!(
            locations.iter().any(|place| {
                name.is_none_or(|name| place["name"] == name)
                    && place["line"] == line_of(declaration)
                    && place["path"]
                        .as_str()
                        .is_some_and(|path| path.ends_with("/demo/model.lua"))
            }),
            "{name:?} {declaration}: {locations:?}"
        );
    };
    check(
        actual("duplicate export raw.Value"),
        None,
        "raw.Value=tq.Number",
    );
    let conflict = actual("ambiguous metric conflicting_value");
    check(
        conflict,
        Some("raw.value"),
        "Row:with_namespace(raw):declare('value',tq.Number)",
    );
    check(
        conflict,
        Some("core.value"),
        "Row:with_namespace(core):declare('value',tq.String)",
    );
}

#[test]
fn same_namespace_virtual_dimensions_conflict_and_distinct_namespaces_remain_nominal() {
    let source = "local ns=tq.namespace('demo');ns.User=tq.dimension{key=tq.Integer};ns.User=tq.dimension{key=tq.Integer}";
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    assert!(
        has_error(&report, "duplicate export demo.User"),
        "{}",
        report["errors"]
    );
    let source="local ns=tq.namespace('demo');local other=tq.namespace('other');ns.User=tq.dimension{key=tq.Integer};other.User=tq.dimension{key=tq.Integer};other.Alias=ns.User";
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    assert_eq!(report["errors"], json!([]));
    assert_ne!(
        named(&report, "demo", "User"),
        named(&report, "other", "User")
    );
    assert_eq!(
        named(&report, "demo", "User"),
        named(&report, "other", "Alias")
    );
}
fn cycle_names(report: &Value, names: &[&str], cause: &str) {
    let errors = &report["errors"];
    crate::diagnostic_messages::assert_errors(report, &vec![cause; names.len()]);
    let mut subjects = errors
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["metric"].as_str().unwrap_or("<unlabelled>"))
        .collect::<Vec<_>>();
    subjects.sort_unstable();
    let mut names = names.to_vec();
    names.sort_unstable();
    assert_eq!(subjects, names, "{errors}");
    for label in names {
        let (namespace, name) = label.rsplit_once('.').unwrap();
        let cell = named(report, namespace, name);
        assert!(
            report["names"].as_array().unwrap().iter().any(|row| {
                row[0]["kind"] == "diagnostic"
                    && row[2]["cell"] == cell
                    && row[2]["metadata"]["name"] == name
            }),
            "no original metric diagnostic {label}: {errors}"
        );
    }
}
#[test]
fn name_cycle_self_and_pair_are_original_operations_with_closed_chains_and_stable_cutoff() {
    for (body, names, cause) in [
        (
            "Item:with_namespace(ns).a=Item.a+1",
            &["demo.a"][..],
            "cyclic metric names: demo.a -> demo.a",
        ),
        (
            "Item:with_namespace(ns).a=Item.b+1;Item:with_namespace(ns).b=Item.a+1;Item:with_namespace(ns).dependent=Item.a+2",
            &["demo.a", "demo.b", "demo.dependent"][..],
            "cyclic metric names: demo.a -> demo.b -> demo.a",
        ),
    ] {
        let source = format!("{BASE}tq.use('demo');{body}");
        // BASE.a is removed: independent virtual declarations may not be silently
        // replaced by an expression while constructing a recursive definition.
        let source = source.replace("(Item):with_namespace(ns):declare('a',tq.Number);", "");
        let model = Model::new(&[("demo/model.lua", &source)]);
        let first = model.rebuild();
        cycle_names(&first, names, cause);
        let first_name = names[0].strip_prefix("demo.").unwrap();
        let original = published_body(
            &model,
            model.rpc("typeql/inspect", json!({"cell":named(&first,"demo",first_name)})),
        );
        assert_eq!(original["formula"]["operation"], "binary", "{original}");
        let second = model.rebuild();
        assert_eq!(first["revision"], second["revision"]);
        for name in names {
            let name = name.strip_prefix("demo.").unwrap();
            assert_eq!(named(&first, "demo", name), named(&second, "demo", name));
        }
        assert_eq!(second["attempt"]["modules_executed"], 0, "{}", second["attempt"]);
    }
}
#[test]
fn name_cycle_long_and_fanout_components_diagnose_every_metric() {
    for (body, names, cause) in [
        (
            "Item:with_namespace(ns).a=Item.b+1;Item:with_namespace(ns).b=Item.c+1;Item:with_namespace(ns).c=Item.a+1",
            &["demo.a", "demo.b", "demo.c"][..],
            "cyclic metric names: demo.a -> demo.b -> demo.c -> demo.a",
        ),
        (
            "Item:with_namespace(ns).a=Item.b+Item.c;Item:with_namespace(ns).b=Item.d+1;Item:with_namespace(ns).c=Item.d+2;Item:with_namespace(ns).d=Item.a+1",
            &["demo.a", "demo.b", "demo.c", "demo.d"][..],
            "cyclic metric names: demo.a -> demo.b -> demo.d -> demo.a; demo.a -> demo.c -> demo.d -> demo.a",
        ),
    ] {
        let source = format!("{BASE}tq.use('demo');{body}")
            .replace("(Item):with_namespace(ns):declare('a',tq.Number);", "");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        cycle_names(&report, names, cause);
        assert!(
            report["errors"].as_array().unwrap().iter().any(|error| {
                error["related"].as_array().is_some_and(|places| places.len() >= names.len())
            }),
            "{}",
            report["errors"]
        );
    }
}

const FOREIGN:&str="local core=tq.namespace('core');core.Input=tq.dimension{key=tq.Integer};(core.Input):with_namespace(core):declare('a',tq.Number);return true";
#[test]
fn name_cycle_cross_module_break_edge_repairs_dependents_and_collects_rejections() {
    let common = "local core=tq.namespace('core');core.Input=tq.dimension{key=tq.Integer};return true";
    let left="local Input=tq.namespace('core').Input;local ns=tq.namespace('cycle');tq.use('cycle');Input:with_namespace(ns).a=Input.b+1;return true";
    let right="local Input=tq.namespace('core').Input;local ns=tq.namespace('cycle');tq.use('cycle');Input:with_namespace(ns).b=Input.a+1;return true";
    let dependent="local Input=tq.namespace('core').Input;local ns=tq.namespace('dependent');tq.use('cycle');Input:with_namespace(ns).value=Input.a+2;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/common.lua", common),
        ("demo/left.lua", left),
        ("demo/right.lua", right),
        ("demo/dependent.lua", dependent),
    ]);
    let first = model.rebuild();
    cycle_names(
        &first,
        &["cycle.a", "cycle.b", "dependent.value"],
        "cyclic metric names: cycle.a -> cycle.b -> cycle.a",
    );
    for diagnostic in first["errors"].as_array().unwrap() {
        let related = diagnostic["related"].as_array().unwrap();
        let members = related
            .iter()
            .map(|place| place["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(members, ["cycle.a", "cycle.b"]);
        assert!(related[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("/demo/left.lua"));
        assert!(related[1]["path"]
            .as_str()
            .unwrap()
            .ends_with("/demo/right.lua"));
    }
    for module in ["demo.left", "demo.right", "demo.dependent"] {
        assert!(
            first["names"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0]["kind"] == "diagnostic" && row[0]["value"]["module"] == module),
            "{}",
            first["errors"]
        );
    }
    let old = named(&first, "cycle", "a");
    let fixed = right.replace(
        "Input:with_namespace(ns).b=Input.a+1",
        "Input:with_namespace(ns):declare('b',tq.Number)",
    );
    let report = model.save("demo/right.lua", &fixed);
    assert_eq!(report["errors"], json!([]));
    assert_ne!(old, named(&report, "cycle", "a"));
    assert!(
        model.rpc("typeql/inspect", json!({"cell":old})).is_null(),
        "rejected cell still rooted after ordinary repair"
    );
}
// These preserve the former project/factory fixtures' goals through the file
// namespace contract. The implicit declaring module is a canonical memo argument
// (§3.1/§4.3); two callers execute twice while structural formulas still CSE.
fn call_roots(report: &Value) -> Vec<Value> {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row[0]["value"]["kind"] == "call_output" && row[2]["metadata"]["kind"] == "call-output"
        })
        .cloned()
        .collect()
}
#[test]
fn namespace_memo_canonical_arguments_recreate_collected_nominal_results() {
    let declare="tq.namespace('fixture_declare').build=function(Input,kind) local ns=tq.namespace('memo');return Input:with_namespace(ns):declare('a',kind=='integer' and tq.Integer or tq.Number) end";
    let caller = |kind| {
        format!("local Input=tq.namespace('core').Input;tq.use('fixture_declare').build(Input,'{kind}');return true")
    };
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", FOREIGN),
        ("demo/declare.lua", declare),
        ("demo/caller.lua", &caller("number")),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let original = named(&first, "memo", "a");
    let number = model.rpc("typeql/inspect", json!({"cell":original}));
    assert_eq!(
        number["result"]["type"]["Metric"]["result"],
        json!({"Base":{"Builtin":"Number"}})
    );
    let second = model.save("demo/caller.lua", &caller("integer"));
    assert_eq!(second["errors"], json!([]));
    let integer = named(&second, "memo", "a");
    assert_ne!(integer, original);
    assert!(model
        .rpc("typeql/inspect", json!({"cell":original}))
        .is_null());
    let third = model.save("demo/caller.lua", &caller("number"));
    assert_eq!(third["errors"], json!([]));
    assert_eq!(named(&third, "memo", "a"), original);
    assert_eq!(
        constructor_executions(&model.0),
        3,
        "number, integer, then the collected number result each execute once"
    );
}
#[test]
fn namespace_memo_structural_cse_keeps_both_caller_roots_until_last_removal() {
    let factory =
        "tq.use('core');tq.namespace('fixture_factory').build=function(Input) return Input.a+1 end";
    let caller = |name| {
        format!("local Input=tq.namespace('core').Input;local value=tq.use('fixture_factory').build(Input);local ns=tq.namespace('out');Input:with_namespace(ns).{name}=value;return true")
    };
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", FOREIGN),
        ("demo/factory.lua", factory),
        ("demo/left.lua", &caller("left")),
        ("demo/right.lua", &caller("right")),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    assert_eq!(constructor_executions(&model.0), 2);
    assert_eq!(named(&first, "out", "left"), named(&first, "out", "right"));
    let cell = named(&first, "out", "right");
    let roots = call_roots(&first);
    assert_eq!(roots.len(), 2);
    assert_ne!(roots[0][0], roots[1][0]);
    assert_eq!(roots[0][2]["cell"], roots[1][2]["cell"]);
    let second = model.save("demo/left.lua", "return true");
    assert_eq!(second["errors"], json!([]));
    assert_eq!(call_roots(&second).len(), 1);
    assert!(!model.rpc("typeql/inspect", json!({"cell":cell})).is_null());
    let last = model.save("demo/right.lua", "return true");
    assert_eq!(last["errors"], json!([]));
    assert!(call_roots(&last).is_empty());
    let retired = model.rpc("typeql/inspect", json!({"cell":cell}));
    assert!(retired.is_null(), "last caller left roots: {retired}");
    assert_eq!(constructor_executions(&model.0), 2);
}
#[test]
fn namespace_memo_retained_second_caller_does_not_retain_the_first_nominal() {
    let declare="tq.namespace('fixture_declare').build=function(namespace,kind) local ns=tq.namespace(namespace);ns[kind]=tq.dimension{key=tq.Integer};return ns[kind]:with_namespace(ns):declare('a',kind=='IntegerItem' and tq.Integer or tq.Number) end";
    let caller = |ns, kind| format!("tq.use('fixture_declare').build('{ns}','{kind}');return true");
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/declare.lua", declare),
        ("demo/left.lua", &caller("left", "NumberItem")),
        ("demo/right.lua", &caller("right", "NumberItem")),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let left = named(&first, "left", "a");
    let right = named(&first, "right", "a");
    assert_ne!(
        left, right,
        "independent namespace declarations are nominally distinct"
    );
    let second = model.save("demo/left.lua", &caller("left", "IntegerItem"));
    assert_eq!(second["errors"], json!([]));
    let integer = named(&second, "left", "a");
    assert_ne!(integer, left);
    assert!(model.rpc("typeql/inspect", json!({"cell":left})).is_null());
    let retained = model.rpc("typeql/inspect", json!({"cell":right}));
    assert!(retained["users"]
        .as_array()
        .unwrap()
        .iter()
        .any(|user| user["Name"]["declared_by"] == "demo.right"
            && user["Name"]["key"]["kind"] == "project"
            && user["Name"]["key"]["value"]["kind"] == "call_output"));
    let last = model.save("demo/left.lua", &caller("left", "NumberItem"));
    assert_eq!(last["errors"], json!([]));
    assert_eq!(named(&last, "left", "a"), left);
    assert_eq!(named(&last, "right", "a"), right);
    assert!(model
        .rpc("typeql/inspect", json!({"cell":integer}))
        .is_null());
    assert_eq!(constructor_executions(&model.0),4,"left.Number + right.Number + left.Integer + recreated left.Number, one execution for each actual key lifetime");
}
#[test]
fn exported_lua_function_preserves_nil_slots_false_and_symbolic_metric() {
    let factory="tq.use('core');tq.namespace('fixture_factory').build=function(Input) local a=Input.a;return a,nil,{metric=a,flag=false},nil end";
    let caller="local Input=tq.namespace('core').Input;local values=table.pack(tq.use('fixture_factory').build(Input));assert(values.n==4 and values[2]==nil and values[4]==nil and values[3].flag==false and values[1]==values[3].metric);Input:with_namespace(tq.namespace('out')).value=values[3].metric;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", FOREIGN),
        ("demo/factory.lua", factory),
        ("demo/caller.lua", caller),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let cell = named(&first, "out", "value");
    let inspected = model.rpc("typeql/inspect", json!({"cell":cell}));
    assert_eq!(
        inspected["result"]["type"]["Metric"]["result"],
        json!({"Base":{"Builtin":"Number"}})
    );
    assert!(model.command(&["owner", "stop"]).status.success());
    let second = model.save("demo/caller.lua", &format!("local marker=1;{caller}"));
    assert_eq!(second["errors"], json!([]), "{}", second["errors"]);
    assert_eq!(named(&second, "out", "value"), cell);
}
#[test]
fn module_replacement_keeps_outputs_redeclared_after_a_foreign_reference() {
    let provider="local Input=tq.namespace('core').Input;local ns=tq.namespace('provider');ns.Item=tq.dimension{key=tq.Integer};local Item=ns.Item:with_namespace(ns);Item:declare('a',tq.Number);tq.use('core');local foreign=Input.a;Item:declare('b',tq.Number);return true";
    let consumer="tq.use('provider');local Item=tq.namespace('provider').Item;Item:with_namespace(tq.namespace('out')).total=Item.b+1;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/input.lua", FOREIGN),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let total = named(&first, "out", "total");
    let second = model.save(
        "demo/provider.lua",
        &provider.replace(
            "Item:declare('a',tq.Number)",
            "Item:declare('a',tq.Integer)",
        ),
    );
    assert_eq!(second["errors"], json!([]), "{}", second["errors"]);
    assert_eq!(second["attempt"]["modules"], json!(["demo.provider"]));
    assert_eq!(named(&second, "out", "total"), total);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}
#[test]
fn namespace_memo_presentation_tracks_current_source_without_changing_identity() {
    let declare="\ntq.namespace('fixture_declare').build=function(Input)\n\nlocal ns=tq.namespace('memo');local a=Input:with_namespace(ns):declare('a',tq.Number,{doc='old documentation'});return a\nend";
    let caller = "tq.use('fixture_declare').build(tq.namespace('core').Input);return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", FOREIGN),
        ("demo/declare.lua", declare),
        ("demo/caller.lua", caller),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let original = named(&first, "memo", "a");
    let moved = format!("-- moved\n\n--- presentation comment\n{declare}");
    assert_eq!(model.save("demo/declare.lua", &moved)["errors"], json!([]));
    let stopped = model.command(&["owner", "stop"]);
    assert!(stopped.status.success());
    let report = model.save("demo/caller.lua", &format!("local marker=1;{caller}"));
    assert_eq!(report["errors"], json!([]));
    assert_eq!(named(&report, "memo", "a"), original);
    let public = report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row[0] == "memo"
                && row[1]
                    .as_str()
                    .is_some_and(|key| key.split('\0').next() == Some("a"))
        })
        .unwrap();
    assert_eq!(public[2]["metadata"]["definition"]["line"], 7);
    assert_eq!(constructor_executions(&model.0), 1);
    let updated = moved.replace("old documentation", "current documentation");
    assert_eq!(
        model.save("demo/declare.lua", &updated)["errors"],
        json!([])
    );
    let report = model.save("demo/caller.lua", &format!("local marker=2;{caller}"));
    assert_eq!(report["errors"], json!([]));
    assert_eq!(named(&report, "memo", "a"), original);
    let public = report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row[0] == "memo"
                && row[1]
                    .as_str()
                    .is_some_and(|key| key.split('\0').next() == Some("a"))
        })
        .unwrap();
    assert_eq!(public[2]["metadata"]["doc"], "current documentation");
    assert_eq!(constructor_executions(&model.0), 2);
}
#[test]
fn namespace_saved_provider_substitution_repairs_original_errors_without_consumer_lua() {
    let provider = FOREIGN.replace(
        "(core.Input):with_namespace(core):declare('a',tq.Number)",
        "(core.Input):with_namespace(core):declare('a',tq.String)",
    );
    let consumer="tq.use('core');local Input=tq.namespace('core').Input;local ns=tq.namespace('out');Input:with_namespace(ns).a=Input.a+1;tq.use('out',{only={'a'},rename={a='repair_a'}});Input:with_namespace(ns).dependent=Input.repair_a+1;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", &provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert!(!first["errors"].as_array().unwrap().is_empty());
    let original = named(&first, "out", "a");
    let bad = published_body(
        &model,
        model.rpc("typeql/inspect", json!({"cell":original})),
    );
    assert_eq!(bad["formula"]["operation"], "binary");
    let dependent = model.rpc(
        "typeql/inspect",
        json!({"cell":named(&first,"out","dependent")}),
    );
    assert_eq!(
        dependent["result"]["value"]["Error"]["message"],
        bad["result"]["value"]["Error"]["message"]
    );
    let report = model.save("demo/provider.lua", FOREIGN);
    assert_eq!(report["errors"], json!([]));
    assert_ne!(named(&report, "out", "a"), original);
    assert!(model
        .rpc("typeql/inspect", json!({"cell":original}))
        .is_null());
    assert_eq!(
        module_executions(&model.0, "demo.consumer"),
        1,
        "ordinary Name substitution repairs downstream original operations without Lua"
    );
}
// Read exact type text through the production renderer. Backticks delimit the
// same label whether it has a declaration navigation link or not.
fn hover_type(model: &Model, path: &str, source: &str, needle: &str) -> (String, String) {
    let offset = source.find(needle).unwrap() + needle.len() - 1;
    let prefix = &source[..offset];
    let reply=model.rpc("textDocument/hover",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(path))},"position":{"line":prefix.matches('\n').count(),"character":prefix.rsplit('\n').next().unwrap().len()}}));
    let text = reply["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("missing hover: {reply}"));
    (text.split('`').nth(1).unwrap().to_owned(), text.to_owned())
}
// `tq.use` and view options name metrics only (semantics §7.3); an option
// naming only an object is a registration error.
fn option_errors(model: &Model, path: &str, errors: &[(u64, &str)]) -> Value {
    let path = model.0.join(path).to_string_lossy().into_owned();
    Value::Array(
        errors
            .iter()
            .map(|(line, message)| json!({"line":line,"message":message,"path":path}))
            .collect(),
    )
}
#[test]
fn saved_visible_type_aliases_choose_shortest_then_lexical_and_share_completion_context() {
    let source="\nlocal ns=tq.namespace('demo')\nns.LongName=tq.dimension{key=tq.Integer}\nns.ZZ=ns.LongName;ns.AA=ns.LongName;ns.Longer=ns.LongName\nns.LongName:with_namespace(ns):declare('AA',tq.Number)\nns.LongName:with_namespace(ns):declare('value',ns.LongName)\ntq.use('demo')\nlocal item=ns.LongName\nlocal projected=ns.LongName:with_namespace(ns)\nlocal probe=projected\nlocal read=item.value\nreturn true\n";
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    assert_eq!(
        named(&report, "demo", "LongName"),
        named(&report, "demo", "AA")
    );
    for (name, line) in [("LongName", 3), ("AA", 4)] {
        let definitions = model.rpc("typeql/inspect", json!({"namespace":"demo","name":name}));
        assert_eq!(definitions[0]["location"]["line"], line);
    }
    assert_eq!(
        hover_type(&model, "demo/model.lua", source, "ns.LongName").0,
        "AA"
    );
    let uri = typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"));
    for (needle, alias) in [
        ("local item", "item"),
        ("local projected", "projected"),
        ("local probe=projected", "projected"),
    ] {
        let (label, hover) = hover_type(&model, "demo/model.lua", source, needle);
        assert_eq!(label, "AA");
        assert!(
            hover.contains(&format!("Declared at [`{alias}`]({uri}#L3)")),
            "{hover}"
        );
        assert!(
            hover.contains(&format!("**Binding:** [`demo.LongName`]({uri}#L3)")),
            "{hover}"
        );
    }
    let (label, text) = hover_type(&model, "demo/model.lua", source, "item.value");
    assert_eq!(label, "AA");
    assert_eq!(
        text.split("**Domain:** ")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .split('`')
            .filter(|s| *s == "AA")
            .count(),
        2,
        "{text}"
    );
    let line = source
        .lines()
        .position(|line| line.contains("local read="))
        .unwrap();
    let completion=model.rpc("textDocument/completion",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))},"position":{"line":line,"character":"local read=item.".len()}}));
    assert_eq!(
        completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "value")
            .unwrap()["detail"],
        "AA · full · demo.value"
    );
    let before = model.rpc(
        "typeql/inspect",
        json!({"cell":named(&report,"demo","value")}),
    );
    for _ in 0..3 {
        assert_eq!(
            hover_type(&model, "demo/model.lua", source, "item.value").0,
            "AA"
        );
    }
    assert_eq!(
        model.rpc(
            "typeql/inspect",
            json!({"cell":named(&report,"demo","value")})
        ),
        before
    );
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);
    let hidden = source.replace("tq.use('demo')", "tq.use('demo',{hide={'LongName'}})");
    assert_eq!(
        model.save("demo/model.lua", &hidden)["errors"],
        option_errors(
            &model,
            "demo/model.lua",
            &[(
                7,
                "tq.use option hide: no metric LongName in namespace demo"
            )]
        )
    );
}
#[test]
fn saved_type_alias_views_and_provider_edits_read_current_names_without_lua_on_requests() {
    let provider="local ns=tq.namespace('types');ns.LongName=tq.dimension{key=tq.Integer};ns.Alias=ns.LongName;return true";
    let source="\n\ntq.use('types')\nlocal ns=tq.namespace('demo')\nlocal item=tq.namespace('types').LongName:with_namespace(ns);item:declare('field',tq.namespace('types').LongName);local value=item.field\nreturn true\n";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/consumer.lua", source),
        ("demo/provider.lua", provider),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/consumer.lua", source, "item.field").0,
        "Alias"
    );
    let renamed = source.replace(
        "tq.use('types')",
        "tq.use('types',{only={'Alias'},rename={Alias='Visible'}})",
    );
    assert_eq!(
        model.save("demo/consumer.lua", &renamed)["errors"],
        option_errors(
            &model,
            "demo/consumer.lua",
            &[(3, "tq.use option only: no metric Alias in namespace types; tq.use option rename: no metric Alias in namespace types")]
        )
    );
    let renamed = source.replace("tq.use('types')", "tq.use('types') ");
    assert_eq!(
        model.save("demo/consumer.lua", &renamed)["errors"],
        json!([])
    );
    assert_eq!(
        hover_type(&model, "demo/consumer.lua", &renamed, "item.field").0,
        "Alias"
    );
    let changed = provider.replace("ns.Alias=ns.LongName", "ns.Alias=tq.String");
    assert_eq!(
        model.save("demo/provider.lua", &changed)["errors"],
        json!([])
    );
    assert_eq!(
        hover_type(&model, "demo/consumer.lua", &renamed, "item.field").0,
        "LongName"
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"),3,"initial load, rejected consumer options and saved consumer edit; provider alias edits and reader requests do not replay consumer Lua");
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);
}
#[test]
fn saved_type_aliases_do_not_replace_exact_subtypes_or_use_hidden_exports() {
    let source="\nlocal ns=tq.namespace('demo')\nns.Wide=tq.dimension{key=tq.Integer}\nns.Narrow=tq.dimension(ns.Wide)\nns.X=ns.Wide\nlocal item=ns.Wide:with_namespace(ns);item:declare('value',ns.Narrow);local value=item.value\ntq.use('demo',{only={'value'}})\nreturn true\n";
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let (label, text) = hover_type(&model, "demo/model.lua", source, "item.value");
    assert_eq!(label, "Narrow");
    assert!(text.contains("**Domain:** [`X`]"), "{text}");
    let plain="\nlocal ns=tq.namespace('demo')\nns.Input=tq.dimension{key=tq.Integer};ns.Boolean=tq.Bool\nlocal item=ns.Input:with_namespace(ns);item:declare('flag',tq.Bool);local value=item.flag\nreturn true\n";
    let model = Model::new(&[("demo/model.lua", plain)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/model.lua", plain, "item.flag").0,
        "Bool"
    );
    let visible = plain.replace("return true", "tq.use('demo',{only={'flag'}});return true");
    assert_eq!(model.save("demo/model.lua", &visible)["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/model.lua", &visible, "item.flag").0,
        "Boolean"
    );
    for (option, name) in [
        ("only={'X','Narrow'}", "only"),
        ("hide={'Boolean'}", "hide"),
    ] {
        let rejected = visible.replace("only={'flag'}", option);
        let message = if name == "only" {
            "tq.use option only: no metric Narrow in namespace demo; tq.use option only: no metric X in namespace demo"
        } else {
            "tq.use option hide: no metric Boolean in namespace demo"
        };
        assert_eq!(
            model.save("demo/model.lua", &rejected)["errors"],
            option_errors(&model, "demo/model.lua", &[(5, message)])
        );
    }
}
#[test]
fn saved_type_aliases_format_exact_nullable_and_shortest_union_covers() {
    let source="\nlocal ns=tq.namespace('demo')\nns.Input=tq.dimension{key=tq.Integer};ns.A=tq.String;ns.B=tq.Number;ns.C=tq.Time;ns.D=tq.Duration;ns.N=(tq.Empty|nil)\nns.Good=tq.String|tq.Number|tq.Time\nlocal item=ns.Input:with_namespace(ns);item:declare('nullable',tq.String|tq.Number|tq.Time|nil)\nns.Input:with_namespace(ns):declare('narrow',tq.String|tq.Number)\nns.Input:with_namespace(ns):declare('all',tq.String|tq.Number|tq.Time|tq.Duration)\ntq.use('demo')\nlocal nullable=item.nullable;local narrow=item.narrow;local all=item.all\nreturn true\n";
    let model = Model::new(&[("demo/model.lua", source)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/model.lua", source, "item.nullable").0,
        "Good | N"
    );
    assert_eq!(
        hover_type(&model, "demo/model.lua", source, "item.narrow").0,
        "A | B"
    );
    let expanded = source.replace("ns.Good=tq.String|tq.Number|tq.Time", "");
    assert_eq!(model.save("demo/model.lua", &expanded)["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/model.lua", &expanded, "item.nullable").0,
        "A | B | C | N"
    );
    let covered = source.replace(
        "ns.Good=tq.String|tq.Number|tq.Time",
        "ns.AB=tq.String|tq.Number;ns.BC=tq.Number|tq.Time;ns.CD=tq.Time|tq.Duration",
    );
    assert_eq!(model.save("demo/model.lua", &covered)["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/model.lua", &covered, "item.all").0,
        "AB | CD"
    );
    assert_eq!(
        hover_type(&model, "demo/model.lua", &covered, "item.narrow").0,
        "AB"
    );
    assert_eq!(
        named(&first, "demo", "all"),
        named(&model.rebuild(), "demo", "all")
    );
    let complete = source
        .replace(
            "tq.use('demo')",
            "tq.use('demo',{only={'nullable','narrow','all'}})",
        )
        .replace(
            "return true",
            "local input=ns.Input\nlocal value=input.nullable\nreturn true",
        );
    assert_eq!(model.save("demo/model.lua", &complete)["errors"], json!([]));
    assert_eq!(
        hover_type(&model, "demo/model.lua", &complete, "item.nullable").0,
        "Good | N"
    );
    let line = complete
        .lines()
        .position(|line| line.contains("local value="))
        .unwrap();
    let reply=model.rpc("textDocument/completion",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))},"position":{"line":line,"character":"local value=input.".len()}}));
    assert_eq!(
        reply["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "nullable")
            .unwrap()["detail"],
        "Good | N · full · demo.nullable"
    );
    let objects = complete.replace(
        "only={'nullable','narrow','all'}",
        "only={'Input','A','B','C','D','N','Good','nullable','narrow','all'}",
    );
    assert_eq!(
        model.save("demo/model.lua", &objects)["errors"],
        option_errors(
            &model,
            "demo/model.lua",
            &[(8, "tq.use option only: no metric A in namespace demo; tq.use option only: no metric B in namespace demo; tq.use option only: no metric C in namespace demo; tq.use option only: no metric D in namespace demo; tq.use option only: no metric Good in namespace demo; tq.use option only: no metric Input in namespace demo; tq.use option only: no metric N in namespace demo")]
        )
    );
}
#[test]
fn saved_type_aliases_use_executed_include_and_metric_views() {
    let source="\nlocal base=tq.namespace('base');base.Text=tq.String;base.Hidden=tq.Number\nlocal all=tq.namespace('all');all:include(tq.namespace('base'):prefix('p_'):suffix('_s'))\ntq.use('all')\nlocal ns=tq.namespace('demo');ns.Input=tq.dimension{key=tq.Integer};local item=ns.Input:with_namespace(ns);item:declare('field',tq.String);item:declare('hidden',tq.Number)\nlocal value=item.field;local number=item.hidden\nreturn true\n";
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    for _ in 0..3 {
        assert_eq!(
            hover_type(&model, "demo/model.lua", source, "item.field").0,
            "Text"
        );
        assert_eq!(
            hover_type(&model, "demo/model.lua", source, "item.hidden").0,
            "Hidden"
        );
    }
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);
    let objects = source
        .replace(
            "tq.namespace('base'):prefix",
            "tq.namespace('base'):hide{'Hidden'}:rename{Text='Word'}:prefix",
        )
        .replace("tq.use('all')", "tq.use('all',{only={'p_Word_s'}})");
    assert_eq!(
        model.save("demo/model.lua", &objects)["errors"],
        option_errors(
            &model,
            "demo/model.lua",
            &[
                (
                    3,
                    "namespace view option hide: no metric Hidden in namespace base"
                ),
                (
                    3,
                    "namespace view option rename: no metric Text in namespace base"
                ),
                (4, "tq.use option only: no metric p_Word_s in namespace all"),
            ]
        )
    );
}

fn editor_at(model: &Model, method: &str, path: &str, source: &str, needle: &str) -> Value {
    let offset = source.find(needle).unwrap() + needle.len();
    let prefix = &source[..offset];
    model.rpc(method,json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(path))},"position":{"line":prefix.matches('\n').count(),"character":prefix.rsplit('\n').next().unwrap().len()}}))
}
#[test]
fn selected_binding_provenance_uses_saved_import_alias_and_current_name_metadata() {
    let provider="\nlocal ns=tq.namespace('metrics')\nns.Input=tq.dimension{key=tq.Integer}\nlocal Input=ns.Input:with_namespace(ns)\nInput:declare('score',tq.String)\nInput.alias_score=Input.score\nInput:declare('secret',tq.Number)\nlocal bridge=tq.namespace('bridge');bridge:include(tq.namespace('metrics'):only{'alias_score','secret'}:suffix('_included'))\nlocal all=tq.namespace('all');all:include(tq.namespace('metrics'):only{'alias_score','secret'}:suffix('_included'));all:include(tq.namespace('bridge'))\nreturn true\n";
    let source="\n\ntq.use('all',{only={'alias_score_included','secret_included'},hide={'secret_included'},rename={alias_score_included='points'},prefix='p_',suffix='_s'})\nlocal input=tq.namespace('metrics').Input\nlocal ns=tq.namespace('private');(input):with_namespace(ns):declare('unimported',tq.Number)\nlocal value=input.p_points_s\nreturn true\n";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", source),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    assert_ne!(
        named(&first, "metrics", "score"),
        named(&first, "metrics", "alias_score")
    );
    let definition = |line| json!({"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/provider.lua")),"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}}});
    let verify = |source: &str, name: &str, line: usize| {
        let provider_uri = typeql_lsp::platform::file_uri(&model.0.join("demo/provider.lua"));
        let consumer_path = model.0.join("demo/consumer.lua");
        let consumer = consumer_path.to_str().unwrap();
        let consumer_uri = typeql_lsp::platform::file_uri(&consumer_path);
        let expected=format!("\n\n**Binding:** [`metrics.alias_score → {name}`]({provider_uri}#L{})\n\n**Imported in:** [`{consumer}`]({consumer_uri}#L1)",line+1);
        let needle = format!("input.{name}");
        let (_, hover) = hover_type(&model, "demo/consumer.lua", source, &needle);
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        let builtin_uri =
            typeql_lsp::platform::file_uri(&sdk.join("lua/typeql/dimensions/builtins.lua"));
        let string = format!("[`String`]({builtin_uri}#L4)");
        let header=format!("**metric:** {string}\n\n**Domain:** [`Input`]({provider_uri}#L{}) → {string}\n\nDeclared at [`{name}`]({provider_uri}#L{}){expected}\n\n**TypeQL**\n\n    Input:with_namespace(metrics).score\n\n",line-2,line+1);
        assert_eq!(hover.split("**Functions**").next().unwrap(), header);
        assert_eq!(
            editor_at(
                &model,
                "textDocument/definition",
                "demo/consumer.lua",
                source,
                &needle
            ),
            definition(line)
        );
        let reply = editor_at(
            &model,
            "textDocument/completion",
            "demo/consumer.lua",
            source,
            "local value=input.",
        );
        let items = reply["items"].as_array().unwrap();
        let item = items.iter().find(|item| item["label"] == name).unwrap();
        assert_eq!(
            item["detail"],
            format!("String · full · metrics.alias_score → {name}")
        );
        assert!(item["documentation"]["value"]
            .as_str()
            .unwrap()
            .contains(&expected));
        for hidden in [
            "score",
            "alias_score",
            "secret",
            "secret_included",
            "SECRET_INCLUDED",
            "unimported",
        ] {
            assert!(!items.iter().any(|item| item["label"] == hidden), "{reply}");
        }
    };
    verify(source, "p_points_s", 5);
    verify(source, "p_points_s", 5);
    let renamed = source
        .replace("prefix='p_'", "prefix='q_'")
        .replace("input.p_points_s", "input.q_points_s");
    assert_eq!(
        model.save("demo/consumer.lua", &renamed)["errors"],
        json!([])
    );
    verify(&renamed, "q_points_s", 5);
    let shifted = format!("\n{provider}");
    let changed = model.save("demo/provider.lua", &shifted);
    assert_eq!(changed["errors"], json!([]));
    verify(&renamed, "q_points_s", 6);
    assert_eq!(
        module_executions(&model.0, "demo.consumer"),
        2,
        "provider metadata edits must not replay importing consumer Lua"
    );
    verify(&renamed, "q_points_s", 6);
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);
}

#[test]
fn outside_model_editor_reads_explicit_saved_names_and_sdk_without_executing_uses() {
    let source="\ntq.use('demo')\nlocal ns=tq.namespace('demo')\nlocal item=ns.Item\nlocal explicit=item:with_namespace(ns)\nlocal value=explicit.a\nlocal hidden=item.a\nlocal builtin=tq.Number\nerror('this file must not execute')\n";
    let model = Model::new(&[("demo/model.lua", BASE), (".typeql/view.lua", source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    assert_eq!(
        hover_type(&model, ".typeql/view.lua", source, "explicit.a").0,
        "Number"
    );
    assert_eq!(
        hover_type(&model, ".typeql/view.lua", source, "tq.Number").0,
        "Number"
    );
    assert_eq!(
        hover_type(&model, ".typeql/view.lua", source, "tq.namespace").0,
        "Lua function"
    );
    let sdk = editor_at(
        &model,
        "textDocument/completion",
        ".typeql/view.lua",
        source,
        "local builtin=tq.",
    );
    for name in [
        "Number",
        "dimension",
        "namespace",
        "use",
        "set_default_namespace",
        "file_namespace",
        "hours",
    ] {
        assert!(
            sdk["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == name),
            "{sdk}"
        );
    }
    for name in ["Null", "Pair", "Record"] {
        assert!(
            !sdk["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == name),
            "private engine builtin: {sdk}"
        );
    }
    let definition = editor_at(
        &model,
        "textDocument/definition",
        ".typeql/view.lua",
        source,
        "explicit.a",
    );
    assert_eq!(
        definition["uri"],
        typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))
    );
    let reply = editor_at(
        &model,
        "textDocument/completion",
        ".typeql/view.lua",
        source,
        "local hidden=item.",
    );
    assert!(
        !reply["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "a"),
        "unexecuted use creates no scope: {reply}"
    );
    let reply = editor_at(
        &model,
        "textDocument/completion",
        ".typeql/view.lua",
        source,
        "local value=explicit.",
    );
    assert!(
        reply["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "a"),
        "{reply}"
    );
    let namespace = editor_at(
        &model,
        "textDocument/completion",
        ".typeql/view.lua",
        source,
        "local item=ns.",
    );
    assert!(namespace["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["label"] == "Item"));
    assert!(!namespace["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["label"] == "a"));
    let diagnostics = model.rpc(
        "textDocument/diagnostic",
        json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(".typeql/view.lua"))}}),
    );
    assert_eq!(diagnostics["items"], json!([]));
    assert_eq!(module_executions(&model.0, "view"), 0);
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);
}

#[test]
fn saved_builtin_inspection_is_read_only_and_callable_aliases_keep_code_metadata() {
    use typeql_core::Engine;
    let provider = r#"
local ns=tq.namespace('CallableInspection')
local function add(left,right)
  right = right or 3
  return left+right
end
ns.add=add
ns.also_add=add
return true
"#;
    let view = r#"
local builtin=tq.Bool
error('inspection must never execute this file')
"#;
    let model = Model::new(&[("demo/model.lua", provider), (".typeql/view.lua", view)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let builtin = hover_type(&model, ".typeql/view.lua", view, "tq.Bool");
    assert_eq!(builtin.0, "Bool");
    assert!(builtin.1.starts_with("**dimension:**"), "{}", builtin.1);
    for retired in [
        "isin",
        "is_null",
        "is_not_null",
        "semantic_subtype",
        "in_",
        "not_in",
        "interface",
        "metrics",
        "storage_fields",
        "members",
        "operations",
        "descriptions",
    ] {
        assert!(
            !builtin.1.contains(&format!("`{retired}()`")),
            "{}",
            builtin.1
        );
    }
    assert_eq!(module_executions(&model.0, "view"), 0);
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);

    assert!(model.command(&["owner", "stop"]).status.success());
    let engine = Engine::open(model.0.join(".typeql/model.redb")).unwrap();
    let read_code = |name| {
        let export = engine
            .namespace_callables()
            .unwrap()
            .into_iter()
            .find(|entry| entry.namespace == "CallableInspection" && entry.name == name)
            .unwrap();
        serde_json::to_value(export.code).unwrap()
    };
    let original = read_code("add");
    assert_eq!(original["parameters"], json!(["left", "right"]));
    assert_eq!(original["fallbacks"], json!({"right":true}));
    assert_eq!(original, read_code("also_add"));
}

#[test]
fn editor_completion_groups_selected_nullable_metrics_and_excludes_disjoint_and_empty() {
    let source="\nlocal ns=tq.namespace('demo');tq.set_default_namespace(ns);tq.use(ns)\nns.User=tq.dimension{key=tq.Integer};ns.Bot=tq.dimension(ns.User);ns.Purchase=tq.dimension{key=tq.Integer}\nlocal User,Bot,Purchase=ns.User,ns.Bot,ns.Purchase\nUser:declare('common',tq.Number);Bot:declare('bot_only',tq.String);Purchase:declare('purchase_only',tq.String)\nlocal empty=tq.Empty\nif false then local a=User.common;local b=empty.common end\nreturn User\n";
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let reply = editor_at(
        &model,
        "textDocument/completion",
        "demo/model.lua",
        source,
        "local a=User.",
    );
    let items = reply["items"].as_array().unwrap();
    let common = items.iter().find(|item| item["label"] == "common").unwrap();
    let partial = items
        .iter()
        .find(|item| item["label"] == "bot_only")
        .unwrap();
    assert!(
        common["detail"].as_str().unwrap().contains(" · full · "),
        "{common}"
    );
    assert!(
        partial["detail"]
            .as_str()
            .unwrap()
            .contains(" · partial · "),
        "{partial}"
    );
    assert!(
        partial["detail"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("null"),
        "{partial}"
    );
    assert!(common["sortText"].as_str() < partial["sortText"].as_str());
    assert!(
        !items.iter().any(|item| item["label"] == "purchase_only"),
        "{reply}"
    );
    let reply = editor_at(
        &model,
        "textDocument/completion",
        "demo/model.lua",
        source,
        "local b=empty.",
    );
    for name in ["common", "bot_only", "purchase_only"] {
        assert!(
            !reply["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == name),
            "{reply}"
        );
    }
}

#[test]
fn editor_completion_reports_ambiguity_with_declarations_and_import_scope() {
    let source="\nlocal ns=tq.namespace('demo');ns.User=tq.dimension{key=tq.Integer};local User=ns.User\nUser:with_namespace(tq.namespace('left')):declare('same',tq.Number)\nUser:with_namespace(tq.namespace('right')):declare('same',tq.String)\ntq.use('left');tq.use('right')\nif false then local value=User.same end\nreturn User\n";
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let reply=model.rpc_response("textDocument/completion",json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))},"position":{"line":5,"character":"if false then local value=User.".len()}}));
    let error = &reply["error"];
    let path = typeql_lsp::platform::normalized(&model.0.join("demo/model.lua"));
    assert_eq!(
        error["message"],
        format!("ambiguous metric same: left.same ({path}:3), right.same ({path}:4)"),
        "{reply}"
    );
    let data = &error["data"];
    assert_eq!(data["kind"], "ambiguous_metric");
    assert_eq!(data["context"], "expression");
    let candidates = data["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    for (namespace, line) in [("left", 3), ("right", 4)] {
        let candidate = candidates
            .iter()
            .find(|candidate| candidate["namespace"] == namespace)
            .unwrap();
        assert_eq!(candidate["exported_name"], "same");
        assert_eq!(candidate["definition"]["line"], line);
        assert!(candidate["imported_in"]
            .as_str()
            .is_some_and(|path| path.ends_with("/demo/model.lua")));
    }
}

#[test]
fn saved_ast_arithmetic_and_method_results_use_current_cells_without_lua_or_writes() {
    let provider="local ns=tq.namespace('demo');ns.Item=tq.dimension{key=tq.Integer};local Item=ns.Item:with_namespace(ns);Item:declare('amount',tq.Number);Item:declare('label',tq.String);return true";
    let source="\ntq.use('demo')\nlocal Item=tq.namespace('demo').Item\nlocal doubled=Item.amount*2\nlocal negative=-doubled\nlocal lower=Item.label:lower()\nlocal a=doubled;local b=negative;local c=lower\n\nreturn Item\n";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", provider),
        ("demo/reader.lua", source),
    ]);
    let before = model.rebuild();
    assert_eq!(before["errors"], json!([]));
    let cell = named(&before, "demo", "amount");
    let snapshot = model.rpc("typeql/inspect", json!({"cell":cell}));
    for (needle, expected) in [
        ("a=doubled", "Number"),
        ("b=negative", "Number"),
        ("c=lower", "String"),
    ] {
        for _ in 0..2 {
            assert_eq!(
                hover_type(&model, "demo/reader.lua", source, needle).0,
                expected
            );
        }
    }
    assert_eq!(module_executions(&model.0, "demo.reader"), 1);
    assert_eq!(model.rpc("typeql/inspect", json!({"cell":cell})), snapshot);
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);
}

#[path = "support/provider_writes.rs"]
mod provider_writes;
#[path = "support/aggregates.rs"]
mod aggregates;
#[path = "support/dates.rs"]
mod dates;

#[path = "support/application.rs"]
mod application;
#[path = "support/dimension_products.rs"]
mod dimension_products;
#[path = "support/membership.rs"]
mod membership;
#[path = "support/projections.rs"]
mod projections;

#[path = "support/nil.rs"]
mod nil;

#[path = "support/case.rs"]
mod case;

#[test]
fn namespace_export_reexecution_replaces_own_candidates_and_updates_saved_consumers() {
    let provider = format!("{BASE}return true");
    let consumer="tq.use('demo');local Item=tq.namespace('demo').Item;local out=tq.namespace('out');Item:with_namespace(out).selected=Item.a;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", &provider),
        ("demo/consumer.lua", consumer),
    ]);
    let before = model.rebuild();
    assert_eq!(before["errors"], json!([]));
    let after = model.save(
        "demo/provider.lua",
        &provider.replace("declare('a',tq.Number)", "declare('a',tq.String)"),
    );
    assert_eq!(after["errors"], json!([]));
    assert!(
        !after["attempt"]["modules"]
            .as_array()
            .unwrap()
            .contains(&json!("demo.consumer")),
        "saved consumer must update without executing its Lua"
    );
    assert_ne!(named(&before, "demo", "a"), named(&after, "demo", "a"));
    assert_ne!(
        named(&before, "out", "selected"),
        named(&after, "out", "selected")
    );
}

#[test]
fn compound_metric_domains_publish_and_rebind_saved_consumers() {
    let provider = r#"

local ns=tq.namespace('raw')
ns.Items=tq.dimension{key=tq.Integer};ns.Archive=tq.dimension{key=tq.Integer};ns.Other=tq.dimension{key=tq.Integer}
local Items,Archive=ns.Items:with_namespace(ns),ns.Archive:with_namespace(ns)
Items:declare('raw_amount',tq.Number);Archive:declare('raw_amount',tq.Number)
ns.Combined=ns.Items|ns.Archive
local Combined=ns.Combined
Combined:with_namespace(ns).amount=Combined:case{{Combined:is(Items),Items.raw_amount},{Combined:is(Archive),Archive.raw_amount}}
return true
"#;
    let consumer="tq.use('raw');local Items=tq.namespace('raw').Items;local Archive=tq.namespace('raw').Archive;local Other=tq.namespace('raw').Other;local out=tq.namespace('out');Items:with_namespace(out).items=Items.amount*2;Archive:with_namespace(out).archive=Archive.amount*2;out.Wide=Items|Archive|Other;out.Wide:with_namespace(out).wide=out.Wide.amount;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let initial = model.rebuild();
    assert_eq!(initial["errors"], json!([]));
    named(&initial, "raw", "amount");
    named(&initial, "out", "items");
    named(&initial, "out", "archive");
    let widest = model.rpc(
        "typeql/inspect",
        json!({"cell":named(&initial,"out","wide")}),
    );
    assert_eq!(
        widest["result"]["value"]["Metric"]["properties"]["nullable"],
        true
    );
    let changed = model.save(
        "demo/provider.lua",
        &provider.replace("'raw_amount',tq.Number", "'raw_amount',tq.String"),
    );
    assert!(
        has_error(
            &changed,
            "literal type Number is incompatible with expected String"
        ),
        "{}",
        changed["errors"]
    );
    let repaired = model.save("demo/provider.lua", provider);
    assert_eq!(repaired["errors"], json!([]));
    assert_eq!(
        named(&initial, "raw", "amount"),
        named(&repaired, "raw", "amount")
    );
    assert_eq!(
        named(&initial, "out", "items"),
        named(&repaired, "out", "items")
    );
    let narrowed = model.save(
        "demo/provider.lua",
        &provider.replace("ns.Items|ns.Archive", "ns.Items"),
    );
    // The Archive branch is unreachable on Items, but its value is still
    // checked: Archive.raw_amount is not applicable to Items.
    crate::diagnostic_messages::assert_errors(
        &narrowed,
        &[
            "metric amount is not applicable to receiver domain",
            "selected metric is not applicable to receiver domain",
            "selected metric is not applicable to receiver domain",
        ],
    );
    let restored = model.save("demo/provider.lua", provider);
    assert_eq!(restored["errors"], json!([]));
    assert_eq!(
        named(&initial, "out", "archive"),
        named(&restored, "out", "archive")
    );
    let rejected = model.save(
        "demo/provider.lua",
        &provider.replace(
            "Archive:declare('raw_amount',tq.Number)",
            "Archive:declare('raw_amount',tq.Number|nil,{inverse=true})",
        ),
    );
    assert!(
        rejected["errors"].as_array().unwrap().iter().any(|error| {
            error["message"] == "invertible metric cannot return null on its domain"
        }),
        "{rejected}"
    );
    assert!(
        rejected["names"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row[0]["kind"] == "diagnostic"
                && row[0]["value"]["module"] == "demo.provider"),
        "declaration rejection must have an owning module"
    );
    let final_report = model.save("demo/provider.lua", provider);
    assert_eq!(final_report["errors"], json!([]));
    assert_eq!(
        named(&initial, "out", "archive"),
        named(&final_report, "out", "archive")
    );
    for report in [
        &changed,
        &repaired,
        &narrowed,
        &restored,
        &rejected,
        &final_report,
    ] {
        assert!(
            !report["attempt"]["modules"]
                .as_array()
                .unwrap()
                .contains(&json!("demo.consumer")),
            "consumer Lua must not run: {report}"
        );
    }
}

#[test]
fn direct_namespace_aliases_follow_saved_rebinding_without_consumer_lua() {
    let provider="local ns=tq.namespace('raw');ns.Item=tq.dimension{key=tq.Integer};local Row=ns.Item:with_namespace(ns);Row:declare('base',tq.Number);Row.a=Row.base+1;Row.independent=Row.base+1;return true";
    let consumer="local raw=tq.namespace('raw');local out=tq.namespace('out');local Item=raw.Item;local source=Item:with_namespace(raw);local target=Item:with_namespace(out);target.b=source.a;target.c=target.b;target.derived=source.a+0;target.independent=source.independent;tq.use('out',{only={'c'},rename={c='chosen'},prefix='p_'});target.result=Item.p_chosen+1;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let a = named(&first, "raw", "a");
    let alias = published_body(
        &model,
        model.rpc("typeql/inspect", json!({"cell":named(&first,"out","b")})),
    );
    assert!(
        alias["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|input| input["Cell"] == a),
        "{alias}"
    );
    for body in ["+2", "+3"] {
        let after = model.save(
            "demo/provider.lua",
            &provider.replace("Row.a=Row.base+1", &format!("Row.a=Row.base{body}")),
        );
        assert_eq!(after["errors"], json!([]));
        assert_ne!(named(&after, "raw", "a"), a);
        for name in ["b", "c", "derived", "result"] {
            assert_ne!(
                named(&after, "out", name),
                named(&first, "out", name),
                "stale alias {name}"
            );
        }
        assert_eq!(
            named(&after, "out", "independent"),
            named(&first, "out", "independent")
        );
        let alias = published_body(
            &model,
            model.rpc("typeql/inspect", json!({"cell":named(&after,"out","b")})),
        );
        assert!(
            alias["formula"]["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|input| input["Cell"] == named(&after, "raw", "a")),
            "{alias}"
        );
        assert!(
            !after["attempt"]["modules"]
                .as_array()
                .unwrap()
                .contains(&json!("demo.consumer")),
            "{after}"
        );
    }
    let converged = model.save("demo/provider.lua", provider);
    assert_eq!(converged["errors"], json!([]));
    let rewired = consumer.replace("target.b=source.a", "target.b=source.independent");
    let same = model.save("demo/consumer.lua", &rewired);
    assert_eq!(same["errors"], json!([]));
    let alias = named(&same, "out", "b");
    let unrelated = model.save(
        "demo/provider.lua",
        &provider.replace("Row.a=Row.base+1", "Row.a=Row.base+4"),
    );
    assert_eq!(unrelated["errors"], json!([]));
    assert_eq!(named(&unrelated, "out", "b"), alias);
    let selected = model.save(
        "demo/provider.lua",
        &provider.replace("Row.independent=Row.base+1", "Row.independent=Row.base+5"),
    );
    assert_eq!(selected["errors"], json!([]));
    assert_ne!(named(&selected, "out", "b"), alias);
    assert_ne!(named(&selected, "out", "c"), named(&same, "out", "c"));
    assert_eq!(module_executions(&model.0, "demo.consumer"), 2);
}

#[test]
fn direct_alias_deletion_error_and_cycle_repair_preserve_independent_cells_and_metadata() {
    let provider="local ns=tq.namespace('raw');ns.Item=tq.dimension{key=tq.Integer};local Row=ns.Item:with_namespace(ns);Row:declare('base',tq.Number);Row.a=Row.base+1;Row.independent=Row.base+1;return true";
    let consumer="

local raw=tq.namespace('raw');local out=tq.namespace('out');local source=raw.Item:with_namespace(raw);local target=raw.Item:with_namespace(out)
--- Alias B documentation.
target.b=source.a
--- Alias C documentation.
target.c=target.b
target.independent=source.independent
target.derived=source.a+0
tq.use('out',{only={'c'}})
target.applied=raw.Item.c
return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let independent = named(&first, "out", "independent");
    for body in [
        "",
        "Row.a=Row.base+'bad'",
        "Row.a=ns.Item:with_namespace(tq.namespace('out')).b",
        "Row.a=Row.a",
    ] {
        let broken = model.save(
            "demo/provider.lua",
            &provider.replace("Row.a=Row.base+1", body),
        );
        assert!(!broken["errors"].as_array().unwrap().is_empty(), "{broken}");
        let b = model.rpc("typeql/inspect", json!({"cell":named(&broken,"out","b")}));
        let applied = model.rpc(
            "typeql/inspect",
            json!({"cell":named(&broken,"out","applied")}),
        );
        assert_eq!(
            applied["result"]["value"]["Error"]["message"],
            b["result"]["value"]["Error"]["message"],
            "{applied}"
        );
        assert_eq!(named(&broken, "out", "independent"), independent);
        if body.contains("out") || body == "Row.a=Row.a" {
            let cause = if body == "Row.a=Row.a" {
                "cyclic metric names: raw.a -> raw.a"
            } else {
                "cyclic metric names: out.b -> raw.a -> out.b"
            };
            cycle_names(
                &broken,
                &["raw.a", "out.b", "out.c", "out.derived", "out.applied"],
                cause,
            );
        }
        let repaired = model.save("demo/provider.lua", provider);
        assert_eq!(repaired["errors"], json!([]));
        for name in ["b", "c"] {
            assert_eq!(named(&repaired, "out", name), named(&first, "out", name));
            let row = repaired["names"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| {
                    row[0] == "out"
                        && row[1]
                            .as_str()
                            .is_some_and(|key| key.split('\0').next() == Some(name))
                })
                .unwrap();
            assert_eq!(
                row[2]["metadata"]["doc"],
                format!("Alias {} documentation.", name.to_uppercase())
            );
            assert!(row[2]["metadata"]["definition"]["path"]
                .as_str()
                .unwrap()
                .ends_with("demo/consumer.lua"));
        }
    }
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}

#[test]
fn memo_returned_actual_namespace_reference_keeps_its_source_after_replay() {
    let provider="local ns=tq.namespace('raw');ns.Item=tq.dimension{key=tq.Integer};(ns.Item):with_namespace(ns):declare('base',tq.Number);tq.use('raw');ns.Item:with_namespace(ns).a=ns.Item.base+1;return true";
    let factory="tq.namespace('fixture_factory').build=function() local raw=tq.namespace('raw');return raw.Item:with_namespace(raw).a end";
    let consumer="local marker=1;local raw=tq.namespace('raw');raw.Item:with_namespace(tq.namespace('out')).alias=tq.use('fixture_factory').build();return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", provider),
        ("demo/reference.lua", factory),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let alias = published_body(
        &model,
        model.rpc(
            "typeql/inspect",
            json!({"cell":named(&first,"out","alias")}),
        ),
    );
    assert!(
        alias["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["Cell"] == named(&first, "raw", "a")),
        "{alias}"
    );
    let second = model.save("demo/provider.lua", &provider.replace("+1", "+2"));
    assert_eq!(second["errors"], json!([]));
    let alias = published_body(
        &model,
        model.rpc(
            "typeql/inspect",
            json!({"cell":named(&second,"out","alias")}),
        ),
    );
    assert!(
        alias["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["Cell"] == named(&second, "raw", "a")),
        "{alias}"
    );
    let replay = model.save(
        "demo/consumer.lua",
        &consumer.replace("marker=1", "marker=2"),
    );
    assert_eq!(replay["errors"], json!([]));
    assert_eq!(constructor_executions(&model.0), 1);
    let third = model.save("demo/provider.lua", &provider.replace("+1", "+3"));
    assert_eq!(third["errors"], json!([]));
    let alias = published_body(
        &model,
        model.rpc(
            "typeql/inspect",
            json!({"cell":named(&third,"out","alias")}),
        ),
    );
    assert!(
        alias["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["Cell"] == named(&third, "raw", "a")),
        "{alias}"
    );
    assert_eq!(constructor_executions(&model.0), 1);
    let missing = model.save(
        "demo/provider.lua",
        &provider.replace("ns.Item:with_namespace(ns).a=ns.Item.base+1;", ""),
    );
    assert!(has_error(&missing, "no metric a"));
    assert!(missing["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row[0]["kind"] == "diagnostic"
            && row[2]["metadata"]["scope"] == "out"
            && row[2]["metadata"]["name"] == "alias"));
}

#[test]
fn failed_module_before_late_use_keeps_its_cause_after_owner_reopen() {
    let valid = format!("{BASE}Item:with_namespace(ns).total=Item.a+1;tq.use('demo');return true");
    let model = Model::new(&[
        ("demo/model.lua", &valid),
        (
            "demo/independent.lua",
            "local ns=tq.namespace('healthy');ns.Item=tq.dimension{key=tq.Integer};return true",
        ),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let broken = valid.replace(
        "tq.use('demo')",
        "error('before late import');tq.use('demo')",
    );
    let report = model.save("demo/model.lua", &broken);
    assert!(has_error(&report, "before late import"), "{report}");
    assert_eq!(module_executions(&model.0, "demo.model"), 2);
    let stopped = model.command(&["owner", "stop"]);
    assert!(
        stopped.status.success(),
        "{}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    let cold = model.rebuild();
    assert!(has_error(&cold, "before late import"), "{cold}");
    assert_eq!(cold["revision"], report["revision"], "{cold}");
    assert_eq!(
        module_executions(&model.0, "demo.model"),
        2,
        "cold read replayed failed Lua"
    );
    named(&cold, "healthy", "Item");
    fs::write(model.0.join("demo/model.lua"), &valid).unwrap();
    let repaired = model.rebuild();
    assert_eq!(repaired["errors"], json!([]));
    assert_eq!(
        module_executions(&model.0, "demo.model"),
        3,
        "repair must execute once"
    );
    named(&repaired, "healthy", "Item");
}

#[test]
fn namespace_include_refreshes_saved_reads_after_exports_and_dependencies_change() {
    let provider="local core=tq.namespace('core');core.Row=tq.dimension{key=tq.Integer};local first=tq.namespace('first');local second=tq.namespace('second');(core.Row):with_namespace(first):declare('one',tq.Number);(core.Row):with_namespace(second):declare('two',tq.Number);return true";
    let bridge =
        "local report=tq.namespace('report');report:include(tq.namespace('first'));return true";
    let consumer="tq.use('report');local Row=tq.namespace('core').Row;local out=tq.namespace('out');Row:with_namespace(out).one=Row.one;Row:with_namespace(out).two=Row.two;Row:with_namespace(out).three=Row.three;return true";
    let model = Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/provider.lua", provider),
        ("demo/bridge.lua", bridge),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(
        messages(&first["errors"]).collect::<Vec<_>>(),
        ["no metric three", "no metric two"],
        "{first}"
    );
    let expanded = model.save(
        "demo/provider.lua",
        &provider.replace(
            "return true",
            "core.Row:with_namespace(first).two=core.Row:with_namespace(second).two;return true",
        ),
    );
    assert!(has_error(&expanded, "no metric three"), "{expanded}");
    assert_ne!(named(&first, "out", "two"), named(&expanded, "out", "two"));
    let switched = model.save("demo/bridge.lua", &bridge.replace("'first'", "'second'"));
    assert_eq!(
        messages(&switched["errors"]).collect::<Vec<_>>(),
        ["no metric one", "no metric three"],
        "{switched}"
    );
    assert_ne!(
        named(&expanded, "out", "two"),
        named(&switched, "out", "two")
    );
    let selected = published_body(
        &model,
        model.rpc(
            "typeql/inspect",
            json!({"cell":named(&switched,"out","two")}),
        ),
    );
    assert!(
        selected["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["Cell"] == named(&switched, "second", "two")),
        "{selected}"
    );
    let grown=model.save("demo/provider.lua",&provider.replace("return true","core.Row:with_namespace(second).three=core.Row:with_namespace(second).two+3;return true"));
    assert!(has_error(&grown, "no metric one"), "{grown}");
    assert_ne!(
        named(&switched, "out", "three"),
        named(&grown, "out", "three")
    );
    let changed=model.save("demo/provider.lua",&provider.replace("(core.Row):with_namespace(second):declare('two',tq.Number)","(core.Row):with_namespace(second):declare('two',tq.String)").replace("return true","core.Row:with_namespace(second).three=core.Row:with_namespace(second).two;return true"));
    let alias = published_body(
        &model,
        model.rpc(
            "typeql/inspect",
            json!({"cell":named(&changed,"second","three")}),
        ),
    );
    assert!(
        alias["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["Cell"] == named(&changed, "second", "two")),
        "{alias}"
    );
    assert_ne!(named(&grown, "out", "two"), named(&changed, "out", "two"));
    for (report, module) in [
        (&expanded, "demo.provider"),
        (&switched, "demo.bridge"),
        (&grown, "demo.provider"),
        (&changed, "demo.provider"),
    ] {
        assert_eq!(
            report["attempt"]["modules_executed"], 1,
            "{}",
            report["attempt"]
        );
        assert_eq!(report["attempt"]["modules"], json!([module]));
        assert_eq!(named(report, "core", "Row"), named(&first, "core", "Row"));
    }
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}

#[test]
fn saved_namespace_objects_share_structural_cells_without_a_lua_catalog_read() {
    let source = r#"
local first = tq.namespace('first')
local second = tq.namespace('second')
first.Code = tq.String
second.Code = tq.String
second.Alias = first.Code
first:with_fields_in(first).Product = tq.product{code=tq.String,time=tq.Time}
second:with_fields_in(second).Product = tq.product{time=tq.Time,code=tq.String}
first.A = tq.dimension{key=tq.Integer}
first.B = tq.dimension{key=tq.Integer}
second.Combined = first.A | first.B
second.Expanded = second.Combined | first.A
return first.Product
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let cell = |namespace, name| named(&report, namespace, name);
    assert_eq!(cell("first", "Code"), cell("second", "Code"));
    assert_eq!(cell("first", "Code"), cell("second", "Alias"));
    assert_eq!(cell("first", "Product"), cell("second", "Product"));
    assert_ne!(cell("first", "A"), cell("first", "B"));
    let inspect = |id| model.rpc("typeql/inspect", json!({"cell":id}));
    let product = inspect(cell("first", "Product"));
    assert!(product["users"].as_array().unwrap().iter().any(|user| {
        user["Name"]["key"]
            == json!({"kind":"object","value":{"namespace":"first","name":"Product"}})
    }));
    let combined = inspect(cell("second", "Combined"));
    let expanded = inspect(cell("second", "Expanded"));
    assert_eq!(combined["result"]["type"], expanded["result"]["type"]);
    let unchanged = model.rebuild();
    assert_eq!(unchanged["attempt"]["modules_executed"], 0);
    assert_eq!(unchanged["attempt"]["new_cells"], 0);
}

#[test]
fn factory_symbolic_arguments_keep_wrapper_identity_and_view_on_replay() {
    let provider = r#"
local ns=tq.namespace('FactorySymbols')
ns.Item=tq.dimension{key=tq.Integer}
ns.pick=function(x,y) return rawequal(x,y),y,{again=y} end
ns.wrap=function(x,n)
  local a=x:with_namespace(n)
  return {a=a},x:with_namespace(n),a
end
return true
"#;
    let caller = r#"
local ns=tq.use('FactorySymbols')
local item=ns.Item
local a=item:with_namespace(ns)
local b=item:with_namespace(ns)
local c=item:with_namespace(tq.namespace('FactoryOther'))
assert(not rawequal(a,b))
local function verify(x,y)
  local same,result,t=ns.pick(x,y)
  assert(same==rawequal(x,y))
  assert(rawequal(result,y) and rawequal(t.again,y))
end
verify(a,b)
verify(a,a)
verify(a,c)
local nested,other,alias=ns.wrap(item,ns)
assert(rawequal(nested.a,alias) and not rawequal(other,alias))
return true
"#;
    let model = Model::new(&[("demo/model.lua", caller), ("demo/provider.lua", provider)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    let second = model.save("demo/model.lua", &format!("local marker=1\n{caller}"));
    assert_eq!(second["errors"], json!([]), "{second}");
    // Two pairs of distinct wrappers and the fresh outputs can replay.
    assert_eq!(second["attempt"]["memo_hits"], 3, "{second}");
}

#[test]
fn factory_table_inputs_preserve_mutation_and_identity_without_expanding_shared_paths() {
    let provider = r#"
local ns=tq.namespace('FactoryTables')
ns.touch=function(x)
  x.hits=(x.hits or 0)+1
  return x, {same=x}
end
ns.same=function(a,b) return rawequal(a,b) end
ns.is_shared=function(x) return rawequal(x.left,x.right) end
local captured={}
captured.self=captured
ns.snapshot=function() return captured, {same=captured}, nil, captured end
return true
"#;
    let caller = r#"
local ns=tq.use('FactoryTables')
for _=1,2 do
  local x={}
  local a,b=ns.touch(x)
  assert(x.hits==1 and rawequal(x,a) and rawequal(x,b.same))
end
local t={}
assert(not ns.same({},{}))
assert(ns.same(t,t))
assert(not ns.is_shared({left={},right={}}))
assert(ns.is_shared({left=t,right=t}))
local tree={}
for _=1,64 do tree={left=tree,right=tree} end
assert(ns.is_shared(tree))
local cycle={}
cycle.left,cycle.right=cycle,cycle
assert(ns.is_shared(cycle))
local a,b,c,d=ns.snapshot()
assert(rawequal(a,a.self) and rawequal(a,b.same) and c==nil and rawequal(a,d))
assert(a.changed==nil)
a.changed=true
return true
"#;
    let model = Model::new(&[("demo/model.lua", caller), ("demo/provider.lua", provider)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    let second = model.save("demo/model.lua", &format!("local marker=1\n{caller}"));
    assert_eq!(second["errors"], json!([]), "{second}");
    // Only the zero-argument snapshot can be replayed.
    assert_eq!(second["attempt"]["memo_hits"], 1, "{second}");
}

#[test]
fn saved_namespace_functions_remain_callable_and_reuse_memo() {
    let provider = r#"
local ns=tq.namespace('Functions')
local function add(value)
  return value+1
end
ns.add=add
ns.also_add=add
return true
"#;
    let root = r#"

local ns=tq.namespace('Functions')
assert(ns.add(3)==4)
assert(type(ns.also_add)=='function')
return true
"#;
    let model = Model::new(&[("demo/model.lua", root), ("demo/provider.lua", provider)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    assert_eq!(constructor_executions(&model.0), 1);
    let second = model.save(
        "demo/model.lua",
        &root.replace("return true", "return false"),
    );
    assert_eq!(second["errors"], json!([]), "{second}");
    assert_eq!(second["attempt"]["memo_hits"], 1, "{second}");
    assert_eq!(constructor_executions(&model.0), 1);
}

#[test]
fn a_detached_member_is_not_a_method_even_with_the_original_receiver() {
    let base = "local n=tq.namespace('v') local D=tq.dimension{key=tq.Integer} n.D=D";
    let valid = format!("{base}\nreturn D:with_namespace(n)");
    let model = Model::new(&[("demo/model.lua", &valid)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    for call in ["local f=D.with_namespace return f(D,n)", "return D.with_namespace(D,n)"] {
        let source = format!("{base}\n{call}");
        let report = model.save("demo/model.lua", &source);
        assert!(report["errors"].as_array().is_some_and(|e| !e.is_empty()), "{report}");
    }
    let repaired = model.save("demo/model.lua", &valid);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
}

#[test]
fn syntax_markers_survive_local_environments_and_shadowing() {
    let source = r#"
local function read()
    local t={42} local _ENV={} return t[1]
end
assert(read()==42)
local function shadow()
    local __typeql_index=function() return 7 end return ({42})[1]
end
assert(shadow()==42)
local n=tq.namespace('read')
tq.set_default_namespace(n)
local A=tq.dimension{key=tq.Integer}
n.A=A
local P=A*A
n.P=P
local function project(x)
    local __typeql_dot, __typeql_index, __tq_read0 = false,false,false
    local _ENV = {}
    return x[1]
end
P.first=project(P)
return P -- EOF"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let dynamic = source.replace("return x[1]", "local i=1 return x[i]");
    let report = model.save("demo/model.lua", &dynamic);
    let line = dynamic.lines().position(|line| line.contains("return x[i]")).unwrap() + 1;
    let error = &report["errors"][0];
    assert!(error["message"].as_str().unwrap().contains("cannot be indexed by a number"), "{report}");
    assert_eq!(error["line"], line, "{report}");
    assert!(error["path"].as_str().unwrap().ends_with("/demo/model.lua"), "{report}");
}

#[test]
fn syntax_markers_keep_the_native_chunk_local_limit() {
    for count in [199, 200, 201] {
        let names = (1..=count).map(|i| format!("v{i}")).collect::<Vec<_>>().join(",");
        let source = format!("local {names} = {{answer={{42}}}}\nassert(v1.answer[1]==42) -- EOF");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        if count <= 200 {
            assert_eq!(report["errors"], json!([]), "{count}: {report}");
        } else {
            assert!(report["errors"].to_string().contains("too many local variables"), "{report}");
        }
    }
}

#[test]
fn syntax_markers_are_isolated_from_module_libraries() {
    let source = r#"
assert(rawget(_G,'__typeql_dot')==nil and rawget(_G,'__typeql_index')==nil)
assert(rawget(string,'\0typeql.syntax.index')==nil)
assert(('hello'):sub(2)=='ello' and ('hello').unknown==nil)
assert(string['\0typeql.syntax.dot']==nil and string['\0typeql.syntax.index']==nil)
string['\0typeql.syntax.dot']=false
string['\0typeql.syntax.index']=false
__typeql_dot=false
__typeql_index=false
local calls=0
local t={{n=1}}
function t.touch() calls=calls+1 end
local f=t.touch
f()
t.touch()
local a=t
t[1].n=t[1].n+1
assert(calls==2 and a[1].n==2)
return true"#;
    let report = Model::new(&[("demo/a.lua", source), ("demo/b.lua", source)]).rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
}

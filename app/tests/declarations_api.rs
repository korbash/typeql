//! Active file-scope/namespace acceptance against the matching executable.
#[path = "support/cell_path.rs"]
mod cell_path;
#[path = "../../core/tests/reference/mod.rs"]
mod reference;
#[path = "support/base_key.rs"]
mod base_key;
#[path = "support/catalog_when.rs"]
mod catalog_when;
#[path = "support/dimension_case.rs"]
mod dimension_case;
#[path = "support/expected_objects.rs"]
mod expected_objects;
#[path = "support/from_sets.rs"]
mod from_sets;
#[path = "support/guarantee.rs"]
mod guarantee;
#[path = "identity_rows.rs"]
mod identity_rows;
#[path = "support/identity_image.rs"]
mod identity_image;
#[path = "support/system_id.rs"]
mod system_id;
#[path = "support/independent_bases.rs"]
mod independent_bases;
#[path = "support/inverse_rules.rs"]
mod inverse_rules;
#[path = "support/mixed_inverse.rs"]
mod mixed_inverse;
#[path = "support/module_diagnostics.rs"]
mod module_diagnostics;
#[path = "support/physical_bindings.rs"]
mod physical_bindings;
#[path = "support/planner_rules.rs"]
mod planner_rules;
#[path = "support/recovered_values.rs"]
mod recovered_values;
#[path = "support/recovery_derivation.rs"]
mod recovery_derivation;
#[path = "support/recovery_rebuild.rs"]
mod recovery_rebuild;
#[path = "support/row_keys.rs"]
mod row_keys;
#[path = "support/saved_lua_contracts.rs"]
mod saved_lua_contracts;
#[path = "support/saved_types.rs"]
mod saved_types;
#[path = "../examples/support/sql.rs"]
pub(crate) mod sql_execution;
#[path = "support/tables.rs"]
mod tables;
#[path = "support/types_sql.rs"]
mod types_sql;
use crate::diagnostic_messages::{assert_errors, has_error, messages};
use crate::executions::{constructor_executions, module_executions};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
/// A new publication must invalidate the old preview, even for equivalent SQL.
fn assert_same_recompiled_query(
    mut original: Value,
    initial: &Value,
    compiled: &Value,
    rebuilt: &Value,
) {
    let before = initial["revision"].as_u64().unwrap();
    let after = rebuilt["revision"].as_u64().unwrap();
    assert!(after > before);
    assert_eq!(original["version"], before);
    assert_eq!(compiled["version"], after);
    original["version"] = json!(after);
    assert_eq!(original, *compiled);
}

struct Model(PathBuf);
impl Model {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("typeql-file-scope-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk}).to_string(),
        )
        .unwrap();
        for (path, source) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
        if files.iter().any(|(_, source)| source.contains("tq.use('probe_cube')")) {
            fs::write(root.join("cube.lua"), include_str!("../../spec/probes/shared/cube.lua")).unwrap();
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
    fn check(&self) -> Value {
        let output = self.command(&["check"]);
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)))
    }
    fn rpc(&self, method: &str, params: Value) -> Value {
        let reply = self.rpc_reply(method, params);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }
    /// The whole JSON-RPC reply, including an error.
    fn rpc_reply(&self, method: &str, params: Value) -> Value {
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
    fn raw(&self, source: &str) -> Output {
        fs::create_dir_all(self.0.join(".typeql")).unwrap();
        fs::write(self.0.join(".typeql/script.lua"), source).unwrap();
        self.command(&["--run", ".typeql/script.lua"])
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

/// The saved cells of logical names whose key starts with `prefix`.
fn logical_cells(model: &Model, prefix: &str) -> std::collections::BTreeMap<String, Value> {
    let report = model.rpc("typeql/rebuildReport", json!({}));
    report["cells"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|members| members.as_object().unwrap().iter())
        .filter(|(key, _)| key.starts_with(prefix))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn metric(report: &Value, namespace: &str, name: &str) -> String {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row[0] == namespace
                && row[1]
                    .as_str()
                    .is_some_and(|key| key.split('\0').next() == Some(name))
                && row[1].as_str().unwrap().contains('\0')
        })
        .unwrap_or_else(|| panic!("missing {namespace}.{name}: {report}"))[2]["cell"]
        .as_str()
        .unwrap()
        .into()
}
const SETUP:&str="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);";
#[test]
fn d1_named_bases_are_independent_and_computed_formulas_share() {
    let source=format!("{SETUP}Item:declare('a',tq.Number);Item:declare('b',tq.Number);Item.one=Item.a+1;Item.two=Item.a+1;return true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    assert_ne!(metric(&report, "core", "a"), metric(&report, "core", "b"));
    assert_eq!(
        metric(&report, "core", "one"),
        metric(&report, "core", "two")
    );
    for removed in ["metric", "import", "result"] {
        let report = model.save(
            "demo/model.lua",
            &format!("{SETUP}local removed=tq.{removed};return true"),
        );
        assert_eq!(report["errors"].as_array().unwrap().len(), 1);
        assert_eq!(
            report["errors"][0]["message"],
            format!("tq.{removed} is not part of the API")
        );
    }
}
#[test]
fn d2_file_namespaces_defaults_and_definition_file() {
    let helper="local ns=tq.namespace('helper');tq.set_default_namespace(ns);ns.build=function(Item) Item:declare('from_helper',tq.Number) end";
    let source=format!("{SETUP}local first=tq.file_namespace('output');assert(first==tq.file_namespace('output'));assert(first~=tq.file_namespace('storage'));tq.use('helper').build(Item);Item:declare('own',tq.Number);return true");
    let report = Model::new(&[("demo/model.lua", &source), ("demo/helper.lua", helper)]).rebuild();
    assert_eq!(report["errors"], json!([]));
    metric(&report, "helper", "from_helper");
    metric(&report, "core", "own");
    let bad = format!("{SETUP}tq.set_default_namespace(ns);return true");
    let report = Model::new(&[("demo/model.lua", &bad)]).rebuild();
    assert!(
        has_error(
            &report,
            "the default namespace of demo/model.lua is already set at line 1; tq.set_default_namespace is called once per file"
        ),
        "{report}"
    );
}
#[test]
fn d3_use_options_only_transform_metrics_and_include_is_explicit() {
    let provider="local ns=tq.namespace('core');ns.user=tq.dimension{key=tq.Integer};ns.purchase=tq.dimension{key=tq.Integer};ns.purchase:with_namespace(ns):declare('user',ns.user);ns.purchase:with_namespace(ns):declare('unused',tq.Number);return true";
    for (options, visible) in [
        ("only={'user'}", "user"),
        ("hide={'unused'}", "user"),
        ("rename={user='buyer'}", "buyer"),
        ("prefix='pre_'", "pre_user"),
        ("suffix='_suf'", "user_suf"),
    ] {
        let source=format!("local ns=tq.use('core',{{{options}}});assert(ns.user and ns.purchase);local selected=ns.purchase.{visible};local view=ns:only{{'user'}}:rename{{user='buyer'}};local out=tq.namespace('out');out:include(view);tq.use(out);ns.purchase:with_namespace(out).copy=ns.purchase.buyer;ns.purchase:with_namespace(out).selected=selected;return true");
        let report =
            Model::new(&[("demo/model.lua", &source), ("demo/provider.lua", provider)]).rebuild();
        assert_eq!(report["errors"], json!([]));
        metric(&report, "out", "copy");
    }
    let hidden="local ns=tq.use('core',{hide={'user'}});assert(ns.user and ns.purchase);local out=tq.namespace('out');ns.purchase:with_namespace(out).hidden=ns.purchase.user;return true";
    let report =
        Model::new(&[("demo/model.lua", hidden), ("demo/provider.lua", provider)]).rebuild();
    assert!(has_error(&report, "no metric user"));
    let bridge = "tq.use('core');tq.namespace('bridge');return true";
    let source = hidden.replace(
        "tq.use('core',{hide={'user'}})",
        "tq.namespace('core');tq.use('bridge')",
    );
    let report = Model::new(&[
        ("demo/model.lua", &source),
        ("demo/provider.lua", provider),
        ("demo/bridge.lua", bridge),
    ])
    .rebuild();
    assert!(has_error(&report, "no metric user"));
}
#[test]
fn d4_qualified_receivers_and_file_top_level_contract() {
    let source="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Integer};local qualified=ns.Item:with_namespace(ns);ns.Alias=qualified;qualified:declare('a',tq.Number);qualified.total=qualified.a+1;return true";
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    metric(&report, "core", "total");
    let rows = report["names"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .find(|r| r[0] == "core" && r[1] == "Item")
            .unwrap()[2]["cell"],
        rows.iter()
            .find(|r| r[0] == "core" && r[1] == "Alias")
            .unwrap()[2]["cell"]
    );
    let bad="local function f() tq.set_default_namespace(tq.namespace('core')) end;f();return true";
    let report = Model::new(&[("demo/model.lua", bad)]).rebuild();
    assert!(
        has_error(
            &report,
            "tq.set_default_namespace must be called at file top level"
        ),
        "{report}"
    );
}
#[test]
fn d8_exact_publication_duplicates_and_owner_replacement() {
    let source = format!("{SETUP}Item:declare('a',tq.Number);Item.total=Item.a+1;return true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let old = metric(&first, "core", "total");
    let next = model.save("demo/model.lua", &source.replace("Item.a+1", "Item.a+2"));
    assert_eq!(next["errors"], json!([]));
    assert_ne!(old, metric(&next, "core", "total"));
    for (suffix, message) in [
        ("Item:declare('a',tq.Number)", "duplicate export core.a"),
        ("ns.Item=ns.Item", "duplicate export core.Item"),
    ] {
        let report = model.save(
            "demo/model.lua",
            &source.replace("return true", &format!("{suffix};return true")),
        );
        assert!(has_error(&report, message), "{report}");
    }
}
#[test]
fn d10_removed_map_and_anonymous_declaration_paths_are_rejected() {
    for source in [
        "tq.use('core',{map=function(n)return n end})",
        "tq.metric(tq.Number,tq.Number)",
        "tq.import('core','Item')",
        "tq.result('x',{})",
    ] {
        let report = Model::new(&[("demo/model.lua", source)]).rebuild();
        assert!(
            !report["errors"].as_array().unwrap().is_empty(),
            "{source}: {report}"
        );
    }
}

#[test]
fn d8_memo_cannot_republish_the_same_exact_key() {
    let helper="local ns=tq.namespace('shared');tq.set_default_namespace(ns);ns.build=function(Item) return Item:declare('a',tq.Number) end";
    let source = format!("{SETUP}local f=tq.use('shared').build;f(Item);f(Item);return true");
    let report = Model::new(&[("demo/model.lua", &source), ("demo/factory.lua", helper)]).rebuild();
    assert!(
        has_error(&report, "duplicate export shared.a"),
        "{}",
        report["errors"]
    );
}
#[test]
fn d8_alias_dependency_retargets_without_consumer_lua() {
    let provider="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Integer};local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);Item:declare('a',tq.Number);Item.base=Item.a+1;return true";
    let consumer="local ns=tq.use('core');local out=tq.namespace('out');ns.Item:with_namespace(out).alias=ns.Item.base;return true";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let old = metric(&first, "out", "alias");
    let next = model.save(
        "demo/provider.lua",
        &provider.replace("Item.a+1", "Item.a+2"),
    );
    assert_eq!(next["errors"], json!([]));
    assert_ne!(old, metric(&next, "out", "alias"));
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}

#[test]
fn d2_default_and_file_namespace_do_not_import_and_use_covers_the_file() {
    let no_import = SETUP.replace("tq.use(ns);", "");
    let report = Model::new(&[(
        "demo/model.lua",
        &format!("{no_import}Item:declare('a',tq.Number);Item.total=Item.a+1;return true"),
    )])
    .rebuild();
    assert!(has_error(&report, "no metric a"));
    for (index, source) in [
        format!("{SETUP}Item:declare('a',tq.Number);Item.total=Item.a+1;return true"),
        format!(
            "{no_import}Item:declare('a',tq.Number);Item.total=Item.a+1;tq.use(ns);return true"
        ),
    ]
    .iter()
    .enumerate()
    {
        let report = Model::new(&[("demo/model.lua", source)]).rebuild();
        assert_eq!(report["errors"], json!([]), "late use {index}");
    }
    let source=format!("{SETUP}local out=tq.file_namespace('output');Item:with_namespace(out).hidden=1;Item.total=Item.hidden;return true");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert!(has_error(&report, "no metric hidden"));
}
#[test]
fn d8_rejected_narrow_publication_leaves_the_wide_declaration_unchanged() {
    let source = format!("{SETUP}Item:declare('email',tq.String);return true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let original = metric(&first, "core", "email");
    let extended = source.replace(
        "return true",
        "ns.Bot=tq.dimension(Item);ns.Bot.email='bot';return true",
    );
    let next = model.save("demo/model.lua", &extended);
    assert!(has_error(
        &next,
        "incompatible metric domains core.email: nested domains are not proved disjoint"
    ));
    let emails = next["names"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row[0] == "core"
                && row[1]
                    .as_str()
                    .is_some_and(|name| name.starts_with("email\0"))
        })
        .collect::<Vec<_>>();
    assert_eq!(emails.len(), 2);
    assert!(emails.iter().any(|row| row[2]["cell"] == original));
}
#[test]
fn c4_original_error_and_namespace_diagnostics_disappear_after_repair() {
    let provider="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Integer};local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);Item:declare('a',tq.String);Item.base=Item.a+1;return true";
    let consumer="local ns=tq.use('core');local out=tq.namespace('out');ns.Item:with_namespace(out).alias=ns.Item.base;return true";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let bad = model.rebuild();
    assert!(!bad["errors"].as_array().unwrap().is_empty());
    let base = model.rpc("typeql/inspect", json!({"cell":metric(&bad,"core","base")}));
    let alias = model.rpc("typeql/inspect", json!({"cell":metric(&bad,"out","alias")}));
    assert_eq!(
        base["result"]["value"]["Error"]["message"],
        alias["result"]["value"]["Error"]["message"]
    );
    assert!(base["result"]["value"]["Error"]["message"].is_string());
    let fixed = model.save(
        "demo/provider.lua",
        &provider.replace("'a',tq.String", "'a',tq.Number"),
    );
    assert_eq!(fixed["errors"], json!([]));
    assert!(!fixed["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row[0]["kind"] == "diagnostic"
            && matches!(
                row[0]["value"]["module"].as_str(),
                Some("demo.provider" | "demo.consumer")
            )));
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}

#[test]
fn builtin_unit_accepts_receiver_publication() {
    let source="local ns=tq.namespace('totals');tq.Unit:with_namespace(ns).value=1;return true";
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let value = model.rpc(
        "typeql/inspect",
        json!({"cell":metric(&report,"totals","value")}),
    );
    assert_eq!(
        value["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Builtin":"Unit"}}),
        "{value}"
    );
}

#[test]
fn typed_literals_keep_their_saved_carrier_and_sql_representation() {
    let source = r#"

local out=tq.Unit:with_namespace(tq.namespace('typed_outputs'))
local stamp=tq.value(tq.Time,'2026-06-01')
out.stamp=stamp
out.day=tq.value(tq.Day,'2026-06-01')
out.text='2026-06-01'
out.same=out.stamp:eq(tq.value(tq.Time,'2026-06-01T00:00:00.000+00:00'))
out.same_day=out.stamp:eq(tq.value(tq.Day,'2026-06-01'))
out.named=out.stamp:eq(out.day:as_type(tq.Time))
out.classification=out:case{{out.stamp:is(tq.value(tq.Time,'2026-06-01T00:00:00Z')),'match'},default='other'}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let inspect = |name| {
        model.rpc(
            "typeql/inspect",
            json!({"cell":metric(&report,"typed_outputs",name)}),
        )
    };
    assert_eq!(
        inspect("stamp")["result"]["type"]["Metric"]["result"],
        json!({"Base":{"Builtin":"Time"}})
    );
    assert_eq!(
        inspect("text")["result"]["type"]["Metric"]["result"],
        json!({"Base":{"Builtin":"String"}})
    );
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    assert!(
        sql.contains("TO_TIMESTAMP_TZ('2026-06-01T00:00:00Z')"),
        "{sql}"
    );
    assert!(sql.contains("CAST('2026-06-01' AS DATE)"), "{sql}");
    {
        use sqlparser::{
            ast::{Expr, FunctionArg, FunctionArgExpr, FunctionArguments, Visit, Visitor},
            dialect::SnowflakeDialect,
            parser::Parser,
        };
        struct DateFormat(bool);
        impl Visitor for DateFormat {
            type Break = ();
            fn pre_visit_expr(&mut self, expr: &Expr) -> std::ops::ControlFlow<()> {
                if let Expr::Function(function) = expr {
                    if function.name.to_string().eq_ignore_ascii_case("TO_CHAR") {
                        if let FunctionArguments::List(args) = &function.args {
                            if let Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Value(
                                value,
                            )))) = args.args.get(1)
                            {
                                self.0 |= matches!(&value.value, sqlparser::ast::Value::SingleQuotedString(format) if format == "YYYY-MM-DD");
                            }
                        }
                    }
                }
                std::ops::ControlFlow::Continue(())
            }
        }
        let ast = Parser::parse_sql(&SnowflakeDialect {}, sql).unwrap();
        let mut format = DateFormat(false);
        let _ = ast.visit(&mut format);
        assert!(
            format.0,
            "date projection must use canonical day formatting: {sql}"
        );
    }
    let fixture = json!({"tables":[],"queries":[{
        "name":"typed literal representations",
        "sql":sql,"parameters":query["parameters"],"expected":[
            {"stamp":"2026-06-01T00:00:00Z","day":"2026-06-01","text":"2026-06-01","same":true,"same_day":true,"named":true,"classification":"match"}
        ]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);

    let invalid = model.save(
        "demo/model.lua",
        &source.replace("tq.Time,'2026-06-01'", "tq.Time,'2026-02-30'"),
    );
    let affected = [
        ("stamp", 5),
        ("same", 8),
        ("same_day", 9),
        ("named", 10),
        ("classification", 11),
    ];
    let cause = "invalid literal for Time: '2026-02-30'";
    // The publications inherit the cause shown at line 4 of the same file:
    // the cause is reported once, and each publication keeps its diagnostic name.
    assert_errors(&invalid, &[cause]);
    assert_eq!(
        invalid["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|site| site["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [4]
    );
    let names = invalid["names"].as_array().unwrap();
    let diagnostics = names.iter().filter(|row| row[0]["kind"] == "diagnostic");
    assert!(
        diagnostics.clone().any(|row| {
            let metadata = &row[2]["metadata"];
            metadata["name"] == "value" && metadata["diagnostic"]["line"] == 4
        }),
        "the original typed literal must still be reported"
    );
    for (name, line) in affected {
        let cell = metric(&invalid, "typed_outputs", name);
        assert!(
            diagnostics.clone().any(|row| {
                let metadata = &row[2]["metadata"];
                row[2]["cell"] == cell
                    && metadata["name"] == name
                    && metadata["diagnostic"]["line"] == line
            }),
            "diagnostic for {name} at line {line} must refer to its published metric"
        );
    }
    let fixed = model.save("demo/model.lua", source);
    assert_eq!(fixed["errors"], json!([]), "{fixed}");
}

include!("support/domain_selection.rs");
include!("support/aggregate_rows.rs");
include!("support/metric_sql.rs");
include!("support/cubes.rs");
include!("support/windows.rs");
include!("support/top.rs");

fn display(model: &Model, path: &str) -> Value {
    model.rpc("typeql/explorer",json!({"args":["--explorer",json!({"method":"display","selector":{"path":model.0.join(path)}}).to_string()]}))
}
fn column_names(display: &Value) -> Vec<&str> {
    display["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|column| column["name"].as_str().unwrap())
        .collect()
}

#[test]
fn d9_returned_dimension_uses_request_scope_and_direct_imported_names() {
    let provider="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};ns.User=tq.dimension{key=tq.Number};local Item=ns.Item;tq.set_default_namespace(ns);tq.use(ns);Item.identifier=Item.id.key[1];Item:declare('amount',tq.Number);Item:declare('optional',tq.String|nil);Item:declare('buyer',ns.User);ns.User:declare('email',tq.String);Item.total=Item.amount+1;return Item";
    let model=Model::new(&[("demo/model.lua",provider),("demo/view.lua","local Item=tq.namespace('core').Item;tq.use('core',{only={'amount','optional','buyer','total'},hide={'amount'},rename={total='sum'},prefix='out_',suffix='_v'});return Item")]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    let original = display(&model, "demo/model.lua");
    assert_eq!(
        column_names(&original),
        vec!["amount", "buyer", "identifier", "optional", "total"]
    );
    // Load the view as part of the saved model, then show its returned set.
    let main = provider.replace("return Item", "return Item");
    // Avoid a runtime require cycle: view addresses the namespace, not provider code.
    fs::write(model.0.join("demo/view.lua"),"tq.use('core',{only={'optional','buyer','total'},rename={total='sum'},prefix='out_',suffix='_v'});return tq.namespace('core').Item").unwrap();
    let report = model.save("demo/model.lua", &main);
    assert_eq!(report["errors"], json!([]), "{report}");
    let shown = display(&model, "demo/view.lua");
    assert_eq!(
        column_names(&shown),
        vec!["out_buyer_v", "out_optional_v", "out_sum_v"]
    );
    assert_eq!(
        shown["dimension"], original["dimension"],
        "display scope must not alter the returned set or its identity"
    );
    assert_eq!(shown["columns"][0]["value"]["kind"], "reference");
    assert!(shown["columns"][0]["value"].get("label").is_none());
    assert!(shown["columns"][0].get("columns").is_none());
    assert_eq!(shown["columns"][1]["nullable"], true);
    assert_eq!(shown["columns"][2]["binding"]["exported_name"], "total");
    let before = model.rpc("typeql/rebuild", json!({}));
    for _ in 0..3 {
        assert_eq!(display(&model, "demo/view.lua"), shown);
    }
    let after = model.rpc("typeql/rebuild", json!({}));
    assert_eq!(before["names"], after["names"]);
    assert_eq!(after["attempt"]["modules_executed"], 0);
    assert_eq!(after["attempt"]["new_cells"], 0);
    let out = model.command(&[
        "preview",
        "--explorer",
        &json!({"method":"display","selector":{"path":model.0.join("demo/view.lua")}}).to_string(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), shown);
}

#[test]
fn d9_qualified_return_and_saved_expression_choose_the_explicit_namespace_view() {
    let source=format!("{SETUP}Item:declare('a',tq.Number);Item.total=Item:with_namespace(ns).a+1;return Item:with_namespace(ns:only{{'total'}}:rename{{total='answer'}}:prefix('v_'))");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let shown = display(&model, "demo/model.lua");
    assert_eq!(column_names(&shown), vec!["v_answer"]);
    let row = report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "core" && row[1] == "Item")
        .unwrap();
    let request = json!({"method":"display","selector":{"saved":{"cell":row[2]["cell"],"namespace":"core","name":"Item"}},"scope":{"path":model.0.join("demo/model.lua"),"namespace":"core","views":[{"only":["a"]}]}});
    let explicit = model.rpc(
        "typeql/explorer",
        json!({"args":["--explorer",request.to_string()]}),
    );
    assert_eq!(column_names(&explicit), vec!["a"]);
    assert_eq!(shown["dimension"], explicit["dimension"]);
    let none = model.save(
        "demo/model.lua",
        &source.replace("tq.use(ns);", "").replace(
            "return Item:with_namespace(ns:only{'total'}:rename{total='answer'}:prefix('v_'))",
            "return Item",
        ),
    );
    assert_eq!(none["errors"], json!([]), "{none}");
    // Without imports only the nominal fact's own display value remains.
    assert_eq!(column_names(&display(&model, "demo/model.lua")), ["id"]);
}

#[test]
fn d9_ambiguity_is_an_error_and_inapplicable_names_are_not_columns() {
    let source=format!("{SETUP}Item:declare('a',tq.Number);local other=tq.namespace('other');Item:with_namespace(other):declare('a',tq.Number);tq.use(other);return Item");
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let out = model.command(&[
        "preview",
        "--explorer",
        &json!({"method":"display","selector":{"path":model.0.join("demo/model.lua")}}).to_string(),
    ]);
    assert!(!out.status.success());
    let error = String::from_utf8_lossy(&out.stderr);
    let path = "demo/model.lua";
    assert_eq!(
        error.trim_end(),
        format!("typeql-lsp: ambiguous metric a in dimension display: core.a ({path}:1), other.a ({path}:1)")
    );
    let report = model.save("demo/model.lua", &source.replace("tq.use(other);", ""));
    assert_eq!(report["errors"], json!([]));
    assert_eq!(column_names(&display(&model, "demo/model.lua")), vec!["a"]);
}

#[test]
fn d9_namespace_changes_refresh_columns_without_reexecuting_the_saved_reader() {
    let provider = format!("{SETUP}Item:declare('a',tq.Number);return Item");
    let view =
        "tq.use('core',{prefix='v_'});return tq.namespace('core').Item";
    let model = Model::new(&[("demo/model.lua", &provider), ("demo/view.lua", view)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let before = display(&model, "demo/view.lua");
    assert_eq!(column_names(&before), vec!["v_a"]);
    let report = model.save(
        "demo/model.lua",
        &provider.replace(
            "return Item",
            "Item:declare('late',tq.String|nil);return Item",
        ),
    );
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["modules_executed"], 1, "{report}");
    let after = display(&model, "demo/view.lua");
    assert_eq!(column_names(&after), vec!["v_a", "v_late"]);
    assert_eq!(before["dimension"], after["dimension"]);
    // Reopening the owner restores the same current module descriptor.
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(display(&model, "demo/view.lua"), after);
}

#[test]
fn d9_anonymous_return_preserves_the_exact_set_through_reuse_reopen_and_replacement() {
    let source=format!("{SETUP}Item:declare('amount',tq.Number);ns.Other=tq.dimension{{key=tq.Integer}};ns.Third=tq.dimension{{key=tq.Integer}};return Item | ns.Other");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let first = display(&model, "demo/model.lua");
    let cell = first["dimension"]["cell"].clone();
    assert_eq!(column_names(&first), vec!["amount"]);
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(display(&model, "demo/model.lua"), first);
    let report = model.save(
        "demo/model.lua",
        &source.replace("return Item | ns.Other", "return Item | ns.Third"),
    );
    assert_eq!(report["errors"], json!([]), "{report}");
    let second = display(&model, "demo/model.lua");
    assert_ne!(second["dimension"]["cell"], cell);
    assert_ne!(second["dimension"]["source"], first["dimension"]["source"]);
    let report = model.save("demo/model.lua", "return true");
    assert_eq!(report["errors"], json!([]));
    let out = model.command(&[
        "preview",
        "--explorer",
        &json!({"method":"display","selector":{"path":model.0.join("demo/model.lua")}}).to_string(),
    ]);
    assert!(!out.status.success());
    assert!(report["names"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row[0]["value"]["kind"] != "module_return"));
}

#[test]
fn d9_partial_metric_is_nullable_without_narrowing_the_returned_dimension() {
    let source=format!("{SETUP}ns.Bot=tq.dimension(Item);ns.Bot:declare('bot_value',tq.String);Item.identifier=Item.id.key[1];return Item");
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let full = display(&model, "demo/model.lua");
    assert_eq!(column_names(&full), vec!["bot_value", "identifier"]);
    assert_eq!(full["columns"][0]["nullable"], true);
    assert_eq!(full["columns"][0]["applicability"], "partial");
    let report = model.save(
        "demo/model.lua",
        &source.replace("tq.use(ns);", "tq.use(ns,{only={'bot_value'}});"),
    );
    assert_eq!(report["errors"], json!([]));
    let hidden = display(&model, "demo/model.lua");
    assert_eq!(column_names(&hidden), vec!["bot_value"]);
    assert_eq!(
        hidden["dimension"], full["dimension"],
        "hiding ID and adding a nullable column never projects or merges the row set"
    );
}

#[test]
fn d9_saved_inspection_is_the_display_path() {
    let source = format!("{SETUP}Item:declare('value',tq.String|nil);return Item");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let output = model.raw("assert(not pcall(require,'typeql.query_document'));assert(not pcall(require,'typeql.inspection'))");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let inspection = model.command(&["inspect", "demo/model.lua", "--json"]);
    assert!(
        inspection.status.success(),
        "{}",
        String::from_utf8_lossy(&inspection.stderr)
    );
    let inspection: Value = serde_json::from_slice(&inspection.stdout).unwrap();
    assert_eq!(inspection, display(&model, "demo/model.lua"));
    assert_eq!(column_names(&inspection), ["value"]);
    assert_eq!(inspection["columns"][0]["nullable"], true);
    for removed in ["get_matrix", "membership"] {
        let source = format!("local removed=tq.{removed};return true");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        assert_eq!(report["errors"].as_array().unwrap().len(), 1);
        assert_eq!(
            report["errors"][0]["message"],
            format!("tq.{removed} is not part of the API")
        );
    }
}

#[test]
fn direct_binding_columns_with_two_nominal_bases_require_a_discriminator() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local ns = tq.namespace('direct')
tq.use(ns)
ns.User = tq.dimension{key=tq.Integer}
ns.Bot = tq.dimension{key=tq.Integer}
ns.Row = tq.dimension{key=tq.Number}
local row = ns.Row:with_namespace(ns)

row:declare('actor', ns.User | ns.Bot)
local dwh = tq.namespace('dwh')
local t = ns.Row:materialized_as{database='main',table='actors'}
t.ID = t.id.key[1]
t.ACTOR = t.actor
dwh.ACTORS = t
local c = tq.catalog{schema=ns.Row, rows={}}
c.ID = c.id.key[1]
c.ACTOR = c.actor
dwh.CATALOG = c
return row
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(
        messages(&report["errors"]).collect::<Vec<_>>(),
        [
            "physical column ACTOR needs a discriminator for facts from multiple nominal bases",
            "physical column ACTOR needs a discriminator for facts from multiple nominal bases",
        ],
        "{}",
        report["errors"]
    );
}

#[test]
fn invalid_physical_column_is_diagnosed_reactively_without_hiding_other_tables() {
    let schema = r#"

local ns = tq.namespace('hot')
ns.Row = tq.dimension{key=tq.Integer}
ns.User = tq.dimension{key=tq.Integer}
ns.Bot = tq.dimension{key=tq.Integer}
ns.Row:with_namespace(ns):declare('actor', ns.User)
return true
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            " return true",
        ),
        ("demo/schema.lua", schema),
        (
            "demo/storage.lua",
            r#"

local schema = tq.use('hot')
local stable = tq.namespace('stable')
tq.use(stable)
local dwh = tq.namespace('dwh')
stable.Row = tq.dimension{key=tq.Integer}
stable.Row:with_namespace(stable):declare('identifier', tq.Integer)
local unaffected = stable.Row:materialized_as{database='main',table='unaffected',key={'ID'}}
unaffected.ID = unaffected.id.key[1]
dwh.UNAFFECTED = unaffected
local source = schema.Row:materialized_as{database='main',table='source',key={'ACTOR'}}
source.ACTOR = source.actor
dwh.SOURCE = source
return true
"#,
        ),
    ]);
    let baseline = model.command(&["schema"]);
    assert!(baseline.status.success(), "{baseline:?}");
    let baseline: Value = serde_json::from_slice(&baseline.stdout).unwrap();
    assert_eq!(baseline[0]["fields"][0]["returns"], "User");
    let view = schema.replace(
        ":declare('actor', ns.User)",
        ":declare('actor', ns.User | ns.Bot)",
    );
    let edit = model.save("demo/schema.lua", &view);
    assert_eq!(
        edit["attempt"]["modules"],
        json!(["demo.schema"])
    );
    let cold = Model::new(&[
        (
            "demo/model.lua",
            &fs::read_to_string(model.0.join("demo/model.lua")).unwrap(),
        ),
        ("demo/schema.lua", &view),
        (
            "demo/storage.lua",
            &fs::read_to_string(model.0.join("demo/storage.lua")).unwrap(),
        ),
    ]);
    let cold_report = cold.rebuild();
    for report in [&edit, &cold_report] {
        let errors = report["errors"].as_array().unwrap();
        assert_eq!(
            messages(&report["errors"]).collect::<Vec<_>>(),
            ["physical column ACTOR needs a discriminator for facts from multiple nominal bases",]
        );
        assert_eq!(
            errors[0]["path"]
                .as_str()
                .map(std::path::Path::new)
                .unwrap()
                .file_name()
                .unwrap(),
            "storage.lua"
        );
    }
    let read_schema = |model: &Model| {
        let output = model.command(&["schema"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let changed = read_schema(&model);
    assert_eq!(changed, read_schema(&cold));
    assert_eq!(
        changed,
        json!([
            {"schema":"main","table":"source",
             "skipped":"physical column ACTOR needs a discriminator for facts from multiple nominal bases"},
            baseline[1].clone()
        ])
    );
    let repaired = model.save("demo/schema.lua", schema);
    assert_eq!(
        repaired["attempt"]["modules"],
        json!(["demo.schema"])
    );
    assert_eq!(repaired["errors"], json!([]));
    assert_eq!(read_schema(&model), baseline);
}

// The target view can enumerate fields by CellId. Compare every recipe,
// including alternative sources and duplicates, independently of that order.
fn sort_recovery_fields(recoveries: &mut Value) {
    for recovery in recoveries.as_array_mut().unwrap() {
        recovery["fields"].as_array_mut().unwrap().sort_by(|a, b| {
            (a["field"].as_str(), a["source"].as_str())
                .cmp(&(b["field"].as_str(), b["source"].as_str()))
        });
    }
}

#[test]
fn schema_reads_only_saved_table_bindings_in_the_authors_view() {
    // Column formulas read metrics in the author's file scope: `alpha.total`
    // is the renamed `amount`, hidden metrics are not readable.
    let source = r#"
local ns=tq.namespace('core')
ns.Rows=tq.dimension{key=tq.Number}
local Rows=ns.Rows:with_namespace(ns)
tq.use(ns,{only={'amount','missing'},rename={amount='total'}})

Rows:declare('secret',tq.String)
Rows:declare('amount',tq.Number|nil,{doc='Recorded amount'})
Rows:declare('missing',(tq.Empty|nil))
local dwh=tq.namespace('dwh')
local zeta=ns.Rows:materialized_as{database='main',table='zeta'}
zeta.ID=zeta.id.key[1]
dwh.ZETA=zeta
local alpha=ns.Rows:materialized_as{database='main',table='alpha'}
alpha.ID=alpha.id.key[1]
alpha.MISSING=alpha.missing
alpha.TOTAL=alpha.total
dwh.ALPHA=alpha
local rows=tq.catalog{schema=ns.Rows,rows={{ID=1}}}
rows.ID=rows.id.key[1]
dwh.ROWS=rows
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let schema = || {
        let out = model.command(&["schema"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let field = |name: &str, table: &str, column: &str, key: &str| {
        let premises = if name == "id.key" {
            vec![]
        } else {
            vec!["dwh.ALPHA: таблица всего Rows; соединение по идентичности, когда факты перечисляет другая таблица"]
        };
        json!({"field":name,"rule":"direct read","source":table,
            "columns":[column],"row_key":[key],"premises":premises})
    };
    let recoveries = json!([{
        "target":"Rows","identity":"id.key",
        "sources":{"dwh.ALPHA":"main.alpha","dwh.ROWS":"dwh.ROWS","dwh.ZETA":"main.zeta"},
        "enumerators":["dwh.ALPHA","dwh.ROWS","dwh.ZETA"],
        "fields":[
            field("id.key","dwh.ALPHA","ID","ID"),
            field("id.key","dwh.ROWS","ID","catalog ordinal"),
            field("id.key","dwh.ZETA","ID","ID"),
            field("missing","dwh.ALPHA","MISSING","ID"),
            field("total","dwh.ALPHA","TOTAL","ID")],
        "stored":[
            {"formula":"id.key","kind":"whole","table":"dwh.ALPHA","slot":"ID"},
            {"formula":"missing","kind":"whole","table":"dwh.ALPHA","slot":"MISSING"},
            {"formula":"amount","kind":"whole","table":"dwh.ALPHA","slot":"TOTAL"},
            {"formula":"id.key","kind":"whole","table":"dwh.ROWS","slot":"ID"},
            {"formula":"id.key","kind":"whole","table":"dwh.ZETA","slot":"ID"}]
    }]);
    let mut tables = schema();
    for table in tables.as_array_mut().unwrap() {
        sort_recovery_fields(&mut table["recoveries"]);
        assert!(!table.to_string().contains("secret"), "{table}");
    }
    let id = json!({"name":"ID","column":"ID","kind":"number","type":"Number",
        "returns":"Number","nullable":false,"unique":true});
    let injective = json!({"rule":"injective metric","columns":["ID"],
        "premises":["Rows.id.key: inverse = true"]});
    assert_eq!(
        tables,
        json!([
            {"name":"Rows","schema":"main","table":"alpha","row_key":injective.clone(),
             "recoveries":recoveries,
             "fields":[id.clone(),
                {"name":"MISSING","column":"MISSING","kind":"null","type":"Null",
                    "returns":"Null","nullable":true,"unique":false},
                {"name":"TOTAL","column":"TOTAL","kind":"number","type":"Number",
                    "returns":"Null | Number","nullable":true,"unique":false,
                    "doc":"Recorded amount"}]},
            {"name":"Rows","schema":"catalog","table":"dwh.ROWS","rows":1,"recoveries":recoveries,
             "row_key":{"rule":"catalog ordinal","columns":[],"premises":[]},
             "fields":[id.clone()]},
            {"name":"Rows","schema":"main","table":"zeta","row_key":injective,
             "recoveries":recoveries,"fields":[id]}
        ])
    );
    fs::write(
        model.0.join("demo/model.lua"),
        source
            .replace("amount='total'", "amount='sum_value'")
            .replace("alpha.TOTAL=alpha.total", "alpha.SUM_VALUE=alpha.sum_value"),
    )
    .unwrap();
    assert_eq!(schema()[0]["fields"][2]["column"], "SUM_VALUE");
}

#[test]
fn d9_invalid_saved_source_never_displays_its_previous_return() {
    let source = format!("{SETUP}Item:declare('a',tq.Number);return Item");
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let before = display(&model, "demo/model.lua");
    let broken = model.save(
        "demo/model.lua",
        &source.replace("return Item", "local broken = ("),
    );
    assert!(!broken["errors"].as_array().unwrap().is_empty());
    let out = model.command(&[
        "preview",
        "--explorer",
        &json!({"method":"display","selector":{"path":model.0.join("demo/model.lua")}}).to_string(),
    ]);
    assert!(!out.status.success());
    assert_eq!(model.save("demo/model.lua", &source)["errors"], json!([]));
    assert_eq!(display(&model, "demo/model.lua"), before);
}

#[test]
fn d9_cached_return_keeps_its_live_name_when_a_consumer_is_replayed() {
    let provider="local ns=tq.namespace('core');ns.A=tq.dimension{key=tq.Integer};ns.B=tq.dimension{key=tq.Integer};tq.set_default_namespace(ns);ns.A:declare('value',tq.Number);ns.B:declare('value',tq.String);ns.Selected=ns.A;return ns.Selected";
    let consumer="local value=tq.namespace('core').Selected;tq.use('core');local marker='x';tq.namespace('out').Saved=value;return value";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    assert!(model.command(&["owner", "stop"]).status.success());
    let replay = model.save(
        "demo/consumer.lua",
        &consumer.replace("marker='x'", "marker='y'"),
    );
    assert_eq!(replay["errors"], json!([]), "{}", replay["errors"]);
    let alias = replay["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "out" && row[1] == "Saved")
        .unwrap();
    assert_eq!(
        alias[2]["source"],
        json!({"kind":"object","value":{"namespace":"core","name":"Selected"}})
    );
    let changed = model.save(
        "demo/provider.lua",
        &provider.replace("ns.Selected=ns.A", "ns.Selected=ns.B"),
    );
    assert_eq!(changed["errors"], json!([]), "{}", changed["errors"]);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 2);
    let shown = display(&model, "demo/consumer.lua");
    assert_eq!(column_names(&shown), vec!["value"]);
    assert_eq!(shown["columns"][0]["type"]["name"], "String");
}

#[test]
fn saved_named_dimension_accepts_another_module_field_without_lua_replay() {
    let provider = r#"

local ns=tq.namespace('shared')
ns.Item=tq.dimension{key=tq.Integer}
local Item=ns.Item:with_namespace(ns)
Item:declare('alpha',tq.Number,{inverse=true,doc='Existing amount'})
return Item
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/extension.lua", "return true"),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let alpha = metric(&first, "shared", "alpha");
    let source = "local Item=tq.namespace('shared').Item:with_namespace(tq.namespace('shared'));Item:declare('beta',tq.String);return Item";
    let extended = model.save("demo/extension.lua", source);
    assert_eq!(extended["errors"], json!([]), "{}", extended["errors"]);
    assert_eq!(
        extended["attempt"]["modules"],
        json!(["demo.extension"])
    );
    assert_eq!(metric(&extended, "shared", "alpha"), alpha);
    let beta = metric(&extended, "shared", "beta");
    assert_ne!(beta, alpha);
    let binding = extended["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "shared" && row[2]["cell"] == alpha)
        .unwrap();
    assert_eq!(binding[2]["metadata"]["doc"], "Existing amount");
}

#[test]
fn f1_qualified_unit_return_survives_loading_a_new_sibling_after_save() {
    let source = r#"

local ns=tq.namespace('inputs')
ns.Item=tq.dimension{key=tq.Integer}
local Item=ns.Item:with_namespace(ns)
Item:declare('amount',tq.Number)
local out=tq.Unit:with_namespace(tq.file_namespace('output'))
out.total=Item.amount:sum()
out.items=Item:count()
return out
"#;
    let sibling = "local out=tq.Unit:with_namespace(tq.file_namespace('details'));out.answer=42;return out";
    let model = Model::new(&[("demo/model.lua", source), ("demo/details.lua", sibling)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let before = display(&model, "demo/model.lua");
    assert_eq!(column_names(&before), vec!["items", "total"]);
    let updated = source.replace("return out", "\nreturn out");
    let report = model.save("demo/model.lua", &updated);
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    assert_eq!(display(&model, "demo/model.lua"), before);
    assert_eq!(
        column_names(&display(&model, "demo/details.lua")),
        vec!["answer"]
    );
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(display(&model, "demo/model.lua"), before);
}

#[test]
fn f1_symbolic_set_alias_rebuilds_return_and_publication_without_consumer_lua() {
    let provider = "local ns=tq.namespace('core');ns.A=tq.dimension{key=tq.Integer};ns.B=tq.dimension{key=tq.Integer};ns.Other=tq.dimension{key=tq.Integer};ns.A:with_namespace(ns):declare('only_a',tq.String);ns.B:with_namespace(ns):declare('only_b',tq.Number);ns.Selected=ns.A;return ns.Selected";
    let consumer = r#"

local Selected=tq.namespace('core').Selected
local core=tq.use('core')

local Combined=Selected | core.Other
tq.namespace('out').Combined=Combined
return Combined
"#;
    let entry = "return true";
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    assert_eq!(
        column_names(&display(&model, "demo/consumer.lua")),
        vec!["only_a"]
    );
    let updated = provider.replace("ns.Selected=ns.A", "ns.Selected=ns.B");
    let report = model.save("demo/provider.lua", &updated);
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    assert_eq!(report["attempt"]["modules"], json!(["demo.provider"]));
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
    let shown = display(&model, "demo/consumer.lua");
    assert_eq!(column_names(&shown), vec!["only_b"]);
    let clean = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &updated),
        ("demo/consumer.lua", consumer),
    ]);
    let clean_report = clean.rebuild();
    assert_eq!(clean_report["errors"], json!([]));
    assert_eq!(
        shown["dimension"],
        display(&clean, "demo/consumer.lua")["dimension"]
    );
    let export = |report: &Value| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0] == "out" && row[1] == "Combined")
            .unwrap()[2]["cell"]
            .clone()
    };
    assert_eq!(export(&report), export(&clean_report));
}


#[test]
fn f1_saved_namespace_callable_reopens_and_tracks_ordinary_code() {
    let provider = r#"

local ns=tq.namespace('ordinary')
local function increment(n)
  
  return n+2
end
ns.increment=increment
ns.alias=increment
return true
"#;
    let entry = r#"


local ns=tq.namespace('ordinary')
local answer=ns.increment(3)
assert(type(ns.alias)=='function')
local out=tq.Unit:with_namespace(tq.file_namespace('output'))
out.answer=answer
return out
"#;
    let model = Model::new(&[("demo/model.lua", entry), ("demo/provider.lua", provider)]);
    let check = |answer| {
        let query = aggregate_sql(&model, "demo/model.lua");
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[],"queries":[{"name":"ordinary namespace function",
            "sql":query["sql"],"parameters":query["parameters"],"expected":[{"answer":answer}]}]}),
                false
            ),
            1
        );
    };
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    check(5);
    let replay = model.save("demo/model.lua", &format!("local marker=1;{entry}"));
    assert_eq!(replay["errors"], json!([]), "{}", replay["errors"]);
    assert_eq!(replay["attempt"]["modules"], json!(["demo.model"]));
    assert_eq!(constructor_executions(&model.0), 1);
    let changed = model.save("demo/provider.lua", &provider.replace("n+2", "n+4"));
    assert_eq!(changed["errors"], json!([]), "{}", changed["errors"]);
    assert!(changed["attempt"]["modules"]
        .as_array()
        .unwrap()
        .contains(&json!("demo.model")));
    check(7);
    assert_eq!(constructor_executions(&model.0), 2);
}

#[test]
fn f2_saved_list_and_range_parameters_keep_their_binding_contracts() {
    let source = r#"

local ns=tq.namespace('readings')
ns.Reading=tq.dimension{key=tq.Number}
local Reading=ns.Reading:with_namespace(ns)

Reading:declare('at',tq.Date|nil)
Reading:declare('label',tq.String)
tq.use(ns)
local dwh=tq.namespace('dwh')
local physical=ns.Reading:materialized_as{database='main',table='readings'}
physical.id=physical.id.key[1];physical.at=physical.at;physical.label=physical.label
dwh.READINGS=physical
ns.Reading:require_storage{from={dwh.READINGS}}
Reading.window=tq.Date:parameter('window','Reporting window')
local output=Reading:with_namespace(tq.file_namespace('output'))
output.identifier=Reading.id.key[1]
output.in_range=Reading.window:contains(Reading.at)
output.in_set=Reading.id.key[1]:is(tq.Number:parameter('ids','Selected readings'))
output.text=Reading.label:contains('b')
return output
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let find = |name: &str| {
        query["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap()
    };
    assert_eq!(find("window_from")["role"], "range_start");
    assert_eq!(find("window_to")["role"], "range_end");
    assert_eq!(find("ids")["role"], "set");
    assert_eq!(find("ids")["encoding"], "json_array");
    let fixture = json!({
        "bindings":{"ids":[1,3],"window_from":"2026-02-02","window_to":"2026-02-03"},
        "tables":[{"database":"main","name":"readings","fields":[{"name":"id","kind":"number"},{"name":"at","kind":"date"},{"name":"label","kind":"string"}],"rows":[
            {"id":1,"at":"2026-02-01","label":"a"},{"id":2,"at":"2026-02-02","label":"b"},
            {"id":3,"at":"2026-02-03","label":"cb"},{"id":4,"at":null,"label":""}
        ]}],
        "queries":[{"name":"start inclusive, end exclusive and null outside","sql":query["sql"],"parameters":query["parameters"],
            "expected":[{"identifier":1,"in_range":false,"in_set":true,"text":false},{"identifier":2,"in_range":true,"in_set":false,"text":true},
                {"identifier":3,"in_range":false,"in_set":true,"text":true},{"identifier":4,"in_range":false,"in_set":false,"text":false}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn f2_named_operation_branches_narrow_exact_fields_and_keep_the_wide_union_nullable() {
    let source = r#"

local ns=tq.namespace('operations')
ns.Incoming=tq.dimension{key=tq.Number};ns.Outgoing=tq.dimension{key=tq.Number}
local Incoming=ns.Incoming:with_namespace(ns)
local Outgoing=ns.Outgoing:with_namespace(ns)


Incoming:declare('left',tq.Number)
Outgoing:declare('right',tq.Number)
tq.use(ns)
local dwh=tq.namespace('dwh')
local function bind(dimension, name, role, id, value)
  local source=tq.catalog{schema=dimension,rows={{ID=id,VALUE=value}}}
  source.ID=source.id.key[1];source.VALUE=source[role]
  dwh[name]=source
  dimension:require_storage{from={dwh[name]}}
end
bind(ns.Incoming,'INCOMING','left',1,10)
bind(ns.Outgoing,'OUTGOING','right',2,20)
Incoming.direction='in'
Outgoing.direction='out'
ns.Operation=tq.one_of{Incoming,Outgoing}
local Operation=ns.Operation
local wide=Operation:with_namespace(ns)
local out=Operation:with_namespace(tq.file_namespace('output'))
out.direction=Operation:case{{Operation:is(Incoming),Incoming.direction},{Operation:is(Outgoing),Outgoing.direction}}
out.left=wide.left
out.right=wide.right
out.amount=Operation:case{{Operation:is(Incoming),Incoming.left},{Operation:is(Outgoing),Outgoing.right}}
local label=Operation:case{{wide.left:is(10),'cv'}}
out.classification=label:coalesce('lite')
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let shown = display(&model, "demo/model.lua");
    let column = |name: &str| {
        shown["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap()
    };
    assert_eq!(column("left")["nullable"], true);
    assert_eq!(column("right")["nullable"], true);
    assert_eq!(column("amount")["nullable"], false);
    assert_eq!(column("direction")["nullable"], false);
    assert_eq!(column("classification")["nullable"], false);
    let sql = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":[],"queries":[{"name":"exact Operation branches",
    "sql":sql["sql"],"parameters":sql["parameters"],"expected":[
        {"direction":"in","left":10,"right":null,"amount":10,"classification":"cv"},
        {"direction":"out","left":null,"right":20,"amount":20,"classification":"lite"}
    ]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn h_publication_alone_compiles_the_saved_dimension_on_request() {
    let source = r#"
local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};local Item=ns.Item
tq.set_default_namespace(ns);tq.use(ns)
Item.identifier=Item.id.key[1];Item:declare('amount',tq.Number);Item:declare('label',tq.String|nil)
local dwh=tq.namespace('dwh')
local source=Item:materialized_as{database='main',table='items'}
source.id=source.id.key[1];source.amount=source.amount;source.label=source.label
dwh.ITEMS=source
return Item"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    let sql = query["sql"].as_str().expect("SQL document");
    let shape = sql_execution::profile(sql);
    assert!(shape.occurrences("table:\"main\".\"items\"") > 0, "{query}");
    assert!(
        shape.occurrences("column:amount") > 0 && shape.occurrences("column:label") > 0,
        "{query}"
    );
    // Only the null row key filters rows (semantics §5.4).
    assert!(
        shape.occurrences("not_null_column:label") == 0,
        "nullable projection must not filter rows: {sql}"
    );
    let fixture = json!({"tables":[{"database":"main","name":"items","fields":[{"name":"id","kind":"number"},{"name":"amount","kind":"number"},{"name":"label","kind":"string"}],"rows":[{"id":1,"amount":0,"label":null},{"id":2,"amount":0,"label":null},{"id":3,"amount":5,"label":""}]}],"queries":[{"name":"nullable rows","sql":sql,"parameters":[],"expected":[{"identifier":1,"amount":0,"label":null},{"identifier":2,"amount":0,"label":null},{"identifier":3,"amount":5,"label":""}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

const BINDING_SCHEMA: &str = r#"
local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};local Item=ns.Item
tq.set_default_namespace(ns);tq.use(ns)
Item.identifier=Item.id.key[1];Item:declare('amount',tq.Number)
local dwh=tq.namespace('dwh')
local source=Item:materialized_as{database='main',table='items'}
source.id=source.id.key[1];source.amount=source.amount
"#;

#[test]
fn h_require_storage_checks_the_explicit_list_of_published_tables() {
    const NOT_A_LIST: &str = "require_storage from expects a non-empty list of published tables";
    const BUILDER: &str = "require_storage expects an optional options table";
    for (body, cause) in [
        ("dwh.ITEMS=source;Item:from{dwh.ITEMS}", "no method from for receiver"),
        ("dwh.ITEMS=source;Item:require_storage{from={}}", NOT_A_LIST),
        ("dwh.ITEMS=source;Item:require_storage{from={bad=false}}", NOT_A_LIST),
        ("dwh.ITEMS=source;Item:require_storage{from=dwh.ITEMS}", NOT_A_LIST),
        (
            "dwh.ITEMS=source;Item:require_storage({from={dwh.ITEMS}},function(read) return read end)",
            BUILDER,
        ),
        ("dwh.ITEMS=source;Item:require_storage({from={dwh.ITEMS}},7)", BUILDER),
        ("dwh.ITEMS=source;Item:require_storage({from={dwh.ITEMS}},{identity='id'})", BUILDER),
        ("Item:require_storage{from={source}}", NOT_A_LIST),
        (
            "dwh.ITEMS=source;Item:require_storage{from={dwh.ITEMS,dwh.MISSING}}",
            "таблица dwh.MISSING не опубликована",
        ),
    ] {
        let model = Model::new(&[(
            "demo/model.lua",
            &format!("{BINDING_SCHEMA}{body};return Item"),
        )]);
        let report = model.rebuild();
        assert!(has_error(&report, cause), "{body}: {report}");
    }
}

#[test]
fn h_named_handle_survives_module_reopen_and_storage_edits_leave_logical_cells_identical() {
    let schema="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};ns.Item:with_namespace(ns).identifier=ns.Item:with_namespace(ns).id.key[1];ns.Item:with_namespace(ns):declare('amount',tq.Number);return ns.Item";
    let storage="tq.use('core');local Item=tq.namespace('core').Item;local t=Item:materialized_as{database='storage',table='old_items'};t.id=t.id.key[1];t.amount=t.amount;tq.namespace('dwh').ITEMS=t;return true";
    let decoder="tq.use('core');local Item=tq.namespace('core').Item;Item:require_storage{from={tq.namespace('dwh').ITEMS}};return true";
    let view="local Item=tq.namespace('core').Item;tq.use('core',{only={'amount'}});return Item";
    let model = Model::new(&[
        ("demo/model.lua", view),
        ("demo/schema.lua", schema),
        ("demo/storage.lua", storage),
        ("demo/decoder.lua", decoder),
    ]);
    let before = model.rebuild();
    assert_eq!(before["errors"], json!([]), "{before}");
    let compile = || {
        model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}))
    };
    let first = compile();
    assert!(first["sql"].as_str().unwrap().contains("old_items"));
    let fixture = |sql: &Value, name: &str| json!({"tables":[{"database":"storage","name":name,"fields":[{"name":"id","kind":"number"},{"name":"amount","kind":"number"}],"rows":[{"id":1,"amount":0},{"id":2,"amount":0},{"id":3,"amount":5}]}],"queries":[{"name":"no ID preserves facts","sql":sql,"parameters":[],"expected":[{"amount":0},{"amount":0},{"amount":5}]}]});
    assert_eq!(
        sql_execution::check(&fixture(&first["sql"], "old_items"), false),
        1
    );
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(compile()["sql"], first["sql"]);
    let after = model.save(
        "demo/storage.lua",
        &storage.replace("old_items", "new_items"),
    );
    assert_eq!(after["errors"], json!([]), "{after}");
    for name in ["identifier", "amount"] {
        assert_eq!(metric(&before, "core", name), metric(&after, "core", name));
    }
    let second = compile();
    assert!(second["sql"].as_str().unwrap().contains("new_items"));
    assert!(!second["sql"].as_str().unwrap().contains("old_items"));
    assert_eq!(
        sql_execution::check(&fixture(&second["sql"], "new_items"), false),
        1
    );
}

#[test]
fn saved_finite_case_cells_supply_the_coalesce_result() {
    let source = r#"

local ns=tq.namespace('case_inputs')
ns.Row=tq.dimension{key=tq.Number}
local Row=ns.Row:with_namespace(ns)

tq.use(ns)
local source=tq.catalog{schema=ns.Row,rows={{ID=0},{ID=1}}}
source.ID=source.id.key[1]
tq.namespace('dwh').ROWS=source
ns.Row:require_storage{from={tq.namespace('dwh').ROWS}}
local out=Row:with_namespace(tq.file_namespace('classified'))
local label=Row:case{{Row.id.key[1]:is(0),'cv'}}
out.identifier=Row.id.key[1]
out.tech=label:coalesce('lite')
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let shown = display(&model, "demo/model.lua");
    let column = shown["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|column| column["name"] == "tech")
        .unwrap();
    assert_eq!(column["nullable"], false, "{column}");
    let sql = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":[],"queries":[{
        "name":"finite case fallback",
        "sql":sql["sql"],"parameters":sql["parameters"],
        "expected":[{"identifier":0,"tech":"cv"},{"identifier":1,"tech":"lite"}]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn hidden_union_identity_still_uses_its_parameter_and_preserves_equal_labels() {
    let source = r#"

local ns=tq.namespace('union_members')
tq.use(ns)
ns.Row=tq.dimension{key=tq.Number}
local Row=ns.Row:with_namespace(ns)

Row:declare('label',tq.Number)
local source=tq.catalog{schema=ns.Row,rows={{ID=1,LABEL=5},{ID=2,LABEL=5}}}
source.ID=source.id.key[1]
source.LABEL=source.label
tq.namespace('dwh').ROWS=source
ns.Row:require_storage{from={tq.namespace('dwh').ROWS}}
local salted=Row.id.key[1]+tq.Number:parameter('identity_salt','Offset applied to fact IDs')
local low=Row:filter(salted:lte(8))
local high=Row:filter(salted:gte(8))
return (low | high):with_namespace(ns:only{'label'})
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(query["parameters"].as_array().unwrap().len(), 1, "{query}");
    assert_eq!(query["parameters"][0]["name"], "identity_salt");
    let fixture = json!({
        "tables": [],
        "bindings": {"identity_salt": 7},
        "queries": [{
            "name": "deduplicate one fact present in both branches without merging equal labels",
            "sql": query["sql"],
            "parameters": query["parameters"],
            "expected": [{"label":5},{"label":5}]
        }]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn h_named_sources_use_explicit_union_case_and_keep_equal_external_ids_distinct() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local ns=tq.namespace('core');ns.Event=tq.dimension{key=tq.String};local Event=ns.Event
tq.use(ns);tq.set_default_namespace(ns)
Event.identifier=Event.id.key[1];Event:declare('native_id',tq.String);Event:declare('amount',tq.Number)
Event:declare('origin',tq.value(tq.String,'old')|tq.value(tq.String,'current'))
local dwh=tq.namespace('dwh')
local old=Event:filter(Event.origin:eq('old')):materialized_as{database='storage',table='old_events'}
old.native_id=old.id.key[1]:substring(5):with_inverse(function(v) return 'old/'..v end)
old.units=old.amount*100
dwh.OLD=old
local current=Event:filter(Event.origin:eq('current')):materialized_as{database='storage',table='current_events'}
current.native_id=current.id.key[1]:substring(9):with_inverse(function(v) return 'current/'..v end)
current.units=current.amount
dwh.CURRENT=current
Event:with_namespace(ns:only{'identifier','amount'}):require_storage{from={dwh.OLD,dwh.CURRENT}}
return Event:with_namespace(ns:only{'identifier','amount'})"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    let sql = query["sql"].as_str().unwrap();
    let table = |name: &str, rows: Value| json!({"database":"storage","name":name,"fields":[{"name":"native_id","kind":"string"},{"name":"units","kind":"number"}],"rows":rows});
    let fixture = json!({"tables":[table("old_events",json!([{"native_id":"same","units":200},{"native_id":"other","units":0}])),table("current_events",json!([{"native_id":"same","units":3}]))],"queries":[{"name":"independent sources","sql":sql,"parameters":[],"expected":[{"identifier":"old/same","amount":2},{"identifier":"old/other","amount":0},{"identifier":"current/same","amount":3}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    // Disjoint branches evaluate their values next to their reads: no row
    // identity is numbered and nothing joins back to the read rows.
    assert_eq!(
        sql_execution::profile(sql).occurrences("window:service"),
        0,
        "branch-local sources: {sql}"
    );
}

#[test]
fn d9_binding_runtime_keeps_relation_references_direct_and_nullable_rows_present() {
    let source = r#"local ns=tq.namespace('core');tq.use(ns);tq.set_default_namespace(ns)
ns.User=tq.dimension{key=tq.Number};ns.User.identifier=ns.User.id.key[1];ns.User:declare('email',tq.String)
ns.Item=tq.dimension{key=tq.Number};local Item=ns.Item
Item.identifier=Item.id.key[1];Item:declare('owner',ns.User|nil)
local dwh=tq.namespace('dwh')
local users=ns.User:materialized_as{database='storage',table='users'}
users.id=users.id.key[1]
dwh.USERS=users
local source=Item:materialized_as{database='storage',table='items'}
source.id=source.id.key[1];source.owner=source.owner.id.key[1]
dwh.ITEMS=source
ns.User:with_namespace(ns:only{'identifier'}):require_storage{from={dwh.USERS}}
Item:require_storage{from={dwh.ITEMS}}
return Item"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let shown = display(&model, "demo/model.lua");
    assert_eq!(column_names(&shown), vec!["identifier", "owner"]);
    assert_eq!(shown["columns"][1]["value"]["kind"], "reference");
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert!(
        shape.occurrences("alias:email") == 0 && shape.occurrences("column:email") == 0,
        "related properties must not expand: {sql}"
    );
    let fixture = json!({"tables":[{"database":"storage","name":"users","fields":[{"name":"id","kind":"number"}],"rows":[{"id":7}]},{"database":"storage","name":"items","fields":[{"name":"id","kind":"number"},{"name":"owner","kind":"number"}],"rows":[{"id":1,"owner":7},{"id":2,"owner":null},{"id":3,"owner":7}]}],"queries":[{"name":"direct references","sql":sql,"parameters":[],"expected":[{"identifier":1,"owner":r#"{"type":{"@base":["core","User"]},"key":[7]}"#},{"identifier":2,"owner":null},{"identifier":3,"owner":r#"{"type":{"@base":["core","User"]},"key":[7]}"#}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn h_repeated_table_in_from_is_read_once_without_row_identity() {
    let source = r#"
local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};local Item=ns.Item
tq.set_default_namespace(ns);tq.use(ns)
Item.identifier=Item.id.key[1];Item:declare('amount',tq.Number)
Item:declare('kind',tq.value(tq.String,'raw')|tq.value(tq.String,'keyed'))
local dwh=tq.namespace('dwh')
local raw=Item:filter(Item.kind:eq('raw')):materialized_as{database='main',table='raw_items'}
raw.raw_id=raw.id.key[1];raw.raw_amount=raw.amount
dwh.RAW=raw
local keyed=Item:filter(Item.kind:eq('keyed')):materialized_as{database='main',table='items'}
keyed.id=keyed.id.key[1];keyed.amount=keyed.amount
dwh.ITEMS=keyed
Item:with_namespace(ns:only{'identifier','amount'}):require_storage{from={dwh.RAW,dwh.RAW,dwh.ITEMS}}
return Item:with_namespace(ns:only{'identifier','amount'})"#
        .to_owned();
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert_eq!(shape.occurrences("window:service"), 0, "{sql}");
    assert_eq!(
        shape.occurrences("table:\"main\".\"raw_items\""),
        1,
        "{sql}"
    );
    // A table listed twice is one part; its rows are keyed by the stored
    // identity and need no numbered row identity.
    let fixture = json!({"tables":[{"database":"main","name":"raw_items","fields":[{"name":"raw_id","kind":"number"},{"name":"raw_amount","kind":"number"}],"rows":[{"raw_id":1,"raw_amount":0},{"raw_id":2,"raw_amount":0}]},{"database":"main","name":"items","fields":[{"name":"id","kind":"number"},{"name":"amount","kind":"number"}],"rows":[{"id":3,"amount":5}]}],"queries":[{"name":"repeated source","sql":sql,"parameters":[],"expected":[{"identifier":1,"amount":0},{"identifier":2,"amount":0},{"identifier":3,"amount":5}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn physical_table_rejects_a_repeated_column_name() {
    // Column names keep their case: `Code` and `code` are two columns; a
    // name assigned twice on one table is rejected.
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local ns = tq.namespace('column_collision')
tq.use(ns)
ns.Item = tq.dimension{key=tq.String}
local Item = ns.Item:with_namespace(ns)
Item.identifier=Item.id.key[1]
Item:declare('Code', tq.String)
Item:declare('code', tq.String)
local t = ns.Item:materialized_as{database='main', table='items'}
t.ID = t.id.key[1]
t.Code = t.Code
t.code = t.code
t.code = t.Code
tq.namespace('dwh').ITEMS = t
return tq.Unit"#,
    )]);
    let report = model.rebuild();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{report}");
    assert_eq!(
        errors[0]["message"],
        "колонка code уже задана на этой таблице",
    );
}

#[test]
fn h_reverse_sources_example_executes_composite_keys_nulls_filters_and_archive_priority() {
    reverse_sources_rows(false);
}
#[test]
fn h_grouped_copies_preserve_all_original_nullable_reverse_source_rows() {
    reverse_sources_rows(true);
}
fn reverse_sources_rows(copies: bool) {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let helper = fs::read_to_string(sdk.join("spec/sql_models/reverse_source.lua")).unwrap();
    for mode in ["plain", "filtered", "archive"] {
        let model = if mode == "plain" && !copies {
            let public = fs::read_to_string(sdk.join("examples/reverse_sources.lua")).unwrap();
            Model::new(&[
                ("examples/reverse_sources.lua", &public),
                (
                    "demo/model.lua",
                    "return tq.namespace('reverse_sources').Event:with_namespace(tq.namespace('reverse_sources.output'))",
                ),
            ])
        } else {
            Model::new(&[("demo/model.lua",&format!("local Event=tq.use('fixture_reverse_source').build('reverse_{mode}','{mode}',{copies});return Event:with_namespace(tq.namespace('reverse_{mode}.output'))")),("demo/reverse.lua",&helper)])
        };
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{mode}: {}", report["errors"]);
        let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
        let day = "2026-01-01T00:00:00Z";
        let mut old = json!([{"legacy_id":"same","recorded_at":day,"units":200,"note":"old","enabled":false},{"legacy_id":"old-only","recorded_at":day,"units":0,"note":"","enabled":false}]);
        let mut old_fields = vec!["legacy_id", "recorded_at", "units", "note", "enabled"];
        if copies {
            // Two copies of one event: the rows are keyed by their load number.
            for _ in 0..2 {
                old.as_array_mut()
                    .unwrap()
                    .push(json!({"legacy_id":"duplicate","recorded_at":day,"units":100}));
            }
            for (index, row) in old.as_array_mut().unwrap().iter_mut().enumerate() {
                row["load_id"] = json!(index + 1);
            }
            old_fields.insert(0, "load_id");
        }
        let current = json!([{"event_uuid":"same","created_at":day,"units":3,"note":"current","enabled":true},{"event_uuid":"new-only","created_at":day,"units":10,"note":null,"enabled":null},{"event_uuid":"","created_at":day,"units":0,"note":"","enabled":false}]);
        let row = |origin: &str, id: &str, amount: i32, comment: Value, enabled: Value| json!({"identity_source":origin,"identity_id":id,"source":origin,"native_id":id,"time":day,"amount":amount,"comment":comment,"enabled":enabled});
        let a = row("old", "same", 2, json!("old"), json!(false));
        let b = row("old", "old-only", 0, json!(""), json!(false));
        let c = row("current", "same", 3, json!("current"), json!(true));
        let n = row("current", "new-only", 10, Value::Null, Value::Null);
        let e = row("current", "", 0, json!(""), json!(false));
        let d = row("old", "duplicate", 1, Value::Null, Value::Null);
        let mut expected = match mode {
            "filtered" => vec![a, c, e],
            "archive" => vec![b, c, n, e],
            _ => vec![a, b, c, n, e],
        };
        if copies {
            expected.push(d);
        }
        let table = |name: &str, fields: &[&str], rows: Value| json!({"database":"DEFAULT","name":name,"fields":fields.iter().map(|name|json!({"name":name,"kind":"any"})).collect::<Vec<_>>(),"rows":rows});
        let fixture = json!({"tables":[table("OldEvents",&old_fields,old),table("CurrentEvents",&["event_uuid","created_at","units","note","enabled"],current)],"queries":[{"name":mode,"sql":query["sql"],"parameters":[],"expected":expected}]});
        assert_eq!(sql_execution::check(&fixture, false), 1);
    }
}

#[test]
fn h_author_scope_fixes_physical_names_and_exact_only_survives_new_properties() {
    let schema="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};ns.Item:with_namespace(ns).identifier=ns.Item:with_namespace(ns).id.key[1];ns.Item:with_namespace(ns):declare('amount',tq.Number);return ns.Item";
    let storage="local Item=tq.namespace('core').Item;tq.use('core',{only={'identifier','amount'},prefix='raw_'});local t=Item:materialized_as{database='storage',table='items'};t.RAW_ID=t.raw_identifier;t.RAW_AMOUNT=t.raw_amount;tq.namespace('dwh').ITEMS=t;return true";
    let view="local Item=tq.namespace('core').Item;local ns=tq.namespace('core');Item:with_namespace(ns:only{'identifier','amount'}):require_storage{from={tq.namespace('dwh').ITEMS}};tq.use(ns,{only={'identifier','amount'},rename={amount='quantity'}});return Item";
    let model = Model::new(&[
        ("demo/model.lua", view),
        ("demo/schema.lua", schema),
        ("demo/storage.lua", storage),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let compile = || {
        model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}))
    };
    let before = compile();
    let sql = before["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert!(
        shape.occurrences("column:RAW_ID") > 0
            && shape.occurrences("column:RAW_AMOUNT") > 0
            && shape.occurrences("alias:identifier") > 0
            && shape.occurrences("alias:quantity") > 0,
        "{sql}"
    );
    let changed = model.save(
        "demo/schema.lua",
        &schema.replace(
            "return ns.Item",
            "ns.Item:with_namespace(ns):declare('unselected',tq.String);return ns.Item",
        ),
    );
    assert_eq!(changed["errors"], json!([]), "{}", changed["errors"]);
    assert_eq!(compile()["sql"], before["sql"]);
}

#[test]
fn h_requirements_are_independent_of_each_other_and_of_source_selection() {
    let second = "local second=Item:materialized_as{database='main',table='other_items'}\nsecond.id=second.id.key[1];second.amount=second.amount\ndwh.OTHER=second\n";
    let mut baseline = None;
    for checks in [
        "",
        "Item:require_storage{}",
        "Item:require_storage()",
        "Item:require_storage{from={dwh.OTHER}}",
        "Item:require_storage{from={dwh.ITEMS}}\nItem:require_storage{from={dwh.OTHER}}",
        "Item:require_storage{from={dwh.ITEMS,dwh.OTHER}}",
    ] {
        let source = format!("{BINDING_SCHEMA}dwh.ITEMS=source\n{second}{checks}\nreturn Item");
        let model = Model::new(&[("demo/model.lua", &source)]);
        assert_errors(&model.rebuild(), &[]);
        let query = aggregate_sql(&model, "demo/model.lua");
        let sql = query["sql"].as_str().unwrap();
        assert!(
            sql.contains("\"items\"") && !sql.contains("other_items"),
            "{sql}"
        );
        if let Some(expected) = &baseline {
            assert_eq!(&query["sql"], expected);
        } else {
            baseline = Some(query["sql"].clone());
        }
    }
}

#[test]
fn h_dimension_examples_use_explicit_bindings_and_return_dimensions() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let files = ["schema", "storage", "main"].map(|name| {
        (
            format!("examples/dimensions/{name}.lua"),
            fs::read_to_string(sdk.join(format!("examples/dimensions/{name}.lua"))).unwrap(),
        )
    });
    let mut borrowed = files
        .iter()
        .map(|(path, source)| (path.as_str(), source.as_str()))
        .collect::<Vec<_>>();
    borrowed.push((
        "demo/model.lua",
        "return tq.namespace('dimension_queries').profiles:with_namespace(tq.namespace('dimension_query.profiles'))",
    ));
    let model = Model::new(&borrowed);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let mut results = serde_json::Map::new();
    for name in [
        "profiles",
        "confirmed",
        "sales",
        "bots",
        "inverse",
        "membership",
        "narrowed",
    ] {
        let named = report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0] == "dimension_queries" && row[1] == name)
            .unwrap();
        let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"saved":{"cell":named[2]["cell"],"namespace":"dimension_queries","name":name}},"scope":{"path":model.0.join("examples/dimensions/main.lua"),"namespace":format!("dimension_query.{name}")}}).to_string()]}));
        results.insert(name.into(), json!({"value":query["sql"]}));
    }
    let results = Value::Object(results);
    let table = |name: &str, fields: &[&str], rows: Value| json!({"database":"DEFAULT","name":name,"fields":fields.iter().map(|name|json!({"name":name,"kind":"any"})).collect::<Vec<_>>(),"rows":rows});
    let expected = json!({"profiles":[{"identifier":1,"email":"a@example.org","registered":"2026-01-01"},{"identifier":2,"email":null,"registered":null},{"identifier":3,"email":"","registered":"2026-01-02"},{"identifier":4,"email":"a@example.org","registered":"2026-01-03"}],"confirmed":[{"identifier":1,"confirmed":false},{"identifier":2,"confirmed":true},{"identifier":4,"confirmed":false}],"sales":[{"email":"a@example.org","revenue":25,"deals":3},{"email":"","revenue":0,"deals":1}],"bots":[{"name":"Automated agent"}],"narrowed":[{"identifier":2,"name":"Automated agent","upper_name":"ROBOT"}],"inverse":[{"deal":101,"email":"a@example.org"},{"deal":102,"email":"a@example.org"},{"deal":103,"email":null},{"deal":104,"email":null},{"deal":105,"email":"a@example.org"},{"deal":106,"email":null},{"deal":107,"email":""}],"membership":[{"identifier":1,"present":true,"email_is_null":false},{"identifier":2,"present":true,"email_is_null":true},{"identifier":3,"present":false,"email_is_null":false},{"identifier":4,"present":true,"email_is_null":false}]});
    let fixture = json!({"tables":[table("Users",&["user_id","name","email","registered","kind","confirmed"],json!([{"user_id":1,"name":"Alice","email":"a@example.org","registered":"2026-01-01","kind":"human","confirmed":false},{"user_id":2,"name":"Robot","email":null,"registered":null,"kind":"bot","confirmed":true},{"user_id":3,"name":"Carol","email":"","registered":"2026-01-02","kind":"human","confirmed":null},{"user_id":4,"name":"Dave","email":"a@example.org","registered":"2026-01-03","kind":"human","confirmed":false}])),table("Deals",&["deal_id","buyer_id","amount"],json!([{"deal_id":101,"buyer_id":1,"amount":10},{"deal_id":102,"buyer_id":1,"amount":10},{"deal_id":103,"buyer_id":2,"amount":30},{"deal_id":104,"buyer_id":null,"amount":40},{"deal_id":105,"buyer_id":4,"amount":5},{"deal_id":106,"buyer_id":999,"amount":50},{"deal_id":107,"buyer_id":3,"amount":0}]))],"queries":results.as_object().unwrap().iter().map(|(name,result)|json!({"name":name,"sql":result["value"],"parameters":[],"expected":expected[name]})).collect::<Vec<_>>()});
    assert_eq!(sql_execution::check(&fixture, false), 7);
}

const INVERSE_READER: &str = r#"

local ns=tq.namespace('schema')
tq.use(ns)
ns.Person=tq.dimension{key=tq.String};ns.Order=tq.dimension{key=tq.Number}
local Person=ns.Person:with_namespace(ns)
local Order=ns.Order:with_namespace(ns)

Person:declare('uid',tq.String,{inverse=true})
Order.identifier=Order.id.key[1]
Order:declare('buyer',ns.Person|nil)
local dwh=tq.namespace('dwh')
local function people_table(name,table)
  local t=ns.Person:materialized_as{database='main',table=table}
  t.id=t.id.key[1]
  t.uid=t.uid:upper():with_inverse(function(v) return v:lower() end)
  dwh[name]=t
end
people_table('PEOPLE','people')
people_table('Z_ARCHIVE','archived_people')
local orders=ns.Order:materialized_as{database='main',table='orders'}
orders.id=orders.id.key[1]
orders.fk=orders.buyer.uid
dwh.ORDERS=orders
ns.Person:require_storage{from={dwh.PEOPLE}}
ns.Order:require_storage{from={dwh.ORDERS}}
return Order:filter(true):with_namespace(ns:only{'identifier','buyer'})
"#;

fn late_people_recovery() -> String {
    const RECOVERY: &str = "ns.Person:require_storage{from={dwh.PEOPLE}}\n";
    INVERSE_READER.replace(RECOVERY, "").replace(
        "return Order:filter(true)",
        &format!("{RECOVERY}return Order:filter(true)"),
    )
}

#[test]
fn h_inverse_reader_uses_the_selected_key_implementation_and_keeps_missing_orders() {
    let late = late_people_recovery();
    let mut returns = Vec::new();
    let mut queries = Vec::new();
    for (name, source) in [("early recovery", INVERSE_READER), ("late recovery", &late)] {
        let model = Model::new(&[("demo/model.lua", source)]);
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{name}: {}", report["errors"]);
        let published_return = report["names"].as_array().unwrap().iter().find(|row| {
            row[0] == json!({"kind":"project","value":{"kind":"module_return","value":"demo.model"}})
        }).expect("saved module return");
        returns.push(
            published_return[2]["cell"]
                .as_str()
                .expect("saved module return CellId")
                .to_owned(),
        );
        let query = model.rpc(
            "typeql/explorer",
            json!({"args":["--compile",json!({"selector":{"path": model.0.join("demo/model.lua")}}).to_string()]}),
        );
        let sql = query["sql"].as_str().expect("lookup SQL");
        let shape = sql_execution::profile(sql);
        assert!(shape.occurrences("table:\"main\".\"people\"") > 0, "{sql}");
        assert!(
            shape.occurrences(r#"table:"main"."archived_people""#) == 0,
            "{sql}"
        );
        queries.push(
            json!({"name": name,"sql":sql,"parameters":query["parameters"],
                            "expected":[{"identifier":1,"buyer":r#"{"type":{"@base":["schema","Person"]},"key":["p1"]}"#},{"identifier":2,"buyer":null}]}),
        );
    }
    assert_eq!(returns[0], returns[1]);
    assert_eq!(queries[0]["sql"], queries[1]["sql"]);
    assert_eq!(queries[0]["parameters"], queries[1]["parameters"]);
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [
                    {"database":"main","name":"people","fields":[{"name":"id","kind":"string"},{"name":"uid","kind":"string"}],
                     "rows":[{"id":"p1","uid":"P1"}]},
                    {"database":"main","name":"orders","fields":[{"name":"id","kind":"number"},{"name":"fk","kind":"string"}],
                     "rows":[{"id":1,"fk":"p1"},{"id":2,"fk":"missing"}]}
                ],
                "queries":queries
            }),
            false
        ),
        2
    );
}

fn inverse_reader_error(source: &str, expected: &str) {
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{}", report["errors"]);
    assert_eq!(errors[0]["message"], expected);
    // All automatic implementations and the successful requirements remain
    // published, exactly as if the invalid Order requirement were absent.
    let omitted = source
        .lines()
        .filter(|line| !line.starts_with("ns.Order:require_storage"))
        .collect::<Vec<_>>()
        .join("\n");
    let valid = Model::new(&[("demo/model.lua", &omitted)]).rebuild();
    assert_errors(&valid, &[]);
    let bindings = |report: &Value| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0]["kind"] == "project" && row[0]["value"]["kind"] == "binding")
            .map(|row| row[0].clone())
            .collect::<Vec<_>>()
    };
    let expected_bindings = bindings(&valid);
    assert!(!expected_bindings.is_empty());
    assert_eq!(bindings(&report), expected_bindings);
}

#[test]
fn h_inverse_reader_rejects_a_target_without_published_tables() {
    let missing = late_people_recovery()
        .replace("ns.Person:require_storage{from={dwh.PEOPLE}}\n", "")
        .replace("  dwh[name]=t", "  -- keep both implementations local");
    inverse_reader_error(&missing, "Order.buyer: у Person нет физической реализации");
}

#[test]
fn h_inverse_reader_rejects_tables_of_another_set() {
    // The explicit list for Order cannot include the target of Order.buyer.
    inverse_reader_error(
        &INVERSE_READER.replace(
            "ns.Order:require_storage{from={dwh.ORDERS}}",
            "ns.Order:require_storage{from={dwh.ORDERS,dwh.Z_ARCHIVE}}",
        ),
        "Order: from перечисляет только таблицы Order и его частей; dwh.Z_ARCHIVE хранит Person",
    );
}

/// A computed metric may look up a fact of its own dimension through a
/// declared inverse; the recovered key is the only physical input.
const SELF_INVERSE_READER: &str = r#"

local ns=tq.namespace('schema')
tq.use(ns)
ns.Person=tq.dimension{key=tq.Number}
local Person=ns.Person:with_namespace(ns)
Person.identifier=Person.id.key[1]
Person:declare('uid',tq.String,{inverse=true})
Person.manager=Person.uid:inverse(Person.uid:lower())
local people=ns.Person:materialized_as{database='main',table='people'}
people.id=people.id.key[1]
people.uid=people.uid
tq.namespace('dwh').PEOPLE=people
ns.Person:require_storage{from={tq.namespace('dwh').PEOPLE}}
return Person
"#;

#[test]
fn h_inverse_reader_can_use_its_own_anchored_key() {
    let model = Model::new(&[("demo/model.lua", SELF_INVERSE_READER)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",json!({"selector":{"path": model.0.join("demo/model.lua")}}).to_string()]}),
    );
    let sql = query["sql"].as_str().expect("lookup SQL");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":[{"database":"main","name":"people","fields":[{"name":"id","kind":"number"},{"name":"uid","kind":"string"}],
                           "rows":[{"id":1,"uid":"p1"},{"id":2,"uid":"P1"},{"id":3,"uid":"P3"}]}],
                "queries":[{"name":"same dimension inverse", "sql":sql,"parameters":query["parameters"],
                            "expected":[
                                {"identifier":1,"uid":"p1","manager":r#"{"type":{"@base":["schema","Person"]},"key":[1]}"#},
                                {"identifier":2,"uid":"P1","manager":r#"{"type":{"@base":["schema","Person"]},"key":[1]}"#},
                                {"identifier":3,"uid":"P3","manager":null}
                            ]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn h_cli_sql_compiles_the_requested_view_and_reports_failures() {
    let source = format!(
        r#"{BINDING_SCHEMA}
dwh.ITEMS=source;Item:require_storage{{from={{dwh.ITEMS}}}}
return Item"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let plain = model.command(&["sql", "demo/model.lua"]);
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let sql = String::from_utf8(plain.stdout).unwrap();
    assert!(
        sql_execution::profile(&sql).occurrences("table:\"main\".\"items\"") > 0,
        "{sql}"
    );
    let json = model.command(&["sql", "demo/model.lua", "--json"]);
    assert!(
        json.status.success(),
        "{}",
        String::from_utf8_lossy(&json.stderr)
    );
    let compiled: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(compiled["sql"].as_str().unwrap(), sql.trim());
    assert!(!model.command(&["sql", "--list"]).status.success());
    let bad = model.save(
        "demo/model.lua",
        &source.replace("return Item", "return true"),
    );
    assert_eq!(bad["errors"], json!([]));
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "typeql-lsp: saved file has no returned dimension\n"
    );
}

#[test]
fn d9_sql_rejects_ambiguous_visible_columns() {
    // The table and storage requirement live in a file that does not import the
    // alternative metric; only the displaying file sees both.
    let storage = format!(
        "{BINDING_SCHEMA}dwh.ITEMS=source;Item:require_storage{{from={{dwh.ITEMS}}}}\nreturn Item"
    );
    let source = r#"local Item=tq.namespace('core').Item
local ns=tq.namespace('core');tq.use(ns)
local alternative=tq.namespace('alternative');Item:with_namespace(alternative).amount=Item:with_namespace(ns).amount+1;tq.use(alternative)
return Item"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/storage.lua", &storage)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(!output.status.success());
    let path = typeql_lsp::platform::normalized(&model.0.join("demo/model.lua"));
    let diagnostic = "ambiguous metric amount in dimension display: alternative.amount (demo/model.lua:3), core.amount (demo/storage.lua:4)";
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("typeql-lsp: {diagnostic}\n")
    );
    let check = model.command(&["check"]);
    assert_eq!(check.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(
        report["errors"],
        json!([{"path": path, "line": 4, "message": diagnostic}])
    );
}

#[test]
fn h_explicit_grouped_decoder_distinguishes_copies_of_one_event() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let helper = fs::read_to_string(sdk.join("spec/reverse_source_copies_fixture.lua")).unwrap();
    let model=Model::new(&[("demo/copies.lua",&helper),("demo/model.lua","local Event=tq.use('fixture_copies').build('copies');return Event:with_namespace(tq.namespace('copies'))")]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    let fixture = json!({"tables":[{"database":"DEFAULT","name":"EventCopies","fields":[{"name":"load_id","kind":"number"},{"name":"native_id","kind":"string"},{"name":"units","kind":"number"}],"rows":[{"load_id":1,"native_id":"duplicate","units":100},{"load_id":2,"native_id":"duplicate","units":100},{"load_id":3,"native_id":"another","units":0}]}],"queries":[{"name":"explicit copies grouping","sql":query["sql"],"parameters":[],"expected":[{"identifier":"duplicate","amount":1},{"identifier":"another","amount":0}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn h_unstored_nullable_property_is_an_error_until_narrowed_or_stored() {
    let missing = format!("{BINDING_SCHEMA}Item:declare('label',tq.String|nil);dwh.ITEMS=source;Item:require_storage{{from={{dwh.ITEMS}}}};return Item");
    let model = Model::new(&[("demo/model.lua", &missing)]);
    assert_errors(
        &model.rebuild(),
        &["Item.label: ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой"],
    );
    // A view narrows the promise; the unrecovered property has no physical
    // implementation and is not silently null.
    let narrowed = missing.replace(
        "Item:require_storage{from={dwh.ITEMS}}",
        "Item:with_namespace(ns:only{'identifier','amount'}):require_storage{from={dwh.ITEMS}}",
    );
    let report = model.save("demo/model.lua", &narrowed);
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "typeql-lsp: no storage is selected for metric label in display column label (demo/model.lua:8)\n"
    );
    let stored = missing.replace(
        "dwh.ITEMS=source;",
        "source.label=source.label;dwh.ITEMS=source;",
    );
    let report = model.save("demo/model.lua", &stored);
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    let fixture = json!({"tables":[{"database":"main","name":"items","fields":[{"name":"id","kind":"number"},{"name":"amount","kind":"number"},{"name":"label","kind":"string"}],"rows":[{"id":1,"amount":0,"label":"stored"},{"id":2,"amount":5,"label":null}]}],"queries":[{"name":"stored nullable column","sql":query["sql"],"parameters":[],"expected":[{"identifier":1,"amount":0,"label":"stored"},{"identifier":2,"amount":5,"label":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn h_local_tables_are_unavailable_and_same_requirement_can_be_repeated() {
    let model = Model::new(&[("demo/model.lua", &format!("{BINDING_SCHEMA}return Item"))]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("no storage is selected"), "{message}");
    let source = format!(
        r#"{BINDING_SCHEMA}
dwh.ITEMS=source
local function decode() Item:require_storage{{from={{dwh.ITEMS}}}} end
decode()
return Item"#
    );
    let recovery_bindings = |report: &Value| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0]["value"]["kind"] == "recovery")
            .map(|row| {
                row[0]["value"]["value"]["binding"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    for compile_first in [false, true] {
        let model = Model::new(&[("demo/model.lua", &source)]);
        let accepted = model.rebuild();
        assert_eq!(accepted["errors"], json!([]));
        let original_bindings = recovery_bindings(&accepted);
        assert!(!original_bindings.is_empty());
        let original = compile_first.then(|| aggregate_sql(&model, "demo/model.lua"));
        let report = model.save(
            "demo/model.lua",
            &source.replace("return Item", "decode();return Item"),
        );
        assert_eq!(report["errors"], json!([]));
        assert!(original_bindings.is_subset(&recovery_bindings(&report)));
        let compiled = aggregate_sql(&model, "demo/model.lua");
        assert!(compiled["sql"].as_str().unwrap().contains("items"));
        if let Some(original) = original {
            assert_eq!(compiled["sql"], original["sql"]);
        }
    }
}

#[test]
fn h_catalog_literals_attributes_and_storage_edits_use_typed_owned_bindings() {
    let schema="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};local item=ns.Item:with_namespace(ns);item.identifier=item.id.key[1];item:declare('title',tq.String);item:declare('enabled',tq.Bool|nil);item:declare('amount',tq.Number);return ns.Item";
    let storage="tq.use('core');local Item=tq.namespace('core').Item;local c=tq.catalog{schema=Item,rows={{ID=0,TITLE='',ENABLED=false,AMOUNT=0},{ID=1,TITLE='one',AMOUNT=5}}};c.ID=c.id.key[1];c.TITLE=c.title;c.ENABLED=c.enabled;c.AMOUNT=c.amount;tq.namespace('dwh').ITEMS=c;return true";
    let entry="tq.use('core');local Item=tq.namespace('core').Item;Item:require_storage{from={tq.namespace('dwh').ITEMS}};return Item:with_namespace(tq.namespace('core'))";
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/schema.lua", schema),
        ("demo/storage.lua", storage),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let logical_cells_before = logical_cells(&model, "core::");
    assert!(!logical_cells_before.is_empty());
    let compile = || {
        model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}))
    };
    let a = compile();
    let sql = a["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert!(
        shape.occurrences("string:one") > 0
            && shape.occurrences("literal:false") > 0
            && shape.occurrences("cast_null:BOOLEAN") > 0,
        "{sql}"
    );
    assert!(shape.occurrences("function:ROW_NUMBER") == 0);
    let fixture = |query: &Value, title: &str| json!({"tables":[],"queries":[{"name":"catalog literals","sql":query["sql"],"parameters":[],"expected":[{"identifier":0,"title":"","enabled":false,"amount":0},{"identifier":1,"title":title,"enabled":null,"amount":5}]}]});
    assert_eq!(sql_execution::check(&fixture(&a, "one"), false), 1);
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(compile()["sql"], a["sql"]);
    let second = model.save("demo/storage.lua", &storage.replace("'one'", "'changed'"));
    assert_eq!(second["errors"], json!([]));
    for name in ["identifier", "title", "enabled", "amount"] {
        assert_eq!(metric(&first, "core", name), metric(&second, "core", name));
    }
    // Only the table cell changes; no logical cell is created.
    assert_eq!(logical_cells(&model, "core::"), logical_cells_before);
    let b = compile();
    assert_ne!(a["sql"], b["sql"]);
    assert_eq!(sql_execution::check(&fixture(&b, "changed"), false), 1);
    let escaped = storage.replace("'one'", r#""O'Reilly\\path""#);
    let report = model.save("demo/storage.lua", &escaped);
    assert_eq!(report["errors"], json!([]));
    let quoted = compile();
    assert!(quoted["sql"].as_str().unwrap().contains("O''Reilly"));
    assert_eq!(
        sql_execution::check(&fixture(&quoted, r"O'Reilly\path"), false),
        1
    );
    for (rows, cause) in [
        (
            "{{ID=1,TITLE='x',AMOUNT='bad'}}",
            "catalog value does not belong to column AMOUNT",
        ),
        (
            "{{ID=1,AMOUNT=1}}",
            "catalog value does not belong to column TITLE",
        ),
        (
            "{{ID=1,TITLE='x',AMOUNT=1,UNKNOWN=false}}",
            "catalog record names no column UNKNOWN",
        ),
        (
            "{{ID=1,TITLE={},AMOUNT=1}}",
            "catalog values must be scalar literals",
        ),
        (
            "{{ID=1,TITLE='x',AMOUNT=math.huge}}",
            "catalog literals must be finite",
        ),
    ] {
        let bad = storage.replace(
            "{{ID=0,TITLE='',ENABLED=false,AMOUNT=0},{ID=1,TITLE='one',AMOUNT=5}}",
            rows,
        );
        let report = model.save("demo/storage.lua", &bad);
        assert_errors(&report, &[cause]);
    }
    let empty = storage.replace(
        "{{ID=0,TITLE='',ENABLED=false,AMOUNT=0},{ID=1,TITLE='one',AMOUNT=5}}",
        "{}",
    );
    let report = model.save("demo/storage.lua", &empty);
    assert_eq!(report["errors"], json!([]));
    let query = compile();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{"name":"empty catalog","sql":query["sql"],"parameters":[],"expected":[]}]}),
            false
        ),
        1
    );
}

#[test]
fn h_catalog_lowers_exact_large_integer_ids_and_false() {
    let source = r#"
local ns = tq.namespace('flags')
ns.Flag = tq.dimension{key=tq.Integer}
local flag = ns.Flag:with_namespace(ns)
tq.use(ns)
flag.identifier=flag.id.key[1]
flag:declare('enabled', tq.Bool)
local catalog = tq.catalog{schema = ns.Flag, rows = {
    {ID = 9007199254740992, ENABLED = true},
    {ID = 9007199254740993, ENABLED = false},
}}
catalog.ID = catalog.id.key[1]
catalog.ENABLED = catalog.enabled
tq.namespace('dwh').FLAGS = catalog
ns.Flag:require_storage{from={tq.namespace('dwh').FLAGS}}
return flag"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let fixture = json!({"tables": [], "queries": [{
        "name": "exact integer catalog identities",
        "sql": String::from_utf8(output.stdout).unwrap(),
        "parameters": [],
        "expected": [
            {"identifier": 9007199254740992_i64, "enabled": true},
            {"identifier": 9007199254740993_i64, "enabled": false},
        ]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn h_catalog_copies_are_their_own_base_and_group_by_the_copied_id() {
    // Copies of one item are rows of their own base keyed by LOAD_ID; the
    // items are the image of the copied id.
    let source = r#"local ns=tq.namespace('core');tq.use(ns);tq.set_default_namespace(ns)
ns.ItemCopy=tq.dimension{key=tq.Number};local Copy=ns.ItemCopy
Copy:declare('identifier',tq.String)
local source=tq.catalog{schema=Copy,rows={{LOAD_ID=1,ID='same'},{LOAD_ID=2,ID='same'},{LOAD_ID=3,ID=''}}}
source.LOAD_ID=source.id.key[1];source.ID=source.identifier
tq.namespace('dwh').COPIES=source
Copy:require_storage{from={tq.namespace('dwh').COPIES}}
local items=Copy.identifier:image{'identifier'}
items.copies=Copy:count{by=Copy.identifier}
return items"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    let sql = query["sql"].as_str().unwrap();
    assert!(
        sql_execution::profile(sql).occurrences("set:union_all") > 0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{"name":"explicit duplicate grouping","sql":sql,"parameters":[],"expected":[{"identifier":"same","copies":2},{"identifier":"","copies":1}]}]}),
            false
        ),
        1
    );
}

#[test]
fn h_builtin_examples_catalogs_and_typed_sql_keep_original_expected_rows() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let source = fs::read_to_string(sdk.join("examples/dimensions/builtins.lua")).unwrap();
    let schema = fs::read_to_string(sdk.join("examples/dimensions/builtin_schema.lua")).unwrap();
    let model = Model::new(&[
        ("examples/dimensions/builtins.lua", &source),
        ("examples/dimensions/builtin_schema.lua", &schema),
        (
            "demo/model.lua",
            "return tq.namespace('builtin_queries').countries:with_namespace(tq.namespace('builtin_query.countries'))",
        ),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let output = model.raw(
        "local json=require('typeql.json');print(json.encode(require('spec.dimension_sql_fixtures').groups.builtins))",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut fixture: Value = serde_json::from_slice(&output.stdout).unwrap();
    for query in fixture["queries"].as_array_mut().unwrap() {
        let (namespace, name) = query["selector"]
            .as_str()
            .unwrap()
            .rsplit_once('.')
            .unwrap();
        let named = report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0] == namespace && row[1] == name)
            .unwrap();
        let packet = json!({
            "selector":{"saved":{"cell":named[2]["cell"],"namespace":namespace,"name":name}},
            "scope":{"path":model.0.join("examples/dimensions/builtins.lua"),"namespace":query["view"]}
        });
        let compiled = model.rpc(
            "typeql/explorer",
            json!({"args":["--compile",packet.to_string()]}),
        );
        assert!(compiled["sql"].is_string(), "{name}: {compiled}");
        query["name"] = json!(name);
        query["sql"] = compiled["sql"].clone();
        query["parameters"] = compiled["parameters"].clone();
    }
    assert_eq!(sql_execution::check(&fixture, false), 9);
}

#[test]
fn h_named_table_and_catalog_handles_keep_false_and_null_and_selected_column_names() {
    let source = r#"local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Number};local item=ns.Item:with_namespace(ns);tq.use(ns)
item.identifier=item.id.key[1];item:declare('value',tq.Bool|nil);item:declare('origin',tq.value(tq.String,'stored')|tq.value(tq.String,'finite'))
local stored=ns.Item:filter(ns.Item.origin:eq('stored')):materialized_as{database='main',table='items'};stored.id=stored.id.key[1];stored.value=stored.value;tq.namespace('dwh').STORED=stored
local finite=tq.catalog{schema=ns.Item:filter(ns.Item.origin:eq('finite')),rows={{code=2,value=false},{code=3}}};finite.code=finite.id.key[1];finite.value=finite.value;tq.namespace('dwh').FINITE=finite
ns.Item:with_namespace(ns:only{'identifier','value'}):require_storage{from={tq.namespace('dwh').STORED,tq.namespace('dwh').FINITE}};return item:with_namespace(ns:only{'identifier','value'})"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    assert!(query["sql"].as_str().unwrap().contains("UNION ALL"));
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[{"database":"main","name":"items","fields":[{"name":"id","kind":"number"},{"name":"value","kind":"boolean"}],"rows":[{"id":1,"value":true}]}],"queries":[{"name":"table and finite named handles","sql":query["sql"],"parameters":[],"expected":[{"identifier":1,"value":true},{"identifier":2,"value":false},{"identifier":3,"value":null}]}]}),
            false
        ),
        1
    );
    let bad = source.replace("{code=3}", "{id=3}");
    let report = model.save("demo/model.lua", &bad);
    let missing = "catalog record names no column id";
    assert_errors(&report, &[missing]);
    assert_eq!(report["errors"][0]["line"], 4);
    let another = bad.replace(
        "ns.Item:with_namespace(ns:only",
        "local unrelated=tq.catalog{schema=ns.Item:filter(ns.Item.origin:eq('finite')),rows={{id=3}}};unrelated.code=unrelated.id.key[1];tq.namespace('dwh').UNRELATED=unrelated\nns.Item:with_namespace(ns:only",
    );
    let report = model.save("demo/model.lua", &another);
    assert_errors(&report, &[missing, missing]);
    assert_eq!(report["errors"][0]["line"], 4);
    assert_eq!(report["errors"][1]["line"], 5);
    assert_eq!(model.save("demo/model.lua", source)["errors"], json!([]));
}

#[test]
fn h_two_named_catalogs_with_one_schema_keep_distinct_stable_physical_keys() {
    // Two catalogs store the two parts of Item; equal stored IDs stay
    // distinct facts through explicit inverses of their prefixed identity.
    let source = r#"local ns=tq.namespace('core');local Item=tq.dimension{key=tq.String};ns.Item=Item;local item=Item:with_namespace(ns);tq.use(ns)
item.identifier=item.id.key[1];item:declare('value',tq.Number);item:declare('side',tq.value(tq.String,'left')|tq.value(tq.String,'right'))
local left=tq.catalog{schema=Item:filter(Item.side:eq('left')),rows={{ID='same',VALUE=1}}};left.ID=left.id.key[1]:substring(6):with_inverse(function(v) return 'left/'..v end);left.VALUE=left.value;tq.namespace('dwh').LEFT=left
local right=tq.catalog{schema=Item:filter(Item.side:eq('right')),rows={{ID='same',VALUE=2}}};right.ID=right.id.key[1]:substring(7):with_inverse(function(v) return 'right/'..v end);right.VALUE=right.value;tq.namespace('dwh').RIGHT=right
Item:with_namespace(ns:only{'identifier','value'}):require_storage{from={tq.namespace('dwh').LEFT,tq.namespace('dwh').RIGHT}};return item:with_namespace(ns:only{'identifier','value'})"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let compile = || {
        model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}))
    };
    let logical_cells_before = logical_cells(&model, "core::");
    assert!(!logical_cells_before.is_empty());
    let before = compile();
    let before_sql = before["sql"].as_str().unwrap();
    let shape = sql_execution::sql_metrics(before_sql);
    assert_eq!(shape["union_alls"], 1, "{before_sql}");
    assert_eq!(shape["array_values"], 0, "{before_sql}");
    let fixture = |query: &Value, value: i64| json!({"tables":[],"queries":[{"name":"two named finite supports","sql":query["sql"],"parameters":[],"expected":[{"identifier":"left/same","value":1},{"identifier":"right/same","value":value}]}]});
    assert_eq!(sql_execution::check(&fixture(&before, 2), false), 1);
    let second = model.save("demo/model.lua", &source.replace("VALUE=2", "VALUE=3"));
    assert_eq!(second["errors"], json!([]));
    // Only the catalog cells change; no logical cell is created.
    assert_eq!(logical_cells(&model, "core::"), logical_cells_before);
    assert_eq!(metric(&first, "core", "identifier"), metric(&second, "core", "identifier"));
    let after = compile();
    assert_ne!(before["sql"], after["sql"]);
    assert_eq!(sql_execution::check(&fixture(&after, 3), false), 1);
    // Publishing the second catalog under the first name is a duplicate
    // object key; the requirement then lists one part twice.
    let duplicate = source.replace("dwh').RIGHT", "dwh').LEFT");
    let failed = model.save("demo/model.lua", &duplicate);
    assert_errors(
        &failed,
        &[
            "duplicate export dwh.LEFT",
            "Item: не доказано, что части dwh.LEFT покрывают Item",
        ],
    );
    assert_eq!(failed["errors"][0]["line"], 4);
}

#[test]
fn h_catalog_columns_and_same_name_namespace_objects_use_explicit_views() {
    // The column formula `source.raw` reads the metric raw, not the
    // namespace object core.raw.
    let source = r#"local ns=tq.namespace('core');ns.raw=tq.String;ns.Item=tq.dimension{key=tq.Number};local Item=ns.Item;local item=Item:with_namespace(ns);tq.use(ns)
item.identifier=item.id.key[1];item:declare('raw',tq.String);item:declare('amount',tq.Number)
local source=tq.catalog{schema=Item,rows={{ID=1,RAW='sample',AMOUNT=3}}};source.ID=source.id.key[1];source.RAW=source.raw;source.AMOUNT=source.amount;tq.namespace('dwh').ITEMS=source
Item:require_storage{from={tq.namespace('dwh').ITEMS}}
local shown=tq.file_namespace('shown');local out=Item:with_namespace(shown);out.identifier=item.id.key[1];out.raw=item.raw;out.doubled=item.amount*2;return out"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    assert!(report["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row[0] == "core" && row[1] == "raw"));
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{"name":"explicit physical column scope","sql":query["sql"],"parameters":[],"expected":[{"identifier":1,"raw":"sample","doubled":6}]}]}),
            false
        ),
        1
    );
}

#[test]
fn h_catalog_boolean_inverse_identity_keeps_false_as_a_fact() {
    let source = r#"local ns=tq.namespace('flags');ns.Flag=tq.dimension{key=tq.Bool};local flag=ns.Flag:with_namespace(ns)
tq.use(ns);flag.identifier=flag.id.key[1];local source=tq.catalog{schema=ns.Flag,rows={{ID=false},{ID=true}}};source.ID=source.id.key[1];tq.namespace('dwh').FLAGS=source
ns.Flag:require_storage{from={tq.namespace('dwh').FLAGS}};return flag"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query=model.rpc("typeql/explorer",json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/model.lua")}}).to_string()]}));
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{"name":"false fact identity","sql":query["sql"],"parameters":[],"expected":[{"identifier":false},{"identifier":true}]}]}),
            false
        ),
        1
    );
}

#[test]
fn h_filtered_recovery_does_not_supply_the_base_population() {
    let source = r#"
local ns=tq.namespace('subset');ns.Item=tq.dimension{key=tq.Number};local Item=ns.Item
tq.set_default_namespace(ns);tq.use(ns)
Item.identifier=Item.id.key[1];Item:declare('amount',tq.Number)
local Positive=Item:filter(Item.amount:gt(0))
local physical=Positive:materialized_as{database='main',table='positive_items'}
physical.id=physical.id.key[1];physical.amount=physical.amount
tq.namespace('dwh').POSITIVE=physical
Positive:require_storage{from={tq.namespace('dwh').POSITIVE}}
return Item:with_namespace(ns)"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(
        !output.status.success(),
        "subset recovery supplied the base population: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("no storage is selected"), "{message}");
    let subset = source.replace(
        "return Item:with_namespace(ns)",
        "return Positive:with_namespace(ns)",
    );
    let model = Model::new(&[("demo/model.lua", &subset)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let query = model.command(&["sql", "demo/model.lua"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    let fixture = json!({"tables":[{"database":"main","name":"positive_items","fields":[{"name":"id","kind":"number"},{"name":"amount","kind":"number"}],"rows":[{"id":1,"amount":5}]}],"queries":[{"name":"exact filtered recovery","sql":sql,"parameters":[],"expected":[{"identifier":1,"amount":5}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn model_code_cannot_read_inferred_types_or_semantic_proofs() {
    let source = "local ns=tq.namespace('core');ns.Row=tq.dimension{key=tq.Integer};local Row=ns.Row:with_namespace(ns);Row:declare('amount',tq.Number);Row.result=Row.amount+1;";
    let typed = format!("{source} local measured=tq.type_of(Row.result);return Row");
    let model = Model::new(&[("demo/model.lua", &typed)]);
    let rejected = model.rebuild();
    assert_eq!(
        rejected["errors"][0]["message"], "tq.type_of is not part of the API",
        "{rejected}"
    );

    let proof = format!("{source} local checked=tq.is_subtype(tq.Number,tq.Number);return Row");
    let rejected = model.save("demo/model.lua", &proof);
    assert_eq!(
        rejected["errors"][0]["message"], "tq.is_subtype is not part of the API",
        "{rejected}"
    );

    let method = format!("{source} local measured=Row.result:returns();return Row");
    let rejected = model.save("demo/model.lua", &method);
    assert_eq!(
        rejected["errors"][0]["message"], "no method returns for receiver",
        "{rejected}"
    );

    let current = model.save(
        "demo/model.lua",
        &format!("{source} ns.NullType=(tq.Empty|nil);return Row"),
    );
    assert_eq!(current["errors"], json!([]), "{current}");
    let result = model.rpc(
        "typeql/inspect",
        json!({"cell":metric(&current,"core","result")}),
    );
    assert_eq!(
        result["result"]["type"]["Metric"]["result"],
        json!({"Base":{"Builtin":"Number"}}),
        "{result}"
    );
    let null_type = current["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "core" && row[1] == "NullType")
        .unwrap();
    let inspected = model.rpc("typeql/inspect", json!({"cell":null_type[2]["cell"]}));
    assert_eq!(
        inspected["result"]["type"]["Set"],
        json!({"Base":{"Builtin":"Null"}}),
        "{inspected}"
    );
}

#[test]
fn a_provably_empty_receiver_has_no_applicable_metric() {
    let source = r#"

local ns=tq.use('empty_receiver')
tq.set_default_namespace(ns)
ns.User=tq.dimension{key=tq.Integer}
ns.Deal=tq.dimension{key=tq.Integer}
local User,Deal=ns.User,ns.Deal
User.x=1
Deal.x=2
local valid=Deal:filter(true).x
local unused=Deal:filter(false).x
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    let messages: Vec<_> = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        ["metric x is not applicable to receiver domain"],
        "{}",
        report["errors"]
    );
}

#[test]
fn a_unit_fact_resolves_dot_access_as_a_metric() {
    let source = r#"

local ns=tq.use('unit_fact')
tq.set_default_namespace(ns)
tq.Unit.x=3
local valid=tq.unit.x
local missing=tq.unit.absent
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    let messages: Vec<_> = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["no metric absent"], "{}", report["errors"]);
}

#[test]
fn namespace_method_names_also_address_objects() {
    let source = r#"

local ns=tq.namespace('method_names')
ns.Row=tq.dimension{key=tq.Integer}
ns.Row:with_namespace(ns):declare('amount',tq.Number)
local out=tq.namespace('aliased_objects')
out:include(ns:only{'amount'}:hide{}:rename{amount='imported'}:prefix('p_'):suffix('_s'))
for _, name in ipairs{'include','only','hide','rename','prefix','suffix'} do
  ns[name]=ns.Row
  out[name]=ns[name]
end
return out.include:with_namespace(out)
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["p_imported_s"]
    );
}

#[test]
fn h_aggregate_storage_retains_the_summary_but_requires_original_metrics_to_restore_rows() {
    let storage = r#"

local schema = tq.namespace('storage_contract')
tq.use(schema)
tq.set_default_namespace(schema)
schema.Item = tq.dimension{key=tq.Number}
local Item = schema.Item:with_namespace(schema)
Item.identifier=Item.id.key[1]
Item:declare('amount', tq.Number)
local sum = Item.amount:sum()
local summary_rows = sum:defined()
summary_rows.total = sum
schema.SummaryRows = summary_rows
local stored = schema.SummaryRows:materialized_as{database='main', table='item_summary'}
stored.total = stored.total
local dwh = tq.namespace('dwh')
dwh.SUMMARY = stored
"#;
    // The one-row summary table has an empty row key and restores the
    // summary set and its stored total.
    let valid = format!(
        r#"{storage}
schema.SummaryRows:require_storage{{from={{dwh.SUMMARY}}}}
return schema.SummaryRows:with_namespace(schema)
"#
    );
    let model = Model::new(&[("demo/model.lua", &valid)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let compiled = aggregate_sql(&model, "demo/model.lua");
    let group = json!({
        "tables":[{
            "database":"main", "name":"item_summary",
            "fields":[{"name":"total","kind":"number"}], "rows":[{"total":13}]
        }],
        "queries":[{
            "name":"stored summary", "sql":compiled["sql"], "parameters":compiled["parameters"],
            "expected":[{"total":13}]
        }]
    });
    assert_eq!(sql_execution::check(&group, false), 1);

    let invalid = format!(
        r#"{storage}
schema.Item:require_storage{{from={{dwh.SUMMARY}}}}
return Item
"#
    );
    let report = Model::new(&[("demo/model.lua", &invalid)]).rebuild();
    assert_errors(
        &report,
        &["Item: from перечисляет только таблицы Item и его частей; dwh.SUMMARY хранит Unit"],
    );
}

#[test]
fn saved_relation_union_and_metric_relation_sql_are_stable_across_independent_builds() {
    let test_models = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec/sql_models");
    let grouped_report = fs::read_to_string(test_models.join("grouped_report.lua")).unwrap();
    let support = fs::read_to_string(test_models.join("support.lua")).unwrap();
    let sample = fs::read_to_string(test_models.join("sample.lua")).unwrap();
    let union = fs::read_to_string(test_models.join("set_union.lua")).unwrap();
    let imports = fs::read_to_string(test_models.join("imports.lua")).unwrap();
    let money = fs::read_to_string(test_models.join("money.lua")).unwrap();
    let build = |source| {
        let model = Model::new(&[
            ("demo/model.lua", source),
            ("support.lua", &support),
            ("grouped_report.lua", &grouped_report),
            ("sample.lua", &sample),
            ("set_union.lua", &union),
            ("imports.lua", &imports),
            ("money.lua", &money),
        ]);
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{report}");
        (model, report)
    };
    let select = |model: &Model, report: &Value, namespace: &str, name: &str, logical: bool| {
        let saved = report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry[0] == namespace && entry[1] == name)
            .unwrap();
        let packet = json!({
            "method":"display",
            "selector":{"saved":{"cell":saved[2]["cell"],"namespace":namespace,"name":name}},
            "scope":{"path":model.0.join("demo/model.lua"),"namespace":if logical {
                format!("{namespace}.logical_identifiers")
            } else {
                format!("{namespace}.{name}")
            }}
        });
        let command = if logical { "--explorer" } else { "--compile" };
        model.rpc(
            "typeql/explorer",
            json!({"args":[command,packet.to_string()]}),
        )
    };
    let compile = |model: &Model, report: &Value, namespace: &str, name: &str| {
        select(model, report, namespace, name, false)
    };
    let view_source = "tq.use('sql.sample.schema', {only={'identifier'}})\nreturn true";
    let (first, first_report) = build(view_source);
    let (second, second_report) = build(view_source);
    for (namespace, name) in [
        ("sql.sample", "join"),
        ("sql.set_union", "distinct"),
        ("sql.sample", "pullback"),
        ("sql.imports", "public"),
        ("sql.imports", "diagnostic"),
        ("sql.money", "nested"),
        ("sql.money", "identifiers"),
    ] {
        let a = compile(&first, &first_report, namespace, name);
        let b = compile(&second, &second_report, namespace, name);
        assert!(a["sql"].is_string(), "{name}: {a}");
        assert_eq!(a["sql"], b["sql"], "{name}");
        assert_eq!(a["parameters"], json!([]), "{name}");
        assert_eq!(a["parameters"], b["parameters"], "{name}");
        let sql = a["sql"].as_str().unwrap();
        if name == "join" {
            // One lookup per stored key (rule 4: a dangling key gives null);
            // the properties of a found fact are read from its joined row.
            assert_eq!(
                sql_execution::profile(sql).occurrences("join:left"),
                2,
                "{sql}"
            );
        } else if name == "pullback" {
            // Two metric joins. They share the stored sensor key, and the
            // sensors table is read once (rule 4: a dangling key gives null).
            assert_eq!(
                sql_execution::profile(sql).occurrences("join:left"),
                2,
                "{sql}"
            );
            assert!(
                sql_execution::profile(sql).occurrences("clause:group_by") > 0,
                "{sql}"
            );
            assert_eq!(
                sql_execution::profile(sql).occurrences("table:\"fixture\".\"sensors\""),
                1,
                "{sql}"
            );
        }
        if matches!(
            (namespace, name),
            ("sql.imports", "public") | ("sql.money", "identifiers")
        ) {
            let id = a["inspection"]["columns"]
                .as_array()
                .unwrap()
                .iter()
                .find(|column| column["name"] == "identifier")
                .unwrap();
            assert_eq!(id["type"]["name"], "String", "{id}");
            for (model, report) in [(&first, &first_report), (&second, &second_report)] {
                let inspected = select(model, report, namespace, name, true);
                let id = inspected["columns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|column| column["name"] == "identifier")
                    .unwrap();
                let types: std::collections::BTreeSet<_> =
                    id["type"]["name"].as_str().unwrap().split(" | ").collect();
                assert_eq!(types, ["Number", "String"].into_iter().collect(), "{id}");
            }
        }
        if name == "public" {
            assert_eq!(column_names(&a["inspection"]), ["amount", "extra", "identifier"]);
        } else if name == "diagnostic" {
            assert_eq!(column_names(&a["inspection"]), ["backend", "identifier"]);
        } else if name == "nested" {
            let flag = a["inspection"]["columns"]
                .as_array()
                .unwrap()
                .iter()
                .find(|column| column["name"] == "flag")
                .unwrap();
            assert_eq!(flag["value"]["type"]["Base"]["Builtin"], "Bool", "{flag}");
            assert_eq!(flag["nullable"], false, "{flag}");
            let shape = sql_execution::query_profile(sql);
            assert_eq!(shape["array_values"], 0, "{sql}");
            assert_eq!(shape["computed_join_keys"], 0, "{sql}");
        }
    }
    let shared = compile(&first, &first_report, "sql.sample", "shared_union");
    let sql = shared["sql"].as_str().unwrap();
    assert_eq!(
        sql_execution::profile(sql).occurrences("table:\"fixture\".\"readings\""),
        1,
        "{sql}"
    );

    let parameter = |name, binding, role| {
        let compiled = compile(&first, &first_report, "sql.sample", name);
        let params = compiled["parameters"].as_array().unwrap();
        assert_eq!(params.len(), 1, "{name}: {compiled}");
        assert_eq!(params[0]["name"], binding, "{name}");
        assert_eq!(params[0]["role"], role, "{name}");
        params[0].clone()
    };
    parameter("parameter", "minimum", "value");
    let sensors = parameter("sensors", "sensors", "set");
    assert_eq!(sensors["encoding"], "json_array");
    parameter("reverse_parameter", "score_offset", "value");
    let same_table = compile(&first, &first_report, "sql.sample", "same_table");
    assert_eq!(same_table["parameters"], json!([]), "{same_table}");
    assert!(
        !same_table["sql"].as_str().unwrap().contains("JOIN"),
        "{same_table}"
    );
}

#[test]
fn saved_views_reject_hidden_metrics_and_incomplete_product_decoders() {
    let models = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec/sql_models");
    let support = fs::read_to_string(models.join("support.lua")).unwrap();
    let imports = fs::read_to_string(models.join("imports.lua")).unwrap();
    let hidden = r#"


local public = tq.namespace('sql.imports').public:with_namespace(tq.namespace('sql.imports.public'))
local out = public:with_namespace(tq.file_namespace('out'))
out.backend = public.backend
return out
"#;
    let model = Model::new(&[
        ("demo/model.lua", hidden),
        ("support.lua", &support),
        ("imports.lua", &imports),
    ]);
    let report = model.rebuild();
    assert!(has_error(&report, "no metric backend"), "{report}");

    let incomplete = r#"

local schema = tq.file_namespace('input')
tq.use(schema)
schema.Row = tq.dimension{key=tq.Number}
local Row = schema.Row:with_namespace(schema)
Row.identifier=Row.id.key[1]
Row:declare('price', tq.product{amount=tq.Number,currency=tq.String})
local source = schema.Row:materialized_as{database='fixture',table='AmountOnly'}
source.id = source.id.key[1]
source.amount = source.price.amount
tq.namespace('dwh').AMOUNT_ONLY = source
schema.Row:require_storage{from={tq.namespace('dwh').AMOUNT_ONLY}}
return Row
"#;
    let report = Model::new(&[("demo/model.lua", incomplete)]).rebuild();
    assert_errors(
        &report,
        &["Row.price.currency: ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой"],
    );
}

#[test]
fn declared_base_chains_keep_builtin_operations_and_accept_derived_returns() {
    let source = r#"
local shop=tq.use('shop')
tq.set_default_namespace(shop)
shop.Email=tq.dimension(tq.String)
shop.VerifiedEmail=tq.dimension(shop.Email)
shop.Alias=shop.VerifiedEmail
shop.Contact=tq.dimension(shop.Alias)
shop.Contact:declare('label',tq.String)
shop.User=tq.dimension{key=tq.Integer}
shop.Bot=tq.dimension{key=tq.Integer}
shop.Actor=shop.User | shop.Bot
shop.Order=tq.dimension{key=tq.Integer}
shop.Order:declare('buyer',shop.Actor | nil)
shop.Order:declare('email',shop.Contact)
shop.Order.folded=shop.Order.email:lower()
return shop.Order
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "email", "folded"]
    );
}

#[test]
fn derived_dimensions_keep_their_creation_site_when_rejected_as_bases() {
    let setup = r#"
local shop=tq.use('shop')
tq.set_default_namespace(shop)
shop.A=tq.dimension{key=tq.Integer}
shop.B=tq.dimension{key=tq.Integer}
shop.A:declare('label',tq.String | nil)
"#;
    for derived in [
        "shop.A | shop.A",
        "shop.A | shop.B",
        "shop.A:filter(true)",
        "shop.A.label:defined()",
        "tq.product{left=shop.A,right=shop.B}",
        "tq.String | tq.String",
    ] {
        let source = format!(
            "{setup}local Derived={derived}\nshop.Derived=Derived\nshop.Alias=shop.Derived\nshop.Alias:declare('extra',tq.Number)\nshop.Child=tq.dimension(shop.Alias)\nreturn true\n"
        );
        let model = Model::new(&[("demo/model.lua", &source)]);
        let report = model.rebuild();
        let errors = report["errors"].as_array().unwrap();
        let mut messages: Vec<_> = errors
            .iter()
            .map(|error| error["message"].as_str().unwrap())
            .collect();
        messages.sort_unstable();
        assert_eq!(
            messages,
            [
                "declare requires a declared base dimension",
                "dimension parent must be a built-in or declared base dimension"
            ],
            "{derived}: {report}"
        );
        for error in errors {
            assert_eq!(error["related"][0]["line"], 7, "{derived}: {error}");
        }
    }
}

#[test]
fn dimension_rejects_the_removed_parent_option() {
    let source = r#"
local shop=tq.namespace('shop')
shop.A=tq.dimension{key=tq.Integer}
shop.B=tq.dimension(tq.Number,{parent=shop.A})
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{}", report["errors"]);
    assert_eq!(
        errors[0]["message"],
        "tq.dimension expects {key = type} for a root or a base dimension for a subset"
    );
}

#[test]
fn changed_alias_revalidates_base_provenance_without_replaying_the_consumer() {
    let provider = r#"
local shop=tq.namespace('shop')
shop.A=tq.dimension{key=tq.Integer}
shop.Subject=shop.A
return true
"#;
    let changed = r#"
local shop=tq.namespace('shop')
shop.A=tq.dimension{key=tq.Integer}
local derived=shop.A | shop.A
shop.Subject=derived
return true
"#;
    let consumer = r#"
local shop=tq.namespace('shop')
local out=tq.namespace('out')
out.Child=tq.dimension(shop.Subject)
shop.Subject:with_namespace(out):declare('label',tq.String)
return true
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            " return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let report = model.save("demo/provider.lua", changed);
    for message in [
        "dimension parent must be a built-in or declared base dimension",
        "declare requires a declared base dimension",
    ] {
        let error = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|error| error["message"] == message)
            .unwrap_or_else(|| panic!("{message}: {}", report["errors"]));
        assert_eq!(error["related"][0]["line"], 4, "{error}");
        assert!(error["related"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("/demo/provider.lua"));
    }
    // The entry point requires the provider and executes again (§4.3).
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider"])
    );

    let repaired = model.save("demo/provider.lua", provider);
    assert_eq!(repaired["errors"], json!([]), "{}", repaired["errors"]);
    assert_eq!(
        repaired["attempt"]["modules"],
        json!(["demo.provider"])
    );
    metric(&repaired, "out", "label");
}

#[test]
fn restored_module_dimensions_report_the_original_derivation_location() {
    let provider = r#"
local shop=tq.namespace('shop')
shop.A=tq.dimension{key=tq.Integer}
local derived = shop.A | shop.A
shop.Derived=derived;return derived
"#;
    let initial = "local Derived=tq.namespace('shop').Derived;return Derived";
    let consumer = r#"
local out=tq.namespace('out')
local Derived=tq.namespace('shop').Derived
out.Child=tq.dimension(Derived)
Derived:with_namespace(out):declare('label',tq.String)
return true
"#;
    let model = Model::new(&[("demo/model.lua", initial), ("demo/provider.lua", provider)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let report = model.save("demo/model.lua", consumer);
    assert_eq!(report["attempt"]["modules"], json!(["demo.model"]));
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{errors:?}");
    for message in [
        "dimension parent must be a built-in or declared base dimension",
        "declare requires a declared base dimension",
    ] {
        let error = errors
            .iter()
            .find(|error| error["message"] == message)
            .unwrap();
        assert_eq!(error["related"][0]["line"], 4, "{error}");
        assert!(error["related"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("/demo/provider.lua"));
    }
}

#[path = "support/images.rs"]
mod images;

#[test]
fn invalid_lua_declaration_keeps_the_rest_of_the_module() {
    for (statement, message) in [
        ("local bad = tq.Numbr", "tq.Numbr is not part of the API"),
        (
            "Item:declare('bad', tq.Numbr)",
            "tq.Numbr is not part of the API",
        ),
        (
            "Item:declare('bad', tq.Number, {nullable=true})",
            "unknown declare option nullable",
        ),
        (
            "Item:declare('bad', tq.Number, {unique=true})",
            "unknown declare option unique",
        ),
        (
            "Item:declare('bad', tq.Number, {implementation=7})",
            "unknown declare option implementation",
        ),
        (
            "local bad=tq.one_of{}",
            "tq.one_of expects a non-empty array of dimensions",
        ),
        (
            "tq.set_default_namespace(ns:only{'amount'})",
            "default requires an original namespace",
        ),
        (
            "local function wrong() tq.set_default_namespace(ns) end; wrong()",
            "tq.set_default_namespace must be called at file top level",
        ),
        (
            "Item:with_namespace(ns)._value = 1",
            "_value has been removed. Select id or an explicit metric in the report",
        ),
        ("local bad=Item.sum", "no metric sum"),
        ("local bad=Item:amount()", "no method amount for receiver"),
        ("Item.x = Item._value + 1", "_value has been removed. Select id or an explicit metric in the report"),
        (
            "local bad=ns:only{'amount'}.Item",
            "cannot read objects through a namespace view",
        ),
        (
            "local bad=ns:only{'amount'}.hide",
            "cannot read objects through a namespace view",
        ),
        (
            "local bad=ns:with_fields_in(ns).Item",
            "cannot read objects through with_fields_in",
        ),
        (
            "local bad=ns:only('identifier')",
            "only expects a list of metric names",
        ),
        (
            "local bad=ns:hide('identifier')",
            "hide expects a list of metric names",
        ),
        (
            "local bad=ns:rename('identifier')",
            "rename expects a map of metric names",
        ),
        ("local bad=ns:prefix({})", "prefix expects a string"),
        ("local bad=ns:suffix({})", "suffix expects a string"),
        (
            "local bad=tq.catalog{schema=Item,rows={{AMOUNT=math.huge}}};bad.AMOUNT=bad.amount;tq.namespace('dwh').BAD=bad",
            "catalog literals must be finite",
        ),
        ("Item.amount.bad=1", "metric receiver must be a dimension"),
    ] {
        let source = format!(
            "{SETUP}Item:declare('amount',tq.Number)\n{statement}\nItem.after = 7\nreturn true"
        );
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        let errors = report["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{statement}: {errors:?}");
        assert_eq!(errors[0]["message"], message, "{statement}");
        assert!(errors[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("/demo/model.lua"));
        metric(&report, "core", "after");
    }
}

#[test]
fn published_snapshot_does_not_change_when_local_dimension_gets_another_field() {
    for source in [
        "Item.amount:image()",
        "Item | Item",
        "Item:filter(true)",
        "Item.amount:defined()",
        "Item * tq.Unit",
    ] {
        let source = format!(
            r#"{SETUP}
Item:declare('amount',tq.Number)
local fields=tq.namespace('report')
local Daily={source}
Daily.before=1
ns:with_fields_in(fields).Daily=Daily
Daily.extra=2
local extra=Daily.extra
local before=ns.Daily:with_namespace(fields).before
local missing=ns.Daily:with_namespace(fields).extra
return true
"#
        );
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        let errors = report["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert_eq!(errors[0]["message"], "no metric extra", "{source}");
        assert_eq!(errors[0]["line"], 10, "{source}");
        metric(&report, "report", "before");
        assert!(
            !report["names"].as_array().unwrap().iter().any(|row| {
                row[1]
                    .as_str()
                    .is_some_and(|key| key.split('\0').next() == Some("extra"))
            }),
            "{source}: {report}"
        );
    }
}

#[test]
fn qualified_metrics_keep_operators_and_filter_remains_a_distinct_method() {
    let source = format!(
        r#"{SETUP}
Item:declare('amount',tq.Number)
Item.filter=7
Item.metric_filter=Item.filter+2
Item.scoped_op=Item.amount:with_namespace(ns)+1
local filtered=Item:filter(Item.amount:is_not(nil))
ns.Filtered=filtered
return true
"#
    );
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert_eq!(report["errors"], json!([]));
    metric(&report, "core", "metric_filter");
    metric(&report, "core", "scoped_op");
}

#[test]
fn exported_lua_functions_preserve_read_only_error_objects() {
    let provider = r#"local inner=tq.use('inner').raise
tq.namespace('outer').raise=function(failure) return inner(failure) end"#;
    let inner = "tq.namespace('inner').raise=function(failure) error(failure,0) end";
    let source = r#"local inner=tq.use('inner').raise
local outer=tq.use('outer').raise
local failure=setmetatable({},{
  __index={message='failure'},
  __newindex=function() error('read-only') end,
  __tostring=function() return 'failure' end,
})
for _,fn in ipairs{inner,outer} do
  local ok,caught=pcall(fn,failure)
  assert(not ok)
  assert(rawequal(caught,failure),tostring(caught))
  assert(caught.message=='failure')
end
return true"#;
    let report = Model::new(&[
        ("demo/model.lua", source),
        ("demo/provider.lua", provider),
        ("demo/inner.lua", inner),
    ])
    .rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
}

#[test]
fn lua_shape_errors_stay_at_the_declaration_and_leave_other_records_intact() {
    let cases = [
        (
            "Item.x = Item.amount + Item",
            3,
            "binary operation requires a metric",
        ),
        (
            "Item.x = Item.amount + {}",
            3,
            "binary operation requires a metric",
        ),
        (
            "Item.x = Item.amount + print",
            3,
            "binary operation requires a metric",
        ),
        (
            "local x = tq.days(nil)",
            3,
            "duration count must be a finite integer",
        ),
        (
            "local x = tq.days(print)",
            3,
            "duration count must be a finite integer",
        ),
        (
            "local x = tq.days(string.char(255))",
            3,
            "duration count must be a finite integer",
        ),
        (
            "local t = {}; for i=1, 80 do t={t} end; local x = Item.amount + t",
            3,
            "binary operation requires a metric",
        ),
        (
            "local x = tq.product{[string.char(255)]=Item,b=Item}",
            3,
            "named product field name must be an identifier",
        ),
        (
            "local x = tq.file_namespace(string.char(255))",
            3,
            "file namespace name must be a string",
        ),
        ("ns.U = Item | 5", 3, "set operation requires dimensions"),
        (
            "local x = Item * \"x\"; ns.U = x",
            3,
            "set operation requires dimensions",
        ),
        (
            "Item:declare('y', Item & {})",
            3,
            "set operation requires dimensions",
        ),
        (
            "local x = #Item",
            3,
            "cannot take the Lua length of a symbolic dimension",
        ),
        (
            "local x = #tq.unit",
            3,
            "cannot take the Lua length of a symbolic fact",
        ),
        (
            "local x = #tq.value(tq.Integer, 1)",
            3,
            "cannot take the Lua length of a symbolic fact",
        ),
        (
            "local x = #ns",
            3,
            "cannot take the Lua length of a symbolic namespace",
        ),
        (
            "local x = #ns:only{'amount'}",
            3,
            "cannot take the Lua length of a symbolic namespace",
        ),
        ("local x = -Item", 3, "unary operation requires a metric"),
        (
            "local x = -tq.unit",
            3,
            "unary - is not available for metric type Unit",
        ),
        ("local x = ns + 1", 3, "binary operation requires a metric"),
        (
            "local x = Item:with_namespace(ns) + 1",
            3,
            "binary operation requires a metric",
        ),
        ("tq.use('')", 3, "namespace name must be a non-empty string"),
        ("ns.U = 5 | Item", 3, "set operation requires dimensions"),
        (
            "ns.U = Item | Item.amount",
            3,
            "set operation requires dimensions",
        ),
        (
            "local x = 1 + Item:with_namespace(ns)",
            3,
            "binary operation requires a metric",
        ),
        (
            "local x = 1 / ns:only{'amount'}",
            3,
            "binary operation requires a metric",
        ),
        ("local x = -ns", 3, "unary operation requires a metric"),
        (
            "local x = Item.amount ^ 2",
            3,
            "Lua operator ^ is not supported for symbolic values",
        ),
        (
            "local x = #Item:materialized_as{database='f',table='rows',key={'AMOUNT'}}",
            3,
            "cannot take the Lua length of a symbolic table",
        ),
        ("local x = tq.value(5, 1)", 3, "value expects a dimension"),
        (
            "local x = tq.value(Item.amount, 1)",
            3,
            "value expects a dimension",
        ),
        (
            "local x = tq.product(5)",
            3,
            "named product expects a table",
        ),
        (
            "ns.f = print",
            3,
            "model exports require a Lua function from a file",
        ),
        (
            "ns.f = assert(load('return 1'))",
            3,
            "model exports require a Lua function from a file",
        ),
        (
            "local function add()\n  tq.use(ns)\nend\nadd()",
            4,
            "tq.use must be called at file top level",
        ),
        (
            "local x = tq.file_namespace(5)",
            3,
            "file namespace name must be a string",
        ),
        (
            "local x = tq.witness({})",
            3,
            "witness expects a dimension, metric or scalar fact",
        ),
        (
            "local x = tq.witness(print)",
            3,
            "witness expects a dimension, metric or scalar fact",
        ),
        (
            "local x = Item:materialized_as{database='f',table='rows',key={'AMOUNT'}}.colums",
            3,
            "no metric colums",
        ),
        (
            "local x = Item:materialized_as{database='f',table='rows',key={'AMOUNT'}}.value",
            3,
            "no metric value",
        ),
        (
            "local x = Item:materialized_as{database='f',table='rows',key={'AMOUNT'}}.values",
            3,
            "no metric values",
        ),
        (
            "local x = Item:materialized_as{database='f',table='rows',key={'AMOUNT'}}.map",
            3,
            "no metric map",
        ),
        (
            "local x = ns[Item.amount]",
            3,
            "namespace object name must be a string",
        ),
        (
            "local x = #Item.amount",
            3,
            "cannot take the Lua length of a symbolic metric",
        ),
        (
            "local x = tq.product{{'buyer',Item},{'seller',Item}}",
            3,
            "named product field name must be an identifier",
        ),
        (
            "local x = tq.tuple{{'buyer',Item.amount},{'seller',Item.amount}}",
            3,
            "use tq.tuple(x, y) for a positional tuple",
        ),
        (
            "local x = tq.tuple{Item.amount, Item.amount}",
            3,
            "use tq.tuple(x, y) for a positional tuple",
        ),
    ];
    let mut failures = Vec::new();
    for (statement, line, expected) in cases {
        let source = format!(
            "{SETUP}\nItem:declare('amount',tq.Number)\n{statement}\nItem.after = 7\nreturn true"
        );
        let model = Model::new(&[("demo/model.lua", &source)]);
        let output = model.command(&["rebuild"]);
        if !output.status.success() {
            failures.push(format!(
                "{statement}: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
            continue;
        }
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let errors = report["errors"].as_array().unwrap();
        let actual = errors
            .iter()
            .map(|error| error["message"].as_str().unwrap())
            .collect::<Vec<_>>();
        if actual != [expected]
            || errors[0]["line"] != line
            || !errors[0]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("/demo/model.lua"))
        {
            failures.push(format!("{statement}: {errors:?}"));
        } else {
            metric(&report, "core", "after");
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn set_operators_use_metric_populations_and_typed_singletons() {
    let source = r#"
local p=tq.namespace('ops')
p.Item=tq.dimension{key=tq.Integer}
local Item=p.Item:with_namespace(p)
tq.use(p)

Item:declare('amount',tq.Number|nil)
local physical=tq.catalog{schema=p.Item,rows={{ID=1,AMOUNT=0},{ID=2}}}
physical.ID=physical.id.key[1]
physical.AMOUNT=physical.amount
tq.namespace('dwh').ITEMS=physical
p.Item:require_storage{from={tq.namespace('dwh').ITEMS}}
local totals=tq.Unit:with_namespace(p)
totals.intersect=(Item.amount & Item):count()
totals.product=(Item.amount * Item):count()
totals.reversed=(Item * Item.amount):count()
return tq.Unit"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = model.command(&["sql", "demo/model.lua"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{"name":"set operands use defined facts","sql":sql,"parameters":[],
            "expected":[{"intersect":1,"product":2,"reversed":2}]}]}),
            false
        ),
        1
    );

    let source = " return tq.Integer & tq.value(tq.Integer,1)";
    let singleton = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&singleton.rebuild(), &[]);
    let inspection = singleton.command(&["inspect", "demo/model.lua", "--json"]);
    assert!(
        inspection.status.success(),
        "{}",
        String::from_utf8_lossy(&inspection.stderr)
    );
    let inspection: Value = serde_json::from_slice(&inspection.stdout).unwrap();
    assert_eq!(inspection["dimension"]["type"]["name"], "1");
}

#[test]
fn metric_publication_reports_documentation_once() {
    let source = format!(
        r#"{SETUP}
--- Source fallback
Item:declare('amount', tq.Number, {{doc='Explicit amount'}})
return true"#
    );
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert_errors(&report, &[]);
    let amount = metric(&report, "core", "amount");
    let metadata = report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|name| name[2]["cell"] == amount)
        .unwrap()[2]["metadata"]
        .as_object()
        .unwrap();
    assert_eq!(metadata["doc"], "Explicit amount");
    assert!(!metadata.contains_key("explicit_doc"), "{metadata:?}");
}

#[test]
fn only_project_loaders_grant_file_context_to_lua_chunks() {
    let cases = [
        ("local read = assert(load(\" tq.use('core')\")); read()", "tq.use must be called at file top level"),
        ("local forced = assert(load(\" tq.use('core')\", '@' .. root .. '/demo/real.lua')); forced()", "tq.use must be called at file top level"),
        ("ns.unloaded = assert(load(\"return 1\", '@' .. root .. '/demo/not_loaded.lua'))", "model exports require a Lua function from a file"),
        ("ns.forged = assert(load(\"return 1\", '@' .. root .. '/demo/real.lua'))", "model exports require a Lua function from a file"),
        ("coroutine.wrap(tq.use)('core')", "tq.use must be called at file top level"),
    ];
    let mut failures = Vec::new();
    for (statement, expected) in cases {
        let model = Model::new(&[
            ("demo/real.lua", "tq.namespace('real').real=function(v) return v or 1 end"),
            ("demo/not_loaded.lua", "return true"),
        ]);
        // Model code has no os (semantics §3.3): the test writes the root into the source.
        let root = model.0.display();
        let source = format!(
            r#"{SETUP}
Item:declare('amount', tq.Number)
local real = tq.use('real')
local root = [[{root}]]
{statement}
Item.after = 7
return true"#
        );
        fs::write(model.0.join("demo/model.lua"), source).unwrap();
        let report = model.rebuild();
        let errors = report["errors"].as_array().unwrap();
        if !messages(&report["errors"]).eq([expected])
            || errors[0]["line"] != 5
            || !errors[0]["path"]
                .as_str()
                .unwrap()
                .ends_with("/demo/model.lua")
        {
            failures.push(format!("{statement}: {errors:?}"));
        } else {
            metric(&report, "core", "after");
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn project_file_under_lua_typeql_has_its_own_file_scope() {
    let provider = "local ns=tq.namespace('catalog');ns.Item=tq.dimension{key=tq.Integer};ns.Item:with_namespace(ns):declare('amount',tq.Number);return true";
    let consumer = r#"
local ns=tq.use('catalog')
local out=tq.file_namespace('derived')
tq.set_default_namespace(out)
ns.Item.total=ns.Item.amount+1
return out"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            " return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/lua/typeql/consumer.lua", consumer),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    metric(
        &report,
        "file-named:[\"file:demo/lua/typeql/consumer\",\"derived\"]",
        "total",
    );
}

/// Runs one statement at line 3 after `SETUP` and an `amount` declaration and
/// returns the report. Line 4 publishes `after` to show whether the module continued.
fn statement_report(statement: &str) -> Value {
    let source = format!(
        "{SETUP}\nItem:declare('amount', tq.Number)\n{statement}\nItem.after = 7\nreturn true"
    );
    Model::new(&[("demo/model.lua", &source)]).rebuild()
}

/// Each case expects exactly one diagnostic in demo/model.lua at the given line.
fn assert_statement_errors(cases: &[(&str, &str, u64, bool)]) {
    let mut failures = Vec::new();
    for (statement, expected, line, continues) in cases {
        let report = statement_report(statement);
        let errors = report["errors"].as_array().unwrap();
        let located = errors.len() == 1
            && errors[0]["message"] == *expected
            && errors[0]["line"] == *line
            && errors[0]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("/demo/model.lua"));
        let published = report["names"].as_array().unwrap().iter().any(|row| {
            row[0] == "core"
                && row[1]
                    .as_str()
                    .is_some_and(|key| key.split('\0').next() == Some("after"))
        });
        if !located || published != *continues {
            failures.push(format!(
                "{statement}: published after={published}, errors={errors:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn model_code_cannot_reach_sdk_internals_or_load_binary_chunks() {
    assert_statement_errors(&[
        (
            "local d = package.loaded['typeql.runtime.declarations']",
            "undeclared global package",
            3,
            false,
        ),
        (
            "local g = debug.getupvalue",
            "undeclared global debug",
            3,
            false,
        ),
        (
            "local n = require('typeql.native')",
            "require is unavailable in TypeQL model files; use tq.use for exported functions",
            3,
            false,
        ),
        (
            "local h = require('typeql._host')",
            "require is unavailable in TypeQL model files; use tq.use for exported functions",
            3,
            false,
        ),
        (
            "local r = require('typeql.runtime.declarations')",
            "require is unavailable in TypeQL model files; use tq.use for exported functions",
            3,
            false,
        ),
        (
            "local g = require('debug')",
            "require is unavailable in TypeQL model files; use tq.use for exported functions",
            3,
            false,
        ),
        (
            "local p = require('package')",
            "require is unavailable in TypeQL model files; use tq.use for exported functions",
            3,
            false,
        ),
        (
            "local f = assert(load('return package'))()",
            "[string \"return package\"]:1: undeclared global package",
            3,
            false,
        ),
        (
            "local f = assert(load(string.dump(function() end), 'dump', 'b'))",
            "attempt to load a binary chunk (mode is 't')",
            3,
            false,
        ),
    ]);
}

#[test]
fn dynamic_chunks_report_file_api_diagnostics_at_the_calling_line() {
    assert_statement_errors(&[
        (
            "load(\" return tq.catalog{database = 'x'}\")()",
            "tq.catalog requires a project file; dynamic Lua chunks have no file scope",
            3,
            true,
        ),
        (
            "load('return function(I) I.z = 1 end')()(Item)",
            "publishing a metric requires a project file; dynamic Lua chunks have no file scope",
            3,
            true,
        ),
        (
            "load('return function(I) return I + 5 end')()(Item)",
            "binary operation requires a metric",
            3,
            true,
        ),
        (
            "coroutine.wrap(tq.use)('core')",
            "tq.use must be called at file top level",
            3,
            true,
        ),
    ]);
}

#[test]
fn symbolic_lua_comparisons_calls_and_complement_report_and_continue() {
    assert_statement_errors(&[
        (
            "local c = Item.amount < 1",
            "Lua comparison < or > is not supported for symbolic values; use x:lt(y) or x:gt(y)",
            3,
            true,
        ),
        (
            "local c = 1 > Item.amount",
            "Lua comparison < or > is not supported for symbolic values; use x:lt(y) or x:gt(y)",
            3,
            true,
        ),
        (
            "local c = Item.amount <= Item.amount",
            "Lua comparison <= or >= is not supported for symbolic values; use x:lte(y) or x:gte(y)",
            3,
            true,
        ),
        (
            "local c = Item.amount == Item.amount + 1",
            "Lua comparison == or ~= is not supported for symbolic values; use x:eq(y), x:ne(y) or x:is(D)",
            3,
            true,
        ),
        (
            "local c = ns()",
            "a namespace is not callable; read its objects as ns.Name",
            3,
            true,
        ),
        (
            "local c = ns:only{'amount'}()",
            "a namespace is not callable; read its objects as ns.Name",
            3,
            true,
        ),
        (
            "local c = ~Item",
            "Lua operator ~ is not supported for symbolic values",
            3,
            true,
        ),
    ]);
}

#[test]
fn non_ascii_syntax_errors_take_the_lua_syntax_path() {
    let mut reports = Vec::new();
    for statement in [
        "Item:declare('amount', tq.Number, {invers\u{0435} = true})",
        "local caf\u{00e9} = 1",
        "local x = )",
    ] {
        let source = format!("{SETUP}\n{statement}\nreturn true");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        let errors = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|error| {
                json!({
                    "message": error["message"],
                    "line": error["line"],
                    "code": error["code"],
                })
            })
            .collect::<Vec<_>>();
        reports.push((statement, errors));
    }
    let expected = vec![json!({
        "message": "Invalid Lua syntax in module demo.model",
        "line": 2,
        "code": "lua_syntax",
    })];
    for (statement, errors) in reports {
        assert_eq!(errors, expected, "{statement}");
    }
}

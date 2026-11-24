//! Model code execution (semantics §3.3, architecture §4.3): the sandbox, the
//! execution budget, module failures and their positions. Every scenario is
//! checked on a warm owner and on a fresh copy of the same files.
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Model(PathBuf);
impl Model {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("typeql-sandbox-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
        )
        .unwrap();
        let model = Self(root);
        for (path, source) in files {
            model.write(path, source.as_bytes());
        }
        model
    }
    fn write(&self, path: &str, source: &[u8]) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    fn command(root: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .args(args)
            .current_dir(root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .output()
            .unwrap()
    }
    fn rebuild_at(root: &Path) -> Value {
        let output = Self::command(root, &["rebuild"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    /// Diagnostics of the warm owner, checked against a cold build of a copy.
    fn sites(&self) -> Vec<String> {
        let warm = sites(&self.0, &Self::rebuild_at(&self.0));
        let cold = Model::new(&[]);
        copy(&self.0, &cold.0);
        assert_eq!(
            sites(&cold.0, &Self::rebuild_at(&cold.0)),
            warm,
            "warm and cold builds differ"
        );
        warm
    }
    fn report(&self) -> Value {
        Self::rebuild_at(&self.0)
    }
}
impl Drop for Model {
    fn drop(&mut self) {
        let _ = Self::command(&self.0, &["owner", "stop"]);
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        } else {
            eprintln!("retained {}", self.0.display());
        }
    }
}
fn copy(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap().flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".typeql") {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy(&entry.path(), &target);
        } else if name != "typeql.json" {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
/// Every diagnostic as `file:line: message` with paths relative to the model.
fn sites(root: &Path, report: &Value) -> Vec<String> {
    let root = root.display().to_string();
    let mut sites = report["errors"]
        .as_array()
        .unwrap_or_else(|| panic!("diagnostic array: {report}"))
        .iter()
        .map(|error| {
            let path = error["path"].as_str().unwrap();
            let path = path.strip_prefix(&root).unwrap_or(path);
            format!(
                "{}:{}: {}",
                path.trim_start_matches('/'),
                error["line"],
                error["message"].as_str().unwrap().replace(&root, "ROOT")
            )
        })
        .collect::<Vec<_>>();
    sites.sort();
    sites
}
fn published(report: &Value, namespace: &str, name: &str) -> bool {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row[0] == namespace && row[1] == name)
}

const ITEM: &str =
    "local tq=require('typeql')\nlocal ns=tq.namespace('probe')\nns.Item=tq.dimension()\n";

#[test]
fn model_code_has_no_io_or_os_and_exit_is_an_ordinary_error() {
    let model = Model::new(&[(
        "demo/model.lua",
        "local tq=require('typeql')\nos.exit(0)\nreturn true\n",
    )]);
    assert_eq!(model.sites(), ["demo/model.lua:2: undeclared global os"]);
    for (source, expected) in [
        (
            "local t=os.time()",
            "demo/model.lua:1: undeclared global os",
        ),
        (
            "local f=io.open('x')",
            "demo/model.lua:1: undeclared global io",
        ),
        (
            "local o=require('os')",
            "demo/model.lua:1: module is unavailable to model code: os",
        ),
        (
            "local i=require('io')",
            "demo/model.lua:1: module is unavailable to model code: io",
        ),
        (
            "local f=loadfile('x')",
            "demo/model.lua:1: undeclared global loadfile",
        ),
        (
            "local f=dofile('x')",
            "demo/model.lua:1: undeclared global dofile",
        ),
        (
            "local m=getmetatable('')",
            "demo/model.lua:1: undeclared global getmetatable",
        ),
    ] {
        model.write(
            "demo/model.lua",
            format!("{source}\nreturn true\n").as_bytes(),
        );
        assert_eq!(model.sites(), [expected], "{source}");
    }
}

#[test]
fn changes_to_tq_and_standard_tables_stay_in_their_module_and_rebuild() {
    let breaking = "local tq=require('typeql')\nrawset(tq,'dimension',function() error('patched') end)\nstring.rep=function() return 'patched' end\nrawset(table,'concat',nil)\nreturn true\n";
    let reader = "local tq=require('typeql')\nlocal ns=tq.namespace('probe')\nns.Item=tq.dimension()\nassert(string.rep('a',2)=='aa' and ('a'):rep(2)=='aa' and table.concat({'a','b'})=='ab')\nreturn ns.Item\n";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.a')\nreturn require('demo.b')\n",
        ),
        ("demo/a.lua", breaking),
        ("demo/b.lua", reader),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    assert!(published(&model.report(), "probe", "Item"));
    model.write("demo/a.lua", b"return true\n");
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/a.lua", breaking.as_bytes());
    model.write("demo/b.lua", format!("-- edited\n{reader}").as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn an_endless_loop_exhausts_the_execution_budget_where_it_stops() {
    let model = Model::new(&[(
        "demo/model.lua",
        &format!("{ITEM}local n=0\nwhile true do n=n+1 end\nreturn ns.Item\n"),
    )]);
    let budget = "Lua execution budget of 1073741824 instructions exhausted";
    assert_eq!(model.sites(), [format!("demo/model.lua:5: {budget}")]);
    // A protected call cannot resume the module after the budget is exhausted.
    model.write(
        "demo/model.lua",
        format!(
            "{ITEM}for i=1,3 do\n  pcall(function() while true do end end)\nend\nreturn ns.Item\n"
        )
        .as_bytes(),
    );
    assert_eq!(model.sites(), [format!("demo/model.lua:5: {budget}")]);
    model.write(
        "demo/model.lua",
        format!("{ITEM}return ns.Item\n").as_bytes(),
    );
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn a_require_whose_value_is_unused_is_a_dependency() {
    let model = Model::new(&[
        (
            "demo/model.lua",
            &format!("{ITEM}require('demo.rep')\nreturn ns.Item\n"),
        ),
        ("demo/rep.lua", "return true\n"),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/rep.lua", b"local x=1\nerror('rep broke')\n");
    assert_eq!(model.sites(), ["demo/rep.lua:2: rep broke",]);
    fs::remove_file(model.0.join("demo/rep.lua")).unwrap();
    assert_eq!(
        model.sites(),
        ["demo/model.lua:4: module 'demo.rep' not found"]
    );
    model.write("demo/rep.lua", b"return true\n");
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn a_failed_module_replaces_its_previous_declarations_with_its_cause() {
    let valid = format!("{ITEM}ns.v1_only=tq.dimension()\nreturn ns.Item\n");
    let model = Model::new(&[("demo/model.lua", &valid)]);
    assert_eq!(model.sites(), Vec::<String>::new());
    assert!(published(&model.report(), "probe", "v1_only"));
    model.write(
        "demo/model.lua",
        format!("{ITEM}error('bad \\255 byte')\n").as_bytes(),
    );
    assert_eq!(model.sites(), ["demo/model.lua:4: bad \u{fffd} byte"]);
    assert!(!published(&model.report(), "probe", "v1_only"));

    model.write("demo/model.lua", valid.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write(
        "demo/model.lua",
        format!("{ITEM}error(string.rep('x', 20*1024*1024))\n").as_bytes(),
    );
    // The located text is truncated before its position is parsed. Lua shows
    // a source name longer than 59 bytes as "..." and its last 56 bytes.
    let source = model.0.join("demo/model.lua").display().to_string().len();
    let prefix = source.min(59) + ":4: ".len();
    let truncated = format!(
        "demo/model.lua:4: {}… [error message truncated from {} bytes]",
        "x".repeat(64 * 1024 - prefix),
        20 * 1024 * 1024 + prefix
    );
    assert_eq!(model.sites(), [truncated]);
    assert!(!published(&model.report(), "probe", "v1_only"));

    model.write("demo/model.lua", valid.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
    let mut invalid = format!("{ITEM}local s='").into_bytes();
    invalid.extend_from_slice(b"\xff'\n");
    model.write("demo/model.lua", &invalid);
    assert_eq!(
        model.sites(),
        ["demo/model.lua:1: module source is not valid UTF-8 at byte 90"]
    );
    assert!(!published(&model.report(), "probe", "v1_only"));

    model.write("demo/model.lua", valid.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
    // A string literal, not trivia, so that the code version changes too.
    let mut large = b"local pad='".to_vec();
    large.resize(8 * 1024 * 1024 + 1 - valid.len() - 2, b'x');
    large.extend_from_slice(b"'\n");
    large.extend_from_slice(valid.as_bytes());
    model.write("demo/model.lua", &large);
    assert_eq!(
        model.sites(),
        ["demo/model.lua:1: module source has 8388609 bytes; the limit is 8388608"]
    );
    assert!(!published(&model.report(), "probe", "v1_only"));
}

#[test]
fn failures_are_located_at_the_failing_line_and_the_require_chain() {
    let model = Model::new(&[
        (
            "demo/model.lua",
            "local tq=require('typeql')\nrequire('demo.a')\nreturn true\n",
        ),
        ("demo/a.lua", "local x=1\nrequire('demo.b')\nreturn true\n"),
        (
            "demo/b.lua",
            "local y=2\n\nrequire('demo.a')\nreturn true\n",
        ),
    ]);
    assert_eq!(
        model.sites(),
        ["demo/b.lua:3: cyclic module dependency: demo.a -> demo.b -> demo.a",]
    );
    for (source, expected) in [
        (
            "local x=1\n\nerror({})\n",
            "demo/model.lua:3: (error object is a table value)",
        ),
        (
            "local x=1\n\nerror(nil)\n",
            "demo/model.lua:3: (error object is a nil value)",
        ),
        ("local x=1\n\nerror('boom',0)\n", "demo/model.lua:3: boom"),
        (
            "local f=coroutine.wrap(function()\n  local x=1\n  error('inside')\nend)\nf()\n",
            // Lua 5.4 coroutine.wrap locates a string error at the resuming call.
            "demo/model.lua:5: inside",
        ),
        (
            "local f=coroutine.wrap(function()\n  local x=1\n  error({})\nend)\nf()\n",
            "demo/model.lua:5: (error object is a table value)",
        ),
    ] {
        model.write("demo/model.lua", source.as_bytes());
        assert_eq!(model.sites(), [expected], "{source}");
    }
}

#[test]
fn namespace_view_options_are_checked_once_where_the_view_is_created() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"local tq=require('typeql')
local core=tq.namespace('core')
core.User=tq.dimension()
core.User:with_namespace(core):declare('age',tq.Number)
local unused=core:only{'zzz'}
local object=core:only{'User'}
local missing=core:rename{nope='x'}
local renamed=core:rename{age='years'}:only{'years'}:hide{'age'}
tq.use(core:hide{'gone'})
tq.use(core,{only={'absent'}})
return core.User
"#,
    )]);
    assert_eq!(
        model.sites(),
        [
            "demo/model.lua:10: tq.use option only: no metric absent in namespace core",
            "demo/model.lua:5: namespace view option only: no metric zzz in namespace core",
            "demo/model.lua:6: namespace view option only: no metric User in namespace core",
            "demo/model.lua:7: namespace view option rename: no metric nope in namespace core",
            "demo/model.lua:8: namespace view option hide: no metric age in namespace core",
            "demo/model.lua:9: namespace view option hide: no metric gone in namespace core",
        ]
    );
}

#[test]
fn renamed_and_affixed_view_names_must_be_lua_names() {
    let model = Model::new(&[]);
    for (view, expected) in [
        (
            "core:rename{age='bad name'}",
            r#"rename target "bad name" is not a Lua name"#,
        ),
        (
            "core:rename{age='end'}",
            r#"rename target "end" is not a Lua name"#,
        ),
        (
            "core:prefix('1x')",
            r#"prefix "1x" cannot start a Lua name"#,
        ),
        (
            "core:suffix('-x')",
            r#"suffix "-x" cannot continue a Lua name"#,
        ),
    ] {
        model.write(
            "demo/model.lua",
            format!("local tq=require('typeql')\nlocal core=tq.namespace('core')\nlocal view={view}\nreturn true\n").as_bytes(),
        );
        assert_eq!(
            model.sites(),
            [format!("demo/model.lua:3: {expected}")],
            "{view}"
        );
    }
    model.write(
        "demo/model.lua",
        b"local tq=require('typeql')\nlocal core=tq.namespace('core')\nlocal view=core:prefix('p_'):suffix('_1'):prefix('')\nreturn true\n",
    );
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn an_unpublished_local_subset_still_checks_its_parent() {
    let model = Model::new(&[(
        "demo/model.lua",
        &format!(
            "{ITEM}local Item=ns.Item:with_namespace(ns)\nItem:declare('age',tq.Number)\nlocal Adults=ns.Item:filter(Item.age:gt(17))\nlocal Local=tq.dimension(Adults)\nlocal Valid=tq.dimension(ns.Item)\nlocal Many=tq.dimension(ns.Item,ns.Item)\nreturn ns.Item\n"
        ),
    )]);
    assert_eq!(
        model.sites(),
        [
            "demo/model.lua:7: dimension parent must be a built-in or declared base dimension",
            "demo/model.lua:9: tq.dimension expects zero arguments or one base dimension",
        ]
    );
}

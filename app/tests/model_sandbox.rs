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
            json!({"library":sdk}).to_string(),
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
    "\nlocal ns=tq.namespace('probe')\nns.Item=tq.dimension{key=tq.Integer}\n";

#[test]
fn model_code_has_no_io_or_os_and_exit_is_an_ordinary_error() {
    let model = Model::new(&[(
        "demo/model.lua",
        "\nos.exit(0)\nreturn true\n",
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
            "demo/model.lua:1: require is unavailable in TypeQL model files; use tq.use for exported functions",
        ),
        (
            "local i=require('io')",
            "demo/model.lua:1: require is unavailable in TypeQL model files; use tq.use for exported functions",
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
    let breaking = "\nrawset(tq,'dimension',function() error('patched') end)\nstring.rep=function() return 'patched' end\nrawset(table,'concat',nil)\nreturn true\n";
    let reader = "\nlocal ns=tq.namespace('probe')\nns.Item=tq.dimension{key=tq.Integer}\nassert(string.rep('a',2)=='aa' and ('a'):rep(2)=='aa' and table.concat({'a','b'})=='ab')\nreturn ns.Item\n";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return tq.namespace('probe').Item\n",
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
fn an_exported_call_whose_value_is_unused_is_a_dependency() {
    let model = Model::new(&[
        (
            "demo/model.lua",
            &format!("{ITEM}tq.use('rep').check()\nreturn ns.Item\n"),
        ),
        ("demo/rep.lua", "tq.namespace('rep').check=function() return true end\n"),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/rep.lua", b"local x=1\nerror('rep broke')\n");
    assert_eq!(model.sites(), ["demo/model.lua:4: no exported Lua function rep.check", "demo/rep.lua:2: rep broke",]);
    fs::remove_file(model.0.join("demo/rep.lua")).unwrap();
    assert_eq!(
        model.sites(),
        ["demo/model.lua:4: no exported Lua function rep.check"]
    );
    model.write("demo/rep.lua", b"tq.namespace('rep').check=function() return true end\n");
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn a_failed_module_replaces_its_previous_declarations_with_its_cause() {
    let valid = format!("{ITEM}ns.v1_only=tq.dimension{{key=tq.Integer}}\nreturn ns.Item\n");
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
    let invalid_byte = invalid.len();
    invalid.extend_from_slice(b"\xff'\n");
    model.write("demo/model.lua", &invalid);
    assert_eq!(
        model.sites(),
        [format!("demo/model.lua:1: module source is not valid UTF-8 at byte {invalid_byte}")]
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
fn failures_are_located_at_the_failing_line() {
    let model = Model::new(&[("demo/model.lua", "return tq.Unit")]);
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
        r#"
local core=tq.namespace('core')
core.User=tq.dimension{key=tq.Integer}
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
            format!("\nlocal core=tq.namespace('core')\nlocal view={view}\nreturn true\n").as_bytes(),
        );
        assert_eq!(
            model.sites(),
            [format!("demo/model.lua:3: {expected}")],
            "{view}"
        );
    }
    model.write(
        "demo/model.lua",
        b"\nlocal core=tq.namespace('core')\nlocal view=core:prefix('p_'):suffix('_1'):prefix('')\nreturn true\n",
    );
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn memo_captured_member_reports_only_the_original_access_after_rebinding() {
    let base = "local ns=tq.namespace('base')\nns.Item=tq.dimension{key=tq.Integer}";
    let declared = format!("{base}\nns.Item:with_namespace(ns):declare('price',tq.Integer)");
    let factory = r#"local base=tq.use('base')
local item=base.Item:with_namespace(base)
local p=item.price
tq.namespace('f').read=function() return p end
return true"#;
    let model = Model::new(&[
        ("demo/base.lua", &declared),
        ("demo/factory.lua", factory),
    ]);
    assert!(model.sites().is_empty());
    model.write("demo/base.lua", base.as_bytes());
    assert_eq!(model.sites(), ["demo/factory.lua:3: no metric price"]);
    model.write("demo/base.lua", declared.as_bytes());
    assert!(model.sites().is_empty());
}

#[test]
fn memo_keeps_captured_local_subset_available_until_the_caller_publishes_it() {
    let provider = r#"local ns=tq.namespace('build')
local A=tq.dimension{key=tq.Integer}
local B=tq.dimension(A)
ns.get=function() return A,B end
return true"#;
    let model = Model::new(&[("demo/provider.lua", provider)]);
    assert!(sites(&model.0, &model.report()).is_empty());
    // Let the provider finish before any consumer exists. Both argument
    // lists are memoizable, unlike a call with a mutable table argument.
    for argument in ["", "1", ""] {
        let caller = format!(
            r#"local factory=tq.use('build')
local out=tq.use('out')
local A,B=factory.get({argument})
out.Root=A
out.Child=B
out.Root:with_namespace(out):declare('identifier',tq.Integer)
out.Child:with_namespace(out).inherited=out.Child.identifier
return out.Child"#
        );
        model.write("demo/caller.lua", caller.as_bytes());
        let report = model.report();
        assert!(sites(&model.0, &report).is_empty(), "{report}");
        for name in ["Root", "Child"] {
            assert!(published(&report, "out", name), "{report}");
        }
    }
    assert!(model.sites().is_empty());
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
            "demo/model.lua:9: tq.dimension expects {key = type} for a root or a base dimension for a subset",
        ]
    );
}

#[test]
fn an_unused_local_subset_rechecks_a_changed_parent_without_replaying_the_reader() {
    let base = "local ns=tq.namespace('base')\nns.Root=tq.dimension{key=tq.Integer}\nns.Base=ns.Root\nreturn true";
    let derived = base.replace("ns.Base=ns.Root", "ns.Base=ns.Root | ns.Root");
    let reader = "local ns=tq.use('base')\nlocal A=tq.dimension(ns.Base)\nlocal B=tq.dimension(ns.Base)\nreturn true";
    let model = Model::new(&[("demo/base.lua", base), ("demo/reader.lua", reader)]);
    assert!(model.sites().is_empty());
    model.write("demo/base.lua", derived.as_bytes());
    let broken = model.report();
    assert_eq!(broken["attempt"]["modules_executed"], 1, "{broken}");
    let expected = [
        "demo/reader.lua:2: dimension parent must be a built-in or declared base dimension",
        "demo/reader.lua:3: dimension parent must be a built-in or declared base dimension",
    ];
    assert_eq!(sites(&model.0, &broken), expected);
    assert_eq!(model.sites(), expected);
    model.write("demo/base.lua", base.as_bytes());
    let restored = model.report();
    assert_eq!(restored["attempt"]["modules_executed"], 1, "{restored}");
    assert!(sites(&model.0, &restored).is_empty(), "{restored}");
    assert!(model.sites().is_empty());
}

#[test]
fn local_subset_chains_validate_without_nominal_declarations() {
    let model = Model::new(&[(
        "demo/subsets.lua",
        "local A=tq.dimension(tq.Number)\nlocal B=tq.dimension(A)\nlocal C=tq.dimension(B)\nreturn true",
    )]);
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn local_subset_chains_from_an_unpublished_root_allow_late_publication() {
    let source = r#"local ns=tq.namespace('base')
local A=tq.dimension{key=tq.Integer}
local B=tq.dimension(A)
local C=tq.dimension(B)
local Branch=tq.dimension(A)
return true"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_eq!(model.sites(), Vec::<String>::new());
    let invalid = source.replace("return true", "local Bad=tq.dimension(nil)\nreturn true");
    model.write("demo/model.lua", invalid.as_bytes());
    assert_eq!(
        model.sites(),
        ["demo/model.lua:6: tq.dimension expects {key = type} for a root or a base dimension for a subset"]
    );
    let publish = source.replace(
        "return true",
        "ns.A=A\nns.B=B\nns.C=C\nns.C:with_namespace(ns):declare('price',tq.Number)\nreturn true",
    );
    model.write("demo/model.lua", publish.as_bytes());
    let report = model.report();
    assert_eq!(sites(&model.0, &report), Vec::<String>::new());
    for name in ["A", "B", "C"] {
        assert!(published(&report, "base", name), "{report}");
    }
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/model.lua", source.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn local_subset_captured_by_an_uncalled_export_still_validates_its_parent() {
    let source = r#"local ns=tq.namespace('base')
ns.A=tq.dimension{key=tq.Integer}
ns.B=tq.dimension{key=tq.Integer}
local D=tq.dimension(tq.Integer)
ns.f=function() return D end
return true"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/model.lua", source.replace("tq.dimension(tq.Integer)", "tq.dimension(ns.A | ns.B)").as_bytes());
    assert_eq!(
        model.sites(),
        ["demo/model.lua:4: dimension parent must be a built-in or declared base dimension"]
    );
    model.write("demo/model.lua", source.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn memo_replays_unused_local_subset_checks() {
    let base = "local ns=tq.namespace('base')\nns.Root=tq.dimension{key=tq.Integer}\nns.Base=ns.Root\nreturn true";
    let factory = r#"local ns=tq.namespace('base')
ns.validate=function(parent)
  local A=tq.dimension(parent)
  local B=tq.dimension(A)
  return 1
end
return true"#;
    let reader = "local ns=tq.use('base')\nassert(ns.validate(ns.Base)==1)\nreturn true";
    let model = Model::new(&[
        ("demo/base.lua", base),
        ("demo/factory.lua", factory),
        ("demo/reader.lua", reader),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    let replay = |marker| {
        model.write(
            "demo/reader.lua",
            format!("local marker={marker}\n{reader}").as_bytes(),
        );
        let report = model.report();
        assert_eq!(report["attempt"]["memo_hits"], 1, "{report}");
        sites(&model.0, &report)
    };
    assert_eq!(replay(1), Vec::<String>::new());
    let derived = base.replace("ns.Base=ns.Root", "ns.Base=ns.Root | ns.Root");
    model.write("demo/base.lua", derived.as_bytes());
    let changed = model.report();
    assert_eq!(changed["attempt"]["modules_executed"], 1, "{changed}");
    let expected = ["demo/factory.lua:3: dimension parent must be a built-in or declared base dimension"];
    assert_eq!(sites(&model.0, &changed), expected);
    assert_eq!(replay(2), expected);
    assert_eq!(model.sites(), expected);
    model.write("demo/base.lua", base.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn memo_keeps_unpublished_factory_results_available_to_the_caller() {
    let factory = "local ns=tq.namespace('build')\nns.make=function(base) return tq.dimension(base) end\nreturn true";
    let wrapper = "local ns=tq.use('build')\ntq.namespace('wrap').pack=function(base) return {child=ns.make(base)} end\nreturn true";
    let caller = r#"local ns=tq.namespace('out')
local create=tq.use('build')
local wrap=tq.use('wrap')
ns.Root=tq.dimension{key=tq.Integer}
ns.First=create.make(ns.Root)
local result=wrap.pack(ns.Root)
ns.Second=result.child
ns.Second:with_namespace(ns):declare('value',tq.Number)
return true"#;
    let model = Model::new(&[
        ("demo/build.lua", factory),
        ("demo/wrap.lua", wrapper),
        ("demo/caller.lua", caller),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/caller.lua", format!("local marker=1\n{caller}").as_bytes());
    let report = model.report();
    assert_eq!(sites(&model.0, &report), Vec::<String>::new());
    for name in ["First", "Second"] {
        assert!(published(&report, "out", name), "{report}");
    }
}

#[test]
fn memo_replays_unused_member_reads_without_consuming_the_callers_reads() {
    let base = r#"local ns=tq.namespace('base')
ns.Item=tq.dimension{key=tq.Integer}
local Item=ns.Item:with_namespace(ns)
Item:declare('price',tq.Number)
Item:declare('quantity',tq.Number)
return true"#;
    let factory = r#"local ns=tq.namespace('validate')
ns.read=function(item)
  local price=item.price
  local alias=price
  return 1
end
return true"#;
    let reader = r#"local base=tq.use('base')
local factory=tq.use('validate')
local item=base.Item:with_namespace(base)
local quantity=item.quantity
assert(factory.read(item)==1)
item:with_namespace(tq.namespace('out')).total=quantity+1
return true"#;
    let model = Model::new(&[
        ("demo/base.lua", base),
        ("demo/factory.lua", factory),
        ("demo/reader.lua", reader),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/reader.lua", format!("local n=1\n{reader}").as_bytes());
    let replay = model.report();
    assert_eq!(replay["attempt"]["memo_hits"], 1, "{replay}");
    assert_eq!(sites(&model.0, &replay), Vec::<String>::new());
    let no_price = base.replace("Item:declare('price',tq.Number)", "");
    model.write("demo/base.lua", no_price.as_bytes());
    let broken = model.report();
    assert_eq!(broken["attempt"]["modules_executed"], 1, "{broken}");
    let expected = ["demo/factory.lua:3: no metric price"];
    assert_eq!(sites(&model.0, &broken), expected);
    model.write("demo/reader.lua", format!("local n=2\n{reader}").as_bytes());
    assert_eq!(model.sites(), expected);
    model.write("demo/base.lua", base.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn memo_replays_an_ignored_returned_member() {
    let base = r#"local ns=tq.namespace('base')
ns.Item=tq.dimension{key=tq.Integer}
ns.Item:with_namespace(ns):declare('price',tq.Number)
return true"#;
    let factory = r#"local ns=tq.namespace('validate')
ns.read=function(item)
  return item.price
end
return true"#;
    let reader = r#"local base=tq.use('base')
local factory=tq.use('validate')
factory.read(base.Item:with_namespace(base))
return true"#;
    let model = Model::new(&[
        ("demo/base.lua", base),
        ("demo/factory.lua", factory),
        ("demo/reader.lua", reader),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/reader.lua", format!("local n=1\n{reader}").as_bytes());
    let replay = model.report();
    assert_eq!(replay["attempt"]["memo_hits"], 1, "{replay}");
    assert_eq!(sites(&model.0, &replay), Vec::<String>::new());
    model.write("demo/factory.lua", format!("-- moved\n{factory}").as_bytes());
    let moved = model.report();
    assert_eq!(moved["attempt"]["modules_executed"], 0, "{moved}");
    model.write("demo/base.lua", base.replace("'price'", "'other'").as_bytes());
    let expected = ["demo/factory.lua:4: no metric price"];
    assert_eq!(model.sites(), expected);
    model.write("demo/reader.lua", format!("local n=2\n{reader}").as_bytes());
    assert_eq!(model.sites(), expected);
    model.write("demo/base.lua", base.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn memo_replays_ignored_member_arguments() {
    let base = r#"local ns=tq.namespace('base')
ns.Item=tq.dimension{key=tq.Integer}
local Item=ns.Item:with_namespace(ns)
Item:declare('price',tq.Number)
Item:declare('quantity',tq.Number)
return true"#;
    let factory = r#"local ns=tq.namespace('validate')
ns.ignore=function(arg) return 1 end
ns.identity=function(arg) return arg end
ns.read=function(item) return item.price end
ns.consume=function(metric) return metric+1 end
ns.second=function(a,b) return b+1 end
return true"#;
    let reader = r#"local marker=0
local base=tq.use('base')
local factory=tq.use('validate')
local item=base.Item:with_namespace(base)
factory.ignore(item.price)
factory.identity(item.price)
factory.ignore(factory.read(item))
item:with_namespace(tq.namespace('out')).total=factory.consume(item.quantity)
local a=item.quantity
local b=a
item:with_namespace(tq.namespace('out')).extra=factory.second(a,b:with_namespace(base))
return true"#;
    let model = Model::new(&[
        ("demo/base.lua", base),
        ("demo/factory.lua", factory),
        ("demo/reader.lua", reader),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    // Calling second with two views of one proxy cannot populate the
    // same memo as independent reads. Both cases have the same CellIds.
    let reader = reader.replace("local b=a", "local b=item.quantity");
    model.write("demo/reader.lua", reader.as_bytes());
    let replay = model.report();
    assert_eq!(replay["attempt"]["memo_hits"], 5, "{replay}");
    assert_eq!(sites(&model.0, &replay), Vec::<String>::new());
    model.write("demo/reader.lua", reader.replace("marker=0", "marker=1").as_bytes());
    let independent = model.report();
    assert_eq!(independent["attempt"]["memo_hits"], 6, "{independent}");
    assert_eq!(sites(&model.0, &independent), Vec::<String>::new());
    let no_price = base.replace("Item:declare('price',tq.Number)", "");
    model.write("demo/base.lua", no_price.as_bytes());
    let broken = model.report();
    assert_eq!(broken["attempt"]["modules_executed"], 1, "{broken}");
    let expected = [
        "demo/factory.lua:4: no metric price",
        "demo/reader.lua:5: no metric price",
        "demo/reader.lua:6: no metric price",
    ];
    assert_eq!(sites(&model.0, &broken), expected);
    assert_eq!(model.sites(), expected);
    model.write("demo/reader.lua", reader.replace("marker=0", "marker=2").as_bytes());
    assert_eq!(model.sites(), expected);
    model.write("demo/base.lua", base.as_bytes());
    assert_eq!(model.sites(), Vec::<String>::new());
}

fn local_check_lines(report: &Value) -> Vec<u64> {
    let mut lines = report["names"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row[0]["kind"] == "local_validation")
        .map(|row| row[0]["value"]["site"]["line"].as_u64().unwrap())
        .collect::<Vec<_>>();
    lines.sort_unstable();
    lines
}

const FORMULA_FIELDS: &str = r#"local ns=tq.namespace('base')
ns.Item=tq.dimension{key=tq.Integer}
local item=ns.Item:with_namespace(ns)
item:declare('n',tq.Integer)
item:declare('s',tq.String)
item:declare('stable',tq.Integer)
return true"#;

fn check_unused_formulas(model: &Model, path: &str, lines: &[u64]) {
    // Arithmetic requires numbers. Equality with 'open' also checks the
    // literal against the receiver, so swapping both fields breaks every site.
    let swapped = FORMULA_FIELDS
        .replace("'n',tq.Integer", "'n',tq.String")
        .replace("'s',tq.String", "'s',tq.Integer");
    model.write("demo/base.lua", swapped.as_bytes());
    let broken = model.report();
    assert_eq!(broken["attempt"]["modules_executed"], 1, "{broken}");
    let errors = sites(&model.0, &broken);
    assert_eq!(errors.len(), lines.len(), "{errors:?}");
    for (error, line) in errors.iter().zip(lines) {
        assert!(error.starts_with(&format!("{path}:{line}: ")), "{error}");
    }
    assert_eq!(model.sites(), errors);
    model.write("demo/base.lua", FORMULA_FIELDS.as_bytes());
    let restored = model.report();
    assert_eq!(restored["attempt"]["modules_executed"], 1, "{restored}");
    assert_eq!(sites(&model.0, &restored), Vec::<String>::new());
    assert_eq!(model.sites(), Vec::<String>::new());
}

#[test]
fn unused_metric_formulas_recheck_changed_fields_without_replaying_the_reader() {
    let reader = r#"local base=tq.use('base')
local d=base.Item:with_namespace(base)
local added=d.n+1
local is_open=d.s:eq('open')
local negated=-d.n
local out=d:with_namespace(tq.namespace('out'))
out.total=(d.stable+1)*2
out.choice=d:case{{d.stable:gt(0),d.stable+3},default=-d.stable}
return true"#;
    let model = Model::new(&[("demo/base.lua", FORMULA_FIELDS), ("demo/reader.lua", reader)]);
    let report = model.report();
    assert_eq!(sites(&model.0, &report), Vec::<String>::new());
    // Neither the published expressions nor their operands own local checks.
    assert_eq!(local_check_lines(&report), [3, 4, 5]);
    check_unused_formulas(&model, "demo/reader.lua", &[3, 4, 5]);
}

#[test]
fn memo_replays_unused_final_metric_formulas_at_their_construction_sites() {
    let factory = r#"local ns=tq.namespace('validate')
ns.check=function(d)
  local added=d.n+1
  return true
end
ns.is_open=function(d)
  return d.s:eq('open')
end
return true"#;
    let reader = r#"local base=tq.use('base')
local factory=tq.use('validate')
local d=base.Item:with_namespace(base)
assert(factory.check(d))
factory.is_open(d)
return true"#;
    let model = Model::new(&[
        ("demo/base.lua", FORMULA_FIELDS),
        ("demo/factory.lua", factory),
        ("demo/reader.lua", reader),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/reader.lua", format!("local marker=1\n{reader}").as_bytes());
    let replay = model.report();
    assert_eq!(replay["attempt"]["memo_hits"], 2, "{replay}");
    assert_eq!(sites(&model.0, &replay), Vec::<String>::new());
    assert_eq!(local_check_lines(&replay), [3, 7]);
    check_unused_formulas(&model, "demo/factory.lua", &[3, 7]);
}

#[test]
fn memo_replays_a_returned_member_used_under_case_guards() {
    let base = r#"local ns=tq.namespace('base')
tq.set_default_namespace(ns)
ns.User=tq.dimension{key=tq.Integer}
ns.Bot=tq.dimension{key=tq.Integer}
ns.Deal=tq.dimension{key=tq.Integer}
ns.User:declare('identifier',tq.Integer)
ns.Bot:declare('identifier',tq.Integer)
ns.Deal:declare('buyer',ns.User | ns.Bot)
return true"#;
    let factory = "tq.namespace('access').buyer=function(deal) return deal.buyer end\nreturn true";
    let reader = r#"local base=tq.use('base')
local access=tq.use('access')
local deal=base.Deal:with_namespace(base)
local buyer=access.buyer(deal)
deal:with_namespace(tq.namespace('out')).buyer_id=deal:case{
  {buyer:is(base.User),buyer.identifier},
  {buyer:is(base.Bot),buyer.identifier}
}
return true"#;
    let model = Model::new(&[
        ("demo/base.lua", base),
        ("demo/factory.lua", factory),
        ("demo/reader.lua", reader),
    ]);
    assert_eq!(model.sites(), Vec::<String>::new());
    model.write("demo/reader.lua", format!("local n=1\n{reader}").as_bytes());
    let replay = model.report();
    assert_eq!(replay["attempt"]["memo_hits"], 1, "{replay}");
    assert_eq!(sites(&model.0, &replay), Vec::<String>::new());
    assert!(local_check_lines(&replay).is_empty(), "{replay}");
    assert_eq!(model.sites(), Vec::<String>::new());
}

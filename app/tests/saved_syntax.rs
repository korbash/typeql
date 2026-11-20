use super::saved_lsp::{string_hover, Lsp};
use serde_json::{json, Value};
use std::fs;
use typeql_lsp::platform::file_uri;

const PROVIDER: &str = "local tq=require('typeql')\n\
local ns=tq.namespace('bad');tq.set_default_namespace(ns);tq.use(ns)\n\
ns.Item=tq.dimension(tq.Number);local Item=ns.Item\n\
Item:declare('id',tq.Number,{inverse=true})\n\
Item:declare('field',tq.String)\n\
local view=ns:only{'id','field'};local target=Item.with_namespace(view)\n\
local source=target:materialized_as{database='main',table='items'}\n\
target:from(source,function(read) local raw=read.with_namespace(source.columns);local out=read.with_namespace(tq.file_namespace('decoded'));out.id=raw.id;out.field=raw.field;return out end,{identity='id'})\n";
const READER: &str = "local tq=require('typeql')\n\
local ns=tq.use('bad');tq.set_default_namespace(ns)\n\
local Item=ns.Item;local i=Item\n\
Item.mirror=i.field\n\
Item.following=i.mirror\n\
return true\n";
const GOOD: &str = "local tq=require('typeql')\n\
local ns=tq.namespace('good');tq.use(ns);tq.set_default_namespace(ns)\n\
ns.Safe=tq.dimension(tq.Number);ns.Safe:declare('safe',tq.Number)\n\
local safe=ns.Safe.safe\nreturn ns.Safe\n";
const ENTRY: &str = "require('demo.good')\nrequire('demo.bad')\nrequire('demo.reader')\nrequire('demo.dynamic')\nrequire('view')\nreturn require('demo.forward').Item\n";
const VIEW: &str = "local tq=require('typeql')\ntq.use('bad');local ns=tq.namespace('bad')\nlocal field=ns.Item.field\n";

fn configure() -> Lsp {
    let root = std::env::temp_dir().join(format!("typeql-saved-syntax-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(root.join("demo")).unwrap();
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    for (name, source) in [
        ("demo/bad.lua", format!("{PROVIDER}return ns\n")),
        ("demo/good.lua", GOOD.into()),
        ("demo/reader.lua", READER.into()),
        ("demo/forward.lua", "return require('demo.bad')\n".into()),
        (
            "demo/dynamic.lua",
            "local load=require;return load('demo.bad')\n".into(),
        ),
        ("demo/model.lua", ENTRY.into()),
        ("view.lua", VIEW.into()),
    ] {
        fs::write(root.join(name), source).unwrap();
    }
    Lsp::connect(root, false)
}

fn inspect(lsp: &mut Lsp, id: i64, selector: Value) -> Value {
    lsp.send(json!({"id":id,"method":"typeql/inspect","params":selector}));
    let reply = lsp.response(id);
    assert!(reply.get("error").is_none(), "{reply}");
    reply["result"].clone()
}

fn display(lsp: &mut Lsp, id: i64, path: &str) -> Value {
    let packet = json!({"method":"display","selector":{"path":lsp.root.join(path)}});
    lsp.send(json!({"id":id,"method":"typeql/explorer","params":{"args":["--explorer",packet.to_string()]}}));
    lsp.response(id)
}

fn complete(lsp: &mut Lsp, id: i64) -> Value {
    let uri = file_uri(&lsp.root.join("view.lua"));
    lsp.send(json!({"id":id,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":2,"character":20}}}));
    lsp.response(id)
}

fn original_error(lsp: &mut Lsp, id: i64, line: usize) -> Value {
    let errors = inspect(lsp, id, json!({"namespace":"@error/demo.bad"}));
    let candidates = errors
        .as_object()
        .unwrap()
        .values()
        .flat_map(|values| values.as_array().unwrap())
        .collect::<Vec<_>>();
    let origin = candidates.iter().find(|candidate| {
        candidate["location"]["range"]["start"] == json!({"line":line,"character":0})
    });
    assert!(origin.is_some(), "{errors}");
    (*origin.unwrap()).clone()
}

#[test]
fn saved_syntax_reaches_graph_users_and_editor_queries_with_the_current_span() {
    let mut lsp = configure();
    lsp.target = Some((lsp.root.join("view.lua"), 2, 22));
    string_hover(&lsp.hover_ready(2));
    let before = lsp.report()["cells"]["demo.good"].clone();
    assert!(!before.is_null());
    assert!(complete(&mut lsp, 3).to_string().contains("field"));
    assert!(display(&mut lsp, 4, "demo/model.lua")
        .get("error")
        .is_none());
    let sql = lsp.cli("sql");
    assert!(
        sql.status.success(),
        "{}",
        String::from_utf8_lossy(&sql.stderr)
    );

    let changed = PROVIDER.replace("tq.String", "tq.Bool");
    let line = ")\n";
    let edits = [
        (
            format!("{changed}{line}return ns\n"),
            changed.lines().count(),
        ),
        (
            format!("-- saved shift\n{changed}{line}return ns\n"),
            changed.lines().count() + 1,
        ),
        (format!("-- moved statement\n{line}{changed}return ns\n"), 1),
        (
            format!("{changed}{line}-- reinserted\nreturn ns\n"),
            changed.lines().count(),
        ),
    ];
    let mut cause = Value::Null;
    for (index, (broken, line)) in edits.into_iter().enumerate() {
        let id = 10 + index as i64 * 20;
        lsp.saved("demo/bad.lua", &broken);
        lsp.hover(id);
        let unavailable_hover = lsp.response(id);
        assert!(unavailable_hover["result"].is_null(), "{unavailable_hover}");
        assert!(!complete(&mut lsp, id + 1).to_string().contains("field"));
        let origin = original_error(&mut lsp, id + 2, line);
        assert!(origin["message"]
            .as_str()
            .unwrap()
            .contains("Invalid Lua syntax"));
        if cause.is_null() {
            cause = origin["message"].clone();
        }
        assert_eq!(origin["message"], cause);

        for (offset, module) in ["demo.forward", "demo.model", "demo.reader", "demo.dynamic"]
            .into_iter()
            .enumerate()
        {
            let errors = inspect(
                &mut lsp,
                id + 3 + offset as i64,
                json!({"namespace":format!("@error/{module}")}),
            );
            let candidates = errors
                .as_object()
                .unwrap()
                .values()
                .flat_map(|row| row.as_array().unwrap())
                .collect::<Vec<_>>();
            let expected = if module == "demo.reader" { 2 } else { 1 };
            assert!(
                candidates.len() >= expected
                    && candidates.iter().all(|row| row["message"] == cause),
                "{module}: {errors}"
            );
        }
        let uri = file_uri(&lsp.root.join("demo/bad.lua"));
        lsp.send(json!({"id":id+7,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":uri}}}));
        let diagnostic = lsp.response(id + 7);
        assert!(
            diagnostic["result"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(
                    |item| item["range"] == origin["location"]["range"] && item["message"] == cause
                ),
            "{diagnostic}"
        );
        let unavailable = display(&mut lsp, id + 8, "demo/model.lua");
        assert!(
            unavailable["error"]
                .to_string()
                .contains(cause.as_str().unwrap()),
            "{unavailable}"
        );
        assert!(display(&mut lsp, id + 9, "demo/good.lua")
            .get("error")
            .is_none());
        assert_eq!(lsp.report()["cells"]["demo.good"], before);
    }
    for command in ["check", "sql"] {
        let output = lsp.cli(command);
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !output.status.success() && report.contains(cause.as_str().unwrap()),
            "{report}"
        );
    }

    let workspace = typeql_lsp::workspace::Workspace::load(&lsp.root).unwrap();
    typeql_lsp::workspace_owner::stop(&workspace).unwrap();
    assert_eq!(
        original_error(&mut lsp, 90, changed.lines().count())["message"],
        cause
    );
    lsp.hover(91);
    assert!(lsp.response(91)["result"].is_null());

    lsp.saved("demo/bad.lua", &format!("{changed}return ns\n"));
    let repaired = lsp.hover_ready(81);
    assert!(
        repaired["result"]["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("false | true")),
        "{repaired}"
    );
    for (id, module) in [
        "demo.bad",
        "demo.forward",
        "demo.model",
        "demo.reader",
        "demo.dynamic",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            inspect(
                &mut lsp,
                82 + id as i64,
                json!({"namespace":format!("@error/{module}")})
            ),
            json!({})
        );
    }
    assert!(complete(&mut lsp, 87).to_string().contains("field"));
    assert!(display(&mut lsp, 88, "demo/model.lua")
        .get("error")
        .is_none());
    assert!(lsp.cli("check").status.success());
    assert!(lsp.cli("sql").status.success());
}

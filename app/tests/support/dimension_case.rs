use super::*;

fn result(model: &Model, report: &Value, namespace: &str, name: &str) -> Value {
    model.rpc(
        "typeql/inspect",
        json!({"cell":metric(report,namespace,name)}),
    )["result"]["type"]["Metric"]["result"]
        .clone()
}

fn builtin(name: &str) -> Value {
    json!({"Base":{"Builtin":name}})
}

fn integer() -> Value {
    json!({"Set":{"tag":"refinement","parent":builtin("Number"),"predicate":"integer",
        "step":null,"temporal":"","unit":""}})
}

#[test]
fn case_rejects_a_metric_receiver_and_non_boolean_conditions() {
    let cases = [
        (
            "Row.id:case{{true, 1}}",
            "case requires a dimension receiver; use Domain:case{{metric:is(S), ...}}",
        ),
        (
            "Row:case{{Admin, 1}}",
            "case condition must be a Bool expression; use x:is(...) to test membership",
        ),
        (
            "Row:case{{42, 1}}",
            "case condition must be a Bool expression; use x:is(...) to test membership",
        ),
    ];
    let mut actual = Vec::new();
    for (expression, expected) in cases {
        let source = format!(
            "local tq=require('typeql');local ns=tq.namespace('probe');ns.Row=tq.dimension();\
            ns.Admin=tq.dimension(ns.Row);local Row=ns.Row:with_namespace(ns);local Admin=ns.Admin;\
            Row:declare('id',tq.Integer);local bad={expression};return Row"
        );
        let model = Model::new(&[("demo/model.lua", &source)]);
        actual.push((
            expression,
            messages(&model.rebuild()["errors"])
                .map(str::to_owned)
                .collect::<Vec<_>>(),
            vec![expected.to_string()],
        ));
    }
    let mismatches = actual
        .iter()
        .filter(|(_, got, want)| got != want)
        .collect::<Vec<_>>();
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

#[test]
fn case_membership_narrows_the_receiver_and_excludes_unreachable_defaults() {
    let source = r#"
local tq = require('typeql')
local p = tq.namespace('cases')
p.User = tq.dimension()
p.Bot = tq.dimension()
local User, Bot = p.User:with_namespace(p), p.Bot:with_namespace(p)
User:declare('id', tq.Integer, {inverse=true})
Bot:declare('id', tq.Integer, {inverse=true})
local people = tq.catalog{schema=User, rows={{id=1}}}
local bots = tq.catalog{schema=Bot, rows={{id=2}}}
local d = tq.file_namespace('decoded')
User:from(people, function(read)
  local out=read:with_namespace(d); out.id=read:with_namespace(people.columns).id; return out
end, {identity='id'})
Bot:from(bots, function(read)
  local out=read:with_namespace(d); out.id=read:with_namespace(bots.columns).id; return out
end, {identity='id'})
p.Actor=User|Bot
local Actor=p.Actor:with_namespace(tq.namespace('report'))
Actor.complete=Actor:case{{Actor:is(User), User.id}, {Actor:is(Bot), Bot.id}}
Actor.unreachable=Actor:case{{Actor:is(User), User.id}, {Actor:is(Bot), Bot.id}, default='unreachable'}
Actor.negated=Actor:case{{Actor:is_not(User), Bot.id}, default=User.id}
return Actor
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let actual =
        ["complete", "unreachable", "negated"].map(|name| result(&model, &report, "report", name));
    assert_eq!(actual, [integer(), integer(), integer()]);
    let query = model.command(&["sql"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[
                {"name":"complete and complementary branch cases","sql":sql,"parameters":[],"expected":[
                    {"complete":1,"unreachable":1,"negated":1},{"complete":2,"unreachable":2,"negated":2}
                ]}
            ]}),
            false
        ),
        1
    );
}

#[test]
fn case_narrows_its_tested_relation_cell_and_skips_null_boolean_values() {
    let source = r#"
local tq = require('typeql')
local p = tq.use('cases')
p.User = tq.dimension()
p.Admin = tq.dimension(p.User)
local User, Admin = p.User:with_namespace(p), p.Admin:with_namespace(p)
User:declare('id', tq.Integer, {inverse=true})
User:declare('name', tq.String)
User:declare('manager', p.User | nil)
User:declare('active', tq.Bool | nil)
local raw = tq.namespace('raw')
raw.User = tq.dimension()
local rows = raw.User:with_namespace(raw)
rows:declare('id', tq.Integer)
rows:declare('name', tq.String)
rows:declare('manager', tq.Integer | nil)
rows:declare('active', tq.Bool | nil)
local flags = tq.file_namespace('admin')
local people = rows:materialized_as{database='fixture', table='case_users'}
local decoded = tq.file_namespace('decoded')
User:from(people, function(read)
  local r=read:with_namespace(people.columns); local out=read:with_namespace(decoded)
  out.id=r.id; out.name=r.name; out.manager=User.id:inverse(r.manager); out.active=r.active
  return out
end, {identity='id'})
local admin = Admin:with_namespace(flags)
admin:declare('id', tq.Integer, {inverse=true})
local official = tq.file_namespace('official')
local admins = tq.catalog{schema=admin:with_namespace(flags), rows={{id=3}}}
Admin:with_namespace(flags):from(admins, function(read)
  local out=read:with_namespace(official); out.id=read:with_namespace(admins.columns).id; return out
end, {identity='id'})
local out=User:with_namespace(tq.namespace('report'))
out.id=User.id
out.label=User:case{{User.manager:is(Admin), User.manager.name}, {User.active, User.name}, default='none'}
local special=tq.file_namespace('special')
special.SelectedAdmin=User:filter(User.id:is(3))
local SelectedAdmin=special.SelectedAdmin
SelectedAdmin:with_namespace(special).badge=User.name
out.badge=User:case{{User.manager:is(SelectedAdmin), User.manager:with_namespace(special).badge}, default='guest'}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let actual = ["label", "badge"].map(|name| result(&model, &report, "report", name));
    assert_eq!(actual, [builtin("String"), builtin("String")]);
    let query = model.command(&["sql"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[{"database":"fixture","name":"case_users",
                "fields":[{"name":"id","kind":"any"},{"name":"name","kind":"string"},
                          {"name":"manager","kind":"any"},{"name":"active","kind":"boolean"}],
                "rows":[{"id":1,"name":"child","manager":3},{"id":2,"name":"null flag","manager":null},
                        {"id":3,"name":"manager","active":true}]}],"queries":[
                {"name":"relation case and nullable boolean","sql":sql,"parameters":[],"expected":[
                    {"id":1,"label":"manager","badge":"manager"},
                    {"id":2,"label":"none","badge":"guest"},
                    {"id":3,"label":"manager","badge":"guest"}
                ]}
            ]}),
            false
        ),
        1
    );
}

fn column_types(model: &Model, path: &str) -> std::collections::BTreeMap<String, String> {
    display(model, path)["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|column| {
            (
                column["name"].as_str().unwrap().to_owned(),
                column["type"]["name"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

const NARROWED_ROWS: &str = r#"
local tq = require('typeql')
local ns = tq.namespace('narrow')
ns.Row = tq.dimension()
local Row = ns.Row:with_namespace(ns)
Row:declare('id', tq.Integer, {inverse=true})
Row:declare('code', tq.Integer)
Row:declare('parent', ns.Row | nil)
local raw = tq.namespace('raw')
raw.Row = tq.dimension()
local rows = raw.Row:with_namespace(raw)
rows:declare('id', tq.Integer)
rows:declare('code', tq.Integer)
rows:declare('parent', tq.Integer | nil)
local stored = rows:materialized_as{database='fixture', table='case_rows'}
local decoded = tq.file_namespace('decoded')
Row:from(stored, function(read)
  local r=read:with_namespace(stored.columns); local out=read:with_namespace(decoded)
  out.id=r.id; out.code=r.code; out.parent=Row.id:inverse(r.parent)
  return out
end, {identity='id'})
local out = Row:with_namespace(tq.namespace('report'))
out.id = Row.id
BODY
return out
"#;

fn narrowed_rows(body: &str) -> Model {
    Model::new(&[("demo/model.lua", &NARROWED_ROWS.replace("BODY", body))])
}

fn narrowed_rows_sql(model: &Model) -> String {
    let query = model.command(&["sql"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    String::from_utf8(query.stdout).unwrap()
}

fn narrowed_rows_fixture(sql: String, expected: Value) -> Value {
    json!({"tables":[{"database":"fixture","name":"case_rows",
        "fields":[{"name":"id","kind":"any"},{"name":"code","kind":"any"},{"name":"parent","kind":"any"}],
        "rows":[{"id":1,"code":1,"parent":null},{"id":2,"code":99,"parent":3},{"id":3,"code":2,"parent":null}]}],
        "queries":[{"name":"case narrowing","sql":sql,"parameters":[],"expected":expected}]})
}

#[test]
fn case_narrowing_does_not_reach_values_read_on_other_facts() {
    let model = narrowed_rows(
        r#"
out.previous = Row:case{{Row.code:is(1,2), Row.code:lag{order_by=Row.id}}, default=0}
out.previous_kind = Row:case{{out.previous:is(0,1,2), 'small'}, {out.previous:is(nil), 'none'}, default='other'}
out.child = Row:case{{Row.code:is(1,2), Row.code:max{by=Row.parent}}, default=0}
out.child_kind = Row:case{{out.child:is(0,1,2), 'small'}, {out.child:is(nil), 'none'}, default='other'}
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    let sql = narrowed_rows_sql(&model);
    assert_eq!(
        sql_execution::check(
            &narrowed_rows_fixture(
                sql,
                json!([
                    {"id":1,"previous":null,"previous_kind":"none","child":null,"child_kind":"none"},
                    {"id":2,"previous":0,"previous_kind":"small","child":0,"child_kind":"small"},
                    {"id":3,"previous":99,"previous_kind":"other","child":99,"child_kind":"other"}
                ])
            ),
            false
        ),
        1
    );
    let types = column_types(&model, "demo/model.lua");
    assert_eq!(
        types,
        [
            ("id", "Integer"),
            ("previous", "Integer | Null"),
            ("previous_kind", "\"none\" | \"other\" | \"small\""),
            ("child", "Integer | Null"),
            ("child_kind", "\"none\" | \"other\" | \"small\""),
        ]
        .map(|(name, dtype)| (name.to_owned(), dtype.to_owned()))
        .into(),
    );
}

#[test]
fn case_narrowed_types_are_normalized() {
    let model = narrowed_rows(
        "out.code = Row:case{{Row.code:is(1,2), Row.code}, {Row.code:is(2,3), Row.code}}",
    );
    assert_errors(&model.rebuild(), &[]);
    assert_eq!(
        column_types(&model, "demo/model.lua")["code"],
        "1 | 2 | 3 | Null"
    );
}

#[test]
fn case_checks_unreachable_branches_and_defaults_without_typing_them() {
    let other = "ns.Other = tq.dimension()\nns.Other:with_namespace(ns):declare('x', tq.String)\n";
    let cases = [
        "out.bad = Row:case{{Row.code:is(1), 1}, default=ns.Other:with_namespace(ns).x}",
        "out.bad = Row:case{{Row.code:is(tq.Integer), 1}, default=ns.Other:with_namespace(ns).x}",
        "out.bad = Row:case{{Row.code:is(tq.Integer), 1}, {Row.code:is(2), ns.Other:with_namespace(ns).x}}",
    ];
    let mut actual = Vec::new();
    for case in cases {
        let model = narrowed_rows(&format!("{other}{case}"));
        actual.push((
            case,
            messages(&model.rebuild()["errors"])
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        ));
    }
    assert_eq!(
        actual,
        cases.map(|case| (
            case,
            vec!["selected metric is not applicable to receiver domain".to_owned()]
        ))
    );
    let model = narrowed_rows(
        "out.code = Row:case{{Row.code:is(tq.Integer), 1}, {Row.code:is(2), 'unreachable'}, default=Row.code:to_string()}",
    );
    assert_errors(&model.rebuild(), &[]);
    assert_eq!(column_types(&model, "demo/model.lua")["code"], "1");
}

const MIXED_DECODER: &str = r#"
local tq = require("typeql")
local probe = tq.namespace("probe")
probe.Event = tq.dimension()
local Event = probe.Event:with_namespace(probe)
Event:declare("id", tq.product{source = tq.String, native_id = tq.Integer | tq.String}, {inverse = true})
local archive = probe.Event:with_namespace(tq.file_namespace("archive"))
archive:declare("native_id", tq.Integer)
local Archive = archive:materialized_as{database = "fixture", table = "archive_events"}
local current = probe.Event:with_namespace(tq.file_namespace("current"))
current:declare("native_id", tq.String)
local Current = current:materialized_as{database = "fixture", table = "current_events"}
Event:from({archive = Archive, current = Current}, function(reads)
  local a = reads.archive:with_namespace(Archive.columns)
  local c = reads.current:with_namespace(Current.columns)
  local all = tq.one_of{reads.archive, reads.current}
  local out = all:with_namespace(tq.file_namespace("decoded"))
  out.id = all:case{
    {all:is(reads.archive), tq.tuple{source = "archive", native_id = a.native_id}},
    {all:is(reads.current), tq.tuple{source = "current", native_id = c.native_id}},
  }
  return out
end, {identity = "id"})
return Event
"#;

#[test]
fn case_recovers_mixed_native_keys_from_distinct_selected_sources() {
    let model = Model::new(&[("demo/model.lua", MIXED_DECODER)]);
    let check = model.command(&["check"]);
    let checked: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_errors(&checked, &[]);
    assert!(check.status.success(), "{check:?}");
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let dtype = result(
        &model,
        &report,
        r#"file-named:["file:demo/model","decoded"]"#,
        "id",
    );
    let variant = |source, native_id| {
        let origin = json!({"Set":{"tag":"literal","primitive":builtin("String"),"value":source}});
        json!({"Set":{"tag":"product","left":native_id,"right":origin,"fields":[
            {"name":"native_id","path":["left"],"type":native_id},
            {"name":"source","path":["right"],"type":origin}
        ]}})
    };
    assert_eq!(
        dtype,
        json!({"Set":{"tag":"union","parts":[variant("archive", integer()),variant("current", builtin("String"))]}}),
        "{dtype}"
    );
    let source = MIXED_DECODER.replace(
        "return Event",
        r#"
local out = Event:with_namespace(tq.file_namespace("report"))
out.source = Event.id.source
out.native_id = Event.id.native_id
local fact = Event.id:inverse(Event.id)
out.archive = Event.id:inverse(tq.tuple{source = "archive", native_id = 42}):eq(fact)
out.current = Event.id:inverse(tq.tuple{source = "current", native_id = "42"}):eq(fact)
return out
"#,
    );
    let report = model.save("demo/model.lua", &source);
    assert_errors(&report, &[]);
    let query = model.command(&["sql"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[
              {"database":"fixture","name":"archive_events","fields":[{"name":"native_id","kind":"any"}],"rows":[{"native_id":42}]},
              {"database":"fixture","name":"current_events","fields":[{"name":"native_id","kind":"string"}],"rows":[{"native_id":"42"}]}],
              "queries":[{"name":"case recovery preserves both native keys","sql":sql,"parameters":[],"expected":[
                {"source":"archive","native_id":"42","archive":true,"current":false},
                {"source":"current","native_id":"42","archive":false,"current":true}]}]}),
            false
        ),
        1
    );
}

#[test]
fn published_prepared_alias_of_defined_dimension_preserves_exact_type() {
    let source = r#"
local tq = require('typeql')
local ns = tq.namespace('probe')
tq.set_default_namespace(ns)
ns.Row=tq.dimension()
local Row=ns.Row:with_namespace(ns)
Row:declare('confirmed', tq.Bool|nil)
local selected=Row.confirmed:defined()
selected.x=1
ns.Selected=selected
local out=ns.Selected:with_namespace(tq.namespace('out'))
out.confirmed=Row.confirmed
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    assert_eq!(result(&model, &report, "out", "confirmed"), builtin("Bool"));
}

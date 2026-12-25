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
            "Row.identifier:case{{true, 1}}",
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
            "local ns=tq.namespace('probe');ns.Row=tq.dimension{{key=tq.Integer}};\
            ns.Admin=tq.dimension(ns.Row);local Row=ns.Row:with_namespace(ns);local Admin=ns.Admin;\
            Row:declare('identifier',tq.Integer);local bad={expression};return Row"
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

local p = tq.namespace('cases')
p.User = tq.dimension{key=tq.Integer}
p.Bot = tq.dimension{key=tq.Integer}
local User, Bot = p.User:with_namespace(p), p.Bot:with_namespace(p)


local tables = tq.namespace('case_tables')
local people = tq.catalog{schema=p.User, rows={{id=1}}}
people.id = User.id.key[1]
tables.PEOPLE = people
local bots = tq.catalog{schema=p.Bot, rows={{id=2}}}
bots.id = Bot.id.key[1]
tables.BOTS = bots
User:require_storage{from={tables.PEOPLE}}
Bot:require_storage{from={tables.BOTS}}
p.Actor=User|Bot
local Actor=p.Actor:with_namespace(tq.namespace('report'))
Actor.complete=Actor:case{{Actor:is(User), User.id.key[1]}, {Actor:is(Bot), Bot.id.key[1]}}
Actor.unreachable=Actor:case{{Actor:is(User), User.id.key[1]}, {Actor:is(Bot), Bot.id.key[1]}, default='unreachable'}
Actor.negated=Actor:case{{Actor:is_not(User), Bot.id.key[1]}, default=User.id.key[1]}
return Actor
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let actual =
        ["complete", "unreachable", "negated"].map(|name| result(&model, &report, "report", name));
    assert_eq!(actual, [integer(), integer(), integer()]);
    let query = model.command(&["sql", "demo/model.lua"]);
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

local p = tq.use('cases')
p.User = tq.dimension{key=tq.Integer}
p.Admin = tq.dimension(p.User)
local User, Admin = p.User:with_namespace(p), p.Admin:with_namespace(p)

User:declare('name', tq.String)
User:declare('manager', p.User | nil)
User:declare('active', tq.Bool | nil)
local flags = tq.file_namespace('admin')
local tables = tq.namespace('case_tables')
local people = p.User:materialized_as{database='fixture', table='case_users'}
people.id = User.id.key[1]; people.name = User.name; people.manager = User.manager.id.key[1]; people.active = User.active
tables.PEOPLE = people
User:require_storage{from={tables.PEOPLE}}
local admin = Admin:with_namespace(flags)

local admins = tq.catalog{schema=p.Admin, rows={{id=3}}}
admins.id = admin.id.key[1]
tables.ADMINS = admins
admin:require_storage{from={tables.ADMINS}}
local out=User:with_namespace(tq.namespace('report'))
out.identifier=User.id.key[1]
out.label=User:case{{User.manager:is(Admin), User.manager.name}, {User.active, User.name}, default='none'}
local special=tq.file_namespace('special')
special.SelectedAdmin=User:filter(User.id.key[1]:is(3))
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
    let query = model.command(&["sql", "demo/model.lua"]);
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
                    {"identifier":1,"label":"manager","badge":"manager"},
                    {"identifier":2,"label":"none","badge":"guest"},
                    {"identifier":3,"label":"manager","badge":"guest"}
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

local ns = tq.namespace('narrow')
ns.Row = tq.dimension{key=tq.Integer}
local Row = ns.Row:with_namespace(ns)

Row:declare('code', tq.Integer)
Row:declare('parent', ns.Row | nil)
local stored = ns.Row:materialized_as{database='fixture', table='case_rows'}
stored.id = Row.id.key[1]; stored.code = Row.code; stored.parent = Row.parent:with_namespace(ns).id.key[1]
local tables = tq.namespace('case_tables')
tables.ROWS = stored
Row:require_storage{from={tables.ROWS}}
local out = Row:with_namespace(tq.namespace('report'))
out.identifier = Row.id.key[1]
BODY
return out
"#;

fn narrowed_rows(body: &str) -> Model {
    Model::new(&[("demo/model.lua", &NARROWED_ROWS.replace("BODY", body))])
}

fn narrowed_rows_sql(model: &Model) -> String {
    let query = model.command(&["sql", "demo/model.lua"]);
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
out.previous = Row:case{{Row.code:is(1,2), Row.code:lag{order_by=Row.id.key[1]}}, default=0}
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
                    {"identifier":1,"previous":null,"previous_kind":"none","child":null,"child_kind":"none"},
                    {"identifier":2,"previous":0,"previous_kind":"small","child":0,"child_kind":"small"},
                    {"identifier":3,"previous":99,"previous_kind":"other","child":99,"child_kind":"other"}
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
            ("identifier", "Integer"),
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
    let other = "ns.Other = tq.dimension{key=tq.Integer}\nns.Other:with_namespace(ns):declare('x', tq.String)\n";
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

/// Two parts of one base keyed by a tuple whose native component is an
/// Integer in the archive and a String in the current table. The parts are a
/// literal partition of `identifier.source` (rule 7), so the planner assembles them.
const MIXED_DECODER: &str = r#"

local probe = tq.namespace("probe")
probe.Event = tq.dimension{key=tq.Integer}
local Event = probe.Event:with_namespace(probe)
local Source = tq.value(tq.String, "archive") | tq.value(tq.String, "current")
Event:declare("identifier", tq.product{source = Source, native_id = tq.Integer | tq.String}, {inverse = true})
local tables = tq.namespace("event_tables")
local function part(source)
  local stored = probe.Event:filter(Event.identifier.source:eq(source))
    :materialized_as{database = "fixture", table = source .. "_events", key = {"native_id"}}
  stored.native_id = Event.identifier.native_id
  stored.event = Event.id.key[1]
  return stored
end
tables.ARCHIVE = part("archive")
tables.CURRENT = part("current")
Event:require_storage{from={tables.ARCHIVE, tables.CURRENT}}
return Event
"#;

#[test]
fn case_requires_a_common_inverse_carrier_and_preserves_distinct_tags() {
    let model = Model::new(&[("demo/model.lua", MIXED_DECODER)]);
    let errors = model.rebuild();
    assert!(messages(&errors["errors"]).any(|s| s.contains("native_id") && s.contains("one type")), "{errors:?}");
    let compatible = MIXED_DECODER.replace("tq.Integer | tq.String", "tq.String");
    assert_errors(&model.save("demo/model.lua", &compatible), &[]);
    let check = model.command(&["check"]);
    let checked: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_errors(&checked, &[]);
    assert!(check.status.success(), "{check:?}");
    let source = compatible.replace(
        "return Event",
        r#"
local out = Event:with_namespace(tq.file_namespace("report"))
out.source = Event.identifier.source
out.native_id = Event.identifier.native_id
local fact = Event.identifier:inverse(Event.identifier)
out.archive = Event.identifier:inverse(tq.tuple{source = "archive", native_id = "42"}):eq(fact)
out.current = Event.identifier:inverse(tq.tuple{source = "current", native_id = "42"}):eq(fact)
return out
"#,
    );
    let report = model.save("demo/model.lua", &source);
    assert_errors(&report, &[]);
    let query = model.command(&["sql", "demo/model.lua"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[
              {"database":"fixture","name":"archive_events","fields":[{"name":"event","kind":"number"},{"name":"native_id","kind":"string"}],"rows":[{"event":1,"native_id":"42"}]},
              {"database":"fixture","name":"current_events","fields":[{"name":"event","kind":"number"},{"name":"native_id","kind":"string"}],"rows":[{"event":2,"native_id":"42"}]}],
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

local ns = tq.namespace('probe')
tq.set_default_namespace(ns)
ns.Row=tq.dimension{key=tq.Integer}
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

#[test]
fn case_narrows_product_inputs_and_casts_before_projection() {
    let source = r#"

local ns = tq.namespace('entries')
tq.use(ns)
ns.Entry = tq.dimension{key=tq.Integer}
local Entry = ns.Entry
local linear = tq.product{order_id=tq.String,item_id=tq.String}
local num = tq.product{source=tq.value(tq.String,'numeric'),native_id=tq.Integer}
local line = tq.product{source=tq.value(tq.String,'line'),native_id=linear}
local d = Entry:with_namespace(ns)
d:declare('identifier', num | line)
d:declare('native', tq.Integer | linear)
d:declare('s', tq.Integer | tq.String)
d:declare('requested_source', tq.String)
d:declare('stamp', tq.Time)
local out = Entry:with_namespace(tq.namespace('out'))
out.direct = Entry:case{{Entry.native:is(linear),Entry.native.order_id}}
out.cast = Entry:case{{Entry.native:is(linear),Entry.native:as_type(linear).order_id}}
out.scalar = Entry:case{{Entry.s:is(tq.String),Entry.s:as_type(tq.String)}}
out.whole = Entry:case{{Entry.identifier:is(line),Entry.identifier.native_id.order_id}}
out.equal = Entry:case{{Entry.identifier.source:eq('line'),Entry.identifier.native_id.order_id}}
out.unequal = Entry:case{{Entry.identifier.source:ne('numeric'),Entry.identifier.native_id.order_id}}
out.conjunction = Entry:case{{Entry.identifier.source:eq('line'):and_(Entry.native:is(linear)),Entry.identifier.native_id.order_id}}
out.otherwise = Entry:case{{Entry.native:is(tq.Integer),'number'},default=Entry.native.order_id}
out.instant = Entry:case{{Entry.stamp:eq(tq.value(tq.Time,'2026-06-01T00:00:00Z')),Entry.requested_source}}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let columns = column_types(&model, "demo/model.lua");
    for name in [
        "direct",
        "cast",
        "scalar",
        "whole",
        "equal",
        "unequal",
        "conjunction",
        "instant",
    ] {
        assert_eq!(columns[name], "Null | String", "{name}");
    }
    assert_eq!(columns["otherwise"], "String");
    let bad = source.replace(
        "return out",
        r#"
out.bad = Entry:case{{Entry.identifier.source:eq(Entry.requested_source),Entry.identifier.native_id.order_id}}
return out
"#,
    );
    assert_errors(&model.save("demo/model.lua", &bad), &["no metric order_id"]);

    let direct = "out.direct = Entry:case{{Entry.native:is(linear),Entry.native.order_id}}";
    let guarded = "out.direct = Entry:case{{Entry.native:is(linear),shared}}";
    let raw = "out.raw = shared";
    for (first, second) in [(raw, guarded), (guarded, raw)] {
        let shared = source.replace(
            direct,
            &format!("local shared = Entry.native.order_id\n{first}\n{second}"),
        );
        let report = model.save("demo/model.lua", &shared);
        assert_errors(&report, &["no metric order_id"]);
        let raw_line = shared.lines().position(|line| line == raw).unwrap() + 1;
        assert_eq!(report["errors"][0]["line"], raw_line, "{report}");
        let direct = model.rpc(
            "typeql/inspect",
            json!({"cell":metric(&report,"out","direct")}),
        );
        assert_eq!(
            direct["result"]["value"]["Metric"]["properties"]["nullable"],
            true
        );
    }
}

#[test]
fn saved_case_projection_is_specialized_after_a_dependency_widens() {
    let types = r#"

local ns = tq.namespace('entry_types')
tq.set_default_namespace(ns)
ns.Linear = tq.product{item_id=tq.String,order_id=tq.String}
ns.Payload = ns.Linear
return true
"#;
    let entry = r#"

local types = tq.namespace('entry_types')
local ns = tq.namespace('entries')
tq.use(ns)
ns.Entry = tq.dimension{key=tq.Integer}
local Entry = ns.Entry
Entry:with_namespace(ns):declare('native',types.Payload)
local out = Entry:with_namespace(tq.file_namespace('out'))
out.order = Entry:case{{Entry.native:is(types.Linear),Entry.native.order_id}}
return out
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            " return true",
        ),
        ("demo/types.lua", types),
        ("demo/consumer.lua", entry),
    ]);
    assert_errors(&model.rebuild(), &[]);
    assert_eq!(column_types(&model, "demo/consumer.lua")["order"], "String");
    let widened = types.replace(
        "ns.Payload = ns.Linear",
        "ns.Payload = tq.Integer | ns.Linear",
    );
    let report = model.save("demo/types.lua", &widened);
    assert_errors(&report, &[]);
    assert!(
        !report["attempt"]["modules"]
            .as_array()
            .unwrap()
            .contains(&json!("demo.consumer")),
        "{report}"
    );
    assert_eq!(
        column_types(&model, "demo/consumer.lua")["order"],
        "Null | String"
    );
}

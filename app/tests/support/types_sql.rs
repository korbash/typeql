//! Typing, aggregate and SQL contracts of filters, display and diagnostics.
use super::*;
use crate::diagnostic_messages::assert_cli_model_error;

const ROWS: &str = r#"

local ns = tq.namespace('t')
ns.Row = tq.dimension{key=tq.Integer}
local Row = ns.Row:with_namespace(ns)

Row:declare('amount', tq.Integer)
Row:declare('name', tq.String)
Row:declare('flag', tq.Bool)
Row:declare('day', tq.Day)
Row:declare('stamp', tq.Time)
local stored = ns.Row:materialized_as{database='fixture', table='rows'}
stored.ID = Row.id.key[1]; stored.AMOUNT = Row.amount; stored.NAME = Row.name
stored.FLAG = Row.flag; stored.DAY = Row.day; stored.STAMP = Row.stamp
local dwh = tq.namespace('dwh')
dwh.ROWS = stored
Row:require_storage{from={dwh.ROWS}}
local out = tq.file_namespace('report')
BODY
"#;

fn rows(body: &str) -> Model {
    Model::new(&[("demo/model.lua", &ROWS.replace("BODY", body))])
}

fn typed(kind: &str, text: &str) -> Value {
    json!({"__snowflake_scalar": kind, "text": text})
}

fn execute(model: &Model, expected: Value) {
    let query = model.command(&["sql", "demo/model.lua"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    let fields = ["id", "amount", "name", "flag", "day", "stamp"]
        .map(|name| json!({"name": name, "kind": "any"}));
    let rows = json!([
        {"id":1,"amount":1,"name":"a","flag":true,
         "day":typed("TIMESTAMP_TZ","2024-01-01T00:00:00Z"),
         "stamp":typed("TIMESTAMP_TZ","2024-01-02T03:04:05Z")},
        {"id":2,"amount":1,"name":"b","flag":false,
         "day":typed("TIMESTAMP_TZ","2024-02-01T00:00:00Z"),
         "stamp":typed("TIMESTAMP_TZ","2024-02-02T03:04:05Z")}
    ]);
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[{"database":"fixture","name":"rows","fields":fields,"rows":rows}],
                "queries":[{"name":"types and SQL","sql":sql,"parameters":[],"expected":expected}]}),
            false
        ),
        1,
        "{sql}"
    );
}

fn types(model: &Model) -> std::collections::BTreeMap<String, String> {
    display(model, "demo/model.lua")["columns"]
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

fn errors(model: &Model) -> Vec<String> {
    messages(&model.rebuild()["errors"])
        .map(str::to_owned)
        .collect()
}

/// Both the model check and SQL compilation reject the model with exactly
/// these diagnostics.
fn rejected(model: &Model, expected: &[&str]) {
    assert_cli_model_error(model.command(&["check"]), model.command(&["sql", "demo/model.lua"]), expected);
}

#[test]
fn filter_predicate_must_be_applicable_to_the_receiver() {
    rejected(
        &rows("local total = Row.amount:sum{by=Row.name}\nreturn Row:filter(total:is(2)):with_namespace(ns)"),
        &["filter predicate on String is not applicable to receiver domain t.Row"],
    );
}

#[test]
fn a_filter_by_a_total_keeps_every_fact_or_none() {
    // A total means its value at `tq.unit` in a filter, as in any formula.
    for (total, expected) in [(2, json!([{"n":1}, {"n":1}])), (3, json!([]))] {
        for condition in ["Row.amount:sum()", "Row.amount:sum():at(tq.unit)"] {
            let model = rows(&format!(
                "ns.Kept = Row:filter({condition}:is({total}))\nlocal v = ns.Kept:with_namespace(out)\nv.n = Row.amount\nreturn v"
            ));
            assert_errors(&model.rebuild(), &[]);
            execute(&model, expected.clone());
        }
    }
}

#[test]
fn unit_filter_reads_the_unkeyed_aggregate_on_its_single_fact() {
    let model = rows("return tq.Unit:filter(Row.amount:sum():is(2))");
    assert_errors(&model.rebuild(), &[]);
    execute(&model, json!([{"id":r#"{"type":"Unit","key":[]}"#}]));
    let model = rows("return tq.Unit:filter(Row.amount:sum():is(3))");
    assert_errors(&model.rebuild(), &[]);
    execute(&model, json!([]));
}

#[test]
fn unions_absorb_subsumed_alternatives_and_mixed_columns_follow_the_type() {
    let model = rows(
        r#"
local v = Row:with_namespace(out)
v.identifier = Row.id.key[1]
v.chosen = Row.flag:choose(Row.day, Row.stamp)
v.mixed = Row:case{{Row.flag, Row.day}, {Row.amount:gt(1), Row.name}, default=Row.stamp}
v.dated = Row:case{{Row.flag, Row.day}, default=Row.name}
return v
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    assert_eq!(
        types(&model),
        [
            ("identifier", "Integer"),
            ("chosen", "Time"),
            ("mixed", "String | Time"),
            ("dated", "Day | String"),
        ]
        .map(|(name, dtype)| (name.to_owned(), dtype.to_owned()))
        .into(),
    );
    execute(
        &model,
        json!([
            {"identifier":1,"chosen":"2024-01-01T00:00:00Z","mixed":"2024-01-01T00:00:00.000000000+00:00","dated":"2024-01-01"},
            {"identifier":2,"chosen":"2024-02-02T03:04:05Z","mixed":"2024-02-02T03:04:05.000000000+00:00","dated":"b"}
        ]),
    );
}

#[test]
fn explicit_report_metric_may_return_unit_and_shows_all() {
    let model = rows(
        r#"
local v = Row:with_namespace(out)
v.identifier = Row.id.key[1]
v.fact = Row:case{{Row.flag, Row.day}, default=tq.unit}
return v
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    execute(
        &model,
        json!([{"identifier":1,"fact":"2024-01-01"},{"identifier":2,"fact":"all"}]),
    );
}

#[test]
fn date_conversions_accept_only_the_option_table() {
    for (body, expected) in [
        (
            "v.a = Row.name:to_date('DD.MM.YYYY')",
            "to_date options must be a table; use to_date{format = 'DD.MM.YYYY'}",
        ),
        (
            "v.a = Row.name:to_datetime('YYYY-MM-DD')",
            "to_datetime options must be a table; use to_datetime{format = 'YYYY-MM-DD'}",
        ),
        (
            "v.a = Row.amount:to_datetime('second')",
            "to_datetime options must be a table; use to_datetime{unit = 'second'}",
        ),
    ] {
        let model = rows(&format!(
            "local v = Row:with_namespace(out)\n{body}\nreturn v"
        ));
        assert_eq!(errors(&model), [expected], "{body}");
    }
    let model = rows(
        "local v = Row:with_namespace(out)\nv.a = Row.name:to_date{format='DD.MM.YYYY'}\nreturn v",
    );
    assert_errors(&model.rebuild(), &[]);
    let query = model.command(&["sql", "demo/model.lua"]);
    assert!(String::from_utf8(query.stdout)
        .unwrap()
        .contains(r#"'DD.MM.YYYY') AS "a""#));
}

#[test]
fn window_keys_reject_named_tables() {
    for (body, expected) in [
        (
            "Row.amount:lag{partition_by={byer=Row.name}, order_by=Row.id.key[1]}",
            "partition_by expects a metric or a list of metrics, not named keys",
        ),
        (
            "Row.amount:row_number{order_by={first=Row.day, second=Row.id.key[1]}}",
            "order_by expects a metric or a list of metrics, not named keys",
        ),
    ] {
        let model = rows(&format!(
            "local v = Row:with_namespace(out)\nv.a = {body}\nreturn v"
        ));
        assert_eq!(errors(&model), [expected], "{body}");
    }
}

#[test]
fn unary_minus_keeps_the_operand_type() {
    let model = rows(
        r#"
local v = Row:with_namespace(out)
v.negative = -Row.amount
v.total = (-Row.amount):sum()
v.ratio = -(Row.amount / 2)
return v
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    let types = types(&model);
    assert_eq!(
        [&types["negative"], &types["total"], &types["ratio"]],
        ["Integer", "Integer | Null", "Number"]
    );
    let model = rows("local v = Row:with_namespace(out)\nv.u = -tq.unit\nreturn v");
    assert_eq!(
        errors(&model),
        ["unary - is not available for metric type Unit"]
    );
}

#[test]
fn intersection_of_independent_roots_is_empty() {
    let model = rows(
        r#"
ns.Bot = tq.dimension{key=tq.Integer}
return ns.Row & ns.Bot
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    let shown = display(&model, "demo/model.lua");
    assert_eq!(shown["dimension"]["type"]["name"], "Empty");
    // A field on the empty dimension is reported instead of vanishing.
    let model =
        rows("ns.Bot = tq.dimension{key=tq.Integer}\nlocal both = ns.Row & ns.Bot\nboth.k = 1\nreturn both");
    assert_eq!(
        errors(&model),
        ["metric domain is provably empty; no fact can read this metric"]
    );
}

const DEALS: &str = r#"
ns.Deal = tq.dimension{key=tq.Integer}
local Deal = ns.Deal:with_namespace(ns)
Deal:declare('amount', tq.Number)
Deal:declare('note', tq.String)
Deal:declare('buyer', ns.Row)
Deal:declare('day', tq.Day)
Deal:declare('flag', tq.Bool)
local v = Deal:with_namespace(out)
"#;

#[test]
fn diagnostics_name_the_types_involved() {
    let cases = [
        (
            "v.a = Deal.amount .. 'x'",
            "literal type String is incompatible with expected Number",
        ),
        (
            "v.a = Deal.amount + 'x'",
            "literal type String is incompatible with expected Number",
        ),
        (
            "v.a = Deal.amount .. Deal.note",
            ".. is not available for metric type Number",
        ),
        (
            "v.a = tq.tuple({b=Deal.buyer}, Deal.day)",
            "unsupported TypeQL literal type table",
        ),
        (
            "v.a = Deal.flag:sum()",
            "sum requires a numeric metric; to count true values use count over a filter: D:filter(predicate):count()",
        ),
        (
            "v.a = Deal.flag:avg()",
            "avg requires a numeric metric; to count true values use count over a filter: D:filter(predicate):count()",
        ),
        ("v.a = Deal.note:sum()", "sum requires a numeric metric"),
        (
            "local F = Deal:filter(Deal.flag)\nv.a = F:count{by = Deal.buyer}",
            "aggregation key must be derived from the metric source; derive the key from the aggregated dimension",
        ),
        // A key metric that is not defined on the aggregated facts suggests
        // no same-named metric that may not exist there.
        (
            "ns.Gift = tq.dimension{key=tq.Integer}\nns.Gift:with_namespace(ns):declare('buyer', ns.Row)\nv.a = Deal.amount:sum{by = ns.Gift:with_namespace(ns).buyer}",
            "aggregation key must be derived from the metric source; derive the key from the aggregated dimension",
        ),
        (
            "ns.Paid = Deal:filter(Deal.flag)\nv.a = ns.Paid:count{by = Deal.buyer}",
            "aggregation key must be derived from the metric source; for an aggregate over Paid use Paid.buyer",
        ),
    ];
    let mut actual = Vec::new();
    for (body, _) in cases {
        let model = rows(&format!("{DEALS}{body}\nreturn v"));
        actual.push((body, errors(&model)));
    }
    assert_eq!(
        actual,
        cases.map(|(body, expected)| (body, vec![expected.to_owned()]))
    );
}

#[test]
fn case_branch_narrows_only_the_inverse_argument() {
    // `key` is Integer | Null. A branch narrows the lookup argument on the
    // current fact; the inverted identity keeps its own domain.
    let model = rows(
        r#"
local key = Row:case{{Row.flag, Row.amount}}
local v = Row:with_namespace(out)
v.identifier = Row.id.key[1]
v.missing = Row:case{{key:is(nil), Row.id.key[1]:inverse(key)}}
v.found = Row:case{{key:is(tq.Integer), Row.id.key[1]:inverse(key)}}
v.plain = Row.id.key[1]:inverse(key)
return v
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    let columns = types(&model);
    assert_eq!(
        [&columns["missing"], &columns["found"], &columns["plain"]],
        ["Null", "Null | Row", "Null | Row"]
    );
    // On the facts of each branch population the case reads what the lookup
    // without case reads; outside it the case is null.
    execute(
        &model,
        json!([
            {"identifier":1,"missing":null,"found":r#"{"type":{"@base":["t","Row"]},"key":[1]}"#,"plain":r#"{"type":{"@base":["t","Row"]},"key":[1]}"#},
            {"identifier":2,"missing":null,"found":null,"plain":null}
        ]),
    );
}

fn execute_rows(model: &Model, rows: Value, expected: Value) {
    let query = model.command(&["sql", "demo/model.lua"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    let fields = ["id", "amount", "name", "flag", "day", "stamp"]
        .map(|name| json!({"name": name, "kind": "any"}));
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[{"database":"fixture","name":"rows","fields":fields,"rows":rows}],
                "queries":[{"name":"semantic rows","sql":sql,"parameters":[],"expected":expected}]}),
            false
        ),
        1,
        "{sql}"
    );
}

fn semantic_rows() -> Value {
    let row = |id: u32, amount: u32, name: &str, flag: bool, day: &str| {
        json!({"id":id,"amount":amount,"name":name,"flag":flag,
            "day":typed("TIMESTAMP_TZ",day),
            "stamp":typed("TIMESTAMP_TZ","2024-01-02T03:04:05Z")})
    };
    json!([
        row(1, 1, "a", true, "2024-01-01T00:00:00Z"),
        row(2, 1, "all", false, "2024-01-02T00:00:00Z"),
        row(3, 3, "x", false, "2024-01-03T00:00:00Z"),
        row(4, 5, "x", true, "2024-01-04T00:00:00Z"),
        row(5, 2, "x", false, "2024-01-05T00:00:00Z"),
    ])
}

/// Review 7, 4.1 and 4.2: membership tests the runtime carrier of a
/// heterogeneous scalar union, and `top` keeps a null category null.
#[test]
fn membership_tests_heterogeneous_scalar_unions_and_top_keeps_null() {
    let model = rows(
        r#"
local v = Row:with_namespace(out)
v.identifier = Row.id.key[1]
local text = Row:case{{Row.id.key[1]:is(3), nil}, default=Row.name}
local ru = Row:case{{Row.flag, tq.unit}, default=text}
local iu = Row:case{{Row.flag, tq.unit}, default=Row.amount}
local du = Row:case{{Row.flag, tq.unit}, default=Row.day}
v.ru_unit = ru:is(tq.Unit)
v.ru_all = ru:is(tq.unit)
v.ru_text = ru:is(tq.String)
v.ru_null = ru:is(nil)
v.ru_x = ru:is('x')
v.ru_other = ru:is_not(tq.Unit, nil)
v.iu_int = iu:is(tq.Integer)
v.du_day = du:is(tq.Day)
v.top = text:top{by=Row.amount, limit=1, other='other'}
return v
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    let columns = types(&model);
    assert_eq!(
        [&columns["ru_unit"], &columns["du_day"], &columns["top"]],
        ["Bool", "Bool", "Null | String"]
    );
    let row = |id: u32, flags: [bool; 8], top: Value| {
        let names = [
            "ru_unit", "ru_all", "ru_text", "ru_null", "ru_x", "ru_other", "iu_int", "du_day",
        ];
        let mut row = json!({"identifier": id, "top": top});
        for (name, flag) in names.into_iter().zip(flags) {
            row[name] = json!(flag);
        }
        row
    };
    let (t, f) = (true, false);
    // Membership is decided from the plan, never by inspecting the runtime
    // type (SQLite stores Boolean payloads as integers); the rows below are
    // the check of its value.
    let mixed = rows(
        "local v = Row:with_namespace(out)\nv.identifier = Row.id.key[1]\nv.b = Row:case{{Row.flag, Row.flag}, default=Row.amount}:is(tq.Bool)\nreturn v",
    );
    assert_errors(&mixed.rebuild(), &[]);
    let sql = String::from_utf8(mixed.command(&["sql", "demo/model.lua"]).stdout).unwrap();
    let shape = sql_execution::profile(&sql);
    assert!(shape.occurrences("function:TYPEOF") == 0, "{sql}");
    execute_rows(
        &mixed,
        semantic_rows(),
        json!([
            {"identifier":1,"b":true}, {"identifier":2,"b":false}, {"identifier":3,"b":false},
            {"identifier":4,"b":true}, {"identifier":5,"b":false},
        ]),
    );
    execute_rows(
        &model,
        semantic_rows(),
        json!([
            row(1, [t, t, f, f, f, f, f, f], json!("other")),
            row(2, [f, f, t, f, f, t, t, t], json!("other")),
            row(3, [f, f, f, t, f, f, t, t], Value::Null),
            row(4, [t, t, f, f, f, f, f, f], json!("x")),
            row(5, [f, f, t, f, t, t, t, t], json!("x")),
        ]),
    );
}

/// Review 7, 4.1: the Unit dimension's only fact is the unit fact.
#[test]
fn unit_dimension_contains_the_unit_fact() {
    let model = rows(
        r#"
local u = tq.Unit:with_namespace(out)
u.all = tq.Unit:is(tq.unit)
u.none = tq.Unit:is(nil)
return u
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    execute_rows(
        &model,
        semantic_rows(),
        json!([{"all": true, "none": false}]),
    );
}

/// Review 7, 4.3, 4.4 and 5.9: comparisons and order operations are type
/// checked in the model, and diagnostics name the types involved.
#[test]
fn comparisons_and_order_operations_are_model_type_errors() {
    let cases = [
        (
            "v.a = Deal.buyer:eq(Deal.amount)",
            "= received incompatible metric types t.Row and Number",
        ),
        (
            "v.a = Deal.note:eq(Deal.buyer)",
            "= received incompatible metric types String and t.Row",
        ),
        (
            "v.a = Deal.flag:lt(true)",
            "< requires an ordered scalar type, got Bool",
        ),
        (
            "v.a = Deal:case{{Deal.flag, tq.unit}, default=Deal.note}:lt('a')",
            "< requires an ordered scalar type, got String | Unit",
        ),
        (
            "v.a = Deal.buyer:lt(Deal.buyer)",
            "< requires an ordered scalar type, got t.Row",
        ),
        (
            "v.a = Deal:case{{Deal.flag, Deal.day}, default=Deal.amount}:gte(1)",
            ">= requires an ordered scalar type, got Day | Number",
        ),
        (
            "v.a = Deal.flag:min()",
            "min requires an ordered scalar type, got Bool",
        ),
        (
            "v.a = Deal.buyer:max()",
            "max requires an ordered scalar type, got t.Row",
        ),
        (
            "v.a = tq.tuple(Deal.amount, Deal.note):max()",
            "max requires an ordered scalar type, got (Number × String)",
        ),
        (
            "v.a = Deal.amount:lag{order_by=Deal.flag}",
            "order_by requires an ordered scalar type, got Bool",
        ),
        (
            "v.a = Deal.amount:row_number{order_by={Deal.amount, Deal.buyer}}",
            "order_by requires an ordered scalar type, got t.Row",
        ),

        (
            "v.a = Deal.amount:sum{by = Row.name}",
            "aggregation key must be derived from the metric source; derive the key from the aggregated dimension",
        ),
        (
            "v.a = Deal.flag:eq(5)",
            "literal type Number is incompatible with expected Bool",
        ),
        ("v.a = tq.value(tq.Bool, 3)", "invalid literal for Bool: 3"),
        (
            "v.a = tq.value(tq.Integer, 2^63)",
            "invalid literal for Integer: 9.223372036854776e18",
        ),
        (
            "v.a = Deal._value",
            "_value has been removed. Select id or an explicit metric in the report",
        ),
        (
            "v.a = Deal.buyer._value",
            "_value has been removed. Select id or an explicit metric in the report",
        ),
        (
            "v.a = Row:filter(Deal.flag):count()",
            "filter predicate on t.Deal is not applicable to receiver domain t.Row",
        ),
    ];
    let mut actual = Vec::new();
    for (body, _) in cases {
        let model = rows(&format!("{DEALS}{body}\nreturn v"));
        actual.push((body, errors(&model)));
    }
    assert_eq!(
        actual,
        cases.map(|(body, expected)| (body, vec![expected.to_owned()]))
    );
    let model = rows(&format!(
        "{DEALS}{}\nreturn v",
        r#"
v.a = Deal.day:lt(tq.value(tq.Time, '2024-01-01T00:00:00Z'))
v.b = Deal.note:max()
v.c = Deal.day:min()
v.d = Deal.amount:lag{order_by=Deal.day}
v.e = Deal.buyer:eq(Deal.buyer)
v.f = Deal:case{{Deal.flag, Deal.day}, default=tq.value(tq.Time, '2024-01-01T10:00:00Z')}:gt(Deal.day)
"#
    ));
    assert_errors(&model.rebuild(), &[]);
}

/// An aggregate without a key is defined on Unit. Beside operands on facts
/// it is its value at `tq.unit`, not an operand on another domain.
#[test]
fn a_total_beside_operands_on_facts_is_its_value_at_unit() {
    let model = rows(&format!(
        "{DEALS}{}\nreturn v",
        r#"
v.share = Deal.amount / Deal.amount:sum()
v.floor = Deal.amount:coalesce(Deal.amount:min())
v.total = Deal.amount:sum()
"#
    ));
    assert_errors(&model.rebuild(), &[]);
    let types = types(&model);
    assert_eq!(
        [&types["share"], &types["floor"], &types["total"]],
        ["Null | Number", "Number", "Null | Number"]
    );
}

#[test]
fn guarded_set_application_does_not_constrain_the_total_body() {
    let model = rows(
        r#"
ns.Active = Row:filter(Row.flag)
ns.Active:with_namespace(ns).active_id = Row.id.key[1]
local v = Row:with_namespace(out)
v.identifier = Row.id.key[1]
v.inactive = Row:case{{Row.active_id:is(), Row.id.key[1]}, default = 0}
v.active = Row:case{{Row.id.key[1]:eq(2), Row.active_id}, default = Row.id.key[1]}:coalesce(0)
return v
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    execute(
        &model,
        json!([
            {"identifier": 1, "inactive": 0, "active": 1},
            {"identifier": 2, "inactive": 2, "active": 0}
        ]),
    );
}

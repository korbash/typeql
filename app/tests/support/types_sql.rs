//! Typing, aggregate and SQL contracts of filters, display and diagnostics.
use super::*;
use crate::diagnostic_messages::assert_cli_model_error;

const ROWS: &str = r#"
local tq = require('typeql')
local ns = tq.namespace('t')
ns.Row = tq.dimension()
local Row = ns.Row:with_namespace(ns)
Row:declare('id', tq.Integer, {inverse=true})
Row:declare('amount', tq.Integer)
Row:declare('name', tq.String)
Row:declare('flag', tq.Bool)
Row:declare('day', tq.Day)
Row:declare('stamp', tq.Time)
local raw = tq.namespace('raw')
raw.Row = tq.dimension()
local rows = raw.Row:with_namespace(raw)
rows:declare('id', tq.Integer)
rows:declare('amount', tq.Integer)
rows:declare('name', tq.String)
rows:declare('flag', tq.Bool)
rows:declare('day', tq.Day)
rows:declare('stamp', tq.Time)
local stored = rows:materialized_as{database='fixture', table='rows'}
local decoded = tq.file_namespace('decoded')
Row:from(stored, function(read)
  local r=read:with_namespace(stored.columns); local out=read:with_namespace(decoded)
  out.id=r.id; out.amount=r.amount; out.name=r.name; out.flag=r.flag; out.day=r.day; out.stamp=r.stamp
  return out
end, {identity='id'})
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
    let query = model.command(&["sql"]);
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
    assert_cli_model_error(model.command(&["check"]), model.command(&["sql"]), expected);
}

#[test]
fn filter_predicate_must_be_applicable_to_the_receiver() {
    for (body, expected) in [
        (
            "return Row:filter(Row.amount:sum():is(2)):with_namespace(ns)",
            "filter predicate on Unit is not applicable to receiver domain Row",
        ),
        (
            "local q = Row:filter(Row.amount:sum():is(2))\nq.n = Row.amount\nreturn q",
            "filter predicate on Unit is not applicable to receiver domain Row",
        ),
        (
            "local total = Row.amount:sum{by=Row.name}\nreturn Row:filter(total:is(2)):with_namespace(ns)",
            "filter predicate on String is not applicable to receiver domain Row",
        ),
    ] {
        rejected(&rows(body), &[expected]);
    }
}

#[test]
fn unit_filter_reads_the_unkeyed_aggregate_on_its_single_fact() {
    let model = rows("return tq.Unit:filter(Row.amount:sum():is(2))");
    assert_errors(&model.rebuild(), &[]);
    execute(&model, json!([{"__row":1}]));
    let model = rows("return tq.Unit:filter(Row.amount:sum():is(3))");
    assert_errors(&model.rebuild(), &[]);
    execute(&model, json!([]));
}

#[test]
fn unions_absorb_subsumed_alternatives_and_mixed_columns_follow_the_type() {
    let model = rows(
        r#"
local v = Row:with_namespace(out)
v.id = Row.id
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
            ("id", "Integer"),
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
            {"id":1,"chosen":typed("TIMESTAMP_TZ","2024-01-01T00:00:00Z").to_string(),"mixed":"2024-01-01T00:00:00.000000000+00:00","dated":"2024-01-01"},
            {"id":2,"chosen":typed("TIMESTAMP_TZ","2024-02-02T03:04:05Z").to_string(),"mixed":"2024-02-02T03:04:05.000000000+00:00","dated":"b"}
        ]),
    );
}

#[test]
fn display_formula_may_return_unit_and_shows_all() {
    let model = rows(
        r#"
ns.Row._value = Row:case{{Row.flag, Row.day}, default=tq.unit}
local v = Row:with_namespace(out)
v.id = Row.id
v.fact = Row.id:inverse(Row.id)
return v
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    execute(
        &model,
        json!([{"id":1,"fact":"2024-01-01"},{"id":2,"fact":"all"}]),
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
    let query = model.command(&["sql"]);
    assert!(String::from_utf8(query.stdout)
        .unwrap()
        .contains(r#"'DD.MM.YYYY') AS "a""#));
}

#[test]
fn window_keys_reject_named_tables() {
    for (body, expected) in [
        (
            "Row.amount:lag{partition_by={byer=Row.name}, order_by=Row.id}",
            "partition_by expects a metric or a list of metrics, not named keys",
        ),
        (
            "Row.amount:row_number{order_by={first=Row.day, second=Row.id}}",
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
ns.Bot = tq.dimension()
return ns.Row & ns.Bot
"#,
    );
    assert_errors(&model.rebuild(), &[]);
    let shown = display(&model, "demo/model.lua");
    assert_eq!(shown["dimension"]["type"]["name"], "Empty");
    // A field on the empty dimension is reported instead of vanishing.
    let model =
        rows("ns.Bot = tq.dimension()\nlocal both = ns.Row & ns.Bot\nboth.k = 1\nreturn both");
    assert_eq!(
        errors(&model),
        ["metric domain is provably empty; no fact can read this metric"]
    );
}

const DEALS: &str = r#"
ns.Deal = tq.dimension()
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
            "aggregation key must be derived from the metric source; for an aggregate over F use F.buyer",
        ),
        // A published aggregated domain is named by its object name.
        (
            "ns.Gift = tq.dimension()\nns.Gift:with_namespace(ns):declare('buyer', ns.Row)\nv.a = Deal.amount:sum{by = ns.Gift:with_namespace(ns).buyer}",
            "aggregation key must be derived from the metric source; for an aggregate over Deal use Deal.buyer",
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
ns.Row._value = Row.id
local key = Row:case{{Row.flag, Row.amount}}
local v = Row:with_namespace(out)
v.id = Row.id
v.missing = Row:case{{key:is(nil), Row.id:inverse(key)}}
v.found = Row:case{{key:is(tq.Integer), Row.id:inverse(key)}}
v.plain = Row.id:inverse(key)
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
            {"id":1,"missing":null,"found":1,"plain":1},
            {"id":2,"missing":null,"found":null,"plain":null}
        ]),
    );
}

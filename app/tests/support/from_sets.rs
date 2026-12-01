//! `from` of a set (reverse-sources.md «Восстановление», «Несколько таблиц
//! одного множества»): a reference is recovered through the `from` of the
//! referenced set, `from` lists only tables of its own set or its parts,
//! a set has one `from`, and several tables of one set join by identity.
use super::*;

#[test]
fn native_timestamp_read_preserves_the_utc_instant_and_nanoseconds() {
    let source =
        include_str!("../../../spec/snowflake_conformance/models/07b_native_timestamp.lua");
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert_eq!(shape.occurrences("date_part:epoch_nanosecond"), 0, "{sql}");
    for operator in [">=", "<"] {
        let key = format!(r#"read_predicate:"fixture"."native_clock":MOMENT:{operator}"#);
        assert!(shape.occurrences(&key) > 0, "{sql}");
    }
    let instant = "2024-03-31T23:30:15.123456789Z";
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [{
                    "database": "fixture", "name": "native_clock",
                    "fields": [{"name": "ID", "kind": "integer"},
                        {"name": "MOMENT", "kind": "datetime"}, {"name": "LTZ", "kind": "datetime"},
                        {"name": "TZ", "kind": "datetime"}, {"name": "DAY", "kind": "date"},
                        {"name": "TEXT", "kind": "string"}],
                    "rows": [
                        {"ID": 1, "MOMENT": instant, "LTZ": instant, "TZ": instant,
                            "DAY": "2024-03-31", "TEXT": "2024-04-01T01:30:15.123456789+02:00"},
                        {"ID": 2, "MOMENT": "2024-04-01T00:00:00Z", "LTZ": instant,
                            "TZ": instant, "DAY": "2024-03-31", "TEXT": instant}
                    ]
                }],
                "queries": [{"name": "native timestamp", "sql": sql, "parameters": query["parameters"],
                    "expected": [[true, "2024-03-31", "2024-03-31", instant, instant, instant, instant]]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn historical_lookup_in_a_routed_value_reads_only_the_selected_part() {
    let source =
        include_str!("../../../spec/snowflake_conformance/models/45_routed_historical_rate.lua");
    let physical = source
        .replace("local catalog = true", "local catalog = false")
        .replace(
            "schema.Event:filter(event.at:gte(cutoff))",
            "schema.Event:filter(event.id.route:eq(\"d\"):and_(event.at:gte(cutoff)))",
        );
    let model = Model::new(&[("demo/model.lua", &physical)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    let read_tables = shape
        .table_reads()
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        read_tables,
        std::collections::BTreeSet::from([
            r#""fixture"."DETAIL_D""#,
            r#""fixture"."EVENT_D""#,
            r#""fixture"."RATE""#
        ]),
        "{sql}"
    );
    assert_eq!(shape.occurrences("join:left"), 4, "{sql}");
    assert!(
        shape.occurrences(r#"read_predicate:"fixture"."EVENT_D":AT:>=:TO_TIMESTAMP_TZ"#) > 0,
        "{sql}"
    );
    assert!(sql.len() < 7_000, "{} SQL bytes", sql.len());

    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [], "queries": [{"name": "routed historical rate",
                    "sql": query["sql"], "parameters": query["parameters"],
                    "expected": [["d", 15], ["i", 9], ["j", 3]]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn inverse_reads_the_selected_part_for_a_computed_property() {
    let source =
        include_str!("../../../spec/snowflake_conformance/models/45_routed_historical_rate.lua");
    let (model, _) = source
        .split_once("local output = tq.file_namespace")
        .expect("fixture output");
    let model = format!(
        "{model}\n{}",
        r#"
event.usd = usd
schema.Ref = tq.dimension()
local ref = schema.Ref:with_namespace(schema)
ref:declare("id", tq.Integer, {inverse = true})
ref:declare("native", tq.Integer | nil)
local refs = table_for(schema.Ref, "REF", {
  {ID = 1, NATIVE = 2}, {ID = 2, NATIVE = 99}, {ID = 3}, {ID = 4, NATIVE = 1},
})
refs.ID, refs.NATIVE = ref.id, ref.native
tables.REF = refs
ref:from{tables.REF}
local key = tq.tuple{route = ref.id:literal("d", tq.String), native = ref.native}
local view = schema.Ref:with_namespace(tq.file_namespace("output"))
view.input = ref.id
view.value = event.id:inverse(key):with_namespace(schema).usd
return view
"#
    );
    let physical = model.replace("local catalog = true", "local catalog = false");
    let physical = Model::new(&[("demo/model.lua", &physical)]);
    assert_errors(&physical.rebuild(), &[]);
    let query = aggregate_sql(&physical, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    let tables = shape
        .table_reads()
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        tables,
        std::collections::BTreeSet::from([
            r#""fixture"."DETAIL_D""#,
            r#""fixture"."EVENT_D""#,
            r#""fixture"."RATE""#,
            r#""fixture"."REF""#,
        ]),
        "{sql}"
    );

    let catalog = Model::new(&[("demo/model.lua", &model)]);
    assert_errors(&catalog.rebuild(), &[]);
    let query = aggregate_sql(&catalog, "demo/model.lua");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [], "queries": [{"name": "routed inverse",
                    "sql": query["sql"], "parameters": query["parameters"],
                    "expected": [[1, 15], [2, null], [3, null], [4, null]]}]
            }),
            false
        ),
        1
    );
}

const FILTERED_CHAIN: &str = r#"
local tq = require('typeql')
local data = tq.namespace('data')
tq.use(data)
tq.set_default_namespace(data)
data.Event = tq.dimension()
local Event = data.Event
Event:declare('id', tq.Integer, {inverse = true})
Event:declare('amount', tq.Integer)
local table = Event:materialized_as{database = 'fixture', table = 'events'}
table.ID = table.id
table.AMOUNT = table.amount
data.Events = table
Event:from{data.Events}
local metric = Event.amount
for level = 1, 10 do
  local name = 'phase_' .. level
  Event[name] = Event:case{{metric:gt(level), metric + 1}, default = metric * 2}
  metric = Event[name]
end
local report = tq.namespace('report')
report.Rows = Event:filter(Event.amount:gt(0))
local out = report.Rows:with_namespace(report)
out.value = metric
return out
"#;

#[test]
fn filtered_metric_chain_reuses_shared_arithmetic_before_projection() {
    let source = FILTERED_CHAIN;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    assert!(sql.len() < 12_000, "generated {} SQL bytes", sql.len());
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [{
                    "database": "fixture", "name": "events",
                    "fields": [{"name": "ID", "kind": "integer"},
                        {"name": "AMOUNT", "kind": "integer"}],
                    "rows": [{"ID": 1, "AMOUNT": 1}, {"ID": 2, "AMOUNT": -1}]
                }],
                "queries": [{"name": "filtered metric chain", "sql": sql,
                    "parameters": query["parameters"], "expected": [[12]]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn nested_reference_reuses_the_same_metric_graph() {
    let source = FILTERED_CHAIN
        .replace(
            "Event:declare('amount', tq.Integer)",
            "Event:declare('amount', tq.Integer)\nEvent:declare('previous', Event | nil)",
        )
        .replace(
            "table.AMOUNT = table.amount",
            "table.AMOUNT = table.amount\ntable.PREVIOUS_ID = table.previous.id",
        )
        .replace(
            "return out",
            "out.previous_value = Event.previous.phase_10\nreturn out",
        );
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    assert!(sql.len() < 15_000, "generated {} SQL bytes", sql.len());
    assert_eq!(
        sql_execution::profile(sql).occurrences("join:left"),
        1,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [{
                    "database": "fixture", "name": "events",
                    "fields": [{"name": "ID", "kind": "integer"}, {"name": "AMOUNT", "kind": "integer"},
                        {"name": "PREVIOUS_ID", "kind": "integer"}],
                    "rows": [
                        {"ID": 1, "AMOUNT": 1, "PREVIOUS_ID": 2},
                        {"ID": 2, "AMOUNT": -1, "PREVIOUS_ID": null},
                        {"ID": 3, "AMOUNT": 2, "PREVIOUS_ID": 9}
                    ]
                }],
                "queries": [{"name": "optional reference metric", "sql": sql,
                    "parameters": query["parameters"], "expected": [[-1024, 12], [null, 12]]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn typed_union_parameters_compare_payloads_of_the_same_kind() {
    let source = include_str!("../../../spec/snowflake_conformance/models/43_union_parameters.lua");
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    use sqlparser::{
        ast::{visit_expressions, BinaryOperator, Expr, Value as SqlValue},
        dialect::SnowflakeDialect,
        parser::Parser,
    };
    use std::ops::ControlFlow;
    fn column(expression: &Expr) -> Option<(&str, &str)> {
        match expression {
            Expr::CompoundIdentifier(parts) => {
                let [qualifier, name] = parts.as_slice() else {
                    return None;
                };
                Some((&qualifier.value, &name.value))
            }
            Expr::Cast { expr, .. } | Expr::Nested(expr) => column(expr),
            _ => None,
        }
    }
    fn equality(expression: &Expr) -> Option<(&Expr, &Expr)> {
        match expression {
            Expr::Nested(inner) => equality(inner),
            Expr::BinaryOp {
                left,
                op: BinaryOperator::Eq,
                right,
            } => Some((left, right)),
            _ => None,
        }
    }
    let statements = Parser::parse_sql(&SnowflakeDialect {}, sql).unwrap();
    for (parameter, code) in [(":native_key", "2"), (":numeric_key", "1")] {
        let mut guarded = 0;
        let _: ControlFlow<()> = visit_expressions(&statements, |conjunction| {
            let Expr::BinaryOp {
                left,
                op: BinaryOperator::And,
                right,
            } = conjunction
            else {
                return ControlFlow::Continue(());
            };
            if let (Some((kind_column, kind)), Some((payload_column, bind))) =
                (equality(left), equality(right))
            {
                if let (Some((kind_source, kind_name)), Some((payload_source, payload_name))) =
                    (column(kind_column), column(payload_column))
                {
                    if kind_source == payload_source
                        && kind_name != payload_name
                        && matches!(kind, Expr::Value(value)
                            if matches!(&value.value, SqlValue::Number(value,..) if value == code))
                        && matches!(bind, Expr::Value(value)
                            if matches!(&value.value, SqlValue::Placeholder(value) if value == parameter))
                    {
                        guarded += 1;
                    }
                }
            }
            ControlFlow::Continue(())
        });
        assert_eq!(guarded, 1, "{sql}");
        assert_eq!(
            shape.occurrences(&format!("filter_literal:{parameter}:VARIANT")),
            0,
            "{sql}"
        );
        assert_eq!(
            shape.occurrences(&format!("shared_filter_parameter:{parameter}")),
            0,
            "{sql}"
        );
    }
    assert_eq!(shape.occurrences("cast:DOUBLE"), 0, "{sql}");
    assert_eq!(shape.occurrences("function:TYPEOF"), 0, "{sql}");
    for (text, number, expected) in [
        ("alpha", json!(7), json!([["text alpha"], ["number seven"]])),
        (
            "alpha",
            json!("9007199254740993"),
            json!([["text alpha"], ["number large"]]),
        ),
        ("7", json!(0), json!([])),
    ] {
        assert_eq!(
            sql_execution::check(
                &json!({
                    "tables": [], "bindings": {"native_key": text, "numeric_key": number},
                    "queries": [{"name": "typed union parameters", "sql": sql,
                        "parameters": query["parameters"], "expected": expected}]
                }),
                false
            ),
            1
        );
    }
}

#[test]
fn incompatible_parameter_kind_does_not_coerce_a_typed_part() {
    let source = include_str!(
        "../../../spec/snowflake_conformance/models/43c_union_parameters_typed_parts.lua"
    );
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert_eq!(shape.occurrences("rhs:= :only_text"), 1, "{sql}");
    assert!(shape.occurrences("function:TYPEOF") == 0, "{sql}");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [], "bindings": {"only_text": "7"},
                "queries": [{"name": "incompatible parameter in a typed part", "sql": sql,
                    "parameters": query["parameters"], "expected": []}]
            }),
            false
        ),
        1
    );
}

fn compile(model: &Model) -> String {
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    query["sql"].as_str().expect("SQL document").to_owned()
}

/// Deals and users in one file; `FROM` is replaced by the `from` calls.
const DEALS: &str = r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.User=tq.dimension()
s.Deal=tq.dimension()
local User,Deal=s.User,s.Deal
local user=User:with_namespace(s)
user:declare('id',tq.Integer,{inverse=true})
user:declare('uid',tq.String,{inverse=true})
user:declare('country',tq.String|nil)
local deal=Deal:with_namespace(s)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('amount',tq.Number)
deal:declare('buyer',User|nil)
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id
u.UID=u.uid
u.COUNTRY=u.country
dwh.USERS=u
local t=Deal:materialized_as{database='dwh',table='DEALS'}
t.DEAL_ID=t.id
t.AMOUNT=t.amount
t.BUYER_ID=t.buyer.id
dwh.DEALS=t
FROM
local shown=tq.file_namespace('shown')
local view=Deal:with_namespace(shown)
view.amount=Deal.amount
view.country=Deal.buyer.country
return Deal:with_namespace(shown)
"#;

fn deals(from: &str) -> Model {
    Model::new(&[("demo/model.lua", &DEALS.replace("FROM", from))])
}

#[test]
fn a_reference_is_recovered_through_the_from_of_its_set() {
    let model = deals("User:from{dwh.USERS}\nDeal:from{dwh.DEALS}");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"UID","kind":"string"},{"name":"COUNTRY","kind":"string"}],
         "rows":[{"USER_ID":7,"UID":"u7","COUNTRY":"ru"}]},
        {"database":"dwh","name":"DEALS","fields":[{"name":"DEAL_ID","kind":"number"},
         {"name":"AMOUNT","kind":"number"},{"name":"BUYER_ID","kind":"number"}],
         "rows":[{"DEAL_ID":1,"AMOUNT":10,"BUYER_ID":7},{"DEAL_ID":2,"AMOUNT":5,"BUYER_ID":99}]}],
        "queries":[{"name":"deals","sql":compile(&model),"parameters":[],"expected":[
            {"amount":10,"country":"ru"},{"amount":5,"country":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn a_reference_to_a_set_without_from_is_an_error() {
    let model = deals("Deal:from{dwh.DEALS}");
    assert_errors(&model.rebuild(), &["Deal.buyer: у User нет from"]);
}

#[test]
fn the_from_of_the_referenced_set_must_recover_the_stored_key() {
    let model =
        deals("User:with_namespace(s:only{'uid','country'}):from{dwh.USERS}\nDeal:from{dwh.DEALS}");
    assert_errors(
        &model.rebuild(),
        &["Deal.buyer: from у User не восстанавливает User.id"],
    );
}

#[test]
fn a_table_of_another_set_in_from_is_an_error() {
    let model = deals("User:from{dwh.USERS}\nDeal:from{dwh.DEALS, dwh.USERS}");
    assert_errors(
        &model.rebuild(),
        &["Deal: from перечисляет только таблицы Deal и его частей; dwh.USERS хранит User"],
    );
}

#[test]
fn a_set_has_one_from() {
    let model = deals(
        "User:from{dwh.USERS}\nDeal:from{dwh.DEALS}\nDeal:with_namespace(s:only{'id','amount'}):from{dwh.DEALS}",
    );
    assert_errors(
        &model.rebuild(),
        &[
            "Deal: у множества несколько from; перечислите все его таблицы в одном from",
            "Deal: у множества несколько from; перечислите все его таблицы в одном from",
        ],
    );
    // The same `from` twice in one file.
    let model = deals("User:from{dwh.USERS}\nDeal:from{dwh.DEALS}\nDeal:from{dwh.DEALS}");
    assert_errors(
        &model.rebuild(),
        &["Deal: у множества несколько from; перечислите все его таблицы в одном from"],
    );
}

/// `Deal.buyer` and `User.last_deal` refer to each other; both keys are
/// stored directly, so the `from` of each set needs only the other's key.
#[test]
fn mutual_references_with_directly_stored_keys_build() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.User=tq.dimension()
s.Deal=tq.dimension()
local User,Deal=s.User,s.Deal
User:with_namespace(s):declare('id',tq.Integer,{inverse=true})
User:with_namespace(s):declare('last_deal',Deal|nil)
Deal:with_namespace(s):declare('id',tq.Integer,{inverse=true})
Deal:with_namespace(s):declare('buyer',User|nil)
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id
u.LAST_DEAL_ID=u.last_deal.id
dwh.USERS=u
local t=Deal:materialized_as{database='dwh',table='DEALS'}
t.DEAL_ID=t.id
t.BUYER_ID=t.buyer.id
dwh.DEALS=t
User:from{dwh.USERS}
Deal:from{dwh.DEALS}
local shown=tq.file_namespace('shown')
local view=User:with_namespace(shown)
view.id=User.id
view.last_buyer=User.last_deal.buyer.id
return User:with_namespace(shown)
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"LAST_DEAL_ID","kind":"number"}],
         "rows":[{"USER_ID":1,"LAST_DEAL_ID":10},{"USER_ID":2,"LAST_DEAL_ID":null}]},
        {"database":"dwh","name":"DEALS","fields":[{"name":"DEAL_ID","kind":"number"},
         {"name":"BUYER_ID","kind":"number"}],
         "rows":[{"DEAL_ID":10,"BUYER_ID":2}]}],
        "queries":[{"name":"users","sql":compile(&model),"parameters":[],"expected":[
            {"id":1,"last_buyer":2},{"id":2,"last_buyer":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// The key of `A` is its reference to `B` and the key of `B` is its
/// reference to `A`: each `from` needs the other's key through itself. The
/// check terminates and lists the links.
#[test]
fn a_cycle_of_keys_through_references_is_an_error_listing_its_links() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.A=tq.dimension()
s.B=tq.dimension()
local A,B=s.A,s.B
A:with_namespace(s):declare('b',B,{inverse=true})
B:with_namespace(s):declare('a',A,{inverse=true})
local dwh=tq.namespace('dwh')
local ta=A:materialized_as{database='dwh',table='TA'}
ta.BA=ta.b.a
dwh.TA=ta
local tb=B:materialized_as{database='dwh',table='TB'}
tb.AB=tb.a.b
dwh.TB=tb
A:from{dwh.TA}
B:from{dwh.TB}
return true
"#,
    )]);
    assert_errors(
        &model.rebuild(),
        &[
            "A.b: цикл по ключам: B.a → A.b → B.a",
            "B.a: цикл по ключам: A.b → B.a → A.b",
        ],
    );
}

/// Purchases are assembled from two parts; a refund refers to a purchase
/// through the `from` of `Purchase`.
#[test]
fn a_reference_to_a_set_assembled_from_parts_uses_its_from() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.Purchase=tq.dimension()
s.Refund=tq.dimension()
local Purchase,Refund=s.Purchase,s.Refund
local purchase=Purchase:with_namespace(s)
purchase:declare('id',tq.String,{inverse=true})
purchase:declare('method',tq.value(tq.String,'card')|tq.value(tq.String,'cash'))
Refund:with_namespace(s):declare('id',tq.String,{inverse=true})
Refund:with_namespace(s):declare('purchase',Purchase|nil)
local dwh=tq.namespace('dwh')
local c=Purchase:filter(Purchase.method:eq('card')):materialized_as{database='dwh',table='CARD'}
c.ID=c.id
dwh.CARD=c
local h=Purchase:filter(Purchase.method:eq('cash')):materialized_as{database='dwh',table='CASH'}
h.ID=h.id
dwh.CASH=h
local r=Refund:materialized_as{database='dwh',table='REFUNDS'}
r.ID=r.id
r.PURCHASE_ID=r.purchase.id
dwh.REFUNDS=r
Purchase:from{dwh.CARD, dwh.CASH}
Refund:from{dwh.REFUNDS}
local shown=tq.file_namespace('shown')
local view=Refund:with_namespace(shown)
view.id=Refund.id
view.method=Refund.purchase.method
return Refund:with_namespace(shown)
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[
        {"database":"dwh","name":"CARD","fields":[{"name":"ID","kind":"string"}],"rows":[{"ID":"p1"}]},
        {"database":"dwh","name":"CASH","fields":[{"name":"ID","kind":"string"}],"rows":[{"ID":"p2"}]},
        {"database":"dwh","name":"REFUNDS","fields":[{"name":"ID","kind":"string"},
         {"name":"PURCHASE_ID","kind":"string"}],
         "rows":[{"ID":"r1","PURCHASE_ID":"p2"},{"ID":"r2","PURCHASE_ID":"p1"},
                 {"ID":"r3","PURCHASE_ID":"p9"}]}],
        "queries":[{"name":"refunds","sql":compile(&model),"parameters":[],"expected":[
            {"id":"r1","method":"cash"},{"id":"r2","method":"card"},{"id":"r3","method":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Users stored in USERS, PROFILES (both of every user) and EMAILS (only
/// users with an email). `TABLES` adds columns, `FROM` is the list.
const USERS: &str = r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.User=tq.dimension()
local User=s.User
local user=User:with_namespace(s)
user:declare('id',tq.Integer,{inverse=true})
user:declare('country',tq.String|nil)
user:declare('birthday',tq.String|nil)
user:declare('email',tq.String|nil)
user:declare('verified',tq.Bool|nil)
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id
u.COUNTRY=u.country
dwh.USERS=u
local p=User:materialized_as{database='dwh',table='PROFILES'}
p.USER_ID=p.id
p.BIRTHDAY=p.birthday
@PROFILES@
dwh.PROFILES=p
local e=User:filter(User.email:is_not(nil)):materialized_as{database='dwh',table='EMAILS'}
e.USER_ID=e.id
e.EMAIL=e.email
@EMAILS@
dwh.EMAILS=e
local x=User:materialized_as{database='dwh',table='EXTRA'}
x.USER_ID=x.id
x.VERIFIED=x.verified
dwh.EXTRA=x
@FROM@
return User:with_namespace(s)
"#;

fn users(profiles: &str, emails: &str, from: &str) -> Model {
    Model::new(&[(
        "demo/model.lua",
        &USERS
            .replace("@PROFILES@", profiles)
            .replace("@EMAILS@", emails)
            .replace("@FROM@", from),
    )])
}

fn users_fixture(sql: &str, expected: Value) -> Value {
    json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"COUNTRY","kind":"string"}],
         "rows":[{"USER_ID":1,"COUNTRY":"ru"},{"USER_ID":2,"COUNTRY":"us"}]},
        {"database":"dwh","name":"PROFILES","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"BIRTHDAY","kind":"string"}],
         "rows":[{"USER_ID":2,"BIRTHDAY":"0229"},{"USER_ID":1,"BIRTHDAY":"0101"}]},
        {"database":"dwh","name":"EMAILS","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"EMAIL","kind":"string"}],
         "rows":[{"USER_ID":2,"EMAIL":"b@x"},{"USER_ID":3,"EMAIL":null}]},
        {"database":"dwh","name":"EXTRA","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"VERIFIED","kind":"boolean"}],
         "rows":[{"USER_ID":1,"VERIFIED":true},{"USER_ID":2,"VERIFIED":false}]}],
        "queries":[{"name":"users","sql":sql,"parameters":[],"expected":expected}]})
}

/// Tables of the whole set join by identity; a table of a filtered part
/// joins on the left and its property is null outside the part.
#[test]
fn several_tables_of_one_set_join_by_identity() {
    let model = users(
        "",
        "",
        "User:from{dwh.USERS, dwh.PROFILES, dwh.EMAILS, dwh.EXTRA}",
    );
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = users_fixture(
        &compile(&model),
        json!([
            {"id":1,"country":"ru","birthday":"0101","email":null,"verified":true},
            {"id":2,"country":"us","birthday":"0229","email":"b@x","verified":false}]),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn a_property_stored_in_two_tables_of_a_set_is_an_error() {
    let model = users(
        "p.COUNTRY=p.country",
        "",
        "User:with_namespace(s:only{'id','country','birthday'}):from{dwh.USERS, dwh.PROFILES}",
    );
    assert_errors(
        &model.rebuild(),
        &[
            "User.country: свойство хранится в нескольких таблицах (dwh.PROFILES, dwh.USERS); оставьте его в одной",
        ],
    );
}

#[test]
fn a_property_of_a_part_must_follow_from_its_filter_outside_the_part() {
    let model = users(
        "",
        "e.VERIFIED=e.verified",
        "User:with_namespace(s:only{'id','email','verified'}):from{dwh.USERS, dwh.EMAILS}",
    );
    assert_errors(
        &model.rebuild(),
        &[
            "User.verified: таблица dwh.EMAILS хранит только факты User, где email:is_not(nil); для остальных фактов значение не следует из фильтра",
        ],
    );
}

/// Review 8, step 1.1: a chain of filters of the stored set, and a chain of
/// `rows:filter` in `t:with_inverse`, are the conjunction of all filters.
#[test]
fn a_chain_of_filters_is_one_conjunctive_row_condition() {
    const P: &str = r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local function L(v) return tq.value(tq.String,v) end
s.P=tq.dimension()
local P=s.P
P:declare('id',tq.Integer,{inverse=true})
P:declare('m',L('a')|L('b'))
P:declare('amount',tq.Number)
local dwh=tq.namespace('dwh')
TABLE
return SHOWN
"#;
    let rows = json!([{"ID":1,"AMOUNT":5,"M":"a"},{"ID":2,"AMOUNT":-1,"M":"a"},
        {"ID":3,"AMOUNT":7,"M":"b"}]);
    let fixture = |sql: &str| {
        json!({"tables":[{"database":"db","name":"A","fields":[{"name":"ID","kind":"number"},
            {"name":"AMOUNT","kind":"number"},{"name":"M","kind":"string"}],"rows":rows}],
            "queries":[{"name":"chain","sql":sql,"parameters":[],
                "expected":[{"id":1,"m":"a","amount":5}]}]})
    };
    let stored_set = Model::new(&[(
        "demo/model.lua",
        &P.replace(
            "TABLE",
            "s.Pos=P:filter(P.m:eq('a')):filter(P.amount:gt(0))\nlocal a=s.Pos:materialized_as{database='db',table='A'}\na.ID=a.id a.AMOUNT=a.amount a.M=a.m dwh.A=a\ns.Pos:from{dwh.A}",
        )
        .replace("SHOWN", "s.Pos"),
    )]);
    let report = stored_set.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        sql_execution::check(&fixture(&compile(&stored_set)), false),
        1
    );
    let inverse = Model::new(&[(
        "demo/model.lua",
        &P.replace(
            "TABLE",
            "local a=P:materialized_as{database='db',table='A'}\na.ID=a.id a.AMOUNT=a.amount a.M=a.m\na:with_inverse(function(rows) return rows:filter(rows.M:eq('a')):filter(rows.AMOUNT:gt(0)) end)\ndwh.A=a\nP:from{dwh.A}",
        )
        .replace("SHOWN", "P"),
    )]);
    let report = inverse.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(sql_execution::check(&fixture(&compile(&inverse)), false), 1);
}

/// Review 8, step 3.5: `t:with_inverse` records its conditions on the table;
/// it builds no logical `D:filter` cell. Its errors name the cause.
#[test]
fn a_table_inverse_creates_no_logical_cell_and_names_its_misuse() {
    let model = |inverse: &str| {
        Model::new(&[(
            "demo/model.lua",
            &format!(
                r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.P=tq.dimension()
local P=s.P
P:with_namespace(s):declare('id',tq.Integer,{{inverse=true}})
P:with_namespace(s):declare('m',tq.Integer|nil)
local dwh=tq.namespace('dwh')
local w=P:materialized_as{{database='db',table='W'}}
w.ID=w.id
w.M=w.m
{inverse}
dwh.W=w
P:from{{dwh.W}}
return true
"#
            ),
        )])
    };
    let plain = model("").rebuild();
    let filtered =
        model("w:with_inverse(function(rows) return rows:filter(rows.M:is(1,2)) end)").rebuild();
    assert_eq!(filtered["errors"], json!([]), "{filtered}");
    // The condition `rows.M:is(1,2)`, its literals and the table cell are new;
    // no logical `P:filter(...)` cell is built.
    assert_eq!(
        plain["attempt"]["new_cells"].as_u64().unwrap() + 3,
        filtered["attempt"]["new_cells"].as_u64().unwrap(),
        "{plain} {filtered}"
    );
    for (inverse, cause) in [
        (
            "w:with_inverse(function(rows) return rows end)",
            "t:with_inverse вернула rows без условия: без посторонних строк обратная для таблицы не нужна, иначе верните rows:filter(...)",
        ),
        (
            "w:with_inverse(function(rows) return nil end)",
            "t:with_inverse должна вернуть rows:filter(...)",
        ),
        (
            "w:with_inverse(function(rows) return rows:filter(rows.M:is(1)) end)\nw:with_inverse(function(rows) return rows:filter(rows.M:is(2)) end)",
            "t:with_inverse задаётся для таблицы один раз; несколько условий записываются цепочкой rows:filter(a):filter(b)",
        ),
    ] {
        assert_errors(&model(inverse).rebuild(), &[cause]);
    }
}

/// Review 8, step 1.2: a part proves a literal partition only as a filter
/// of the target itself.
#[test]
fn a_part_of_a_subset_does_not_partition_the_target() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local ev=tq.namespace('ev')
tq.use(ev)
ev.Event=tq.dimension()
local E=ev.Event:with_namespace(ev)
E:declare('id',tq.Integer,{inverse=true})
E:declare('flag',tq.Bool)
E:declare('kind',tq.String)
local dwh=tq.namespace('dwh')
local Sub=ev.Event:filter(ev.Event.kind:eq('x'))
local a=Sub:filter(Sub.flag:eq(true)):materialized_as{database='dwh',table='A'}
a.ID=a.id
a.KIND=a.kind
dwh.A=a
local b=ev.Event:filter(ev.Event.flag:eq(false)):materialized_as{database='dwh',table='B'}
b.ID=b.id
b.KIND=b.kind
dwh.B=b
ev.Event:from{dwh.A, dwh.B}
return true
"#,
    )]);
    assert_errors(
        &model.rebuild(),
        &["Event: не доказано, что части dwh.A и dwh.B не пересекаются"],
    );
}

const BUYERS: &str = r#"
local tq=require('typeql')
local d=tq.namespace('d')
tq.use(d)
d.User=tq.dimension(); d.Bot=tq.dimension(); d.Admin=tq.dimension(); d.Deal=tq.dimension()
d.User:with_namespace(d):declare('uid',tq.Integer,{inverse=true})
d.Bot:with_namespace(d):declare('bid',tq.Integer,{inverse=true})
d.Admin:with_namespace(d):declare('aid',tq.Integer,{inverse=true})
local deal=d.Deal:with_namespace(d)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('buyer',BUYER)
local dwh=tq.namespace('dwh')
local u=d.User:materialized_as{database='dwh',table='USERS'}; u.ID=u.uid; dwh.USERS=u
local b=d.Bot:materialized_as{database='dwh',table='BOTS'}; b.ID=b.bid; dwh.BOTS=b
local a=d.Admin:materialized_as{database='dwh',table='ADMINS'}; a.ID=a.aid; dwh.ADMINS=a
d.User:from{dwh.USERS}
d.Bot:from{dwh.BOTS}
d.Admin:from{dwh.ADMINS}
local t=d.Deal:materialized_as{database='dwh',table='DEALS'}
local buyer=d.Deal.buyer
t.DEAL_ID=t.id
COLUMNS
dwh.DEALS=t
d.Deal:from{dwh.DEALS}
local shown=tq.file_namespace('shown')
local view=d.Deal:with_namespace(shown)
view.id=d.Deal.id
view.user=d.Deal.buyer:is(d.User)
view.bot=d.Deal.buyer:is(d.Bot)
return d.Deal:with_namespace(shown)
"#;

fn buyers(buyer: &str, columns: &str) -> Model {
    Model::new(&[(
        "demo/model.lua",
        &BUYERS.replace("BUYER", buyer).replace("COLUMNS", columns),
    )])
}

/// Review 8, steps 1.3, 1.4 and 2.6: rule 6 compares literals by value,
/// names a base its branches miss and counts `default` as a branch.
#[test]
fn rule_six_compares_literals_by_value_covers_every_base_and_counts_default() {
    let key = "t.BUYER_ID=d.Deal:case{{buyer:is(d.User),buyer.uid},{buyer:is(d.Bot),buyer.bid}}";
    assert_errors(
        &buyers(
            "d.User|d.Bot",
            &format!("{key}\nt.KIND=d.Deal:case{{{{buyer:is(d.User),1}},{{buyer:is(d.Bot),1.0}}}}"),
        )
        .rebuild(),
        &[
            "Deal.buyer: Bot | User имеют пересекающиеся ID; нужна колонка-различитель ветви или ключ, уникальный на объединении",
        ],
    );
    assert_errors(
        &buyers(
            "d.User|d.Bot|d.Admin",
            &format!(
                "{key}\nt.KIND=d.Deal:case{{{{buyer:is(d.User),'user'}},{{buyer:is(d.Bot),'bot'}}}}"
            ),
        )
        .rebuild(),
        &["Deal.buyer: ветви case не покрывают Admin; добавьте ветвь для каждой базы объединения"],
    );
    let model = buyers(
        "d.User|d.Bot",
        &format!("{key}\nt.KIND=d.Deal:case{{{{buyer:is(d.User),'user'}},default='bot'}}"),
    );
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":42}]},
        {"database":"dwh","name":"BOTS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":42}]},
        {"database":"dwh","name":"DEALS","fields":[{"name":"DEAL_ID","kind":"number"},
         {"name":"BUYER_ID","kind":"number"},{"name":"KIND","kind":"string"}],
         "rows":[{"DEAL_ID":1,"BUYER_ID":42,"KIND":"user"},{"DEAL_ID":2,"BUYER_ID":42,"KIND":"bot"}]}],
        "queries":[{"name":"default branch","sql":compile(&model),"parameters":[],"expected":[
            {"id":1,"user":true,"bot":false},{"id":2,"user":false,"bot":true}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Review 8, step 1.3: parts split by `1` and `1.0` overlap.
#[test]
fn rule_seven_compares_part_literals_by_value() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.P=tq.dimension()
local P=s.P
P:with_namespace(s):declare('id',tq.Integer,{inverse=true})
P:with_namespace(s):declare('n',tq.Number)
local dwh=tq.namespace('dwh')
local a=P:filter(P.n:eq(1)):materialized_as{database='db',table='A'}; a.ID=a.id; dwh.A=a
local b=P:filter(P.n:eq(1.0)):materialized_as{database='db',table='B'}; b.ID=b.id; dwh.B=b
P:from{dwh.A, dwh.B}
return true
"#,
    )]);
    assert_errors(
        &model.rebuild(),
        &["P: не доказано, что части dwh.A и dwh.B не пересекаются"],
    );
}

/// Review 8, step 2.5: rule 4 tries every column storing a composition of
/// the reference, whatever their order.
#[test]
fn rule_four_does_not_depend_on_the_column_order() {
    let model = deals("User:from{dwh.USERS}\nDeal:from{dwh.DEALS}");
    let swapped = Model::new(&[(
        "demo/model.lua",
        &DEALS
            .replace("FROM", "User:from{dwh.USERS}\nDeal:from{dwh.DEALS}")
            .replace(
                "t.BUYER_ID=t.buyer.id",
                "t.A_COUNTRY=t.buyer.country\nt.BUYER_ID=t.buyer.id",
            ),
    )]);
    for model in [model, swapped] {
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{report}");
    }
}

/// Review 8, step 2.4: the target of a single table is a filter by a
/// literal; the filtered metric is read from the filter.
#[test]
fn a_single_filtered_table_reads_its_literal_from_the_filter() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.W=tq.dimension()
local W=s.W
W:with_namespace(s):declare('id',tq.Integer,{inverse=true})
W:with_namespace(s):declare('k',tq.String)
s.Part=W:filter(W.k:eq('x'))
local dwh=tq.namespace('dwh')
local t=s.Part:materialized_as{database='db',table='W'}
t.ID=t.id
dwh.T=t
s.Part:from{dwh.T}
return s.Part
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[{"database":"db","name":"W","fields":[{"name":"ID","kind":"number"}],
        "rows":[{"ID":1}]}],
        "queries":[{"name":"part","sql":compile(&model),"parameters":[],"expected":[{"id":1,"k":"x"}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Review 8, step 1.8: `t.name` reads the metric of the stored set, never a
/// column of the table with that name.
#[test]
fn a_column_never_shadows_the_metric_read_through_the_table() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.Deal=tq.dimension()
local Deal=s.Deal
Deal:with_namespace(s):declare('id',tq.Integer,{inverse=true})
Deal:with_namespace(s):declare('amount',tq.Number)
Deal:with_namespace(s):declare('qty',tq.Integer)
local dwh=tq.namespace('dwh')
local t=Deal:materialized_as{database='dwh',table='DEALS'}
t.ID=t.id
t.amount=t.qty
t.AMT=t.amount
dwh.DEALS=t
Deal:from{dwh.DEALS}
return Deal
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[{"database":"dwh","name":"DEALS","fields":[{"name":"ID","kind":"number"},
        {"name":"amount","kind":"number"},{"name":"AMT","kind":"number"}],
        "rows":[{"ID":1,"amount":3,"AMT":9.5}]}],
        "queries":[{"name":"columns","sql":compile(&model),"parameters":[],
            "expected":[{"id":1,"amount":9.5,"qty":3}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Review 8, step 1.9: catalog literals are static; a repeated value of an
/// `inverse = true` metric is an error.
#[test]
fn a_catalog_repeating_an_inverse_value_is_an_error() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local kinds=tq.namespace('kinds')
tq.use(kinds)
kinds.Kind=tq.dimension()
local K=kinds.Kind:with_namespace(kinds)
K:declare('id',tq.String,{inverse=true})
K:declare('title',tq.String)
local dwh=tq.namespace('dwh')
local c=tq.catalog{schema=kinds.Kind,rows={{ID='w',TITLE='a'},{ID='w',TITLE='b'}}}
c.ID=c.id c.TITLE=c.title
dwh.KINDS=c
kinds.Kind:from{dwh.KINDS}
return true
"#,
    )]);
    assert_errors(
        &model.rebuild(),
        &[
            "значение \"w\" колонки ID повторяется в записях каталога, а Kind.id объявлена inverse = true",
        ],
    );
}

/// Review 8, step 3.2: the identity among several injective metrics depends
/// only on cells; reordering their declarations keeps it warm and cold.
#[test]
fn the_identity_does_not_depend_on_the_declaration_order() {
    const USERS: &str = r#"
local tq=require('typeql')
local deals=tq.namespace('deals')
tq.use(deals)
deals.User=tq.dimension()
local user=deals.User:with_namespace(deals)
FIRST
SECOND
local dwh=tq.namespace('dwh')
local u=deals.User:materialized_as{database='dwh',table='USERS'}
u.A=u.id
u.B=u.uid
dwh.USERS=u
deals.User:from{dwh.USERS}
return true
"#;
    let uid = "user:declare('uid',tq.String,{inverse=true})";
    let id = "user:declare('id',tq.Integer,{inverse=true})";
    let identity = |model: &Model| {
        let output = model.command(&["schema"]);
        let tables: Value = serde_json::from_slice(&output.stdout).unwrap();
        tables[0]["recoveries"][0]["identity"].clone()
    };
    let first = USERS.replace("FIRST", uid).replace("SECOND", id);
    let second = USERS.replace("FIRST", id).replace("SECOND", uid);
    let warm = Model::new(&[("demo/model.lua", &first)]);
    assert_eq!(warm.rebuild()["errors"], json!([]));
    let before = identity(&warm);
    assert!(before == "id" || before == "uid", "{before}");
    assert_eq!(warm.save("demo/model.lua", &second)["errors"], json!([]));
    let cold = Model::new(&[("demo/model.lua", &second)]);
    assert_eq!(cold.rebuild()["errors"], json!([]));
    assert_eq!(identity(&warm), before);
    assert_eq!(identity(&cold), before);
}

/// Review 8, step 6.1: the bound on unfolded values is named.
#[test]
fn the_bound_on_unfolded_values_is_named() {
    let chain = (0..300).map(|_| "+1").collect::<String>();
    let model = Model::new(&[(
        "demo/model.lua",
        &format!(
            r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.Deal=tq.dimension()
local Deal=s.Deal
Deal:with_namespace(s):declare('id',tq.Integer,{{inverse=true}})
Deal:with_namespace(s):declare('amount',tq.Number)
local dwh=tq.namespace('dwh')
local t=Deal:materialized_as{{database='dwh',table='DEALS'}}
t.ID=t.id
t.X=t.amount{chain}
dwh.DEALS=t
Deal:from{{dwh.DEALS}}
return true
"#
        ),
    )]);
    assert_errors(
        &model.rebuild(),
        &[
            "Deal.amount: колонки таблицы определяют больше 256 значений, вывод остановлен на этом пределе; сократите формулы колонок или задайте :with_inverse",
        ],
    );
}

/// Review 8, step 6.3: a column storing a property shifted by a parameter
/// does not recover it: a parameter is not a literal of rule 5.
#[test]
fn a_column_shifted_by_a_parameter_needs_an_explicit_inverse() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.Sensor=tq.dimension()
local Sensor=s.Sensor
Sensor:with_namespace(s):declare('id',tq.String,{inverse=true})
Sensor:with_namespace(s):declare('stored_score',tq.Number|nil)
local offset=tq.Number:parameter('score_offset','Offset for the stored sensor score')
local dwh=tq.namespace('dwh')
local t=Sensor:materialized_as{database='dwh',table='SENSORS'}
t.ID=t.id
t.SCORE=t.stored_score+offset
dwh.SENSORS=t
Sensor:from{dwh.SENSORS}
return true
"#,
    )]);
    assert_errors(
        &model.rebuild(),
        &[
            "Sensor.stored_score: колонка SCORE хранит stored_score + parameter(); у сложения нет обратной, задайте :with_inverse",
        ],
    );
}

/// Review 8, step 6.1: misuses of `expr:with_inverse` name their cause.
#[test]
fn a_misused_formula_inverse_names_its_cause() {
    let model = |column: &str| {
        Model::new(&[(
            "demo/model.lua",
            &format!(
                r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.Deal=tq.dimension()
local Deal=s.Deal
Deal:with_namespace(s):declare('id',tq.Integer,{{inverse=true}})
Deal:with_namespace(s):declare('amount',tq.Number)
local dwh=tq.namespace('dwh')
local t=Deal:materialized_as{{database='dwh',table='DEALS'}}
t.ID=t.id
t.X={column}
dwh.DEALS=t
Deal:from{{dwh.DEALS}}
return true
"#
            ),
        )])
    };
    for (column, cause) in [
        (
            "(t.amount/100):with_inverse(function(v) return nil end)",
            "expr:with_inverse: функция вернула nil; она должна вернуть выражение для входа формулы",
        ),
        (
            "(t.amount/100):with_inverse(5)",
            "expr:with_inverse ожидает одну функцию function(v) return ... end",
        ),
        (
            "(t.amount/100):with_inverse(function(v) return v*100 end):with_inverse(function(v) return v*100 end)",
            "with_inverse уже задан для этой формулы; у формулы одна обратная",
        ),
    ] {
        assert_errors(&model(column).rebuild(), &[cause]);
    }
}

/// Review 8, step 2.2: a table of a cube recovers the cube; its roles and
/// level are read from the columns that store them, as the row key does.
#[test]
fn a_cube_table_recovers_the_cube() {
    let model = Model::new(&[
        ("demo/model.lua", CUBE_PROJECT),
        ("demo/report.lua", CUBE_REPORT),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert!(shape.occurrences("table:\"db\".\"CUBE\"") > 0, "{sql}");
    assert!(shape.occurrences(r#"table:"db"."DEALS""#) == 0, "{sql}");
    let fixture = json!({"tables":[{"database":"db","name":"CUBE","fields":[
        {"name":"LEVEL","kind":"string"},{"name":"COUNTRY","kind":"string"},
        {"name":"REVENUE","kind":"number"}],
        "rows":[{"LEVEL":"country","COUNTRY":"DE","REVENUE":7},
                {"LEVEL":"country","COUNTRY":"FR","REVENUE":3}]}],
        "queries":[{"name":"cube","sql":sql,"parameters":[],"expected":[
            {"country":"DE","level":"country","revenue":7},
            {"country":"FR","level":"country","revenue":3}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

const CUBE_PROJECT: &str = r#"local tq = require('typeql')
local s = tq.namespace('s')
tq.use(s)
s.Deal = tq.dimension()
local Deal = s.Deal
local d = Deal:with_namespace(s)
d:declare('id', tq.Integer, {inverse=true})
d:declare('country', tq.String | nil)
d:declare('amount', tq.Number)
local dwh = tq.namespace('dwh')
local t = Deal:materialized_as{database='db', table='DEALS'}
t.ID = t.id
t.COUNTRY = t.country
t.AMOUNT = t.amount
dwh.DEALS = t
Deal:from{dwh.DEALS}
local report = require('demo.report')
local r = tq.namespace('r')
tq.set_default_namespace(r)
local cube = report(Deal, s, function(x) return {country=x.country} end, {'country'}, {{}, {'country'}},
  {revenue=function(input, key) return input.amount:sum{by=key} end})
r.Cube = cube
tq.use(r)
local c = r.Cube:materialized_as{database='db', table='CUBE'}
c.LEVEL = c.level
c.COUNTRY = c.country
c.REVENUE = c.revenue
dwh.CUBE = c
r.Cube:from{dwh.CUBE}
return r.Cube
"#;

const CUBE_REPORT: &str = r#"-- The fixtures choose their own axes and levels using ordinary Lua data.
local tq = require('typeql')

return function(source, namespace, keys, roles, levels, measures)
  local function view(rows)
    if namespace then return rows:with_namespace(namespace) end
    return rows
  end
  for _, role in ipairs(roles) do
    source = source:filter(keys(view(source))[role]:is_not())
  end
  local observations = view(source)
  local branches = {}
  for _, level in ipairs(levels) do
    local included = {}
    for _, role in ipairs(level) do included[role] = true end
    local function key_at(input)
      local values = input ~= nil and keys(view(input))
      local components = {level = table.concat(level, ',')}
      for _, role in ipairs(roles) do
        if included[role] then
          components[role] = values[role]
        else
          components[role] = tq.unit
        end
      end
      return tq.tuple(components)
    end
    local key
    if #level == 0 then
      -- Each key component is constant on the singleton Unit population.
      key = key_at()
    else
      key = key_at(observations)
    end
    local rows = key:image()
    for name, measure in pairs(measures) do
      if #level == 0 then
        rows[name] = measure(observations, nil):at(tq.unit)
      else
        rows[name] = measure(observations, key, key_at)
      end
    end
    branches[#branches+1] = rows
  end
  local rows = tq.one_of(branches)
  local function project(name)
    local cases = {}
    for i, branch in ipairs(branches) do cases[i] = {rows:is(branch), branch[name]} end
    rows[name] = rows:case(cases)
  end
  for _, role in ipairs(roles) do project(role) end
  project('level')
  for name in pairs(measures) do project(name) end
  return rows
end
"#;

/// Review 8, step 2.3: a table of a union of bases with overlapping IDs
/// recovers its facts through the branch keys `(KIND, ID)` it stores, the
/// same columns its row key is inferred from; each branch is read through
/// the `from` of its base.
#[test]
fn a_table_of_a_union_of_bases_recovers_its_facts_through_the_branch_keys() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq=require('typeql')
local deals=tq.namespace('deals')
tq.use(deals)
deals.User=tq.dimension()
deals.Bot=tq.dimension()
local User,Bot=deals.User,deals.Bot
User:with_namespace(deals):declare('id',tq.Integer,{inverse=true})
Bot:with_namespace(deals):declare('id',tq.Integer,{inverse=true})
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id
dwh.USERS=u
local b=Bot:materialized_as{database='dwh',table='BOTS'}
b.BOT_ID=b.id
dwh.BOTS=b
deals.Actor=tq.one_of{User,Bot}
local Actor=deals.Actor
local out=Actor:materialized_as{database='dwh',table='ACTORS'}
out.KIND=Actor:case{{Actor:is(User),'u'},{Actor:is(Bot),'b'}}
out.ID=Actor:case{{Actor:is(User),User.id},{Actor:is(Bot),Bot.id}}
dwh.ACTORS=out
User:from{dwh.USERS}
Bot:from{dwh.BOTS}
Actor:from{dwh.ACTORS}
local shown=tq.file_namespace('shown')
local view=Actor:with_namespace(shown)
view.user=Actor:is(User)
view.number=Actor:case{{Actor:is(User),User.id},{Actor:is(Bot),Bot.id}}
return Actor:with_namespace(shown)
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    assert!(
        sql_execution::profile(&sql).occurrences("table:\"dwh\".\"ACTORS\"") > 0,
        "{sql}"
    );
    let fixture = json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"USER_ID","kind":"number"}],
         "rows":[{"USER_ID":42},{"USER_ID":5}]},
        {"database":"dwh","name":"BOTS","fields":[{"name":"BOT_ID","kind":"number"}],
         "rows":[{"BOT_ID":42}]},
        {"database":"dwh","name":"ACTORS","fields":[{"name":"KIND","kind":"string"},
         {"name":"ID","kind":"number"}],
         "rows":[{"KIND":"u","ID":42},{"KIND":"b","ID":42}]}],
        "queries":[{"name":"actors","sql":sql,"parameters":[],"expected":[
            {"user":true,"number":42},{"user":false,"number":42}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn tagged_product_branches_recover_keys_from_leaf_columns() {
    let source = r#"
local tq = require('typeql')
local s = tq.namespace('entries')
tq.use(s)
s.Entry = tq.dimension()
local Entry = s.Entry
local Linear = tq.product{order_id=tq.String,item_id=tq.String}
local NumKey = tq.product{source=tq.value(tq.String,'numeric'),native_id=tq.Integer}
local LineKey = tq.product{source=tq.value(tq.String,'line'),native_id=Linear}
Entry:with_namespace(s):declare('id', NumKey | LineKey, {inverse=true})
local dwh = tq.namespace('dwh')
local n = Entry:filter(NUM_FILTER):materialized_as{database='db',table='NUM',key={'NATIVE_ID'}}
n.NATIVE_ID = n.id.native_id
dwh.NUM = n
local l = Entry:filter(LINE_FILTER):materialized_as{database='db',table='LINE',key={'ORDER_ID','ITEM_ID'}}
l.ORDER_ID = l.id.native_id.order_id
l.ITEM_ID = l.id.native_id.item_id
dwh.LINE = l
Entry:from{dwh.NUM,dwh.LINE}
local out = Entry:with_namespace(tq.file_namespace('out'))
out.source = Entry.id.source
out.order_id = Entry:case{{LINE_FILTER,Entry.id.native_id.order_id}}
out.item_id = Entry:case{{LINE_FILTER,Entry.id.native_id.item_id}}
return out
"#;
    let mut failures = Vec::new();
    for (num, line) in [
        ("Entry.id:is(NumKey)", "Entry.id:is(LineKey)"),
        (
            "Entry.id.source:eq('numeric')",
            "Entry.id.source:eq('line')",
        ),
    ] {
        let model = Model::new(&[(
            "demo/model.lua",
            &source
                .replace("NUM_FILTER", num)
                .replace("LINE_FILTER", line),
        )]);
        let check = model.command(&["check"]);
        let checked: Value = serde_json::from_slice(&check.stdout).unwrap();
        if !check.status.success() || checked["errors"] != json!([]) {
            failures.push((
                num,
                messages(&checked["errors"])
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            ));
            continue;
        }
        let sql = compile(&model);
        assert!(
            sql_execution::profile(&sql).occurrences("set:union_all") > 0,
            "{sql}"
        );
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[
                    {"database":"db","name":"NUM","fields":[{"name":"NATIVE_ID","kind":"number"}],
                     "rows":[{"NATIVE_ID":42}]},
                    {"database":"db","name":"LINE","fields":[{"name":"ORDER_ID","kind":"string"},{"name":"ITEM_ID","kind":"string"}],
                     "rows":[{"ORDER_ID":"order","ITEM_ID":"item"}]}],
                    "queries":[{"name":num,"sql":sql,"parameters":[],"expected":[
                        {"source":"numeric","order_id":null,"item_id":null},
                        {"source":"line","order_id":"order","item_id":"item"}]}]}),
                false
            ),
            1
        );
    }
    assert_eq!(failures, vec![]);
}

const GUARDED_LOOKUP: &str = r#"
local tq = require('typeql')
local n = tq.namespace('guarded_lookup')
tq.use(n)
n.Entry = tq.dimension()
local Entry = n.Entry
local numeric_key = tq.product{source=tq.value(tq.String,'number'),native_id=tq.Integer}
local text_key = tq.product{source=tq.value(tq.String,'text'),native_id=TEXT_TYPE}
Entry:with_namespace(n):declare('id', numeric_key | text_key, {inverse=true})
local is_numeric = NUMERIC_TEST
n.Detail = tq.dimension()
local Detail = n.Detail
Detail:with_namespace(n):declare('id',tq.Integer,{inverse=true})
Detail:with_namespace(n):declare('label',tq.String)
local numbers = Entry:filter(Entry.id.source:eq('number')):materialized_as{database='db',table='NUMBERS',key={'ID'}}
numbers.ID = numbers.id.native_id
n.NUMBERS = numbers
TEXT_TABLE
Entry:from{n.NUMBERS,n.STRINGS}
local details = Detail:materialized_as{database='db',table='DETAILS'}
details.ID = details.id
details.LABEL = details.label
n.DETAILS = details
Detail:from{n.DETAILS}
local out = Entry:with_namespace(tq.namespace('guarded_out'))
RESULT
return out
"#;

fn guarded_lookup_model(composite: bool, membership: bool, result: &str) -> String {
    let (text_type, text_columns) = if composite {
        (
            "tq.product{first=tq.String,second=tq.String}",
            "strings.ID = strings.id.native_id.first\nstrings.SECOND = strings.id.native_id.second",
        )
    } else {
        ("tq.String", "strings.ID = strings.id.native_id")
    };
    let condition = if membership {
        "Entry.id:is(numeric_key)"
    } else {
        "Entry.id.source:eq('number')"
    };
    let columns = format!(
        "local strings = Entry:filter(Entry.id.source:eq('text')):materialized_as{{database='db',table='STRINGS',key={{'ID'}}}}\n{text_columns}\nn.STRINGS = strings"
    );
    GUARDED_LOOKUP
        .replace("TEXT_TYPE", text_type)
        .replace("NUMERIC_TEST", condition)
        .replace("TEXT_TABLE", &columns)
        .replace("RESULT", result)
}

#[test]
fn tagged_case_lookup_executes_inside_its_physical_part() {
    let mut failures = Vec::new();
    for composite in [false, true] {
        for membership in [false, true] {
            let source = guarded_lookup_model(
                composite,
                membership,
                "out.label = Entry:case{{is_numeric,Detail.id:inverse(Entry.id.native_id).label},default='text entry'}",
            );
            let model = Model::new(&[("demo/model.lua", &source)]);
            let report = model.rebuild();
            if report["errors"] != json!([]) {
                failures.push(format!("{composite}/{membership}: {}", report["errors"]));
                continue;
            }
            let sql = compile(&model);
            let shape = sql_execution::profile(&sql);
            if shape.occurrences("function:TYPEOF") > 0
                || shape.occurrences("function:GET_ARRAY") > 0
                || shape.occurrences("cast:DOUBLE") > 0
                || shape.occurrences("join:final_union_part") > 0
            {
                failures.push(format!("{composite}/{membership}: {sql}"));
                continue;
            }
            assert_eq!(
                sql_execution::check(
                    &json!({
                "tables":[
                    {"database":"db","name":"NUMBERS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":7},{"ID":9}]},
                    {"database":"db","name":"STRINGS","fields":[{"name":"ID","kind":"string"},{"name":"SECOND","kind":"string"}],
                     "rows":[{"ID":"not numeric","SECOND":"also not numeric"}]},
                    {"database":"db","name":"DETAILS","fields":[{"name":"ID","kind":"number"},{"name":"LABEL","kind":"string"}],
                     "rows":[{"ID":7,"LABEL":"seven"}]}],
                "queries":[{"name":"guarded tagged lookup","sql":sql,"parameters":[],
                    "expected":[{"label":"seven"},{"label":null},{"label":"text entry"}]}]}),
                    false
                ),
                1
            );
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn an_unrelated_declaration_does_not_detach_the_case_guard() {
    let source = guarded_lookup_model(
        false,
        false,
        r#"
out.before = is_numeric
out.after = Entry.id.source:eq('number')
out.v = Entry:case{{is_numeric,Entry.id.native_id+1},default=0}
local filtered = Entry:filter(Entry:case{{is_numeric,Entry.id.native_id:gt(5)},default=true})
out.kept = Entry:is(filtered)
"#,
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let body = |name| {
        let cell = metric(&report, "guarded_out", name);
        model.rpc("typeql/inspect", json!({"cell":cell}))["formula"]["inputs"][1].clone()
    };
    let initial = body("before");
    assert!(initial["Cell"].is_string(), "{initial}");
    assert_eq!(initial, body("after"));
}

#[test]
fn guarded_lookup_of_the_same_filtered_population_needs_no_membership_join() {
    let source = guarded_lookup_model(
        false,
        false,
        r#"
local numbers = Entry:filter(is_numeric)
out.label = Entry:case{{is_numeric,Detail.id:inverse(numbers.id.native_id).label},default='text entry'}
"#,
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert_eq!(shape.occurrences("table:\"db\".\"NUMBERS\""), 1, "{sql}");
    assert!(
        shape.occurrences("clause:distinct") == 0
            && shape.occurrences("stage:members") == 0
            && shape.occurrences("function:GET") == 0,
        "{sql}"
    );
}

#[test]
fn tagged_case_aggregate_keys_are_computed_before_the_common_grouping() {
    let source = guarded_lookup_model(
        false,
        false,
        r#"
local key = Entry:case{{is_numeric,Detail.id:inverse(Entry.id.native_id)}}
local groups = key:image{'detail'}
groups.total = Entry:count{by=key}
groups.label = groups.detail.label
"#,
    )
    .replace("return out", "return groups");
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    // The text part has no key: only the numeric part reaches the grouping.
    assert!(
        shape.occurrences("clause:group_by") > 0
            && shape.occurrences("table:\"db\".\"STRINGS\"") == 0,
        "{sql}"
    );
    assert!(
        shape.occurrences("function:GET_ARRAY") == 0 && shape.occurrences("cast:DOUBLE") == 0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({
        "tables":[
            {"database":"db","name":"NUMBERS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":7},{"ID":9}]},
            {"database":"db","name":"STRINGS","fields":[{"name":"ID","kind":"string"}],"rows":[{"ID":"not numeric"}]},
            {"database":"db","name":"DETAILS","fields":[{"name":"ID","kind":"number"},{"name":"LABEL","kind":"string"}],
             "rows":[{"ID":7,"LABEL":"seven"}]}],
        "queries":[{"name":"group on guarded lookup","sql":sql,"parameters":[],
            "expected":[{"detail":7,"id":7,"label":"seven","total":1}]}]}),
            false
        ),
        1
    );
}

#[test]
fn projected_integer_keys_keep_bits_in_filters_joins_and_groups() {
    const NATIVES: &str = r#"
local tq = require('typeql')
local n = tq.namespace('integer_keys')
tq.use(n)
n.Entry = tq.dimension()
local Entry = n.Entry
local key = tq.product{source=tq.value(tq.String,'number'),native_id=tq.Integer}
Entry:with_namespace(n):declare('id',key,{inverse=true})
n.Detail = tq.dimension()
local Detail = n.Detail
Detail:with_namespace(n):declare('id',tq.Integer,{inverse=true})
Detail:with_namespace(n):declare('label',tq.String)
local numbers = Entry:materialized_as{database='db',table='NUMBERS',key={'ID'}}
numbers.ID = numbers.id.native_id
n.NUMBERS = numbers
Entry:from{n.NUMBERS}
local details = Detail:materialized_as{database='db',table='DETAILS'}
details.ID = details.id
details.LABEL = details.label
n.DETAILS = details
Detail:from{n.DETAILS}
local out = Entry:with_namespace(tq.namespace('integer_out'))
local value = Entry.id.native_id
RESULT
"#;
    for (result, expected) in [
        (
            "out.label=Detail.id:inverse(value).label; return out",
            json!([{"label":"lower"},{"label":"higher"}]),
        ),
        (
            "out.label=Detail.id:inverse(value).label; return Entry:filter(value:eq(9007199254740993)):with_namespace(tq.namespace('integer_out'))",
            json!([{"label":"higher"}]),
        ),
        (
            "local keys=value:image{'id'}; keys.total=Entry:count{by=value}; return keys",
            json!([{"id":9007199254740992_i64,"total":1},{"id":9007199254740993_i64,"total":1}]),
        ),
    ] {
        let source = NATIVES.replace("RESULT", result);
        let model = Model::new(&[("demo/model.lua", &source)]);
        assert_errors(&model.rebuild(), &[]);
        let sql = compile(&model);
        let shape = sql_execution::profile(&sql);
        assert!(
            shape.occurrences("function:GET_ARRAY") == 0 && shape.occurrences("cast:DOUBLE") == 0,
            "{sql}"
        );
        assert_eq!(
            sql_execution::check(
                &json!({
            "tables":[
                {"database":"db","name":"NUMBERS","fields":[{"name":"ID","kind":"integer"}],
                 "rows":[{"ID":9007199254740992_i64},{"ID":9007199254740993_i64}]},
                {"database":"db","name":"DETAILS","fields":[{"name":"ID","kind":"integer"},{"name":"LABEL","kind":"string"}],
                 "rows":[{"ID":9007199254740992_i64,"LABEL":"lower"},{"ID":9007199254740993_i64,"LABEL":"higher"}]}],
            "queries":[{"name":result,"sql":sql,"parameters":[],"expected":expected}]}),
                false
            ),
            1
        );
    }
}

#[test]
fn lookup_keys_in_later_case_conditions_keep_their_sql_guard() {
    let source = r#"
local tq = require('typeql')
local n = tq.namespace('late_guard')
tq.use(n)
n.Entry = tq.dimension()
local Entry = n.Entry
local numeric = tq.product{source=tq.value(tq.String,'number'),native_id=tq.Integer}
local textual = tq.product{source=tq.value(tq.String,'text'),native_id=tq.String}
Entry:with_namespace(n):declare('id',numeric|textual,{inverse=true})
Entry:with_namespace(n):declare('gate',tq.Integer|nil)
n.Gate = tq.dimension()
local Gate = n.Gate
Gate:with_namespace(n):declare('id',tq.Integer,{inverse=true})
Gate:with_namespace(n):declare('skip',tq.Bool|nil)
n.Detail = tq.dimension()
local Detail = n.Detail
Detail:with_namespace(n):declare('id',tq.Integer,{inverse=true})
Detail:with_namespace(n):declare('label',tq.String)
local entries = Entry:materialized_as{database='db',table='ENTRIES',key={'ID'}}
entries.ID = entries.id
entries.GATE = entries.gate
n.ENTRIES = entries
Entry:from{n.ENTRIES}
local gates = Gate:materialized_as{database='db',table='GATES'}
gates.ID = gates.id
gates.SKIP = gates.skip
n.GATES = gates
Gate:from{n.GATES}
local details = Detail:materialized_as{database='db',table='DETAILS'}
details.ID = details.id
details.LABEL = details.label
n.DETAILS = details
Detail:from{n.DETAILS}
local probe = Detail.id:inverse(Entry.id.native_id).label
local out = Entry:with_namespace(tq.namespace('late_out'))
out.label = Entry:case{{Gate.id:inverse(Entry.gate).skip,'skipped'},{Entry.id.source:eq('text'),'text entry'},
    {probe:eq('seven'),probe},default='missing'}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::query_profile(&sql);
    assert_eq!(shape["computed_join_keys"], 0, "{sql}");
    assert_eq!(shape["joins"], 2, "{sql}");
    assert_eq!(shape["type_checks"], 1, "{sql}");
    use sqlparser::{
        ast::{
            visit_expressions, Expr, SelectItem, SetExpr, Statement, TableFactor, UnaryOperator,
            Value as SqlValue,
        },
        dialect::SnowflakeDialect,
        parser::Parser,
    };
    use std::ops::ControlFlow;
    let query = Parser::parse_sql(&SnowflakeDialect {}, &sql).unwrap();
    let raw_integer_cast = |expression: &Expr| {
        matches!(expression, Expr::Cast { expr, data_type, .. }
            if data_type.to_string().replace(' ', "") == "NUMBER(38,0)"
                && matches!(expr.as_ref(), Expr::Function(call)
                    if call.name.to_string().eq_ignore_ascii_case("GET")))
    };
    let [Statement::Query(statement)] = query.as_slice() else {
        panic!("{sql}")
    };
    let ctes = &statement
        .with
        .as_ref()
        .expect("physical read CTE")
        .cte_tables;
    // The physical read decodes the mixed key once: its only cast reads the
    // key element under the check of that element's kind.
    let is_get = |expression: &Expr| matches!(expression, Expr::Function(call) if call.name.to_string().eq_ignore_ascii_case("GET"));
    let kind_check = |condition: &Expr| {
        matches!(condition, Expr::InList { expr, list, negated: false }
            if matches!(expr.as_ref(), Expr::Function(call)
                if call.name.to_string().eq_ignore_ascii_case("TYPEOF")
                    && call.args.to_string().contains("GET("))
                && list.iter().map(ToString::to_string).collect::<Vec<_>>()
                    == ["'INTEGER'", "'DECIMAL'"])
    };
    // An unchecked cast anywhere in the query (CTE, main select, WHERE, JOIN
    // ON) counts: the only one is the checked cast in the read below.
    let mut raw_casts = 0;
    let _: ControlFlow<()> = visit_expressions(&query, |expression| {
        raw_casts += usize::from(raw_integer_cast(expression));
        ControlFlow::Continue(())
    });
    let mut checked_casts = 0;
    for cte in ctes {
        let SetExpr::Select(select) = cte.query.body.as_ref() else {
            continue;
        };
        let reads_entries = matches!(select.from.as_slice(), [from]
            if matches!(&from.relation, TableFactor::Table { name, .. }
                if name.to_string() == r#""db"."ENTRIES""#));
        let _: ControlFlow<()> = visit_expressions(&select.projection, |expression| {
            if let Expr::Case { conditions, .. } = expression {
                for branch in conditions {
                    if reads_entries
                        && raw_integer_cast(&branch.result)
                        && kind_check(&branch.condition)
                    {
                        let mut gets = 0;
                        let _: ControlFlow<()> = visit_expressions(&branch.condition, |test| {
                            gets += usize::from(is_get(test));
                            ControlFlow::Continue(())
                        });
                        assert_eq!(gets, 1, "{sql}");
                        checked_casts += 1;
                    }
                }
            }
            ControlFlow::Continue(())
        });
    }
    assert_eq!((raw_casts, checked_casts), (1, 1), "{sql}");

    let [Statement::Query(query)] = query.as_slice() else {
        panic!("{sql}");
    };
    let lookup_keys = query
        .with
        .iter()
        .flat_map(|with| &with.cte_tables)
        .filter_map(|cte| match cte.query.body.as_ref() {
            SetExpr::Select(select) => Some(&select.projection),
            _ => None,
        })
        .flatten()
        .filter_map(|column| match column {
            SelectItem::ExprWithAlias { expr, alias }
                if alias.value.starts_with("__typeql_lookup_key_") =>
            {
                Some(expr)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    // The decoded key cannot fail (its cast is under the kind check above),
    // so it is looked up as a column; a key that may fail would be computed
    // only under its branch, after both earlier branches.
    for key in lookup_keys {
        let Expr::Case {
            conditions,
            else_result,
            ..
        } = key
        else {
            assert!(matches!(key, Expr::CompoundIdentifier(_)), "{sql}");
            continue;
        };
        let [branch] = conditions.as_slice() else {
            panic!("{sql}");
        };
        assert!(
            matches!(branch.result, Expr::CompoundIdentifier(_)),
            "{sql}"
        );
        assert!(
            matches!(else_result.as_deref(), Some(Expr::Cast { expr, .. })
            if matches!(expr.as_ref(), Expr::Value(value) if value.value == SqlValue::Null)),
            "{sql}"
        );
        let mut previous_branches = 0;
        let _: ControlFlow<()> = visit_expressions(&branch.condition, |test| {
            if matches!(test, Expr::UnaryOp { op: UnaryOperator::Not, expr }
                if matches!(expr.as_ref(), Expr::Function(call)
                    if call.name.to_string().eq_ignore_ascii_case("COALESCE")))
            {
                previous_branches += 1;
            }
            ControlFlow::Continue(())
        });
        assert_eq!(previous_branches, 2, "{sql}");
    }
    assert_eq!(
        sql_execution::check(
            &json!({
        "tables":[
            {"database":"db","name":"ENTRIES","fields":[{"name":"ID","kind":"any"},{"name":"GATE","kind":"integer"}],
             "rows":[{"ID":[7,"number"]},{"ID":[9,"number"],"GATE":1},{"ID":["not numeric","text"],"GATE":1},
                     {"ID":["still not numeric","text"],"GATE":2}]},
            {"database":"db","name":"GATES","fields":[{"name":"ID","kind":"integer"},{"name":"SKIP","kind":"boolean"}],
             "rows":[{"ID":1,"SKIP":false},{"ID":2,"SKIP":true}]},
            {"database":"db","name":"DETAILS","fields":[{"name":"ID","kind":"number"},{"name":"LABEL","kind":"string"}],
             "rows":[{"ID":7,"LABEL":"seven"}]}],
        "queries":[{"name":"late CASE condition","sql":sql,"parameters":[],
            "expected":[{"label":"seven"},{"label":"missing"},{"label":"text entry"},{"label":"skipped"}]}]}),
            false
        ),
        1
    );
}

#[test]
fn lookup_of_a_stored_union_key_distinguishes_text_from_integer() {
    let model = Model::new(&[
        (
            "demo/model.lua",
            include_str!("../../../spec/snowflake_conformance/models/probe_f_ucase2.lua"),
        ),
        (
            "probe_rows.lua",
            include_str!("../../../spec/snowflake_conformance/probe_rows.lua"),
        ),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::query_profile(&sql);
    assert_eq!(shape["computed_join_keys"], 0, "{sql}");
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[], "queries":[{
                "name": "mixed stored key",
                "sql": sql,
                "parameters": [],
                "expected": [{"x":"u1"},{"x":"BOT"},{"x":"ubig"},{"x":"BOT"},{"x":"u1"}]
            }]}),
            false
        ),
        1
    );
}

#[test]
fn one_stored_product_column_recovers_the_reference_to_its_tagged_part() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq = require('typeql')
local n = tq.namespace('n')
tq.use(n)
tq.set_default_namespace(n)
local dwh = tq.namespace('dwh')
n.Entry = tq.dimension(); n.Event = tq.dimension()
local Entry, Event = n.Entry, n.Event
local numeric_key = tq.product{source = tq.value(tq.String, 'number'), native_id = tq.Integer}
local text_key = tq.product{source = tq.value(tq.String, 'text'), native_id = tq.String}
Entry:declare('id', numeric_key | text_key, {inverse = true})
Entry:declare('label', tq.String)
local Nums = Entry:filter(Entry.id.source:eq('number'))
local a = Nums:materialized_as{database='fx', table='NUMBERS'}
a.ID = a.id.native_id; a.LABEL = a.label
dwh.NUMBERS = a
local b = Entry:filter(Entry.id.source:eq('text')):materialized_as{database='fx', table='STRINGS'}
b.ID = b.id.native_id; b.LABEL = b.label
dwh.STRINGS = b
Entry:from{dwh.NUMBERS, dwh.STRINGS}
Event:declare('id', tq.Integer, {inverse = true})
Event:declare('entry', Entry)
local e = Event:materialized_as{database='fx', table='EVENTS'}
e.ID = e.id; e.SRC = e.entry.id.source; e.EID = e.entry.id
dwh.EVENTS = e
Event:from{dwh.EVENTS}
local v = Event:with_namespace(tq.file_namespace('o'))
v.lbl = Event.entry.label
v.src = Event.entry.id.source
return v
"#,
    )]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::query_profile(&sql);
    assert_eq!(shape["array_keys"], 0, "{sql}");
    assert_eq!(shape["computed_join_keys"], 0, "{sql}");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":[
                    {"database":"fx","name":"NUMBERS","fields":[{"name":"ID","kind":"integer"},{"name":"LABEL","kind":"string"}],
                     "rows":[{"ID":7,"LABEL":"number seven"},{"ID":9007199254740992_i64,"LABEL":"lower"},
                             {"ID":9007199254740993_i64,"LABEL":"higher"}]},
                    {"database":"fx","name":"STRINGS","fields":[{"name":"ID","kind":"string"},{"name":"LABEL","kind":"string"}],
                     "rows":[{"ID":"7","LABEL":"text seven"}]},
                    {"database":"fx","name":"EVENTS","fields":[{"name":"ID","kind":"integer"},{"name":"SRC","kind":"string"},{"name":"EID","kind":"any"}],
                     "rows":[{"ID":1,"SRC":"number","EID":[7,"number"]},
                             {"ID":2,"SRC":"text","EID":["7","text"]},
                             {"ID":3,"SRC":"number","EID":[9007199254740992_i64,"number"]},
                             {"ID":4,"SRC":"number","EID":[9007199254740993_i64,"number"]}]}],
                "queries":[{"name":"stored product reference","sql":sql,"parameters":[],
                    "expected":[{"lbl":"number seven","src":"number"},{"lbl":"text seven","src":"text"},
                                {"lbl":"lower","src":"number"},{"lbl":"higher","src":"number"}]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn text_number_lookup_keeps_adjacent_big_integers_and_rejects_invalid_text_without_throwing() {
    let source = r#"
local tq = require('typeql')
local n = tq.namespace('exact_text_number')
tq.use(n)
n.Entry = tq.dimension()
n.Detail = tq.dimension()
local Entry = n.Entry:with_namespace(n)
local Detail = n.Detail:with_namespace(n)
Entry:declare('id',tq.Integer,{inverse=true})
Entry:declare('text',tq.String)
Detail:declare('id',tq.Integer,{inverse=true})
Detail:declare('label',tq.String)
local entries = tq.catalog{schema=n.Entry, rows={
  {ID=1,TEXT='9007199254740992'},{ID=2,TEXT='9007199254740993'},{ID=3,TEXT='abc'}
}}
entries.ID=Entry.id; entries.TEXT=Entry.text
n.ENTRIES=entries
n.Entry:from{n.ENTRIES}
local details = tq.catalog{schema=n.Detail, rows={
  {ID=9007199254740992,LABEL='lower'},{ID=9007199254740993,LABEL='higher'}
}}
details.ID=Detail.id; details.LABEL=Detail.label
n.DETAILS=details
n.Detail:from{n.DETAILS}
local out = n.Entry:with_namespace(tq.namespace('exact_text_number.output'))
out.id=Entry.id
out.label=Detail.id:inverse(Entry.text:to_number()).label
out.delta=Entry.text:to_number()-9007199254740992
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert!(
        shape.occurrences("function:TRY_TO_DECFLOAT") > 0
            && shape.occurrences("function:TO_DOUBLE") == 0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::sql_metrics(&sql)["computed_join_keys"],
        0,
        "{sql}"
    );
    assert_eq!(sql_execution::query_profile(&sql)["joins"], 1, "{sql}");
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[], "queries":[{
                "name":"text number lookup", "sql":sql, "parameters":[],
                "expected":[{"id":1,"label":"lower","delta":0},{"id":2,"label":"higher","delta":1},
                            {"id":3,"label":null,"delta":null}]
            }]}),
            false,
        ),
        1
    );
}

#[test]
fn catalogs_accept_typed_days_and_timestamps_and_totals_on_rows_are_null() {
    let source = r#"
local tq = require('typeql')
local n = tq.namespace('typed_catalog')
tq.use(n)
n.Entry = tq.dimension()
local Entry = n.Entry:with_namespace(n)
Entry:declare('id',tq.Integer,{inverse=true})
Entry:declare('day',tq.Day)
Entry:declare('stamp',tq.Time)
local entries=tq.catalog{schema=n.Entry,rows={
  {ID=1,DAY=tq.value(tq.Day,'2026-03-01'),STAMP=tq.value(tq.Time,'2026-03-01T13:00:00Z')},
  {ID=2,DAY=tq.value(tq.Day,'2026-03-02'),STAMP=tq.value(tq.Time,'2026-03-02T13:00:00Z')}
}}
entries.ID=Entry.id; entries.DAY=Entry.day; entries.STAMP=Entry.stamp
n.ENTRIES=entries
n.Entry:from{n.ENTRIES}
local out = n.Entry:with_namespace(tq.namespace('typed_catalog.output'))
out.id=Entry.id
out.day=Entry.day
out.stamp=Entry.stamp
out.matches=Entry.stamp:to_day():eq(tq.value(tq.Day,'2026-03-01'))
out.total=Entry.id:sum()
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert!(shape.occurrences("function:SUM") == 0, "{sql}");
    assert!(
        shape.occurrences("date_add:day:1") > 0 && shape.occurrences("function:DATE_TRUNC") == 0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[], "queries":[{
                "name":"typed catalog", "sql":sql, "parameters":[],
                "expected":[{"id":1,"day":"2026-03-01","stamp":"2026-03-01T13:00:00Z","matches":true,"total":null},
                            {"id":2,"day":"2026-03-02","stamp":"2026-03-02T13:00:00Z","matches":false,"total":null}]
            }]}),
            false,
        ),
        1
    );
}

#[test]
fn count_defined_uses_a_key_of_the_unfiltered_population() {
    let source =
        include_str!("../../../spec/snowflake_conformance/models/real20b_defined_count.lua");
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[], "queries":[{
                "name":"count defined", "sql":compile(&model), "parameters":[],
                "expected":[{"category":"a","observations":1},{"category":"b","observations":1},
                            {"category":"c","observations":null}]
            }]}),
            false,
        ),
        1
    );
}

#[test]
fn stored_reference_uses_the_discriminator_with_a_text_key_column() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq = require('typeql')
local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
s.User = tq.dimension(); s.Bot = tq.dimension(); s.Deal = tq.dimension()
local User, Bot, Deal = s.User, s.Bot, s.Deal
User:declare('id', tq.Integer, {inverse=true})
User:declare('name', tq.String)
Bot:declare('id', tq.String, {inverse=true})
Bot:declare('name', tq.String)
Deal:declare('id', tq.Integer, {inverse=true})
Deal:declare('buyer', User | Bot | nil)
local u = s.User:materialized_as{database='dwh', table='USERS'}
u.ID = u.id; u.NAME = u.name; s.USERS = u
local b = Bot:materialized_as{database='dwh', table='BOTS'}
b.ID = b.id; b.NAME = b.name; s.BOTS = b
User:from{s.USERS}; Bot:from{s.BOTS}
s.Buyer = tq.one_of{User, Bot}
local Buyer = s.Buyer
Buyer.key = Buyer:case{{Buyer:is(User), User.id}, {Buyer:is(Bot), Bot.id}}
local t = Deal:materialized_as{database='dwh', table='DEALS'}
t.ID = t.id
t.BUYER_ID = t.buyer.key
t.KIND = Deal:case{{t.buyer:is(User), 'u'}, {t.buyer:is(Bot), 'b'}}
s.DEALS = t
Deal:from{s.DEALS}
local out = Deal:with_namespace(tq.file_namespace('out'))
out.id = Deal.id
out.name = Deal:case{{Deal.buyer:is(User), Deal.buyer.name}, {Deal.buyer:is(Bot), Deal.buyer.name}}
out.bot = Deal.buyer:is(Bot)
return out
"#,
    )]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::query_profile(&sql)["type_checks"],
        0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":[
                    {"database":"dwh","name":"USERS","fields":[{"name":"ID","kind":"integer"},{"name":"NAME","kind":"string"}],
                     "rows":[{"ID":7,"NAME":"user seven"},{"ID":9007199254740993_i64,"NAME":"large user"}]},
                    {"database":"dwh","name":"BOTS","fields":[{"name":"ID","kind":"string"},{"name":"NAME","kind":"string"}],
                     "rows":[{"ID":"7","NAME":"bot seven"},{"ID":"BOT","NAME":"bot"}]},
                    {"database":"dwh","name":"DEALS","fields":[{"name":"ID","kind":"integer"},
                        {"name":"BUYER_ID","kind":"string"},{"name":"KIND","kind":"string"}],
                     "rows":[{"ID":1,"BUYER_ID":"7","KIND":"u"},{"ID":2,"BUYER_ID":"7","KIND":"b"},
                         {"ID":3,"BUYER_ID":"BOT","KIND":"b"},{"ID":4,"BUYER_ID":"9007199254740993","KIND":"u"},
                         {"ID":5}]}],
                "queries":[{"name":"stored reference discriminator","sql":sql,"parameters":[],
                    "expected":[{"id":1,"name":"user seven","bot":false},{"id":2,"name":"bot seven","bot":true},
                        {"id":3,"name":"bot","bot":true},{"id":4,"name":"large user","bot":false},
                        {"id":5,"name":null,"bot":false}]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn fully_bound_vertical_table_joins_inside_and_part_outside() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq = require('typeql')
local s = tq.namespace('s')
tq.use(s)
s.User = tq.dimension()
local User = s.User:with_namespace(s)
User:declare('id', tq.Integer, {inverse=true})
User:declare('name', tq.String)
User:declare('score', tq.Integer)
User:declare('email', tq.String | nil)
local u = s.User:materialized_as{database='dwh', table='USERS'}
u.ID = u.id; u.NAME = u.name; s.USERS = u
local p = s.User:materialized_as{database='dwh', table='PROFILES'}
p.ID = p.id; p.SCORE = p.score; s.PROFILES = p
local e = User:filter(User.email:is_not(nil)):materialized_as{database='dwh', table='EMAILS'}
e.ID = e.id; e.EMAIL = e.email; s.EMAILS = e
User:from{s.USERS, s.PROFILES, s.EMAILS}
return User
"#,
    )]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert_eq!(shape.occurrences("join:inner"), 1, "{sql}");
    assert_eq!(shape.occurrences("join:left"), 1, "{sql}");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":[
                    {"database":"dwh","name":"USERS","fields":[{"name":"ID","kind":"integer"},{"name":"NAME","kind":"string"}],
                     "rows":[{"ID":1,"NAME":"one"},{"ID":2,"NAME":"two"}]},
                    {"database":"dwh","name":"PROFILES","fields":[{"name":"ID","kind":"integer"},{"name":"SCORE","kind":"integer"}],
                     "rows":[{"ID":1,"SCORE":100},{"ID":2,"SCORE":0}]},
                    {"database":"dwh","name":"EMAILS","fields":[{"name":"ID","kind":"integer"},{"name":"EMAIL","kind":"string"}],
                     "rows":[{"ID":1,"EMAIL":"contact@example.org"}]}],
                "queries":[{"name":"vertical split","sql":sql,"parameters":[],
                    "expected":[{"id":1,"name":"one","score":100,"email":"contact@example.org"},
                        {"id":2,"name":"two","score":0,"email":null}]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn total_time_bounds_stay_outside_join_presence_guard() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local tq = require('typeql')
local s = tq.namespace('s')
tq.use(s)
s.User = tq.dimension(); s.Deal = tq.dimension()
local User, Deal = s.User:with_namespace(s), s.Deal:with_namespace(s)
User:declare('id', tq.Integer, {inverse=true})
User:declare('country', tq.String | nil)
Deal:declare('id', tq.Integer, {inverse=true})
Deal:declare('buyer', s.User | nil)
Deal:declare('at', tq.Time)
local u = s.User:materialized_as{database='dwh', table='USERS'}
u.ID = u.id; u.COUNTRY = u.country; s.USERS = u
local d = s.Deal:materialized_as{database='dwh', table='DEALS'}
d.ID = d.id; d.BUYER = d.buyer.id; d.AT = d.at; s.DEALS = d
s.User:from{s.USERS}; s.Deal:from{s.DEALS}
local sample = s.Deal:filter(Deal.at:gte(tq.value(tq.Time, '2024-05-10T10:00:00Z'))
  :and_(Deal.at:lt(tq.value(tq.Time, '2024-05-10T11:00:00Z'))))
local country = sample.buyer.country
local report = country:image{'country'}
report.count = sample:count{by=country}
return report
"#,
    )]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    for boundary in ["2024-05-10T10:00:00Z", "2024-05-10T11:00:00Z"] {
        assert!(
            shape.occurrences(&format!("filter:{boundary}")) > 0,
            "{sql}"
        );
        assert_eq!(
            shape.occurrences(&format!("filter_with_case:{boundary}")),
            0,
            "{sql}"
        );
    }
}

/// Gate 7.1: the planner selects the parts of a filtered population by one
/// narrowing of the discriminator. A filter on the whole key, not on its
/// discriminator projection, still proves which part holds its facts; the
/// other parts are not read.
#[test]
fn a_filter_on_the_whole_key_reads_only_the_part_it_selects() {
    let source = r#"
local tq=require('typeql')
local schema,tables=tq.namespace('route'),tq.namespace('route_tables')
tq.use(schema)
local kind
for _,route in ipairs{'p1','p2','p3'} do
  local literal=tq.value(tq.String,route)
  kind=kind and (kind|literal) or literal
end
schema.Event=tq.dimension()
local event=schema.Event:with_namespace(schema)
event:declare('id',tq.product{route=kind,native=tq.Integer},{inverse=true})
event:declare('day',tq.Integer)
local sources={}
for _,route in ipairs{'p1','p2','p3'} do
  local name='EVENT_'..route:upper()
  local stored=schema.Event:filter(event.id.route:eq(route)):materialized_as{database='fixture',table=name,key={'ID'}}
  stored.ID,stored.DAY=event.id.native,event.day
  tables[name]=stored
  sources[#sources+1]=tables[name]
end
event:from(sources)
local output=tq.file_namespace('output')
output.Rows=schema.Event:filter(event.id:eq(tq.tuple{route='p2',native=5}))
local rows=output.Rows:with_namespace(output)
rows.day=event.day
return rows
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    let reads = shape
        .table_reads()
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        reads,
        std::collections::BTreeSet::from([r#""fixture"."EVENT_P2""#]),
        "{sql}"
    );
    let table = |name: &str, rows: Value| {
        json!({"database":"fixture","name":name,"fields":[{"name":"ID","kind":"integer"},
            {"name":"DAY","kind":"integer"}],"rows":rows})
    };
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [table("EVENT_P1", json!([{"ID":5,"DAY":1}])),
                    table("EVENT_P2", json!([{"ID":5,"DAY":2},{"ID":6,"DAY":3}])),
                    table("EVENT_P3", json!([{"ID":5,"DAY":4}]))],
                "queries": [{"name":"whole key", "sql": sql, "parameters": [],
                    "expected": [{"day": 2}]}]
            }),
            false
        ),
        1
    );
}

/// Three parts of `Event` stored by route, with one query appended.
fn routed_parts(query: &str) -> String {
    format!(
        r#"
local tq=require('typeql')
local schema,tables=tq.namespace('route'),tq.namespace('route_tables')
tq.use(schema)
local kind
for _,route in ipairs{{'p1','p2','p3'}} do
  local literal=tq.value(tq.String,route)
  kind=kind and (kind|literal) or literal
end
schema.Event=tq.dimension()
local event=schema.Event:with_namespace(schema)
event:declare('id',tq.product{{route=kind,native=tq.Integer}},{{inverse=true}})
event:declare('day',tq.Integer)
local sources={{}}
for _,route in ipairs{{'p1','p2','p3'}} do
  local name='EVENT_'..route:upper()
  local stored=schema.Event:filter(event.id.route:eq(route)):materialized_as{{database='fixture',table=name,key={{'ID'}}}}
  stored.ID,stored.DAY=event.id.native,event.day
  tables[name]=stored
  sources[#sources+1]=tables[name]
end
event:from(sources)
local output=tq.file_namespace('output')
{query}
"#
    )
}

fn routed_tables() -> Value {
    let table = |name: &str, rows: Value| {
        json!({"database":"fixture","name":name,"fields":[{"name":"ID","kind":"integer"},
            {"name":"DAY","kind":"integer"}],"rows":rows})
    };
    json!([
        table("EVENT_P1", json!([{"ID":1,"DAY":10}])),
        table("EVENT_P2", json!([{"ID":2,"DAY":20}])),
        table("EVENT_P3", json!([{"ID":3,"DAY":30}]))
    ])
}

fn table_reads(sql: &str) -> std::collections::BTreeSet<String> {
    sql_execution::profile(sql)
        .table_reads()
        .keys()
        .cloned()
        .collect()
}

/// Gate 7.4: membership of the fact in a filtered population of its own
/// dimension is the filter's predicate on the fact. Narrowed on the facts of
/// each part, a filter by membership reads only the parts it can keep.
#[test]
fn a_filter_by_membership_in_a_part_reads_only_that_part() {
    let source = routed_parts(
        r#"
local late=schema.Event:filter(event.id.route:is('p2','p3'))
output.Rows=schema.Event:filter(schema.Event:is(late))
local rows=output.Rows:with_namespace(output)
rows.day=event.day
return rows
"#,
    );
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        table_reads(&sql),
        std::collections::BTreeSet::from([
            r#""fixture"."EVENT_P2""#.to_owned(),
            r#""fixture"."EVENT_P3""#.to_owned()
        ]),
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({"tables": routed_tables(), "queries": [{"name":"membership filter",
                "sql": sql, "parameters": [], "expected": [{"day": 20}, {"day": 30}]}]}),
            false
        ),
        1
    );
}

/// Gate 7.4: `x:is(Part)` in a `case` is decided on the facts of each part, so
/// every part reads its own branch without a condition.
#[test]
fn a_case_on_membership_in_parts_takes_one_branch_in_each_part() {
    let source = routed_parts(
        r#"
local first=schema.Event:filter(event.id.route:eq('p1'))
local second=schema.Event:filter(event.id.route:eq('p2'))
local rows=schema.Event:with_namespace(output)
rows.label=event:case{{event:is(first),'one'},{event:is(second),'two'},default='other'}
return rows
"#,
    );
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::profile(&sql).occurrences("expression:case"),
        0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({"tables": routed_tables(), "queries": [{"name":"membership case",
                "sql": sql, "parameters": [],
                "expected": [{"label": "one"}, {"label": "two"}, {"label": "other"}]}]}),
            false
        ),
        1
    );
}

/// Gate 7.R: outside parts the reachability of `case` branches is decided by
/// the narrowing of the `case` itself. A branch whose condition never holds
/// is left out, and a branch whose condition always holds is the value.
#[test]
fn a_case_keeps_only_reachable_branches_outside_parts() {
    let source = r#"
local tq=require('typeql')
local schema,tables=tq.namespace('shop'),tq.namespace('shop_tables')
tq.use(schema)
schema.Item=tq.dimension()
local item=schema.Item:with_namespace(schema)
item:declare('id',tq.Integer,{inverse=true})
item:declare('kind',tq.value(tq.String,'a')|tq.value(tq.String,'b'))
local stored=schema.Item:materialized_as{database='fixture',table='ITEMS',key={'ID'}}
stored.ID,stored.KIND=item.id,item.kind
tables.ITEMS=stored
item:from{tables.ITEMS}
local output=tq.file_namespace('output')
local rows=schema.Item:with_namespace(output)
rows.label=item:case{{item.kind:eq('z'),'never'},{item.kind:eq('z'):not_(),'known'},default='other'}
return rows
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert_eq!(shape.occurrences("expression:case"), 0, "{sql}");
    assert!(
        !sql.contains("'never'") && !sql.contains("'other'"),
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [{"database":"fixture","name":"ITEMS","fields":[
                    {"name":"ID","kind":"integer"},{"name":"KIND","kind":"string"}],
                    "rows":[{"ID":1,"KIND":"a"},{"ID":2,"KIND":"b"}]}],
                "queries": [{"name":"reachable branches", "sql": sql, "parameters": [],
                    "expected": [{"label": "known"}, {"label": "known"}]}]}),
            false
        ),
        1
    );
}

/// A total read through a tuple on the Unit population counts the facts of
/// its input, not the one row of Unit.
#[test]
fn a_total_inside_a_tuple_on_unit_counts_its_input() {
    let source = r#"
local tq=require('typeql')
local schema,tables=tq.namespace('items'),tq.namespace('items_tables')
tq.use(schema)
schema.Item=tq.dimension()
local item=schema.Item:with_namespace(schema)
item:declare('id',tq.String,{inverse=true})
local stored=tq.catalog{schema=schema.Item,rows={{ID='a'},{ID='b'}}}
stored.ID=item.id
tables.ITEMS=stored
item:from{tables.ITEMS}
local summary=tq.Unit:with_namespace(tq.namespace('items_summary'))
summary.summary=tq.tuple{count=schema.Item:count(),label='summary'}
local output=tq.Unit:with_namespace(tq.file_namespace('output'))
output.count=summary.summary.count
return output
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name":"total on unit", "sql": sql,
                "parameters": [], "expected": [{"count": 2}]}]}),
            false
        ),
        1
    );
}

/// The fact of a union of bases is identified by its base and its key:
/// User 42 and Bot 42 are different facts for counting, comparison and
/// grouping.
#[test]
fn facts_of_different_bases_with_one_key_stay_distinct() {
    let source = r#"
local tq=require('typeql')
local schema,tables=tq.namespace('actors'),tq.namespace('actors_tables')
tq.use(schema)
schema.User=tq.dimension()
schema.Bot=tq.dimension()
schema.Deal=tq.dimension()
local user=schema.User:with_namespace(schema)
local bot=schema.Bot:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)
user:declare('id',tq.Integer,{inverse=true})
bot:declare('id',tq.Integer,{inverse=true})
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('buyer',tq.Integer)
deal:declare('human',tq.Bool)
local users=tq.catalog{schema=schema.User,rows={{ID=42}}}
users.ID=user.id
tables.USERS=users
local bots=tq.catalog{schema=schema.Bot,rows={{ID=42}}}
bots.ID=bot.id
tables.BOTS=bots
local deals=tq.catalog{schema=schema.Deal,rows={{ID=1,BUYER=42,HUMAN=true},{ID=2,BUYER=42,HUMAN=false}}}
deals.ID,deals.BUYER,deals.HUMAN=deal.id,deal.buyer,deal.human
tables.DEALS=deals
user:from{tables.USERS}
bot:from{tables.BOTS}
deal:from{tables.DEALS}
local actor=deal.human:choose(user.id:inverse(deal.buyer),bot.id:inverse(deal.buyer))
deal.actor=actor
local output=tq.Unit:with_namespace(tq.file_namespace('output'))
output.actors=deal.actor:uniq()
output.deals=schema.Deal:count()
output.users=schema.Deal:filter(deal.actor:eq(user.id:inverse(deal.buyer))):count()
return output
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name":"distinct bases", "sql": sql,
                "parameters": [], "expected": [{"actors": 2, "deals": 2, "users": 1}]}]}),
            false
        ),
        1
    );
}

/// A group metric stored with each fact is the value of that fact: read on
/// another fact (the manager's total) it is that fact's group, never the
/// stored column of the current row.
#[test]
fn a_stored_group_metric_read_through_a_reference_is_the_referenced_facts() {
    let source = r#"
local tq=require('typeql')
local schema,tables=tq.namespace('stored_totals'),tq.namespace('stored_totals_tables')
tq.use(schema)
schema.User=tq.dimension()
schema.Deal=tq.dimension()
local user=schema.User:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)
user:declare('id',tq.Integer,{inverse=true})
user:declare('manager',schema.User|nil)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('buyer',schema.User)
deal:declare('amount',tq.Number)
user.total=deal.amount:sum{by=deal.buyer}
local users=schema.User:materialized_as{database='main',table='users'}
users.ID=user.id
users.MANAGER=user.manager.id
users.TOTAL=user.total
tables.USERS=users
local deals=schema.Deal:materialized_as{database='main',table='deals'}
deals.ID=deal.id
deals.BUYER=deal.buyer.id
deals.AMOUNT=deal.amount
tables.DEALS=deals
user:from{tables.USERS}
deal:from{tables.DEALS}
local out=schema.User:with_namespace(tq.file_namespace('out'))
out.id=user.id
out.manager_total=user.manager.total
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [
                {"database":"main","name":"users","fields":[{"name":"ID","kind":"number"},{"name":"MANAGER","kind":"number"},{"name":"TOTAL","kind":"number"}],
                 "rows":[{"ID":1,"MANAGER":2,"TOTAL":10},{"ID":2,"MANAGER":null,"TOTAL":5}]},
                {"database":"main","name":"deals","fields":[{"name":"ID","kind":"number"},{"name":"BUYER","kind":"number"},{"name":"AMOUNT","kind":"number"}],
                 "rows":[{"ID":1,"BUYER":1,"AMOUNT":10},{"ID":2,"BUYER":2,"AMOUNT":5}]}],
             "queries": [{"name":"manager total", "sql": sql, "parameters": [],
                "expected": [{"id":1,"manager_total":5},{"id":2,"manager_total":null}]}]}),
            false
        ),
        1
    );
}

/// Facts of two bases with equal identities are two groups: grouping by a
/// reference to `User 42 | Bot 42` keeps them apart.
#[test]
fn groups_by_a_reference_keep_facts_of_different_bases_with_one_key_apart() {
    let model = Model::new(&[(
        "demo/model.lua",
        &actor_groups("tq.Integer", "{ID=42}", "deal.buyer"),
    )]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name":"two groups", "sql": sql,
                "parameters": [], "expected": [{"actor": 42, "deals": 1}, {"actor": 42, "deals": 1}]}]}),
            false
        ),
        1
    );
}

/// Groups of facts whose bases carry identities of different kinds (User 42
/// and Bot '42'): the key of a group is its base and a payload column per
/// kind, so the groups are never merged by a common carrier. The shown
/// identities are text (semantics §7.8).
#[test]
fn groups_by_a_reference_to_identities_of_different_kinds_are_not_merged() {
    let model = Model::new(&[(
        "demo/model.lua",
        &actor_groups("tq.String", "{ID='42'}", "deal.bot_key"),
    )]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name":"two groups of two kinds", "sql": sql,
                "parameters": [], "expected": [{"actor": "42", "deals": 1}, {"actor": "42", "deals": 1}]}]}),
            false
        ),
        1
    );
}

fn actor_groups(bot_id: &str, bot_row: &str, bot_key: &str) -> String {
    format!(
        r#"
local tq=require('typeql')
local schema,tables=tq.namespace('actors'),tq.namespace('actors_tables')
schema.User=tq.dimension()
schema.Bot=tq.dimension()
schema.Deal=tq.dimension()
local user=schema.User:with_namespace(schema)
local bot=schema.Bot:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)
user:declare('id',tq.Integer,{{inverse=true}})
bot:declare('id',{bot_id},{{inverse=true}})
deal:declare('id',tq.Integer,{{inverse=true}})
deal:declare('buyer',tq.Integer)
deal:declare('bot_key',tq.String)
deal:declare('human',tq.Bool)
local users=tq.catalog{{schema=schema.User,rows={{{{ID=42}}}}}}
users.ID=user.id
tables.USERS=users
local bots=tq.catalog{{schema=schema.Bot,rows={{{bot_row}}}}}
bots.ID=bot.id
tables.BOTS=bots
local deals=tq.catalog{{schema=schema.Deal,rows={{{{ID=1,BUYER=42,BOT_KEY='42',HUMAN=true}},{{ID=2,BUYER=42,BOT_KEY='42',HUMAN=false}}}}}}
deals.ID,deals.BUYER,deals.BOT_KEY,deals.HUMAN=deal.id,deal.buyer,deal.bot_key,deal.human
tables.DEALS=deals
user:from{{tables.USERS}}
bot:from{{tables.BOTS}}
deal:from{{tables.DEALS}}
local actor=deal.human:choose(user.id:inverse(deal.buyer),bot.id:inverse({bot_key}))
local groups=actor:image{{'actor'}}
groups.deals=schema.Deal:count{{by=actor}}
return groups
"#
    )
}

#[test]
fn an_image_of_found_facts_has_no_group_for_a_dangling_reference() {
    // `id⁻¹(uid)` of a uid without a user is null, and an image enumerates
    // only non-null facts: the dangling deal forms no group (semantics §6).
    let source = r#"
local tq=require('typeql')
local schema,tables=tq.namespace('dangling'),tq.namespace('dangling_tables')
tq.use(schema)
schema.User=tq.dimension()
schema.Deal=tq.dimension()
local user=schema.User:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)
user:declare('id',tq.Integer,{inverse=true})
user:declare('name',tq.String)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('uid',tq.Integer)
local users=tq.catalog{schema=schema.User,rows={{ID=1,NAME='ann'}}}
users.ID,users.NAME=user.id,user.name
tables.USERS=users
local deals=tq.catalog{schema=schema.Deal,rows={{ID=1,UID=1},{ID=2,UID=1},{ID=3,UID=9}}}
deals.ID,deals.UID=deal.id,deal.uid
tables.DEALS=deals
user:from{tables.USERS}
deal:from{tables.DEALS}
local buyer=user.id:inverse(deal.uid)
local buyers=buyer:image{'buyer'}
buyers.deals=schema.Deal:count{by=buyer}
buyers.name=buyers.buyer.name
return buyers
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name":"dangling reference", "sql": sql,
                "parameters": [], "expected": [{"buyer": 1, "deals": 2, "id": 1, "name": "ann"}]}]}),
            false
        ),
        1
    );
}

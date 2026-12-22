//! Storage requirements and automatic source discovery. References use the
//! target's published tables. Multiple requirements on one set are independent.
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
            "schema.Event:filter(event.id.key.route:eq(\"d\"):and_(event.at:gte(cutoff)))",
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
schema.Ref = tq.dimension{key=tq.Integer}
local ref = schema.Ref:with_namespace(schema)

ref:declare("native", tq.Integer | nil)
local refs = table_for(schema.Ref, "REF", {
  {ID = 1, NATIVE = 2}, {ID = 2, NATIVE = 99}, {ID = 3}, {ID = 4, NATIVE = 1},
})
refs.ID, refs.NATIVE = ref.id.key[1], ref.native
tables.REF = refs
ref:require_storage{from={tables.REF}}
local key = tq.tuple{route = ref.id.key[1]:literal("d", tq.String), native = ref.native}
local view = schema.Ref:with_namespace(tq.file_namespace("output"))
view.input = ref.id.key[1]
view.value = event.id.key:inverse(key):with_namespace(schema).usd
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

local data = tq.namespace('data')
tq.use(data)
tq.set_default_namespace(data)
data.Event = tq.dimension{key=tq.Integer}
local Event = data.Event

Event:declare('amount', tq.Integer)
local table = Event:materialized_as{database = 'fixture', table = 'events'}
table.ID = table.id.key[1]
table.AMOUNT = table.amount
data.Events = table
Event:require_storage{from={data.Events}}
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
fn filtered_metric_chain_keeps_its_values_after_projection() {
    let source = FILTERED_CHAIN;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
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
fn nested_reference_reads_the_metric_through_one_join() {
    let source = FILTERED_CHAIN
        .replace(
            "Event:declare('amount', tq.Integer)",
            "Event:declare('amount', tq.Integer)\nEvent:declare('previous', Event | nil)",
        )
        .replace(
            "table.AMOUNT = table.amount",
            "table.AMOUNT = table.amount\ntable.PREVIOUS_ID = table.previous.id.key[1]",
        )
        .replace(
            "return out",
            "out.previous_value = Event.previous.phase_10\nreturn out",
        );
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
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
            // An earlier item of the same select list (lateral alias).
            Expr::Identifier(name) => Some(("", &name.value)),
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
    fn present(expression: &Expr) -> Option<(&str, &str)> {
        match expression {
            Expr::Nested(inner) => present(inner),
            Expr::IsNotNull(payload) => column(payload),
            _ => None,
        }
    }
    let statements = Parser::parse_sql(&SnowflakeDialect {}, sql).unwrap();
    for parameter in [":native_key", ":numeric_key"] {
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
            // A non-null typed leaf is its own witness of the kind. The
            // presence test is any earlier conjunct of the same conjunction.
            fn conjuncts<'a>(expression: &'a Expr, out: &mut Vec<&'a Expr>) {
                match expression {
                    Expr::Nested(inner) => conjuncts(inner, out),
                    Expr::BinaryOp { left, op: BinaryOperator::And, right } => {
                        conjuncts(left, out);
                        conjuncts(right, out);
                    }
                    other => out.push(other),
                }
            }
            let mut earlier = Vec::new();
            conjuncts(left, &mut earlier);
            if let Some((payload, bind)) = equality(right) {
                if earlier.iter().any(|left| present(left).is_some_and(|present| column(payload) == Some(present)))
                    && matches!(bind, Expr::Value(value)
                        if matches!(&value.value, SqlValue::Placeholder(value) if value == parameter))
                {
                    guarded += 1;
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

/// Deals and users in one file; `FROM` holds optional storage requirements.
const DEALS: &str = r#"

local s=tq.namespace('s')
tq.use(s)
s.User=tq.dimension{key=tq.Integer}
s.Deal=tq.dimension{key=tq.Integer}
local User,Deal=s.User,s.Deal
local user=User:with_namespace(s)
user.identifier=user.id.key[1]
user:declare('uid',tq.String,{inverse=true})
user:declare('country',tq.String|nil)
local deal=Deal:with_namespace(s)
deal.identifier=deal.id.key[1]
deal:declare('amount',tq.Number)
deal:declare('buyer',User|nil)
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id.key[1]
u.UID=u.uid
u.COUNTRY=u.country
dwh.USERS=u
local t=Deal:materialized_as{database='dwh',table='DEALS'}
t.DEAL_ID=t.id.key[1]
t.AMOUNT=t.amount
t.BUYER_ID=t.buyer.id.key[1]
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
fn a_reference_uses_its_targets_table_without_a_storage_requirement() {
    let model = deals("");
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
fn a_reference_to_a_set_without_a_published_table_is_an_error() {
    let source = DEALS
        .replace("dwh.USERS=u", "")
        .replace("FROM", "Deal:require_storage{from={dwh.DEALS}}");
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(
        &model.rebuild(),
        &["Deal.buyer: у User нет физической реализации"],
    );
}

#[test]
fn a_narrower_requirement_neither_hides_nor_supplies_the_stored_key() {
    let source = DEALS.replace(
        "FROM",
        "User:with_namespace(s:only{'uid','country'}):require_storage{from={dwh.USERS}}\nDeal:require_storage{from={dwh.DEALS}}",
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    assert!(compile(&model).contains("USER_ID"));
    let model = Model::new(&[("demo/model.lua", &source.replace("u.USER_ID=u.id.key[1]", ""))]);
    assert_errors(
        &model.rebuild(),
        &["User.id.key: ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой",
          "Deal.buyer: физическая реализация User не восстанавливает User.id.key"],
    );
}

#[test]
fn a_table_of_another_set_in_from_is_an_error() {
    let model = deals(
        "User:require_storage{from={dwh.USERS}}\nDeal:require_storage{from={dwh.DEALS, dwh.USERS}}",
    );
    assert_errors(
        &model.rebuild(),
        &["Deal: from перечисляет только таблицы Deal и его частей; dwh.USERS хранит User"],
    );
}

#[test]
fn a_set_accepts_repeated_and_overlapping_requirements() {
    let original = deals("");
    let sql = compile(&original);
    for extra in [
        "Deal:with_namespace(s:only{'identifier','amount'}):require_storage{from={dwh.DEALS}}",
        "Deal:require_storage{from={dwh.DEALS}}",
    ] {
        let model = deals(&format!(
            "Deal:require_storage{{from={{dwh.DEALS}}}}\n{extra}"
        ));
        assert_errors(&model.rebuild(), &[]);
        assert_eq!(compile(&model), sql);
    }
}

/// `Deal.buyer` and `User.last_deal` refer to each other; both keys are
/// stored directly, so each set needs only the other's key.
#[test]
fn mutual_references_with_directly_stored_keys_build() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local s=tq.namespace('s')
tq.use(s)
s.User=tq.dimension{key=tq.Integer}
s.Deal=tq.dimension{key=tq.Integer}
local User,Deal=s.User,s.Deal

User:with_namespace(s):declare('last_deal',Deal|nil)

Deal:with_namespace(s):declare('buyer',User|nil)
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id.key[1]
u.LAST_DEAL_ID=u.last_deal.id.key[1]
dwh.USERS=u
local t=Deal:materialized_as{database='dwh',table='DEALS'}
t.DEAL_ID=t.id.key[1]
t.BUYER_ID=t.buyer.id.key[1]
dwh.DEALS=t
User:require_storage{from={dwh.USERS}}
Deal:require_storage{from={dwh.DEALS}}
local shown=tq.file_namespace('shown')
local view=User:with_namespace(shown)
view.identifier=User.id.key[1]
view.last_buyer=User.last_deal.buyer.id.key[1]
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
            {"identifier":1,"last_buyer":2},{"identifier":2,"last_buyer":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// The key of `A` is its reference to `B` and the key of `B` is its
/// reference to `A`: each lookup needs the other's key through itself. The
/// check terminates and lists the links.
#[test]
fn a_cycle_of_keys_through_references_is_an_error_listing_its_links() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local s=tq.namespace('s')
tq.use(s)
s.A=tq.dimension{key=tq.Integer}
s.B=tq.dimension{key=tq.Integer}
local A,B=s.A,s.B
A:with_namespace(s):declare('b',B,{inverse=true})
B:with_namespace(s):declare('a',A,{inverse=true})
local dwh=tq.namespace('dwh')
local ta=A:materialized_as{database='dwh',table='TA'}
ta.K=ta.id.key[1]
ta.BA=ta.b.a
dwh.TA=ta
local tb=B:materialized_as{database='dwh',table='TB'}
tb.K=tb.id.key[1]
tb.AB=tb.a.b
dwh.TB=tb
A:require_storage{from={dwh.TA}}
B:require_storage{from={dwh.TB}}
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
/// through the published parts of `Purchase`.
#[test]
fn a_reference_to_a_set_assembled_from_parts_reads_its_tables() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local s=tq.namespace('s')
tq.use(s)
s.Purchase=tq.dimension{key=tq.String}
s.Refund=tq.dimension{key=tq.String}
local Purchase,Refund=s.Purchase,s.Refund
local purchase=Purchase:with_namespace(s)

purchase:declare('method',tq.value(tq.String,'card')|tq.value(tq.String,'cash'))

Refund:with_namespace(s):declare('purchase',Purchase|nil)
local dwh=tq.namespace('dwh')
local c=Purchase:filter(Purchase.method:eq('card')):materialized_as{database='dwh',table='CARD'}
c.ID=c.id.key[1]
dwh.CARD=c
local h=Purchase:filter(Purchase.method:eq('cash')):materialized_as{database='dwh',table='CASH'}
h.ID=h.id.key[1]
dwh.CASH=h
local r=Refund:materialized_as{database='dwh',table='REFUNDS'}
r.ID=r.id.key[1]
r.PURCHASE_ID=r.purchase.id.key[1]
dwh.REFUNDS=r
Purchase:require_storage{from={dwh.CARD, dwh.CASH}}
Refund:require_storage{from={dwh.REFUNDS}}
local shown=tq.file_namespace('shown')
local view=Refund:with_namespace(shown)
view.identifier=Refund.id.key[1]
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
            {"identifier":"r1","method":"cash"},{"identifier":"r2","method":"card"},{"identifier":"r3","method":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Users stored in USERS, PROFILES (both of every user) and EMAILS (only
/// users with an email). `TABLES` adds columns, `FROM` is the list.
const USERS: &str = r#"

local s=tq.namespace('s')
tq.use(s)
s.User=tq.dimension{key=tq.Integer}
local User=s.User
local user=User:with_namespace(s)
user.identifier=user.id.key[1]
user:declare('country',tq.String|nil)
user:declare('birthday',tq.String|nil)
user:declare('email',tq.String|nil)
user:declare('verified',tq.Bool|nil)
local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id.key[1]
u.COUNTRY=u.country
dwh.USERS=u
local p=User:materialized_as{database='dwh',table='PROFILES'}
p.USER_ID=p.id.key[1]
p.BIRTHDAY=p.birthday
@PROFILES@
dwh.PROFILES=p
local e=User:filter(User.email:is_not(nil)):materialized_as{database='dwh',table='EMAILS'}
e.USER_ID=e.id.key[1]
e.EMAIL=e.email
@EMAILS@
dwh.EMAILS=e
local x=User:materialized_as{database='dwh',table='EXTRA'}
x.USER_ID=x.id.key[1]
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
        "User:require_storage{from={dwh.USERS, dwh.PROFILES, dwh.EMAILS, dwh.EXTRA}}",
    );
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = users_fixture(
        &compile(&model),
        json!([
            {"identifier":1,"country":"ru","birthday":"0101","email":null,"verified":true},
            {"identifier":2,"country":"us","birthday":"0229","email":"b@x","verified":false}]),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// A property stored in two tables of the whole set has a recipe in each
/// (semantics §5.4.2); both tables enumerate the users. Reading the
/// properties one table stores reads it alone, without a join.
#[test]
fn a_property_stored_in_two_tables_of_a_set_has_a_recipe_in_each() {
    let profiles_country = "p.COUNTRY=p.country";
    let view = "s:only{'identifier','country','birthday'}";
    let model = Model::new(&[(
        "demo/model.lua",
        &USERS
            .replace("@PROFILES@", profiles_country)
            .replace("dwh.EXTRA=x", "")
            .replace("@EMAILS@", "")
            .replace("@FROM@", &format!("User:with_namespace({view}):require_storage{{from={{dwh.USERS, dwh.PROFILES}}}}"))
            .replace("return User:with_namespace(s)", &format!("return User:with_namespace({view})")),
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let output = model.command(&["schema"]);
    let tables: Value = serde_json::from_slice(&output.stdout).unwrap();
    let users = tables
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["table"] == "USERS")
        .expect("the USERS table");
    let recovery = &users["recoveries"][0];
    assert_eq!(recovery["enumerators"], json!(["dwh.PROFILES", "dwh.USERS"]));
    let country = recovery["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|field| field["field"] == "country")
        .map(|field| field["source"].clone())
        .collect::<Vec<_>>();
    assert_eq!(country, vec![json!("dwh.PROFILES"), json!("dwh.USERS")]);
    // The first enumerator by name stores every shown property: one read.
    let sql = compile(&model);
    assert_eq!(table_reads(&sql).len(), 1, "{sql}");
    let fixture = json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"COUNTRY","kind":"string"}],
         "rows":[{"USER_ID":1,"COUNTRY":"ru"},{"USER_ID":2,"COUNTRY":null}]},
        {"database":"dwh","name":"PROFILES","fields":[{"name":"USER_ID","kind":"number"},
         {"name":"BIRTHDAY","kind":"string"},{"name":"COUNTRY","kind":"string"}],
         "rows":[{"USER_ID":2,"BIRTHDAY":"0229","COUNTRY":null},
                 {"USER_ID":1,"BIRTHDAY":"0101","COUNTRY":"ru"}]}],
        "queries":[{"name":"users","sql":sql,"parameters":[],"expected":[
            {"identifier":1,"country":"ru","birthday":"0101"},
            {"identifier":2,"country":null,"birthday":"0229"}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn a_property_of_a_part_must_follow_from_its_filter_outside_the_part() {
    let model = users(
        "",
        "e.VERIFIED=e.verified",
        "User:with_namespace(s:only{'identifier','email','verified'}):require_storage{from={dwh.USERS, dwh.EMAILS}}",
    );
    assert_errors(
        &model.rebuild(),
        &[
            "User.verified: таблица dwh.EMAILS хранит только факты User, где email:is_not(nil); для остальных фактов значение не следует из фильтра",
        ],
    );
}

const CONDITIONAL_PARTS: &str = r#"
local s=tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
s.D=tq.dimension{key=tq.Integer}
local D=s.D
D.identifier=D.id.key[1]
D:declare('v',tq.Integer)
local p=D.v:gte(2)
D:declare('f',tq.Number|nil,{when=p})
local dwh=tq.namespace('dwh')
local a=D:materialized_as{database='db',table='A'}
a.ID=a.id.key[1]
a.V=a.v
dwh.A=a
local b=D:filter(p):materialized_as{database='db',table='B'}
b.ID=b.id.key[1]
b.F=b.f
dwh.B=b
local view=D:with_namespace(s:only{'identifier','v','f'})
view:require_storage{from={dwh.A,dwh.B}}
return view
"#;

#[test]
fn conditional_recovery_joins_the_part_covering_when_even_for_a_nullable_property() {
    let model = Model::new(&[("demo/model.lua", CONDITIONAL_PARTS)]);
    assert_errors(&model.rebuild(), &[]);
    let fixture = json!({"tables":[
        {"database":"db","name":"A","fields":[{"name":"ID","kind":"integer"},
            {"name":"V","kind":"integer"}],
            "rows":[{"ID":1,"V":1},{"ID":2,"V":2},{"ID":3,"V":3}]},
        {"database":"db","name":"B","fields":[{"name":"ID","kind":"integer"},
            {"name":"F","kind":"number"}],"rows":[{"ID":2,"F":0},{"ID":3,"F":null}]}],
        "queries":[{"name":"left join","sql":compile(&model),"parameters":[],
            "expected":[{"identifier":1,"v":1,"f":null},{"identifier":2,"v":2,"f":0},{"identifier":3,"v":3,"f":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    // Implication on ordered tests, including NULL on the rejected side.
    let wider = CONDITIONAL_PARTS
        .replace("'v',tq.Integer", "'v',tq.Integer|nil")
        .replace("D:filter(p)", "D:filter(D.v:gte(1))");
    assert_errors(&Model::new(&[("demo/model.lua", &wider)]).rebuild(), &[]);
}

fn singleton_part() -> String {
    CONDITIONAL_PARTS
        .replace("tq.Number|nil", "tq.Number & tq.value(tq.Number,7)")
        .replace("b.F=b.f", "")
}

#[test]
fn conditional_recovery_lifts_a_singleton_only_on_present_rows_of_a_left_join() {
    let source = singleton_part();
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let fixture = json!({"tables":[
        {"database":"db","name":"A","fields":[{"name":"ID","kind":"integer"},
            {"name":"V","kind":"integer"}],"rows":[{"ID":1,"V":1},{"ID":2,"V":2}]},
        {"database":"db","name":"B","fields":[{"name":"ID","kind":"integer"}],
            "rows":[{"ID":2}]}],
        "queries":[{"name":"constant on part","sql":compile(&model),"parameters":[],
            "expected":[{"identifier":1,"v":1,"f":null},{"identifier":2,"v":2,"f":7}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn conditional_recovery_matches_the_joined_row_when_the_filter_fixes_its_identity() {
    let source = singleton_part()
        .replace("D.v:gte(2)", "D.id.key[1]:is(1)")
        .replace("table='B'", "table='B',key={'V'}")
        .replace("b.ID=b.id.key[1]", "b.V=b.v");
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let fixture = json!({"tables":[
        {"database":"db","name":"A","fields":[{"name":"ID","kind":"integer"},
            {"name":"V","kind":"integer"}],"rows":[{"ID":1,"V":10},{"ID":2,"V":20}]},
        {"database":"db","name":"B","fields":[{"name":"V","kind":"integer"}],
            "rows":[{"V":10}]}],
        "queries":[{"name":"constant identity","sql":compile(&model),"parameters":[],
            "expected":[{"identifier":1,"v":10,"f":7},{"identifier":2,"v":20,"f":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn conditional_recovery_requires_a_matching_row_even_for_a_singleton_key_type() {
    let source = singleton_part().replace(
        "key=tq.Integer",
        "key=tq.Integer & tq.value(tq.Integer,1)",
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let fixture = json!({"tables":[
        {"database":"db","name":"A","fields":[{"name":"ID","kind":"integer"},
            {"name":"V","kind":"integer"}],"rows":[{"ID":1,"V":1}]},
        {"database":"db","name":"B","fields":[{"name":"ID","kind":"integer"}],"rows":[]}],
        "queries":[{"name":"empty part","sql":compile(&model),"parameters":[],
            "expected":[{"identifier":1,"v":1,"f":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn conditional_recovery_guards_the_part_but_evaluates_missing_optional_rows() {
    let part = CONDITIONAL_PARTS
        .replace(
            "b.ID=b.id.key[1]",
            "local row=b:row{ID=tq.Integer,F=tq.Number|nil}\nb.ID=b.id.key[1]",
        )
        .replace("b.F=b.f", "b[row.F:coalesce(0)]=b.f");
    let optional = part
        .replace(",{when=p}", "")
        .replace("D:filter(p)", "D")
        .replace("table='B'", "table='B',optional=true");
    for (source, missing) in [(&part, Value::Null), (&optional, json!(0))] {
        let model = Model::new(&[("demo/model.lua", source)]);
        assert_errors(&model.rebuild(), &[]);
        let fixture = json!({"tables":[
            {"database":"db","name":"A","fields":[{"name":"ID","kind":"integer"},
                {"name":"V","kind":"integer"}],"rows":[{"ID":1,"V":1},{"ID":2,"V":2}]},
            {"database":"db","name":"B","fields":[{"name":"ID","kind":"integer"},
                {"name":"F","kind":"number"}],"rows":[{"ID":2,"F":null}]}],
            "queries":[{"name":"coalesce","sql":compile(&model),"parameters":[],
                "expected":[{"identifier":1,"v":1,"f":missing},{"identifier":2,"v":2,"f":0}]}]});
        assert_eq!(sql_execution::check(&fixture, false), 1);
    }
}

#[test]
fn conditional_recovery_requires_coverage_on_the_same_fact() {
    for filter in [
        "D.v:gte(3)",
        "D.parent.v:gte(2)",
        "D:filter(D.id.key[1]:gt(99)).v:gte(2)",
    ] {
        let source = CONDITIONAL_PARTS
            .replace("local p=", "D:declare('parent',D|nil)\nlocal p=")
            .replace("D:filter(p)", &format!("D:filter({filter})"));
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        assert!(
            messages(&report["errors"]).any(|message| message.starts_with("D.f:")
                && message.contains("для остальных фактов значение не следует из фильтра")),
            "{filter}: {report}"
        );
    }
}

#[test]
fn conditional_recovery_uses_exact_null_without_a_column_in_a_partition() {
    let source = CONDITIONAL_PARTS
        .replace("D.v:gte(2)", "D.v:is_not(1)")
        .replace("a=D:materialized", "a=D:filter(D.v:is(1)):materialized")
        .replace("a.V=a.v", "")
        .replace("b.F=b.f", "b.V=b.v\nb.F=b.f");
    let model = Model::new(&[("demo/model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let fixture = json!({"tables":[
        {"database":"db","name":"A","fields":[{"name":"ID","kind":"integer"}],
            "rows":[{"ID":1}]},
        {"database":"db","name":"B","fields":[{"name":"ID","kind":"integer"},
            {"name":"V","kind":"integer"},{"name":"F","kind":"number"}],
            "rows":[{"ID":2,"V":2,"F":12},{"ID":3,"V":3,"F":null}]}],
        "queries":[{"name":"parts","sql":compile(&model),"parameters":[],
            "expected":[{"identifier":1,"v":1,"f":null},{"identifier":2,"v":2,"f":12},{"identifier":3,"v":3,"f":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);

    // The first part must store f if it can apply on v=1.
    let missing = source.replace("when=p", "when=D.v:is_not(2)");
    assert_errors(
        &Model::new(&[("demo/model.lua", &missing)]).rebuild(),
        &["D.f: ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой"],
    );
    // Reading v on a strict subset drops some v=1 facts.
    let partial = source.replace("D.v:is(1)", "D:filter(D.id.key[1]:gt(99)).v:is(1)");
    let report = Model::new(&[("demo/model.lua", &partial)]).rebuild();
    assert!(
        messages(&report["errors"]).any(|message| message.starts_with("D: не доказано, что части")),
        "{report}"
    );
}

/// Review 8, step 1.1: a chain of filters of the stored set, and a chain of
/// `rows:filter` in `t:with_inverse`, are the conjunction of all filters.
#[test]
fn a_chain_of_filters_is_one_conjunctive_row_condition() {
    const P: &str = r#"

local s=tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local function L(v) return tq.value(tq.String,v) end
s.P=tq.dimension{key=tq.Integer}
local P=s.P
P.identifier=P.id.key[1]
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
                "expected":[{"identifier":1,"m":"a","amount":5}]}]})
    };
    let stored_set = Model::new(&[(
        "demo/model.lua",
        &P.replace(
            "TABLE",
            "s.Pos=P:filter(P.m:eq('a')):filter(P.amount:gt(0))\nlocal a=s.Pos:materialized_as{database='db',table='A'}\na.ID=a.id.key[1] a.AMOUNT=a.amount a.M=a.m dwh.A=a\ns.Pos:require_storage{from={dwh.A}}",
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
            "local a=P:materialized_as{database='db',table='A'}\na.ID=a.id.key[1] a.AMOUNT=a.amount a.M=a.m\na:with_inverse(function(rows) return rows:filter(rows.M:eq('a')):filter(rows.AMOUNT:gt(0)) end)\ndwh.A=a\nP:require_storage{from={dwh.A}}",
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

local s=tq.namespace('s')
tq.use(s)
s.P=tq.dimension{{key=tq.Integer}}
local P=s.P

P:with_namespace(s):declare('m',tq.Integer|nil)
local dwh=tq.namespace('dwh')
local w=P:materialized_as{{database='db',table='W'}}
w.ID=w.id.key[1]
w.M=w.m
{inverse}
dwh.W=w
P:require_storage{{from={{dwh.W}}}}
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

local ev=tq.namespace('ev')
tq.use(ev)
ev.Event=tq.dimension{key=tq.Integer}
local E=ev.Event:with_namespace(ev)

E:declare('flag',tq.Bool)
E:declare('kind',tq.String)
local dwh=tq.namespace('dwh')
local Sub=ev.Event:filter(ev.Event.kind:eq('x'))
local a=Sub:filter(Sub.flag:eq(true)):materialized_as{database='dwh',table='A'}
a.ID=a.id.key[1]
a.KIND=a.kind
dwh.A=a
local b=ev.Event:filter(ev.Event.flag:eq(false)):materialized_as{database='dwh',table='B'}
b.ID=b.id.key[1]
b.KIND=b.kind
dwh.B=b
ev.Event:require_storage{from={dwh.A, dwh.B}}
return true
"#,
    )]);
    assert_errors(
        &model.rebuild(),
        &["Event: не доказано, что части dwh.A и dwh.B не пересекаются"],
    );
}

const BUYERS: &str = r#"

local d=tq.namespace('d')
tq.use(d)
d.User=tq.dimension{key=tq.Integer}; d.Bot=tq.dimension{key=tq.Integer}; d.Admin=tq.dimension{key=tq.Integer}; d.Deal=tq.dimension{key=tq.Integer}
d.User:with_namespace(d).uid=d.User.id.key[1]
d.Bot:with_namespace(d).bid=d.Bot.id.key[1]
d.Admin:with_namespace(d).aid=d.Admin.id.key[1]
local deal=d.Deal:with_namespace(d)

deal:declare('buyer',BUYER)
local dwh=tq.namespace('dwh')
local u=d.User:materialized_as{database='dwh',table='USERS'}; u.ID=u.id.key[1]; dwh.USERS=u
local b=d.Bot:materialized_as{database='dwh',table='BOTS'}; b.ID=b.id.key[1]; dwh.BOTS=b
local a=d.Admin:materialized_as{database='dwh',table='ADMINS'}; a.ID=a.id.key[1]; dwh.ADMINS=a
d.User:require_storage{from={dwh.USERS}}
d.Bot:require_storage{from={dwh.BOTS}}
d.Admin:require_storage{from={dwh.ADMINS}}
local t=d.Deal:materialized_as{database='dwh',table='DEALS'}
local buyer=d.Deal.buyer
t.DEAL_ID=t.id.key[1]
COLUMNS
dwh.DEALS=t
d.Deal:require_storage{from={dwh.DEALS}}
local shown=tq.file_namespace('shown')
local view=d.Deal:with_namespace(shown)
view.identifier=d.Deal.id.key[1]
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
            {"identifier":1,"user":true,"bot":false},{"identifier":2,"user":false,"bot":true}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Review 8, step 1.3: parts split by `1` and `1.0` overlap.
#[test]
fn rule_seven_compares_part_literals_by_value() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local s=tq.namespace('s')
tq.use(s)
s.P=tq.dimension{key=tq.Integer}
local P=s.P

P:with_namespace(s):declare('n',tq.Number)
local dwh=tq.namespace('dwh')
local a=P:filter(P.n:eq(1)):materialized_as{database='db',table='A'}; a.ID=a.id.key[1]; dwh.A=a
local b=P:filter(P.n:eq(1.0)):materialized_as{database='db',table='B'}; b.ID=b.id.key[1]; dwh.B=b
P:require_storage{from={dwh.A, dwh.B}}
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
    let model =
        deals("User:require_storage{from={dwh.USERS}}\nDeal:require_storage{from={dwh.DEALS}}");
    let swapped = Model::new(&[(
        "demo/model.lua",
        &DEALS
            .replace(
                "FROM",
                "User:require_storage{from={dwh.USERS}}\nDeal:require_storage{from={dwh.DEALS}}",
            )
            .replace(
                "t.BUYER_ID=t.buyer.id.key[1]",
                "t.A_COUNTRY=t.buyer.country\nt.BUYER_ID=t.buyer.id.key[1]",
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

local s=tq.namespace('s')
tq.use(s)
s.W=tq.dimension{key=tq.Integer}
local W=s.W
W:with_namespace(s).identifier=W:with_namespace(s).id.key[1]
W:with_namespace(s):declare('k',tq.String)
s.Part=W:filter(W.k:eq('x'))
local dwh=tq.namespace('dwh')
local t=s.Part:materialized_as{database='db',table='W'}
t.ID=t.id.key[1]
dwh.T=t
s.Part:require_storage{from={dwh.T}}
return s.Part
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[{"database":"db","name":"W","fields":[{"name":"ID","kind":"number"}],
        "rows":[{"ID":1}]}],
        "queries":[{"name":"part","sql":compile(&model),"parameters":[],"expected":[{"identifier":1,"k":"x"}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Review 8, step 1.8: `t.name` reads the metric of the stored set, never a
/// column of the table with that name.
#[test]
fn a_column_never_shadows_the_metric_read_through_the_table() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local s=tq.namespace('s')
tq.use(s)
s.Deal=tq.dimension{key=tq.Integer}
local Deal=s.Deal
Deal:with_namespace(s).identifier=Deal:with_namespace(s).id.key[1]
Deal:with_namespace(s):declare('amount',tq.Number)
Deal:with_namespace(s):declare('qty',tq.Integer)
local dwh=tq.namespace('dwh')
local t=Deal:materialized_as{database='dwh',table='DEALS'}
t.ID=t.id.key[1]
t.amount=t.qty
t.AMT=t.amount
dwh.DEALS=t
Deal:require_storage{from={dwh.DEALS}}
return Deal
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[{"database":"dwh","name":"DEALS","fields":[{"name":"ID","kind":"number"},
        {"name":"amount","kind":"number"},{"name":"AMT","kind":"number"}],
        "rows":[{"ID":1,"amount":3,"AMT":9.5}]}],
        "queries":[{"name":"columns","sql":compile(&model),"parameters":[],
            "expected":[{"identifier":1,"amount":9.5,"qty":3}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// Review 8, step 1.9: catalog literals are static; a repeated value of an
/// `inverse = true` metric is an error.
#[test]
fn a_catalog_repeating_an_inverse_value_is_an_error() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local kinds=tq.namespace('kinds')
tq.use(kinds)
kinds.Kind=tq.dimension{key=tq.String}
local K=kinds.Kind:with_namespace(kinds)

K:declare('title',tq.String)
local dwh=tq.namespace('dwh')
local c=tq.catalog{schema=kinds.Kind,rows={{ID='w',TITLE='a'},{ID='w',TITLE='b'}}}
c.ID=c.id.key[1] c.TITLE=c.title
dwh.KINDS=c
kinds.Kind:require_storage{from={dwh.KINDS}}
return true
"#,
    )]);
    assert_errors(
        &model.rebuild(),
        &[
            "значение \"w\" колонки ID повторяется в записях каталога, а Kind.id.key объявлена inverse = true",
        ],
    );
}

/// Review 8, step 3.2: the identity among several injective metrics depends
/// only on cells; reordering their declarations keeps it warm and cold.
#[test]
fn the_identity_does_not_depend_on_the_declaration_order() {
    const USERS: &str = r#"

local deals=tq.namespace('deals')
tq.use(deals)
deals.User=tq.dimension{key=tq.Integer}
local user=deals.User:with_namespace(deals)
FIRST
SECOND
local dwh=tq.namespace('dwh')
local u=deals.User:materialized_as{database='dwh',table='USERS'}
u.K=u.id.key[1]
u.A=u.identifier
u.B=u.uid
dwh.USERS=u
deals.User:require_storage{from={dwh.USERS}}
return true
"#;
    let uid = "user:declare('uid',tq.String,{inverse=true})";
    let id = "user:declare('identifier',tq.Integer,{inverse=true})";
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
    assert!(before == "id.key" || before == "identifier" || before == "uid", "{before}");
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

local s=tq.namespace('s')
tq.use(s)
s.Deal=tq.dimension{{key=tq.Integer}}
local Deal=s.Deal

Deal:with_namespace(s):declare('amount',tq.Number)
local dwh=tq.namespace('dwh')
local t=Deal:materialized_as{{database='dwh',table='DEALS'}}
t.ID=t.id.key[1]
t.X=t.amount{chain}
dwh.DEALS=t
Deal:require_storage{{from={{dwh.DEALS}}}}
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

local s=tq.namespace('s')
tq.use(s)
s.Sensor=tq.dimension{key=tq.String}
local Sensor=s.Sensor

Sensor:with_namespace(s):declare('stored_score',tq.Number|nil)
local offset=tq.Number:parameter('score_offset','Offset for the stored sensor score')
local dwh=tq.namespace('dwh')
local t=Sensor:materialized_as{database='dwh',table='SENSORS'}
t.ID=t.id.key[1]
t.SCORE=t.stored_score+offset
dwh.SENSORS=t
Sensor:require_storage{from={dwh.SENSORS}}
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

local s=tq.namespace('s')
tq.use(s)
s.Deal=tq.dimension{{key=tq.Integer}}
local Deal=s.Deal

Deal:with_namespace(s):declare('amount',tq.Number)
local dwh=tq.namespace('dwh')
local t=Deal:materialized_as{{database='dwh',table='DEALS'}}
t.ID=t.id.key[1]
t.X={column}
dwh.DEALS=t
Deal:require_storage{{from={{dwh.DEALS}}}}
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

const CUBE_PROJECT: &str = r#"
local s = tq.namespace('s')
tq.use(s)
s.Deal = tq.dimension{key=tq.Integer}
local Deal = s.Deal
local d = Deal:with_namespace(s)

d:declare('country', tq.String | nil)
d:declare('amount', tq.Number)
local dwh = tq.namespace('dwh')
local t = Deal:materialized_as{database='db', table='DEALS'}
t.ID = t.id.key[1]
t.COUNTRY = t.country
t.AMOUNT = t.amount
dwh.DEALS = t
Deal:require_storage{from={dwh.DEALS}}
local report = tq.use('fixture_report').build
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
r.Cube:require_storage{from={dwh.CUBE}}
return r.Cube
"#;

const CUBE_REPORT: &str = r#"-- The fixtures choose their own axes and levels using ordinary Lua data.


tq.namespace('fixture_report').build=function(source, namespace, keys, roles, levels, measures)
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
/// the published storage of its base.
#[test]
fn a_table_of_a_union_of_bases_recovers_its_facts_through_the_branch_keys() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"

local deals=tq.namespace('deals')
tq.use(deals)
deals.User=tq.dimension{key=tq.Integer}
deals.Bot=tq.dimension{key=tq.Integer}
local User,Bot=deals.User,deals.Bot


local dwh=tq.namespace('dwh')
local u=User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id.key[1]
dwh.USERS=u
local b=Bot:materialized_as{database='dwh',table='BOTS'}
b.BOT_ID=b.id.key[1]
dwh.BOTS=b
deals.Actor=tq.one_of{User,Bot}
local Actor=deals.Actor
local out=Actor:materialized_as{database='dwh',table='ACTORS'}
out.KIND=Actor:case{{Actor:is(User),'u'},{Actor:is(Bot),'b'}}
out.ID=Actor:case{{Actor:is(User),User.id.key[1]},{Actor:is(Bot),Bot.id.key[1]}}
dwh.ACTORS=out
User:require_storage{from={dwh.USERS}}
Bot:require_storage{from={dwh.BOTS}}
Actor:require_storage{from={dwh.ACTORS}}
local shown=tq.file_namespace('shown')
local view=Actor:with_namespace(shown)
view.user=Actor:is(User)
view.number=Actor:case{{Actor:is(User),User.id.key[1]},{Actor:is(Bot),Bot.id.key[1]}}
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

local s = tq.namespace('entries')
tq.use(s)
s.Entry = tq.dimension{key=tq.Integer}
local Entry = s.Entry
local Linear = tq.product{order_id=tq.String,item_id=tq.String}
local NumKey = tq.product{source=tq.value(tq.String,'numeric'),native_id=tq.Integer}
local LineKey = tq.product{source=tq.value(tq.String,'line'),native_id=Linear}
Entry:with_namespace(s):declare('identifier', NumKey | LineKey)
local dwh = tq.namespace('dwh')
local n = Entry:filter(NUM_FILTER):materialized_as{database='db',table='NUM',key={'NATIVE_ID'}}
n.RID = n.id.key[1]
n.NATIVE_ID = n.identifier.native_id
dwh.NUM = n
local l = Entry:filter(LINE_FILTER):materialized_as{database='db',table='LINE',key={'ORDER_ID','ITEM_ID'}}
l.RID = l.id.key[1]
l.ORDER_ID = l.identifier.native_id.order_id
l.ITEM_ID = l.identifier.native_id.item_id
dwh.LINE = l
Entry:require_storage{from={dwh.NUM,dwh.LINE}}
local out = Entry:with_namespace(tq.file_namespace('out'))
out.source = Entry.identifier.source
out.order_id = Entry:case{{LINE_FILTER,Entry.identifier.native_id.order_id}}
out.item_id = Entry:case{{LINE_FILTER,Entry.identifier.native_id.item_id}}
return out
"#;
    let mut failures = Vec::new();
    for (num, line) in [
        ("Entry.identifier:is(NumKey)", "Entry.identifier:is(LineKey)"),
        (
            "Entry.identifier.source:eq('numeric')",
            "Entry.identifier.source:eq('line')",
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
                    {"database":"db","name":"NUM","fields":[{"name":"RID","kind":"integer"},{"name":"NATIVE_ID","kind":"number"}],
                     "rows":[{"RID":1,"NATIVE_ID":42}]},
                    {"database":"db","name":"LINE","fields":[{"name":"RID","kind":"integer"},{"name":"ORDER_ID","kind":"string"},{"name":"ITEM_ID","kind":"string"}],
                     "rows":[{"RID":2,"ORDER_ID":"order","ITEM_ID":"item"}]}],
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

local n = tq.namespace('guarded_lookup')
tq.use(n)
n.Entry = tq.dimension{key=tq.Integer}
local Entry = n.Entry
local numeric_key = tq.product{source=tq.value(tq.String,'number'),native_id=tq.Integer}
local text_key = tq.product{source=tq.value(tq.String,'text'),native_id=TEXT_TYPE}
Entry:with_namespace(n):declare('identifier', numeric_key | text_key)
local is_numeric = NUMERIC_TEST
n.Detail = tq.dimension{key=tq.Integer}
local Detail = n.Detail
Detail:with_namespace(n).identifier=Detail.id.key[1]
Detail:with_namespace(n):declare('label',tq.String)
local numbers = Entry:filter(Entry.identifier.source:eq('number')):materialized_as{database='db',table='NUMBERS',key={'ID'}}
numbers.RID = numbers.id.key[1]
numbers.ID = numbers.identifier.native_id
n.NUMBERS = numbers
TEXT_TABLE
Entry:require_storage{from={n.NUMBERS,n.STRINGS}}
local details = Detail:materialized_as{database='db',table='DETAILS'}
details.ID = details.id.key[1]
details.LABEL = details.label
n.DETAILS = details
Detail:require_storage{from={n.DETAILS}}
local out = Entry:with_namespace(tq.namespace('guarded_out'))
RESULT
return out
"#;

fn guarded_lookup_model(composite: bool, membership: bool, result: &str) -> String {
    let (text_type, text_columns) = if composite {
        (
            "tq.product{first=tq.String,second=tq.String}",
            "strings.ID = strings.identifier.native_id.first\nstrings.SECOND = strings.identifier.native_id.second",
        )
    } else {
        ("tq.String", "strings.ID = strings.identifier.native_id")
    };
    let condition = if membership {
        "Entry.identifier:is(numeric_key)"
    } else {
        "Entry.identifier.source:eq('number')"
    };
    let columns = format!(
        "local strings = Entry:filter(Entry.identifier.source:eq('text')):materialized_as{{database='db',table='STRINGS',key={{'ID'}}}}\nstrings.RID = strings.id.key[1]\n{text_columns}\nn.STRINGS = strings"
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
                "out.label = Entry:case{{is_numeric,Detail.id.key[1]:inverse(Entry.identifier.native_id).label},default='text entry'}",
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
                    {"database":"db","name":"NUMBERS","fields":[{"name":"RID","kind":"integer"},{"name":"ID","kind":"number"}],"rows":[{"RID":1,"ID":7},{"RID":2,"ID":9}]},
                    {"database":"db","name":"STRINGS","fields":[{"name":"RID","kind":"integer"},{"name":"ID","kind":"string"},{"name":"SECOND","kind":"string"}],
                     "rows":[{"RID":3,"ID":"not numeric","SECOND":"also not numeric"}]},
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
out.after = Entry.identifier.source:eq('number')
out.v = Entry:case{{is_numeric,Entry.identifier.native_id+1},default=0}
local filtered = Entry:filter(Entry:case{{is_numeric,Entry.identifier.native_id:gt(5)},default=true})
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
out.label = Entry:case{{is_numeric,Detail.id.key[1]:inverse(numbers.identifier.native_id).label},default='text entry'}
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
local key = Entry:case{{is_numeric,Detail.id.key[1]:inverse(Entry.identifier.native_id)}}
local groups = key:image{'detail'}
groups.total = Entry:count{by=key}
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
            {"database":"db","name":"NUMBERS","fields":[{"name":"RID","kind":"integer"},{"name":"ID","kind":"number"}],"rows":[{"RID":1,"ID":7},{"RID":2,"ID":9}]},
            {"database":"db","name":"STRINGS","fields":[{"name":"RID","kind":"integer"},{"name":"ID","kind":"string"}],"rows":[{"RID":3,"ID":"not numeric"}]},
            {"database":"db","name":"DETAILS","fields":[{"name":"ID","kind":"number"},{"name":"LABEL","kind":"string"}],
             "rows":[{"ID":7,"LABEL":"seven"}]}],
        "queries":[{"name":"group on guarded lookup","sql":sql,"parameters":[],
            "expected":[{"detail":r#"{"type":{"@base":["guarded_lookup","Detail"]},"key":[7]}"#,
                "identifier":7,"label":"seven","total":1}]}]}),
            false
        ),
        1
    );
}

#[test]
fn projected_integer_keys_keep_bits_in_filters_joins_and_groups() {
    const NATIVES: &str = r#"

local n = tq.namespace('integer_keys')
tq.use(n)
local key = tq.product{source=tq.value(tq.String,'number'),native_id=tq.Integer}
n.Entry = tq.dimension{key=key}
local Entry = n.Entry
n.Detail = tq.dimension{key=tq.Integer}
local Detail = n.Detail
Detail:with_namespace(n):declare('label',tq.String)
local numbers = Entry:materialized_as{database='db',table='NUMBERS',key={'ID'}}
numbers.ID = numbers.id.key.native_id
n.NUMBERS = numbers
Entry:require_storage{from={n.NUMBERS}}
local details = Detail:materialized_as{database='db',table='DETAILS'}
details.ID = details.id.key[1]
details.LABEL = details.label
n.DETAILS = details
Detail:require_storage{from={n.DETAILS}}
local out = Entry:with_namespace(tq.namespace('integer_out'))
local value = Entry.id.key.native_id
RESULT
"#;
    for (result, expected) in [
        (
            "out.label=Detail.id.key[1]:inverse(value).label; return out",
            json!([{"label":"lower"},{"label":"higher"}]),
        ),
        (
            "out.label=Detail.id.key[1]:inverse(value).label; return Entry:filter(value:eq(9007199254740993)):with_namespace(tq.namespace('integer_out'))",
            json!([{"label":"higher"}]),
        ),
        (
            "local keys=value:image{'identifier'}; keys.total=Entry:count{by=value}; return keys",
            json!([{"identifier":9007199254740992_i64,"total":1},{"identifier":9007199254740993_i64,"total":1}]),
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
fn lookup_keys_in_later_case_conditions_handle_mixed_key_types() {
    let source = r#"

local n = tq.namespace('late_guard')
tq.use(n)
n.Entry = tq.dimension{key=tq.Integer}
local Entry = n.Entry
local numeric = tq.product{source=tq.value(tq.String,'number'),native_id=tq.Integer}
local textual = tq.product{source=tq.value(tq.String,'text'),native_id=tq.String}
Entry:with_namespace(n):declare('identifier',numeric|textual)
Entry:with_namespace(n):declare('gate',tq.Integer|nil)
n.Gate = tq.dimension{key=tq.Integer}
local Gate = n.Gate

Gate:with_namespace(n):declare('skip',tq.Bool|nil)
n.Detail = tq.dimension{key=tq.Integer}
local Detail = n.Detail

Detail:with_namespace(n):declare('label',tq.String)
local entries = Entry:materialized_as{database='db',table='ENTRIES',key={'ID'}}
entries.RID = entries.id.key[1]
entries.ID = entries.identifier
entries.GATE = entries.gate
n.ENTRIES = entries
Entry:require_storage{from={n.ENTRIES}}
local gates = Gate:materialized_as{database='db',table='GATES'}
gates.ID = gates.id.key[1]
gates.SKIP = gates.skip
n.GATES = gates
Gate:require_storage{from={n.GATES}}
local details = Detail:materialized_as{database='db',table='DETAILS'}
details.ID = details.id.key[1]
details.LABEL = details.label
n.DETAILS = details
Detail:require_storage{from={n.DETAILS}}
local probe = Detail.id.key[1]:inverse(Entry.identifier.native_id).label
local out = Entry:with_namespace(tq.namespace('late_out'))
out.label = Entry:case{{Gate.id.key[1]:inverse(Entry.gate).skip,'skipped'},{Entry.identifier.source:eq('text'),'text entry'},
    {probe:eq('seven'),probe},default='missing'}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::query_profile(&sql);
    assert_eq!(shape["computed_join_keys"], 0, "{sql}");
    assert_eq!(shape["joins"], 2, "{sql}");
    assert_eq!(
        sql_execution::check(
            &json!({
        "tables":[
            {"database":"db","name":"ENTRIES","fields":[{"name":"RID","kind":"integer"},{"name":"ID","kind":"any"},{"name":"GATE","kind":"integer"}],
             "rows":[{"RID":1,"ID":[7,"number"]},{"RID":2,"ID":[9,"number"],"GATE":1},{"RID":3,"ID":["not numeric","text"],"GATE":1},
                     {"RID":4,"ID":["still not numeric","text"],"GATE":2}]},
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

local n = tq.namespace('n')
tq.use(n)
tq.set_default_namespace(n)
local dwh = tq.namespace('dwh')
n.Entry = tq.dimension{key=tq.product{source=tq.value(tq.String,'number') | tq.value(tq.String,'text'), native_id=tq.Integer}}
n.Event = tq.dimension{key=tq.Integer}
local Entry, Event = n.Entry, n.Event
Entry:declare('label', tq.String)
local Nums = Entry:filter(Entry.id.key.source:eq('number'))
local a = Nums:materialized_as{database='fx', table='NUMBERS'}
a.ID = a.id.key.native_id; a.LABEL = a.label
dwh.NUMBERS = a
local b = Entry:filter(Entry.id.key.source:eq('text')):materialized_as{database='fx', table='STRINGS'}
b.ID = b.id.key.native_id; b.LABEL = b.label
dwh.STRINGS = b
Entry:require_storage{from={dwh.NUMBERS, dwh.STRINGS}}
Event:declare('entry', Entry)
local e = Event:materialized_as{database='fx', table='EVENTS'}
e.ID = e.id.key[1]; e.SRC = e.entry.id.key.source; e.EID = e.entry.id.key
dwh.EVENTS = e
Event:require_storage{from={dwh.EVENTS}}
local v = Event:with_namespace(tq.file_namespace('o'))
v.lbl = Event.entry.label
v.src = Event.entry.id.key.source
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
                    {"database":"fx","name":"STRINGS","fields":[{"name":"ID","kind":"integer"},{"name":"LABEL","kind":"string"}],
                     "rows":[{"ID":7,"LABEL":"text seven"}]},
                    {"database":"fx","name":"EVENTS","fields":[{"name":"ID","kind":"integer"},{"name":"SRC","kind":"string"},{"name":"EID","kind":"any"}],
                     "rows":[{"ID":1,"SRC":"number","EID":[7,"number"]},
                             {"ID":2,"SRC":"text","EID":[7,"text"]},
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

local n = tq.namespace('exact_text_number')
tq.use(n)
n.Entry = tq.dimension{key=tq.Integer}
n.Detail = tq.dimension{key=tq.Integer}
local Entry = n.Entry:with_namespace(n)
local Detail = n.Detail:with_namespace(n)

Entry:declare('text',tq.String)

Detail:declare('label',tq.String)
local entries = tq.catalog{schema=n.Entry, rows={
  {ID=1,TEXT='9007199254740992'},{ID=2,TEXT='9007199254740993'},{ID=3,TEXT='abc'}
}}
entries.ID=Entry.id.key[1]; entries.TEXT=Entry.text
n.ENTRIES=entries
n.Entry:require_storage{from={n.ENTRIES}}
local details = tq.catalog{schema=n.Detail, rows={
  {ID=9007199254740992,LABEL='lower'},{ID=9007199254740993,LABEL='higher'}
}}
details.ID=Detail.id.key[1]; details.LABEL=Detail.label
n.DETAILS=details
n.Detail:require_storage{from={n.DETAILS}}
local out = n.Entry:with_namespace(tq.namespace('exact_text_number.output'))
out.identifier=Entry.id.key[1]
out.label=Detail.id.key[1]:inverse(Entry.text:to_number()).label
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
                "expected":[{"identifier":1,"label":"lower","delta":0},{"identifier":2,"label":"higher","delta":1},
                            {"identifier":3,"label":null,"delta":null}]
            }]}),
            false,
        ),
        1
    );
}

#[test]
fn catalogs_accept_typed_days_and_timestamps_and_totals_on_rows_are_null() {
    let source = r#"

local n = tq.namespace('typed_catalog')
tq.use(n)
n.Entry = tq.dimension{key=tq.Integer}
local Entry = n.Entry:with_namespace(n)

Entry:declare('day',tq.Day)
Entry:declare('stamp',tq.Time)
local entries=tq.catalog{schema=n.Entry,rows={
  {ID=1,DAY=tq.value(tq.Day,'2026-03-01'),STAMP=tq.value(tq.Time,'2026-03-01T13:00:00Z')},
  {ID=2,DAY=tq.value(tq.Day,'2026-03-02'),STAMP=tq.value(tq.Time,'2026-03-02T13:00:00Z')}
}}
entries.ID=Entry.id.key[1]; entries.DAY=Entry.day; entries.STAMP=Entry.stamp
n.ENTRIES=entries
n.Entry:require_storage{from={n.ENTRIES}}
local out = n.Entry:with_namespace(tq.namespace('typed_catalog.output'))
out.identifier=Entry.id.key[1]
out.day=Entry.day
out.stamp=Entry.stamp
out.matches=Entry.stamp:to_day():eq(tq.value(tq.Day,'2026-03-01'))
out.total=Entry.id.key[1]:sum()
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert!(shape.occurrences("function:SUM") == 0, "{sql}");
    assert!(
        // A UTC day of a raw instant is a range of it: nothing is truncated per row.
        shape.occurrences("function:DATE_TRUNC") == 0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[], "queries":[{
                "name":"typed catalog", "sql":sql, "parameters":[],
                "expected":[{"identifier":1,"day":"2026-03-01","stamp":"2026-03-01T13:00:00Z","matches":true,"total":null},
                            {"identifier":2,"day":"2026-03-02","stamp":"2026-03-02T13:00:00Z","matches":false,"total":null}]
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

local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
s.User = tq.dimension{key=tq.Integer}; s.Bot = tq.dimension{key=tq.String}; s.Deal = tq.dimension{key=tq.Integer}
local User, Bot, Deal = s.User, s.Bot, s.Deal

User:declare('name', tq.String)

Bot:declare('name', tq.String)

Deal:declare('buyer', User | Bot | nil)
local u = s.User:materialized_as{database='dwh', table='USERS'}
u.ID = u.id.key[1]; u.NAME = u.name; s.USERS = u
local b = Bot:materialized_as{database='dwh', table='BOTS'}
b.ID = b.id.key[1]; b.NAME = b.name; s.BOTS = b
User:require_storage{from={s.USERS}}; Bot:require_storage{from={s.BOTS}}
s.Buyer = tq.one_of{User, Bot}
local Buyer = s.Buyer
Buyer.key = Buyer:case{{Buyer:is(User), User.id.key[1]}, {Buyer:is(Bot), Bot.id.key[1]}}
local t = Deal:materialized_as{database='dwh', table='DEALS'}
t.ID = t.id.key[1]
t.BUYER_ID = t.buyer.key
t.KIND = Deal:case{{t.buyer:is(User), 'u'}, {t.buyer:is(Bot), 'b'}}
s.DEALS = t
Deal:require_storage{from={s.DEALS}}
local out = Deal:with_namespace(tq.file_namespace('out'))
out.identifier = Deal.id.key[1]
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
                    "expected":[{"identifier":1,"name":"user seven","bot":false},{"identifier":2,"name":"bot seven","bot":true},
                        {"identifier":3,"name":"bot","bot":true},{"identifier":4,"name":"large user","bot":false},
                        {"identifier":5,"name":null,"bot":false}]}]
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

local s = tq.namespace('s')
tq.use(s)
s.User = tq.dimension{key=tq.Integer}
local User = s.User:with_namespace(s)
User.identifier=User.id.key[1]
User:declare('name', tq.String)
User:declare('score', tq.Integer)
User:declare('email', tq.String | nil)
local u = s.User:materialized_as{database='dwh', table='USERS'}
u.ID = u.id.key[1]; u.NAME = u.name; s.USERS = u
local p = s.User:materialized_as{database='dwh', table='PROFILES'}
p.ID = p.id.key[1]; p.SCORE = p.score; s.PROFILES = p
local e = User:filter(User.email:is_not(nil)):materialized_as{database='dwh', table='EMAILS'}
e.ID = e.id.key[1]; e.EMAIL = e.email; s.EMAILS = e
User:require_storage{from={s.USERS, s.PROFILES, s.EMAILS}}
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
                    "expected":[{"identifier":1,"name":"one","score":100,"email":"contact@example.org"},
                        {"identifier":2,"name":"two","score":0,"email":null}]}]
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

local s = tq.namespace('s')
tq.use(s)
s.User = tq.dimension{key=tq.Integer}; s.Deal = tq.dimension{key=tq.Integer}
local User, Deal = s.User:with_namespace(s), s.Deal:with_namespace(s)

User:declare('country', tq.String | nil)

Deal:declare('buyer', s.User | nil)
Deal:declare('at', tq.Time)
local u = s.User:materialized_as{database='dwh', table='USERS'}
u.ID = u.id.key[1]; u.COUNTRY = u.country; s.USERS = u
local d = s.Deal:materialized_as{database='dwh', table='DEALS'}
d.ID = d.id.key[1]; d.BUYER = d.buyer.id.key[1]; d.AT = d.at; s.DEALS = d
s.User:require_storage{from={s.USERS}}; s.Deal:require_storage{from={s.DEALS}}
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

local schema,tables=tq.namespace('route'),tq.namespace('route_tables')
tq.use(schema)
local kind
for _,route in ipairs{'p1','p2','p3'} do
  local literal=tq.value(tq.String,route)
  kind=kind and (kind|literal) or literal
end
schema.Event=tq.dimension{key=tq.product{route=kind,native=tq.Integer}}
local event=schema.Event:with_namespace(schema)
event:declare('day',tq.Integer)
local sources={}
for _,route in ipairs{'p1','p2','p3'} do
  local name='EVENT_'..route:upper()
  local stored=schema.Event:filter(event.id.key.route:eq(route)):materialized_as{database='fixture',table=name,key={'ID'}}
  stored.ID,stored.DAY=event.id.key.native,event.day
  tables[name]=stored
  sources[#sources+1]=tables[name]
end
event:require_storage{from=sources}
local output=tq.file_namespace('output')
output.Rows=schema.Event:filter(event.id.key:eq(tq.tuple{route='p2',native=5}))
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

local schema,tables=tq.namespace('route'),tq.namespace('route_tables')
tq.use(schema)
local kind
for _,route in ipairs{{'p1','p2','p3'}} do
  local literal=tq.value(tq.String,route)
  kind=kind and (kind|literal) or literal
end
schema.Event=tq.dimension{{key=tq.product{{route=kind,native=tq.Integer}}}}
local event=schema.Event:with_namespace(schema)
event:declare('day',tq.Integer)
local sources={{}}
for _,route in ipairs{{'p1','p2','p3'}} do
  local name='EVENT_'..route:upper()
  local stored=schema.Event:filter(event.id.key.route:eq(route)):materialized_as{{database='fixture',table=name,key={{'ID'}}}}
  stored.ID,stored.DAY=event.id.key.native,event.day
  tables[name]=stored
  sources[#sources+1]=tables[name]
end
event:require_storage{{from=sources}}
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
local late=schema.Event:filter(event.id.key.route:is('p2','p3'))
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
local first=schema.Event:filter(event.id.key.route:eq('p1'))
local second=schema.Event:filter(event.id.key.route:eq('p2'))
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

local schema,tables=tq.namespace('shop'),tq.namespace('shop_tables')
tq.use(schema)
schema.Item=tq.dimension{key=tq.Integer}
local item=schema.Item:with_namespace(schema)

item:declare('kind',tq.value(tq.String,'a')|tq.value(tq.String,'b'))
local stored=schema.Item:materialized_as{database='fixture',table='ITEMS',key={'ID'}}
stored.ID,stored.KIND=item.id.key[1],item.kind
tables.ITEMS=stored
item:require_storage{from={tables.ITEMS}}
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

local schema,tables=tq.namespace('items'),tq.namespace('items_tables')
tq.use(schema)
schema.Item=tq.dimension{key=tq.String}
local item=schema.Item:with_namespace(schema)

local stored=tq.catalog{schema=schema.Item,rows={{ID='a'},{ID='b'}}}
stored.ID=item.id.key[1]
tables.ITEMS=stored
item:require_storage{from={tables.ITEMS}}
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

local schema,tables=tq.namespace('actors'),tq.namespace('actors_tables')
tq.use(schema)
schema.User=tq.dimension{key=tq.Integer}
schema.Bot=tq.dimension{key=tq.Integer}
schema.Deal=tq.dimension{key=tq.Integer}
local user=schema.User:with_namespace(schema)
local bot=schema.Bot:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)



deal:declare('buyer',tq.Integer)
deal:declare('human',tq.Bool)
local users=tq.catalog{schema=schema.User,rows={{ID=42}}}
users.ID=user.id.key[1]
tables.USERS=users
local bots=tq.catalog{schema=schema.Bot,rows={{ID=42}}}
bots.ID=bot.id.key[1]
tables.BOTS=bots
local deals=tq.catalog{schema=schema.Deal,rows={{ID=1,BUYER=42,HUMAN=true},{ID=2,BUYER=42,HUMAN=false}}}
deals.ID,deals.BUYER,deals.HUMAN=deal.id.key[1],deal.buyer,deal.human
tables.DEALS=deals
user:require_storage{from={tables.USERS}}
bot:require_storage{from={tables.BOTS}}
deal:require_storage{from={tables.DEALS}}
local actor=deal.human:choose(user.id.key[1]:inverse(deal.buyer),bot.id.key[1]:inverse(deal.buyer))
deal.actor=actor
local output=tq.Unit:with_namespace(tq.file_namespace('output'))
output.actors=deal.actor:uniq()
output.deals=schema.Deal:count()
output.users=schema.Deal:filter(deal.actor:eq(user.id.key[1]:inverse(deal.buyer))):count()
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

local schema,tables=tq.namespace('stored_totals'),tq.namespace('stored_totals_tables')
tq.use(schema)
schema.User=tq.dimension{key=tq.Integer}
schema.Deal=tq.dimension{key=tq.Integer}
local user=schema.User:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)

user:declare('manager',schema.User|nil)

deal:declare('buyer',schema.User)
deal:declare('amount',tq.Number)
user.total=deal.amount:sum{by=deal.buyer}
local users=schema.User:materialized_as{database='main',table='users'}
users.ID=user.id.key[1]
users.MANAGER=user.manager.id.key[1]
users.TOTAL=user.total
tables.USERS=users
local deals=schema.Deal:materialized_as{database='main',table='deals'}
deals.ID=deal.id.key[1]
deals.BUYER=deal.buyer.id.key[1]
deals.AMOUNT=deal.amount
tables.DEALS=deals
user:require_storage{from={tables.USERS}}
deal:require_storage{from={tables.DEALS}}
local out=schema.User:with_namespace(tq.file_namespace('out'))
out.identifier=user.id.key[1]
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
                "expected": [{"identifier":1,"manager_total":5},{"identifier":2,"manager_total":null}]}]}),
            false
        ),
        1
    );
}

/// Facts of two bases with equal local keys are two groups: grouping by a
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
                "parameters": [], "expected": [
                    {"actor": r#"{"type":{"@base":["actors","User"]},"key":[42]}"#, "deals": 1},
                    {"actor": r#"{"type":{"@base":["actors","Bot"]},"key":[42]}"#, "deals": 1}]}]}),
            false
        ),
        1
    );
}

/// Groups of facts whose bases carry identities of different kinds (User 42
/// and Bot '42'): the key of a group is its base and a payload column per
/// kind, so the groups are never merged by a common carrier. The shown
/// IDs are text (semantics §7.8).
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
                "parameters": [], "expected": [
                    {"actor": r#"{"type":{"@base":["actors","User"]},"key":[42]}"#, "deals": 1},
                    {"actor": r#"{"type":{"@base":["actors","Bot"]},"key":["42"]}"#, "deals": 1}]}]}),
            false
        ),
        1
    );
}

fn actor_groups(bot_id: &str, bot_row: &str, bot_key: &str) -> String {
    format!(
        r#"

local schema,tables=tq.namespace('actors'),tq.namespace('actors_tables')
tq.use(schema, {{only={{'identifier'}}}})
schema.User=tq.dimension{{key=tq.Integer}}
schema.Bot=tq.dimension{{key={bot_id}}}
schema.Deal=tq.dimension{{key=tq.Integer}}
local user=schema.User:with_namespace(schema)
local bot=schema.Bot:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)
user.identifier=user.id.key[1]
bot.identifier=bot.id.key[1]
deal.identifier=deal.id.key[1]
deal:declare('buyer',tq.Integer)
deal:declare('bot_key',tq.String)
deal:declare('human',tq.Bool)
local users=tq.catalog{{schema=schema.User,rows={{{{ID=42}}}}}}
users.ID=user.id.key[1]
tables.USERS=users
local bots=tq.catalog{{schema=schema.Bot,rows={{{bot_row}}}}}
bots.ID=bot.id.key[1]
tables.BOTS=bots
local deals=tq.catalog{{schema=schema.Deal,rows={{{{ID=1,BUYER=42,BOT_KEY='42',HUMAN=true}},{{ID=2,BUYER=42,BOT_KEY='42',HUMAN=false}}}}}}
deals.ID,deals.BUYER,deals.BOT_KEY,deals.HUMAN=deal.id.key[1],deal.buyer,deal.bot_key,deal.human
tables.DEALS=deals
user:require_storage{{from={{tables.USERS}}}}
bot:require_storage{{from={{tables.BOTS}}}}
deal:require_storage{{from={{tables.DEALS}}}}
local actor=deal.human:choose(user.id.key[1]:inverse(deal.buyer),bot.id.key[1]:inverse({bot_key}))
local groups=actor:image{{'actor'}}
groups.deals=schema.Deal:count{{by=actor}}
local report=tq.file_namespace('report')
report:with_fields_in(report).Groups=groups
return report.Groups:with_namespace(report)
"#
    )
}

#[test]
fn an_image_of_found_facts_has_no_group_for_a_dangling_reference() {
    // `id⁻¹(uid)` of a uid without a user is null, and an image enumerates
    // only non-null facts: the dangling deal forms no group (semantics §6).
    let source = r#"

local schema,tables=tq.namespace('dangling'),tq.namespace('dangling_tables')
tq.use(schema)
schema.User=tq.dimension{key=tq.Integer}
schema.Deal=tq.dimension{key=tq.Integer}
local user=schema.User:with_namespace(schema)
local deal=schema.Deal:with_namespace(schema)
user.identifier=user.id.key[1]
user:declare('name',tq.String)

deal:declare('uid',tq.Integer)
local users=tq.catalog{schema=schema.User,rows={{ID=1,NAME='ann'}}}
users.ID,users.NAME=user.id.key[1],user.name
tables.USERS=users
local deals=tq.catalog{schema=schema.Deal,rows={{ID=1,UID=1},{ID=2,UID=1},{ID=3,UID=9}}}
deals.ID,deals.UID=deal.id.key[1],deal.uid
tables.DEALS=deals
user:require_storage{from={tables.USERS}}
deal:require_storage{from={tables.DEALS}}
local buyer=user.id.key[1]:inverse(deal.uid)
local buyers=buyer:image{'buyer'}
buyers.deals=schema.Deal:count{by=buyer}
-- The facts of the image are users: the visible `name` applies as it is.
return buyers
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name":"dangling reference", "sql": sql,
                "parameters": [], "expected": [{"buyer": r#"{"type":{"@base":["dangling","User"]},"key":[1]}"#, "deals": 2, "identifier": 1, "name": "ann"}]}]}),
            false
        ),
        1
    );
}

#[test]
fn guarded_fields_need_storage_only_in_the_selected_part() {
    let source = r#"
local n=tq.namespace("reader")
local db=tq.namespace("inputs")
local tags=tq.value(tq.String,"w")|tq.value(tq.String,"u")|tq.value(tq.String,"v")
n.Base=tq.dimension{key=tq.product{source=tags,native_id=tq.String}}
local R=n.Base:with_namespace(n)
R:declare("method_id", tq.String|nil)
n.Withdrawal=n.Base:filter(R.id.key.source:eq("w"))
local function part(name,d)
    local t=d:materialized_as{database="main",table=name,key={"K"}}
    t.K=R.id.key.native_id
    if name=="W" then t.METHOD=R.method_id end
    db[name]=t
end
part("W",n.Withdrawal)
part("U",n.Base:filter(R.id.key.source:eq("u")))
part("V",n.Base:filter(R.id.key.source:eq("v")))
R.method=R:case{{R.id.key.source:eq("w"),R:case{{R.method_id:is("a"),"first"},default="second"}},default=R.id.key.source}
local out=n.Base:with_namespace(tq.file_namespace("probe"))
out.label=R.method
return out
"#;
    for guard in ["R.id.key.source:eq(\"w\")", "R:is(n.Withdrawal)"] {
        let model = Model::new(&[(
            "report.lua",
            &source.replace(
                "case{{R.id.key.source:eq(\"w\"),",
                &format!("case{{{{{guard},"),
            ),
        )]);
        assert_errors(&model.rebuild(), &[]);
        let query = aggregate_sql(&model, "report.lua");
        let sql = query["sql"].as_str().unwrap();
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE W(K TEXT,METHOD TEXT);CREATE TABLE U(K TEXT);CREATE TABLE V(K TEXT);
            INSERT INTO W VALUES('1','a'),('2','b'),('3',NULL);INSERT INTO U VALUES('1');INSERT INTO V VALUES('1')").unwrap();
        let mut statement = db.prepare(sql).unwrap();
        let mut labels = statement
            .query_map([], |row| row.get::<_, String>("label"))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        labels.sort();
        assert_eq!(labels, ["first", "second", "second", "u", "v"], "{sql}");
    }
    let missing = source.replace("out.label=R.method", "out.label=R.method_id");
    let model = Model::new(&[("report.lua", &missing)]);
    let result = model.command(&["sql", "report.lua"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr)
        .contains("no storage is selected for metric method_id"));
}

#[test]
fn a_repeated_part_filter_in_another_module_keeps_the_local_reference() {
    let facts = r#"
local n = tq.namespace("demo")
n.Order = tq.dimension{key=tq.String}
local o = n.Order:with_namespace(n)
o:declare("label",tq.String)
local t = n.Order:materialized_as{database="D",table="ORDERS"}
t.K = o.id.key[1]
t.LABEL = o.label
n.Orders = t
n.P = tq.dimension{key=tq.product{source=tq.value(tq.String,"a")|tq.value(tq.String,"b"), number=tq.String}}
local p = n.P:with_namespace(n)
p:declare("status",tq.String)
local store = p:with_namespace(tq.namespace("storage"))
store:declare("order",n.Order | nil)
n:with_fields_in(n).A = n.P:filter(p.id.key.source:eq("a"))
local a = n.A:with_namespace(n)
a.title = store.order:with_namespace(n).label
"#;
    let bindings = r#"
local n = tq.namespace("demo")
local p = n.P:with_namespace(n)
local t = n.P:filter(p.id.key.source:eq("a")):materialized_as{database="D",table="AA",key={"K"}}
t.K = p.id.key.number
t.STATUS = p.status
local r = t:row{K=tq.String}
t[r.K] = p:with_namespace(tq.namespace("storage")).order.id.key[1]
n.ATable = t
local b = n.P:filter(p.id.key.source:eq("b")):materialized_as{database="D",table="BB",key={"K"}}
b.K = p.id.key.number
b.STATUS = p.status
n.BTable = b
p:require_storage()
"#;
    let report = r#"
local n = tq.namespace("demo")
local out = n.A:with_namespace(tq.file_namespace("probe"))
out.title = n.A:with_namespace(n).title
return out
"#;
    let model = Model::new(&[
        ("datamodel/a.lua", facts),
        ("datamodel/b.lua", bindings),
        ("probe.lua", report),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "probe.lua");
    let sql = query["sql"].as_str().unwrap();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS D; CREATE TABLE D.ORDERS(K TEXT,LABEL TEXT); CREATE TABLE D.AA(K TEXT,STATUS TEXT); CREATE TABLE D.BB(K TEXT,STATUS TEXT);
        INSERT INTO D.ORDERS VALUES('1','first'),('2','second'); INSERT INTO D.AA VALUES('1','a'),('3','a'); INSERT INTO D.BB VALUES('2','b')").unwrap();
    let mut statement = db.prepare(sql).unwrap();
    let mut titles = statement
        .query_map([], |row| row.get::<_, Option<String>>("title"))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    titles.sort();
    assert_eq!(titles, [None, Some("first".into())], "{sql}");
}

//! Derived recovery fields (semantics §5.4.1, reverse-sources.md «Правила
//! вывода»): `D:require_storage{from={tables}}` derives every promised field from column
//! formulas; per-field diagnostics have exact texts.
use super::*;

fn schema_tables(model: &Model) -> Value {
    let output = model.command(&["schema"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn compile(model: &Model) -> String {
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    query["sql"].as_str().expect("SQL document").to_owned()
}

/// A money table whose amount column stores cents. `FORMULA` is replaced by the
/// column formula of a test.
const MONEY: &str = r#"

local schema=tq.namespace('money_schema')
schema.Money=tq.dimension{key=tq.String}
local money=schema.Money:with_namespace(schema)

money:declare('amount',tq.Number)
money:declare('created_at',tq.Time)
local dwh=tq.namespace('dwh')
local t=schema.Money:materialized_as{database='main',table='money_operations'}
t.OPERATION_ID=money.id.key[1]
t.AMOUNT_CENTS=FORMULA
t.CREATED_AT=money.created_at
dwh.MONEY=t
money:require_storage{from={dwh.MONEY}}
local shown=tq.file_namespace('shown')
local view=schema.Money:with_namespace(shown)
view.identifier=money.id.key[1];view.amount=money.amount
return schema.Money:with_namespace(shown)
"#;

fn money(amount: &str) -> Model {
    Model::new(&[("demo/model.lua", &MONEY.replace("FORMULA", amount))])
}

fn money_amounts(model: &Model, cents: f64, expected: f64) {
    let sql = compile(model);
    let fixture = json!({"tables":[{"database":"main","name":"money_operations","fields":[
        {"name":"OPERATION_ID","kind":"string"},{"name":"AMOUNT_CENTS","kind":"number"},
        {"name":"CREATED_AT","kind":"string"}],
        "rows":[{"OPERATION_ID":"a","AMOUNT_CENTS":cents,"CREATED_AT":"2024-01-01T00:00:00Z"}]}],
        "queries":[{"name":"recovered amount","sql":sql,"parameters":[],
            "expected":[{"identifier":"a","amount":expected}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn multiplication_by_a_literal_is_inverted_and_division_needs_an_explicit_inverse() {
    // Rule 5: `amount * 100` is inverted without any builder.
    let model = money("money.amount*100");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    money_amounts(&model, 250.0, 2.5);
    let field = |name: &str, rule: &str, column: &str, premises: Value| {
        json!({"field":name,"rule":rule,"source":"dwh.MONEY",
            "columns":[column],"row_key":["OPERATION_ID"],"premises":premises})
    };
    assert_eq!(
        schema_tables(&model)[0]["recoveries"][0]["fields"],
        json!([
            field(
                "amount",
                "arithmetic",
                "AMOUNT_CENTS",
                json!(["правило 5: amount * 100"])
            ),
            field("created_at", "direct read", "CREATED_AT", json!([])),
            field("id.key", "direct read", "OPERATION_ID", json!([]))
        ])
    );
    // A column storing `amount / 100` names the division; an explicit inverse
    // recovers the amount.
    let failing = money("money.amount/100");
    assert_errors(
        &failing.rebuild(),
        &["Money.amount: колонка AMOUNT_CENTS хранит amount / 100; у деления нет обратной, задайте :with_inverse"],
    );
    let model = money("(money.amount/100):with_inverse(function(v) return v*100 end)");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    money_amounts(&model, 2.5, 250.0);
}

const ROUTES: &str = r#"

local ns=tq.namespace('routes')
ns.Trip=tq.dimension{key=tq.Number}
local trip=ns.Trip:with_namespace(ns)

trip:declare('route',tq.product{origin=tq.String|nil,target=tq.String|nil}|nil)
local dwh=tq.namespace('dwh')
local trips=ns.Trip:materialized_as{database='main',table='TRIPS'}
trips.TRIP_ID=trip.id.key[1]
trips.ORIGIN=trip.route.origin
trips.TARGET=trip.route.target
PRESENCE
dwh.TRIPS=trips
trip:require_storage{from={dwh.TRIPS}}
return true
"#;

#[test]
fn a_nullable_tuple_needs_a_presence_flag() {
    let failing = Model::new(&[("demo/model.lua", &ROUTES.replace("PRESENCE", ""))]);
    assert_errors(
        &failing.rebuild(),
        &["Trip.route: кортеж может отсутствовать; нужен сохранённый признак наличия или компонент, доказанно непустой у каждого кортежа"],
    );
    let model = Model::new(&[(
        "demo/model.lua",
        &ROUTES
            .replace("PRESENCE", "trips.HAS_ROUTE=trip.route:is_not(nil)")
            .replace(
                "return true",
                "local shown=tq.file_namespace('shown')\nlocal view=ns.Trip:with_namespace(shown)\nview.identifier=trip.id.key[1];view.origin=trip.route.origin;view.present=trip.route:is_not(nil)\nreturn ns.Trip:with_namespace(shown)",
            ),
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    // A tuple of two nulls is present; only the flag marks an absent one.
    let sql = compile(&model);
    let fixture = json!({"tables":[{"database":"main","name":"TRIPS","fields":[
        {"name":"TRIP_ID","kind":"number"},{"name":"ORIGIN","kind":"string"},
        {"name":"TARGET","kind":"string"},{"name":"HAS_ROUTE","kind":"boolean"}],
        "rows":[{"TRIP_ID":1,"ORIGIN":"a","TARGET":null,"HAS_ROUTE":true},
                {"TRIP_ID":2,"ORIGIN":null,"TARGET":null,"HAS_ROUTE":true},
                {"TRIP_ID":3,"ORIGIN":null,"TARGET":null,"HAS_ROUTE":false}]}],
        "queries":[{"name":"nullable tuple","sql":sql,"parameters":[],"expected":[
            {"identifier":1,"origin":"a","present":true},{"identifier":2,"origin":null,"present":true},
            {"identifier":3,"origin":null,"present":false}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

/// The DAILY_REVENUE table of reverse-sources.md «Ключ строки»: one row per
/// `(day, country)` of an image, recovered without an identity. A
/// reader of a metric outside the table joins the recovered facts by the same
/// key value as the computed image.
const DAILY: &str = r#"

local reports=tq.namespace('reports')
tq.set_default_namespace(reports)
local deals=tq.namespace('deals')
deals.Deal=tq.dimension{key=tq.Integer}
local deal=deals.Deal:with_namespace(deals)

deal:declare('amount',tq.Number)
deal:declare('country',tq.String)
deal:declare('created_at',tq.Time)
local dwh=tq.namespace('dwh')
local stored=deals.Deal:materialized_as{database='dwh',table='DEALS'}
stored.DEAL_ID=deal.id.key[1];stored.AMOUNT=deal.amount;stored.COUNTRY=deal.country;stored.CREATED_AT=deal.created_at
dwh.DEALS=stored
deal:require_storage{from={dwh.DEALS}}
local key=tq.tuple{day=deal.created_at:to_day(),country=deal.country}
local Days=key:image()
Days.revenue=deal.amount:sum{by=key}
reports.DailyRevenue=Days
local Daily=reports.DailyRevenue
local daily=Daily:with_namespace(reports)
local t=Daily:materialized_as{database='dwh',table='DAILY_REVENUE'}
t.DAY=daily.day;t.COUNTRY=daily.country;t.REVENUE=daily.revenue
dwh.DAILY=t
daily:require_storage{from={dwh.DAILY}}
local shown=tq.file_namespace('shown')
local view=Daily:with_namespace(shown)
view.day=daily.day;view.country=daily.country;view.revenue=daily.revenue
view.deals=deal.id.key[1]:count{by=key}
return Daily:with_namespace(shown)
"#;

#[test]
fn a_daily_image_is_recovered_by_its_key_without_an_identity() {
    let model = Model::new(&[("demo/model.lua", DAILY)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert!(shape.occurrences("function:ROW_NUMBER") == 0, "{sql}");
    assert!(shape.occurrences("function:PACK_READ") == 0, "{sql}");
    // Revenue is read from the table; the deal count is computed and joined
    // to the recovered facts by the key value (day, country).
    let fixture = json!({"tables":[
        {"database":"dwh","name":"DAILY_REVENUE","fields":[{"name":"DAY","kind":"date"},
         {"name":"COUNTRY","kind":"string"},{"name":"REVENUE","kind":"number"}],
         "rows":[{"DAY":"2026-01-01","COUNTRY":"RU","REVENUE":15},
                 {"DAY":"2026-01-01","COUNTRY":"US","REVENUE":7}]},
        {"database":"dwh","name":"DEALS","fields":[{"name":"DEAL_ID","kind":"number"},
         {"name":"AMOUNT","kind":"number"},{"name":"COUNTRY","kind":"string"},
         {"name":"CREATED_AT","kind":"datetime"}],
         "rows":[{"DEAL_ID":1,"AMOUNT":10,"COUNTRY":"RU","CREATED_AT":"2026-01-01T10:00:00Z"},
                 {"DEAL_ID":2,"AMOUNT":5,"COUNTRY":"RU","CREATED_AT":"2026-01-01T12:00:00Z"},
                 {"DEAL_ID":3,"AMOUNT":7,"COUNTRY":"US","CREATED_AT":"2026-01-01T09:00:00Z"}]}],
        "queries":[{"name":"recovered daily revenue","sql":sql,"parameters":[],"expected":[
            {"day":"2026-01-01","country":"RU","revenue":15,"deals":2},
            {"day":"2026-01-01","country":"US","revenue":7,"deals":1}]}]});
    assert_eq!(sql_execution::check(&fixture, true), 1);
    let tables = schema_tables(&model);
    let daily = tables
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["table"] == "DAILY_REVENUE")
        .expect("DAILY_REVENUE table");
    let field = |name: &str, column: &str| {
        json!({"field":name,"rule":"direct read","source":"dwh.DAILY",
            "columns":[column],"row_key":["COUNTRY","DAY"],"premises":[]})
    };
    let mut recoveries = daily["recoveries"].clone();
    sort_recovery_fields(&mut recoveries);
    assert_eq!(
        recoveries,
        json!([{"target":"{ country: String, day: Day }","identity":"(country, day)",
            "sources":{"dwh.DAILY":"dwh.DAILY_REVENUE"},
            "enumerators":["dwh.DAILY"],
            "fields":[field("country","COUNTRY"),field("day","DAY"),field("revenue","REVENUE")],
            "stored":[
                {"formula":"формула на { country: String, day: Day }","kind":"whole","slot":"COUNTRY","table":"dwh.DAILY"},
                {"formula":"формула на { country: String, day: Day }","kind":"whole","slot":"DAY","table":"dwh.DAILY"},
                {"formula":"sum(amount, {country = country, day = to_day(created_at)})","kind":"whole","slot":"REVENUE","table":"dwh.DAILY"}]}])
    );
}

#[test]
fn nullable_product_recovers_all_required_components_and_keeps_optional_ones() {
    let source = r#"
local n=tq.namespace("reader")
n.Entry=tq.dimension{key=tq.String}
local R=n.Entry:with_namespace(n)
R:declare("profile",tq.product{account=tq.Integer,synced=tq.Time,comment=tq.String|nil}|nil)
local t=n.Entry:materialized_as{database="main",table="ENTRIES"}
t.K=R.id.key[1]
t.A=R.profile.account
t.S=R.profile.synced
t.C=R.profile.comment
n.Rows=t
R:require_storage()
local out=n.Entry:with_namespace(tq.file_namespace("probe"))
out.code=R.profile.account
out.synced=R.profile.synced
out.comment=R.profile.comment
out.present=R.profile:is_not()
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let sql = compile(&model);
    let time = "2025-01-02T03:04:05Z";
    let fixture = json!({"tables":[{"database":"main","name":"ENTRIES","fields":[
        {"name":"K","kind":"string"},{"name":"A","kind":"integer"},{"name":"S","kind":"datetime"},{"name":"C","kind":"string"}],
        "rows":[{"K":"absent","A":null,"S":null,"C":null},{"K":"live","A":0,"S":time,"C":null}]}],
        "queries":[{"name":"nullable product","sql":sql,"parameters":[],"expected":[
            {"code":null,"synced":null,"comment":null,"present":false},
            {"code":0,"synced":time,"comment":null,"present":true}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1, "{sql}");
}

//! Recovered values keep their promised types (semantics §5.4.1): rule 5 on
//! an `Integer` keeps the type and gives null outside the image, and only the
//! null a key lookup or that image check adds is ignored when the recovered
//! type is compared with the promised one.
use super::*;

fn compile(model: &Model) -> String {
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    query["sql"].as_str().expect("SQL document").to_owned()
}

fn schema(model: &Model) -> Value {
    let output = model.command(&["schema"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// `Deal` with an Integer key, an Integer quantity and a Number amount;
/// `COLUMNS` is replaced by the table columns of a test.
const DEALS: &str = r#"

local deals=tq.namespace('deals')
deals.Deal=tq.dimension{key=tq.Integer}
local deal=deals.Deal:with_namespace(deals)
deal.identifier=deal.id.key[1]
deal:declare('qty',tq.Integer)
deal:declare('amount',tq.Number)
EXTRA
tq.use(deals)
local dwh=tq.namespace('dwh')
local t=deals.Deal:materialized_as{database='dwh',table='DEALS'}
COLUMNS
dwh.DEALS=t
deals.Deal:require_storage{from={dwh.DEALS}}
return deals.Deal
"#;

fn deals(columns: &str) -> Model {
    Model::new(&[(
        "demo/model.lua",
        &DEALS.replace("COLUMNS", columns).replace("EXTRA", ""),
    )])
}

/// `deals` with a nonnull tuple property `key`.
fn keyed(columns: &str) -> Model {
    let extra = "deal:declare('key',tq.product{src=tq.String,n=tq.Number})";
    Model::new(&[(
        "demo/model.lua",
        &DEALS.replace("COLUMNS", columns).replace("EXTRA", extra),
    )])
}

#[test]
fn rule_five_keeps_an_integer_and_a_value_outside_the_image_is_null() {
    let model = deals("t.ID3=t.id.key[1]*3\nt.QTY=t.qty*2\nt.HALF=t.amount*0.5");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let tables = schema(&model);
    // The row key is the stored id * 3: the explanation shows the rule-5 step.
    assert_eq!(
        tables[0]["row_key"],
        json!({"rule":"injective metric","columns":["ID3"],
            "premises":["Deal.id.key: inverse = true","id.key * 3: rule 5"]})
    );
    let sql = compile(&model);
    let fixture = json!({
        "tables":[{"database":"dwh","name":"DEALS","fields":[
            {"name":"ID3","kind":"number"},{"name":"QTY","kind":"number"},
            {"name":"HALF","kind":"number"}],
            "rows":[
                {"ID3":3,"QTY":4,"HALF":1.5},
                // 5 is not a multiple of 2: outside the image of qty * 2.
                {"ID3":6,"QTY":5,"HALF":2}]}],
        "queries":[{"name":"integer inverse","sql":sql,"parameters":[],"expected":[
            {"identifier":1,"qty":2,"amount":3},
            {"identifier":2,"qty":null,"amount":4}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn rule_five_with_a_zero_factor_or_a_fractional_offset_on_an_integer() {
    assert_errors(
        &deals("t.ID=t.id.key[1]\nt.QTY=t.qty*0\nt.AMOUNT=t.amount").rebuild(),
        &["Deal.qty: колонка QTY хранит qty * 0; у умножения нет обратной, задайте :with_inverse"],
    );
    let model = deals("t.ID=t.id.key[1]\nt.QTY=t.qty+0.5\nt.AMOUNT=t.amount");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let fixture = json!({
        "tables":[{"database":"dwh","name":"DEALS","fields":[
            {"name":"ID","kind":"number"},{"name":"QTY","kind":"number"},
            {"name":"AMOUNT","kind":"number"}],
            "rows":[{"ID":1,"QTY":2.5,"AMOUNT":1},{"ID":2,"QTY":3,"AMOUNT":1}]}],
        "queries":[{"name":"fractional offset","sql":sql,"parameters":[],"expected":[
            {"identifier":1,"qty":2,"amount":1},
            {"identifier":2,"qty":null,"amount":1}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn a_null_not_added_by_a_lookup_must_fit_the_promised_type() {
    // An explicit inverse whose body may be null is not a key lookup: its
    // null does not fit the nonnull amount, at the top level and inside a
    // tuple component.
    assert_errors(
        &deals(
            "t.ID=t.id.key[1]\nt.QTY=t.qty\nt.AMOUNT=(t.amount*1):with_inverse(function(v) return v/(v*0+1) end)",
        )
        .rebuild(),
        &["Deal.amount: восстановленное значение имеет тип Null | Number, а свойство — Number"],
    );
    assert_errors(
        &keyed(
            "t.ID=t.id.key[1]\nt.QTY=t.qty\nt.AMOUNT=t.amount\nt.SRC=t.key.src\nt.N=(t.key.n*1):with_inverse(function(v) return v/(v*0+1) end)",
        )
        .rebuild(),
        &["Deal.key: восстановленное значение имеет тип { n: Null | Number, src: String }, а свойство — { n: Number, src: String }"],
    );
}

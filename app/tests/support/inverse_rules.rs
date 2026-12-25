//! Rules 5–7 of semantics §5.4.1 and `:with_inverse` (reverse-sources.md
//! «Правила вывода», «Явная обратная формула», «Части и посторонние
//! строки»): exact diagnostics, explanations and executed SQL.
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

/// `Deal` with a string key and an amount; `COLUMNS` and `RECOVERY` are
/// replaced by the table columns and the `require_storage` call of a test.
const DEALS: &str = r#"

local deals=tq.namespace('deals')
deals.Deal=tq.dimension{key=tq.String}
local deal=deals.Deal:with_namespace(deals)
deal.identifier=deal.id.key[1]
deal:declare('amount',tq.Number)
tq.use(deals)
local dwh=tq.namespace('dwh')
local t=deals.Deal:materialized_as{database='dwh',table='DEALS'}
COLUMNS
dwh.DEALS=t
deals.Deal:require_storage{from={dwh.DEALS}}
return deals.Deal
"#;

fn deals(columns: &str) -> Model {
    Model::new(&[("demo/model.lua", &DEALS.replace("COLUMNS", columns))])
}

fn deals_fixture(sql: &str, columns: Value, rows: Value, expected: Value) -> Value {
    json!({"tables":[{"database":"dwh","name":"DEALS","fields":columns,"rows":rows}],
        "queries":[{"name":"recovered deals","sql":sql,"parameters":[],"expected":expected}]})
}

#[test]
fn rule_five_inverts_multiplication_by_a_literal() {
    let model = deals("t.DEAL_ID=t.id.key[1]\nt.AMOUNT_CENTS=t.amount*100");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let fixture = deals_fixture(
        &sql,
        json!([{"name":"DEAL_ID","kind":"string"},{"name":"AMOUNT_CENTS","kind":"number"}]),
        json!([{"DEAL_ID":"a","AMOUNT_CENTS":250},{"DEAL_ID":"b","AMOUNT_CENTS":null}]),
        json!([{"identifier":"a","amount":2.5},{"identifier":"b","amount":null}]),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn rule_five_inverts_offsets_negation_and_their_composition() {
    let model = deals("t.DEAL_ID=t.id.key[1]\nt.SHIFTED=(-t.amount+5)*2");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let fixture = deals_fixture(
        &sql,
        json!([{"name":"DEAL_ID","kind":"string"},{"name":"SHIFTED","kind":"number"}]),
        // (-amount + 5) * 2 = 4 for amount 3.
        json!([{"DEAL_ID":"a","SHIFTED":4}]),
        json!([{"identifier":"a","amount":3}]),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn division_names_the_operation_and_with_inverse_recovers_it() {
    let failing = deals("t.DEAL_ID=t.id.key[1]\nt.AMOUNT=t.amount/100");
    assert_errors(
        &failing.rebuild(),
        &["Deal.amount: колонка AMOUNT хранит amount / 100; у деления нет обратной, задайте :with_inverse"],
    );
    let rounded = deals("t.DEAL_ID=t.id.key[1]\nt.AMOUNT=t.amount:round()");
    assert_errors(
        &rounded.rebuild(),
        &["Deal.amount: колонка AMOUNT хранит round(amount); у round нет обратной, задайте :with_inverse"],
    );
    let model =
        deals("t.DEAL_ID=t.id.key[1]\nt.AMOUNT=(t.amount/100):with_inverse(function(v) return v*100 end)");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let fixture = deals_fixture(
        &sql,
        json!([{"name":"DEAL_ID","kind":"string"},{"name":"AMOUNT","kind":"number"}]),
        json!([{"DEAL_ID":"a","AMOUNT":2.5}]),
        json!([{"identifier":"a","amount":250}]),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn an_explicit_inverse_composes_with_rule_five() {
    // The column stores (amount / 100) * 10; rule 5 undoes `* 10`, the
    // explicit inverse undoes the division.
    let model = deals(
        "t.DEAL_ID=t.id.key[1]\nt.AMOUNT=(t.amount/100):with_inverse(function(v) return v*100 end)*10",
    );
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let fixture = deals_fixture(
        &sql,
        json!([{"name":"DEAL_ID","kind":"string"},{"name":"AMOUNT","kind":"number"}]),
        json!([{"DEAL_ID":"a","AMOUNT":25}]),
        json!([{"identifier":"a","amount":250}]),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let tables = schema(&model);
    assert_eq!(
        tables[0]["recoveries"][0]["fields"],
        json!([
            {"field":"amount","rule":"with_inverse","source":"dwh.DEALS","columns":["AMOUNT"],
             "row_key":["DEAL_ID"],
             "premises":["правило 5: amount / 100 * 10","amount / 100: with_inverse"]},
            {"field":"id.key","rule":"direct read","source":"dwh.DEALS","columns":["DEAL_ID"],
             "row_key":["DEAL_ID"],"premises":[]}])
    );
}

#[test]
fn with_inverse_checks_its_input_and_result_types() {
    let two_inputs = deals("t.DEAL_ID=t.id.key[1]\nt.AMOUNT=(t.amount+t.id.key[1]:to_number()):with_inverse(function(v) return v end)");
    assert_errors(
        &two_inputs.rebuild(),
        &["with_inverse: у формулы должен быть ровно один вход-метрика; остальное — литералы"],
    );
    let wrong_type = deals(
        "t.DEAL_ID=t.id.key[1]\nt.AMOUNT=(t.amount/100):with_inverse(function(v) return v:to_string() end)",
    );
    assert_errors(
        &wrong_type.rebuild(),
        &["with_inverse: обратная должна вернуть Number, а возвращает String"],
    );
    let other_metric = deals(
        "t.DEAL_ID=t.id.key[1]\nt.AMOUNT=(t.amount/100):with_inverse(function(v) return t.amount end)",
    );
    assert_errors(
        &other_metric.rebuild(),
        &["with_inverse: функция должна вернуть выражение от своего аргумента и литералов"],
    );
}

#[test]
fn a_key_with_an_explicit_inverse_stays_a_row_key() {
    let model = deals(
        "t.CODE=(t.id.key[1]..'-x'):with_inverse(function(c) return c:split_part('-x',1) end)\nt.AMOUNT=t.amount",
    );
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    assert!(
        sql_execution::profile(&sql).occurrences("function:ROW_NUMBER") == 0,
        "{sql}"
    );
    let fixture = deals_fixture(
        &sql,
        json!([{"name":"CODE","kind":"string"},{"name":"AMOUNT","kind":"number"}]),
        json!([{"CODE":"a-x","AMOUNT":1},{"CODE":"bc-x","AMOUNT":2}]),
        json!([{"identifier":"a","amount":1},{"identifier":"bc","amount":2}]),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let tables = schema(&model);
    assert_eq!(
        tables[0]["row_key"],
        json!({"rule":"injective metric","columns":["CODE"],
            "premises":["Deal.id.key: inverse = true","id.key .. \"-x\": with_inverse"]})
    );
    assert_eq!(
        tables[0]["recoveries"][0]["fields"][1],
        json!({"field":"id.key","rule":"with_inverse","source":"dwh.DEALS","columns":["CODE"],
            "row_key":["CODE"],"premises":["id.key .. \"-x\": with_inverse"]})
    );
}

/// Orders of users and bots whose IDs overlap (reverse-sources.md, rule 6).
const PARTIES: &str = r#"

local ns=tq.namespace('parties')
ns.User=tq.dimension{key=tq.Number}; ns.Bot=tq.dimension{key=tq.Number}; ns.Order=tq.dimension{key=tq.Number}
local user=ns.User:with_namespace(ns);
local bot=ns.Bot:with_namespace(ns);
ns.Actor=tq.one_of{ns.User,ns.Bot}
ns.Actor:with_namespace(ns).key=ns.Actor:case{{ns.Actor:is(ns.User),user.id.key[1]},{ns.Actor:is(ns.Bot),bot.id.key[1]}}
local order=ns.Order:with_namespace(ns)

order:declare('party',ns.Actor|nil)
tq.use(ns)
local dwh=tq.namespace('dwh')
local u=ns.User:materialized_as{database='main',table='USERS'}
u.ID=u.id.key[1]
dwh.USERS=u
local b=ns.Bot:materialized_as{database='main',table='BOTS'}
b.ID=b.id.key[1]
dwh.BOTS=b
local o=ns.Order:materialized_as{database='main',table='ORDERS'}
o.ORDER_ID=o.id.key[1]
o.PARTY_ID=o.party.key
DISCRIMINATOR
dwh.ORDERS=o
ns.User:require_storage{from={dwh.USERS}}
ns.Bot:require_storage{from={dwh.BOTS}}
ns.Order:require_storage{from={dwh.ORDERS}}
local shown=tq.file_namespace('shown')
local view=ns.Order:with_namespace(shown)
view.identifier=order.id.key[1];view.user=order.party:is(ns.User);view.bot=order.party:is(ns.Bot)
return ns.Order:with_namespace(shown)
"#;

#[test]
fn rule_six_recovers_a_union_reference_from_a_case_discriminator() {
    let failing = Model::new(&[("demo/model.lua", &PARTIES.replace("DISCRIMINATOR", ""))]);
    assert_errors(
        &failing.rebuild(),
        &["Order.party: Bot | User имеют пересекающиеся ID; нужна колонка-различитель ветви или ключ, уникальный на объединении"],
    );
    let model = Model::new(&[(
        "demo/model.lua",
        &PARTIES.replace(
            "DISCRIMINATOR",
            "o.PARTY_KIND=ns.Order:case{{o.party:is(ns.User),'user'},{o.party:is(ns.Bot),'bot'}}",
        ),
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let tables = schema(&model);
    let orders = tables
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["table"] == "ORDERS")
        .expect("ORDERS");
    assert_eq!(
        orders["recoveries"][0]["fields"].as_array().unwrap().iter()
            .find(|f| f["field"] == "party").expect("party field").clone(),
        json!({"field":"party","rule":"reference","source":"dwh.ORDERS",
            "columns":["PARTY_ID","PARTY_KIND"],"row_key":["ORDER_ID"],
            "premises":["User.id.key: inverse = true","Bot.id.key: inverse = true",
                "различитель ветви: PARTY_KIND",
                "правило 6: case{{party:is(User), \"user\"}, {party:is(Bot), \"bot\"}}"]})
    );
    // Equal IDs 42 of a user and a bot stay different facts; 7 is dangling.
    let sql = compile(&model);
    let fixture = json!({"tables":[
        {"database":"main","name":"USERS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":42}]},
        {"database":"main","name":"BOTS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":42}]},
        {"database":"main","name":"ORDERS","fields":[{"name":"ORDER_ID","kind":"number"},
         {"name":"PARTY_ID","kind":"number"},{"name":"PARTY_KIND","kind":"string"}],
         "rows":[{"ORDER_ID":1,"PARTY_ID":42,"PARTY_KIND":"user"},
                 {"ORDER_ID":2,"PARTY_ID":42,"PARTY_KIND":"bot"},
                 {"ORDER_ID":3,"PARTY_ID":7,"PARTY_KIND":"user"},
                 {"ORDER_ID":4,"PARTY_ID":null,"PARTY_KIND":null}]}],
        "queries":[{"name":"discriminated parties","sql":sql,"parameters":[],"expected":[
            {"identifier":1,"user":true,"bot":false},{"identifier":2,"user":false,"bot":true},
            {"identifier":3,"user":false,"bot":false},{"identifier":4,"user":false,"bot":false}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn rule_six_case_column_discriminates_the_row_key_of_a_union_table() {
    let actors = |kind: &str| {
        PARTIES.replace("DISCRIMINATOR", "").replace(
            "dwh.ORDERS=o",
            &format!(
                "dwh.ORDERS=o\nlocal a=ns.Actor:materialized_as{{database='main',table='ACTORS'}}\na.ACTOR_ID=a.key\n{kind}\ndwh.ACTORS=a"
            ),
        )
        .replace("ns.Order:require_storage{from={dwh.ORDERS}}", "")
    };
    assert_errors(
        &Model::new(&[("demo/model.lua", &actors(""))]).rebuild(),
        &["table main.ACTORS: ключ строки ACTORS не выведен: Bot | User имеют пересекающиеся ID; нужен различитель ветви или key"],
    );
    let report = Model::new(&[(
        "demo/model.lua",
        &actors("a.KIND=ns.Actor:case{{ns.Actor:is(ns.User),'user'},{ns.Actor:is(ns.Bot),'bot'}}"),
    )])
    .rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
}

/// Robux purchases stored in three part tables, split by the literal of
/// `method` (reverse-sources.md «Части и посторонние строки»).
const ROBUX: &str = r#"

local payments=tq.namespace('payments')
payments.Robux=tq.dimension{key=tq.String}
local robux=payments.Robux:with_namespace(payments)
robux.identifier=robux.id.key[1]
robux:declare('amount',tq.Number)
robux:declare('method',tq.value(tq.String,'giftcard')|tq.value(tq.String,'superpass')|tq.value(tq.String,'withdrawal'))
robux:declare('code',tq.String|nil)
tq.use(payments)
local Robux=payments.Robux
local dwh=tq.namespace('dwh')
local g=Robux:filter(Robux.method:eq('giftcard')):materialized_as{database='main',table='GIFTCARDS'}
g.ID=g.id.key[1]
g.AMOUNT=g.amount
dwh.GIFTCARDS=g
local s=Robux:filter(Robux.method:eq('superpass')):materialized_as{database='main',table='SUPERPASSES'}
s.ID=s.id.key[1]
s.AMOUNT=s.amount
dwh.SUPERPASSES=s
local w=Robux:filter(Robux.method:eq('withdrawal')):materialized_as{database='main',table='WITHDRAWALS'}
w.ID=w.id.key[1]
w.AMOUNT=w.amount
@WCOLUMNS@
dwh.WITHDRAWALS=w
Robux:with_namespace(payments:only{'identifier','amount','method'}):require_storage{from={@PARTS@}}
local shown=tq.file_namespace('shown')
local view=Robux:with_namespace(shown)
view.identifier=robux.id.key[1];view.amount=robux.amount;view.method=robux.method
return Robux:with_namespace(shown)
"#;

fn robux(withdrawals: &str, from: &str) -> Model {
    Model::new(&[(
        "demo/model.lua",
        &ROBUX
            .replace("@WCOLUMNS@", withdrawals)
            .replace("@PARTS@", from),
    )])
}

const ALL_PARTS: &str = "dwh.GIFTCARDS,dwh.SUPERPASSES,dwh.WITHDRAWALS";

fn robux_fixture(sql: &str, withdrawals: Value) -> Value {
    json!({"tables":[
        {"database":"main","name":"GIFTCARDS","fields":[{"name":"ID","kind":"string"},
         {"name":"AMOUNT","kind":"number"}],"rows":[{"ID":"g1","AMOUNT":10}]},
        {"database":"main","name":"SUPERPASSES","fields":[{"name":"ID","kind":"string"},
         {"name":"AMOUNT","kind":"number"}],"rows":[{"ID":"s1","AMOUNT":20}]},
        withdrawals],
        "queries":[{"name":"robux parts","sql":sql,"parameters":[],"expected":[
            {"identifier":"g1","amount":10,"method":"giftcard"},
            {"identifier":"s1","amount":20,"method":"superpass"},
            {"identifier":"w1","amount":30,"method":"withdrawal"}]}]})
}

#[test]
fn rule_seven_assembles_three_parts_and_derives_the_row_condition() {
    let model = robux("w.METHOD=w.method", ALL_PARTS);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    // The withdrawals table also holds rows of other methods; METHOD stores
    // the filtered metric, so its rows are restricted to 'withdrawal'.
    let fixture = robux_fixture(
        &sql,
        json!({"database":"main","name":"WITHDRAWALS","fields":[{"name":"ID","kind":"string"},
            {"name":"AMOUNT","kind":"number"},{"name":"METHOD","kind":"string"}],
            "rows":[{"ID":"w1","AMOUNT":30,"METHOD":"withdrawal"},
                    {"ID":"x1","AMOUNT":40,"METHOD":"cash"}]}),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let tables = schema(&model);
    let parts = "dwh.GIFTCARDS, dwh.SUPERPASSES, dwh.WITHDRAWALS";
    let partition = format!("части {parts} разбивают Robux по литералам Robux.method");
    let rows = "dwh.WITHDRAWALS: строки выведены из фильтра хранимого множества";
    assert_eq!(
        tables[0]["recoveries"][0]["fields"].as_array().unwrap().iter()
            .find(|f| f["field"] == "method").expect("method recovery"),
        &json!({"field":"method","rule":"parts","source":parts,"columns":[],"row_key":[],
            "premises":[partition,"dwh.GIFTCARDS: part filter","dwh.SUPERPASSES: part filter",
                "dwh.WITHDRAWALS: part filter",rows]})
    );
}

#[test]
fn rule_seven_uses_the_table_inverse_for_an_underivable_row_condition() {
    let model = robux(
        "w.CODE=w.code\nw:with_inverse(function(rows) return rows:filter(rows.CODE:is('W1','W2')) end)",
        ALL_PARTS,
    );
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let fixture = robux_fixture(
        &sql,
        json!({"database":"main","name":"WITHDRAWALS","fields":[{"name":"ID","kind":"string"},
            {"name":"AMOUNT","kind":"number"},{"name":"CODE","kind":"string"}],
            "rows":[{"ID":"w1","AMOUNT":30,"CODE":"W2"},
                    {"ID":"x1","AMOUNT":40,"CODE":"C1"}]}),
    );
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn rule_seven_reports_overlapping_and_non_covering_parts() {
    assert_errors(
        &robux("", "dwh.GIFTCARDS,dwh.SUPERPASSES").rebuild(),
        &["Robux: не доказано, что части dwh.GIFTCARDS, dwh.SUPERPASSES покрывают Robux"],
    );
    let overlapping = ROBUX
        .replace("@WCOLUMNS@", "")
        .replace(
            "Robux:filter(Robux.method:eq('withdrawal'))",
            "Robux:filter(Robux.amount:gt(10))",
        )
        .replace("@PARTS@", ALL_PARTS);
    assert_errors(
        &Model::new(&[("demo/model.lua", &overlapping)]).rebuild(),
        &["Robux: не доказано, что части dwh.GIFTCARDS и dwh.WITHDRAWALS не пересекаются"],
    );
}

#[test]
fn a_table_inverse_cannot_read_an_unused_column() {
    let model = robux(
        "w.CODE=tq.unused\nw:with_inverse(function(rows) return rows:filter(rows.CODE:is('W1')) end)",
        ALL_PARTS,
    );
    // The read fails at the inverse; the table and `require_storage`, which selected
    // the failed table, forward that cause without repeating it.
    assert_errors(
        &model.rebuild(),
        &["колонка CODE помечена tq.unused и не читается"],
    );
}

const ITEM_SCHEMA: &str = r#"
local n=tq.namespace('base')
n.Item=tq.dimension{key=tq.Integer}
local item=n.Item:with_namespace(n)
item.identifier=item.id.key[1]
item:declare('tag',tq.Integer|nil)
"#;

fn item_table(bindings: &str) -> String {
    format!(
        "local n=tq.use('base')
local db=tq.namespace('store')
local t=n.Item:materialized_as{{database='fixture',table='ITEM'}}
t.ID=n.Item.id.key[1]
{bindings}
db.Item=t
n.Item:require_storage{{from={{db.Item}}}}
return n.Item"
    )
}

#[test]
fn publication_resolves_a_table_inverse_in_either_module_order() {
    for predicate in ["rows.TAG:is()", "rows.TAG:is_not():not_()"] {
        let table = item_table(&format!(
            "t.TAG=n.Item.tag\nt:with_inverse(function(rows) return rows:filter({predicate}) end)"
        ));
        for schema in ["a.lua", "z.lua"] {
            let model = Model::new(&[(schema, ITEM_SCHEMA), ("demo/model.lua", &table)]);
            assert_errors(&model.check(), &[]);
            let fixture = json!({
                "tables": [{"database":"fixture","name":"ITEM",
                    "fields":[{"name":"ID","kind":"integer"},{"name":"TAG","kind":"integer"}],
                    "rows":[{"ID":1,"TAG":null},{"ID":2,"TAG":3}]}],
                "queries": [{"name":predicate,"sql":compile(&model),"parameters":[],
                    "expected":[{"identifier":1,"tag":null}]}]
            });
            assert_eq!(sql_execution::check(&fixture, false), 1);
        }
    }
}

#[test]
fn publication_follows_inverse_input_failure_and_repair_without_replaying_the_table() {
    let table = item_table(
        "t.TAG=n.Item.tag\nt:with_inverse(function(rows) return rows:filter(rows.TAG:is()) end)",
    );
    let model = Model::new(&[("z.lua", ITEM_SCHEMA), ("demo/model.lua", &table)]);
    assert_errors(&model.check(), &[]);
    let initial = compile(&model);
    let broken = model.save("z.lua", &ITEM_SCHEMA.replace("'tag'", "'other'"));
    assert_errors(&broken, &["no metric tag"]);
    let failed = model.command(&["sql", "demo/model.lua"]);
    assert!(!failed.status.success() && failed.stdout.is_empty(), "{failed:?}");
    assert_errors(&model.save("z.lua", ITEM_SCHEMA), &[]);
    assert_eq!(compile(&model), initial);
    assert_eq!(module_executions(&model.0, "demo.model"), 1);
}

#[test]
fn publication_resolves_a_full_binding_before_its_schema() {
    let table = item_table("local row=t:row{TAG=tq.Integer|nil}\nt[row.TAG]=n.Item.tag");
    let model = Model::new(&[("z.lua", ITEM_SCHEMA), ("demo/model.lua", &table)]);
    assert_errors(&model.check(), &[]);
    assert!(compile(&model).contains("\"TAG\""));
}

#[test]
fn publication_reports_only_the_broken_column_at_its_use() {
    for (bindings, cause) in [
        (
            "t.TAG=n.Item.tag\nt:with_inverse(function(rows) return rows:filter(rows.WRONG:is()) end)",
            "rows.WRONG: у таблицы нет колонки WRONG",
        ),
        (
            "local row=t:row{TAG=tq.Integer|nil}\nt[row.UNKNOWN]=n.Item.tag",
            "row.UNKNOWN: колонка не объявлена в t:row",
        ),
    ] {
        let table = item_table(bindings);
        let model = Model::new(&[("z.lua", ITEM_SCHEMA), ("demo/model.lua", &table)]);
        let report = model.rebuild();
        assert_errors(&report, &[cause]);
        let error = &report["errors"][0];
        assert_eq!(error["line"], 6);
        assert!(error["path"].as_str().unwrap().ends_with("model.lua"));
    }
}

#[test]
fn publication_preserves_unused_across_factory_calls() {
    let helper = r#"
local n=tq.namespace('base')
local db=tq.namespace('store')
tq.namespace('helpers').create=function(marker)
  assert(rawequal(tq.unused,marker))
  local t=n.Item:materialized_as{database='fixture',table='ITEM'}
  local item=n.Item:with_namespace(n)
  t.ID=item.id.key[1]
  t.TAG=item.tag
  t.EXTRA=tq.unused
  t.SPARE=marker
  db.Item=t
  item:require_storage{from={db.Item}}
end
"#;
    let caller = "local n=tq.use('base')\ntq.namespace('helpers').create(tq.unused)\nreturn n.Item";
    let model = Model::new(&[
        ("factory.lua", helper),
        ("demo/model.lua", caller),
        ("z.lua", ITEM_SCHEMA),
    ]);
    assert_errors(&model.check(), &[]);
    let sql = compile(&model);
    assert!(!sql.contains("EXTRA") && !sql.contains("SPARE"), "{sql}");
}

/// The cells of the logical names `prefix::*` the module declares.
fn logical_cells(report: &Value, prefix: &str) -> Value {
    let cells = report["cells"]["demo.model"]
        .as_object()
        .expect("module cells")
        .iter()
        .filter(|(name, _)| name.starts_with(prefix))
        .map(|(name, cell)| (name.clone(), cell.clone()))
        .collect::<serde_json::Map<_, _>>();
    assert!(!cells.is_empty(), "{report}");
    Value::Object(cells)
}

#[test]
fn changing_an_inverse_or_a_table_keeps_the_logical_cells() {
    let model =
        deals("t.DEAL_ID=t.id.key[1]\nt.AMOUNT=(t.amount/100):with_inverse(function(v) return v*100 end)");
    let before = model.rebuild();
    assert_eq!(before["errors"], json!([]), "{before}");
    let changed = model.save(
        "demo/model.lua",
        &DEALS.replace(
            "COLUMNS",
            "t.DEAL_ID=t.id.key[1]\nt.AMOUNT=(t.amount/100):with_inverse(function(v) return 100*v end)\nt.RAW=tq.unused",
        ),
    );
    assert_eq!(changed["errors"], json!([]), "{changed}");
    assert_eq!(
        logical_cells(&changed, "deals::"),
        logical_cells(&before, "deals::")
    );
    assert_ne!(
        changed["cells"]["demo.model"]["dwh::DEALS"],
        before["cells"]["demo.model"]["dwh::DEALS"]
    );
    // A published formula owns its inverse: changing it changes only that
    // metric's cell.
    let published = |inverse: &str| {
        DEALS
            .replace("tq.use(deals)", &format!("deal.code=(deal.id.key[1]..'-x'):with_inverse(function(c) return {inverse} end)\ntq.use(deals)"))
            .replace("COLUMNS", "t.CODE=t.code\nt.AMOUNT=t.amount")
    };
    let first = model.save("demo/model.lua", &published("c:split_part('-x',1)"));
    assert_eq!(first["errors"], json!([]), "{first}");
    let second = model.save("demo/model.lua", &published("c:split_part('-',1)"));
    assert_eq!(second["errors"], json!([]), "{second}");
    let (mut first, mut second) = (
        logical_cells(&first, "deals::"),
        logical_cells(&second, "deals::"),
    );
    let code = |cells: &mut Value| {
        let key = cells
            .as_object()
            .unwrap()
            .keys()
            .find(|name| name.starts_with("deals::code"))
            .cloned()
            .expect("published code");
        cells.as_object_mut().unwrap().remove(&key).unwrap()
    };
    assert_ne!(code(&mut first), code(&mut second));
    assert_eq!(first, second);
}

/// Review 8, step 6.3: rule 5 on Integer. `x * c` keeps the type: a value
/// that is not a multiple of `c` is outside the image and gives null; a
/// fractional literal is inverted the same way; `x * 0` has no inverse.
#[test]
fn rule_five_on_integers_keeps_the_type_and_rejects_zero() {
    let model = |column: &str| {
        Model::new(&[(
            "demo/model.lua",
            &format!(
                r#"

local s=tq.namespace('s')
tq.use(s)
s.Deal=tq.dimension{{key=tq.Integer}}
local Deal=s.Deal
Deal:with_namespace(s).identifier=Deal:with_namespace(s).id.key[1]
Deal:with_namespace(s):declare('amount',tq.Integer)
local dwh=tq.namespace('dwh')
local t=Deal:materialized_as{{database='dwh',table='DEALS'}}
t.ID=t.id.key[1]
t.X={column}
dwh.DEALS=t
Deal:require_storage{{from={{dwh.DEALS}}}}
return Deal
"#
            ),
        )])
    };
    for (column, rows, expected) in [
        (
            "t.amount*100",
            json!([{"ID":1,"X":300},{"ID":2,"X":250}]),
            json!([{"identifier":1,"amount":3},{"identifier":2,"amount":null}]),
        ),
        (
            "t.amount*0.5",
            json!([{"ID":1,"X":3.5},{"ID":2,"X":1.25}]),
            json!([{"identifier":1,"amount":7},{"identifier":2,"amount":null}]),
        ),
    ] {
        let model = model(column);
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{column}: {report}");
        let fixture = json!({"tables":[{"database":"dwh","name":"DEALS","fields":[
            {"name":"ID","kind":"number"},{"name":"X","kind":"number"}],"rows":rows}],
            "queries":[{"name":column,"sql":compile(&model),"parameters":[],"expected":expected}]});
        assert_eq!(sql_execution::check(&fixture, false), 1, "{column}");
    }
    assert_errors(
        &model("t.amount*0").rebuild(),
        &["Deal.amount: колонка X хранит amount * 0; у умножения нет обратной, задайте :with_inverse"],
    );
}

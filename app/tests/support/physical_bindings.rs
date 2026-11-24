//! Physical bindings: skipped tables in `schema`, history-independent recovery
//! messages and decoder reads of a property of a fact found by `inverse`.
use super::*;

/// Every diagnostic as `file:line: message`, sorted, relative to the model.
fn sites(model: &Model, report: &Value) -> Vec<String> {
    let mut sites = report["errors"]
        .as_array()
        .expect("diagnostic array")
        .iter()
        .map(|error| {
            let path = std::path::Path::new(error["path"].as_str().unwrap());
            let path = path.strip_prefix(&model.0).unwrap_or(path);
            format!(
                "{}:{}: {}",
                path.display(),
                error["line"],
                error["message"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>();
    sites.sort();
    sites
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

const HOT_SCHEMA: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('hot')
ns.Row=tq.dimension()
ns.Row:with_namespace(ns):declare('id',tq.Integer)
return true
"#;

const HOT_STORAGE: &str = r#"
local tq=require('typeql')
local schema=tq.namespace('hot')
local stable=tq.namespace('stable')
stable.Row=tq.dimension()
local row=stable.Row:with_namespace(stable)
row:declare('id',tq.Integer)
row:materialized_as{database='main',table='unaffected'}
return schema.Row:with_namespace(schema):materialized_as{database='main',table='source'}
"#;

#[test]
fn schema_reports_a_table_that_became_invalid_and_keeps_the_others() {
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.schema'); require('demo.storage'); return true",
        ),
        ("demo/schema.lua", HOT_SCHEMA),
        ("demo/storage.lua", HOT_STORAGE),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let id = json!({"name":"id","column":"ID","kind":"number","type":"Integer",
        "returns":"Integer","nullable":false,"unique":false});
    let unaffected =
        json!({"name":"Row","schema":"main","table":"unaffected","fields":[id.clone()]});
    assert_eq!(
        schema(&model),
        json!([
            {"name":"Row","schema":"main","table":"source","fields":[id]},
            unaffected.clone()
        ])
    );
    // The domain stops being a dimension; the storage module is not re-executed.
    let broken = HOT_SCHEMA.replace("ns.Row=tq.dimension()", "ns.Row=tq.Integer");
    let edit = model.save("demo/schema.lua", &broken);
    assert_eq!(edit["attempt"]["modules"], json!(["demo.schema"]));
    assert_eq!(
        sites(&model, &edit),
        [
            "demo/schema.lua:5: declare requires a declared base dimension",
            "demo/storage.lua:9: stored column must represent a metric",
        ]
    );
    assert_eq!(
        schema(&model),
        json!([
            {"schema":"main","table":"source",
             "skipped":"stored column must represent a metric"},
            unaffected
        ])
    );
}

const P4_SCHEMA: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('rs')
ns.User=tq.dimension(); ns.Bot=tq.dimension(); ns.Order=tq.dimension()
local user=ns.User:with_namespace(ns)
user:declare('email',tq.String,{inverse=true})
user:declare('actor',ns.User)
local order=ns.Order:with_namespace(ns)
order:declare('id',tq.Number,{inverse=true})
order:declare('fk',tq.String)
order:declare('buyer',ns.User|nil)
return true
"#;

const P4_STORAGE: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('rs')
local user=ns.User:with_namespace(ns)
local order=ns.Order:with_namespace(ns)
return {
  people=user:materialized_as{database='main',table='people'},
  archive=user:with_namespace(ns:only{'email'}):materialized_as{database='main',table='archive'},
  orders=order:with_namespace(ns:only{'id','fk'}):materialized_as{database='main',table='orders'}
}
"#;

fn p4_recovery(table: &str) -> String {
    format!(
        r#"
local tq=require('typeql')
local tables=require('demo.storage')
local ns=tq.namespace('rs')
ns.User:with_namespace(ns:only{{'email'}}):from(tables.{table},function(read)
  local raw=read:with_namespace(tables.{table}.columns)
  local out=read:with_namespace(tq.file_namespace('decoded'))
  out.email=raw.email
  return out
end,{{identity='email'}})
return true
"#
    )
}

fn p4_lookup(sources: &str) -> String {
    format!(
        r#"
local tq=require('typeql')
local tables=require('demo.storage')
local ns=tq.namespace('rs')
local user=ns.User:with_namespace(ns)
local order=ns.Order:with_namespace(ns)
order:from({{{sources}}},function(read)
  local raw=read.orders:with_namespace(tables.orders.columns)
  local out=read.orders:with_namespace(tq.file_namespace('decoded'))
  out.id=raw.id
  out.fk=raw.fk
  out.buyer=user.email:inverse(raw.fk)
  return out
end,{{identity='id'}})
return order:with_namespace(ns:only{{'id','buyer'}})
"#
    )
}

/// Builds the model, breaks the people table without re-executing its
/// storage module and returns the warm and the cold diagnostics.
fn broken_source_reports(sources: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let people = p4_recovery("people");
    let archive = p4_recovery("archive");
    let lookup = p4_lookup(sources);
    let files = |schema: &str| {
        Model::new(&[
            (
                "demo/model.lua",
                "require('demo.schema'); require('demo.r_people'); require('demo.r_archive'); return require('demo.a')",
            ),
            ("demo/schema.lua", schema),
            ("demo/storage.lua", P4_STORAGE),
            ("demo/r_people.lua", &people),
            ("demo/r_archive.lua", &archive),
            ("demo/a.lua", &lookup),
        ])
    };
    let warm = files(P4_SCHEMA);
    let initial = sites(&warm, &warm.rebuild());
    let broken = P4_SCHEMA.replace(
        "declare('actor',ns.User)",
        "declare('actor',ns.User|ns.Bot)",
    );
    let edit = warm.save("demo/schema.lua", &broken);
    assert_eq!(edit["attempt"]["modules"], json!(["demo.schema"]));
    let cold = files(&broken);
    let cold_report = cold.rebuild();
    (initial, sites(&warm, &edit), sites(&cold, &cold_report))
}

const DISCRIMINATOR: &str =
    "physical column actor needs a discriminator for facts from multiple nominal bases";

#[test]
fn recovery_over_a_source_that_became_invalid_reports_the_same_cause_warm_and_cold() {
    let (initial, warm, cold) = broken_source_reports("orders=tables.orders,people=tables.people");
    assert_eq!(initial, Vec::<String>::new());
    assert_eq!(warm, cold);
    assert_eq!(
        warm,
        [
            format!("demo/a.lua:7: {DISCRIMINATOR}"),
            format!("demo/r_people.lua:5: {DISCRIMINATOR}"),
            format!("demo/storage.lua:7: {DISCRIMINATOR}"),
        ]
    );
}

#[test]
fn lookup_over_an_invalid_candidate_keeps_the_same_report_warm_and_cold() {
    let (initial, warm, cold) =
        broken_source_reports("orders=tables.orders,people=tables.people,archive=tables.archive");
    assert_eq!(
        initial,
        ["demo/a.lua:7: ambiguous physical implementations for inverse lookup"]
    );
    assert_eq!(warm, cold);
    assert_eq!(
        warm,
        [
            format!("demo/a.lua:7: {DISCRIMINATOR}"),
            format!("demo/r_people.lua:5: {DISCRIMINATOR}"),
            format!("demo/storage.lua:7: {DISCRIMINATOR}"),
        ]
    );
}

/// The StarPets migration example: the order decoder reads the label of the
/// party it finds by key.
const PARTY_ORDERS: &str = r#"local tq = require("typeql")
local probe = tq.namespace("probe")
probe.Party = tq.dimension()
local Party = probe.Party:with_namespace(probe)
Party:declare("id", tq.String, {inverse = true})
Party:declare("label", tq.String)
local parties = Party:materialized_as{database = "fixture", table = "parties"}
Party:from(parties, function(read)
  local raw = read:with_namespace(parties.columns)
  local out = read:with_namespace(tq.file_namespace("party_out"))
  out.id = raw.id
  out.label = raw.label
  return out
end, {identity = "id"})
probe.Order = tq.dimension()
local Order = probe.Order:with_namespace(probe)
Order:declare("id", tq.String, {inverse = true})
Order:declare("party", probe.Party | nil)
Order:declare("party_label", tq.String | nil)
local physical = probe.Order:with_namespace(tq.file_namespace("order_columns"))
physical:declare("id", tq.String)
physical:declare("party_id", tq.String)
local orders = physical:materialized_as{database = "fixture", table = "orders"}
Order:from({orders = orders, parties = parties}, function(reads)
  local raw = reads.orders:with_namespace(orders.columns)
  local out = reads.orders:with_namespace(tq.file_namespace("order_out"))
  local party = Party.id:inverse(raw.party_id)
  out.id = raw.id
  out.party = party
  out.party_label = party:with_namespace(probe).label
  return out
end, {identity = "id"})
return Order
"#;

fn party_order_errors(source: &str) -> Vec<String> {
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    sites(&model, &report)
}

fn assert_party_orders(source: &str) {
    let model = Model::new(&[("demo/model.lua", source)]);
    let check = model.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["errors"], json!([]));
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",json!({"selector":{"path": model.0.join("demo/model.lua")}}).to_string()]}),
    );
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [
                    {"database":"fixture","name":"parties","fields":[{"name":"id","kind":"string"},{"name":"label","kind":"string"}],
                     "rows":[{"id":"p1","label":"First party"},{"id":"p2","label":"Second party"}]},
                    {"database":"fixture","name":"orders","fields":[{"name":"id","kind":"string"},{"name":"party_id","kind":"string"}],
                     "rows":[{"id":"o1","party_id":"p1"},{"id":"o2","party_id":"missing"}]}
                ],
                "queries":[{"name":"property of an inverse fact","sql":query["sql"],"parameters":query["parameters"],
                            "expected":[{"id":"o1","party":"p1","party_label":"First party"},
                                        {"id":"o2","party":null,"party_label":null}]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn decoder_reads_a_property_of_a_fact_found_by_inverse() {
    assert_party_orders(PARTY_ORDERS);
}

#[test]
fn decoder_property_ignores_an_implementation_over_an_unselected_source() {
    // The archive decoder is not selected by the order decoder; SQL must not read it.
    assert_party_orders(&PARTY_ORDERS.replace(
        "probe.Order = tq.dimension()\n",
        r#"local archive = Party:materialized_as{database = "fixture", table = "archived_parties"}
Party:from(archive, function(read)
  local raw = read:with_namespace(archive.columns)
  local out = read:with_namespace(tq.file_namespace("archive_out"))
  out.id = raw.id
  out.label = raw.label
  return out
end, {identity = "id"})
probe.Order = tq.dimension()
"#,
    ));
}

#[test]
fn decoder_property_of_an_inverse_fact_needs_its_selected_source() {
    assert_eq!(
        party_order_errors(&PARTY_ORDERS.replace(
            "{orders = orders, parties = parties}",
            "{orders = orders}"
        )),
        ["demo/model.lua:24: inverse lookup needs an explicitly selected physical implementation"]
    );
}

#[test]
fn decoder_property_of_an_inverse_fact_rejects_two_implementations() {
    // The inverse by id has one implementation, the label has two.
    let source = PARTY_ORDERS
        .replace(
            "Party:declare(\"label\", tq.String)",
            "Party:declare(\"label\", tq.String)\nParty:declare(\"code\", tq.String, {inverse = true})",
        )
        .replace(
            "local parties = Party:materialized_as{database = \"fixture\", table = \"parties\"}",
            r#"local parties = Party:with_namespace(probe:only{"id", "label"}):materialized_as{database = "fixture", table = "parties"}
local coded = Party:with_namespace(probe:only{"code", "label"}):materialized_as{database = "fixture", table = "coded_parties"}
Party:with_namespace(probe:only{"code", "label"}):from(coded, function(read)
  local raw = read:with_namespace(coded.columns)
  local out = read:with_namespace(tq.file_namespace("coded_out"))
  out.code = raw.code
  out.label = raw.label
  return out
end, {identity = "code"})"#,
        )
        .replace(
            "Party:from(parties, function(read)",
            "Party:with_namespace(probe:only{\"id\", \"label\"}):from(parties, function(read)",
        )
        .replace(
            "{orders = orders, parties = parties}",
            "{orders = orders, parties = parties, coded = coded}",
        );
    assert_eq!(
        party_order_errors(&source),
        ["demo/model.lua:33: ambiguous physical implementations for property label of an inverse fact"]
    );
}

#[test]
fn decoder_property_of_a_logical_fact_not_found_by_inverse_is_rejected() {
    let source = PARTY_ORDERS
        .replace(
            "Order:declare(\"party_label\", tq.String | nil)",
            "Order:declare(\"party_label\", tq.String | nil)\nOrder:declare(\"owner\", probe.Party | nil)",
        )
        .replace(
            "out.party_label = party:with_namespace(probe).label",
            "out.party_label = reads.orders:with_namespace(probe).owner:with_namespace(probe).label",
        );
    assert_eq!(
        party_order_errors(&source),
        ["demo/model.lua:25: decoder needs an explicitly selected physical read; logical properties are not physical inputs"]
    );
}

#[test]
fn decoder_property_of_its_own_inverse_fact_is_a_cycle() {
    let source = PARTY_ORDERS.replace(
        "  out.label = raw.label\n",
        "  out.label = Party.id:inverse(raw.id):with_namespace(probe).label\n",
    );
    assert_eq!(
        party_order_errors(&source),
        [
            "demo/model.lua:24: inverse lookup needs an explicitly selected physical implementation",
            "demo/model.lua:8: cycle in physical implementation without a terminal read",
        ]
    );
}

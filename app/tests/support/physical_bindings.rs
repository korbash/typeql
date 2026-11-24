//! Physical bindings: skipped tables in `schema`, history-independent recovery
//! messages and properties of a fact found by its key (rule 4).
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
local tables=tq.namespace('hot_tables')
local unaffected=stable.Row:materialized_as{database='main',table='unaffected',key={'ID'}}
unaffected.ID=row.id
tables.UNAFFECTED=unaffected
local source=schema.Row:materialized_as{database='main',table='source',key={'ID'}}
source.ID=schema.Row:with_namespace(schema).id
tables.SOURCE=source
return true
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
    let id = json!({"name":"ID","column":"ID","kind":"number","type":"Integer",
        "returns":"Integer","nullable":false,"unique":false});
    let key = json!({"rule":"explicit key","columns":["ID"],"premises":[]});
    let unaffected = json!({"name":"Row","schema":"main","table":"unaffected",
        "fields":[id.clone()],"row_key":key.clone()});
    assert_eq!(
        schema(&model),
        json!([
            {"name":"Row","schema":"main","table":"source","fields":[id],"row_key":key},
            unaffected.clone()
        ])
    );
    // The domain stops being a dimension; the storage module is not re-executed.
    // The entry point requires the schema, so it executes again (§4.3).
    let broken = HOT_SCHEMA.replace("ns.Row=tq.dimension()", "ns.Row=tq.Integer");
    let edit = model.save("demo/schema.lua", &broken);
    assert_eq!(
        edit["attempt"]["modules"],
        json!(["demo.schema", "demo.model"])
    );
    assert_eq!(
        sites(&model, &edit),
        [
            "demo/schema.lua:5: declare requires a declared base dimension",
            "demo/storage.lua:13: declare requires a declared base dimension",
        ]
    );
    assert_eq!(
        schema(&model),
        json!([
            {"schema":"main","table":"source",
             "skipped":"declare requires a declared base dimension"},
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
order:declare('buyer',ns.User|nil)
return true
"#;

/// Line 8 stores the email of the actor; it becomes invalid when the actor
/// stops being a User.
const P4_STORAGE: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('rs')
local user=ns.User:with_namespace(ns)
local order=ns.Order:with_namespace(ns)
local people=ns.User:materialized_as{database='main',table='people'}
local tables=tq.namespace('rs_tables')
people.actor=user.actor:with_namespace(ns).email
people.email=user.email
tables.PEOPLE=people
local archive=ns.User:materialized_as{database='main',table='archive'}
archive.email=user.email
tables.ARCHIVE=archive
local orders=ns.Order:materialized_as{database='main',table='orders'}
orders.id=order.id
orders.fk=order.buyer:with_namespace(ns).email
tables.ORDERS=orders
return true
"#;

fn p4_recovery(table: &str) -> String {
    format!(
        r#"
local tq=require('typeql')
require('demo.storage')
local ns=tq.namespace('rs')
local tables=tq.namespace('rs_tables')
ns.User:with_namespace(ns:only{{'email'}}):from{{tables.{table}}}
return true
"#
    )
}

fn p4_lookup(sources: &str) -> String {
    format!(
        r#"
local tq=require('typeql')
require('demo.storage')
local ns=tq.namespace('rs')
local tables=tq.namespace('rs_tables')
local order=ns.Order:with_namespace(ns)
order:from{{{sources}}}
return order:with_namespace(ns:only{{'id','buyer'}})
"#
    )
}

/// Builds the model, breaks the people table without re-executing its
/// storage module and returns the initial, the warm and the cold diagnostics.
fn broken_source_reports(archive: bool, sources: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let people = p4_recovery("PEOPLE");
    let archived = if archive {
        p4_recovery("ARCHIVE")
    } else {
        "return true".to_owned()
    };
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
            ("demo/r_archive.lua", &archived),
            ("demo/a.lua", &lookup),
        ])
    };
    let warm = files(P4_SCHEMA);
    let initial = sites(&warm, &warm.rebuild());
    let broken = P4_SCHEMA.replace("declare('actor',ns.User)", "declare('actor',tq.String)");
    let edit = warm.save("demo/schema.lua", &broken);
    // Only the schema and the entry point that requires it execute (§4.3).
    assert_eq!(
        edit["attempt"]["modules"],
        json!(["demo.schema", "demo.model"])
    );
    let cold = files(&broken);
    let cold_report = cold.rebuild();
    (initial, sites(&warm, &edit), sites(&cold, &cold_report))
}

const NOT_APPLICABLE: &str = "metric email is not applicable to receiver domain";

#[test]
fn recovery_over_a_source_that_became_invalid_reports_the_same_cause_warm_and_cold() {
    let (initial, warm, cold) = broken_source_reports(false, "tables.ORDERS,tables.PEOPLE");
    assert_eq!(initial, Vec::<String>::new());
    assert_eq!(cold, [format!("demo/storage.lua:8: {NOT_APPLICABLE}")]);
    assert_eq!(warm, cold);
}

#[test]
fn lookup_over_an_invalid_candidate_keeps_the_same_report_warm_and_cold() {
    let (initial, warm, cold) =
        broken_source_reports(true, "tables.ORDERS,tables.PEOPLE,tables.ARCHIVE");
    let ambiguous =
        "User.email: несколько from восстанавливают это свойство; оставьте один from для множества";
    assert_eq!(
        initial,
        [
            "demo/a.lua:7: Order.buyer: несколько физических реализаций User.email среди выбранных источников (rs_tables.ARCHIVE, rs_tables.PEOPLE)".to_owned(),
            format!("demo/r_archive.lua:6: {ambiguous}"),
            format!("demo/r_people.lua:6: {ambiguous}"),
        ]
    );
    // Once the people table is invalid, the archive is the only recovery of
    // the email.
    assert_eq!(cold, [format!("demo/storage.lua:8: {NOT_APPLICABLE}")]);
    assert_eq!(warm, cold);
}

/// The StarPets migration example: an order view reads the label of the party
/// it finds by key. `party_label` is a computed metric over the recovered
/// reference.
const PARTY_ORDERS: &str = r#"local tq = require("typeql")
local probe = tq.namespace("probe")
probe.Party = tq.dimension()
local Party = probe.Party:with_namespace(probe)
Party:declare("id", tq.String, {inverse = true})
Party:declare("label", tq.String)
local fixture = tq.namespace("fixture_tables")
local parties = probe.Party:materialized_as{database = "fixture", table = "parties"}
parties.id = Party.id
parties.label = Party.label
fixture.PARTIES = parties
Party:from{fixture.PARTIES}
probe.Order = tq.dimension()
local Order = probe.Order:with_namespace(probe)
Order:declare("id", tq.String, {inverse = true})
Order:declare("party", probe.Party | nil)
local orders = probe.Order:materialized_as{database = "fixture", table = "orders"}
orders.id = Order.id
orders.party_id = Order.party:with_namespace(probe).id
fixture.ORDERS = orders
Order:from{fixture.ORDERS, fixture.PARTIES}
local view = probe.Order:with_namespace(tq.namespace("view"))
view.id = Order.id
view.party = Order.party
view.party_label = Order.party:with_namespace(probe).label
return view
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
                "queries":[{"name":"property of a fact found by key","sql":query["sql"],"parameters":query["parameters"],
                            "expected":[{"id":"o1","party":"p1","party_label":"First party"},
                                        {"id":"o2","party":null,"party_label":null}]}]
            }),
            false
        ),
        1
    );
}

#[test]
fn a_property_of_a_fact_found_by_key_is_read_from_its_recovery() {
    assert_party_orders(PARTY_ORDERS);
}

#[test]
fn a_property_of_a_fact_found_by_key_ignores_an_unselected_table() {
    // The archive table is published but selected by no `from`; SQL must not
    // read it.
    assert_party_orders(&PARTY_ORDERS.replace(
        "probe.Order = tq.dimension()\n",
        r#"local archive = probe.Party:materialized_as{database = "fixture", table = "archived_parties"}
archive.id = Party.id
archive.label = Party.label
fixture.ARCHIVE = archive
probe.Order = tq.dimension()
"#,
    ));
}

#[test]
fn a_reference_needs_its_key_table_among_the_selected_sources() {
    assert_eq!(
        party_order_errors(&PARTY_ORDERS.replace(
            "Order:from{fixture.ORDERS, fixture.PARTIES}",
            "Order:from{fixture.ORDERS}"
        )),
        ["demo/model.lua:21: Order.party: нет физической реализации Party.id среди выбранных источников"]
    );
}

/// Party recovered by two `from`: `parties` stores `parties_fields` (with id),
/// `coded` stores `coded_fields` (with code).
fn two_party_implementations(parties_fields: &[&str], coded_fields: &[&str]) -> String {
    let columns = |table: &str, fields: &[&str]| {
        fields
            .iter()
            .map(|field| {
                let property = if *field == "id" {
                    "Party.id"
                } else if *field == "code" {
                    "Party.code"
                } else {
                    "Party.label"
                };
                format!("{table}.{field} = {property}\n")
            })
            .collect::<String>()
    };
    let only = |fields: &[&str]| {
        fields
            .iter()
            .map(|field| format!("\"{field}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    PARTY_ORDERS
        .replace(
            "Party:declare(\"label\", tq.String)",
            "Party:declare(\"label\", tq.String)\nParty:declare(\"code\", tq.String, {inverse = true})",
        )
        .replace(
            "parties.id = Party.id\nparties.label = Party.label\n",
            &columns("parties", parties_fields),
        )
        .replace(
            "Party:from{fixture.PARTIES}",
            &format!(
                "Party:with_namespace(probe:only{{{}}}):from{{fixture.PARTIES}}\nlocal coded = probe.Party:materialized_as{{database = \"fixture\", table = \"coded_parties\"}}\n{}fixture.CODED = coded\nParty:with_namespace(probe:only{{{}}}):from{{fixture.CODED}}",
                only(parties_fields),
                columns("coded", coded_fields),
                only(coded_fields)
            ),
        )
        .replace(
            "Order:from{fixture.ORDERS, fixture.PARTIES}",
            "Order:from{fixture.ORDERS, fixture.PARTIES, fixture.CODED}",
        )
}

#[test]
fn two_from_recovering_the_label_are_ambiguous() {
    let ambiguous = "Party.label: несколько from восстанавливают это свойство; оставьте один from для множества";
    assert_eq!(
        party_order_errors(&two_party_implementations(
            &["id", "label"],
            &["code", "label"]
        )),
        [
            format!("demo/model.lua:13: {ambiguous}"),
            format!("demo/model.lua:18: {ambiguous}"),
        ]
    );
}

#[test]
fn a_property_recovered_by_another_identity_shares_its_key_with_two_from() {
    // The label is stored only with the code and the order finds its party by
    // id: linking the two identities needs a table with both, which makes two
    // `from` promise the code.
    let ambiguous =
        "Party.code: несколько from восстанавливают это свойство; оставьте один from для множества";
    assert_eq!(
        party_order_errors(&two_party_implementations(
            &["id", "code"],
            &["code", "label"]
        )),
        [
            format!("demo/model.lua:13: {ambiguous}"),
            format!("demo/model.lua:18: {ambiguous}"),
        ]
    );
}

#[test]
fn reference_read_uses_the_single_implementation_of_its_metric() {
    // Without the label read, the displayed reference and its id use the only
    // implementation of id.
    let source = two_party_implementations(&["id"], &["code", "label"]).replace(
        "view.party_label = Order.party:with_namespace(probe).label\n",
        "view.party_id = Order.party:with_namespace(probe).id\n",
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let check = model.command(&["check"]);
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
                    {"database":"fixture","name":"parties","fields":[{"name":"id","kind":"string"}],
                     "rows":[{"id":"p1"},{"id":"p2"}]},
                    {"database":"fixture","name":"coded_parties","fields":[{"name":"code","kind":"string"},{"name":"label","kind":"string"}],
                     "rows":[{"code":"C1","label":"First"}]},
                    {"database":"fixture","name":"orders","fields":[{"name":"id","kind":"string"},{"name":"party_id","kind":"string"}],
                     "rows":[{"id":"o1","party_id":"p1"},{"id":"o2","party_id":"missing"}]}
                ],
                "queries":[{"name":"reference of two implementations","sql":query["sql"],"parameters":query["parameters"],
                            "expected":[{"id":"o1","party":"p1","party_id":"p1"},
                                        {"id":"o2","party":null,"party_id":null}]}]
            }),
            false
        ),
        1
    );
}

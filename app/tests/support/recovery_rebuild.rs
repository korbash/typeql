use super::{json, sql_execution, Model, Value};

/// The schema and its tables. ARCHIVE also stores the twin of a user, a
/// reference to Unrelated, which needs FOREIGN to be recovered.
const STORAGE: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('recovery_schema')
ns.User=tq.dimension(); ns.Order=tq.dimension(); ns.Unrelated=tq.dimension()
local user=ns.User:with_namespace(ns)
local order=ns.Order:with_namespace(ns)
local unrelated=ns.Unrelated:with_namespace(ns)
user:declare('email',tq.String,{inverse=true})
user:declare('twin',ns.Unrelated|nil)
order:declare('id',tq.Number,{inverse=true})
order:declare('buyer',ns.User|nil)
unrelated:declare('email',tq.String,{inverse=true})
local tables=tq.namespace('recovery_tables')
local people=ns.User:materialized_as{database='main',table='people'}
people.email=user.email
tables.PEOPLE=people
local archive=ns.User:materialized_as{database='main',table='archive'}
archive.email=user.email
archive.twin=user.twin:with_namespace(ns).email
tables.ARCHIVE=archive
local foreign=ns.Unrelated:materialized_as{database='main',table='foreign_people'}
foreign.email=unrelated.email
tables.FOREIGN=foreign
local orders=ns.Order:materialized_as{database='main',table='orders'}
orders.id=order.id
orders.fk=order.buyer:with_namespace(ns).email
tables.ORDERS=orders
return true
"#;

/// The single recovery of the user email.
const RECOVERY: &str = r#"
local tq=require('typeql')
require('demo.storage')
local ns=tq.namespace('recovery_schema')
local tables=tq.namespace('recovery_tables')
ns.User:with_namespace(ns:only{'email'}):from{tables.PEOPLE}
return true
"#;

/// A second `from` of User, over a table of another set.
const REJECTED: &str = r#"
local tq=require('typeql')
require('demo.storage')
local ns=tq.namespace('recovery_schema')
local tables=tq.namespace('recovery_tables')
ns.User:with_namespace(ns:only{'email'}):from{tables.FOREIGN}
return true
"#;

const LOOKUP: &str = r#"
local tq=require('typeql')
require('demo.storage')
local ns=tq.namespace('recovery_schema')
local tables=tq.namespace('recovery_tables')
local order=ns.Order:with_namespace(ns)
order:from{tables.ORDERS}
return order:with_namespace(ns:only{'id','buyer'})
"#;

const ENTRY: &str = "require('demo.c'); require('demo.r3'); return require('demo.a')";
const NO_RECOVERY: &str = "return true";
const OTHER_SET: &str =
    "User: from перечисляет только таблицы User и его частей; recovery_tables.ORDERS хранит Order";
const NOT_RECOVERED: &str = "Order.buyer: from у User не восстанавливает User.email";
const SECOND: &str = "User: у множества несколько from; перечислите все его таблицы в одном from";

fn model(entry: &str, c: &str, r3: &str) -> Model {
    Model::new(&[
        ("demo/model.lua", entry),
        ("demo/storage.lua", STORAGE),
        ("demo/c.lua", c),
        ("demo/r3.lua", r3),
        ("demo/a.lua", LOOKUP),
    ])
}

fn errors(report: &Value) -> Vec<&str> {
    let mut messages = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["message"].as_str().unwrap())
        .collect::<Vec<_>>();
    messages.sort_unstable();
    messages
}

fn published_lookup(report: &Value) -> bool {
    report["names"].as_array().unwrap().iter().any(|row| {
        row[0]["value"]["kind"] == "binding" && row[2]["metadata"]["declared_by"] == "demo.a"
    })
}

fn query(model: &Model) -> Value {
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",json!({"selector":{"path":model.0.join("demo/a.lua")}}).to_string()]}),
    );
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":[
                    {"database":"main","name":"people","fields":[{"name":"email","kind":"string"}],
                     "rows":[{"email":"p1"}]},
                    {"database":"main","name":"orders","fields":[{"name":"id","kind":"number"},{"name":"fk","kind":"string"}],
                     "rows":[{"id":1,"fk":"p1"},{"id":2,"fk":"missing"}]}
                ],
                "queries":[{"name":"lookup recovery","sql":query["sql"],"parameters":query["parameters"],
                            "expected":[{"id":1,"buyer":"p1"},{"id":2,"buyer":null}]}]
            }),
            false,
        ),
        1
    );
    query
}

#[test]
fn inverse_recovery_retries_unchanged_consumer_after_provider_is_repaired() {
    // The provider selects a table of another set.
    let invalid = RECOVERY.replace("from{tables.PEOPLE}", "from{tables.ORDERS}");
    let model = model(ENTRY, &invalid, NO_RECOVERY);
    let initial = model.rebuild();
    // Rule 4 reads the key through the `from` of User (reverse-sources.md
    // «Восстановление»): the lookup fails with its provider.
    assert_eq!(errors(&initial), [NOT_RECOVERED, OTHER_SET]);
    assert!(!published_lookup(&initial));
    let repaired = model.save("demo/c.lua", RECOVERY);
    // The entry point requires the repaired module and executes again (§4.3).
    assert_eq!(repaired["attempt"]["modules_executed"], 2, "{repaired}");
    assert_eq!(errors(&repaired), Vec::<&str>::new());
    assert!(published_lookup(&repaired));
    query(&model);
}

#[test]
fn inverse_recovery_reports_removed_provider_during_rebuild() {
    let model = model(ENTRY, RECOVERY, NO_RECOVERY);
    let initial = model.rebuild();
    assert_eq!(errors(&initial), Vec::<&str>::new());
    assert!(published_lookup(&initial));
    query(&model);
    let removed = model.save("demo/c.lua", NO_RECOVERY);
    // The changed module and its entry point execute. The lookup and
    // storage modules keep their saved execution records (§4.3).
    assert_eq!(
        removed["attempt"]["modules"],
        json!(["demo.model", "demo.c"]),
        "{removed}"
    );
    assert_eq!(errors(&removed), ["Order.buyer: у User нет from"]);
    assert!(!published_lookup(&removed));
}

#[test]
fn two_from_of_the_referenced_set_are_reported_regardless_of_rebuild_history() {
    let expected = [
        "Order.buyer: у User несколько from",
        SECOND,
        "User: у множества несколько from; перечислите все его таблицы в одном from\nUser: from перечисляет только таблицы User и его частей; recovery_tables.FOREIGN хранит Unrelated",
    ];
    let together = model(ENTRY, RECOVERY, REJECTED);
    assert_eq!(errors(&together.rebuild()), expected);
    let separate = model(
        "require('demo.c'); require('demo.r3'); return true",
        RECOVERY,
        REJECTED,
    );
    assert_eq!(errors(&separate.rebuild()), [SECOND, expected[2]]);
    let staged = separate.save("demo/model.lua", ENTRY);
    assert_eq!(errors(&staged), expected);
}

#[test]
fn a_second_recovery_reports_both_the_second_from_and_its_own_cause() {
    // The archive recovery also promises the twin, whose set Unrelated has
    // no `from`. It is a second `from` for User: both causes are reported,
    // whatever the module order.
    let invalid = REJECTED.replace(
        "ns:only{'email'}):from{tables.FOREIGN}",
        "ns:only{'email','twin'}):from{tables.ARCHIVE}",
    );
    let together = model(ENTRY, RECOVERY, &invalid);
    let invalid_first = model(
        "require('demo.r3'); require('demo.c'); return require('demo.a')",
        RECOVERY,
        &invalid,
    );
    for model in [together, invalid_first] {
        let report = model.rebuild();
        assert_eq!(
            errors(&report),
            [
                "Order.buyer: у User несколько from",
                SECOND,
                "User: у множества несколько from; перечислите все его таблицы в одном from\nUser.twin: у Unrelated нет from",
            ],
            "{}",
            report["errors"]
        );
        assert!(!published_lookup(&report));
    }
}

#[test]
fn unchanged_reexecution_keeps_selected_recovery_dependencies() {
    let model = model(ENTRY, RECOVERY, NO_RECOVERY);
    let initial = model.rebuild();
    assert_eq!(errors(&initial), Vec::<&str>::new());
    let original = query(&model);
    let reexecuted = model.save(
        "demo/a.lua",
        &LOOKUP.replace(
            "return order:",
            "local unrelated_lua_value = 17; return order:",
        ),
    );
    assert_eq!(errors(&reexecuted), Vec::<&str>::new());
    assert_eq!(reexecuted["attempt"]["modules_executed"], 1);
    assert_eq!(
        reexecuted["attempt"]["new_cells"], 0,
        "{}",
        reexecuted["attempt"]
    );
    assert_eq!(query(&model), original);
}

#[test]
fn inverse_recovery_keeps_firm_ambiguity_after_a_second_lookup() {
    let storage = r#"
local tq=require('typeql')
local schema=tq.namespace('mutual')
schema.A=tq.dimension(); schema.B=tq.dimension(); schema.Firm=tq.dimension()
local a=schema.A:with_namespace(schema)
local b=schema.B:with_namespace(schema)
local firm=schema.Firm:with_namespace(schema)
a:declare('id',tq.String,{inverse=true})
a:declare('a_soft',schema.B|nil)
a:declare('z_firm',schema.Firm|nil)
b:declare('id',tq.String,{inverse=true})
b:declare('uses_a',schema.A|nil)
firm:declare('id',tq.String,{inverse=true})
local tables=tq.namespace('mutual_tables')
local at=schema.A:materialized_as{database='main',table='a'}
at.id=a.id
at.a_soft=a.a_soft:with_namespace(schema).id
at.z_firm=a.z_firm:with_namespace(schema).id
tables.A=at
local bt=schema.B:materialized_as{database='main',table='b'}
bt.id=b.id
bt.uses_a=b.uses_a:with_namespace(schema).id
tables.B=bt
local ft=schema.Firm:materialized_as{database='main',table='firm'}
ft.id=firm.id
tables.FIRM=ft
return true
"#;
    let firm = r#"
local tq=require('typeql')
require('demo.storage')
local schema=tq.namespace('mutual')
local tables=tq.namespace('mutual_tables')
schema.Firm:with_namespace(schema):from{tables.FIRM}
return true
"#;
    let a_soft_and_firm = r#"
local tq=require('typeql')
require('demo.storage')
local schema=tq.namespace('mutual')
local tables=tq.namespace('mutual_tables')
schema.A:with_namespace(schema):from{tables.A}
return true
"#;
    let b_uses_a = r#"
local tq=require('typeql')
require('demo.storage')
local schema=tq.namespace('mutual')
local tables=tq.namespace('mutual_tables')
schema.B:with_namespace(schema):from{tables.B}
return true
"#;
    let entry = r#"
require('demo.firm_one'); require('demo.firm_two')
require('demo.a_both'); require('demo.b_uses_a')
return true
"#;
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/storage.lua", storage),
        ("demo/firm_one.lua", firm),
        ("demo/firm_two.lua", firm),
        ("demo/a_both.lua", a_soft_and_firm),
        ("demo/b_uses_a.lua", b_uses_a),
    ]);
    let report = model.rebuild();
    // Firm has two `from`: each is reported, and so is the reference to
    // Firm, which has no single `from`. A and B refer to each other through
    // directly stored keys and are recovered.
    assert_eq!(
        errors(&report),
        [
            "A.z_firm: у Firm несколько from",
            "Firm: у множества несколько from; перечислите все его таблицы в одном from",
            "Firm: у множества несколько from; перечислите все его таблицы в одном from",
        ],
        "{}",
        report["errors"]
    );
}

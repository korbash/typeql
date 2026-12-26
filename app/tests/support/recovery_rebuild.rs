use super::{json, sql_execution, Model, Value};

/// The user table is published by a separate provider.
const STORAGE: &str = r#"

local ns=tq.namespace('recovery_schema')
ns.User=tq.dimension{key=tq.String}; ns.Order=tq.dimension{key=tq.Number}; ns.Unrelated=tq.dimension{key=tq.String}
local user=ns.User:with_namespace(ns)
local order=ns.Order:with_namespace(ns)
local unrelated=ns.Unrelated:with_namespace(ns)
user:declare('email',tq.String,{inverse=true})
user:declare('twin',ns.Unrelated|nil)
order.identifier=order.id.key[1]
order:declare('buyer',ns.User|nil)
unrelated:declare('email',tq.String,{inverse=true})
local tables=tq.namespace('recovery_tables')
local foreign=ns.Unrelated:materialized_as{database='main',table='foreign_people'}
foreign.id=unrelated.id.key[1]
foreign.email=unrelated.email
tables.FOREIGN=foreign
local orders=ns.Order:materialized_as{database='main',table='orders'}
orders.id=order.id.key[1]
orders.fk=order.buyer:with_namespace(ns).email
tables.ORDERS=orders
return true
"#;

/// Publication and a storage requirement restricted to the email.
const RECOVERY: &str = r#"


local ns=tq.namespace('recovery_schema')
local tables=tq.namespace('recovery_tables')
local people=ns.User:materialized_as{database='main',table='people'}
people.id=ns.User.id.key[1]
people.email=ns.User:with_namespace(ns).email
tables.PEOPLE=people
ns.User:with_namespace(ns:only{'email'}):require_storage{from={tables.PEOPLE}}
return true
"#;

/// Another requirement for User, over a table of another set.
const REJECTED: &str = r#"


local ns=tq.namespace('recovery_schema')
local tables=tq.namespace('recovery_tables')
ns.User:with_namespace(ns:only{'email'}):require_storage{from={tables.FOREIGN}}
return true
"#;

const LOOKUP: &str = r#"


local ns=tq.namespace('recovery_schema')
local tables=tq.namespace('recovery_tables')
local order=ns.Order:with_namespace(ns)
order:require_storage{from={tables.ORDERS}}
return order:with_namespace(ns:only{'identifier','buyer'})
"#;

const ENTRY: &str = " local ns=tq.namespace('recovery_schema');return ns.Order:with_namespace(ns:only{'identifier','buyer'})";
const NO_RECOVERY: &str = "return true";
const OTHER_SET: &str =
    "User: from перечисляет только таблицы User и его частей; recovery_tables.ORDERS хранит Order";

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
                    {"database":"main","name":"people","fields":[{"name":"id","kind":"string"},{"name":"email","kind":"string"}],
                     "rows":[{"id":"u7","email":"p1"}]},
                    {"database":"main","name":"orders","fields":[{"name":"id","kind":"number"},{"name":"fk","kind":"string"}],
                     "rows":[{"id":1,"fk":"p1"},{"id":2,"fk":"missing"}]}
                ],
                "queries":[{"name":"lookup recovery","sql":query["sql"],"parameters":query["parameters"],
                            "expected":[{"identifier":1,"buyer":r#"{"type":{"@base":["recovery_schema","User"]},"key":["u7"]}"#},{"identifier":2,"buyer":null}]}]
            }),
            false,
        ),
        1
    );
    query
}

#[test]
fn a_broken_requirement_does_not_hide_the_published_table_from_the_consumer() {
    let invalid = RECOVERY.replace("from={tables.PEOPLE}", "from={tables.ORDERS}");
    let model = model(ENTRY, &invalid, NO_RECOVERY);
    let initial = model.rebuild();
    assert_eq!(errors(&initial), [OTHER_SET]);
    assert!(published_lookup(&initial));
    let repaired = model.save("demo/c.lua", RECOVERY);
    assert_eq!(repaired["attempt"]["modules_executed"], 1, "{repaired}");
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
    // The lookup and storage modules keep their saved executions.
    assert_eq!(
        removed["attempt"]["modules"],
        json!(["demo.c"]),
        "{removed}"
    );
    assert_eq!(
        errors(&removed),
        ["Order.buyer: у User нет физической реализации"]
    );
    assert!(!published_lookup(&removed));
    let repaired = model.save("demo/c.lua", RECOVERY);
    assert_eq!(repaired["attempt"]["modules"], json!(["demo.c"]));
    assert_eq!(errors(&repaired), Vec::<&str>::new());
    assert!(published_lookup(&repaired));
    query(&model);
}

#[test]
fn independent_requirements_report_the_same_invalid_set_regardless_of_rebuild_history() {
    let expected = [
        "User: from перечисляет только таблицы User и его частей; recovery_tables.FOREIGN хранит Unrelated",
    ];
    let together = model(ENTRY, RECOVERY, REJECTED);
    assert_eq!(errors(&together.rebuild()), expected);
    let separate = model(" return true", RECOVERY, REJECTED);
    assert_eq!(errors(&separate.rebuild()), expected);
    let staged = separate.save("demo/model.lua", ENTRY);
    assert_eq!(errors(&staged), expected);
}

#[test]
fn another_requirement_checks_its_own_reference_in_either_module_order() {
    // The second implementation promises a twin, referencing a set with
    // no published storage. It does not invalidate the user email lookup.
    let invalid = REJECTED.replace(
        "ns.User:with_namespace(ns:only{'email'}):require_storage{from={tables.FOREIGN}}",
        r#"local user=ns.User:with_namespace(ns)
local archive=ns.User:materialized_as{database='main',table='archive'}
archive.id=user.id.key[1]
archive.email=user.email
archive.twin=user.twin:with_namespace(ns).email
tables.ARCHIVE=archive
user:require_storage{from={tables.ARCHIVE}}"#,
    );
    let storage = STORAGE.replace("tables.FOREIGN=foreign", "");
    for (first, second) in [(RECOVERY, invalid.as_str()), (invalid.as_str(), RECOVERY)] {
        let model = Model::new(&[
            ("demo/model.lua", ENTRY),
            ("demo/storage.lua", &storage),
            ("demo/c.lua", first),
            ("demo/r3.lua", second),
            ("demo/a.lua", LOOKUP),
        ]);
        let report = model.rebuild();
        assert_eq!(
            errors(&report),
            ["User.twin: у Unrelated нет физической реализации"],
            "{}",
            report["errors"]
        );
        assert!(published_lookup(&report));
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
    super::assert_same_recompiled_query(original, &initial, &query(&model), &reexecuted);
}

#[test]
fn mutual_references_allow_identical_storage_requirements_across_modules() {
    let storage = r#"

local schema=tq.namespace('mutual')
schema.A=tq.dimension{key=tq.String}; schema.B=tq.dimension{key=tq.String}; schema.Firm=tq.dimension{key=tq.String}
local a=schema.A:with_namespace(schema)
local b=schema.B:with_namespace(schema)
local firm=schema.Firm:with_namespace(schema)

a:declare('a_soft',schema.B|nil)
a:declare('z_firm',schema.Firm|nil)

b:declare('uses_a',schema.A|nil)

local tables=tq.namespace('mutual_tables')
local at=schema.A:materialized_as{database='main',table='a'}
at.id=a.id.key[1]
at.a_soft=a.a_soft:with_namespace(schema).id.key[1]
at.z_firm=a.z_firm:with_namespace(schema).id.key[1]
tables.A=at
local bt=schema.B:materialized_as{database='main',table='b'}
bt.id=b.id.key[1]
bt.uses_a=b.uses_a:with_namespace(schema).id.key[1]
tables.B=bt
local ft=schema.Firm:materialized_as{database='main',table='firm'}
ft.id=firm.id.key[1]
tables.FIRM=ft
return true
"#;
    let firm = r#"


local schema=tq.namespace('mutual')
local tables=tq.namespace('mutual_tables')
schema.Firm:with_namespace(schema):require_storage{from={tables.FIRM}}
return true
"#;
    let a_soft_and_firm = r#"


local schema=tq.namespace('mutual')
local tables=tq.namespace('mutual_tables')
schema.A:with_namespace(schema):require_storage{from={tables.A}}
return true
"#;
    let b_uses_a = r#"


local schema=tq.namespace('mutual')
local tables=tq.namespace('mutual_tables')
schema.B:with_namespace(schema):require_storage{from={tables.B}}
return true
"#;
    let entry = r#"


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
    assert_eq!(errors(&report), Vec::<&str>::new(), "{}", report["errors"]);
    let broken = model.save(
        "demo/firm_two.lua",
        &firm.replace("tables.FIRM", "tables.A"),
    );
    assert_eq!(
        errors(&broken),
        ["Firm: from перечисляет только таблицы Firm и его частей; mutual_tables.A хранит A"],
    );
    let repaired = model.save("demo/firm_two.lua", firm);
    assert_eq!(errors(&repaired), Vec::<&str>::new());
}

use super::{json, sql_execution, Model, Value};

const STORAGE: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('recovery_schema')
ns.User=tq.dimension(); ns.Order=tq.dimension(); ns.Unrelated=tq.dimension()
local user=ns.User:with_namespace(ns)
local order=ns.Order:with_namespace(ns)
local unrelated=ns.Unrelated:with_namespace(ns)
user:declare('email',tq.String,{inverse=true})
order:declare('id',tq.Number,{inverse=true})
order:declare('fk',tq.String)
order:declare('buyer',ns.User|nil)
unrelated:declare('email',tq.String,{inverse=true})
return {
  people=user:materialized_as{database='main',table='people'},
  archive=user:materialized_as{database='main',table='archive'},
  foreign=unrelated:materialized_as{database='main',table='foreign_people'},
  orders=order:with_namespace(ns:only{'id','fk'}):materialized_as{database='main',table='orders'}
}
"#;

const RECOVERY: &str = r#"
local tq=require('typeql')
local tables=require('demo.storage')
local ns=tq.namespace('recovery_schema')
local user=ns.User:with_namespace(ns)
local decoded=tq.file_namespace('decoded')
user:from(tables.people,function(read)
  local raw=read:with_namespace(tables.people.columns)
  local out=read:with_namespace(decoded)
  out.email=raw.email
  return out
end,{identity='email'})
return true
"#;

const REJECTED: &str = r#"
local tq=require('typeql')
local tables=require('demo.storage')
local ns=tq.namespace('recovery_schema')
local user=ns.User:with_namespace(ns)
local captured
ns.Unrelated:with_namespace(ns):from(tables.foreign,function(read)
  captured=read
  local raw=read:with_namespace(tables.foreign.columns)
  local out=read:with_namespace(tq.file_namespace('capture'))
  out.email=raw.email
  return out
end,{identity='email'})
user:from(tables.archive,function(read)
  local raw=captured:with_namespace(tables.foreign.columns)
  local out=captured:with_namespace(tq.file_namespace('decoded'))
  out.email=raw.email
  return out
end,{identity='email'})
return true
"#;

const LOOKUP: &str = r#"
local tq=require('typeql')
local tables=require('demo.storage')
local ns=tq.namespace('recovery_schema')
local user=ns.User:with_namespace(ns)
local order=ns.Order:with_namespace(ns)
order:from({orders=tables.orders,people=tables.people,archive=tables.archive},function(read)
  local raw=read.orders:with_namespace(tables.orders.columns)
  local out=read.orders:with_namespace(tq.file_namespace('decoded'))
  out.id=raw.id
  out.fk=raw.fk
  out.buyer=user.email:inverse(raw.fk)
  return out
end,{identity='id'})
return order:with_namespace(ns:only{'id','buyer'})
"#;

const ENTRY: &str = "require('demo.c'); require('demo.r3'); return require('demo.a')";
const NO_RECOVERY: &str = "return true";
const MISSING: &str = "inverse lookup needs an explicitly selected physical implementation";
const UNSELECTED: &str = "decoder reads an unselected physical source";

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
    let invalid = RECOVERY.replace("out.email=raw.email", "out.other=raw.email");
    let model = model(ENTRY, &invalid, NO_RECOVERY);
    let initial = model.rebuild();
    assert_eq!(
        errors(&initial),
        ["decoder is missing target metric email", MISSING]
    );
    assert!(!published_lookup(&initial));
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
    assert_eq!(removed["attempt"]["modules_executed"], 1, "{removed}");
    assert_eq!(errors(&removed), [MISSING]);
    assert!(!published_lookup(&removed));
}

#[test]
fn inverse_recovery_excludes_invalid_candidate_regardless_of_rebuild_history() {
    let together = model(ENTRY, RECOVERY, REJECTED);
    assert_eq!(errors(&together.rebuild()), [UNSELECTED]);
    let separate = model(
        "require('demo.c'); require('demo.r3'); return true",
        RECOVERY,
        REJECTED,
    );
    assert_eq!(errors(&separate.rebuild()), [UNSELECTED]);
    let staged = separate.save("demo/model.lua", ENTRY);
    assert_eq!(errors(&staged), [UNSELECTED]);
    let together = query(&together);
    let separate = query(&separate);
    assert_eq!(together["sql"], separate["sql"]);
    assert_eq!(together["parameters"], separate["parameters"]);
}

#[test]
fn inverse_recovery_excludes_candidate_whose_own_lookup_lacks_a_provider() {
    let invalid = RECOVERY
        .replace("tables.people", "tables.archive")
        .replace(
            "local out=read:with_namespace(decoded)",
            "local unrelated=ns.Unrelated:with_namespace(ns)
             local out=read:filter(unrelated.email:inverse(raw.email):is(nil)):with_namespace(decoded)",
        );
    let together = model(ENTRY, RECOVERY, &invalid);
    let invalid_first = model(
        "require('demo.r3'); require('demo.c'); return require('demo.a')",
        RECOVERY,
        &invalid,
    );
    for model in [together, invalid_first] {
        let report = model.rebuild();
        assert_eq!(errors(&report), [MISSING], "{}", report["errors"]);
        assert!(published_lookup(&report));
        query(&model);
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
local ids=schema:only{'id'}
return {
  a=schema.A:with_namespace(ids):materialized_as{database='main',table='a'},
  b=schema.B:with_namespace(ids):materialized_as{database='main',table='b'},
  firm=schema.Firm:with_namespace(ids):materialized_as{database='main',table='firm'},
}
"#;
    let provider = |role: &str, dimension: &str| {
        format!(
            r#"
local tq=require('typeql')
local tables=require('demo.storage')
local schema=tq.namespace('mutual')
schema.{dimension}:with_namespace(schema:only{{'id'}}):from(tables,function(read)
  local raw=read.{role}:with_namespace(tables.{role}.columns)
  local out=read.{role}:with_namespace(tq.file_namespace('provider'))
  out.id=raw.id
  return out
end,{{identity='id'}})
return true
"#
        )
    };
    let firm = provider("firm", "Firm");
    let a_provider = provider("a", "A");
    let b_provider = provider("b", "B");
    let a_soft_and_firm = r#"
local tq=require('typeql')
local tables=require('demo.storage')
local schema=tq.namespace('mutual')
local a=schema.A:with_namespace(schema)
local b=schema.B:with_namespace(schema)
local firm=schema.Firm:with_namespace(schema)
a:from(tables,function(read)
  local raw=read.a:with_namespace(tables.a.columns)
  local out=read.a:with_namespace(tq.file_namespace('decoder'))
  out.id=raw.id
  out.a_soft=b.id:inverse(raw.id)
  out.z_firm=firm.id:inverse(raw.id)
  return out
end,{identity='id'})
return true
"#;
    let b_uses_a = r#"
local tq=require('typeql')
local tables=require('demo.storage')
local schema=tq.namespace('mutual')
local a=schema.A:with_namespace(schema)
local b=schema.B:with_namespace(schema)
b:from(tables,function(read)
  local raw=read.b:with_namespace(tables.b.columns)
  local out=read.b:with_namespace(tq.file_namespace('decoder'))
  out.id=raw.id
  out.uses_a=a.id:inverse(raw.id)
  return out
end,{identity='id'})
return true
"#;
    let entry = r#"
require('demo.firm_one'); require('demo.firm_two')
require('demo.a_base'); require('demo.b_base')
require('demo.a_both'); require('demo.b_uses_a')
return true
"#;
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/storage.lua", storage),
        ("demo/firm_one.lua", &firm),
        ("demo/firm_two.lua", &firm),
        ("demo/a_base.lua", &a_provider),
        ("demo/b_base.lua", &b_provider),
        ("demo/a_both.lua", a_soft_and_firm),
        ("demo/b_uses_a.lua", b_uses_a),
    ]);
    let report = model.rebuild();
    // A's Firm lookup has two valid providers. A's B lookup is ambiguous
    // only while B's dependent implementation is considered. After A is
    // excluded, B's lookup can select A's other implementation.
    assert_eq!(
        errors(&report),
        ["ambiguous physical implementations for inverse lookup"],
        "{}",
        report["errors"]
    );
    assert!(report["names"].as_array().unwrap().iter().any(|row| {
        row[0]["value"]["kind"] == "binding" && row[2]["metadata"]["declared_by"] == "demo.b_uses_a"
    }));
}

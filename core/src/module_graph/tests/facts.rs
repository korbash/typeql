//! Publication checks exercise the same declaration packets as Lua.
use super::{append_fixture, row_fixture, table_with_key, Result};
use crate::{
    semantic_plan::{identity::BuiltinKind, Type},
    storage::{
        bindings::{equations::Equation, fact, physical_result, BindingKind, Contract},
        Store,
    },
    Engine, Transaction,
};
use serde_json::{json, Value};

fn fields() -> Vec<Value> {
    vec![
        json!({"kind":"field","ref":"@typeql:id","domain":"@typeql:d","name":"serial",
            "returns":"integer","options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:v","domain":"@typeql:d","name":"version","returns":"integer"}),
    ]
}

fn input(name: &str) -> Vec<Value> {
    table_with_key(
        name,
        json!([
            {"name":"ID","value":{"reference":"@typeql:id"}},
            {"name":"REV","value":{"reference":"@typeql:v"}},
        ]),
        json!({"n:1":{"value":"ID"}}),
    )
}

fn publish(records: Vec<Value>) -> Result<Engine> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("model")?;
    let mut fixture = row_fixture(records);
    fixture["builtins"] = json!([
        {"name":"Integer","input":{"$typeql_refinement":{"$typeql_builtin":"Number"},"predicate":"integer"}},
        {"name":"Bool","input":{"$typeql_builtin":"Bool"}},
        {"name":"Number","input":{"$typeql_builtin":"Number"}},
        {"name":"String","input":{"$typeql_builtin":"String"}},
        {"name":"Unit","input":{"$typeql_builtin":"Unit"}},
        {"name":"Null","input":{"$typeql_builtin":"Null"}},
        {"name":"Record","input":{"$typeql_builtin":"Record"}},
        {"name":"Time","input":{"$typeql_builtin":"Time"}},
        {"name":"Duration","input":{"$typeql_builtin":"Duration"}},
        {"name":"CalendarDuration","input":{"$typeql_builtin":"CalendarDuration"}}
    ]);
    append_fixture(&engine, fixture)?;
    engine.saved_names_finish()?;
    engine.command(Transaction::Commit)?;
    Ok(engine)
}

fn names(engine: &Engine) -> Result<Vec<String>> {
    engine.with(|| {
        let store = &crate::context::current().store;
        let mut names = Vec::new();
        for (_, binding) in store.published_bindings(BindingKind::Table)? {
            let Contract::Representation(rep) = &binding.contract else {
                panic!("table expected")
            };
            names.push(rep.name.clone());
        }
        names.sort();
        Ok(names)
    })
}

#[test]
fn declarations_and_other_tables_need_no_ingestion_columns() -> Result<()> {
    let mut records = fields();
    records.truncate(1);
    for (name, refresh) in [("Read", false), ("Derived", true)] {
        let mut table = input(name);
        let table_value = &mut table[1]["table"];
        table_value["columns"].as_array_mut().unwrap().truncate(1);
        let options = &mut table_value["storage"]["entries"];
        if refresh {
            options["s:refresh"] = json!({"kind":"table","entries":{"s:mode":{"value":"full"}}});
        }
        records.extend(table);
    }
    let engine = publish(records)?;
    engine.validate_declarations()?;
    assert_eq!(names(&engine)?, ["dwh.Derived", "dwh.Read"]);
    Ok(())
}

fn with_changes(name: &str) -> Vec<Value> {
    let mut table = input(name);
    table[1]["table"]["storage"]["entries"]["s:changes"] = json!({"kind":"table","entries":{
        "s:input":{"kind":"table","entries":{
            "s:database":{"value":"raw"},"s:table":{"value":name}}}
    }});
    table
}

#[test]
fn changes_on_an_ordinary_domain_is_rejected_without_publishing_or_changing_cells() -> Result<()> {
    use crate::storage::CellNameKey;
    let snapshot = |engine: &Engine| {
        engine.with(|| {
            let store = &crate::context::current().store;
            let mut metrics = std::collections::BTreeMap::new();
            for (key, declaration) in store.cell_namespace_members(&"fixture".into())? {
                if let CellNameKey::Metric { name, .. } = key {
                    let result = store.require_result(&declaration.cell)?;
                    metrics.insert(name, (declaration.cell, result.type_hash));
                }
            }
            Ok::<_, crate::CoreError>(metrics)
        })
    };
    let schema = publish(fields())?;
    schema.validate_declarations()?;
    let logical = snapshot(&schema)?;
    assert_eq!(logical.len(), 2);
    for with_changes in [false, true] {
        let mut records = fields();
        records.extend(if with_changes {
            self::with_changes("Events")
        } else {
            input("Events")
        });
        let engine = publish(records)?;
        if with_changes {
            // A table that is not a history cannot declare changes.
            assert!(!engine.declaration_diagnostics(None)?.is_empty());
            assert!(names(&engine)?.is_empty());
        } else {
            engine.validate_declarations()?;
            assert_eq!(names(&engine)?, ["dwh.Events"]);
        }
        assert_eq!(snapshot(&engine)?, logical);
    }
    Ok(())
}

fn check_columns(
    records: Vec<Value>,
    check: impl FnOnce(&Store, &[Equation]) -> Result<()>,
) -> Result<()> {
    let engine = publish(records)?;
    engine.validate_declarations()?;
    engine.with(|| {
        let store = &crate::context::current().store;
        let tables = store.published_bindings(BindingKind::Table)?;
        let Contract::Representation(rep) = &tables[0].1.contract else {
            panic!("table expected")
        };
        check(store, &rep.equations(store)?)
    })
}

#[test]
fn inherited_property_keeps_its_carrier_on_a_disjoint_filter() -> Result<()> {
    let mut records = fields();
    records.extend([
        json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:v","method":"gte","arguments":[{"value":2}]}),
        json!({"kind":"field","ref":"@typeql:fee","domain":"@typeql:d","name":"fee","returns":"number",
            "options":{"kind":"table","entries":{"s:when":{"reference":"@typeql:modern"}}}}),
        json!({"kind":"dimension","ref":"@typeql:child","name":"Child","arguments":1,"parent":"@typeql:d"}),
        json!({"kind":"member","ref":"@typeql:version","receiver":"@typeql:child","name":"version","scope":{"namespace":"fixture"}}),
        json!({"kind":"call","ref":"@typeql:first","callee":"@typeql:version","method":"eq","arguments":[{"value":1}]}),
        json!({"kind":"call","ref":"@typeql:old","callee":"@typeql:child","method":"filter","arguments":[{"reference":"@typeql:first"}]}),
        json!({"kind":"member","ref":"@typeql:read","receiver":"@typeql:old","name":"fee","scope":{"namespace":"fixture"}}),
    ]);
    let mut table = table_with_key(
        "Old",
        json!([
            {"name":"ID","value":{"reference":"@typeql:id"}},
            {"name":"FEE","value":{"reference":"@typeql:read"}}
        ]),
        json!({"n:1":{"value":"ID"}}),
    );
    table[1]["table"]["domain"] = json!("@typeql:old");
    records.extend(table);
    check_columns(records, |store, slots| {
        let read = slots.iter().find(|e| e.label == "FEE").unwrap();
        let null = Type::builtin(BuiltinKind::Null);
        assert_eq!(read.result, null);
        assert_eq!(
            physical_result(read.target, &mut store.fetch())?,
            (Type::builtin(BuiltinKind::Number).union(&null)?, true)
        );
        Ok(())
    })
}

#[test]
fn conditional_reference_reserves_null_only_for_a_total_injective_key() -> Result<()> {
    let mut records = fields();
    let literal = |value| {
        json!({"dimension":{"$typeql_literal":{
            "dtype":{"$typeql_refinement":{"$typeql_builtin":"Number"},"predicate":"integer"},
            "value":value
        }}})
    };
    records[1]["returns"] = json!("@typeql:versions");
    records.insert(
        1,
        json!({"kind":"sdk","name":"set_operation","operator":"public_union",
        "ref":"@typeql:versions","left":literal(2),"right":literal(3)}),
    );
    records.extend([
        json!({"kind":"dimension","ref":"@typeql:user","name":"User","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}}),
        json!({"kind":"field","ref":"@typeql:uid","domain":"@typeql:user","name":"uid","returns":"integer",
            "options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:label","domain":"@typeql:user","name":"label","returns":"string"}),
        json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:v","method":"gte","arguments":[{"value":2}]}),
        json!({"kind":"field","ref":"@typeql:buyer","domain":"@typeql:d","name":"buyer","returns":"@typeql:user",
            "options":{"kind":"table","entries":{"s:when":{"reference":"@typeql:modern"}}}}),
        json!({"kind":"member","ref":"@typeql:read","receiver":"@typeql:d","name":"buyer","scope":{"namespace":"fixture"}}),
        json!({"kind":"member","ref":"@typeql:key","receiver":"@typeql:read","name":"uid","scope":{"namespace":"fixture"}}),
        json!({"kind":"member","ref":"@typeql:text","receiver":"@typeql:read","name":"label","scope":{"namespace":"fixture"}}),
    ]);
    records.extend(table_with_key(
        "Sales",
        json!([
            {"name":"ID","value":{"reference":"@typeql:id"}},
            {"name":"BUYER_ID","value":{"reference":"@typeql:key"}},
            {"name":"BUYER_LABEL","value":{"reference":"@typeql:text"}}
        ]),
        json!({"n:1":{"value":"ID"}}),
    ));
    check_columns(records, |store, slots| {
        let key = slots.iter().find(|e| e.label == "BUYER_ID").unwrap();
        let label = slots.iter().find(|e| e.label == "BUYER_LABEL").unwrap();
        let null = Type::builtin(BuiltinKind::Null);
        assert!(key.result.disjoint(&null)?);
        assert_eq!(
            physical_result(key.target, &mut store.fetch())?,
            (key.result.union(&null)?, true)
        );
        assert_eq!(
            physical_result(label.target, &mut store.fetch())?,
            (Type::builtin(BuiltinKind::String), false)
        );
        Ok(())
    })
}

#[test]
fn filtered_product_projections_are_not_source_cells() -> Result<()> {
    use crate::{semantic_plan::subject::Term, storage::CellId};

    for reference in [false, true] {
        let mut records = fields();
        let left = if reference { "@typeql:d" } else { "integer" };
        records.extend([
            json!({"kind":"sdk","name":"set_operation","ref":"@typeql:p","operator":"product",
                "left":{"dimension":left},"right":{"dimension":"integer"}}),
            json!({"kind":"sdk","name":"position","ref":"@typeql:second","receiver":"@typeql:p","index":2}),
            json!({"kind":"call","ref":"@typeql:positive","callee":"@typeql:second","method":"gt","arguments":[{"value":0}]}),
            json!({"kind":"call","ref":"@typeql:q","callee":"@typeql:p","method":"filter","arguments":[{"reference":"@typeql:positive"}]}),
            json!({"kind":"sdk","name":"position","ref":"@typeql:x","receiver":"@typeql:q","index":1}),
            json!({"kind":"sdk","name":"position","ref":"@typeql:y","receiver":"@typeql:q","index":2}),
        ]);
        let x = if reference {
            records.push(
                json!({"kind":"member","ref":"@typeql:link","receiver":"@typeql:x",
                "name":"serial","scope":{"namespace":"fixture"}}),
            );
            "@typeql:link"
        } else {
            "@typeql:x"
        };
        let mut table = table_with_key(
            "Q",
            json!([
                {"name":"X","value":{"reference":x}},
                {"name":"Y","value":{"reference":"@typeql:y"}}
            ]),
            json!({"n:1":{"value":"X"},"n:2":{"value":"Y"}}),
        );
        table[1]["table"]["domain"] = json!("@typeql:q");
        records.extend(table);
        let engine = publish(records)?;
        engine.validate_declarations()?;
        engine.with(|| -> Result<()> {
            let store = &crate::context::current().store;
            let tables = store.published_bindings(BindingKind::Table)?;
            let Contract::Representation(rep) = &tables[0].1.contract else {
                panic!("table expected")
            };
            for slot in rep.equations(store)? {
                let role = match &slot.term {
                    Term::Apply { receiver, .. } if reference && slot.label == "X" => {
                        receiver.as_ref()
                    }
                    term => term,
                };
                let Term::Leaf(projection) = role else {
                    panic!("expected normalized projection, found {role:?}")
                };
                assert!(store.cell(projection).is_none());
                assert_eq!(fact::direct_field(slot.target, &mut store.fetch())?, None);
                assert_eq!(
                    fact::conditional_field(slot.target, &mut store.fetch())?,
                    None
                );
                assert_eq!(
                    physical_result(slot.target, &mut store.fetch())?.0,
                    slot.result
                );
            }
            let absent = CellId::fixture("absent metric");
            assert!(fact::direct_field(absent, &mut store.fetch()).is_err());
            assert!(fact::conditional_field(absent, &mut store.fetch()).is_err());
            Ok(())
        })?;
        let tests = engine.published()?.data_tests()?;
        assert!(tests
            .iter()
            .any(|test| test.table == "dwh.Q" && test.check == "row_key"));
    }
    Ok(())
}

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
        json!({"kind":"field","ref":"@typeql:id","domain":"@typeql:d","name":"id",
            "returns":"integer","options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:v","domain":"@typeql:d","name":"version","returns":"integer"}),
        json!({"kind":"field","ref":"@typeql:arrival","domain":"@typeql:d","name":"ingested_at","returns":"time"}),
    ]
}

fn input(name: &str) -> Vec<Value> {
    let mut records = table_with_key(
        name,
        json!([
            {"name":"ID","value":{"reference":"@typeql:id"}},
            {"name":"REV","value":{"reference":"@typeql:v"}},
            {"name":"AT","value":{"reference":"@typeql:arrival"}},
        ]),
        json!({"n:1":{"value":"ID"}}),
    );
    records[1]["table"]["storage"]["entries"]["s:changes"] = json!({"kind":"table","entries":{
        "s:input":{"kind":"table","entries":{"s:database":{"value":"raw"},"s:table":{"value":name}}}
    }});
    records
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
            if let Some(contract) = fact::contract(store, rep)? {
                assert_eq!(contract.version, "REV");
                assert_eq!(contract.ingested_at, "AT");
                assert_eq!(contract.versions, None);
            }
            names.push(rep.name.clone());
        }
        names.sort();
        Ok(names)
    })
}

fn rejected(message: &str, change: impl FnOnce(&mut Vec<Value>, &mut Value)) -> Result<()> {
    let mut records = fields();
    let mut table = input("Events");
    change(&mut records, &mut table[1]["table"]);
    records.extend(table);
    let engine = publish(records)?;
    let diagnostics = engine.declaration_diagnostics(None)?;
    assert!(
        diagnostics.iter().any(|d| d.message.contains(message)),
        "{diagnostics:?}"
    );
    assert!(names(&engine)?.is_empty());
    Ok(())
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
        options.as_object_mut().unwrap().remove("s:changes");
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

#[test]
fn changes_uses_declarations_and_never_guesses_from_physical_names() -> Result<()> {
    let mut records = fields();
    records.extend(input("Events"));
    let engine = publish(records)?;
    engine.validate_declarations()?;
    assert_eq!(names(&engine)?, ["dwh.Events"]);

    rejected("version", |_, table| {
        table["columns"].as_array_mut().unwrap().remove(1);
    })?;
    rejected("ingested_at", |_, table| {
        table["columns"].as_array_mut().unwrap().pop();
    })?;
    rejected("version", |records, table| {
        records[1]["name"] = json!("revision");
        table["columns"][1]["name"] = json!("VERSION");
    })?;
    rejected("version", |records, table| {
        records.push(
            json!({"kind":"binary","ref":"@typeql:next","left":{"reference":"@typeql:v"},
            "right":{"value":1},"operator":"+"}),
        );
        table["columns"][1]["value"]["reference"] = json!("@typeql:next");
    })?;
    rejected("tq.Integer", |records, _| {
        records[1]["returns"] = json!("number");
    })?;
    rejected("tq.Time", |records, _| {
        records[2]["returns"] = json!("string");
    })?;
    rejected("without when", |records, _| {
        records[1]["options"] = json!({"kind":"table","entries":{"s:when":{"value":false}}});
    })?;
    Ok(())
}

#[test]
fn metadata_must_not_define_identity_or_mutable_first_arrival() -> Result<()> {
    for column in ["REV", "AT"] {
        rejected("cannot depend on version or ingested_at", |_, table| {
            table["storage"]["entries"]["s:key"]["entries"]["n:2"] = json!({"value":column});
        })?;
    }
    rejected(
        "cannot depend on version or ingested_at",
        |records, table| {
            records.push(
                json!({"kind":"binary","ref":"@typeql:next","left":{"reference":"@typeql:v"},
            "right":{"value":1},"operator":"+"}),
            );
            table["columns"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"KEY","value":{"reference":"@typeql:next"}}));
            table["storage"]["entries"]["s:key"]["entries"]["n:1"] = json!({"value":"KEY"});
        },
    )?;
    rejected("ingested_at column AT", |_, table| {
        table["storage"]["entries"]["s:changes"]["entries"]["s:mutable"] =
            json!({"kind":"table","entries":{"s:AT":{"value":true}}});
    })?;
    rejected("recoverable fact identity", |records, _| {
        let inverse = records[0]
            .as_object_mut()
            .unwrap()
            .remove("options")
            .unwrap();
        records[1]["options"] = inverse;
    })?;
    Ok(())
}

#[test]
fn accepting_or_rejecting_changes_does_not_change_logical_cells() -> Result<()> {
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
    assert_eq!(logical.len(), 3);
    for invalid in [false, true] {
        let mut table = input("Events");
        if invalid {
            table[1]["table"]["storage"]["entries"]["s:changes"]["entries"]["s:mutable"] =
                json!({"kind":"table","entries":{"s:ID":{"value":true}}});
        }
        let mut records = fields();
        records.extend(table);
        let engine = publish(records)?;
        if invalid {
            let errors = engine.declaration_diagnostics(None)?;
            assert!(
                errors.iter().any(|d| d.message.contains("key column ID")),
                "{errors:?}"
            );
            assert!(names(&engine)?.is_empty());
        } else {
            engine.validate_declarations()?;
            assert_eq!(names(&engine)?, ["dwh.Events"]);
        }
        assert_eq!(snapshot(&engine)?, logical);
    }
    Ok(())
}

#[test]
fn owners_are_per_fact_root_even_when_the_keys_differ() -> Result<()> {
    for invalid_first in [false, true] {
        let mut records = fields();
        records.push(
            json!({"kind":"field","ref":"@typeql:other","domain":"@typeql:d","name":"other",
            "returns":"integer","options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        );
        let mut first = input("A");
        if invalid_first {
            first[1]["table"]["columns"].as_array_mut().unwrap().pop();
        }
        let mut second = input("B");
        second[1]["table"]["columns"][0]["value"]["reference"] = json!("@typeql:other");
        records.extend(first);
        records.extend(second);
        let engine = publish(records)?;
        let diagnostics = engine.declaration_diagnostics(None)?;
        let cause = if invalid_first {
            "declared ingested_at"
        } else {
            "single source of ingested_at"
        };
        assert!(
            diagnostics.iter().any(|d| d.message.contains(cause)),
            "{diagnostics:?}"
        );
        let published = names(&engine)?;
        assert_eq!(published.len(), 1);
        if invalid_first {
            assert_eq!(published, ["dwh.B"]);
        }
    }
    Ok(())
}

#[test]
fn only_testing_version_membership_in_the_key_makes_it_unstable() -> Result<()> {
    let filtered = || {
        [
            json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:v","method":"gte","arguments":[{"value":2}]}),
            json!({"kind":"call","ref":"@typeql:newer","callee":"@typeql:d",
            "method":"filter","arguments":[{"reference":"@typeql:modern"}]}),
        ]
    };
    rejected(
        "key column CODE cannot depend on version or ingested_at",
        |records, table| {
            records.extend(filtered());
            records.extend([
                json!({"kind":"call","ref":"@typeql:has","callee":"@typeql:d",
                "method":"is","arguments":[{"dimension":"@typeql:newer"}]}),
                json!({"kind":"binary","ref":"@typeql:offset","operator":"+",
                "left":{"reference":"@typeql:id"},"right":{"value":100000}}),
                json!({"kind":"call","ref":"@typeql:code","callee":"@typeql:d","method":"case",
                "arguments":[{"kind":"table","entries":{
                    "n:1":{"kind":"table","entries":{
                        "n:1":{"reference":"@typeql:has"},"n:2":{"reference":"@typeql:offset"}}},
                    "s:default":{"reference":"@typeql:id"}
                }}]}),
            ]);
            table["columns"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"CODE","value":{"reference":"@typeql:code"}}));
            table["storage"]["entries"]["s:key"]["entries"]["n:1"] = json!({"value":"CODE"});
        },
    )?;

    // Restricting the population can change which facts occur in the
    // table, but it does not change the ID of any one of them.
    let mut records = fields();
    records.extend(filtered());
    records.push(
        json!({"kind":"member","ref":"@typeql:read","receiver":"@typeql:newer",
        "name":"id","scope":{"namespace":"fixture"}}),
    );
    let mut table = input("Modern");
    table[1]["table"]["domain"] = json!("@typeql:newer");
    table[1]["table"]["columns"][0]["value"]["reference"] = json!("@typeql:read");
    records.extend(table);
    let engine = publish(records)?;
    engine.validate_declarations()?;
    assert_eq!(names(&engine)?, ["dwh.Modern"]);
    Ok(())
}

#[test]
fn conditional_bindings_need_row_inputs_and_cannot_hide_version_in_the_key() -> Result<()> {
    let add_fee = |records: &mut Vec<Value>, table: &mut Value, when: &str| {
        records.push(
            json!({"kind":"field","ref":"@typeql:fee","domain":"@typeql:d",
            "name":"fee","returns":"integer","options":{"kind":"table","entries":{
                "s:when":{"reference":when}}}}),
        );
        table["columns"].as_array_mut().unwrap().push(json!({
            "name":"FEE","value":{"reference":"@typeql:fee"}
        }));
    };
    rejected("binding of enabled for when", |records, table| {
        records.push(
            json!({"kind":"field","ref":"@typeql:flag","domain":"@typeql:d",
            "name":"enabled","returns":"boolean"}),
        );
        add_fee(records, table, "@typeql:flag");
    })?;
    for in_key in [true, false] {
        let message = if in_key {
            "cannot depend on version or ingested_at"
        } else {
            "add a direct binding of fee"
        };
        rejected(message, |records, table| {
            records.push(
                json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:v",
                "method":"gte","arguments":[{"value":2}]}),
            );
            add_fee(records, table, "@typeql:modern");
            if in_key {
                table["storage"]["entries"]["s:key"]["entries"]["n:2"] = json!({"value":"FEE"});
            } else {
                records.push(
                    json!({"kind":"binary","ref":"@typeql:next","left":{"reference":"@typeql:fee"},
                    "right":{"value":1},"operator":"+"}),
                );
                table["columns"][3]["value"]["reference"] = json!("@typeql:next");
            }
        })?;
    }
    Ok(())
}

#[test]
fn conditional_property_requires_coverage_of_the_changes_domain() -> Result<()> {
    let child_fee = |records: &mut Vec<Value>, table: &mut Value, receiver: &str| {
        records.extend([
            json!({"kind":"dimension","ref":"@typeql:child","name":"Child","arguments":1,"parent":"@typeql:d"}),
            json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:v",
                "method":"gte","arguments":[{"value":2}]}),
            json!({"kind":"field","ref":"@typeql:fee","domain":"@typeql:child",
                "name":"fee","returns":"number","options":{"kind":"table","entries":{
                    "s:when":{"reference":"@typeql:modern"}}}}),
            json!({"kind":"member","ref":"@typeql:read","receiver":receiver,
                "name":"fee","scope":{"namespace":"fixture"}}),
        ]);
        table["columns"].as_array_mut().unwrap().push(json!({
            "name":"FEE","value":{"reference":"@typeql:read"}
        }));
    };
    rejected(
        "cannot check when for fee outside its declaration domain",
        |records, table| {
            child_fee(records, table, "@typeql:d");
        },
    )?;

    let mut records = fields();
    let mut table = input("ChildEvents");
    table[1]["table"]["domain"] = json!("@typeql:child");
    child_fee(&mut records, &mut table[1]["table"], "@typeql:child");
    records.push(
        json!({"kind":"member","ref":"@typeql:inherited","receiver":"@typeql:child",
        "name":"version","scope":{"namespace":"fixture"}}),
    );
    table[1]["table"]["columns"][1]["value"]["reference"] = json!("@typeql:inherited");
    records.extend(table);
    let engine = publish(records)?;
    engine.validate_declarations()?;
    assert_eq!(names(&engine)?, ["dwh.ChildEvents"]);

    // The same declaration on a related row is not a condition on this
    // input, even when both rows belong to the same nominal root.
    let mut records = fields();
    let mut table = input("Related");
    records.push(
        json!({"kind":"field","ref":"@typeql:parent","domain":"@typeql:d",
        "name":"parent","returns":"@typeql:d"}),
    );
    child_fee(&mut records, &mut table[1]["table"], "@typeql:parent");
    records.extend(table);
    let engine = publish(records)?;
    engine.validate_declarations()?;
    assert_eq!(names(&engine)?, ["dwh.Related"]);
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
        json!({"kind":"dimension","ref":"@typeql:user","name":"User","arguments":0}),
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
                "name":"id","scope":{"namespace":"fixture"}}),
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

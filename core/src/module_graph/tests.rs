use super::identity_tests::{append_fixture, reference};
use super::*;
use crate::formula::ExpressionKind;

mod facts;
mod history;
mod relative_types;
mod transport;

/// `dwh.<table> = Row:materialized_as{database='main', table=<table>, key={}}`
/// with `columns`, as Lua sends the publication of a local table.
fn table_records(table: &str, columns: Value) -> Vec<Value> {
    // A trusted empty key for tables without an identifying metric.
    table_with_key(table, columns, json!({}))
}

fn table_with_key(table: &str, columns: Value, key: Value) -> Vec<Value> {
    vec![
        json!({"kind":"namespace","ref":format!("@typeql:dwh_{table}"),"name":"dwh",
            "location":{"path":"/model.lua","line":1}}),
        json!({"kind":"export","ref":format!("@typeql:export_{table}"),
            "namespace":format!("@typeql:dwh_{table}"),"name":table,
            "location":{"path":"/model.lua","line":7},
            "table":{"domain":"@typeql:d","storage":{"kind":"table","entries":{
                "s:database":{"value":"main"},"s:table":{"value":table},
                "s:key":{"kind":"table","entries":key}}},
              "columns":columns,"scope":{}}}),
    ]
}

fn row_fixture(mut records: Vec<Value>) -> Value {
    records.insert(
        0,
        json!({"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}}),
    );
    super::identity_tests::proven_fixture(json!({ "records": records }))
}

#[test]
fn transport_references_end_with_the_command() -> Result<()> {
    use crate::{Engine, Transaction};
    for finish in [Transaction::Commit, Transaction::Abort] {
        let mut engine = Engine::memory()?;
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("model")?;
        append_fixture(&engine, row_fixture(Vec::new()))?;
        assert!(engine.transport_reference_count() > 0);
        engine.saved_names_finish()?;
        engine.command(finish)?;
        assert_eq!(engine.transport_reference_count(), 0);
    }
    Ok(())
}

#[test]
fn rejected_writers_do_not_reserve_or_partially_publish_a_table() -> Result<()> {
    use crate::storage::bindings::{BindingKind, Contract};
    for (reject, message, holder) in [
        (true, "changes", "dwh.B"),
        (false, "main.data.rows", "dwh.A"),
    ] {
        let mut engine = crate::Engine::memory()?;
        engine.command(crate::Transaction::Begin)?;
        engine.saved_names_begin("model")?;
        let mut records = vec![
            json!({"kind":"field","ref":"@typeql:id","domain":"@typeql:d",
            "name":"serial","returns":"number",
            "options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        ];
        for (name, database, table) in [("A", "main.data", "rows"), ("B", "main", "data.rows")] {
            let mut writer = table_with_key(
                name,
                json!([
                    {"name":"ID","value":{"reference":"@typeql:id"}}
                ]),
                json!({"n:1":{"value":"ID"}}),
            );
            let entries = &mut writer[1]["table"]["storage"]["entries"];
            entries["s:database"]["value"] = json!(database);
            entries["s:table"]["value"] = json!(table);
            if name == "A" && reject {
                entries["s:changes"] = json!({"kind":"table","entries":{
                    "s:input":{"kind":"table","entries":{"s:database":{"value":"raw"},"s:table":{"value":"feed"}}}
                }});
            } else {
                entries["s:refresh"] =
                    json!({"kind":"table","entries":{"s:mode":{"value":"full"}}});
            }
            records.extend(writer);
        }
        append_fixture(&engine, row_fixture(records))?;
        engine.saved_names_finish()?;
        let errors = engine.declaration_diagnostics(Some("/model.lua"))?;
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].message.contains(message), "{errors:?}");
        engine.command(crate::Transaction::Commit)?;
        let tables = engine.with(|| {
            crate::context::current()
                .store
                .published_bindings(BindingKind::Table)
        })?;
        assert_eq!(tables.len(), 1);
        let Contract::Representation(table) = &tables[0].1.contract else {
            panic!("table expected")
        };
        assert_eq!(table.name, holder);
    }
    Ok(())
}

#[test]
fn the_retired_from_declaration_is_not_a_wire_alias() {
    let error = serde_json::from_value::<crate::lua_boundary::SdkConstruction>(json!({
        "name":"binding_from", "ref":"@typeql:old", "target":"@typeql:d",
        "target_scope":{}, "tables":[]
    }))
    .unwrap_err();
    assert!(
        error.to_string().contains("unknown variant `binding_from`"),
        "{error}"
    );
}

#[test]
fn storage_checks_are_optional_and_each_requested_table_set_must_suffice() {
    let requirement = |line: usize, table: Option<&str>| {
        let options = match table {
            None => json!({}),
            Some(name) => json!({"s:from":{"kind":"table","entries":{
                "n:1":{"reference":{"$typeql_name":{"kind":"object",
                    "value":{"namespace":"dwh","name":name}}}}
            }}}),
        };
        json!({"kind":"sdk","name":"require_storage","ref":format!("@typeql:check_{line}"),
            "location":{"path":"/model.lua","line":line},"target":"@typeql:d",
            "target_scope":{"namespace":"fixture"},"options":{"kind":"table","entries":options}})
    };
    for (publish, checks, failure) in [
        (false, vec![], None),
        (
            false,
            vec![requirement(8, None)],
            Some((8, "require_storage: нет подходящих опубликованных таблиц")),
        ),
        (
            true,
            vec![requirement(8, None), requirement(9, Some("full"))],
            None,
        ),
        (
            true,
            vec![requirement(8, None), requirement(9, Some("ids"))],
            Some((9, "amount")),
        ),
    ] {
        let mut engine = crate::Engine::memory().unwrap();
        engine.command(crate::Transaction::Begin).unwrap();
        engine.saved_names_begin("model").unwrap();
        let key = crate::storage::CellNameKey::base_key(
            &crate::semantic_plan::identity::NominalDeclKey {
                namespace: "fixture".into(), name: "Row".into(),
            },
        ).unwrap();
        let mut records = vec![
            json!({"kind":"field","ref":"@typeql:amount","domain":"@typeql:d","name":"amount",
                "returns":"number"}),
        ];
        if publish {
            for table in ["ids", "full"] {
                let mut columns = vec![json!({"name":"ID","value":{"reference":{"$typeql_name":key}}})];
                if table == "full" {
                    columns.push(json!({"name":"AMOUNT","value":{"reference":"@typeql:amount"}}));
                }
                records.extend(table_with_key(
                    table,
                    json!(columns),
                    json!({"n:1":{"value":"ID"}}),
                ));
            }
        }
        records.extend(checks);
        append_fixture(&engine, row_fixture(records)).unwrap();
        engine.saved_names_finish().unwrap();
        if let Some((line, message)) = failure {
            let errors = engine.declaration_diagnostics(Some("/model.lua")).unwrap();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].site.location.line, line);
            assert!(errors[0].message.contains(message), "{}", errors[0]);
        } else {
            engine.validate_declarations().unwrap();
        }
        engine.command(crate::Transaction::Commit).unwrap();
    }
}

#[test]
fn a_failed_column_fails_its_table_once_and_leaves_the_schema_readable() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("model").unwrap();
    let mut records = table_records("valid", json!([]));
    records.push(json!({"kind":"sdk","name":"invalid","ref":"@typeql:broken",
        "message":"invalid declaration","location":{"path":"/model.lua","line":5}}));
    records.extend(table_records(
        "invalid",
        json!([{"name":"BAD","value":{"reference":"@typeql:broken"}}]),
    ));
    append_fixture(&engine, row_fixture(records)).unwrap();
    engine
        .with(|| {
            crate::context::with(|context| {
                let schema =
                    serde_json::to_value(crate::read_model::inspect_schema(&context.store)?)
                        .unwrap();
                assert_eq!(
                    schema,
                    json!([
                        {"schema":"main","table":"invalid","skipped":"invalid declaration"},
                        {"schema":"main","table":"valid","name":"Row","fields":[],
                         "row_key":{"rule":"explicit key","columns":[],"premises":[]}}
                    ])
                );
                assert_eq!(
                    context
                        .store
                        .cell_errors(Some("/model.lua"))?
                        .into_iter()
                        .map(|error| error.message)
                        .collect::<Vec<_>>(),
                    // The table forwards the column cause without a second diagnostic.
                    ["invalid declaration"]
                );
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
    engine.saved_names_finish().unwrap();
    engine.command(crate::Transaction::Commit).unwrap();
}

#[test]
fn schema_skips_each_broken_table_and_reads_the_others() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("model").unwrap();
    let mut records = table_records("valid", json!([]));
    records.extend(table_records("nonset", json!([])));
    append_fixture(&engine, row_fixture(records)).unwrap();
    engine
        .with(|| {
            crate::context::with(|context| {
                let number = type_cell_for(
                    &crate::semantic_plan::Type::builtin(
                        crate::semantic_plan::identity::BuiltinKind::Number,
                    ),
                    &mut complete,
                )?;
                let literal = complete(CellFormula {
                    operation: Operation::Literal(crate::storage::cell_operation::Datum::from(
                        json!(2),
                    )),
                    inputs: vec![crate::storage::CellInput::Cell(number)],
                })?;
                let table = context
                    .store
                    .cell_get_name(&crate::storage::CellNameKey::object("dwh", "nonset"))?
                    .expect("nonset table");
                let Some(Operation::ImplementationRepresentation {
                    binding: nonset, ..
                }) = context
                    .store
                    .formula(&table.cell)?
                    .map(|formula| formula.operation)
                else {
                    panic!("nonset is a table");
                };
                // The representation of "nonset" now names a value, not a dimension.
                let origin = context.store.name_owner(None)?;
                context
                    .store
                    .physical_input(&nonset, "domain", literal, origin)?;
                let schema =
                    serde_json::to_value(crate::read_model::inspect_schema(&context.store)?)
                        .unwrap();
                assert_eq!(
                    schema,
                    json!([
                        {"schema":"main","table":"nonset",
                         "skipped":"physical representation has no dimension type"},
                        {"schema":"main","table":"valid","name":"Row","fields":[],
                         "row_key":{"rule":"explicit key","columns":[],"premises":[]}}
                    ])
                );
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
    engine.command(crate::Transaction::Abort).unwrap();
}

#[test]
fn failed_module_discards_new_binding_before_schema_reads() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("valid").unwrap();
    append_fixture(&engine, row_fixture(table_records("valid", json!([])))).unwrap();
    engine.saved_name_scope_finish("valid", false).unwrap();
    engine.saved_name_scope("failed", false, true).unwrap();
    append_fixture(
        &engine,
        json!({ "records": table_records("discarded", json!([])) }),
    )
    .unwrap();
    // The owner receives this failure immediately after the module's Lua error.
    engine.saved_name_failure("failed", false).unwrap();
    engine.saved_names_finish().unwrap();
    engine.command(crate::Transaction::Commit).unwrap();
    engine.with(|| {
        crate::context::with(|context| {
            let schema = crate::read_model::inspect_schema(&context.store).unwrap();
            assert_eq!(
                serde_json::to_value(schema).unwrap(),
                json!([{"schema":"main","table":"valid","name":"Row","fields":[],
                    "row_key":{"rule":"explicit key","columns":[],"premises":[]}}]),
            );
            assert_eq!(context.store.physical_bindings().unwrap().len(), 1);
        })
    });
}

/// The cell of a published table is the only record of its contract: a
/// republication with other bindings selects a new cell, and a reopened
/// store reads exactly the literals and inputs of that cell.
#[test]
fn table_contract_is_its_cell_across_republication_and_reopen() -> Result<()> {
    use crate::storage::bindings::{columns, Contract, Storage};
    use crate::storage::{CellNameKey, ProjectName};
    let root = std::env::temp_dir().join(format!(
        "typeql-binding-cells-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("model.redb");
    // (physical table, column names) as readers see them, and the cell.
    let read = |engine: &crate::Engine| -> Result<(String, Vec<String>, crate::storage::CellId)> {
        engine.with(|| {
            crate::context::with(|c| {
                let mut tables = c
                    .store
                    .physical_bindings()?
                    .into_iter()
                    .filter_map(|(key, binding)| match binding.contract {
                        Contract::Representation(table) => Some((key, table)),
                        Contract::Recovery(_) => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(tables.len(), 1);
                let (key, table) = tables.pop().unwrap();
                let Storage::Table(storage) = &table.storage else {
                    panic!("a physical table");
                };
                let names = columns(&c.store, &table.selection.cell(&c.store)?)?
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect();
                let cell = c
                    .store
                    .cell_get_name(&CellNameKey::Project(ProjectName::Binding(key)))?
                    .unwrap()
                    .cell;
                // Every reader goes through the cell the Name selects.
                let Some(Operation::ImplementationRepresentation { storage: literal, .. }) =
                    c.store.formula(&cell)?.map(|formula| formula.operation)
                else {
                    panic!("the binding selects its table cell");
                };
                assert_eq!(literal, table.storage);
                Ok((storage.table.clone(), names, cell))
            })
        })
    };
    let publish = |engine: &mut crate::Engine, table: &str, columns: Value| -> Result<()> {
        engine.command(crate::Transaction::Begin)?;
        engine.saved_names_begin("model")?;
        engine.saved_name_scope("model", false, true)?;
        let mut records = vec![json!({"kind":"field","ref":"@typeql:f","domain":"@typeql:d",
            "name":"value","returns":"number","location":{"path":"/model.lua","line":2}})];
        // One table object `dwh.rows`, published again with other bindings.
        records.extend(table_records(table, columns));
        records[2]["name"] = json!("rows");
        append_fixture(engine, row_fixture(records))?;
        engine.save_module_return(crate::lua_boundary::ModuleSave {
            name: "model".into(),
            path: "/model.lua".into(),
            output: crate::lua_boundary::LuaValue::Literal(crate::datum::Datum::Boolean(true)),
            callables: Default::default(),
            conservative: Vec::new(),
        })?;
        engine.saved_name_scope_finish("model", false)?;
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        engine.command(crate::Transaction::Commit)
    };
    let mut engine = crate::Engine::open(&path)?;
    publish(&mut engine, "first", json!([]))?;
    let (table, names, first) = read(&engine)?;
    assert_eq!((table.as_str(), names.len()), ("first", 0));
    publish(
        &mut engine,
        "second",
        json!([{"name":"VALUE","value":{"reference":"@typeql:f"}}]),
    )?;
    let republished = read(&engine)?;
    // The same binding address now selects the new cell only.
    assert_eq!(republished.0, "second");
    assert_eq!(republished.1, ["VALUE"]);
    assert_ne!(republished.2, first);
    drop(engine);
    let reopened = crate::Engine::open(&path)?;
    assert_eq!(read(&reopened)?, republished);
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
    Ok(())
}

#[test]
fn lua_catalog_registration_is_retired() {
    let error = serde_json::from_value::<crate::lua_boundary::LuaRequest>(json!({
        "operation":"catalog","method":"register","plans":[],"declarations":[],
        "nodes":[{"key":"retired-registration","tag":"atom","name":"Retired"}]
    }))
    .err()
    .expect("retired catalog registration");
    assert!(
        error.to_string().contains("unknown variant") && error.to_string().contains("catalog"),
        "{error}"
    );
}

#[test]
fn rejected_records_without_project_keep_the_cause_and_clear_after_repair() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("model").unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                c.module_graph.borrow_mut().reject_module(
                    Some("@typeql:bad"),
                    crate::lua_boundary::DeclarationLocation {
                        path: "/model.lua".into(),
                        line: 1,
                    },
                    None,
                    None,
                    "module root cause",
                )
            })
        })
        .unwrap();
    append_fixture(&engine,json!({"records":[
            {"kind":"member","ref":"@typeql:dependent","receiver":"@typeql:bad","name":"x","location":{"path":"/model.lua","line":2}}
        ]})).unwrap();
    for reference in ["@typeql:bad", "@typeql:dependent"] {
        let error = engine.check_references(&[reference.into()]).unwrap_err();
        assert!(error.to_string().contains("module root cause"), "{error}");
    }
    // A successful callback must not inherit a preceding callback's error.
    engine.check_references(&[]).unwrap();
    assert!(engine.validate_declarations().is_err());
    engine.saved_names_finish().unwrap();
    engine.command(crate::Transaction::Commit).unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    // Executing the module again replaces its diagnostic names.
    engine.saved_names_begin("model").unwrap();
    engine.saved_name_scope("model", false, true).unwrap();
    engine.saved_names_finish().unwrap();
    assert!(engine
        .declaration_diagnostics(Some("/model.lua"))
        .unwrap()
        .is_empty());
    engine.validate_declarations().unwrap();
}
#[test]
fn saved_type_projection_reads_its_cell_without_publication() {
    let mut owner = crate::Engine::memory().unwrap();
    owner.command(crate::Transaction::Begin).unwrap();
    append_fixture(&owner, super::identity_tests::proven_fixture(json!({"records":[

        {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}},"location":{"path":"/virtual/cold-type.lua","line":1}}
    ]}))).unwrap();
    owner.command(crate::Transaction::Commit).unwrap();

    let published = owner.published().unwrap();
    let store = published.reader().unwrap();
    let before = store.stats();
    let selector = crate::read_model::InspectSelector::Name {
        namespace: "fixture".into(),
        name: "Row".into(),
    };
    let view = serde_json::to_value(published.inspect_model(selector).unwrap()).unwrap();
    let cell = store.cell_name("fixture", "Row").unwrap().unwrap().cell;
    assert_eq!(view["dimension"]["cell"], cell.to_string());
    assert_eq!(view["dimension"]["type"]["name"], "Row");
    assert_eq!(
        view["dimension"]["type"]["definition"]["path"],
        "/virtual/cold-type.lua"
    );
    assert_eq!(before, store.stats());
}

#[test]
fn changing_realization_does_not_invalidate_a_logical_member() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    append_fixture(&engine,super::identity_tests::proven_fixture(json!({"records":[

            {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}},"location":{"path":"/virtual/cell-model.lua","line":1}},
            {"kind":"field","ref":"@typeql:f","domain":"@typeql:d","name":"value","returns":"number","location":{"path":"/virtual/cell-model.lua","line":2}}
        ]}))).unwrap();
    let both = engine
        .with(|| {
            crate::context::with(|c| {
                let graph = c.module_graph.borrow();
                let domain = reference(&graph, &json!("@typeql:d"))?;
                let crate::semantic_plan::values::StaticType::Set(dtype) =
                    c.store.require_result(&domain)?.r#type
                else {
                    panic!("domain")
                };
                let null = crate::semantic_plan::Type::builtin(
                    crate::semantic_plan::identity::BuiltinKind::Null,
                );
                type_cell_for(&dtype.union(&null)?, &mut complete)
            })
        })
        .unwrap();
    append_fixture(&engine,super::identity_tests::proven_fixture(json!({"records":[
        {"kind":"formula","ref":"@typeql:compound","domain":{"$typeql_cell":both},"name":"compound","formula":{"reference":"@typeql:f"}}
    ]}))).unwrap();
    let compound_key = engine
        .with(|| {
            crate::context::with(|c| -> Result<_> {
                let population = c
                    .store
                    .cell_dimension_domain(&both)?
                    .expect("compound domain");
                Ok(crate::storage::CellNameKey::metric(
                    "fixture",
                    "compound",
                    population.key()?,
                ))
            })
        })
        .unwrap();
    let snapshot =
        |engine: &crate::Engine| {
            engine.with(||crate::context::with(|c|->Result<Value> {
        let binding=c.store.cell_get_name(&compound_key)?.unwrap();
        Ok(json!({"cell":binding.cell,"result":c.store.require_result(&binding.cell)?}))
    })).unwrap()
        };
    let original = snapshot(&engine);
    append_fixture(
        &engine,
        json!({ "records": table_records("stored", json!([])) }),
    )
    .unwrap();
    engine
        .with(|| {
            crate::context::with(|c| -> Result<()> {
                use crate::storage::bindings::{Contract, Storage};
                let mut bindings = c.store.physical_bindings()?;
                assert_eq!(bindings.len(), 1);
                let (key, mut binding) = bindings.pop().unwrap();
                let Contract::Representation(source) = &mut binding.contract else {
                    panic!("expected a representation contract");
                };
                let before = c.store.stats().cells_created;
                source.storage = Storage::Table(crate::storage::bindings::TableStorage {
                    database: "main".into(),
                    table: "updated".into(),
                    // A trusted empty key: these fixture tables store no metric.
                    key: Some(vec![]),
                    json: Default::default(),
                });
                use crate::storage::{CellNameKey, ProjectName};
                let root = c
                    .store
                    .cell_get_name(&CellNameKey::Project(ProjectName::Binding(key.clone())))?
                    .unwrap();
                let origin = root.metadata.owner_origin();
                c.store.stage_physical_binding(
                    &key,
                    root.cell,
                    binding.contract,
                    origin,
                    root.metadata.definition().cloned(),
                )?;
                // Only the new table cell, which records the contract.
                assert_eq!(c.store.stats().cells_created, before + 1);
                Ok(())
            })
        })
        .unwrap();
    assert_eq!(snapshot(&engine), original);
    engine.command(crate::Transaction::Commit).unwrap();
    let reader = crate::Engine::for_store(engine.0.store.clone());
    assert_eq!(snapshot(&reader), original);
}

#[test]
fn a_hidden_declaration_is_no_candidate_and_a_visible_narrower_one_has_no_priority() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    append_fixture(&engine, super::identity_tests::proven_fixture(json!({"records":[

        {"kind":"dimension","ref":"@typeql:a","name":"A","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
        {"kind":"dimension","ref":"@typeql:b","name":"B","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
        {"kind":"field","ref":"@typeql:specific","namespace":"specific","name":"value",
            "domain":"@typeql:a","returns":"number"},
        {"kind":"namespace","ref":"@typeql:general_ns","name":"general","location":{"path":"fixture.lua","line":1}},
        {"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:union",
            "left":{"dimension":"@typeql:a"},"right":{"dimension":"@typeql:b"}},
        {"kind":"export","ref":"@typeql:general_domain","namespace":"@typeql:general_ns","name":"Domain",
            "location":{"path":"fixture.lua","line":1},"value":"@typeql:union"},
        {"kind":"formula","ref":"@typeql:general","namespace":"general","name":"value",
            "domain":{"$typeql_name":{"kind":"object","value":{"namespace":"general","name":"Domain"}}},"formula":{"reference":"@typeql:specific"}},
        {"kind":"file_scope","path":"hidden.lua","scope":{"imports":[
            {"namespace":"general"},{"namespace":"specific","views":[{"hide":["value"]}]}
        ]}},
        {"kind":"file_scope","path":"visible.lua","scope":{"imports":[
            {"namespace":"general"},{"namespace":"specific"}
        ]}}
    ]}))).unwrap();
    engine
        .with(|| {
            crate::context::with(|c| -> Result<()> {
                let graph = c.module_graph.borrow();
                let general = reference(&graph, &json!("@typeql:general"))?;
                let specific = reference(&graph, &json!("@typeql:specific"))?;
                let lookup = |path: &str, receiver: &str| {
                    graph.lookup_decision(
                        &json!({"name":"value","scope":{"path":path}}),
                        &reference(&graph, &json!(receiver))?,
                        false,
                    )
                };
                // A hidden declaration is no candidate. The same read is
                // ambiguous in the file that sees both: the narrower domain
                // gives the specific declaration no priority.
                for (path, receiver) in [("hidden.lua", "@typeql:a"), ("visible.lua", "@typeql:b")]
                {
                    let selected = lookup(path, receiver)?;
                    assert_eq!(selected.candidates.len(), 1);
                    let [(name, cell)] = selected.names.as_slice() else {
                        panic!("expected one applicable declaration for {path}")
                    };
                    assert_eq!(name.member().unwrap().0.as_str(), "general");
                    assert_eq!(*cell, general);
                    assert!(selected.formula.operation.condition().is_none());
                }
                let ambiguous = lookup("visible.lua", "@typeql:a")?;
                let Some(
                    crate::semantic_plan::evaluation::SelectionCondition::RejectedNameConflict {
                        conflicts,
                    },
                ) =
                    ambiguous.formula.operation.condition()
                else {
                    panic!("two applicable declarations must conflict")
                };
                let mut namespaces = conflicts[0]
                    .bindings
                    .iter()
                    .map(|key| key.member().unwrap().0.as_str())
                    .collect::<Vec<_>>();
                namespaces.sort_unstable();
                assert_eq!(namespaces, ["general", "specific"]);
                for cell in [general, specific] {
                    assert!(ambiguous
                        .formula
                        .inputs
                        .contains(&crate::storage::CellInput::Cell(cell)));
                }
                Ok(())
            })
        })
        .unwrap();
}

#[test]
fn projections_share_exact_applications_across_aliases_and_read_saved_prefixes() -> Result<()> {
    use crate::interrupt::{WorkCounters, WorkKind};

    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    append_fixture(
        &engine,
        json!({"records":[
            {"kind":"sdk","name":"tuple","ref":"@typeql:tuple","values":[
                {"kind":"table","entries":{"s:note":{"value":"hello"},"s:flag":{"value":true}}}]},
            {"kind":"member","ref":"@typeql:note","receiver":"@typeql:tuple","name":"note"},
            {"kind":"member","ref":"@typeql:flag","receiver":"@typeql:tuple","name":"flag"}
        ]}),
    )?;
    engine.with(|| {
        crate::context::with(|c| -> Result<()> {
            let graph = c.module_graph.borrow();
            let root = reference(&graph, &json!({"$typeql_builtin":"Unit"}))?;
            let note = reference(&graph, &json!("@typeql:note"))?;
            let flag = reference(&graph, &json!("@typeql:flag"))?;
            let application = CellFormula::application(root, note);
            let id = application.id()?;
            let compile = |columns| crate::sql::planner::compile_metrics(&c.store, &root, columns);
            let work = WorkCounters::default();
            let _guard = work.enter();
            let query = compile(vec![("a".into(), note), ("b".into(), note)])?;
            assert!(query.sql.contains("AS \"a\"") && query.sql.contains("AS \"b\""));
            assert_eq!(work.count(WorkKind::TemporaryEvaluations), 1);
            assert_eq!(work.count(WorkKind::TemporaryLocalHits), 1);
            assert!(c.store.cell(&id).is_none());

            // A declaration now owns the common prefix. Distinct requests
            // reuse that exact cell and compute only their unsaved columns.
            assert_eq!(complete(application)?, id);
            compile(vec![("a".into(), note)])?;
            compile(vec![("alias".into(), note), ("other".into(), flag)])?;
            assert_eq!(work.count(WorkKind::TemporaryStoredHits), 2);
            assert_eq!(work.count(WorkKind::TemporaryEvaluations), 2);
            Ok(())
        })
    })
}

#[test]
fn cold_product_construction_retains_owned_cells_across_commit() {
    use crate::formula::Expression;
    use crate::model::MetricShape;
    use crate::semantic_plan::{
        values::{Source, StaticType, Value as SavedValue},
        Expr,
    };

    fn literal(expression: &Expr) -> &crate::datum::Datum {
        let Expr::Node(node) = expression else {
            panic!("missing literal node")
        };
        let Expression {
            kind: ExpressionKind::Literal { value, .. },
            ..
        } = node.as_ref()
        else {
            panic!("expected literal, got {node:?}");
        };
        value
    }

    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    append_fixture(
        &engine,
        json!({"records":[
            {"kind":"sdk","name":"tuple","ref":"@typeql:tuple","values":[
                {"kind":"table","entries":{
                    "s:note":{"value":""},
                    "s:flag":{"value":false},
                    "s:amount":{"value":0}}}]},
            {"kind":"sdk","name":"tuple","ref":"@typeql:pair","values":[
                {"value":0},{"value":false}]},
            {"kind":"member","ref":"@typeql:note","receiver":"@typeql:tuple","name":"note"}
        ]}),
    )
    .unwrap();
    let unit = engine
        .with(|| {
            crate::context::with(|c| -> Result<_> {
                let cell = reference(&c.module_graph.borrow(), &json!({"$typeql_builtin":"Unit"}))?;
                c.store.cell_bind(
                    "fixtures",
                    "Unit",
                    &CellName {
                        source: None,
                        cell,
                        metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                    },
                )?;
                Ok(cell)
            })
        })
        .unwrap();
    let entries = engine
        .with(|| {
            crate::context::with(|c| -> Result<_> {
                let graph = c.module_graph.borrow();
                ["tuple", "pair"]
                    .into_iter()
                    .map(|name| {
                        let cell = reference(&graph, &json!(format!("@typeql:{name}")))?;
                        c.store.cell_bind(
                            "fixtures",
                            name,
                            &CellName {
                                source: None,
                                cell: cell.clone(),
                                metadata: crate::storage::NameMetadata::fixture(
                                    "fixture", None, None,
                                ),
                            },
                        )?;
                        Ok((name, cell))
                    })
                    .collect::<Result<Vec<_>>>()
            })
        })
        .unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                let cell = reference(&c.module_graph.borrow(), &json!("@typeql:note"))?;
                c.store.cell_bind(
                    "fixtures",
                    "note",
                    &CellName {
                        source: None,
                        cell,
                        metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                    },
                )
            })
        })
        .unwrap();
    engine.command(crate::Transaction::Commit).unwrap();
    let store = engine.published().unwrap().reader().unwrap();
    for (name, cell) in entries {
        assert_eq!(
            store.cell_name("fixtures", name).unwrap().unwrap().cell,
            cell
        );
        assert!(
            matches!(store.formula(&cell).unwrap().unwrap().operation, Operation::Product { named, .. } if named == (name == "tuple"))
        );
        let completed = store.require_result(&cell).unwrap();
        let (SavedValue::Metric(plan), StaticType::Metric(dtype)) =
            (completed.value, completed.r#type)
        else {
            panic!("expected saved metric");
        };
        assert!(matches!(plan.source, Source::Unit));
        let Expr::Node(expression) = plan.expression else {
            panic!("missing formula node")
        };
        match (name, expression.as_ref()) {
            (
                "pair",
                Expression {
                    kind:
                        ExpressionKind::Call {
                            name,
                            arguments: values,
                        },
                    ..
                },
            ) => {
                assert_eq!(name, "tuple");
                assert_eq!(plan.shape, MetricShape::Scalar);
                assert_eq!(
                    values.iter().map(literal).collect::<Vec<_>>(),
                    [
                        &crate::datum::Datum::Integer(0),
                        &crate::datum::Datum::Boolean(false)
                    ]
                );
            }
            (
                "tuple",
                Expression {
                    meta,
                    kind: ExpressionKind::Call { name, arguments },
                },
            ) => {
                assert_eq!(plan.shape, MetricShape::Scalar);
                assert_eq!(name, "tuple");
                let [amount, flag, note] = arguments.as_slice() else {
                    panic!("expected three roles");
                };
                assert_eq!(
                    [literal(amount), literal(flag), literal(note)],
                    [
                        &crate::datum::Datum::Integer(0),
                        &crate::datum::Datum::Boolean(false),
                        &crate::datum::Datum::String(String::new())
                    ]
                );

                let fields = meta
                    .named_fields
                    .as_ref()
                    .expect("missing saved field labels");
                let named_values = fields
                    .iter()
                    .map(|field| (field.name.as_str(), literal(&field.value)))
                    .collect::<Vec<_>>();
                assert_eq!(
                    named_values,
                    [
                        ("amount", &crate::datum::Datum::Integer(0)),
                        ("flag", &crate::datum::Datum::Boolean(false)),
                        ("note", &crate::datum::Datum::String(String::new()))
                    ]
                );
                let null = crate::semantic_plan::Type::builtin(
                    crate::semantic_plan::identity::BuiltinKind::Null,
                );
                for (index, name) in ["amount", "flag", "note"].into_iter().enumerate() {
                    let projection = dtype.result.role_projection(name, &null).unwrap().unwrap();
                    assert_eq!(projection.role, name);
                    assert_eq!(projection.alternatives[0].position, index);
                }
            }
            _ => panic!("unexpected saved product expression"),
        }
    }
    let note = store.cell_name("fixtures", "note").unwrap().unwrap().cell;
    let graph =
        crate::sql::planner::compile_metrics(&store, &unit, vec![("note".into(), note)]).unwrap();
    let sql = graph.sql;
    assert!(
        sql.contains("'' AS \"note\"") && !sql.contains("ARRAY_CONSTRUCT"),
        "{sql}"
    );
}

#[test]
fn published_alias_of_defined_dimension_preserves_exact_member_type() -> Result<()> {
    use crate::semantic_plan::identity::BuiltinKind;
    use crate::semantic_plan::{values::StaticType, Type};

    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    let view = |name| json!({"$typeql_name":{"kind":"object","value":{"namespace":"exports","name":name}}});
    append_fixture(
        &engine,
        super::identity_tests::proven_fixture(json!({"records":[
            {"kind":"namespace","ref":"@typeql:exports","name":"exports",
                "location":{"path":"fixture.lua","line":1}},
            {"kind":"dimension","ref":"@typeql:row","name":"Row","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
            {"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:nullable-bool",
                "left":{"dimension":"boolean"},"right":{"dimension":"null"}},
            {"kind":"field","ref":"@typeql:flag","domain":"@typeql:row","name":"confirmed",
                "returns":"@typeql:nullable-bool"},
            {"kind":"member","ref":"@typeql:observed","receiver":"@typeql:row","name":"confirmed",
                "scope":{"namespace":"fixture"}},
            {"kind":"call","ref":"@typeql:defined","callee":"@typeql:observed","method":"defined","arguments":[]},
            {"kind":"export","ref":"@typeql:defined-export","namespace":"@typeql:exports","name":"Confirmed",
                "value":"@typeql:defined","location":{"path":"fixture.lua","line":6}},
            {"kind":"export","ref":"@typeql:alias-export","namespace":"@typeql:exports","name":"Alias",
                "value":view("Confirmed"),"location":{"path":"fixture.lua","line":7}},
            {"kind":"member","ref":"@typeql:direct","receiver":"@typeql:defined","name":"confirmed",
                "scope":{"namespace":"fixture"}},
            {"kind":"member","ref":"@typeql:alias","receiver":view("Alias"),"name":"confirmed",
                "scope":{"namespace":"fixture"}},
            {"kind":"member","ref":"@typeql:wide","receiver":"@typeql:row","name":"confirmed",
                "scope":{"namespace":"fixture"}}
        ]})),
    )?;
    engine.with(|| {
        crate::context::with(|context| {
            let graph = context.module_graph.borrow();
            let result = |address| -> Result<Type> {
                let cell = reference(&graph, &json!(address))?;
                let result = context.store.require_result(&cell)?;
                let StaticType::Metric(dtype) = result.r#type else {
                    panic!("expected a metric at {address}, found {:?}", result.value);
                };
                Ok(dtype.result)
            };
            let boolean = Type::builtin(BuiltinKind::Bool);
            assert_eq!(
                result("@typeql:wide")?,
                boolean.union(&Type::builtin(BuiltinKind::Null))?
            );
            assert_eq!(result("@typeql:direct")?, boolean);
            assert_eq!(result("@typeql:alias")?, boolean);
            Ok(())
        })
    })
}

#[test]
fn file_scope_facts_belong_to_the_executing_module() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("demo.model").unwrap();
    engine.module_executing("demo.model", "demo/model.lua");
    engine.saved_name_scope("demo.model", false, true).unwrap();
    let location = json!({"path":"demo/model.lua","line":1});
    let mut outcomes = Vec::new();
    for path in ["demo/model.lua", "demo/other.lua"] {
        for record in [
            json!({"kind":"file_scope","path":path,"scope":{"imports":[]}}),
            json!({"kind":"default_namespace","ref":format!("@typeql:default:{path}"),"path":path,
                "top_level":true,"namespace":null,"location":location}),
        ] {
            outcomes.push(
                append_fixture(&engine, json!({ "records": [record] }))
                    .map_err(|error| error.to_string()),
            );
        }
    }
    let foreign = "file fact for demo/other.lua does not belong to the executing module demo.model";
    assert_eq!(
        outcomes,
        vec![Ok(()), Ok(()), Err(foreign.into()), Err(foreign.into())]
    );
}

#[test]
fn name_cycle_visits_follow_draft_lookups_and_drop_failed_searches() {
    use crate::interrupt::{WorkCounters, WorkKind};

    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    append_fixture(
        &engine,
        row_fixture(vec![json!({
            "kind":"field", "ref":"@typeql:value", "namespace":"demo",
            "name":"value", "domain":"@typeql:d", "returns":"number"
        })]),
    )
    .unwrap();
    engine.saved_names_begin("model").unwrap();
    engine.with(|| {
        crate::context::with(|c| {
            let graph = c.module_graph.borrow();
            let receiver = reference(&graph, &json!("@typeql:d")).unwrap();
            let read = |id: &CellId| {
                graph.lookup_decision(
                    &json!({"name":"value","scope":{"namespace":"demo"}}),
                    id,
                    false,
                )
            };
            let counters = WorkCounters::default();
            let _guard = counters.enter();
            let visits = || counters.count(WorkKind::NameCycleVisits);
            let first = read(&receiver).unwrap().names;
            assert_eq!(first.len(), 1);
            let cold = visits();
            assert!(cold > 0);
            assert_eq!(read(&receiver).unwrap().names, first);
            assert_eq!(visits(), cold);

            // A failed selection must not return partial visits to the draft.
            assert!(read(&CellId::fixture("absent")).is_err());
            assert_eq!(read(&receiver).unwrap().names, first);
            assert_eq!(visits(), cold * 2);
        })
    });
    engine.saved_names_finish().unwrap();
    engine.command(crate::Transaction::Commit).unwrap();
}

#[test]
fn pending_aliases_share_the_missing_name_and_recover_together() -> Result<()> {
    use crate::interrupt::WorkCounters;
    use crate::storage::CellNameKey;

    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("fixture")?;
    let source = CellNameKey::object("exports", "Source");
    let missing =
        json!({"$typeql_name":{"kind":"object","value":{"namespace":"exports","name":"Source"}}});
    append_fixture(
        &engine,
        json!({"records":[
            {"kind":"namespace","ref":"@typeql:ns","name":"exports","location":{"path":"fixture.lua","line":1}},
            {"kind":"export","ref":"@typeql:a","namespace":"@typeql:ns","name":"A",
                "value":missing,"location":{"path":"fixture.lua","line":2}},
            {"kind":"export","ref":"@typeql:b","namespace":"@typeql:ns","name":"B",
                "value":missing,"location":{"path":"fixture.lua","line":3}}
        ]}),
    )?;
    let store = engine.with(|| crate::context::current().store.clone());
    let alias = |name| -> Result<_> {
        let binding = store.cell_name("exports", name)?.unwrap();
        assert_eq!(binding.source.as_ref(), Some(&source));
        Ok(binding.cell)
    };
    let pending = alias("A")?;
    assert_eq!(pending, alias("B")?);
    assert!(matches!(
        store.require_result(&pending)?.value,
        crate::semantic_plan::values::Value::Error(_)
    ));
    let work = WorkCounters::with_cells();
    let _guard = work.enter();
    engine.with(stage_saved_bindings)?;
    let staged = work.take_cells();
    assert_eq!(staged.evaluations, 0, "{staged:?}");
    assert_eq!(staged.cache_hits, 2);
    assert!(store
        .cell_errors(None)?
        .iter()
        .any(|error| error.message.contains("Source")));
    append_fixture(
        &engine,
        super::identity_tests::proven_fixture(json!({"records":[
            {"kind":"dimension","ref":"@typeql:row","name":"Row","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
            {"kind":"export","ref":"@typeql:source","namespace":"@typeql:ns","name":"Source",
                "value":"@typeql:row","location":{"path":"fixture.lua","line":4}}
        ]})),
    )?;
    engine.with(stage_saved_bindings)?;
    let resolved = store.cell_get_name(&source)?.unwrap().cell;
    assert_ne!(resolved, pending);
    assert_eq!(alias("A")?, resolved);
    assert_eq!(alias("B")?, resolved);
    engine.saved_names_finish()?;
    assert!(store.cell(&pending).is_none());
    assert!(store.cell_errors(Some("fixture.lua"))?.is_empty());
    engine.command(crate::Transaction::Commit)
}

#[test]
fn resolved_object_aliases_do_not_build_a_temporary_reader_before_repair() -> Result<()> {
    use crate::interrupt::WorkCounters;

    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("fixture")?;
    let source =
        json!({"$typeql_name":{"kind":"object","value":{"namespace":"exports","name":"Source"}}});
    append_fixture(
        &engine,
        super::identity_tests::proven_fixture(json!({"records":[
            {"kind":"namespace","ref":"@typeql:ns","name":"exports","location":{"path":"fixture.lua","line":1}},
            {"kind":"member","ref":"@typeql:reader","receiver":source,"name":"value",
                "scope":{"namespace":"fixture"},"location":{"path":"fixture.lua","line":2}},
            {"kind":"dimension","ref":"@typeql:row","name":"Row","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
            {"kind":"field","ref":"@typeql:value","domain":"@typeql:row","name":"value","returns":"number"},
            {"kind":"export","ref":"@typeql:source","namespace":"@typeql:ns","name":"Source",
                "value":"@typeql:row","location":{"path":"fixture.lua","line":4}}
        ]})),
    )?;
    engine.with(stage_saved_bindings)?;
    let store = engine.with(|| crate::context::current().store.clone());
    let work = WorkCounters::with_cells();
    let _guard = work.enter();
    let created = store.stats().cells_created;
    append_fixture(
        &engine,
        json!({"records":[
            {"kind":"export","ref":"@typeql:a","namespace":"@typeql:ns","name":"A",
                "value":source,"location":{"path":"fixture.lua","line":5}},
            {"kind":"export","ref":"@typeql:b","namespace":"@typeql:ns","name":"B",
                "value":source,"location":{"path":"fixture.lua","line":6}}
        ]}),
    )?;
    engine.with(stage_saved_bindings)?;
    let wrappers = store.stats().cells_created - created;
    engine.with(advance_saved_wave)?;
    let observed = work.take_cells();
    let target = store.cell_name("exports", "Source")?.unwrap().cell;
    for name in ["A", "B"] {
        let alias = store.cell_name("exports", name)?.unwrap();
        assert_eq!(alias.cell, target);
        assert_eq!(
            alias.source,
            Some(crate::storage::CellNameKey::object("exports", "Source"))
        );
    }
    engine.saved_names_finish()?;
    assert!(store.cell_errors(Some("fixture.lua"))?.is_empty());
    assert!(observed.evaluations > 0);
    assert_eq!(
        observed.evaluations, observed.unique_evaluations,
        "{observed:?}, wrappers={wrappers}"
    );
    assert_eq!(wrappers, 0);
    engine.command(crate::Transaction::Commit)
}

#[test]
fn shared_scalar_cases_keep_their_own_projection_scope() -> Result<()> {
    use super::identity_tests::proven_fixture;
    use crate::interrupt::{WorkCounters, WorkKind};

    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("probe")?;
    append_fixture(
        &engine,
        proven_fixture(json!({"builtins":[
            {"input":"number","name":"Number"},{"input":"integer","name":"Integer"},
            {"input":"null","name":"Null"},{"input":"record","name":"Record"},{"input":"boolean","name":"Bool"}
        ],"records":[
            {"kind":"dimension","ref":"@typeql:d","name":"Deal","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
            {"kind":"dimension","ref":"@typeql:p","name":"P","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
            {"kind":"dimension","ref":"@typeql:q","name":"Q","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
            {"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:nullable","left":{"dimension":"integer"},"right":{"dimension":"null"}},
            {"kind":"field","ref":"@typeql:id","domain":"@typeql:d","name":"serial","returns":"integer"},
            {"kind":"field","ref":"@typeql:g","domain":"@typeql:d","name":"g","returns":"@typeql:nullable"},
            {"kind":"field","ref":"@typeql:amt","domain":"@typeql:d","name":"amt","returns":"@typeql:nullable"},
            {"kind":"field","ref":"@typeql:p_ref","domain":"@typeql:d","name":"p","returns":"@typeql:p"},
            {"kind":"field","ref":"@typeql:q_ref","domain":"@typeql:d","name":"q","returns":"@typeql:q"},
            {"kind":"sdk","name":"tuple","ref":"@typeql:p_pair","values":[{"kind":"table","entries":{"s:a":{"reference":"@typeql:p_ref"},"s:b":{"reference":"@typeql:g"}}}]},
            {"kind":"sdk","name":"tuple","ref":"@typeql:q_pair","values":[{"kind":"table","entries":{"s:a":{"reference":"@typeql:q_ref"},"s:b":{"reference":"@typeql:amt"}}}]}
        ]})),
    )?;
    engine.validate_declarations()?;
    // Each layer reuses the previous scalar case in all three arms. Repeating
    // the tuple guards must not copy earlier projections under new assumptions.
    let mut first_cycle = 0;
    let counters = WorkCounters::default();
    let _guard = counters.enter();
    let mut prev = "@typeql:id".to_owned();
    for i in 1..=8 {
        let f = |name: &str| format!("@typeql:{name}_{i}");
        let records = vec![
            json!({"kind":"call","ref":f("c"),"callee":"@typeql:id","method":"lte","arguments":[{"value":i%4}]}),
            json!({"kind":"call","ref":f("t"),"callee":"@typeql:d","method":"case","arguments":[{"kind":"table","entries":{
                "n:1":{"kind":"table","entries":{"n:1":{"reference":f("c")},"n:2":{"reference":"@typeql:p_pair"}}},
                "s:default":{"reference":"@typeql:q_pair"}
            }}]}),
            json!({"kind":"member","ref":f("a"),"receiver":f("t"),"name":"a"}),
            json!({"kind":"member","ref":f("b"),"receiver":f("t"),"name":"b"}),
            json!({"kind":"call","ref":f("p"),"callee":f("a"),"method":"is","arguments":[{"dimension":"@typeql:p"}]}),
            json!({"kind":"call","ref":f("q"),"callee":f("a"),"method":"is","arguments":[{"dimension":"@typeql:q"}]}),
            json!({"kind":"call","ref":f("val"),"callee":f("b"),"method":"coalesce","arguments":[{"value":0}]}),
            json!({"kind":"binary","ref":f("plus"),"operator":"+","left":{"reference":prev},"right":{"reference":f("val")}}),
            json!({"kind":"binary","ref":f("minus"),"operator":"-","left":{"reference":prev},"right":{"reference":f("val")}}),
            json!({"kind":"call","ref":f("e"),"callee":"@typeql:d","method":"case","arguments":[{"kind":"table","entries":{
                "n:1":{"kind":"table","entries":{"n:1":{"reference":f("p")},"n:2":{"reference":f("plus")}}},
                "n:2":{"kind":"table","entries":{"n:1":{"reference":f("q")},"n:2":{"reference":f("minus")}}},
                "s:default":{"reference":prev}
            }}]}),
        ];
        append_fixture(&engine, json!({"records":records}))?;
        prev = f("e");
        engine.check_references(std::slice::from_ref(&prev))?;
        if i == 4 {
            first_cycle = counters.count(WorkKind::TemporaryEvaluations);
        }
    }
    assert!(counters.count(WorkKind::TemporaryEvaluations) <= 2 * first_cycle);
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(crate::Transaction::Commit)
}

#[test]
fn crosschecks_follow_logical_keys_and_the_exact_referenced_image() -> Result<()> {
    use crate::statistics::{CheckKind, Evidence};
    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("model")?;
    let mut records = vec![
        json!({"kind":"dimension","ref":"@typeql:party","name":"Party","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}}),
        json!({"kind":"field","ref":"@typeql:id","domain":"@typeql:d","name":"serial",
            "returns":"number","options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:code","domain":"@typeql:party","name":"code",
            "returns":"number","options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:label","domain":"@typeql:party","name":"label",
            "returns":"string"}),
        json!({"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:nullable",
            "left":{"dimension":"@typeql:party"},"right":{"dimension":"null"}}),
        json!({"kind":"field","ref":"@typeql:owner","domain":"@typeql:d","name":"owner",
            "returns":"@typeql:nullable"}),
        json!({"kind":"member","ref":"@typeql:link","receiver":"@typeql:owner",
            "name":"code","scope":{"namespace":"fixture"}}),
        json!({"kind":"member","ref":"@typeql:copy","receiver":"@typeql:owner",
            "name":"label","scope":{"namespace":"fixture"}}),
    ];
    records.extend(table_with_key(
        "entries",
        json!([
            {"name":"ENTRY","value":{"reference":"@typeql:id"}},
            {"name":"LINK","value":{"reference":"@typeql:link"}}
        ]),
        json!({"n:1":{"value":"ENTRY"}}),
    ));
    records.extend(table_with_key(
        "flattened",
        json!([
            {"name":"ROW_ID","value":{"reference":"@typeql:id"}},
            {"name":"COPIED","value":{"reference":"@typeql:copy"}}
        ]),
        json!({"n:1":{"value":"ROW_ID"}}),
    ));
    let mut parties = table_with_key(
        "parties",
        json!([
            {"name":"CODE","value":{"reference":"@typeql:code"}},
            {"name":"LABEL","value":{"reference":"@typeql:label"}}
        ]),
        json!({"n:1":{"value":"CODE"}}),
    );
    parties[1]["table"]["domain"] = json!("@typeql:party");
    records.extend(parties);
    append_fixture(&engine, row_fixture(records))?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    let batch = engine.with(|| {
        crate::context::with(|context| crate::data_tests::batch::Batch::build(&context.store))
    })?;
    for (kind, sources) in [
        (CheckKind::Reference, &["entries", "parties"][..]),
        (CheckKind::Coverage, &["entries", "flattened"][..]),
        (
            CheckKind::StoredFormula,
            &["entries", "flattened", "parties"][..],
        ),
    ] {
        let job = batch.jobs.iter().find(|job| {
            job.inputs.len() == sources.len()
                && sources
                    .iter()
                    .all(|t| job.inputs.contains_key(&format!("main.{t}")))
                && job.columns.iter().any(|column| {
                    let crate::statistics::CounterSource::Violations { checks } = &column.source
                    else {
                        return false;
                    };
                    batch.checks.iter().any(|check| {
                        check.kind == kind
                            && checks.contains(&check.id)
                            && matches!(&check.evidence, Evidence::Sql { sql, .. }
                                if sources.iter().all(|source| sql.contains(*source)))
                    })
                })
        });
        assert!(job.is_some(), "{kind:?}: {:?}", batch.checks);
    }
    engine.command(crate::Transaction::Commit)
}

#[test]
fn crosschecks_cannot_use_another_contract_for_the_same_physical_scan() -> Result<()> {
    use crate::statistics::{CheckKind, Evidence};
    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("model")?;
    let mut records = vec![
        json!({"kind":"field","ref":"@typeql:id","domain":"@typeql:d","name":"serial",
            "returns":"number","options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:value","domain":"@typeql:d","name":"amount",
            "returns":"number"}),
    ];
    // Both database/table pairs lower to the same three quoted components.
    // The namespace objects and binding addresses are distinct.
    for (name, database, table) in [
        ("original", "warehouse", "raw.entries"),
        ("second", "warehouse.raw", "entries"),
    ] {
        let mut publication = table_with_key(
            name,
            json!([
                {"name":"ENTRY","value":{"reference":"@typeql:id"}},
                {"name":"AMOUNT","value":{"reference":"@typeql:value"}}
            ]),
            json!({"n:1":{"value":"ENTRY"}}),
        );
        let storage = &mut publication[1]["table"]["storage"]["entries"];
        storage["s:database"]["value"] = json!(database);
        storage["s:table"]["value"] = json!(table);
        records.extend(publication);
    }
    append_fixture(&engine, row_fixture(records))?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    let batch = engine.with(|| {
        crate::context::with(|context| crate::data_tests::batch::Batch::build(&context.store))
    })?;
    let coverage = batch
        .checks
        .iter()
        .filter(|check| check.kind == CheckKind::Coverage)
        .collect::<Vec<_>>();
    assert_eq!(coverage.len(), 2, "{:?}", batch.checks);
    assert!(coverage.iter().all(|check| {
        matches!(&check.evidence, Evidence::NoEvidence { reason } if !reason.is_empty())
    }));
    assert!(!batch.checks.iter().any(|check| {
        matches!(check.kind, CheckKind::StoredFormula | CheckKind::Equation)
            && matches!(&check.evidence, Evidence::Sql { .. })
    }));
    assert!(batch.jobs.iter().all(|job| job.inputs.len() == 1));
    engine.command(crate::Transaction::Commit)
}

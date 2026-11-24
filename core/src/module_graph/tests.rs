use super::identity_tests::{append_fixture, reference};
use super::*;
use crate::formula::ExpressionKind;

#[test]
fn invalid_materialized_columns_leave_the_saved_schema_readable() {
    use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, TableBinding};

    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("model").unwrap();
    append_fixture(
        &engine,
        super::identity_tests::proven_fixture(json!({"records":[
            {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":0}
        ]})),
    )
    .unwrap();
    engine
        .with(|| {
            crate::context::with(|context| {
                let site = DeclarationLocation {
                    path: "/model.lua".into(),
                    line: 7,
                };
                let mut graph = context.module_graph.borrow_mut();
                let source = |graph: &mut Graph, input: &str, table: &str| {
                    graph.binding_source(
                        &ExpressionSite {
                            reference: format!("@typeql:{table}"),
                            location: Some(site.clone()),
                        },
                        DimensionInput::Address(input.into()),
                        TableBinding {
                            database: "main".into(),
                            table: table.into(),
                        },
                        &DisplayScope::default(),
                    )
                };
                source(&mut graph, "@typeql:d", "valid")?;
                let domain = graph.syntax_cell(DimensionInput::Address("@typeql:d".into()))?;
                let broken = complete(CellFormula {
                    operation: Operation::Error("invalid declaration".into()),
                    inputs: vec![],
                })?;
                let column = complete(CellFormula {
                    operation: Operation::Formula { unique: false },
                    inputs: vec![
                        crate::storage::CellInput::Cell(domain),
                        crate::storage::CellInput::Cell(broken),
                    ],
                })?;
                let key = crate::storage::CellNameKey::metric(
                    "fixture",
                    "bad",
                    context
                        .store
                        .cell_dimension_domain(&domain)?
                        .unwrap()
                        .key()?,
                );
                context.store.cell_put_name(
                    &key,
                    &CellName {
                        cell: column,
                        source: None,
                        metadata: NameMetadata::fixture("model", None, None),
                    },
                )?;
                graph.binding_source(
                    &ExpressionSite {
                        reference: "@typeql:invalid".into(),
                        location: Some(site),
                    },
                    DimensionInput::Address("@typeql:d".into()),
                    TableBinding {
                        database: "main".into(),
                        table: "invalid".into(),
                    },
                    &DisplayScope {
                        namespace: Some("fixture".into()),
                        ..Default::default()
                    },
                )?;
                drop(graph);
                let schema =
                    serde_json::to_value(crate::read_model::inspect_schema(&context.store)?)
                        .unwrap();
                assert_eq!(
                    schema,
                    json!([
                        {"schema":"main","table":"invalid",
                         "skipped":"stored column must represent a metric"},
                        {"schema":"main","table":"valid","name":"Row","fields":[]}
                    ])
                );
                assert_eq!(
                    context
                        .store
                        .cell_errors(Some("/model.lua"))?
                        .into_iter()
                        .map(|error| error.message)
                        .collect::<Vec<_>>(),
                    ["stored column must represent a metric"]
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
    use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, TableBinding};

    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("model").unwrap();
    append_fixture(
        &engine,
        super::identity_tests::proven_fixture(json!({"records":[
            {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":0}
        ]})),
    )
    .unwrap();
    engine
        .with(|| {
            crate::context::with(|context| {
                let mut graph = context.module_graph.borrow_mut();
                let fixture = DisplayScope {
                    namespace: Some("fixture".into()),
                    ..Default::default()
                };
                let source =
                    |graph: &mut Graph, table: &str, scope: &DisplayScope| -> Result<String> {
                        let site = ExpressionSite {
                            reference: format!("@typeql:{table}"),
                            location: None,
                        };
                        graph.binding_source(
                            &site,
                            DimensionInput::Address("@typeql:d".into()),
                            TableBinding {
                                database: "main".into(),
                                table: table.into(),
                            },
                            scope,
                        )?;
                        match graph.values.get(&site.reference) {
                            Some(AddressValue::Physical(key)) => Ok(key.clone()),
                            _ => Err("materialized fixture has no handle".into()),
                        }
                    };
                source(&mut graph, "valid", &DisplayScope::default())?;
                let nonset = source(&mut graph, "nonset", &DisplayScope::default())?;
                let domain = graph.syntax_cell(DimensionInput::Address("@typeql:d".into()))?;
                let domain_key = context
                    .store
                    .cell_dimension_domain(&domain)?
                    .unwrap()
                    .key()?;
                let number = type_cell_for(
                    &crate::semantic_plan::Type::builtin(
                        crate::semantic_plan::identity::BuiltinKind::Number,
                    ),
                    &mut complete,
                )?;
                let literal = |value: i64| {
                    complete(CellFormula {
                        operation: Operation::Literal(crate::storage::cell_operation::Datum::from(
                            json!(value),
                        )),
                        inputs: vec![crate::storage::CellInput::Cell(number)],
                    })
                };
                let metric = |name: &str| -> Result<()> {
                    let cell = complete(CellFormula {
                        operation: Operation::Formula { unique: false },
                        inputs: vec![
                            crate::storage::CellInput::Cell(domain),
                            crate::storage::CellInput::Cell(literal(1)?),
                        ],
                    })?;
                    context.store.cell_put_name(
                        &crate::storage::CellNameKey::metric("fixture", name, domain_key.clone()),
                        &CellName {
                            cell,
                            source: None,
                            metadata: NameMetadata::fixture("model", None, None),
                        },
                    )
                };
                metric("id")?;
                source(&mut graph, "mismatch", &fixture)?;
                // The stored selection of "mismatch" predates this name.
                metric("extra")?;
                // The representation of "nonset" now names a value, not a dimension.
                let origin = context.store.name_owner(None)?;
                context
                    .store
                    .physical_input(&nonset, "domain", literal(2)?, origin)?;
                drop(graph);
                let schema =
                    serde_json::to_value(crate::read_model::inspect_schema(&context.store)?)
                        .unwrap();
                assert_eq!(
                    schema,
                    json!([
                        {"schema":"main","table":"mismatch",
                         "skipped":"physical selection is missing column bindings"},
                        {"schema":"main","table":"nonset",
                         "skipped":"physical representation has no dimension type"},
                        {"schema":"main","table":"valid","name":"Row","fields":[]}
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
    use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, TableBinding};

    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("valid").unwrap();
    append_fixture(
        &engine,
        super::identity_tests::proven_fixture(json!({"records":[
            {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":0}
        ]})),
    )
    .unwrap();
    let materialize = |table: &str| {
        engine
            .with(|| {
                crate::context::with(|context| {
                    context.module_graph.borrow_mut().binding_source(
                        &ExpressionSite {
                            reference: format!("@typeql:{table}"),
                            location: None,
                        },
                        DimensionInput::Address("@typeql:d".into()),
                        TableBinding {
                            database: "main".into(),
                            table: table.into(),
                        },
                        &DisplayScope::default(),
                    )
                })
            })
            .unwrap();
    };
    materialize("valid");
    engine.saved_name_scope_finish("valid", false).unwrap();
    engine.saved_name_scope("failed", false, true).unwrap();
    materialize("discarded");
    // The owner receives this failure immediately after the module's Lua error.
    engine.saved_name_failure("failed", false).unwrap();
    engine.saved_names_finish().unwrap();
    engine.command(crate::Transaction::Commit).unwrap();
    engine.with(|| {
        crate::context::with(|context| {
            let schema = crate::read_model::inspect_schema(&context.store).unwrap();
            assert_eq!(
                serde_json::to_value(schema).unwrap(),
                json!([{"schema":"main","table":"valid","name":"Row","fields":[]}]),
            );
            assert_eq!(context.store.physical_bindings().unwrap().len(), 1);
        })
    });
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

        {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":0,"location":{"path":"/virtual/cold-type.lua","line":1}}
    ]}))).unwrap();
    owner.command(crate::Transaction::Commit).unwrap();

    let published = owner.published().unwrap();
    let store = crate::storage::Store::reader(&published).unwrap();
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

            {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":0,"location":{"path":"/virtual/cell-model.lua","line":1}},
            {"kind":"field","ref":"@typeql:f","domain":"@typeql:d","name":"value","returns":"number","location":{"path":"/virtual/cell-model.lua","line":2}}
        ]}))).unwrap();
    let both = engine
        .with(|| {
            crate::context::with(|c| {
                let graph = c.module_graph.borrow();
                let domain = reference(&graph, &json!("@typeql:d"))?;
                let crate::semantic_plan::values::StaticType::Set(dtype) =
                    c.store.cell_result_required(&domain)?.r#type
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
    let snapshot = |engine: &crate::Engine| {
        engine.with(||crate::context::with(|c|->Result<Value> {
        let binding=c.store.cell_get_name(&compound_key)?.unwrap();
        Ok(json!({"cell":binding.cell,"result":c.store.cell_result_required(&binding.cell)?}))
    })).unwrap()
    };
    let original = snapshot(&engine);
    engine
        .with(|| {
            crate::context::with(|c| -> Result<()> {
                use crate::lua_boundary::{
                    DeclarationLocation, DimensionInput, DisplayScope, ExpressionSite, TableBinding,
                };
                use crate::storage::bindings::{Contract, Storage};
                c.module_graph.borrow_mut().binding_source(
                    &ExpressionSite {
                        reference: "@typeql:stored".into(),
                        location: Some(DeclarationLocation {
                            path: "/virtual/cell-model.lua".into(),
                            line: 4,
                        }),
                    },
                    DimensionInput::Address("@typeql:d".into()),
                    TableBinding {
                        database: "main".into(),
                        table: "stored".into(),
                    },
                    &DisplayScope::default(),
                )?;
                let mut bindings = c.store.physical_bindings()?;
                assert_eq!(bindings.len(), 1);
                let (key, mut binding) = bindings.pop().unwrap();
                let Contract::Representation(source) = &mut binding.contract else {
                    panic!("expected a representation contract");
                };
                let before = c.store.stats().cells_created;
                source.storage = Storage::Table {
                    database: "main".into(),
                    table: "updated".into(),
                };
                let origin = NameOwner::from_module(binding.owner.clone());
                use crate::storage::{CellNameKey, ProjectName};
                let root = c
                    .store
                    .cell_get_name(&CellNameKey::Project(ProjectName::Binding(key.clone())))?
                    .unwrap();
                c.store.stage_physical_binding(
                    &key,
                    root.cell,
                    binding.contract,
                    origin,
                    root.metadata.definition().cloned(),
                )?;
                assert_eq!(c.store.stats().cells_created, before);
                Ok(())
            })
        })
        .unwrap();
    assert_eq!(snapshot(&engine), original);
    engine.command(crate::Transaction::Commit).unwrap();
    let reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
        engine.0.store.clone(),
    )));
    assert_eq!(snapshot(&reader), original);
}

#[test]
fn hidden_specific_declaration_cannot_shadow_visible_general_declaration() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    append_fixture(&engine, super::identity_tests::proven_fixture(json!({"records":[

        {"kind":"dimension","ref":"@typeql:a","name":"A","arguments":0},
        {"kind":"dimension","ref":"@typeql:b","name":"B","arguments":0},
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
                let receiver = reference(&graph, &json!("@typeql:a"))?;
                let general = reference(&graph, &json!("@typeql:general"))?;
                let specific = reference(&graph, &json!("@typeql:specific"))?;
                for (path, namespace, expected, candidate_count) in [
                    ("hidden.lua", "general", general, 1),
                    ("visible.lua", "specific", specific, 2),
                ] {
                    let selected = graph.lookup_decision(
                        &json!({"name":"value","scope":{"path":path}}),
                        &receiver,
                        false,
                    )?;
                    assert_eq!(selected.candidates.len(), candidate_count);
                    let [(name, cell)] = selected.names.as_slice() else {
                        panic!("expected one winner for {path}")
                    };
                    let (scope, spelling) = name.member().unwrap();
                    assert_eq!(scope.public(), Some(namespace));
                    assert_eq!(spelling, "value");
                    assert_eq!(*cell, expected);
                    assert_eq!(
                        selected.formula.inputs[1],
                        crate::storage::CellInput::Cell(expected)
                    );
                }
                Ok(())
            })
        })
        .unwrap();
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
    let store = crate::storage::Store::reader(&engine.published().unwrap()).unwrap();
    for (name, cell) in entries {
        assert_eq!(
            store.cell_name("fixtures", name).unwrap().unwrap().cell,
            cell
        );
        assert!(
            matches!(store.cell_formula(&cell).unwrap().unwrap().operation, Operation::Product { named, .. } if named == (name == "tuple"))
        );
        let completed = store.cell_result_required(&cell).unwrap();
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
                // A three-field tuple lowers to tuple(tuple(amount, flag), note).
                let [Expr::Node(left), note] = arguments.as_slice() else {
                    panic!("expected binary outer tuple");
                };
                let Expression {
                    kind:
                        ExpressionKind::Call {
                            name, arguments, ..
                        },
                    ..
                } = left.as_ref()
                else {
                    panic!("expected nested tuple");
                };
                assert_eq!(name, "tuple");
                let [amount, flag] = arguments.as_slice() else {
                    panic!("expected binary inner tuple")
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
                for (name, path) in [
                    ("amount", &["left", "left"][..]),
                    ("flag", &["left", "right"][..]),
                    ("note", &["right"][..]),
                ] {
                    assert_eq!(dtype.result.named_path(name, &null).unwrap().unwrap(), path);
                }
            }
            _ => panic!("unexpected saved product expression"),
        }
    }
    let note = store.cell_name("fixtures", "note").unwrap().unwrap().cell;
    let graph =
        crate::semantic_plan::presentation::dimension(&store, &unit, vec![("note".into(), note)])
            .unwrap();
    let sql = crate::sql::compile_graph(graph).unwrap().sql;
    assert!(
        sql.contains("ARRAY_CONSTRUCT(ARRAY_CONSTRUCT(0, FALSE), '')"),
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
            {"kind":"dimension","ref":"@typeql:row","name":"Row","arguments":0},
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
                let result = context.store.cell_result_required(&cell)?;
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

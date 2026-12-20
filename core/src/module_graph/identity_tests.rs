use super::*;
use crate::formula::ExpressionKind;
pub(super) fn reference(graph: &Graph, value: &Value) -> Result<CellId> {
    let input = serde_json::from_value(value.clone())
        .map_err(|error| CoreError::Invalid(error.to_string()))?;
    graph.syntax_cell(input)
}
pub(super) fn append_fixture(engine: &crate::Engine, payload: Value) -> Result<()> {
    let batch =
        serde_json::from_value(payload).map_err(|error| CoreError::Invalid(error.to_string()))?;
    engine.name_facts(batch, false)
}

pub(super) fn proven_fixture(mut value: Value) -> Value {
    use crate::semantic_plan::identity::BuiltinKind;
    let mut keys = [
        ("string", BuiltinKind::String),
        ("number", BuiltinKind::Number),
        ("null", BuiltinKind::Null),
        ("record", BuiltinKind::Record),
        ("time", BuiltinKind::Time),
        ("duration", BuiltinKind::Duration),
        ("calendar", BuiltinKind::CalendarDuration),
        ("boolean", BuiltinKind::Bool),
    ]
    .into_iter()
    .map(|(key, kind)| (key, json!({"$typeql_builtin":kind})))
    .collect::<BTreeMap<_, _>>();
    keys.insert(
        "integer",
        json!({"$typeql_refinement":{"$typeql_builtin":"Number"},"predicate":"integer"}),
    );
    fn walk(value: &mut Value, keys: &BTreeMap<&str, Value>) {
        if let Some(object) = value.as_object_mut() {
            if matches!(
                object.get("kind").and_then(Value::as_str),
                Some("field" | "dimension" | "formula")
            ) {
                let location = object.entry("location").or_insert(json!({}));
                let location = location.as_object_mut().unwrap();
                location.entry("path").or_insert(json!("fixture.lua"));
                location.entry("line").or_insert(json!(1));
                let namespace = object.remove("declared_by").unwrap_or(json!("fixture"));
                object.entry("namespace").or_insert(namespace);
            }
        }
        match value {
            Value::Array(values) => {
                for value in values {
                    walk(value, keys)
                }
            }
            Value::Object(values) => {
                for (name, value) in values {
                    if matches!(name.as_str(), "input" | "parent" | "dimension" | "returns") {
                        if let Some(key) = value.as_str().and_then(|key| keys.get(key)) {
                            *value = key.clone();
                            continue;
                        }
                    }
                    walk(value, keys);
                }
            }
            _ => (),
        }
    }
    walk(&mut value, &keys);
    value
}

#[test]
fn a_root_key_is_private_and_a_subset_has_no_local_key() -> Result<()> {
    use crate::{semantic_plan::identity::NominalDeclKey, storage::CellNameKey};
    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    engine.saved_names_begin("fixture")?;
    append_fixture(
        &engine,
        proven_fixture(json!({
            "builtins":[{"input":"number","name":"Number"},{"input":"null","name":"Null"}],
            "records":[
                {"kind":"dimension","ref":"@typeql:root","name":"Root","arguments":1,
                 "options":{"kind":"table","entries":{"s:key":{"dimension":"integer"}}}},
                {"kind":"dimension","ref":"@typeql:subset","name":"Subset",
                 "arguments":1,"parent":"@typeql:root"}
            ]
        })),
    )?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.with(|| {
        let store = &crate::context::current().store;
        let key = |name: &str| {
            store.cell_base_key(&NominalDeclKey {
                namespace: "fixture".into(),
                name: name.into(),
            })
        };
        let private = key("Root")?.expect("constructor stores the canonical key");
        let formula = store.formula(&private)?.unwrap();
        let Operation::SourceField {
            key: metric,
            unique: true,
            ..
        } = formula.operation
        else {
            panic!("canonical keys must be total injections")
        };
        assert_eq!(metric.name, "@key");
        assert!(store.cell_get_name(&metric.name_key())?.is_none());
        assert!(store
            .cell_get_name(&CellNameKey::metric("fixture", "id", metric.domain))?
            .is_none());
        assert!(key("Subset")?.is_none());
        Ok(())
    })
}

#[test]
fn missing_and_invalid_keys_are_reported_on_the_constructor() -> Result<()> {
    for (arguments, options, expected) in [
        (0, Value::Null, "expects {key"),
        (
            1,
            json!({"kind":"table","entries":{}}),
            "requires a key type",
        ),
        (
            1,
            json!({"kind":"table","entries":{"s:key":{"dimension":"null"}}}),
            "without null",
        ),
    ] {
        let mut engine = crate::Engine::memory()?;
        engine.command(crate::Transaction::Begin)?;
        engine.saved_names_begin("fixture")?;
        append_fixture(
            &engine,
            proven_fixture(json!({
                "records":[
                    {"kind":"dimension","ref":"@typeql:root","name":"Root",
                     "arguments":arguments,"options":options,"location":{"path":"fixture.lua","line":7}}
                ]
            })),
        )?;
        engine.saved_names_finish()?;
        let errors = engine.declaration_diagnostics(Some("fixture.lua"))?;
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains(expected) && e.site.location.line == 7),
            "expected {expected}: {errors:?}"
        );
        engine.command(crate::Transaction::Abort)?;
    }
    Ok(())
}

#[test]
fn conditional_members_keep_contracts_and_exact_literal_fallbacks() {
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::{StaticType, Value as OwnedValue},
    };
    let boolean = "boolean";
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    append_fixture(&engine,proven_fixture(json!({"builtins":[{"input":"number","name":"Number"},{"input":"string","name":"String"},{"input":"null","name":"Null"},{"input":"record","name":"Record"},{"input":boolean,"name":"Bool"}],"records":[
        {"kind":"dimension","ref":"@typeql:row","name":"ConditionalRow","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
        {"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:nullable-amount",
            "left":{"dimension":"number"},"right":{"dimension":"null"}},
        {"kind":"field","ref":"@typeql:amount","domain":"@typeql:row","name":"amount","returns":"@typeql:nullable-amount"},
        {"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:nullable-flag",
            "left":{"dimension":boolean},"right":{"dimension":"null"}},
        {"kind":"field","ref":"@typeql:flag","domain":"@typeql:row","name":"flag","returns":"@typeql:nullable-flag"},
        {"kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:nullable-text",
            "left":{"dimension":"string"},"right":{"dimension":"null"}},
        {"kind":"field","ref":"@typeql:text","domain":"@typeql:row","name":"text","returns":"@typeql:nullable-text"},
        {"kind":"field","ref":"@typeql:missing","domain":"@typeql:row","name":"missing","returns":"null"}
    ]}))).unwrap();
    engine.with(||crate::context::with(|c|->Result<()> {
        let mut graph=c.module_graph.borrow_mut();
        graph.sdk(serde_json::from_value(json!({"name":"literal","ref":"@typeql:nil-export","value":{"value":null}}))
            .map_err(|error| CoreError::Invalid(error.to_string()))?)?;
        let exported=reference(&graph, &json!("@typeql:nil-export"))?;
        let formula=c.store.formula(&exported)?.unwrap();assert!(matches!(formula.operation, Operation::LiftLiteral));
        let crate::storage::CellInput::Cell(body)=&formula.inputs[1] else{panic!("literal body")};
        assert!(matches!(c.store.formula(body)?.unwrap().operation, Operation::Literal(_)));
        let crate::storage::CellInput::Cell(body)=&formula.inputs[1] else{panic!("literal body")};
        assert!(matches!(c.store.formula(body)?.unwrap().operation, Operation::Literal(_)));
        assert!(matches!(c.store.require_result(&exported)?.value,OwnedValue::Metric(plan) if matches!(plan.source,crate::semantic_plan::values::Source::Unit)));
        let domain=reference(&graph, &json!("@typeql:row"))?;
        for name in ["amount","flag","text","missing"] {
            let selected=reference(&graph, &json!(format!("@typeql:{name}")))?;
            let value = c.store.require_result(&selected)?;
            assert!(matches!(value.value, OwnedValue::Metric(plan) if matches!(&plan.expression, crate::semantic_plan::Expr::Node(field) if matches!(field.as_ref(), crate::formula::Expression { kind: ExpressionKind::Field { name: column, .. }, .. } if column == name))));
            let cell=complete(CellFormula { operation: crate::storage::cell_operation::Operation::Member(crate::storage::cell_operation::Member::default()), inputs:vec![crate::storage::CellInput::Cell(domain.clone()),crate::storage::CellInput::Cell(selected)] })?;
            graph.values.insert(format!("@typeql:input-{name}"),AddressValue::Cell(cell));
        }
        Ok(())
    })).unwrap();
    engine
        .with(|| {
            crate::context::with(|c| -> Result<()> {
                let mut graph = c.module_graph.borrow_mut();
                let call = |graph: &mut Graph,
                            input: &Value,
                            name: &str,
                            arguments: Value,
                            result: &str|
                 -> Result<()> {
                    graph.call(
                        serde_json::from_value(
                            json!({"ref":result,"callee":input,"method":name,"arguments":arguments}),
                        )
                        .map_err(|error| CoreError::Invalid(error.to_string()))?,
                    )
                };
                for (name, literal) in [
                    ("amount", json!(0)),
                    ("flag", json!(false)),
                    ("text", json!("")),
                    ("missing", json!(0)),
                ] {
                    call(
                        &mut graph,
                        &json!(format!("@typeql:input-{name}")),
                        "coalesce",
                        json!([{"value":literal}]),
                        &format!("@typeql:result-{name}"),
                    )?;
                }
                call(
                    &mut graph,
                    &json!("@typeql:input-amount"),
                    "is_not",
                    json!([]),
                    "@typeql:condition",
                )?;
                call(
                    &mut graph,
                    &json!("@typeql:condition"),
                    "choose",
                    json!([{"reference":"@typeql:input-amount"},{"value":0}]),
                    "@typeql:result-choose",
                )?;
                Ok(())
            })
        })
        .unwrap();
    engine
        .with(|| {
            crate::context::with(|c| -> Result<()> {
                let graph = c.module_graph.borrow();
                for (name, kind) in [
                    ("amount", BuiltinKind::Number),
                    ("flag", BuiltinKind::Bool),
                    ("text", BuiltinKind::String),
                    ("choose", BuiltinKind::Number),
                ] {
                    let cell = reference(&graph, &json!(format!("@typeql:result-{name}")))?;
                    let result = c.store.require_result(&cell)?;
                    let StaticType::Metric(dtype) = result.r#type else {
                        panic!("metric result")
                    };
                    let OwnedValue::Metric(plan) = result.value else {
                        panic!("metric plan")
                    };
                    assert!(!plan.properties.nullable);
                    let expected = crate::semantic_plan::Type::Base(BaseIdentity::Builtin(kind));
                    assert!(
                        dtype.result.subtype(&expected)? && expected.subtype(&dtype.result)?,
                        "{name}"
                    );
                }
                let missing = reference(&graph, &json!("@typeql:result-missing"))?;
                let result = c.store.require_result(&missing)?;
                let StaticType::Metric(dtype) = result.r#type else {
                    panic!("metric result")
                };
                assert_eq!(
                    dtype.result.tag(),
                    "literal",
                    "a genuinely Null input keeps the exact fallback, rather than broadening it"
                );
                Ok(())
            })
        })
        .unwrap();
}

fn declarations(
    engine: &mut crate::Engine,
    line: u32,
    reversed: bool,
) -> Vec<(crate::storage::CellId, Option<crate::semantic_plan::Type>)> {
    let mut records = Vec::new();
    let modules = if reversed { ["b", "a"] } else { ["a", "b"] };
    for module in modules {
        records.push(
            json!({"kind":"dimension","ref":format!("@typeql:{module}"),
            "name":"Status","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}},
            "declared_by":format!("models.{module}"),"location":{"path":format!("models/{module}.lua"),"line":line}}),
        );
        records.push(
            json!({"kind":"field","ref":format!("@typeql:{module}:field"),
            "domain":format!("@typeql:{module}"),"name":"value","returns":"number",
            "declared_by":format!("models.{module}"),"location":{"path":format!("models/{module}.lua"),"line":line+1}}),
        );
    }
    append_fixture(engine, proven_fixture(json!({"records":records}))).unwrap();
    engine.with(|| {
        crate::context::with(|context| {
            let graph = context.module_graph.borrow();
            ["a", "a:field", "b", "b:field"]
                .into_iter()
                .map(|address| {
                    let cell = reference(&graph, &json!(format!("@typeql:{address}"))).unwrap();
                    let dtype = context.store.require_result(&cell).unwrap().r#type;
                    let dtype = match dtype {
                        crate::semantic_plan::values::StaticType::Set(dtype) => Some(dtype),
                        _ => None,
                    };
                    (cell, dtype)
                })
                .collect()
        })
    })
}

#[test]
fn independent_runs_and_positions_preserve_cell_identity() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    let before = declarations(&mut engine, 1, false);
    assert_ne!(before[0].0, before[2].0);
    assert_ne!(before[0].1, before[2].1);
    engine.with(|| {
        crate::context::with(|c| {
            for (namespace, index) in [("models.a", 0), ("models.b", 2)] {
                let binding = c.store.cell_name(namespace, "Status").unwrap().unwrap();
                assert_eq!(binding.cell.to_string(), before[index].0.to_string());
                assert_eq!(
                    binding.metadata.definition().unwrap().line,
                    1,
                    "the original publication retains its diagnostic position"
                );
            }
        })
    });
    // Cell identity and its name binding are independent of declaration order.
    let mut other = crate::Engine::memory().unwrap();
    other.command(crate::Transaction::Begin).unwrap();
    let fresh = declarations(&mut other, 100, true);
    for (old, new) in before.iter().zip(fresh) {
        assert_eq!(old, &new);
    }
    for (namespace, index) in [("models.a", 0), ("models.b", 2)] {
        let name_reference = json!({"$typeql_name":{"kind":"object","value":{"namespace":namespace,"name":"Status"}}});

        engine.with(|| {
            crate::context::with(|c| {
                let actual = c.store.cell_name(namespace, "Status").unwrap().unwrap();
                assert_eq!(actual.cell, before[index].0);
                let graph = c.module_graph.borrow();
                let input = reference(&graph, &name_reference).unwrap();
                assert_ne!(input.to_string(), before[index].0.to_string());
                assert!(matches!(
                    c.store.formula(&input).unwrap().unwrap().operation,
                    Operation::NamedValue { .. }
                ));
            })
        });
    }
}

#[test]
fn nominal_type_hash_uses_namespace_and_not_a_native_key() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.with(|| {
        let dtype = |namespace: &str| {
            crate::semantic_plan::Type::Base(
                crate::semantic_plan::identity::BaseIdentity::Declared(
                    crate::semantic_plan::identity::NominalDeclKey {
                        namespace: namespace.into(),
                        name: "Status".into(),
                    },
                ),
            )
        };
        let cell = |namespace| type_cell_for(&dtype(namespace), &mut complete).unwrap();
        let a = cell("models.a");
        let b = cell("models.b");
        let rebuilt = cell("models.a");
        assert_eq!(a, rebuilt);
        assert_ne!(a, b);
        assert_eq!(
            cell_type_hash(&a).unwrap(),
            cell_type_hash(&rebuilt).unwrap()
        );
        assert_ne!(cell_type_hash(&a).unwrap(), cell_type_hash(&b).unwrap());
    });
}

#[test]
fn inference_shape_reuses_input_types_after_formula_changes() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.with(|| {
        let dtype = crate::semantic_plan::Type::builtin(
            crate::semantic_plan::identity::BuiltinKind::Number,
        );
        let number = type_cell_for(&dtype, &mut complete).unwrap();
        let literal = |value| {
            complete(CellFormula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::from(json!(value)),
                ),
                inputs: vec![crate::storage::CellInput::Cell(number.clone())],
            })
            .unwrap()
        };
        let two = literal(2);
        let three = literal(3);
        let shape = |input| CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "result-domain".into(),
                crate::storage::cell_operation::Datum::from(json!(["amount"])),
            ),
            inputs: (vec![input])
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
        };
        let old = shape(two);
        let new = shape(three);
        assert_ne!(old.id().unwrap(), new.id().unwrap());
        assert_eq!(
            shape_type_hash(&old).unwrap(),
            shape_type_hash(&new).unwrap()
        );
    });
}

#[test]
fn shared_error_cells_preserve_each_references_original_cause() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    // Rejections are emitted during saved module execution, as in production.
    engine.saved_names_begin("errors").unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                let mut graph = c.module_graph.borrow_mut();
                for (reference, cause, line) in [
                    ("@typeql:first", "missing-first", 1),
                    ("@typeql:second", "missing-second", 2),
                ] {
                    graph.reject_module(
                        Some(reference),
                        crate::lua_boundary::DeclarationLocation {
                            path: "errors.lua".into(),
                            line,
                        },
                        None,
                        None,
                        cause,
                    )?;
                }
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
    append_fixture(&engine,json!({"records":[
        {"kind":"member","ref":"@typeql:first-member","receiver":"@typeql:first","name":"value","location":{"path":"errors.lua","line":3}},
        {"kind":"member","ref":"@typeql:second-member","receiver":"@typeql:second","name":"value","location":{"path":"errors.lua","line":4}},
        {"kind":"member","ref":"@typeql:first-dependent","receiver":"@typeql:first-member","name":"next","location":{"path":"errors.lua","line":5}},
        {"kind":"member","ref":"@typeql:second-dependent","receiver":"@typeql:second-member","name":"next","location":{"path":"errors.lua","line":6}}
    ]})).unwrap();
    engine.saved_names_finish().unwrap();
    for (reference, cause) in [
        ("first-dependent", "missing-first"),
        ("second-dependent", "missing-second"),
    ] {
        let failure = engine
            .check_references(&[format!("@typeql:{reference}")])
            .unwrap_err();
        assert!(failure.to_string().contains(cause), "{failure}");
    }
}

#[test]
fn error_results_distinguish_causes_and_ignore_declaration_locations() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    // Source locations are presentation; the executing module owns the errors.
    engine.saved_names_begin("errors").unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                let mut graph = c.module_graph.borrow_mut();
                for (reference, message, line) in [
                    ("@typeql:a", "first cause", 1),
                    ("@typeql:b", "second cause", 2),
                    ("@typeql:moved", "first cause", 40),
                ] {
                    graph.reject_module(Some(reference), crate::lua_boundary::DeclarationLocation { path:"errors.lua".into(), line }, None, None, message)?;
                }
                let a = graph.values["@typeql:a"].cell().unwrap();
                let b = graph.values["@typeql:b"].cell().unwrap();
                assert_ne!(*a, *b);
                let moved = graph.values["@typeql:moved"].cell().unwrap();
                assert_eq!(*a, *moved);
                assert!(matches!(c.store.require_result(&*a)?.value, crate::semantic_plan::values::Value::Error(cause) if cause=="first cause"));
                assert!(matches!(c.store.require_result(&*b)?.value, crate::semantic_plan::values::Value::Error(cause) if cause=="second cause"));
                assert_ne!(a, b);
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
    engine.saved_names_finish().unwrap();
    for (reference, message) in [("@typeql:a", "first cause"), ("@typeql:b", "second cause")] {
        let error = engine.check_references(&[reference.into()]).unwrap_err();
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn changed_binary_formulas_keep_the_descendants_type_hash() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    append_fixture(&engine,proven_fixture(json!({"builtins":[{"input":"number","name":"Number"},{"input":"integer","name":"Integer"},
                {"input":"null","name":"Null"},{"input":"record","name":"Record"},
                {"input":"time","name":"Time"},{"input":"duration","name":"Duration"},{"input":"calendar","name":"CalendarDuration"}],"records":[
        {"kind":"dimension","ref":"@typeql:d","name":"Row","arguments":1,"options":{"kind":"table","entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}},
        {"kind":"field","ref":"@typeql:field","domain":"@typeql:d","name":"amount","returns":"number"},
        {"kind":"binary","ref":"@typeql:old","left":{"reference":"@typeql:field"},"right":{"value":2},"operator":"*"},
        {"kind":"binary","ref":"@typeql:old-child","left":{"reference":"@typeql:old"},"right":{"reference":"@typeql:field"},"operator":"+"}
    ] }))).unwrap();
    append_fixture(&engine,proven_fixture(json!({"records":[
        {"kind":"binary","ref":"@typeql:new","left":{"reference":"@typeql:field"},"right":{"value":3},"operator":"*"},
        {"kind":"binary","ref":"@typeql:new-child","left":{"reference":"@typeql:new"},"right":{"reference":"@typeql:field"},"operator":"+"}
    ] }))).unwrap();
    engine.validate_declarations().unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                let graph = c.module_graph.borrow();
                let old = reference(&graph, &json!("@typeql:old-child"))?;
                let new = reference(&graph, &json!("@typeql:new-child"))?;
                assert_ne!(old, new);
                assert_eq!(cell_type_hash(&old)?, cell_type_hash(&new)?);
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
}

#[test]
fn namespace_ranges_keep_actual_owners_without_a_duplicate_export_catalogue() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    engine.saved_names_begin("entry").unwrap();
    engine.saved_name_scope("one", false, true).unwrap();
    declarations(&mut engine, 1, false);
    engine.saved_name_scope("two", false, true).unwrap();
    append_fixture(&engine,proven_fixture(json!({"records":[
        {"kind":"field","ref":"@typeql:extra","domain":"@typeql:a","namespace":"models.a","name":"extra","returns":"number","location":{"path":"models/extra.lua","line":1}}
    ]}))).unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                let domain = c
                    .store
                    .cell_get_name(&crate::storage::CellNameKey::object("models.a", "Status"))?
                    .expect("domain declaration")
                    .cell;
                let domain = c
                    .store
                    .cell_dimension_domain(&domain)?
                    .expect("domain population")
                    .key()?;
                let value_key = crate::storage::CellNameKey::metric("models.a", "value", domain);
                let extra_key = crate::storage::CellNameKey::metric("models.a", "extra", domain);
                for (key, owner) in [(&value_key, "one"), (&extra_key, "two")] {
                    let candidate = c.store.cell_get_name(key)?.expect("exact candidate");
                    assert_eq!(candidate.metadata.owner(), owner);
                    assert!(
                        c.store
                            .cell_get_name(&crate::storage::CellNameKey::object(
                                key.member().unwrap().0.clone(),
                                key.member().unwrap().1
                            ))?
                            .is_none(),
                        "an object key cannot address a metric"
                    );
                }
                assert!(c
                    .store
                    .cell_get_name(&crate::storage::CellNameKey::NamespaceMembers {
                        namespace: "models.a".into()
                    })?
                    .is_none());
                let writes = c.store.stats().writes;
                for _ in 0..2 {
                    let names = c.store.cell_selector_bindings(
                        &crate::storage::CellNameKey::NamespaceMembers {
                            namespace: "models.a".into(),
                        },
                    )?;
                    assert!(names.iter().any(|binding| binding.key == value_key));
                    assert!(names.iter().any(|binding| binding.key == extra_key));
                }
                assert_eq!(
                    c.store.stats().writes,
                    writes,
                    "range reads create no catalogue or copied roots"
                );
                Ok::<(), CoreError>(())
            })
        })
        .unwrap();
}

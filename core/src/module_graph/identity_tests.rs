use super::*;

fn declarations(engine: &mut crate::Engine, line: u32, reversed: bool) -> Vec<Value> {
    let mut records = vec![
        json!({"kind":"project","ref":"@typeql:p","model":true,"sets":[
        {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
        {"key":"number","tag":"atom","name":"Number"},
        {"key":"null","tag":"atom","name":"Null"},
        {"key":"record","tag":"atom","name":"Record","primitive":"record"}]}),
    ];
    let modules = if reversed { ["b", "a"] } else { ["a", "b"] };
    for module in modules {
        records.push(
            json!({"kind":"dimension","ref":format!("@typeql:{module}"),"project":"@typeql:p",
            "name":"Status","representation":"number","record_type":"record","null":"null",
            "location":{"path":format!("models/{module}.lua"),"line":line}}),
        );
        records.push(
            json!({"kind":"field","ref":format!("@typeql:{module}:field"),"project":"@typeql:p",
            "domain":format!("@typeql:{module}"),"name":"value","returns":"number","null":"null",
            "location":{"path":format!("models/{module}.lua"),"line":line+1}}),
        );
    }
    engine
        .request(json!({"operation":"module_graph","method":"append","records":records}))
        .unwrap();
    ["a", "a:field", "b", "b:field"].into_iter().map(|reference| {
        let id = engine.request(json!({"operation":"module_graph","method":"resolve","value":format!("@typeql:{reference}")})).unwrap();
        let body = engine.request(json!({"operation":"storage","method":"definition_get","id":id})).unwrap();
        json!({"id":id,"cell":body["cell"],"key":body["key"]})
    }).collect()
}
fn imported_field(engine: &mut crate::Engine, facade: &Value) -> CellId {
    engine.with(|| {
        crate::context::with(|c| {
            let definition = c.store.read_definition(facade.as_u64().unwrap()).unwrap();
            let dtype = c
                .store
                .read_definition(definition["syntax"]["dtype"].as_u64().unwrap())
                .unwrap();
            c.module_graph
                .borrow()
                .formula_input(
                    definition["syntax"]["value"].as_u64().unwrap(),
                    dtype["key"].as_str().unwrap(),
                )
                .unwrap()
        })
    })
}

#[test]
fn module_names_and_cells_survive_reordering_and_moving_declarations() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    let before = declarations(&mut engine, 1, false);
    let original_field = imported_field(&mut engine, &before[1]["id"]);
    assert_ne!(before[0]["cell"], before[2]["cell"]);
    assert_ne!(before[0]["key"], before[2]["key"]);
    let after = declarations(&mut engine, 40, true);
    assert_eq!(before, after);
    engine.with(|| {
        crate::context::with(|c| {
            for (namespace, index) in [("models.a", 0), ("models.b", 2)] {
                let binding = c.store.cell_name(namespace, "Status").unwrap().unwrap();
                assert_eq!(binding.cell.0, before[index]["cell"].as_str().unwrap());
                assert_eq!(binding.metadata["definition"]["line"], 40);
            }
        })
    });
    // Fresh stores can assign different presentation handles. Cell identity
    // and its name binding must be independent of that allocation order.
    let mut other = crate::Engine::memory().unwrap();
    other.command("begin").unwrap();
    let fresh = declarations(&mut other, 100, true);
    assert_eq!(original_field, imported_field(&mut other, &fresh[1]["id"]));
    for (old, new) in before.iter().zip(fresh) {
        assert_eq!(old["cell"], new["cell"]);
    }
}

#[test]
fn nominal_type_hash_uses_namespace_and_not_a_native_key() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.with(|| {
        crate::context::with_sets(|sets| {
            for (key, namespace) in [
                ("native-1", "models.a"),
                ("native-2", "models.b"),
                ("native-99", "models.a"),
            ] {
                let mut node = crate::sets::Node::syntax(key.into(), "atom");
                node.name = "Status".into();
                node.namespace = namespace.into();
                sets.insert(node).unwrap();
            }
            Ok(())
        })
        .unwrap();
        let named = BTreeMap::new();
        let a = type_cell("native-1", &named).unwrap();
        let b = type_cell("native-2", &named).unwrap();
        let rebuilt = type_cell("native-99", &named).unwrap();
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
    engine.command("begin").unwrap();
    engine.with(|| {
        let literal = |value| {
            complete(
                CellFormula {
                    operation: "literal".into(),
                    inputs: vec![],
                    literals: json!(value),
                },
                "Number".into(),
                json!({"type":"Number"}),
            )
            .unwrap()
        };
        let two = literal(2);
        let three = literal(3);
        let shape = |input| CellFormula {
            operation: "result-domain".into(),
            inputs: vec![input],
            literals: json!(["amount"]),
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
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"missing-first","ref":"@typeql:first","location":{"path":"errors.lua","line":1}},
        {"kind":"missing-second","ref":"@typeql:second","location":{"path":"errors.lua","line":2}},
        {"kind":"member","ref":"@typeql:first-member","receiver":"@typeql:first","name":"value","location":{"path":"errors.lua","line":3}},
        {"kind":"member","ref":"@typeql:second-member","receiver":"@typeql:second","name":"value","location":{"path":"errors.lua","line":4}},
        {"kind":"member","ref":"@typeql:first-dependent","receiver":"@typeql:first-member","name":"next","location":{"path":"errors.lua","line":5}},
        {"kind":"member","ref":"@typeql:second-dependent","receiver":"@typeql:second-member","name":"next","location":{"path":"errors.lua","line":6}}
    ]})).unwrap();
    for (reference, cause) in [
        ("first-dependent", "missing-first"),
        ("second-dependent", "missing-second"),
    ] {
        let failure = engine.request(json!({"operation":"module_graph","method":"check","references":[format!("@typeql:{reference}")]})).unwrap_err();
        assert!(failure.to_string().contains(cause), "{failure}");
    }
}

#[test]
fn identical_rejected_formulas_retain_distinct_reference_causes_without_runtime_error_lists() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                let mut graph = c.module_graph.borrow_mut();
                for (reference, message, line) in [
                    ("@typeql:a", "first cause", 1),
                    ("@typeql:b", "second cause", 2),
                ] {
                    graph.reject(
                        &json!({"kind":"member","name":"value","ref":reference,
                    "location":{"path":"errors.lua","line":line}}),
                        message.into(),
                    )?;
                }
                let a = graph.values["@typeql:a"].as_u64().unwrap();
                let b = graph.values["@typeql:b"].as_u64().unwrap();
                assert_eq!(graph.cells[&a], graph.cells[&b]);
                assert_ne!(a, b);
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
    for (reference, message) in [("@typeql:a", "first cause"), ("@typeql:b", "second cause")] {
        let error = engine
            .request(json!({"operation":"module_graph","method":"check","references":[reference]}))
            .unwrap_err();
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn live_scopes_retain_disposable_projects_without_publishing_them() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"project","ref":"@typeql:private","model":false,"sets":[
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number"},
            {"key":"null","tag":"atom","name":"Null"},
            {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
        {"kind":"dimension","ref":"@typeql:private-row","project":"@typeql:private","name":"Private",
            "representation":"number","record_type":"record","null":"null","location":{"path":"private.lua","line":1}}
    ]})).unwrap();
    let row = engine
        .request(
            json!({"operation":"module_graph","method":"resolve","value":"@typeql:private-row"}),
        )
        .unwrap();
    let group = engine.request(json!({"operation":"allocate"})).unwrap();
    engine.request(json!({"operation":"storage","method":"definition_put","id":group,"definition":{"kind":"Group","members":{"s:Private":row}}})).unwrap();
    let bindings = json!({"Private":{"value":{"kind":"Object","value":row},"local":true},"module":{"value":{"kind":"Object","value":group},"local":true,"container":true}});
    engine.request(json!({"operation":"storage","method":"lexical_put","path":"private.lua","offset":1,"ordinal":1,"bindings":bindings})).unwrap();
    engine.command("commit").unwrap();
    let request = json!({"operation":"storage","method":"lexical_get","path":"private.lua","offset":1,"ordinal":1});
    engine.reset_query_runtime();
    engine.command("begin").unwrap();
    let restored = engine.request(request.clone()).unwrap();
    assert_eq!(restored["Private"]["value"], bindings["Private"]["value"]);
    assert_eq!(restored["Private"]["local"], true);
    assert!(restored["Private"]["temporary_store"].is_string());
    engine.command("commit").unwrap();
    let mut published = engine.published().unwrap();
    let query = |expression| json!({"operation":"hover","path":"private.lua","offset":1,"expression":expression});
    assert_eq!(published.query(&query("Private")).unwrap()["runtime_required"], true);
    assert_eq!(published.query(&query("module")).unwrap()["object"], json!({"kind":"Group"}));
    assert_eq!(published.query(&query("module.Private")).unwrap()["runtime_required"], true);
    for operation in ["completion", "definition"] { let mut request = query("module"); request["operation"] = json!(operation); assert_eq!(published.query(&request).unwrap()["runtime_required"], true); }
    engine.reset_runtime();
    engine.command("begin").unwrap();
    assert_eq!(engine.request(request.clone()).unwrap(), Value::Null);
    engine
        .request(
            json!({"operation":"module_graph","method":"append","records":[
                {"kind":"project","ref":"@typeql:replacement","model":false}
            ]}),
        )
        .unwrap();
    // The same numeric route now names a different disposable database.
    assert_eq!(engine.request(request).unwrap(), Value::Null);
    published.invalidate_inputs(std::collections::HashMap::from([("private.lua".into(), Some("return 2".into()))])).unwrap();
    assert_eq!(published.query(&query("module")).unwrap()["freshness"]["state"], "preparing");
}

#[test]
fn changed_binary_formulas_reuse_the_descendants_inferred_type() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"project","ref":"@typeql:p","model":true,"sets":[
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"integer","tag":"refinement","parent":"number","predicate":"integer"},
            {"key":"time","tag":"atom","name":"Time","primitive":"datetime"},
            {"key":"duration","tag":"atom","name":"Duration","primitive":"number"},
            {"key":"calendar","tag":"atom","name":"CalendarDuration","primitive":"number"},
            {"key":"null","tag":"atom","name":"Null","primitive":"null"},
            {"key":"record","tag":"atom","name":"Record","primitive":"record"}],
            "builtins":[{"key":"number","name":"Number"},{"key":"integer","name":"Integer"},
                {"key":"null","name":"Null"},{"key":"record","name":"Record"},
                {"key":"time","name":"Time"},{"key":"duration","name":"Duration"},{"key":"calendar","name":"CalendarDuration"}]},
        {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null"},
        {"kind":"field","ref":"@typeql:field","project":"@typeql:p","domain":"@typeql:d","name":"amount","returns":"number","null":"null"},
        {"kind":"member","ref":"@typeql:amount","receiver":"@typeql:d","name":"amount"},
        {"kind":"binary","ref":"@typeql:old","left":{"reference":"@typeql:amount"},"right":{"kind":"number","value":2},"operator":"*"},
        {"kind":"binary","ref":"@typeql:old-child","left":{"reference":"@typeql:old"},"right":{"reference":"@typeql:amount"},"operator":"+"}
    ]})).unwrap();
    let before = engine.with(|| crate::context::with(|c| c.store.stats()));
    assert_eq!(before["type_inferences"], 2, "{before}");
    assert_eq!(before["type_inference_hits"], 0, "{before}");
    engine.request(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"binary","ref":"@typeql:new","left":{"reference":"@typeql:amount"},"right":{"kind":"number","value":3},"operator":"*"},
        {"kind":"binary","ref":"@typeql:new-child","left":{"reference":"@typeql:new"},"right":{"reference":"@typeql:amount"},"operator":"+"}
    ]})).unwrap();
    engine
        .request(json!({"operation":"module_graph","method":"validate"}))
        .unwrap();
    engine
        .with(|| {
            crate::context::with(|c| {
                let graph = c.module_graph.borrow();
                let old = graph.expression(&json!("@typeql:old-child"))?;
                let new = graph.expression(&json!("@typeql:new-child"))?;
                assert_ne!(old.cell, new.cell);
                assert_ne!(old.raw, new.raw);
                assert_eq!(cell_type_hash(&old.cell)?, cell_type_hash(&new.cell)?);
                let stats = c.store.stats();
                assert_eq!(stats["type_inference_hits"], 1, "{stats}");
                assert_eq!(
                    stats["type_inferences"].as_u64().unwrap()
                        - before["type_inferences"].as_u64().unwrap(),
                    1,
                    "only the changed formula needs inference: {stats}"
                );
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
}

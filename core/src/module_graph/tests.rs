use super::*;
#[test]
fn lua_catalog_registration_is_retired() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    let error = engine
        .request(json!({"operation":"catalog","method":"register","plans":[],"declarations":[],
            "nodes":[{"key":"retired-registration","tag":"atom","name":"Retired"}]}))
        .unwrap_err();
    assert!(error.to_string().contains("unknown catalog operation register"), "{error}");
    assert!(engine.with(|| crate::context::with_sets(|sets| Ok(sets.node("retired-registration").is_err()))).unwrap());
    engine.command("abort").unwrap();
}

#[test]
fn rejected_records_without_project_keep_the_cause_and_clear_after_repair() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"not-an-operation","ref":"@typeql:bad","location":{"path":"/model.lua","line":1}},
            {"kind":"member","ref":"@typeql:dependent","receiver":"@typeql:bad","name":"x","location":{"path":"/model.lua","line":2}}
        ]})).unwrap();
    for reference in ["@typeql:bad", "@typeql:dependent"] {
        let error = engine
            .request(json!({"operation":"module_graph","method":"check","references":[reference]}))
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unknown module declaration not-an-operation"),
            "{error}"
        );
    }
    // A successful callback must not inherit a preceding callback's error.
    engine
        .request(json!({"operation":"module_graph","method":"check","references":[]}))
        .unwrap();
    assert!(engine
        .request(json!({"operation":"module_graph","method":"validate"}))
        .is_err());
    engine.command("commit").unwrap();
    engine.command("begin").unwrap();
    engine
        .request(
            json!({"operation":"module_graph","method":"clear_diagnostics","path":"/model.lua"}),
        )
        .unwrap();
    assert_eq!(
        engine
            .request(json!({"operation":"module_graph","method":"diagnostics","path":"/model.lua"}))
            .unwrap(),
        json!([])
    );
    engine
        .request(json!({"operation":"module_graph","method":"validate"}))
        .unwrap();
}
#[test]
fn restored_identity_members_keep_their_declaration_and_formula() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number","primitive":"number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}],
                "builtins":[{"key":"number","name":"Number"},{"key":"null","name":"Null"},{"key":"record","name":"Record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"IdentityRow","representation":"number","record_type":"record","null":"null"},
            {"kind":"field","ref":"@typeql:id","project":"@typeql:p","domain":"@typeql:d","name":"id","returns":"number","null":"null","inverse_alias":true,"unique":true,"lowered":true},
            {"kind":"member","ref":"@typeql:applied","receiver":"@typeql:d","name":"id"},
            {"kind":"member","ref":"@typeql:warm","receiver":"@typeql:applied","name":"id"}
        ]})).unwrap();
    let resolve = |reference: &str| {
        engine
            .request(json!({"operation":"module_graph","method":"resolve","value":reference}))
            .unwrap()
    };
    let applied = integer(&resolve("@typeql:applied")).unwrap();
    let declaration = integer(&resolve("@typeql:id")).unwrap();
    let warm = resolve("@typeql:warm");
    crate::context::enter(engine.0.clone(), || {
        let mut graph = engine.0.module_graph.borrow_mut();
        assert_eq!(
            graph.expression(&json!(applied))?.declaration,
            Some(declaration)
        );
        graph.expressions.clear();
        assert_eq!(
            graph.expression(&json!(applied))?.declaration,
            Some(declaration)
        );
        Ok::<_, CoreError>(())
    })
    .unwrap();
    engine
        .request(
            json!({"operation":"module_graph","method":"append","records":[
                {"kind":"member","ref":"@typeql:cold","receiver":applied,"name":"id"}
            ]}),
        )
        .unwrap();
    let cold = resolve("@typeql:cold");
    assert_eq!(cold, warm);
    crate::context::enter(engine.0.clone(), || {
        assert_eq!(
            engine.0.module_graph.borrow().expression(&cold)?.dtype,
            "number"
        );
        Ok::<_, CoreError>(())
    })
    .unwrap();
}
#[test]
fn cold_type_metadata_copy_uses_the_saved_declaration_cell() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cold-type.lua","line":1}}
        ]})).unwrap();
    let id = engine
        .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:d"}))
        .unwrap();
    let original = engine
        .request(json!({"operation":"storage","method":"definition_get","id":id}))
        .unwrap();
    engine.command("commit").unwrap();
    let mut reader = crate::Engine::overlay(
        engine.snapshot().unwrap(),
        std::path::Path::new("cold-type-copy"),
    )
    .unwrap();
    reader.command("begin").unwrap();
    let id = reader.request(json!({"operation":"allocate"})).unwrap();
    let mut projection = json!({
        "kind":"Dimension","key":original["key"],"name":"Row","named":true,"alias":false,"filtered":false,"owner":null,"definition":original["definition"]
    });
    reader.request(json!({"operation":"storage","method":"definition_put","id":id,"definition":projection})).unwrap();
    let copied = reader
        .request(json!({"operation":"storage","method":"definition_get","id":id}))
        .unwrap();
    assert_eq!(copied["cell"], original["cell"]);
    assert!(copied["cell"].is_string());
    let dependent = reader.request(json!({"operation":"allocate"})).unwrap();
    reader
        .request(
            json!({"operation":"storage","method":"definition_put","id":dependent,
            "definition":{"kind":"Fact","dtype":id,"value":1}}),
        )
        .unwrap();
    reader.command("commit").unwrap();
    reader.command("begin").unwrap();
    projection["metadata"] =
        json!({"name":"Row","base":original["owner"]["representation"],"properties":{}});
    projection["definition"] = Value::Null;
    reader.request(json!({"operation":"storage","method":"definition_put","id":id,"definition":projection})).unwrap();
    assert_eq!(
        reader
            .request(json!({"operation":"storage","method":"definition_get","id":dependent}))
            .unwrap()["dtype"],
        id
    );
}
#[test]
fn anonymous_type_projection_is_identical_at_construction_and_read_barriers() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.with(|| {
            let key=crate::context::with_sets(|sets| {
                sets.insert(crate::sets::Node::syntax("0".into(),"empty"))?;
                sets.insert(crate::sets::Node::syntax("1".into(),"any"))?;
                let mut number=crate::sets::Node::syntax("n".into(),"atom");number.name="Number".into();number.primitive="number".into();sets.insert(number)?;
                let mut null=crate::sets::Node::syntax("z".into(),"atom");null.name="Null".into();null.primitive="null".into();sets.insert(null)?;
                sets.combine("union","n","z")
            }).unwrap();
            let facades=BTreeMap::new();let named=BTreeMap::new();
            let id=type_facade(&key,&facades,&named,None,&json!({(key.clone()):{"named":false,"definition":{"path":"/virtual/first.lua","line":1}}})).unwrap();
            let before=crate::context::with(|c|c.store.read_definition(id)).unwrap();
            let dependent=handle("type-projection-reader",&()).unwrap();
            definition(dependent,json!({"kind":"Fact","dtype":id,"value":1}),false).unwrap();
            crate::context::with(|c|c.flush()).unwrap();
            assert_eq!(type_facade(&key,&facades,&named,None,&Value::Null).unwrap(),id);
            assert_eq!(crate::context::with(|c|c.store.read_definition(id)).unwrap(),before);
            crate::context::with(|c|c.store.read_definition(dependent)).unwrap();
            assert_eq!(crate::context::with(|c|c.store.stats())["marked"],0);
        });
}
#[test]
fn changing_realization_does_not_invalidate_a_logical_member() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cell-model.lua","line":1}},
            {"kind":"field","ref":"@typeql:f","project":"@typeql:p","domain":"@typeql:d","name":"value","returns":"number","null":"null","location":{"path":"/virtual/cell-model.lua","line":2}}
        ]})).unwrap();
    let facade = engine
        .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:d"}))
        .unwrap();
    let member = engine
        .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:f:native"}))
        .unwrap()
        .as_u64()
        .unwrap();
    let dimension = engine
        .request(json!({"operation":"storage","method":"definition_get","id":facade}))
        .unwrap();
    let row=engine.request(json!({"operation":"storage","method":"definition_get","id":dimension["owner"]["value"]})).unwrap();
    let row = engine
        .request(json!({"operation":"catalog","method":"metric_get","id":row["native_id"]}))
        .unwrap();
    engine
        .request(json!({"operation":"storage","method":"flush"}))
        .unwrap();
    engine.with(|| {
        crate::context::with(|c| {
            assert!(c
                .catalog
                .borrow()
                .declarations
                .get(&member)
                .unwrap()
                .is_some());
            c.store.stats();
        })
    });
    // A legacy reader describes the same logical plan. Its first snapshot
    // must not change a source originally created by the cell executor.
    engine.with(|| {
        crate::context::with(|c| {
            c.catalog
                .borrow_mut()
                .sources
                .update(&json!([{
                    "handle":{"_runtime":9000,"_revision":1},
                    "data":{"tag":"plan","id":row["plan"],"dependency_tag":"model"}
                }]))
                .unwrap()
        })
    });
    engine
        .request(json!({"operation":"storage","method":"flush"}))
        .unwrap();
    engine.with(|| {
        crate::context::with(|c| {
            assert!(c
                .catalog
                .borrow()
                .declarations
                .get(&member)
                .unwrap()
                .is_some());
            assert_eq!(c.store.stats()["marked"], 0);
        })
    });
    engine.with(|| {
        crate::catalog::register_plans(decode_plans(json!([
            {"id":10000,"tag":"table","name":"stored","schema":[]}
        ])).unwrap()).unwrap();
    });
    engine
        .request(
            json!({"operation":"catalog","method":"reverse","plan":row["plan"],"reverse":10000}),
        )
        .unwrap();
    engine
        .request(json!({"operation":"storage","method":"flush"}))
        .unwrap();
    engine.with(|| {
        crate::context::with(|c| {
            assert!(c
                .catalog
                .borrow()
                .declarations
                .get(&member)
                .unwrap()
                .is_some());
            assert_eq!(c.store.stats()["marked"], 0);
        })
    });
    engine.command("commit").unwrap();
    let snapshot = engine.snapshot().unwrap();
    let reader = crate::Engine::overlay(snapshot, std::path::Path::new("cell-context")).unwrap();
    reader.with(|| {
        crate::context::with(|c| {
            assert!(c
                .catalog
                .borrow()
                .declarations
                .get(&member)
                .unwrap()
                .is_some())
        })
    });
}

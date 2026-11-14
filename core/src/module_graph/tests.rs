use super::*;
#[test]
fn lua_catalog_registration_is_retired() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    let error = engine
        .request(
            super::identity_tests::proven_fixture(json!({"operation":"catalog","method":"register","plans":[],"declarations":[],
            "nodes":[{"key":"retired-registration","tag":"atom","name":"Retired"}]})),
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown catalog operation register"),
        "{error}"
    );
    assert!(engine
        .with(|| crate::context::with_sets(|sets| Ok(sets.node("retired-registration").is_err())))
        .unwrap());
    engine.command("abort").unwrap();
}

#[test]
fn rejected_records_without_project_keep_the_cause_and_clear_after_repair() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.saved_names_begin("model").unwrap();
    engine.with(|| crate::context::with(|c| c.module_graph.borrow_mut().reject(
        &json!({"kind":"module","ref":"@typeql:bad","location":{"path":"/model.lua","line":1}}),
        CoreError::Invalid("module root cause".into()),
    ))).unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"member","ref":"@typeql:dependent","receiver":"@typeql:bad","name":"x","location":{"path":"/model.lua","line":2}}
        ]})).unwrap();
    for reference in ["@typeql:bad", "@typeql:dependent"] {
        let error = engine
            .request(json!({"operation":"module_graph","method":"check","references":[reference]}))
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("module root cause"),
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
    engine.saved_names_finish().unwrap();
    engine.command("commit").unwrap();
    engine.command("begin").unwrap();
    // Executing the module again replaces its whole `@error/model` namespace.
    engine.saved_names_begin("model").unwrap();
    engine.saved_name_scope("model", false, true).unwrap();
    engine.saved_names_finish().unwrap();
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
#[ignore = "step 5: retire restored native declaration handle equality; owned immutable declaration identity is covered separately"]
fn restored_identity_members_keep_their_declaration_and_formula() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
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
        ]}))).unwrap();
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
    engine.request(super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cold-type.lua","line":1}}
        ]}))).unwrap();
    let id = engine
        .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:d"}))
        .unwrap();
    let original = engine
        .request(json!({"operation":"storage","method":"definition_get","id":id}))
        .unwrap();
    engine.command("commit").unwrap();
    let mut reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
        engine.0.store.clone(),
    )));
    reader.command("begin").unwrap();
    let publication = json!({"operation":"module_graph","method":"type_facade","key":original["key"],"origin":id,
        "names":{original["key"].as_str().unwrap():{"name":"Row","named":true,"alias":false,"definition":original["definition"]}}});
    let id = reader.request(publication.clone()).unwrap();
    let copied = reader
        .request(json!({"operation":"storage","method":"definition_get","id":id}))
        .unwrap();
    assert_eq!(copied["cell"], original["cell"]);
    assert!(copied["cell"].is_string());
    assert!(copied["owner"].is_null());
    assert_eq!(copied["metadata"], original["metadata"]);
    let dependent = reader.request(json!({"operation":"allocate"})).unwrap();
    reader
        .request(
            json!({"operation":"storage","method":"definition_put","id":dependent,
            "definition":{"kind":"Fact","dtype":id,"value":1}}),
        )
        .unwrap();
    reader.command("commit").unwrap();
    reader.command("begin").unwrap();
    assert_eq!(reader.request(publication).unwrap(), id);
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
                use crate::semantic_plan::{Type, identity::{BaseIdentity, BuiltinKind}};
                let number=Type::Base(BaseIdentity::Builtin(BuiltinKind::Number)).restore(sets)?;
                let null=Type::Base(BaseIdentity::Builtin(BuiltinKind::Null)).restore(sets)?;
                sets.combine("union",&number,&null)
            }).unwrap();
            let facades=BTreeMap::new();let named=BTreeMap::new();
            let id=type_facade(&key,&facades,&named,None,&json!({(key.clone()):{"named":false,"definition":{"path":"/virtual/first.lua","line":1}}})).unwrap();
            let before=crate::context::with(|c|c.store.read_definition(id)).unwrap();
            let dependent=handle("type-projection-reader",&()).unwrap();
            definition(dependent,json!({"kind":"Fact","dtype":id,"value":1})).unwrap();
            crate::context::with(|c|c.flush()).unwrap();
            assert_eq!(type_facade(&key,&facades,&named,None,&Value::Null).unwrap(),id);
            assert_eq!(crate::context::with(|c|c.store.read_definition(id)).unwrap(),before);
            crate::context::with(|c|c.store.read_definition(dependent)).unwrap();
        });
}
#[test]
fn changing_realization_does_not_invalidate_a_logical_member() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
            {"kind":"project","ref":"@typeql:p","model":true,"sets":[
                {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                {"key":"number","tag":"atom","name":"Number"},
                {"key":"null","tag":"atom","name":"Null"},
                {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
            {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cell-model.lua","line":1}},
            {"kind":"field","ref":"@typeql:f","project":"@typeql:p","domain":"@typeql:d","name":"value","returns":"number","null":"null","location":{"path":"/virtual/cell-model.lua","line":2}}
        ]}))).unwrap();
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
        })
    });
    engine.with(|| {
        crate::catalog::register_plans(
            decode_plans(json!([
                {"id":10000,"tag":"table","name":"stored","schema":[]}
            ]))
            .unwrap(),
        )
        .unwrap();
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
        })
    });
    engine.command("commit").unwrap();
    let reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
        engine.0.store.clone(),
    )));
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

#[test]
#[ignore = "step 4: remove lexical capture rewrite accounting when replacing captured locals with scope facts"]
fn first_type_publication_matches_reconstruction_without_rewriting_202_captures() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine
        .request(
            super::identity_tests::proven_fixture(json!({"operation":"sets","method":"restore","left":"string","nodes":[
        {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
        {"key":"string","tag":"atom","name":"String","primitive":"string"}]})),
        )
        .unwrap();
    let publication = super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"type_facade","key":"string",
        "names":{"string":{"name":"String","named":true,"alias":false,"definition":{"path":"/sdk/builtins.lua","line":4}}}}));
    let first = engine.request(publication.clone()).unwrap();
    let capture = |offset, id: &Value| {
        json!({"operation":"storage","method":"lexical_put","path":"/fixture/model.lua","offset":offset,"ordinal":1,
        "bindings":{"helper":{"value":{"kind":"Object","value":id},"local":true}}})
    };
    for offset in 0..202 {
        engine.request(capture(offset, &first)).unwrap();
    }
    engine.command("commit").unwrap();
    let mut reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
        engine.0.store.clone(),
    )));
    reader.command("begin").unwrap();
    let reconstructed = reader
        .with(|| {
            type_facade(
                "string",
                &BTreeMap::new(),
                &BTreeMap::new(),
                None,
                &Value::Null,
            )
        })
        .unwrap();
    assert_eq!(json!(reconstructed), first);
    assert_eq!(reader.request(publication).unwrap(), first);
    let before = reader
        .request(json!({"operation":"storage","method":"stats"}))
        .unwrap()["object_writes"]
        .as_u64()
        .unwrap();
    for offset in 0..202 {
        reader
            .request(capture(offset, &json!(reconstructed)))
            .unwrap();
    }
    reader
        .request(json!({"operation":"storage","method":"flush"}))
        .unwrap();
    let after = reader
        .request(json!({"operation":"storage","method":"stats"}))
        .unwrap()["object_writes"]
        .as_u64()
        .unwrap();
    assert_eq!(
        after - before,
        0,
        "stable helper IDs must not rewrite any of the 202 lexical captures"
    );
}

#[test]
#[ignore = "step 5: retire distinct native alias facade handles; recover name origins through owned names"]
fn native_type_aliases_preserve_each_name_origin_and_store() {
    let publish = |engine: &crate::Engine, name: &str, path: &str| {
        engine.request(super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"type_facade","key":"string",
            "names":{"string":{"name":name,"named":true,"alias":true,"definition":{"path":path,"line":7}}}}))).unwrap()
    };
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine
        .request(
            super::identity_tests::proven_fixture(json!({"operation":"sets","method":"restore","left":"string","nodes":[
        {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
        {"key":"string","tag":"atom","name":"String","primitive":"string"}]})),
        )
        .unwrap();
    let left = publish(&engine, "Left", "/a.lua");
    let right = publish(&engine, "Right", "/b.lua");
    assert_ne!(left, right);
    let body = |engine: &crate::Engine, id: &Value| {
        engine
            .request(json!({"operation":"storage","method":"definition_get","id":id}))
            .unwrap()
    };
    assert_eq!(body(&engine, &left)["cell"], body(&engine, &right)["cell"]);
    assert_eq!(body(&engine, &left)["definition"]["path"], "/a.lua");
    assert_eq!(body(&engine, &right)["definition"]["path"], "/b.lua");
    let mut other = crate::Engine::memory().unwrap();
    other.command("begin").unwrap();
    other.request(json!({"operation":"allocate"})).unwrap();
    other
        .request(
            super::identity_tests::proven_fixture(json!({"operation":"sets","method":"restore","left":"string","nodes":[
        {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
        {"key":"string","tag":"atom","name":"String","primitive":"string"}]})),
        )
        .unwrap();
    let local = publish(&other, "Left", "/other.lua");
    assert_eq!(body(&other, &local)["definition"]["path"], "/other.lua");
    assert_eq!(body(&engine, &left)["definition"]["path"], "/a.lua");
}

#[test]
#[ignore = "step 5: retire bare native type facade publication; owned dimension reconstruction does not support view aliases yet"]
fn bare_type_publication_does_not_adopt_an_unrelated_owned_view() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"project","ref":"@typeql:p","model":true,"sets":[
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"null","tag":"atom","name":"Null"},
            {"key":"record","tag":"atom","name":"Record","primitive":"record"}]},
        {"kind":"dimension","ref":"@typeql:view","project":"@typeql:p","name":"OwnedNumber","representation":"number","view":"number","record_type":"record","null":"null","location":{"path":"/owned.lua","line":1}}
    ]}))).unwrap();
    let view = engine
        .request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:view"}))
        .unwrap();
    let bare = engine.request(super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"type_facade","key":"number","names":{"number":{"name":"Number","named":true}}}))).unwrap();
    let body = engine
        .request(json!({"operation":"storage","method":"definition_get","id":bare}))
        .unwrap();
    assert!(body["owner"].is_null());
    assert!(body["metadata"].is_null());
    assert!(body["canonical"].is_null());
    let copied = engine.request(super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"type_facade","key":"number","origin":view,"names":{"number":{"name":"OwnedNumber","named":true}}}))).unwrap();
    let copy = engine
        .request(json!({"operation":"storage","method":"definition_get","id":copied}))
        .unwrap();
    assert!(copy["owner"].is_null());
    assert_eq!(copy["metadata"]["name"], "OwnedNumber");
    assert_eq!(copy["canonical"], view);
    assert_eq!(copy["cell"], body["cell"]);
}

#[test]
#[ignore = "step 5: retire cold storage identity reconstruction from unregistered native type keys"]
fn cold_nominal_identities_share_source_path_spellings_but_not_declarations() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    let relative = "./lua/typeql/dimensions/builtins.lua";
    let absolute = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("lua/typeql/dimensions/builtins.lua")
        .to_string_lossy()
        .into_owned();
    let identity = |engine: &crate::Engine,
                    kind: &str,
                    module: &str,
                    name: &str,
                    project: Option<u64>| {
        engine.request(super::identity_tests::proven_fixture(json!({"operation":"storage","method":"identity","kind":kind,"distinct":false,
            "parts":{"module":module,"name":name,"primitive":"string","parent":"number","project":project}}))).unwrap()
    };
    let originals = ["nominal-dimension", "refinement"]
        .map(|kind| identity(&engine, kind, relative, "Shared", None));
    engine.command("commit").unwrap();
    let mut reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
        engine.0.store.clone(),
    )));
    reader.command("begin").unwrap();
    for (kind, original) in ["nominal-dimension", "refinement"]
        .into_iter()
        .zip(originals)
    {
        assert_eq!(identity(&reader, kind, &absolute, "Shared", None), original);
        assert_eq!(identity(&reader, kind, relative, "Shared", None), original);
        assert_ne!(
            identity(&reader, kind, "./lua/another.lua", "Shared", None),
            original
        );
        assert_ne!(identity(&reader, kind, relative, "Another", None), original);
        assert_ne!(
            identity(&reader, kind, relative, "Shared", Some(99)),
            original
        );
    }
}

#[test]
fn cold_product_construction_publishes_owned_cells_and_survives_view_reset() {
    let mut engine=crate::Engine::memory().unwrap();engine.command("begin").unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"sdk","name":"tuple","ref":"@typeql:tuple","named":true,"values":[
            {"name":"note","value":{"kind":"string","value":""}},
            {"name":"flag","value":{"kind":"boolean","value":false}},
            {"name":"amount","value":{"kind":"number","value":0}}]},
        {"kind":"sdk","name":"pair","ref":"@typeql:pair","values":[
            {"value":{"kind":"number","value":0}},{"value":{"kind":"boolean","value":false}}]}
    ]})).unwrap();
    engine.with(||crate::context::with(|c|->Result<()> {
        let graph=c.module_graph.borrow();
        let entries=[("tuple",crate::model::MetricShape::Scalar),("pair",crate::model::MetricShape::Pair)].into_iter().map(|(name,shape)| {
            let view=graph.resolve(&json!(format!("@typeql:{name}")))?;
            let body=c.store.read_definition(integer(&view)?)?;let cell=CellId(text(&body["cell"])?.into());
            Ok((name,shape,cell))
        }).collect::<Result<Vec<_>>>()?;
        for (name,shape,cell) in entries {
            let formula=c.store.cell_formula(&cell)?.unwrap();assert_eq!(formula.operation,name);
            let result=c.store.cell_result_required(&cell)?;
            let crate::semantic_plan::values::Value::Metric(plan)=result.value else{panic!("metric")};
            assert_eq!(plan.shape,shape);assert!(matches!(plan.source,crate::semantic_plan::values::Source::Unit));
            let first=graph.cell_view(&cell,None)?;
            c.clear_decoded();
            let restored=Graph::default().cell_view(&cell,None)?;
            assert_ne!(first,restored);
            let raw=c.store.read_definition(restored)?["syntax"]["value"].as_u64().unwrap();
            let metric=crate::catalog::metric_data(raw)?;
            assert_eq!(metric.shape,shape);
            let ast=crate::arena::typed(metric.formula.unwrap())?.to_value();
            if name=="pair" {assert_eq!(ast["tag"],"pair");}else{assert_eq!(ast["tag"],"call");assert_eq!(ast["named_fields"].as_array().unwrap().len(),3);}
        }
        Ok(())
    })).unwrap();
}

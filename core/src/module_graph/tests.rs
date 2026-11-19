use super::*;
use super::identity_tests::append_fixture;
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
        .with(|| crate::sets::with_wire(|sets| Ok(sets.node("retired-registration").is_err())))
        .unwrap());
    engine.command("abort").unwrap();
}

#[test]
fn rejected_records_without_project_keep_the_cause_and_clear_after_repair() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.saved_names_begin("model").unwrap();
    engine.with(|| crate::context::with(|c| c.module_graph.borrow_mut().reject_module(
        Some("@typeql:bad"), crate::lua_boundary::DeclarationLocation { path:"/model.lua".into(), line:1 },
        None, None, "module root cause",
    ))).unwrap();
    append_fixture(&engine,json!({"operation":"module_graph","method":"append","records":[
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
fn saved_type_projection_reads_its_cell_without_publication() {
    use crate::storage::{CellInput, CellNameKey};
    let mut owner = crate::Engine::memory().unwrap();
    owner.command("begin").unwrap();
    append_fixture(&owner, super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"project","ref":"@typeql:p","model":true},
        {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cold-type.lua","line":1}}
    ]}))).unwrap();
    owner.command("commit").unwrap();

    let store = crate::storage::Store::reader(&owner.published().unwrap()).unwrap();
    let reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(store.clone())));
    let before = store.stats();
    let key = CellNameKey { domain: None, namespace: "fixture".into(), name: "Row".into() };
    let cell = store.cell_name(&key.namespace, &key.name).unwrap().unwrap().cell;
    let facade = reader.reference_view(CellInput::Name(key)).unwrap();
    reader.with(|| {
        let view = store.read_definition(facade).unwrap();
        assert_eq!(view["cell"], cell.0);
        assert_eq!(view["name"], "Row");
        assert_eq!(view["definition"]["path"], "/virtual/cold-type.lua");
    });
    assert_eq!(before, store.stats());
}

#[test]
fn changing_realization_does_not_invalidate_a_logical_member() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    append_fixture(&engine,super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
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
    let both=engine.with(||crate::context::with(|c| {
        let graph=c.module_graph.borrow();
        let domain=graph.reference_cell(&json!("@typeql:d"))?;
        let crate::semantic_plan::values::StaticType::Set(dtype)=c.store.cell_result_required(&domain)?.r#type else {panic!("domain")};
        crate::sets::with_wire(|sets| {
            let row=dtype.wire_key()?;
            let null=crate::semantic_plan::identity::BaseIdentity::Builtin(crate::semantic_plan::identity::BuiltinKind::Null).key()?;
            sets.combine("union",&row,&null)
        })
    })).unwrap();
    append_fixture(&engine,super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"field","ref":"@typeql:compound","domain":both,"name":"compound","project":"@typeql:p","returns":"number","null":"null"}
    ]}))).unwrap();
    let compound_key = engine.with(|| crate::context::with(|c| -> Result<crate::storage::CellNameKey> {
        let domain = c.module_graph.borrow().type_cell(&both)?;
        let population = c.store.cell_dimension_domain(&domain)?.expect("compound domain");
        Ok(crate::storage::CellNameKey {
            namespace: "fixture".into(), name: "compound".into(), domain: Some(population.key()?),
        })
    })).unwrap();
    let snapshot=|engine:&crate::Engine|engine.with(||crate::context::with(|c|->Result<Value> {
        let binding=c.store.cell_name(&compound_key.namespace,&compound_key.storage_name())?.unwrap();
        Ok(json!({"cell":binding.cell,"result":c.store.cell_result_required(&binding.cell)?}))
    })).unwrap();
    let original=snapshot(&engine);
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
    assert_eq!(snapshot(&engine),original);
    engine.with(|| crate::context::with(|c| -> Result<()> {
        use crate::storage::bindings::{Contract, Storage};
        use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, TableBinding};
        c.module_graph.borrow_mut().binding_source(
            &ExpressionSite { reference: "@typeql:stored".into(), location: None, raw_result: false },
            DimensionInput::Address("@typeql:d".into()),
            TableBinding { database: "main".into(), table: "stored".into() },
            &DisplayScope::default(),
        )?;
        let mut bindings = c.store.physical_bindings()?;
        assert_eq!(bindings.len(), 1);
        let (key, mut binding) = bindings.pop().unwrap();
        let Contract::Representation(source) = &mut binding.contract else {
            panic!("expected a representation contract");
        };
        let before = c.store.stats()["cells_created"].clone();
        source.storage = Storage::Table { database: "main".into(), table: "updated".into() };
        c.store.physical_put(&key, &binding)?;
        assert_eq!(c.store.stats()["cells_created"], before);
        Ok(())
    })).unwrap();
    engine
        .request(json!({"operation":"storage","method":"flush"}))
        .unwrap();
    assert_eq!(snapshot(&engine),original);
    engine.command("commit").unwrap();
    let reader = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
        engine.0.store.clone(),
    )));
    assert_eq!(snapshot(&reader),original);
}

#[test]
fn hidden_specific_declaration_cannot_shadow_visible_general_declaration() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    append_fixture(&engine, super::identity_tests::proven_fixture(json!({"records":[
        {"kind":"project","ref":"@typeql:p","model":true},
        {"kind":"dimension","ref":"@typeql:a","project":"@typeql:p","name":"A","representation":"number","record_type":"record","null":"null"},
        {"kind":"dimension","ref":"@typeql:b","project":"@typeql:p","name":"B","representation":"number","record_type":"record","null":"null"},
        {"kind":"field","ref":"@typeql:general","project":"@typeql:p","namespace":"general","name":"value",
            "domain":{"$typeql_set":"union","left":"@typeql:a","right":"@typeql:b"},"returns":"number"},
        {"kind":"field","ref":"@typeql:specific","project":"@typeql:p","namespace":"specific","name":"value",
            "domain":"@typeql:a","returns":"number"},
        {"kind":"file_scope","path":"hidden.lua","scope":{"imports":[
            {"namespace":"general"},{"namespace":"specific","views":[{"hide":["value"]}]}
        ]}},
        {"kind":"file_scope","path":"visible.lua","scope":{"imports":[
            {"namespace":"general"},{"namespace":"specific"}
        ]}}
    ]}))).unwrap();
    engine.with(|| crate::context::with(|c| -> Result<()> {
        let graph = c.module_graph.borrow();
        let receiver = graph.expression(&json!("@typeql:a"))?;
        let general = graph.reference_cell(&json!("@typeql:general"))?;
        let specific = graph.reference_cell(&json!("@typeql:specific"))?;
        for (path, namespace, expected, candidate_count) in [
            ("hidden.lua", "general", general, 1),
            ("visible.lua", "specific", specific, 2),
        ] {
            let selected = graph.lookup_decision(
                &json!({"name":"value","scope":{"path":path}}), &receiver, None,
            )?;
            assert_eq!(selected.candidates.len(), candidate_count);
            let [(name, cell)] = selected.names.as_slice() else { panic!("expected one winner for {path}") };
            assert_eq!(name.namespace, namespace);
            assert_eq!(name.name, "value");
            assert_eq!(*cell, expected);
            assert_eq!(selected.formula.inputs[1], crate::storage::CellInput::Cell(expected));
        }
        Ok(())
    })).unwrap();
}

#[test]
fn cold_nominal_and_refined_types_keep_canonical_declaration_names() {
    use crate::lua_boundary::{TypeNodeDeclaration, TypeNodeRequest};
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    let relative = "./lua/typeql/dimensions/builtins.lua";
    let absolute = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
        .join("lua/typeql/dimensions/builtins.lua");
    let number = engine.type_node(TypeNodeRequest {declaration: TypeNodeDeclaration::NominalDimension {
        name:"Number".into(), module:None, primitive:None,
        builtin:Some(crate::semantic_plan::identity::BuiltinKind::Number),
    }}).unwrap();
    let declaration = |refine, path: &str, name: &str| TypeNodeRequest {
        declaration: if refine {
            TypeNodeDeclaration::Refinement {
                name:name.into(),module:Some(path.into()),parent:number.clone(),
                predicate:None,temporal:None,unit:None,step:None,
            }
        } else {
            TypeNodeDeclaration::NominalDimension {
                name:name.into(),module:Some(path.into()),primitive:Some("string".into()),builtin:None,
            }
        },
    };
    for refine in [false,true] {
        let a = engine.type_node(declaration(refine,relative,"Shared")).unwrap();
        assert_eq!(a,engine.type_node(declaration(refine,&absolute.to_string_lossy(),"Shared")).unwrap());
        assert_ne!(a,engine.type_node(declaration(refine,"./lua/another.lua","Shared")).unwrap());
        assert_ne!(a,engine.type_node(declaration(refine,relative,"Another")).unwrap());
    }
    engine.command("commit").unwrap();
}

#[test]
fn cold_product_construction_publishes_owned_cells_and_survives_view_reset() {
    let mut engine=crate::Engine::memory().unwrap();engine.command("begin").unwrap();
    append_fixture(&engine,json!({"operation":"module_graph","method":"append","records":[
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

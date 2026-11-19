use super::*;
use super::identity_tests::{append_fixture, reference};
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
            .contains("unknown TypeQL core operation catalog"),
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
    let mut owner = crate::Engine::memory().unwrap();
    owner.command("begin").unwrap();
    append_fixture(&owner, super::identity_tests::proven_fixture(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"project","ref":"@typeql:p","model":true},
        {"kind":"dimension","ref":"@typeql:d","project":"@typeql:p","name":"Row","representation":"number","record_type":"record","null":"null","location":{"path":"/virtual/cold-type.lua","line":1}}
    ]}))).unwrap();
    owner.command("commit").unwrap();

    let published = owner.published().unwrap();
    let store = crate::storage::Store::reader(&published).unwrap();
    let before = store.stats();
    let view = published.query(&json!({"kind":"inspect_model","selector":{"namespace":"fixture","name":"Row"}})).unwrap();
    let cell = store.cell_name("fixture", "Row").unwrap().unwrap().cell;
    assert_eq!(view["dimension"]["cell"], cell.0);
    assert_eq!(view["dimension"]["type"]["name"], "Row");
    assert_eq!(view["dimension"]["type"]["definition"]["path"], "/virtual/cold-type.lua");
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
    let both=engine.with(||crate::context::with(|c| {
        let graph=c.module_graph.borrow();
        let domain=reference(&graph,&json!("@typeql:d"))?;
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
    engine.with(|| crate::context::with(|c| -> Result<()> {
        use crate::storage::bindings::{Contract, Storage};
        use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, TableBinding};
        c.module_graph.borrow_mut().binding_source(
            &ExpressionSite { reference: "@typeql:stored".into(), location: None },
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
        let receiver = reference(&graph,&json!("@typeql:a"))?;
        let general = reference(&graph,&json!("@typeql:general"))?;
        let specific = reference(&graph,&json!("@typeql:specific"))?;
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
fn cold_product_construction_retains_owned_cells_across_commit() {
    use crate::formula::Expression;
    use crate::model::MetricShape;
    use crate::semantic_plan::{
        values::{ExpressionPlan, Source, StaticType, Value as SavedValue},
        Expr,
    };

    fn literal(expression: &ExpressionPlan) -> &Value {
        let Expr::Node(node) = expression else { panic!("missing literal node") };
        let Expression::Literal { value, .. } = node.as_ref() else {
            panic!("expected literal, got {node:?}");
        };
        value
    }

    let mut engine=crate::Engine::memory().unwrap();engine.command("begin").unwrap();
    append_fixture(&engine,json!({"operation":"module_graph","method":"append","records":[
        {"kind":"sdk","name":"tuple","ref":"@typeql:tuple","named":true,"values":[
            {"name":"note","value":{"kind":"string","value":""}},
            {"name":"flag","value":{"kind":"boolean","value":false}},
            {"name":"amount","value":{"kind":"number","value":0}}]},
        {"kind":"sdk","name":"pair","ref":"@typeql:pair","values":[
            {"value":{"kind":"number","value":0}},{"value":{"kind":"boolean","value":false}}]}
    ]})).unwrap();
    let entries=engine.with(||crate::context::with(|c| -> Result<_> {
        let graph=c.module_graph.borrow();
        ["tuple", "pair"].into_iter().map(|name| {
            let cell=reference(&graph,&json!(format!("@typeql:{name}")))?;
            c.store.cell_bind("fixtures",name,&CellName { source: None, cell: cell.clone(), metadata: json!({}) })?;
            Ok((name,cell))
        }).collect::<Result<Vec<_>>>()
    })).unwrap();
    engine.command("commit").unwrap();
    let store=crate::storage::Store::reader(&engine.published().unwrap()).unwrap();
    for (name,cell) in entries {
        assert_eq!(store.cell_name("fixtures",name).unwrap().unwrap().cell,cell);
        assert_eq!(store.cell_formula(&cell).unwrap().unwrap().operation,name);
        let completed = store.cell_result_required(&cell).unwrap();
        let (SavedValue::Metric(plan), StaticType::Metric(dtype)) = (completed.value, completed.r#type) else {
            panic!("expected saved metric");
        };
        assert!(matches!(plan.source, Source::Unit));
        let Expr::Node(expression) = plan.formula else { panic!("missing formula node") };
        match (name, expression.as_ref()) {
            ("pair", Expression::Pair { values, .. }) => {
                assert_eq!(plan.shape, MetricShape::Pair);
                assert_eq!(values.iter().map(literal).collect::<Vec<_>>(), [&json!(0), &json!(false)]);
            }
            ("tuple", Expression::Call { meta, name, arguments }) => {
                assert_eq!(plan.shape, MetricShape::Scalar);
                assert_eq!(name, "tuple");
                // A three-field tuple lowers to tuple(tuple(amount, flag), note).
                let [Expr::Node(left), note] = arguments.as_slice() else {
                    panic!("expected binary outer tuple");
                };
                let Expression::Call { name, arguments, .. } = left.as_ref() else {
                    panic!("expected nested tuple");
                };
                assert_eq!(name, "tuple");
                let [amount, flag] = arguments.as_slice() else { panic!("expected binary inner tuple") };
                assert_eq!([literal(amount), literal(flag), literal(note)], [&json!(0), &json!(false), &json!("")]);

                let fields = meta.named_fields.as_ref().expect("missing saved field labels");
                let named_values = fields.iter().map(|field| (field.name.as_str(), literal(&field.value))).collect::<Vec<_>>();
                assert_eq!(named_values, [("amount", &json!(0)), ("flag", &json!(false)), ("note", &json!(""))]);
                let null = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
                for (name, path) in [
                    ("amount", &["left", "left"][..]),
                    ("flag", &["left", "right"][..]),
                    ("note", &["right"][..]),
                ] {
                    assert_eq!(dtype.result.named_path(name, &null).unwrap().unwrap(), path);
                }

                let graph = crate::semantic_plan::presentation::graph(
                    &cell, "tuple", "snowflake",
                    |id| Ok((store.cell_formula(id)?.ok_or("missing saved SQL formula")?, store.cell_result_required(id)?)),
                    |_, _| Err("a Unit tuple does not require a physical binding".into()),
                ).unwrap();
                let query = crate::sql::compile_graph(graph).unwrap();
                let sql = query["sql"].as_str().unwrap();
                assert!(sql.contains("ARRAY_CONSTRUCT(ARRAY_CONSTRUCT(0, FALSE), '')"), "{sql}");
            }
            _ => panic!("unexpected saved product expression"),
        }
    }
}

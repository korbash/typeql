use super::*;
pub(super) fn proven_fixture(mut value:Value) -> Value {
    use crate::semantic_plan::identity::{BaseIdentity,BuiltinKind};
    let keys=[("string",BuiltinKind::String),("number",BuiltinKind::Number),("null",BuiltinKind::Null),("record",BuiltinKind::Record),("time",BuiltinKind::Time),("duration",BuiltinKind::Duration),("calendar",BuiltinKind::CalendarDuration)].into_iter().map(|(key,kind)|(key,BaseIdentity::Builtin(kind).key().unwrap())).collect::<BTreeMap<_,_>>();
    fn walk(value:&mut Value,keys:&BTreeMap<&str,String>) {
        if let Some(object)=value.as_object_mut() {
            if matches!(object.get("kind").and_then(Value::as_str),Some("field"|"dimension"|"formula")) {object.entry("declared_by").or_insert(json!("fixture"));
                let location=object.entry("location").or_insert(json!({}));
                let location=location.as_object_mut().unwrap();
                location.entry("path").or_insert(json!("fixture.lua"));location.entry("line").or_insert(json!(1));
                let namespace=object.get("declared_by").cloned().unwrap_or(json!("fixture"));
                object.entry("namespace").or_insert(namespace);
                if object.get("kind").and_then(Value::as_str)==Some("formula") {object.insert("declaration".into(),json!(true));}}
        }
        match value {
            Value::Array(values)=>for value in values {walk(value,keys)},
            Value::Object(values)=>for (name,value) in values {
                if matches!(name.as_str(),"key"|"parent"|"left"|"right"|"returns"|"representation"|"record_type"|"null") {
                    if let Some(key)=value.as_str().and_then(|key|keys.get(key)) {*value=json!(key);continue;}
                }
                walk(value,keys);
            },
            _=>(),
        }
    }
    walk(&mut value,&keys);value
}

#[test]
fn conditional_construction_dtos_keep_owned_member_contracts_and_literal_fallbacks() {
    use crate::semantic_plan::{identity::{BaseIdentity,BuiltinKind},values::{StaticType,Value as OwnedValue}};
    let boolean=BaseIdentity::Builtin(BuiltinKind::Bool).key().unwrap();
    let mut engine=crate::Engine::memory().unwrap();engine.command("begin").unwrap();
    engine.request(proven_fixture(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"project","ref":"@typeql:p","model":true,"sets":[
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"string","tag":"atom","name":"String","primitive":"string"},
            {"key":"null","tag":"atom","name":"Null","primitive":"null"},
            {"key":"record","tag":"atom","name":"Record","primitive":"record"},
            {"key":boolean,"tag":"atom","name":"Bool","primitive":"boolean"}],
            "builtins":[{"key":"number","name":"Number"},{"key":"string","name":"String"},{"key":"null","name":"Null"},{"key":"record","name":"Record"},{"key":boolean,"name":"Bool"}]},
        {"kind":"dimension","ref":"@typeql:row","project":"@typeql:p","name":"ConditionalRow","representation":"number","record_type":"record","null":"null"},
        {"kind":"field","ref":"@typeql:amount","project":"@typeql:p","domain":"@typeql:row","name":"amount","returns":"number","nullable":true,"null":"null","lowered":true},
        {"kind":"field","ref":"@typeql:flag","project":"@typeql:p","domain":"@typeql:row","name":"flag","returns":boolean,"nullable":true,"null":"null","lowered":true},
        {"kind":"field","ref":"@typeql:text","project":"@typeql:p","domain":"@typeql:row","name":"text","returns":"string","nullable":true,"null":"null","lowered":true},
        {"kind":"field","ref":"@typeql:missing","project":"@typeql:p","domain":"@typeql:row","name":"missing","returns":"null","null":"null","lowered":true}
    ]}))).unwrap();
    engine.with(||crate::context::with(|c|->Result<()> {
        let mut graph=c.module_graph.borrow_mut();graph.flush()?;
        graph.formula(&json!({"kind":"sdk","name":"literal","ref":"@typeql:nil-export","project":"@typeql:p","value":{"kind":"nil","value":null}}))?;
        let exported=graph.reference_cell(&json!("@typeql:nil-export"))?;
        let formula=c.store.cell_formula(&exported)?.unwrap();assert_eq!(formula.operation,"formula");
        let crate::storage::CellInput::Cell(body)=&formula.inputs[1] else{panic!("literal body")};
        assert_eq!(c.store.cell_formula(body)?.unwrap().operation,"literal");
        let crate::storage::CellInput::Cell(body)=&formula.inputs[1] else{panic!("literal body")};
        assert_eq!(c.store.cell_formula(body)?.unwrap().operation,"literal");
        assert!(matches!(c.store.cell_result_required(&exported)?.value,OwnedValue::Metric(plan) if matches!(plan.source,crate::semantic_plan::values::Source::Unit)));
        let domain=graph.reference_cell(&json!("@typeql:row"))?;
        for name in ["amount","flag","text","missing"] {
            let reference=json!(format!("@typeql:{name}"));let selected=graph.reference_cell(&reference)?;
            let declaration=graph.expression(&reference)?;
            let native=crate::catalog::metric_data(declaration.raw)?;
            let field=crate::arena::typed(native.expression.unwrap())?.to_value();
            assert_eq!(field["name"],name,"ordinary fields retain the immutable logical column without a row catalogue");
            let cell=complete(CellFormula {operation:"member".into(),inputs:vec![crate::storage::CellInput::Cell(domain.clone()),crate::storage::CellInput::Cell(selected)],literals:Value::Null})?;
            let facade=graph.cell_view(&cell,None)?;
            graph.cells.insert(facade,cell);graph.values.insert(format!("@typeql:input-{name}"),json!(facade));
        }
        Ok(())
    })).unwrap();
    engine.with(||crate::context::with(|c|->Result<()> {
        let mut graph=c.module_graph.borrow_mut();
        let call=|graph:&mut Graph,input:&Value,name:&str,arguments:Value,result:&str|->Result<()> {
            let receiver=graph.expression(input)?;
            let facade=handle("conditional-regression-method",&(&receiver.cell,name))?;
            let mut dto=formulas::read(receiver.facade)?;
            dto["syntax"]["method_name"]=json!(name);dto["syntax"]["method_receiver"]=json!(receiver.facade);
            definition(facade,dto)?;
            graph.cells.insert(facade,receiver.cell);
            graph.formula(&json!({"kind":"call","ref":result,"callee":facade,"arguments":arguments}))
        };
        for (name,kind,literal) in [("amount","number",json!(0)),("flag","boolean",json!(false)),("text","string",json!("")),("missing","number",json!(0))] {
            call(&mut graph,&json!(format!("@typeql:input-{name}")),"coalesce",json!([{"kind":kind,"value":literal}]),&format!("@typeql:result-{name}"))?;
        }
        call(&mut graph,&json!("@typeql:input-amount"),"is_not",json!([]),"@typeql:condition")?;
        call(&mut graph,&json!("@typeql:condition"),"choose",json!([{"reference":"@typeql:input-amount"},{"kind":"number","value":0}]),"@typeql:result-choose")?;
        Ok(())
    })).unwrap();
    engine.with(||crate::context::with(|c|->Result<()> {
        let graph=c.module_graph.borrow();
        for (name,kind) in [("amount",BuiltinKind::Number),("flag",BuiltinKind::Bool),("text",BuiltinKind::String),("choose",BuiltinKind::Number)] {
            let expression=graph.expression(&json!(format!("@typeql:result-{name}")))?;
            let result=c.store.cell_result_required(&expression.cell)?;
            let StaticType::Metric(dtype)=result.r#type else {panic!("metric result")};
            let OwnedValue::Metric(plan)=result.value else {panic!("metric plan")};
            assert!(!plan.properties.nullable);
            let expected=BaseIdentity::Builtin(kind).key()?;
            let saved=dtype.result.restore(&mut c.sets.borrow_mut())?;
            let raw=crate::catalog::metric_data(expression.raw)?;
            for actual in [&saved,&expression.dtype,&raw.returns] {
                let equal={let mut sets=c.sets.borrow_mut();sets.subtype(actual,&expected)?&&sets.subtype(&expected,actual)?};
                assert!(equal,
                    "{name}: DTO and saved declared result must agree; got {actual}, expected {expected}");
            }
        }
        let expression=graph.expression(&json!("@typeql:result-missing"))?;
        let result=c.store.cell_result_required(&expression.cell)?;
        let StaticType::Metric(dtype)=result.r#type else {panic!("metric result")};
        let key=dtype.result.restore(&mut c.sets.borrow_mut())?;
        assert_eq!(c.sets.borrow().node(&key)?.tag,"literal","a genuinely Null input keeps the exact fallback, rather than broadening it");
        Ok(())
    })).unwrap();
}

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
            "declared_by":format!("models.{module}"),"location":{"path":format!("models/{module}.lua"),"line":line}}),
        );
        records.push(
            json!({"kind":"field","ref":format!("@typeql:{module}:field"),"project":"@typeql:p",
            "domain":format!("@typeql:{module}"),"name":"value","returns":"number","null":"null",
            "declared_by":format!("models.{module}"),"location":{"path":format!("models/{module}.lua"),"line":line+1}}),
        );
    }
    engine
        .request(proven_fixture(json!({"operation":"module_graph","method":"append","records":records})))
        .unwrap();
    ["a", "a:field", "b", "b:field"].into_iter().map(|reference| {
        let id = engine.request(json!({"operation":"module_graph","method":"resolve","value":format!("@typeql:{reference}")})).unwrap();
        let body = engine.request(json!({"operation":"storage","method":"definition_get","id":id})).unwrap();
        json!({"id":id,"cell":body["cell"],"key":body["key"]})
    }).collect()
}
fn projected_cell(engine: &mut crate::Engine, facade: &Value) -> CellId {
    engine.with(||crate::context::with(|c|c.module_graph.borrow().reference_cell(facade))).unwrap()
}

#[test]
fn independent_runs_and_positions_preserve_cell_identity() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    let before = declarations(&mut engine, 1, false);
    let original_field = projected_cell(&mut engine, &before[1]["id"]);
    assert_ne!(before[0]["cell"], before[2]["cell"]);
    assert_ne!(before[0]["key"], before[2]["key"]);
    engine.with(|| {
        crate::context::with(|c| {
            for (namespace, index) in [("models.a", 0), ("models.b", 2)] {
                let binding = c.store.cell_name(namespace, "Status").unwrap().unwrap();
                assert_eq!(binding.cell.0, before[index]["cell"].as_str().unwrap());
                assert_eq!(binding.metadata["definition"]["line"], 1,"the original publication retains its diagnostic position");
            }
        })
    });
    // Fresh stores can assign different presentation handles. Cell identity
    // and its name binding must be independent of that allocation order.
    let mut other = crate::Engine::memory().unwrap();
    other.command("begin").unwrap();
    let fresh = declarations(&mut other, 100, true);
    assert_eq!(original_field, projected_cell(&mut other, &fresh[1]["id"]));
    for (old, new) in before.iter().zip(fresh) {
        assert_eq!(old["cell"], new["cell"]);
    }
    for (namespace,index) in [("models.a",0),("models.b",2)] {
        let reference=json!({"$typeql_name":{"namespace":namespace,"name":"Status"}});
        assert_eq!(engine.request(json!({"operation":"module_graph","method":"cell_identity","value":reference})).unwrap(),before[index]["cell"]);
        engine.with(||crate::context::with(|c| {
            let graph=c.module_graph.borrow();let input=graph.reference_cell(&reference).unwrap();
            assert_ne!(input.0,before[index]["cell"].as_str().unwrap());
            assert_eq!(c.store.cell_formula(&input).unwrap().unwrap().operation,"lookup-read");
        }));
    }
}

#[test]
fn nominal_type_hash_uses_namespace_and_not_a_native_key() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.with(|| {
        crate::context::with_sets(|sets| {
            use crate::semantic_plan::{identity::{BaseIdentity,NominalDeclKey},Type};
            for namespace in ["models.a","models.b"] {
                Type::Base(BaseIdentity::Declared(NominalDeclKey{namespace:namespace.into(),name:"Status".into()})).restore(sets).unwrap();
            }
            Ok(())
        }).unwrap();
        let key = |namespace:&str| crate::semantic_plan::identity::BaseIdentity::Declared(crate::semantic_plan::identity::NominalDeclKey{namespace:namespace.into(),name:"Status".into()}).key().unwrap();
        let named = BTreeMap::new();
        let a = type_cell(&key("models.a"), &named).unwrap();
        let b = type_cell(&key("models.b"), &named).unwrap();
        let rebuilt = type_cell(&key("models.a"), &named).unwrap();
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
        let key=crate::context::with_sets(|sets|crate::semantic_plan::Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(crate::semantic_plan::identity::BuiltinKind::Number)).restore(sets)).unwrap();
        let number=type_cell(&key,&BTreeMap::new()).unwrap();
        let literal = |value| {
            complete(
                CellFormula {
                    operation: "literal".into(),
                    inputs: vec![crate::storage::CellInput::Cell(number.clone())],
                    literals: json!(value),
                })
            .unwrap()
        };
        let two = literal(2);
        let three = literal(3);
        let shape = |input| CellFormula {
            operation: "result-domain".into(),
            inputs: (vec![input])
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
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
    // Rejections are emitted during saved module execution, as in production.
    engine.saved_names_begin("errors").unwrap();
    engine.with(|| crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        for (reference, cause, line) in [("@typeql:first", "missing-first", 1), ("@typeql:second", "missing-second", 2)] {
            graph.reject(&json!({"kind":"module","ref":reference,"location":{"path":"errors.lua","line":line}}), CoreError::Invalid(cause.into()))?;
        }
        Ok::<_, CoreError>(())
    })).unwrap();
    engine.request(json!({"operation":"module_graph","method":"append","records":[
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
        let failure = engine.request(json!({"operation":"module_graph","method":"check","references":[format!("@typeql:{reference}")]})).unwrap_err();
        assert!(failure.to_string().contains(cause), "{failure}");
    }
}

#[test]
fn error_results_distinguish_causes_and_ignore_declaration_locations() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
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
                    graph.reject(
                        &json!({"kind":"module","name":"value","ref":reference,
                    "location":{"path":"errors.lua","line":line}}),
                        message.into(),
                    )?;
                }
                let a = graph.values["@typeql:a"].as_u64().unwrap();
                let b = graph.values["@typeql:b"].as_u64().unwrap();
                assert_ne!(graph.cells[&a], graph.cells[&b]);
                let moved = graph.values["@typeql:moved"].as_u64().unwrap();
                assert_eq!(graph.cells[&a], graph.cells[&moved]);
                assert!(matches!(c.store.cell_result_required(&graph.cells[&a])?.value, crate::semantic_plan::values::Value::Error(cause) if cause=="first cause"));
                assert!(matches!(c.store.cell_result_required(&graph.cells[&b])?.value, crate::semantic_plan::values::Value::Error(cause) if cause=="second cause"));
                assert_ne!(a, b);
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
    engine.saved_names_finish().unwrap();
    for (reference, message) in [("@typeql:a", "first cause"), ("@typeql:b", "second cause")] {
        let error = engine
            .request(json!({"operation":"module_graph","method":"check","references":[reference]}))
            .unwrap_err();
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn changed_binary_formulas_keep_the_descendants_type_hash() {
    let mut engine = crate::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    engine.request(proven_fixture(json!({"operation":"module_graph","method":"append","records":[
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
        {"kind":"binary","ref":"@typeql:old","left":{"reference":"@typeql:field"},"right":{"kind":"number","value":2},"operator":"*"},
        {"kind":"binary","ref":"@typeql:old-child","left":{"reference":"@typeql:old"},"right":{"reference":"@typeql:field"},"operator":"+"}
    ] }))).unwrap();
    engine.request(proven_fixture(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"binary","ref":"@typeql:new","left":{"reference":"@typeql:field"},"right":{"kind":"number","value":3},"operator":"*"},
        {"kind":"binary","ref":"@typeql:new-child","left":{"reference":"@typeql:new"},"right":{"reference":"@typeql:field"},"operator":"+"}
    ] }))).unwrap();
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
                Ok::<_, CoreError>(())
            })
        })
        .unwrap();
}

#[test]
fn namespace_ranges_keep_actual_owners_without_a_duplicate_export_catalogue() {
    let mut engine=crate::Engine::memory().unwrap();engine.command("begin").unwrap();
    engine.saved_names_begin("entry").unwrap();engine.saved_name_scope("one",false,true).unwrap();
    declarations(&mut engine,1,false);
    engine.saved_name_scope("two",false,true).unwrap();
    engine.request(proven_fixture(json!({"operation":"module_graph","method":"append","records":[
        {"kind":"field","ref":"@typeql:extra","project":"@typeql:p","domain":"@typeql:a","namespace":"models.a","name":"extra","returns":"number","null":"null","location":{"path":"models/extra.lua","line":1}}
    ]}))).unwrap();
    engine.with(||crate::context::with(|c| {
        let domain=c.module_graph.borrow().reference_cell(&json!("@typeql:a"))?;
        let crate::semantic_plan::values::StaticType::Set(domain)=c.store.cell_result_required(&domain)?.r#type else {panic!("metric domain")};
        let value_key=crate::storage::CellNameKey{namespace:"models.a".into(),name:"value".into(),domain:Some(domain.hash()?)};
        let extra_key=crate::storage::CellNameKey{name:"extra".into(),..value_key.clone()};
        for (key,owner) in [(&value_key,"one"),(&extra_key,"two")] {
            let candidates=c.store.cell_candidates(&key.namespace,&key.storage_name())?;
            assert_eq!(candidates.len(),1);assert_eq!(candidates[0].metadata["declared_by"],owner);
            assert!(c.store.cell_candidates(&key.namespace,&key.name)?.is_empty(),"an object key cannot address a metric");
        }
        assert!(c.store.cell_candidates("models.a","*")?.is_empty());
        let writes=c.store.stats()["writes"].clone();
        for _ in 0..2 {let names=c.store.cell_selector_bindings(&crate::storage::CellNameKey{domain:None,namespace:"models.a".into(),name:"*".into()})?;assert!(names.iter().any(|binding|crate::storage::CellNameKey::stored("models.a",&binding.name)==value_key));assert!(names.iter().any(|binding|crate::storage::CellNameKey::stored("models.a",&binding.name)==extra_key));}
        assert_eq!(c.store.stats()["writes"],writes,"range reads create no catalogue or copied roots");
        Ok::<(),CoreError>(())
    })).unwrap();
}

#[test]
fn a_memory_engine_with_its_own_saved_module_frame_diagnoses_a_real_barrier_cycle() {
    let mut engine=crate::Engine::memory().unwrap();engine.command("begin").unwrap();
    engine.saved_names_begin("model").unwrap();engine.saved_name_scope("model",false,false).unwrap();
    declarations(&mut engine,1,false);
    let error=engine.request(json!({"operation":"module_graph","method":"resolve","value":"@typeql:a:field","_construction_barrier":true})).unwrap_err();
    assert!(error.to_string().contains("cyclic module barrier dependency model"));
    let errors=engine.request(json!({"operation":"module_graph","method":"diagnostics"})).unwrap();
    assert!(errors.to_string().contains("cyclic module barrier dependency model"));
}

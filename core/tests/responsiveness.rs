use serde_json::{json, Value};
use std::fs;
use typeql_core::{Engine, EngineInputs, ObjectId};
struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "typeql-source-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn storage(engine: &Engine, mut request: Value) -> Value {
    request["operation"] = json!("storage");
    engine.request(request).unwrap()
}
#[test]
fn trivia_preserves_semantics_and_maps_saved_locations_and_lexical_scopes() {
    let root = Fixture::new();
    let path = root.0.join("model.lua");
    let source = "local x=1\nreturn x\n";
    fs::write(&path, source).unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    let mut inputs = EngineInputs {
        root: root.0.clone(),
        engine_hash: "first executable".into(),
        ..Default::default()
    };
    engine.configure(inputs.clone()).unwrap();
    engine.command("begin").unwrap();
    let id = engine
        .request(json!({"operation":"allocate"}))
        .unwrap()
        .as_u64()
        .unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Function","selector":"x","path":path,"line":1,"last":1,"parameters":[],"vararg":false}}),
    );
    let file = storage(&engine, json!({"method":"file","path":path}));
    storage(
        &engine,
        json!({"method":"lexical_put","path":path,"offset":10,"ordinal":1,"inputs":[file],"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}}),
    );
    engine.command("commit").unwrap();
    let changed = "-- comment\nlocal  x = 1\nreturn x\n";
    fs::write(&path, changed).unwrap();
    inputs.engine_hash = "another executable with the same semantics".into();
    engine.configure(inputs).unwrap();
    engine.command("begin").unwrap();
    assert_eq!(
        storage(&engine, json!({"method":"definition_get","id":id}))["line"],
        2
    );
    assert_eq!(
        engine
            .lexical_object(
                path.to_str().unwrap(),
                changed.find("return").unwrap() as u64,
                "x"
            )
            .unwrap(),
        Some(ObjectId(id))
    );
    engine.command("commit").unwrap();
}
#[test]
fn repeated_loaded_source_validation_still_rejects_a_changed_payload() {
    let root = Fixture::new();
    let path = root.0.join("model.lua");
    let source = "return 'unchanged'\n";
    fs::write(&path, source).unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    engine
        .configure(EngineInputs {
            root: root.0.clone(),
            ..Default::default()
        })
        .unwrap();
    engine.command("begin").unwrap();
    let packet = json!({"operation":"storage","method":"file","path":path,"loaded_source":source});
    let first = engine.request(packet.clone()).unwrap();
    assert_eq!(engine.request(packet).unwrap(), first);
    assert!(matches!(engine.request(json!({"operation":"storage","method":"file","path":path,"loaded_source":"return 'different'\n"})), Err(typeql_core::CoreError::InputConflict(_))));
    engine.command("abort").unwrap();
}

#[test]
#[ignore = "step 2: replace legacy module readiness cutoff with Cell/Name user scheduling"]
fn module_output_cutoff_preserves_consumers_but_changed_output_does_not() {
    let root = Fixture::new();
    let leaf = root.0.join("leaf.lua");
    let parent = root.0.join("parent.lua");
    fs::write(&leaf, "return 1").unwrap();
    fs::write(&parent, "return require('leaf')").unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    engine.configure(inputs.clone()).unwrap();
    engine.command("begin").unwrap();
    let literal = engine
        .request(json!({"operation":"allocate"}))
        .unwrap()
        .as_u64()
        .unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":literal,"definition":{"kind":"Literal","value":1}}),
    );
    let file = storage(&engine, json!({"method":"file","path":leaf}));
    let private = engine.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":private,"definition":{"kind":"Literal","value":"private old observation"}}),
    );
    let child = storage(
        &engine,
        json!({"method":"module_put","name":"leaf","path":leaf,"value":literal,"inputs":[file],"declarations":[private],"conservative":[]}),
    );
    let parent_file = storage(&engine, json!({"method":"file","path":parent}));
    storage(
        &engine,
        json!({"method":"module_put","name":"parent","path":parent,"value":literal,"inputs":[parent_file,child],"declarations":[],"conservative":[]}),
    );
    engine.command("commit").unwrap();
    fs::write(&leaf, "return 1+0").unwrap();
    engine.configure(inputs.clone()).unwrap();
    engine.command("begin").unwrap();
    let work = storage(&engine, json!({"method":"module_work"}));
    assert_eq!(work[0]["name"], "leaf");
    assert_eq!(work.as_array().unwrap().len(), 2);
    assert!(work
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["exists"] == true));
    let remaining = work.as_array().unwrap()[1..].to_vec();
    storage(
        &engine,
        json!({"method":"definition_put","id":private,"definition":{"kind":"Literal","value":"private new observation"}}),
    );
    storage(
        &engine,
        json!({"method":"module_put","name":"leaf","path":leaf,"value":literal,"inputs":[file],"declarations":[private],"conservative":[]}),
    );
    assert_eq!(storage(&engine, json!({"method":"module_work"})), json!([]));
    assert_eq!(
        storage(&engine, json!({"method":"module_work","modules":remaining})),
        json!([]),
        "the scheduler must prune its remaining warm queue after the child commit"
    );
    assert!(
        storage(&engine, json!({"method":"stats"}))["checked_without_execution"]
            .as_u64()
            .unwrap()
            > 0
    );
    engine.command("commit").unwrap();
    fs::write(&leaf, "return 2").unwrap();
    engine.configure(inputs).unwrap();
    engine.command("begin").unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":literal,"definition":{"kind":"Literal","value":2}}),
    );
    storage(
        &engine,
        json!({"method":"module_put","name":"leaf","path":leaf,"value":literal,"inputs":[file],"declarations":[],"conservative":[]}),
    );
    let work = storage(&engine, json!({"method":"module_work"}));
    assert_eq!(work.as_array().unwrap().len(), 1);
    assert_eq!(work[0]["name"], "parent");
    engine.command("abort").unwrap();
}

#[test]
#[ignore = "step 2: restore byte-input module scheduling through owned Cell/Name users after old graph deletion"]
fn byte_reads_of_lua_files_do_not_use_the_source_semantic_fingerprint() {
    let root = Fixture::new();
    let path = root.0.join("data.lua");
    fs::write(&path, "return 1\n").unwrap();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    engine.configure(inputs.clone()).unwrap();
    engine.command("begin").unwrap();
    let source = storage(&engine, json!({"method":"file","path":path}));
    let bytes = storage(&engine, json!({"method":"file_bytes","path":path}));
    let literal = engine.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":literal,"definition":{"kind":"Literal","value":1}}),
    );
    storage(
        &engine,
        json!({"method":"module_put","name":"source","path":path,"value":literal,"inputs":[source],"declarations":[],"conservative":[]}),
    );
    storage(
        &engine,
        json!({"method":"module_put","name":"data","path":path,"value":literal,"inputs":[bytes],"declarations":[],"conservative":[]}),
    );
    engine.command("commit").unwrap();
    fs::write(&path, "-- changed bytes, same code\nreturn 1\n").unwrap();
    engine.configure(inputs).unwrap();
    engine.command("begin").unwrap();
    let work = storage(&engine, json!({"method":"module_work"}));
    assert_eq!(work.as_array().unwrap().len(), 1, "{work}");
    assert_eq!(work[0]["name"], "data");
    engine.command("abort").unwrap();
}

#[test]
fn cached_registry_reads_still_guard_their_original_file_inputs_at_commit() {
    let root = Fixture::new();
    let path = root.0.join("input.lua");
    fs::write(&path, "return 'String'\n").unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    engine
        .configure(EngineInputs {
            root: root.0.clone(),
            ..Default::default()
        })
        .unwrap();
    engine.command("begin").unwrap();
    let file = storage(&engine, json!({"method":"file","path":path}));
    let value = engine.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":value,"definition":{"kind":"Group","members":{}}}),
    );
    storage(
        &engine,
        json!({"method":"module_put","name":"demo","path":path,"value":value,"conservative":[]}),
    );
    storage(
        &engine,
        json!({"method":"registry_put","selector":"demo","id":value}),
    );
    engine.command("commit").unwrap();
    engine.command("begin").unwrap();
    assert_eq!(
        storage(&engine, json!({"method":"registry_get","selector":"demo"})),
        value
    );
    fs::write(&path, "return 'Number'\n").unwrap();
    assert!(matches!(
        engine.command("commit"),
        Err(typeql_core::CoreError::InputConflict(_))
    ));
    engine.command("abort").unwrap();
}

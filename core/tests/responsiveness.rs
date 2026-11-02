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
    inputs
        .overlays
        .insert(path.to_string_lossy().into(), Some(changed.into()));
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
    assert_eq!(
        storage(&engine, json!({"method":"stale_work"}))["applications"],
        json!([])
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
fn a_published_reader_never_waits_for_or_observes_an_open_writer() {
    let root = Fixture::new();
    let path = root.0.join("model.lua");
    fs::write(&path, "local x=1\nreturn x\n").unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    engine
        .configure(EngineInputs {
            root: root.0.clone(),
            ..Default::default()
        })
        .unwrap();
    engine.command("begin").unwrap();
    let id = engine.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":1}}),
    );
    storage(
        &engine,
        json!({"method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}}),
    );
    engine.command("commit").unwrap();
    let reader = engine.published().unwrap();
    engine.command("begin").unwrap();
    storage(
        &engine,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":2}}),
    );
    storage(
        &engine,
        json!({"method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}}),
    );
    let request = json!({"path":path,"offset":10,"expression":"x"});
    let other = request.clone();
    let concurrent = reader.clone();
    let packet = std::thread::spawn(move || concurrent.query(&other).unwrap())
        .join()
        .unwrap();
    assert_eq!(packet["object"]["value"], 1);
    engine.command("commit").unwrap();
    let retained = reader.query(&request).unwrap();
    assert_eq!(
        retained["object"]["value"], 1,
        "a published reader pins its completed transaction"
    );
    assert_eq!(retained["freshness"]["state"], "current");
    assert_eq!(
        engine.published().unwrap().query(&request).unwrap()["object"]["value"],
        2
    );
}
#[test]
fn contexts_store_only_changed_records_and_abort_without_touching_the_base() {
    let root = Fixture::new();
    let mut saved = Engine::open(root.0.join("graph.redb")).unwrap();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    saved.configure(inputs.clone()).unwrap();
    saved.command("begin").unwrap();
    let id = saved.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &saved,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":"saved"}}),
    );
    saved.command("commit").unwrap();
    let base = saved.snapshot().unwrap();
    let private_path = root.0.join("context.redb");
    let mut a = Engine::overlay(base.clone(), &private_path).unwrap();
    let mut b = Engine::overlay(base, &root.0.join("sibling.redb")).unwrap();
    a.configure(inputs.clone()).unwrap();
    b.configure(inputs).unwrap();
    saved.command("begin").unwrap(); // A private writer never waits for this writer.
    a.command("begin").unwrap();
    storage(
        &a,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":"draft"}}),
    );
    a.command("commit").unwrap();
    b.command("begin").unwrap();
    assert_eq!(
        storage(&b, json!({"method":"definition_get","id":id}))["value"],
        "saved"
    );
    b.command("commit").unwrap();
    assert!(!private_path.exists());
    assert_eq!(a.database_opens(), 0);
    assert!(a.overlay_bytes() < 65536);
    a.command("begin").unwrap();
    storage(
        &a,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":"aborted"}}),
    );
    a.command("abort").unwrap();
    a.command("begin").unwrap();
    assert_eq!(
        storage(&a, json!({"method":"definition_get","id":id}))["value"],
        "draft"
    );
    a.command("commit").unwrap();
    assert_eq!(
        storage(&saved, json!({"method":"definition_get","id":id}))["value"],
        "saved"
    );
    saved.command("commit").unwrap();
}

#[test]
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
fn context_discards_its_delta_and_rebuilds_buffers_on_a_new_base() {
    let root = Fixture::new();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    let mut saved = Engine::open(root.0.join("graph.redb")).unwrap();
    saved.configure(inputs.clone()).unwrap();
    saved.command("begin").unwrap();
    let id = saved.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &saved,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":"initial"}}),
    );
    saved.command("commit").unwrap();
    let mut draft = Engine::overlay(saved.snapshot().unwrap(), &root.0).unwrap();
    let path = root.0.join("draft.lua");
    fs::write(&path, "return 'saved'").unwrap();
    let mut draft_inputs = inputs.clone();
    draft_inputs
        .overlays
        .insert(path.to_string_lossy().into(), Some("return 'draft'".into()));
    draft.configure(draft_inputs.clone()).unwrap();
    draft.command("begin").unwrap();
    storage(&draft, json!({"method":"input_group_begin"}));
    storage(
        &draft,
        json!({"method":"file","path":path,"overlay":"return 'draft'"}),
    );
    let own = draft.request(json!({"operation":"allocate"})).unwrap();
    assert!(own.as_u64().unwrap() >= 1 << 52);
    storage(
        &draft,
        json!({"method":"definition_put","id":own,"definition":{"kind":"Literal","value":"draft"}}),
    );
    storage(&draft, json!({"method":"input_group_end"}));
    draft.command("commit").unwrap();
    saved.command("begin").unwrap();
    let common = saved.request(json!({"operation":"allocate"})).unwrap();
    assert_ne!(common, own);
    storage(
        &saved,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":"updated"}}),
    );
    storage(
        &saved,
        json!({"method":"definition_put","id":common,"definition":{"kind":"Literal","value":"new common object"}}),
    );
    saved.command("commit").unwrap();
    assert!(draft.reset_context_base().unwrap());
    assert_eq!(draft.overlay_records(), 0);
    draft.configure(draft_inputs).unwrap();
    draft.command("begin").unwrap();
    assert_eq!(
        storage(&draft, json!({"method":"definition_get","id":id}))["value"],
        "updated"
    );
    assert!(draft
        .request(json!({"operation":"storage","method":"definition_get","id":own}))
        .is_err());
    storage(
        &draft,
        json!({"method":"file","path":path,"overlay":"return 'draft'"}),
    );
    storage(
        &draft,
        json!({"method":"definition_put","id":own,"definition":{"kind":"Literal","value":"draft"}}),
    );
    assert_eq!(
        storage(&draft, json!({"method":"definition_get","id":own}))["value"],
        "draft"
    );
    assert_eq!(
        storage(&draft, json!({"method":"definition_get","id":common}))["value"],
        "new common object"
    );
    draft.command("commit").unwrap();
    assert!(!draft.reset_context_base().unwrap());
}

#[test]
fn context_limit_aborts_without_evicting_records() {
    let root = Fixture::new();
    let path = root.0.join("source.lua");
    fs::write(&path, "return 'saved'").unwrap();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    let mut saved = Engine::open(root.0.join("graph.redb")).unwrap();
    saved.configure(inputs.clone()).unwrap();
    let mut draft = Engine::overlay(saved.snapshot().unwrap(), &root.0).unwrap();
    draft.configure(inputs).unwrap();
    draft.set_context_memory_limit(1024);
    draft.command("begin").unwrap();
    storage(
        &draft,
        json!({"method":"file","path":path,"overlay":"return 'unsaved'"}),
    );
    let mut ids = Vec::new();
    for _ in 0..100 {
        let id = draft.request(json!({"operation":"allocate"})).unwrap();
        storage(
            &draft,
            json!({"method":"definition_put","id":id,"definition":{"kind":"Metric","native_id":id}}),
        );
        ids.push(id);
    }
    storage(&draft, json!({"method":"definition_get","id":ids[0]}));
    assert!(matches!(
        draft.command("commit"),
        Err(typeql_core::CoreError::Limit(_))
    ));
    draft.command("abort").unwrap();
    assert_eq!(draft.overlay_bytes(), 0);
    // With sufficient budget every computed record remains available.
    draft.set_context_memory_limit(1024 * 1024);
    draft.command("begin").unwrap();
    for id in &ids {
        storage(
            &draft,
            json!({"method":"definition_put","id":id,"definition":{"kind":"Metric","native_id":id}}),
        );
    }
    draft.command("commit").unwrap();
    draft.command("begin").unwrap();
    for id in &ids {
        assert!(!storage(&draft, json!({"method":"definition_get","id":id})).is_null());
    }
    draft.command("commit").unwrap();
}

#[test]
fn explorer_readers_keep_the_published_graph_while_a_writer_invalidates_it() {
    let root = Fixture::new();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    engine
        .configure(EngineInputs {
            root: root.0.clone(),
            ..Default::default()
        })
        .unwrap();
    engine.command("begin").unwrap();
    engine.request(json!({"operation":"explorer","method":"prepare","registration":{"namespaces":[{"name":"saved"}]}})).unwrap();
    engine.request(json!({"operation":"explorer","method":"publish","nodes":[],"mapping":{},"dimensions":[]})).unwrap();
    engine.command("commit").unwrap();
    let published = engine.published().unwrap();
    let request = json!({"kind":"explorer","args":["--graph"]});
    assert_eq!(
        published.query(&request).unwrap()["result"]["namespaces"][0]["name"],
        "saved"
    );
    engine.command("begin").unwrap();
    engine
        .request(json!({"operation":"explorer","method":"invalidate"}))
        .unwrap();
    let before = std::time::Instant::now();
    let value = published.query(&request).unwrap();
    assert!(before.elapsed() < std::time::Duration::from_millis(100));
    assert_eq!(value["result"]["namespaces"][0]["name"], "saved");
    engine.command("abort").unwrap();
}

#[test]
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
        json!({"method":"registry_put","selector":"demo","id":value,"inputs":[file]}),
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

#[test]
fn replacing_a_context_keeps_pinned_readers_and_discards_its_old_graph() {
    let root = Fixture::new();
    let path = root.0.join("model.lua");
    fs::write(&path, "local x=1\nreturn x\n").unwrap();
    let mut saved = Engine::open(root.0.join("graph.redb")).unwrap();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    saved.configure(inputs.clone()).unwrap();
    saved.command("begin").unwrap();
    saved.command("commit").unwrap();
    let mut context =
        Engine::overlay(saved.snapshot().unwrap(), &root.0.join("unused.redb")).unwrap();
    context.configure(inputs).unwrap();
    context.command("begin").unwrap();
    let id = context.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &context,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":"private metadata"}}),
    );
    storage(
        &context,
        json!({"method":"lexical_put","path":path,"offset":10,"ordinal":1,"bindings":{"x":{"local":true,"value":{"kind":"Object","value":id}}}}),
    );
    context.request(json!({"operation":"explorer","method":"prepare","registration":{"namespaces":[{"name":"before"}]}})).unwrap();
    context.request(json!({"operation":"explorer","method":"publish","nodes":[],"mapping":{},"dimensions":[]})).unwrap();
    context.command("commit").unwrap();
    let reader = context.published().unwrap();
    let request = json!({"kind":"explorer","args":["--graph"]});
    assert_eq!(
        reader.query(&request).unwrap()["freshness"]["state"],
        "current"
    );
    saved.command("begin").unwrap();
    let common = saved.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &saved,
        json!({"method":"definition_put","id":common,"definition":{"kind":"Literal","value":"new common data"}}),
    );
    saved.command("commit").unwrap();
    context.reset_context_base().unwrap();
    let pinned = reader.query(&request).unwrap();
    assert_eq!(pinned["freshness"]["state"], "current");
    let lsp = json!({"path":path,"offset":10,"expression":"x"});
    let pinned = reader.query(&lsp).unwrap();
    assert_eq!(pinned["object"]["value"], "private metadata", "{pinned}");
    assert!(context.published().unwrap().query(&lsp).unwrap()["object"].is_null());
}

#[test]
fn unchanged_inputs_preserve_the_context_and_explorer_until_a_new_base() {
    let root = Fixture::new();
    let mut saved = Engine::open(root.0.join("graph.redb")).unwrap();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    saved.configure(inputs.clone()).unwrap();
    let mut context = Engine::overlay(saved.snapshot().unwrap(), &root.0).unwrap();
    context.configure(inputs.clone()).unwrap();
    context.command("begin").unwrap();
    let id = context.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &context,
        json!({"method":"definition_put","id":id,"definition":{"kind":"Literal","value":"query scratch"}}),
    );
    context
        .request(
            json!({"operation":"explorer","method":"prepare","registration":{"namespaces":[]}}),
        )
        .unwrap();
    context.request(json!({"operation":"explorer","method":"publish","nodes":[],"mapping":{},"dimensions":[]})).unwrap();
    let before = context
        .request(json!({"operation":"explorer","method":"resource"}))
        .unwrap()["version"]
        .clone();
    context.command("commit").unwrap();
    assert!(context.overlay_bytes() > 0);
    let bytes = context.overlay_bytes();
    context.configure(inputs).unwrap();
    assert_eq!(context.overlay_bytes(), bytes);
    assert_eq!(
        context
            .request(json!({"operation":"explorer","method":"resource"}))
            .unwrap()["version"],
        before
    );
}

#[test]
fn revalidating_common_modules_keeps_a_small_delta_under_the_full_context_budget() {
    let root = Fixture::new();
    let path = root.0.join("shared.lua");
    fs::write(&path, "return 1").unwrap();
    let inputs = EngineInputs {
        root: root.0.clone(),
        ..Default::default()
    };
    let mut saved = Engine::open(root.0.join("graph.redb")).unwrap();
    saved.configure(inputs.clone()).unwrap();
    saved.command("begin").unwrap();
    let literal = saved.request(json!({"operation":"allocate"})).unwrap();
    storage(
        &saved,
        json!({"method":"definition_put","id":literal,"definition":{"kind":"Literal","value":"unchanged"}}),
    );
    let file = storage(&saved, json!({"method":"file","path":path}));
    for i in 0..1000 {
        storage(
            &saved,
            json!({"method":"module_put","name":format!("m{i}"),"path":path,"value":literal,"inputs":[file],"declarations":[],"conservative":[]}),
        );
    }
    saved.command("commit").unwrap();
    let mut draft = Engine::overlay(saved.snapshot().unwrap(), &root.0).unwrap();
    let mut inputs = inputs;
    inputs
        .overlays
        .insert(path.to_string_lossy().into(), Some("return 1+0".into()));
    draft.configure(inputs).unwrap();
    draft.set_context_memory_limit(256 * 1024);
    draft.command("begin").unwrap();
    storage(&draft, json!({"method":"file","path":path}));
    for i in 0..1000 {
        storage(
            &draft,
            json!({"method":"module_put","name":format!("m{i}"),"path":path,"value":literal,"inputs":[file],"declarations":[],"conservative":[]}),
        );
    }
    draft.command("commit").unwrap();
    assert!(
        draft.overlay_bytes() <= 256 * 1024,
        "{} bytes of copied common data",
        draft.overlay_bytes()
    );
    draft.command("begin").unwrap();
    assert_eq!(
        storage(
            &draft,
            json!({"method":"module_get","name":"m999","path":path})
        )["value"],
        literal
    );
    draft.command("abort").unwrap();
}

#[test]
fn context_limit_counts_required_sources_and_rejects_an_oversized_commit() {
    let root = Fixture::new();
    let path = root.0.join("source.lua");
    fs::write(&path, "return 'saved'").unwrap();
    let mut saved = Engine::open(root.0.join("graph.redb")).unwrap();
    saved
        .configure(EngineInputs {
            root: root.0.clone(),
            ..Default::default()
        })
        .unwrap();
    let mut draft = Engine::overlay(saved.snapshot().unwrap(), &root.0).unwrap();
    draft
        .configure(EngineInputs {
            root: root.0.clone(),
            ..Default::default()
        })
        .unwrap();
    draft.set_context_memory_limit(1);
    draft.command("begin").unwrap();
    storage(
        &draft,
        json!({"method":"file","path":path,"overlay":"return 'unsaved'"}),
    );
    // The limit applies to the complete delta when it is committed.
    let error = draft.command("commit").unwrap_err();
    assert!(matches!(error, typeql_core::CoreError::Limit(_)), "{error}");
    draft.command("abort").unwrap();
    assert!(
        draft.overlay_bytes() <= 1,
        "an oversized delta must not be published"
    );
    draft.set_context_memory_limit(1024 * 1024);
    draft.command("begin").unwrap();
    storage(
        &draft,
        json!({"method":"file","path":path,"overlay":"return 'unsaved'"}),
    );
    draft.command("commit").unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "return 'saved'");
}

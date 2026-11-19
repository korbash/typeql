use serde_json::{json, Value};
use std::fs;
use typeql_core::{Engine, EngineInputs, lua_boundary::{CallableKey, LuaScalar, ModuleOutput}};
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
fn trivia_preserves_semantics_and_maps_saved_locations() {
    let root = Fixture::new();
    let path = root.0.join("model.lua");
    fs::write(&path, "local function f()\n return 1\nend\nreturn f\n").unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    let mut inputs = EngineInputs {
        root: root.0.clone(),
        engine_hash: "first executable".into(),
        ..Default::default()
    };
    engine.configure(inputs.clone()).unwrap();
    engine.command("begin").unwrap();
    let source_path = path.to_str().unwrap();
    let key: CallableKey = serde_json::from_value(json!({"module":"demo","selector":"returned"})).unwrap();
    engine.module_get("demo", source_path).unwrap();
    let saved = engine.save_module_return(serde_json::from_value(json!({
        "name":"demo","path":path,
        "output":{"kind":"Callable","value":key},
        "callables":{"returned":{"path":path,"line":1,"last":3,"parameters":[],"vararg":false}},
        "requires":[],"conservative":[]
    })).unwrap()).unwrap();
    assert_eq!(saved, ModuleOutput::Callable(key.clone()));
    let original = serde_json::to_value(engine.module_callable(&key).unwrap().unwrap()).unwrap();
    assert_eq!((original["line"].as_u64(), original["last"].as_u64()), (Some(1), Some(3)));
    let revision = storage(&engine, json!({"method":"meta"}))["semantic_revision"].clone();
    engine.command("commit").unwrap();

    fs::write(&path, "-- comment\nlocal  function f()\n return 1\nend\nreturn f\n").unwrap();
    inputs.engine_hash = "another executable with the same semantics".into();
    engine.configure(inputs).unwrap();
    engine.command("begin").unwrap();
    assert_eq!(serde_json::to_value(engine.module_get("demo", source_path).unwrap()).unwrap()["output"], json!(saved));
    let relocated = serde_json::to_value(engine.module_callable(&key).unwrap().unwrap()).unwrap();
    let mut expected = original;
    expected["line"] = json!(2);
    expected["last"] = json!(4);
    assert_eq!(relocated, expected);
    assert_eq!(storage(&engine, json!({"method":"meta"}))["semantic_revision"], revision);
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
fn byte_reads_of_lua_files_do_not_use_the_source_semantic_fingerprint() {
    let root = Fixture::new();
    let input = root.0.join("data.lua");
    let reader = root.0.join("reader.lua");
    fs::write(&input, "return 1\n").unwrap();
    fs::write(&reader, "return true\n").unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    let inputs = EngineInputs { root: root.0.clone(), ..Default::default() };
    engine.configure(inputs.clone()).unwrap();
    engine.command("begin").unwrap();
    for (name, method) in [("source", "lua_code_file"), ("data", "file_bytes")] {
        engine.module_get(name, reader.to_str().unwrap()).unwrap();
        engine.saved_name_scope(name, false, false).unwrap();
        storage(&engine, json!({"method":method,"path":input}));
        engine.save_module_return(serde_json::from_value(json!({
            "name":name,"path":reader,"output":{"kind":"Scalar","value":true},
            "callables":{},"requires":[],"conservative":[]
        })).unwrap()).unwrap();
        engine.saved_names_end();
    }
    engine.command("commit").unwrap();
    fs::write(&input, "-- changed bytes, same code\nreturn 1\n").unwrap();
    engine.configure(inputs).unwrap();
    engine.command("begin").unwrap();
    let work = engine.module_work(serde_json::from_value(json!({})).unwrap()).unwrap();
    assert_eq!(work.iter().map(|module| module.name.as_str()).collect::<Vec<_>>(), ["data"]);
    engine.command("abort").unwrap();
}

#[test]
fn cached_module_returns_still_guard_their_original_file_inputs_at_commit() {
    let root = Fixture::new();
    let module = root.0.join("model.lua");
    let input = root.0.join("input.txt");
    fs::write(&module, "local f = assert(io.open('input.txt', 'rb'))\nlocal value = f:read('*a')\nf:close()\nreturn value\n").unwrap();
    fs::write(&input, "String").unwrap();
    let mut engine = Engine::open(root.0.join("graph.redb")).unwrap();
    engine.configure(EngineInputs { root: root.0.clone(), ..Default::default() }).unwrap();
    engine.command("begin").unwrap();
    let module_path = module.to_str().unwrap();
    engine.module_get("demo", module_path).unwrap();
    engine.saved_name_scope("demo", false, false).unwrap();
    storage(&engine, json!({"method":"file_bytes","path":input}));
    let saved = engine.save_module_return(serde_json::from_value(json!({
        "name":"demo","path":module,
        "output":{"kind":"Scalar","value":fs::read_to_string(&input).unwrap()},
        "callables":{},"requires":[],"conservative":[]
    })).unwrap()).unwrap();
    assert_eq!(saved, ModuleOutput::Scalar(LuaScalar::String("String".into())));
    engine.saved_names_end();
    engine.command("commit").unwrap();

    engine.command("begin").unwrap();
    let cached = serde_json::to_value(engine.module_get("demo", module_path).unwrap()).unwrap();
    assert_eq!(cached["output"], json!(saved));
    fs::write(&input, "Number").unwrap();
    assert!(matches!(
        engine.command("commit"),
        Err(typeql_core::CoreError::InputConflict(_))
    ));
    engine.command("abort").unwrap();
}

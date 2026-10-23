use serde_json::json;
use std::{fs, time::Duration};
use typeql_core::{CoreError, Engine, EngineInputs};
#[test]
fn a_retained_reader_acquires_writer_ownership_before_begin_and_configuration_retries_cleanly() {
    let root = std::env::temp_dir().join(format!(
        "typeql-engine-lock-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("model.redb");
    let inputs = EngineInputs {
        root: root.clone(),
        engine_hash: "old".into(),
        ..Default::default()
    };
    let mut initial = Engine::open(&path).unwrap();
    initial.configure(inputs.clone()).unwrap();
    drop(initial);
    let mut engine = Engine::open(&path).unwrap();
    engine.configure(inputs.clone()).unwrap();
    let reader = typeql_protocol::owner_lock::acquire_read(&path).unwrap();
    assert!(matches!(
        typeql_protocol::owner_lock::bounded(Duration::from_millis(5), || engine.command("begin")),
        Err(CoreError::Busy)
    ));
    let mut changed = inputs;
    changed.engine_hash = "changed".into();
    assert!(matches!(
        typeql_protocol::owner_lock::bounded(Duration::from_millis(5), || engine
            .configure(changed.clone())),
        Err(CoreError::Busy)
    ));
    drop(reader);
    engine.configure(changed).unwrap();
    engine.command("begin").unwrap();
    assert!(engine.request(json!({"operation":"allocate"})).is_ok());
    engine.command("abort").unwrap();
    drop(engine);
    fs::remove_dir_all(root).unwrap();
}

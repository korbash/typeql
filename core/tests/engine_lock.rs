use serde_json::json;
use std::fs;
use typeql_core::{Engine, EngineInputs};
#[test]
fn one_owner_retains_the_database_until_explicit_drop() {
    let root = std::env::temp_dir().join(format!("typeql-engine-owner-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("model.redb");
    let mut engine = Engine::open(&path).unwrap();
    engine
        .configure(EngineInputs {
            root: root.clone(),
            engine_hash: "fixture".into(),
            ..Default::default()
        })
        .unwrap();
    for _ in 0..3 {
        engine.command("begin").unwrap();
        engine.request(json!({"operation":"allocate"})).unwrap();
        engine.command("commit").unwrap();
    }
    assert_eq!(engine.database_opens(), 1);
    assert!(Engine::open(&path).is_err());
    drop(engine);
    assert!(Engine::open(&path).is_ok());
    fs::remove_dir_all(root).unwrap();
}

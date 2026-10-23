use serde_json::json;
#[test]
fn source_epoch_changes_for_semantic_updates_and_runtime_rebinding() {
    let mut engine = typeql_core::Engine::memory().unwrap();
    engine.command("begin").unwrap();
    let update = |runtime, revision, key, condition| json!({"operation":"arena","method":"schema","source_updates":[{"handle":{"_runtime":runtime,"_revision":revision},"data":{"tag":"filter","key":key,"conditions":[condition]}}]});
    engine.request(update(1, 1, "first", 7)).unwrap();
    assert_eq!(engine.semantic_epoch(), 0);
    engine.request(update(1, 2, "first", 7)).unwrap();
    assert_eq!(engine.semantic_epoch(), 0);
    engine.request(update(2, 3, "independent", 8)).unwrap();
    assert_eq!(engine.semantic_epoch(), 0);
    engine.request(update(3, 4, "first", 9)).unwrap();
    assert_eq!(engine.semantic_epoch(), 1);
    engine.request(update(1, 5, "independent", 8)).unwrap();
    assert_eq!(engine.semantic_epoch(), 2);
    engine.command("abort").unwrap();
    assert_eq!(engine.semantic_epoch(), 0);
}

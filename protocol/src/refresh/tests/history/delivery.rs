use super::*;

#[test]
fn standalone_wire_omits_kind_and_seals_transition_id() {
    let (plan, receipt) = continued(vec![(batch(2, vec![part(1, 11, 0)]), 0)]);
    let wire = serde_json::to_string(&plan).unwrap();
    assert!(!wire.contains("delivery_predecessors"));
    assert!(!wire.contains("\"kind\""));
    let restored: RefreshPlan = serde_json::from_str(&wire).unwrap();
    restored.accept(&receipt).unwrap();
    let state = restored.request.discovery.as_ref().unwrap();
    let input = &state.intervals[0];
    let seed = fingerprint(&(
        "history transition",
        HISTORY_VERSION,
        SchemaProfile::Sqlite,
        &state.scope,
        &restored.definition,
        &input.from,
        &input.to.generation,
        state.previous.as_ref().and_then(|r| r.history.as_ref()),
    ));
    let change = &restored.schema_changes[0];
    let expected = fingerprint(&(
        fingerprint(&(seed, &input.batches[0])),
        &change.from,
        1,
        &change.previous,
        &change.current,
    ));
    assert_eq!(change.id, expected);
}

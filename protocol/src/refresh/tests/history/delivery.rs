use super::*;

// The consumer has accepted only the snapshot. Publications 2 and 3
// touch different branches. Publication 4 reverts the format on V1.
fn pending() -> RefreshPlan {
    let (mut base, _) = history(1);
    let (mut plan, _) = continued(vec![
        (batch(2, BatchKind::Delta, vec![part(2, 20, 1)]), 1),
        (batch(3, BatchKind::Delta, vec![part(1, 11, 0)]), 0),
        (batch(4, BatchKind::Delta, vec![part(1, 10, 0)]), 0),
    ]);
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    registry(&mut plan).delivery_predecessors = Some(registry(&mut base).batches.clone());
    refresh(&mut plan);
    plan
}

fn single(plan: &RefreshPlan, number: u64) -> HistoryRegistry {
    let d = plan.request.discovery.as_ref().unwrap();
    let mut r = d.history.clone().unwrap();
    let mut prefix = r.delivery_predecessors.take().unwrap();
    let index = r.batches.iter().position(|b| b.batch_id == number).unwrap();
    prefix.extend(r.batches.drain(..index));
    r.batches.truncate(1);
    for part in prefix.iter().flat_map(|b| &b.parts) {
        let schema = &r.formats[&part.schema_version];
        let prior = schema.reference(&d.intervals[0].to.address, part.schema_version);
        r.previous.insert(part.version, prior);
    }
    r.delivery_predecessors = Some(HistoryRegistry::delivery_predecessors(&prefix));
    r
}

#[test]
fn owner_approves_the_same_delivery_before_and_after_the_consumer_advances() {
    let mut plan = pending();
    let scope = plan.request.scope.clone().unwrap();
    assert!(plan.validate().is_err());
    for change in plan.schema_changes.clone() {
        let at = position("raw", change.batch_id);
        let check = |r: &HistoryRegistry| {
            plan.definition
                .delivery_changes(r, &scope, &at, SchemaProfile::Sqlite)
        };
        let mut draft = single(&plan, change.batch_id);
        draft.confirmations.clear();
        assert_eq!(change.decision, SchemaDecision::Stop);
        assert_eq!(check(&draft).unwrap(), std::slice::from_ref(&change));
        draft.confirmations.insert(change.id.clone());
        assert_eq!(
            check(&draft).unwrap()[0].decision,
            SchemaDecision::Confirmed
        );
        registry(&mut plan).confirmations.insert(change.id);
    }
    refresh(&mut plan);
    plan.validate().unwrap();

    // Both the earlier receipt and the number of unprocessed deliveries
    // differ. The exact same approval now suffices for (2, 3].
    let (_, second) = continued(vec![(batch(2, BatchKind::Delta, vec![part(2, 20, 1)]), 1)]);
    let mut split = plan.clone();
    let d = split.request.discovery.as_mut().unwrap();
    d.now = second.completed_at + 1;
    d.previous = Some(second);
    d.intervals[0].from = Some(position("raw", 2));
    d.available_through = Some(4);
    d.history = Some(single(&plan, 3));
    registry(&mut split)
        .confirmations
        .remove(&plan.schema_changes[1].id);
    split.jobs = split.jobs[2..4].to_vec();
    refresh(&mut split);
    assert_eq!(split.schema_changes, plan.schema_changes[..1]);
    split.validate().unwrap();
}

#[test]
fn each_part_of_a_multipart_change_requires_its_own_approval() {
    let mut plan = pending();
    let registry = registry(&mut plan);
    registry.batches[1].parts.push(part(2, 21, 0));
    let mut second = schema(2, "NEW_LABEL");
    second.address = address("part2_new");
    registry.formats.insert(21, second);
    refresh(&mut plan);
    let mut draft = single(&plan, 3);
    let check = |r: &HistoryRegistry| {
        plan.definition.delivery_changes(
            r,
            plan.request.scope.as_ref().unwrap(),
            &position("raw", 3),
            SchemaProfile::Sqlite,
        )
    };
    let changes = check(&draft).unwrap();
    assert_eq!(changes, plan.schema_changes[..2]);
    assert_ne!(changes[0].id, changes[1].id);
    draft.confirmations.insert(changes[0].id.clone());
    let partial = check(&draft).unwrap();
    assert_eq!(partial[0].decision, SchemaDecision::Confirmed);
    assert_eq!(partial[1].decision, SchemaDecision::Stop);
    draft.confirmations.insert(changes[1].id.clone());
    assert!(check(&draft)
        .unwrap()
        .iter()
        .all(|c| c.decision == SchemaDecision::Confirmed));
    draft.formats.get_mut(&21).unwrap().address = address("different_table");
    assert!(check(&draft).is_err());
}

#[test]
fn approval_binds_the_complete_manifests_layouts_contract_scope_and_position() {
    let plan = pending();
    let mut draft = single(&plan, 3);
    let scope = plan.request.scope.unwrap();
    let at = position("raw", 3);
    let def = plan.definition;
    let check = |r: &HistoryRegistry| def.delivery_changes(r, &scope, &at, SchemaProfile::Sqlite);
    let id = check(&draft).unwrap()[0].id.clone();
    draft.confirmations.insert(id);
    check(&draft).unwrap();
    let invalid: &[fn(&mut HistoryRegistry)] = &[
        |r| r.delivery_predecessors = None,
        |r| r.delivery_predecessors.as_mut().unwrap().clear(),
        |r| r.delivery_predecessors.as_mut().unwrap().reverse(),
        |r| r.delivery_predecessors.as_mut().unwrap()[0].published_at_nanos += 1,
        |r| r.delivery_predecessors.as_mut().unwrap()[1].published_at += 1,
        |r| r.delivery_predecessors.as_mut().unwrap()[1].parts[0].rows += 1,
        |r| r.delivery_predecessors.as_mut().unwrap()[0].parts[1].content_hash = fingerprint(&1),
        |r| r.delivery_predecessors.as_mut().unwrap()[0].parts[2].schema_version += 1,
        |r| r.previous.get_mut(&1).unwrap().format = fingerprint(&1),
        |r| r.formats.get_mut(&11).unwrap().address = address("part1_again"),
        |r| r.batches[0].published_at_nanos += 1,
        |r| r.batches[0].published_at += 1,
        |r| r.batches[0].breaking = true,
        |r| r.batches[0].parts.push(part(2, 20, 0)),
        |r| r.batches[0].parts[0] = part(1, 11, 1),
        |r| {
            r.batches
                .push(batch(4, BatchKind::Delta, vec![part(1, 10, 0)]))
        },
    ];
    for (i, mutate) in invalid.iter().enumerate() {
        let mut changed = draft.clone();
        mutate(&mut changed);
        assert!(check(&changed).is_err(), "mutation {i}");
    }
    let mut next = def.clone();
    next.contract.push('!');
    let mut role = scope.clone();
    role.role.push('!');
    let mut generation = at.clone();
    generation.generation.push('!');
    for (definition, access, pos) in [
        (&next, &scope, &at),
        (&def, &role, &at),
        (&def, &scope, &generation),
        (&def, &scope, &position("raw", 4)),
    ] {
        assert!(definition
            .delivery_changes(&draft, access, pos, SchemaProfile::Sqlite)
            .is_err());
    }
    // Compatibility is independent of the presence of the owner's approval.
    draft.formats.get_mut(&11).unwrap().columns.clear();
    assert!(check(&draft).is_err());
    draft.confirmations.clear();
    assert_eq!(
        check(&draft).unwrap()[0].decision,
        SchemaDecision::Incompatible
    );
}

#[test]
fn first_snapshot_and_sparse_predecessors_require_exact_evidence_even_without_approvals() {
    let (mut plan, _) = history(1);
    let mut first = registry(&mut plan).clone();
    let scope = plan.request.scope.unwrap();
    let check = |r: &HistoryRegistry, n| {
        plan.definition
            .delivery_changes(r, &scope, &position("raw", n), SchemaProfile::Sqlite)
    };
    assert!(check(&first, 1).is_err());
    first.delivery_predecessors = Some(vec![]);
    assert!(check(&first, 1).unwrap().is_empty());
    first.batches[0].kind = BatchKind::Delta;
    assert!(check(&first, 1).is_err());

    let mut draft = single(&pending(), 3);
    let original = draft.delivery_predecessors.take().unwrap();
    let mut third = original[1].clone();
    third.batch_id = 3;
    let extra = [original[0].clone(), original[1].clone(), third.clone()];
    let minimal = HistoryRegistry::delivery_predecessors(&extra);
    assert_eq!(minimal, [original[0].clone(), third]);
    draft.batches[0].batch_id = 4;
    draft.delivery_predecessors = Some(extra.to_vec());
    assert!(check(&draft, 4).is_err());
    draft.delivery_predecessors = Some(minimal);
    assert_eq!(
        check(&draft, 4).unwrap()[0].decision,
        SchemaDecision::Compatible
    );
    let mut missing = draft.clone();
    missing.delivery_predecessors.as_mut().unwrap().remove(0);
    assert!(check(&missing, 4).is_err());
    let mut aliased = draft.clone();
    let schema = aliased.formats.get_mut(&20).unwrap();
    let revision = schema.layout.remove("revision").unwrap();
    schema.layout.insert("REVISION".into(), revision);
    aliased
        .previous
        .insert(2, schema.reference(&address("raw"), 20));
    assert!(check(&aliased, 4).is_err());
    draft.previous.remove(&2);
    assert!(check(&draft, 4).is_err());
}

#[test]
fn standalone_and_archived_v2_keep_their_original_wire_and_transition_id() {
    let (plan, receipt) = continued(vec![(batch(2, BatchKind::Delta, vec![part(1, 11, 0)]), 0)]);
    let wire = serde_json::to_string(&plan).unwrap();
    assert!(!wire.contains("delivery_predecessors"));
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

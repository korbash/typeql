use super::*;
#[test]
fn family_key_and_revision_are_bound_to_the_source() {
    let (plan, _) = history(0);
    let changes: &[fn(&mut Definition)] = &[
        |d| {
            d.mode = Mode::Full;
            d.input = None;
        },
        |d| d.key.push("V".into()),
        |d| d.key.push("B".into()),
        |d| {
            d.key.clear();
            d.single_row = Some(SingleRow::Required);
        },
        |d| d.slots[0].nullable = true,
        |d| d.slots[1].nullable = true,
        |d| d.slots[2].ty = "time".into(),
        |d| d.history.as_mut().unwrap().identity.clear(),
        |d| d.history.as_mut().unwrap().key.clear(),
        |d| d.history.as_mut().unwrap().key.push("id".into()),
        |d| d.history.as_mut().unwrap().key.push("MISSING".into()),
        |d| d.history.as_mut().unwrap().key.push("revision".into()),
        |d| d.history.as_mut().unwrap().key.push("B".into()),
        |d| d.history.as_mut().unwrap().version = "missing".into(),
        |d| d.history.as_mut().unwrap().branch_formulas.clear(),
        |d| {
            d.history.as_mut().unwrap().branches.remove(&0);
        },
        |d| {
            d.history
                .as_mut()
                .unwrap()
                .branch_formulas
                .get_mut(&1)
                .unwrap()
                .insert("VALUE".into(), String::new());
        },
    ];
    for (n, f) in changes.iter().enumerate() {
        let mut p = plan.clone();
        f(&mut p.definition);
        p.seal();
        assert!(p.validate().is_err(), "{n}");
    }
}
#[test]
fn added_source_copies_require_a_pinned_unchanged_equation() {
    let (mut plan, _) = continued(vec![(batch(2, vec![part(1, 10, 1)]), 1)]);
    let mut copy = plan.definition.slots[0].clone();
    copy.name = "SECOND_ID".into();
    plan.definition.slots.push(copy);
    plan.migration.added.push("SECOND_ID".into());
    plan.migration.backfill = plan.migration.added.clone();

    plan.seal();
    assert!(plan.validate().is_err());
    plan.migration
        .copies
        .insert("SECOND_ID".into(), "id".into());
    plan.seal();
    plan.validate().unwrap();

    for change in [
        (|p: &mut RefreshPlan| {
            p.migration
                .copies
                .insert("SECOND_ID".into(), "revision".into());
        }) as fn(&mut RefreshPlan),
        |p| p.definition.slots.last_mut().unwrap().nullable = true,
        |p| p.definition.slots.last_mut().unwrap().formula.push('x'),
        |p| p.definition.key[0] = "SECOND_ID".into(),
        |p| p.definition.history.as_mut().unwrap().key[0] = "SECOND_ID".into(),
        |p| p.definition.slots[0].formula.push('x'),
    ] {
        let mut bad = plan.clone();
        change(&mut bad);
        bad.seal();
        assert!(bad.validate().is_err());
    }
}
#[test]
fn nullable_duplicate_cannot_silently_discard_accepted_values() {
    let (mut plan, _) = history(1);
    let d = &mut plan.definition;
    let old = d.clone();
    let mut copy = d.slots.last().unwrap().clone();
    copy.name = "SECOND_VALUE".into();
    d.slots.push(copy.clone());
    for v in [1, 2] {
        let h = d.history.as_mut().unwrap();
        h.branches
            .get_mut(&v)
            .unwrap()
            .insert(copy.name.clone(), false);
        h.branch_formulas
            .get_mut(&v)
            .unwrap()
            .insert(copy.name.clone(), format!("value{v}"));
    }
    assert_eq!(
        d.history_copy_source(&old, &copy).unwrap().unwrap().name,
        "VALUE"
    );
    d.history
        .as_mut()
        .unwrap()
        .branch_formulas
        .get_mut(&2)
        .unwrap()
        .insert(copy.name.clone(), "changed".into());
    assert!(d.history_copy_source(&old, &copy).is_err());
    assert!(!d.preserves_history(&old));
}

#[test]
fn changed_predicate_requires_evidence_even_without_new_deliveries() {
    let (mut plan, _) = continued(vec![]);
    plan.definition
        .history
        .as_mut()
        .unwrap()
        .branch_formulas
        .get_mut(&1)
        .unwrap()
        .insert("VALUE".into(), "changed".into());
    plan.migration.transitions = true;
    plan.seal();
    assert!(plan.validate().is_err());
    plan.jobs.push(Job {
        id: "validate".into(),
        role: JobRole::Check,
        sql: "SELECT 1 WHERE FALSE".into(),
    });
    plan.seal();
    plan.validate().unwrap();
    plan.definition.slots.last_mut().unwrap().formula.push('x');
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn verify_and_ingest_cannot_replace_or_acquire_a_family() {
    let (mut plan, mut receipt) = continued(vec![]);
    plan.action = Action::Verify;
    receipt.history = plan.history_evidence().unwrap();
    receipt.publication = receipt.predecessor.clone().unwrap();
    plan.seal();
    receipt.plan_id = plan.plan_id.clone();
    plan.accept(&receipt).unwrap();
    receipt.definition.history = None;
    assert!(plan.accept(&receipt).is_err());

    for action in [Action::Verify, Action::Ingest] {
        let mut bad = plan.clone();
        bad.action = action;
        bad.definition.history.as_mut().unwrap().identity.push('x');
        bad.seal();
        assert!(bad.validate().is_err());
        bad.definition.history = None;
        bad.seal();
        assert!(bad.validate().is_err());
    }
    let (mut plan, _) = continued(vec![(batch(2, vec![part(1, 10, 1)]), 1)]);
    plan.request
        .discovery
        .as_mut()
        .unwrap()
        .previous
        .as_mut()
        .unwrap()
        .definition
        .history = None;
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn release_checks_the_family_owner_across_independent_heads() {
    let (_, first) = history(1);
    let mut second = first.clone();
    second.definition.target = "dwh.Other".into();
    second.definition.address = address("Other");
    second.definition.input = Some(address("other_raw"));
    second.publication.address = address("Other");
    second.positions[0].address = address("other_raw");
    let heads = vec![first, second];
    let request = ReleaseRequest {
        dialect: "sqlite".into(),
        version: VERSION,
        compiler: "engine".into(),
        build: "build".into(),
        scope: heads[0].scope.clone(),
        targets: heads
            .iter()
            .map(|r| (r.definition.target.clone(), r.publication.address.clone()))
            .collect(),
        ordinary: Default::default(),
    };
    let mut snapshot = ReleaseSnapshot {
        version: VERSION,
        request_id: fingerprint(&request),
        scope: request.scope.clone(),
        pin: "pinned".into(),
        publications: heads
            .iter()
            .map(|r| AppliedInput {
                publication: r.publication.clone(),
                definition: r.definition.clone(),
                positions: r.positions.clone(),
                read_equations: vec![],
                order_independent: false,
            })
            .collect(),
        heads,
    };
    assert!(request.accept(&snapshot).is_err());
    snapshot.heads[1]
        .definition
        .history
        .as_mut()
        .unwrap()
        .identity = "Other(id)".into();
    snapshot.publications[1].definition = snapshot.heads[1].definition.clone();
    request.accept(&snapshot).unwrap();
}

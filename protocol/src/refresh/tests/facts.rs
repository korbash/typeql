use super::*;

// Use physical names unrelated to the public property names.
pub(super) fn facts(
    (mut plan, mut receipt): (RefreshPlan, RefreshReceipt),
) -> (RefreshPlan, RefreshReceipt) {
    let d = &mut plan.definition;
    d.slots[0].ty = "int".into();
    for (name, ty) in [("REV", "int"), ("ARRIVAL", "timestamp")] {
        d.slots.push(Slot {
            name: name.into(),
            formula: name.into(),
            ty: ty.into(),
            nullable: false,
        });
    }
    d.fact = Some(FactContract {
        key: d.key.clone(),
        fixed: None,
        version: "REV".into(),
        ingested_at: "ARRIVAL".into(),
        identity: "Deal(id)".into(),
        properties: d
            .slots
            .iter()
            .map(|s| (s.name.clone(), s.formula.clone()))
            .collect(),
        declarations: Default::default(),
    });
    let discovery = plan.request.discovery.as_mut().unwrap();
    if let Some(prior) = &mut discovery.previous {
        prior.definition = d.clone();
    }
    for b in &mut discovery.intervals[0].batches {
        b.published_at_nanos = 123_456_789;
    }
    receipt.definition = d.clone();
    schemas::direct(&mut plan);
    plan.seal();
    receipt.plan_id = plan.plan_id.clone();
    plan.accept(&receipt).unwrap();
    (plan, receipt)
}

#[test]
fn discovery_requires_a_consistent_registry_and_pins_the_selected_format() {
    let (mut plan, receipt) = facts(ingest());
    let request = RecoveryRequest {
        version: VERSION,
        plan_id: plan.plan_id.clone(),
        target: plan.request.target.clone(),
        scope: receipt.scope.clone(),
        dialect: plan.request.dialect.clone(),
    };
    let archive = serde_json::to_string(&plan).unwrap();
    request
        .accept(&serde_json::from_str(&archive).unwrap(), &receipt)
        .unwrap();
    let mut changed = plan.clone();
    changed.request.discovery.as_mut().unwrap().intervals[0].batches[0].format =
        Some("other".into());
    assert!(request.accept(&changed, &receipt).is_err());
    changed.seal();
    assert_ne!(changed.plan_id, request.plan_id);
    assert!(request.accept(&changed, &receipt).is_err());

    let mut discovery = plan.request.discovery.take().unwrap();
    plan.jobs.clear();
    plan.seal();
    discovery.plan_id = plan.plan_id.clone();
    plan.accept_discovery(&discovery).unwrap();
    let changes: &[fn(&mut Batch)] = &[
        |b| b.schema_version = Some(0),
        |b| b.format = Some(" ".into()),
        |b| b.schema_version = None,
        |b| b.format = None,
        |b| {
            b.schema_version = None;
            b.format = None;
        },
        |b| b.published_at_nanos = 1_000_000_000,
    ];
    for change in changes {
        let mut bad = discovery.clone();
        change(&mut bad.intervals[0].batches[0]);
        assert!(plan.accept_discovery(&bad).is_err());
    }

    let batches = &mut discovery.intervals[0].batches;
    batches.push(Batch {
        batch_id: 2,
        kind: BatchKind::Delta,
        ..batches[0].clone()
    });
    validate_batches(0, batches).unwrap();
    batches[1].format = Some("format-2".into());
    assert!(validate_batches(0, batches).is_err());
    batches[1].schema_version = Some(2);
    validate_batches(0, batches).unwrap();
    assert_eq!(Stage::Delivery(2).name(), "_tq_delivery_2");
}

#[test]
fn only_a_source_can_own_required_non_key_version_and_arrival_slots() {
    let (plan, _) = facts(ingest());
    let changes: &[fn(&mut Definition)] = &[
        |d| {
            d.mode = Mode::Full;
            d.input = None;
        },
        |d| d.key.push("REV".into()),
        |d| d.key.push("ARRIVAL".into()),
        |d| {
            d.key.clear();
            d.single_row = Some(SingleRow::Required);
        },
        |d| d.slots[1].nullable = true,
        |d| d.slots[0].nullable = true,
        |d| d.slots[2].ty = "time".into(),
        |d| d.fact.as_mut().unwrap().identity.clear(),
        |d| d.fact.as_mut().unwrap().key.clear(),
        |d| d.fact.as_mut().unwrap().key.push("ID".into()),
        |d| d.fact.as_mut().unwrap().key.push("MISSING".into()),
        |d| d.fact.as_mut().unwrap().key.push("REV".into()),
        |d| d.fact.as_mut().unwrap().key.push("ARRIVAL".into()),
        |d| d.fact.as_mut().unwrap().version = "missing".into(),
        |d| d.fact.as_mut().unwrap().properties.clear(),
        |d| {
            d.fact.as_mut().unwrap().declarations.insert(
                "missing".into(),
                FactDeclaration {
                    identity: "deal.buyer".into(),
                    reference: Some("user.id".into()),
                },
            );
        },
        |d| {
            d.fact.as_mut().unwrap().declarations.insert(
                "ID".into(),
                FactDeclaration {
                    identity: String::new(),
                    reference: None,
                },
            );
        },
        |d| {
            d.fact.as_mut().unwrap().declarations.insert(
                "ID".into(),
                FactDeclaration {
                    identity: "deal.buyer".into(),
                    reference: Some(String::new()),
                },
            );
        },
    ];
    for change in changes {
        let mut bad = plan.clone();
        change(&mut bad.definition);
        bad.seal();
        assert!(bad.validate().unwrap_err().contains("fact identity"));
    }
}

#[test]
fn a_fixed_tuple_role_is_part_of_the_row_key_and_survives_the_wire() {
    let (mut plan, _) = facts(ingest());
    let ordinary = serde_json::to_string(&plan).unwrap();
    assert!(!ordinary.contains("fixed_key_role"));
    serde_json::from_str::<RefreshPlan>(&ordinary)
        .unwrap()
        .validate()
        .unwrap();

    plan.definition.slots[0].nullable = true;
    plan.seal();
    assert!(plan.validate().is_err());
    plan.definition.fixed_key_role = Some("tenant A".into());
    plan.seal();
    // A direct scalar binding cannot claim to be a projection.
    assert!(plan.validate().is_err());
    plan.definition
        .fact
        .as_mut()
        .unwrap()
        .properties
        .remove("ID");
    plan.seal();
    let restored: RefreshPlan =
        serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
    restored.validate().unwrap();
    assert!(!restored.definition.is_scalar_key());
    assert!(restored.definition.same_row_key(&plan.definition));
    plan.definition.fixed_key_role = Some("tenant B".into());
    assert!(!restored.definition.same_row_key(&plan.definition));
    plan.definition.fixed_key_role = Some("  ".into());
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn omitted_and_stored_components_share_one_typed_history_layout() {
    let (mut plan, _) = facts(ingest());
    let d = &mut plan.definition;
    d.fact.as_mut().unwrap().properties.remove("ID");
    d.fixed_key_role = Some("tenant A".into());
    let tenant = FixedFactRole {
        index: 0,
        ty: "text".into(),
        nullable: false,
        value: KeyLiteral::Text("A".into()),
    };
    d.fact.as_mut().unwrap().fixed = Some(tenant.clone());
    plan.seal();
    let restored: RefreshPlan =
        serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
    restored.validate().unwrap();
    let a = restored.definition;
    let roles = |d: &Definition| d.fact.as_ref().unwrap().key_roles().len();
    assert_eq!(roles(&a), 2);
    assert_eq!(
        a.fact.as_ref().unwrap().key_roles().collect::<Vec<_>>(),
        [FactKeyRole::Constant(&tenant), FactKeyRole::Column("ID")]
    );
    let mut full = a.clone();
    full.fixed_key_role = None;
    full.slots.push(Slot {
        name: "TENANT".into(),
        formula: "tenant".into(),
        ty: "text".into(),
        nullable: false,
    });
    full.key.push("TENANT".into());
    let fact = full.fact.as_mut().unwrap();
    fact.fixed = None;
    fact.key.insert(0, "TENANT".into());
    assert!(full.can_transfer_fact_history(&a));
    assert!(a.can_transfer_fact_history(&full));
    assert!(!a.keeps_fact_key(&full));
    let mut b = a.clone();
    b.fixed_key_role = Some("tenant B".into());
    b.fact.as_mut().unwrap().fixed.as_mut().unwrap().value = KeyLiteral::Text("B".into());
    assert!(b.can_transfer_fact_history(&a));
    assert!(!b.keeps_fact_key(&a));
    full.fact.as_mut().unwrap().key.reverse();
    assert!(!full.can_transfer_fact_history(&a));
    for bad in [
        FixedFactRole {
            index: 2,
            ..tenant.clone()
        },
        FixedFactRole {
            value: KeyLiteral::Integer(1),
            ..tenant.clone()
        },
        FixedFactRole {
            value: KeyLiteral::Null,
            ..tenant.clone()
        },
        FixedFactRole {
            ty: "decimal".into(),
            value: KeyLiteral::Number("NaN".into()),
            ..tenant.clone()
        },
    ] {
        plan.definition.fact.as_mut().unwrap().fixed = Some(bad);
        plan.seal();
        assert!(plan.validate().unwrap_err().contains("fact identity"));
    }
}

#[test]
fn logical_identity_is_independent_of_the_trusted_row_address() {
    let (mut plan, _) = facts(followup(&[(BatchKind::Snapshot, 1, 0)]));
    plan.definition.key = vec!["CODE".into()];
    plan.definition.slots.push(Slot {
        name: "CODE".into(),
        ty: "text".into(),
        nullable: false,
        formula: "code".into(),
    });
    let state = plan.request.discovery.as_mut().unwrap();
    state.previous.as_mut().unwrap().definition = plan.definition.clone();
    schemas::direct(&mut plan);
    plan.seal();
    plan.validate().unwrap();

    let mut bad = plan.clone();
    bad.definition.fact.as_mut().unwrap().key[0] = "CODE".into();
    bad.seal();
    assert!(bad.validate().is_err());
    plan.definition.slots[0].formula = "different logical key".into();
    plan.migration.backfill.push("ID".into());
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn reset_can_rename_a_fact_key_but_cannot_reinterpret_its_history() {
    let (mut plan, prior) = facts(ingest());
    let state = plan.request.discovery.as_mut().unwrap();
    state.previous = Some(prior.clone());
    state.now = prior.completed_at;
    state.intervals[0].to.address = address("raw2");
    plan.reads[0] = address("raw2");
    plan.definition.input = Some(address("raw2"));
    plan.action = Action::Reset;
    plan.request.reset = true;
    plan.definition.key[0] = "DEAL_ID".into();
    plan.definition.slots[0].name = "DEAL_ID".into();
    let fact = plan.definition.fact.as_mut().unwrap();
    fact.key[0] = "DEAL_ID".into();
    let id = fact.properties.remove("ID").unwrap();
    fact.properties.insert("DEAL_ID".into(), id);
    schemas::direct(&mut plan);
    plan.seal();
    plan.validate().unwrap();
    assert!(plan.definition.can_transfer_fact_history(&prior.definition));
    let mut longer = plan.definition.clone();
    longer.fact.as_mut().unwrap().key.push("OTHER".into());
    assert!(!longer.can_transfer_fact_history(&prior.definition));
    let mut nullable = plan.definition.clone();
    nullable.slots[0].nullable = true;
    assert!(!nullable.can_transfer_fact_history(&prior.definition));
    plan.definition.slots[0].ty = "text".into();
    schemas::direct(&mut plan);
    plan.seal();
    assert!(plan.validate().unwrap_err().contains("key layout"));
    plan.definition.fact.as_mut().unwrap().identity = "NewDeal".into();
    plan.seal();
    plan.validate().unwrap();
    assert!(!plan.definition.can_transfer_fact_history(&prior.definition));
    plan.migration.copies.insert("DEAL_ID".into(), "ID".into());
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn added_source_copies_require_a_pinned_unchanged_equation() {
    let (mut plan, _) = facts(followup(&[(BatchKind::Delta, 1, 0)]));
    let mut copy = plan.definition.slots[0].clone();
    copy.name = "SECOND_ID".into();
    plan.definition.slots.push(copy);
    plan.migration.added.push("SECOND_ID".into());
    plan.migration.backfill = plan.migration.added.clone();
    schemas::direct(&mut plan);
    plan.seal();
    assert!(plan.validate().unwrap_err().contains("column copy"));
    plan.migration
        .copies
        .insert("SECOND_ID".into(), "ID".into());
    plan.seal();
    plan.validate().unwrap();

    // A row-key fingerprint can differ from the ordinary value fingerprint.
    plan.definition.slots.last_mut().unwrap().formula = "ordinary id".into();
    let properties = &mut plan.definition.fact.as_mut().unwrap().properties;
    properties.insert("SECOND_ID".into(), "id".into());
    plan.seal();
    plan.validate().unwrap();
    // The logical key may select a newly stored duplicate in the same role.
    plan.definition.fact.as_mut().unwrap().key[0] = "SECOND_ID".into();
    plan.seal();
    plan.validate().unwrap();
    let mut forged = plan.clone();
    forged
        .migration
        .copies
        .insert("SECOND_ID".into(), "REV".into());
    forged.seal();
    assert!(forged.validate().is_err());
    plan.definition.fact.as_mut().unwrap().key[0] = "ID".into();
    plan.definition.slots.last_mut().unwrap().nullable = true;
    plan.seal();
    assert!(plan.validate().unwrap_err().contains("separate migration"));
}

#[test]
fn logical_key_can_move_to_an_exact_filtered_copy_with_a_separate_row_address() {
    let (mut plan, _) = facts(followup(&[(BatchKind::Delta, 1, 0)]));
    let d = &mut plan.definition;
    d.key[0] = "CODE".into();
    d.slots.push(Slot {
        name: "CODE".into(),
        formula: "code".into(),
        ty: "text".into(),
        nullable: false,
    });
    let old = d.clone();
    plan.request
        .discovery
        .as_mut()
        .unwrap()
        .previous
        .as_mut()
        .unwrap()
        .definition = old.clone();
    let fact = d.fact.as_mut().unwrap();
    fact.key[0] = "A".into();
    fact.properties.insert("A".into(), "id".into());
    d.slots.push(Slot {
        name: "A".into(),
        formula: "filtered.id".into(),
        ..d.slots[0].clone()
    });
    assert!(d.keeps_fact_key(&old));
    plan.migration.added.push("A".into());
    plan.migration.backfill.push("A".into());
    plan.migration.copies.insert("A".into(), "ID".into());
    schemas::versioned(&mut plan, &[2]);
    plan.seal();
    plan.validate().unwrap();

    // Neither an unrelated declaration nor a changed retained predicate
    // can supply the old role, even with its former identity fingerprint.
    let d = &mut plan.definition;
    d.fact
        .as_mut()
        .unwrap()
        .properties
        .insert("A".into(), "other".into());
    assert!(!d.keeps_fact_key(&old));
    d.fact
        .as_mut()
        .unwrap()
        .properties
        .insert("A".into(), "id".into());
    d.slots[0].formula = "id with changed predicate".into();
    assert!(!d.keeps_fact_key(&old));
}

#[test]
fn nullable_duplicate_cannot_silently_discard_accepted_values() {
    let mut plan = changed_predicate(&[]);
    let d = &mut plan.definition;
    let mut duplicate = d.slots.last().unwrap().clone();
    duplicate.name = "SECOND_DISCOUNT".into();
    let properties = &mut d.fact.as_mut().unwrap().properties;
    properties.insert(duplicate.name.clone(), "discount".into());
    let state = plan.request.discovery.as_mut().unwrap();
    let old = &mut state.previous.as_mut().unwrap().definition;
    assert!(d.copy_source(old, &duplicate).is_err());
    old.slots.last_mut().unwrap().formula = duplicate.formula.clone();
    assert_eq!(
        d.copy_source(old, &duplicate).unwrap().unwrap().name,
        "DISCOUNT"
    );
}

#[test]
fn verify_and_ingest_cannot_replace_or_acquire_a_first_arrival_history() {
    let (mut plan, mut receipt) = facts(followup(&[]));
    plan.action = Action::Verify;
    receipt.publication = receipt.predecessor.clone().unwrap();
    plan.seal();
    receipt.plan_id = plan.plan_id.clone();
    plan.accept(&receipt).unwrap();
    receipt.definition.fact = None;
    assert!(plan.accept(&receipt).is_err());

    for action in [Action::Verify, Action::Ingest] {
        let mut bad = plan.clone();
        bad.action = action;
        bad.definition.fact.as_mut().unwrap().identity.push('x');
        bad.seal();
        assert!(bad.validate().is_err());
        bad.definition.fact = None;
        bad.seal();
        assert!(bad.validate().is_err());
    }
    let (mut plan, _) = facts(followup(&[(BatchKind::Snapshot, 1, 0)]));
    plan.request
        .discovery
        .as_mut()
        .unwrap()
        .previous
        .as_mut()
        .unwrap()
        .definition
        .fact = None;
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn new_nullable_property_can_have_transition_rules_at_the_format_boundary() {
    let (mut plan, _) = facts(followup(&[(BatchKind::Delta, 1, 0)]));
    // Two accepted deliveries, followed by the first decimal slot. The
    // adapter has pinned an explicit new format for the third delivery.
    let d = plan.request.discovery.as_mut().unwrap();
    d.previous.as_mut().unwrap().positions[0].version = 2;
    let input = &mut d.intervals[0];
    input.from.as_mut().unwrap().version = 2;
    input.to.version = 3;
    input.batches[0].batch_id = 3;
    plan.jobs[1].role = JobRole::Patch { batch: Some(3) };
    plan.definition.refresh_semantics = Some(RefreshSemantics::V2);
    plan.definition.contract = "mutable DISCOUNT".into();
    plan.definition.slots.push(Slot {
        name: "DISCOUNT".into(),
        formula: "discount when rev >= 2".into(),
        nullable: true,
        ty: "decimal".into(),
    });
    plan.definition
        .fact
        .as_mut()
        .unwrap()
        .properties
        .insert("DISCOUNT".into(), "discount".into());
    plan.migration.added.push("DISCOUNT".into());
    plan.migration.backfill = plan.migration.added.clone();
    schemas::versioned(&mut plan, &[2]);
    plan.seal();
    plan.validate().unwrap();
    let mut numeric = plan.clone();
    numeric.definition.slots[0].ty = "decimal".into();
    let d = numeric.request.discovery.as_mut().unwrap();
    d.previous.as_mut().unwrap().definition.slots[0].ty = "decimal".into();
    schemas::versioned(&mut numeric, &[2]);
    numeric.seal();
    assert!(numeric.validate().is_err());
    plan.migration.transitions = true;
    plan.seal();
    assert!(plan.validate().is_err());
    plan.migration.transitions = false;
    plan.migration.added.clear();
    plan.seal();
    assert!(plan.validate().is_err());
}

fn changed_predicate(batches: &[(BatchKind, u64, u64)]) -> RefreshPlan {
    let (mut plan, _) = facts(followup(batches));
    let d = &mut plan.definition;
    d.slots.push(Slot {
        name: "DISCOUNT".into(),
        formula: "discount when rev >= 3".into(),
        nullable: true,
        ty: "decimal".into(),
    });
    d.fact
        .as_mut()
        .unwrap()
        .properties
        .insert("DISCOUNT".into(), "discount".into());
    let state = plan.request.discovery.as_mut().unwrap();
    state.previous.as_mut().unwrap().definition = d.clone();
    d.slots.last_mut().unwrap().formula = "discount when rev >= 2".into();
    plan.migration.backfill.push("DISCOUNT".into());
    schemas::direct(&mut plan);
    plan.seal();
    plan
}

#[test]
fn new_predicate_cannot_apply_to_pending_deltas_even_with_a_later_snapshot() {
    let snapshot = (BatchKind::Snapshot, 1, 0);
    let delta = (BatchKind::Delta, 1, 0);
    changed_predicate(&[snapshot, delta]).validate().unwrap();
    let mut plan = changed_predicate(&[delta, snapshot]);
    assert!(plan.validate().unwrap_err().contains("leading snapshot"));
    let input = &mut plan.request.discovery.as_mut().unwrap().intervals[0];
    input.breaking = true;
    input.batches[0].breaking = true;
    plan.seal();
    assert!(plan.validate().unwrap_err().contains("leading snapshot"));
}

#[test]
fn changed_predicate_requires_evidence_even_without_new_deliveries() {
    let mut plan = changed_predicate(&[]);
    assert!(plan.validate().is_err());
    plan.jobs.push(Job {
        id: "validate".into(),
        role: JobRole::Check,
        sql: "SELECT 1 WHERE FALSE".into(),
    });
    plan.seal();
    plan.validate().unwrap();
    let contract = plan.definition.fact.as_mut().unwrap();
    contract
        .properties
        .insert("DISCOUNT".into(), "different property".into());
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn release_checks_the_first_arrival_owner_across_independent_heads() {
    let (_, first) = facts(ingest());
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
    assert!(request.accept(&snapshot).unwrap_err().contains("ownership"));
    snapshot.heads[1].definition.fact.as_mut().unwrap().identity = "Other(id)".into();
    snapshot.publications[1].definition = snapshot.heads[1].definition.clone();
    request.accept(&snapshot).unwrap();
}

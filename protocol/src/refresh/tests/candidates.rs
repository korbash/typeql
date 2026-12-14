use super::*;

// The documented patch has one insertion, one removal and two updates
// among the three surviving keys. The candidate sets overlap.
fn buyers() -> (RefreshPlan, RefreshReceipt) {
    let (mut plan, mut receipt) = followup(&[(BatchKind::Delta, 0, 0)]);
    plan.action = Action::Incremental;
    plan.mode = Mode::Incremental;
    plan.definition.input = None;
    plan.definition.mode = Mode::Incremental;
    for name in ["DEALS", "TOTAL"] {
        plan.definition.slots.push(Slot {
            name: name.into(),
            formula: name.into(),
            ..plan.definition.slots[0].clone()
        });
    }
    let d = plan.request.discovery.as_mut().unwrap();
    d.intervals[0].batches.clear();
    let previous = d.previous.as_mut().unwrap();
    previous.definition = plan.definition.clone();
    previous.counters = Counters {
        inserted: 4,
        written: 4,
        rows_after: 4,
        ..Default::default()
    };
    plan.jobs.clear();
    receipt.results.clear();
    for (role, rows) in [
        (JobRole::Candidates { slot: None }, 3),
        (
            JobRole::Candidates {
                slot: Some("DEALS".into()),
            },
            3,
        ),
        (
            JobRole::Candidates {
                slot: Some("TOTAL".into()),
            },
            5,
        ),
        (JobRole::Patch { batch: None }, 4),
    ] {
        let id = plan.jobs.len().to_string();
        plan.jobs.push(Job {
            id: id.clone(),
            role,
            sql: "SELECT 1".into(),
        });
        receipt.results.push(JobResult {
            id,
            rows,
            duration_us: None,
        });
    }
    receipt.counters = Counters {
        inserted: 1,
        deleted: 1,
        updated: 2,
        written: 3,
        rows_before: 4,
        rows_after: 4,
        ..Default::default()
    };
    bind(&mut plan, &mut receipt);
    (plan, receipt)
}

fn bind(plan: &mut RefreshPlan, receipt: &mut RefreshReceipt) {
    plan.seal();
    plan.validate().unwrap();
    receipt.plan_id = plan.plan_id.clone();
    receipt.definition = plan.definition.clone();
}

fn report(plan: &RefreshPlan, receipt: &RefreshReceipt, rows: [u64; 3]) -> bool {
    let mut r = receipt.clone();
    for (result, count) in r.results.iter_mut().zip(rows) {
        result.rows = count;
    }
    plan.accept(&r).is_ok()
}

#[test]
fn each_stage_covers_membership_and_slots_together_cover_updates() {
    let (p, r) = buyers();
    p.accept(&r).unwrap();
    // Both updates may be in one slot or distributed across slots.
    for rows in [[2, 2, 4], [2, 3, 3], [5, 5, 5], [2, u64::MAX, u64::MAX]] {
        assert!(report(&p, &r, rows), "{rows:?}");
    }
    for rows in [[0, 0, 0], [1, 3, 5], [6, 3, 5], [3, 1, 5], [5, 2, 3]] {
        assert!(!report(&p, &r, rows), "{rows:?}");
    }
}

#[test]
fn migration_uses_the_union_for_membership_and_current_keys_for_backfill() {
    let (mut p, mut r) = buyers();
    p.migration.membership = true;
    p.definition.domain = "new filter".into();
    bind(&mut p, &mut r);
    // A changed definition introduces keys outside the data-only impact.
    assert!(report(&p, &r, [5, 0, 2]));
    assert!(!report(&p, &r, [4, 0, 2]));
    assert!(!report(&p, &r, [5, 0, 1]));
    p.migration.backfill.push("TOTAL".into());
    p.definition.slots[2].formula = "new total".into();
    bind(&mut p, &mut r);
    assert!(report(&p, &r, [5, 0, 4]));
    assert!(!report(&p, &r, [5, 0, 3]));
    assert!(!report(&p, &r, [5, 0, 5]));

    p.request
        .discovery
        .as_mut()
        .unwrap()
        .previous
        .as_mut()
        .unwrap()
        .definition
        .slots
        .pop();
    p.migration.added.push("TOTAL".into());
    bind(&mut p, &mut r);
    assert!(!report(&p, &r, [5, 2, 4])); // missing a physical write
    r.counters.written = 4;
    r.results[3].rows = 5;
    assert!(report(&p, &r, [5, 2, 4]));
    assert!(!report(&p, &r, [5, 1, 4])); // added slots cannot explain updates
}

#[test]
fn changing_a_filter_can_retain_only_the_same_proven_key() {
    fn prove(d: &mut Definition, formula: &str) {
        d.slots[0].formula = formula.into();
        d.key_proof = Some(KeyProof {
            identity: "Sale.id".into(),
            formula: formula.into(),
        });
    }
    fn old(plan: &mut RefreshPlan) -> &mut Definition {
        let state = plan.request.discovery.as_mut().unwrap();
        &mut state.previous.as_mut().unwrap().definition
    }

    let (mut plan, mut receipt) = buyers();
    prove(old(&mut plan), "restricted to the old filter");
    prove(&mut plan.definition, "restricted to the new filter");
    plan.definition.domain = "new filter".into();
    plan.migration.membership = true;
    bind(&mut plan, &mut receipt);
    let archive = serde_json::to_string(&plan).unwrap();
    let restored: RefreshPlan = serde_json::from_str(&archive).unwrap();
    assert!(report(&restored, &receipt, [5, 0, 2]));
    assert!(!report(&restored, &receipt, [4, 0, 2]));

    let changes: &[fn(&mut RefreshPlan)] = &[
        |p| p.migration.membership = false,
        |p| p.definition.domain = "domain".into(),
        |p| p.definition.key_proof = None,
        |p| old(p).key_proof = None,
        |p| old(p).slots[0].formula.push('x'),
        |p| p.definition.key_proof.as_mut().unwrap().formula.push('x'),
        |p| p.definition.key_proof.as_mut().unwrap().identity.push('x'),
        |p| p.definition.slots[1].formula.push('x'),
        |p| p.definition.single_row = Some(SingleRow::Optional),
        |p| p.definition.fixed_key_role = Some("tenant".into()),
        |p| p.definition.key.push("TOTAL".into()),
        |p| p.definition.slots[0].nullable = true,
    ];
    for change in changes {
        let mut bad = plan.clone();
        change(&mut bad);
        bad.seal();
        assert!(bad.validate().is_err());
    }

    // Missing historical evidence remains harmless for an unchanged equation.
    let unchanged = plan.definition.slots[0].formula.clone();
    let legacy = old(&mut plan);
    legacy.key_proof = None;
    legacy.slots[0].formula = unchanged;
    plan.seal();
    plan.validate().unwrap();

    let (mut source, _) = ingest();
    prove(&mut source.definition, "id");
    source.seal();
    assert!(source.validate().is_err());
}

#[test]
fn candidate_jobs_are_unique_complete_and_precede_the_patch() {
    let (plan, _) = buyers();
    let changes: &[fn(&mut RefreshPlan)] = &[
        |p| {
            p.jobs.remove(0);
        },
        |p| {
            p.jobs.remove(1);
        },
        |p| p.jobs[2].role = p.jobs[1].role.clone(),
        |p| {
            p.jobs[1].role = JobRole::Candidates {
                slot: Some("ID".into()),
            }
        },
        |p| p.jobs.swap(2, 3),
        |p| p.migration.backfill.push("ID".into()),
        |p| p.migration.added.push("TOTAL".into()),
        |p| p.definition.slots[1].formula.push('x'),
        |p| {
            p.action = Action::Full;
            p.request.full = true;
        },
    ];
    for change in changes {
        let mut bad = plan.clone();
        change(&mut bad);
        bad.seal();
        assert!(bad.validate().is_err());
    }
    let (mut p, _) = ingest();
    p.jobs.insert(1, plan.jobs[0].clone());
    p.seal();
    assert!(p.validate().is_err());
}

#[test]
fn a_numeric_key_can_change_representation_on_a_retained_row() {
    let (mut p, mut r) = buyers();
    p.definition.slots[0].ty = "decimal".into();
    p.request
        .discovery
        .as_mut()
        .unwrap()
        .previous
        .as_mut()
        .unwrap()
        .definition = p.definition.clone();
    bind(&mut p, &mut r);
    assert!(report(&p, &r, [4, 2, 2]));
    assert!(!report(&p, &r, [3, 2, 2]));
}

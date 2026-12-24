use super::*;

#[test]
fn binds_each_result_to_the_exact_interval_job_and_definition() {
    let (plan, receipt) = history(1);
    let mutations: &[fn(&mut RefreshReceipt)] = &[
        |r| r.version += 1,
        |r| r.scope.policy = "other".into(),
        |r| r.definition.slots[0].formula = "changed".into(),
        |r| r.publication.version += 1,
        |r| r.predecessor = Some(r.publication.clone()),
        |r| r.positions[0].generation = "foreign".into(),
        |r| r.ancestors.push(position("other", 7)),
        |r| r.breaking = false,
        |r| r.completed_at = 54,
        |r| r.results[0].rows = 0,
        |r| r.results[1].rows = 1,
        |r| r.results.last_mut().unwrap().rows = 0,
        |r| r.results.last_mut().unwrap().id = "validate".into(),
        |r| r.results.clear(),
        |r| r.counters.operations = 0,
        |r| r.counters.rows_after = 2,
        |r| r.counters.deleted = u64::MAX,
        |r| r.counters.inserted = u64::MAX,
        |r| r.counters.written = 0,
        |r| r.history = None,
    ];
    for (i, change) in mutations.iter().enumerate() {
        let mut bad = receipt.clone();
        change(&mut bad);
        assert!(plan.accept(&bad).is_err(), "mutation {i}");
    }
}

#[test]
fn rejects_stale_pins_gaps_unverified_patches_and_unscoped_requests() {
    let (plan, receipt) = history(1);
    let mut p = plan.clone();
    p.request.discovery.as_mut().unwrap().pin = "another-cut".into();
    assert!(p.validate().is_err());
    p.seal();
    assert!(p.accept(&receipt).is_err());
    let mutations: &[fn(&mut RefreshPlan)] = &[
        |p| p.request.scope = None,
        |p| {
            p.request.discovery.as_mut().unwrap().intervals[0]
                .to
                .version = 2
        },
        |p| {
            p.request.discovery.as_mut().unwrap().intervals[0].batches[0]
                .fingerprint
                .clear()
        },
        |p| {
            p.request
                .discovery
                .as_mut()
                .unwrap()
                .capabilities
                .transactions = false
        },
        |p| {
            p.request
                .discovery
                .as_mut()
                .unwrap()
                .capabilities
                .pinned_reads = false
        },
        |p| p.jobs.swap(0, 1),
        |p| p.jobs.last_mut().unwrap().role = JobRole::Patch { batch: Some(2) },
        |p| p.jobs.last_mut().unwrap().id = "validate".into(),
    ];
    for (i, change) in mutations.iter().enumerate() {
        let mut bad = plan.clone();
        change(&mut bad);
        bad.seal();
        assert!(bad.validate().is_err(), "mutation {i}");
    }
}

#[test]
fn the_first_delivery_neither_loses_nor_invents_rows() {
    let (plan, receipt) = history(1);
    for rows in [0, 2] {
        let mut bad = receipt.clone();
        bad.counters.inserted = rows;
        bad.counters.written = rows;
        bad.counters.rows_after = rows;
        bad.results.last_mut().unwrap().rows = rows;
        assert!(plan.accept(&bad).is_err());
    }
}

#[test]
fn verification_may_advance_only_completion_time() {
    let (mut plan, mut receipt) = continued(vec![]);
    plan.action = Action::Verify;
    plan.seal();
    receipt.history = plan.history_evidence().unwrap();
    receipt.plan_id = plan.plan_id.clone();
    receipt.publication = receipt.predecessor.clone().unwrap();
    plan.accept(&receipt).unwrap();
    receipt.completed_at += 1;
    plan.accept(&receipt).unwrap();
    receipt.publication.version += 1;
    assert!(plan.accept(&receipt).is_err());
    let mut changed = plan.clone();
    changed.jobs.push(Job {
        id: "extra".into(),
        role: JobRole::Check,
        sql: "SELECT 1 WHERE FALSE".into(),
    });
    changed.seal();
    assert!(changed.validate().is_err());
}

#[test]
fn reset_requires_an_explicit_new_source_and_a_fresh_publication_generation() {
    let (mut plan, mut receipt) = history(1);
    let prior = receipt.clone();
    plan.request.reset = true;
    plan.action = Action::Reset;
    plan.reads[0] = address("raw_v2");
    plan.definition.input = Some(address("raw_v2"));
    let d = plan.request.discovery.as_mut().unwrap();
    d.now = 57;
    d.previous = Some(prior.clone());
    d.intervals[0].to.address = address("raw_v2");
    receipt.positions[0].address = address("raw_v2");
    receipt.definition = plan.definition.clone();
    receipt.completed_at = 58;
    receipt.predecessor = Some(prior.publication.clone());
    refresh(&mut plan);
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    receipt.counters.rows_before = 1;
    receipt.counters.rows_after = 2;
    assert!(plan.accept(&receipt).is_err());
    receipt.publication.generation = "generation-b".into();
    plan.accept(&receipt).unwrap();
    receipt.results.last_mut().unwrap().rows = 2;
    assert!(plan.accept(&receipt).is_err());
    plan.request.reset = false;
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn discovery_refusals_are_scoped_to_a_derived_plan_and_its_scope() {
    let (mut plan, receipt) = ingest();
    plan.request.discovery = None;
    plan.jobs.clear();
    plan.diagnostics
        .push("refresh: using managed intermediates".into());
    plan.read_strategy = ReadStrategy::Managed;
    plan.seal();
    assert!(plan.validate().is_err()); // ingestion cannot choose intermediates
    plan.definition.input = None;
    plan.definition.history = None;
    plan.definition.mode = Mode::Full;
    plan.mode = Mode::Full;
    plan.action = Action::Full;
    plan.check_reads.clear();
    plan.diagnostics.clear();
    plan.seal();
    let scope = receipt.scope;
    let issue = InputIssue::InconsistentLineage;
    plan.accept_unavailable(&plan.plan_id, &scope, issue)
        .unwrap();
    assert!(plan.accept_unavailable("another", &scope, issue).is_err());
    let mut other = scope.clone();
    other.role.push('x');
    assert!(plan
        .accept_unavailable(&plan.plan_id, &other, issue)
        .is_err());
    assert!(plan
        .accept_unavailable(&plan.plan_id, &scope, InputIssue::StaleEquations)
        .is_err());
    plan.input_issue = Some(InputIssue::StaleDefinition);
    plan.seal();
    assert!(plan.validate().is_err());
    plan.input_issue = None;
    plan.read_strategy = ReadStrategy::BaseOnly;
    plan.diagnostics
        .push("refresh: using managed intermediates".into());
    plan.seal();
    assert!(plan
        .accept_unavailable(&plan.plan_id, &scope, issue)
        .is_err());
}

#[test]
fn a_fixed_tuple_role_is_part_of_the_row_key_and_survives_the_wire() {
    let (mut plan, _) = continued(vec![]);
    plan.definition.input = None;
    plan.definition.history = None;
    plan.definition.mode = Mode::Incremental;
    plan.mode = Mode::Incremental;
    plan.action = Action::Incremental;
    plan.version = VERSION;
    plan.request.discovery = None;
    plan.seal();
    let ordinary = serde_json::to_string(&plan).unwrap();
    assert!(!ordinary.contains("fixed_key_role"));
    let wire = |p: &RefreshPlan| -> RefreshPlan {
        serde_json::from_str(&serde_json::to_string(p).unwrap()).unwrap()
    };
    assert!(plan.definition.is_scalar_key() || plan.definition.key.len() != 1);
    plan.definition.key.truncate(1);
    plan.definition.fixed_key_role = Some("tenant A".into());
    plan.seal();
    let restored = wire(&plan);
    assert_eq!(
        restored.definition.fixed_key_role,
        plan.definition.fixed_key_role
    );
    assert!(!restored.definition.is_scalar_key());
    assert!(restored.definition.same_row_key(&plan.definition));
    plan.definition.fixed_key_role = Some("tenant B".into());
    assert!(!restored.definition.same_row_key(&plan.definition));
    plan.definition.fixed_key_role = Some("  ".into());
    plan.seal();
    assert!(plan.validate().is_err());
}

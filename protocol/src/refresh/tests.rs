use super::*;

fn address(name: &str) -> Address {
    Address {
        database: "dwh".into(),
        table: name.into(),
    }
}

fn position(name: &str, version: u64) -> Position {
    Position {
        address: address(name),
        generation: "generation-a".into(),
        version,
    }
}

fn ingest() -> (RefreshPlan, RefreshReceipt) {
    let scope = AccessScope {
        connection: "consumer".into(),
        role: "reader".into(),
        policy: "all".into(),
    };
    let definition = Definition {
        target: "dwh.Deals".into(),
        address: address("Deals"),
        key: vec!["ID".into()],
        domain: "domain".into(),
        slots: vec![Slot {
            name: "ID".into(),
            ty: "Integer".into(),
            nullable: false,
            formula: "id".into(),
        }],
        contract: "contract".into(),
        input: Some(address("raw")),
        mode: Mode::Ingest,
        every: None,
        max_lag: None,
    };
    let mut plan = RefreshPlan {
        version: VERSION,
        plan_id: String::new(),
        compiler: "engine".into(),
        request: RefreshRequest {
            target: definition.target.clone(),
            scope: Some(scope.clone()),
            dialect: "sqlite".into(),
            full: false,
            reset: false,
            discovery: None,
        },
        definition: definition.clone(),
        reads: vec![address("raw"), address("fk")],
        check_reads: vec![(address("fk"), definition.slots.clone())],
        check_definitions: vec![],
        read_equations: vec![],
        migration: Migration::default(),
        schedule: None,
        mode: Mode::Ingest,
        action: Action::Ingest,
        jobs: vec![],
        diagnostics: vec![],
        estimates: Estimates::default(),
    };
    plan.seal();
    let discovery = Discovery {
        version: VERSION,
        plan_id: plan.plan_id.clone(),
        scope: scope.clone(),
        capabilities: Capabilities {
            transactions: true,
            atomic_switch: false,
            pinned_reads: true,
            consistent_inputs: true,
        },
        pin: "database-snapshot".into(),
        now: 55,
        previous: None,
        intervals: vec![Interval {
            from: None,
            to: position("raw", 1),
            ancestors: vec![],
            definition: None,
            history: true,
            breaking: true,
            lag: None,
            batches: vec![Batch {
                batch_id: 1,
                kind: BatchKind::Snapshot,
                breaking: true,
                rows: 1,
                published_at: 42,
                fingerprint: "payload".into(),
            }],
        }],
    };
    plan.accept_discovery(&discovery).unwrap();
    plan.request.discovery = Some(discovery);
    plan.jobs = vec![
        Job {
            id: "validate".into(),
            role: JobRole::Check,
            sql: "SELECT 1 WHERE FALSE".into(),
        },
        Job {
            id: "apply".into(),
            role: JobRole::Patch { batch: Some(1) },
            sql: "SELECT 1".into(),
        },
    ];
    plan.seal();
    let receipt = RefreshReceipt {
        version: VERSION,
        plan_id: plan.plan_id.clone(),
        scope,
        definition,
        predecessor: None,
        read_equations: vec![],
        publication: position("Deals", 1),
        positions: vec![position("raw", 1)],
        ancestors: vec![],
        breaking: true,
        completed_at: 56,
        counters: Counters {
            operations: 1,
            inserted: 1,
            written: 1,
            rows_after: 1,
            ..Counters::default()
        },
        results: vec![
            JobResult {
                id: "validate".into(),
                rows: 0,
                duration_us: None,
            },
            JobResult {
                id: "apply".into(),
                rows: 1,
                duration_us: Some(2),
            },
        ],
    };
    plan.accept(&receipt).unwrap();
    (plan, receipt)
}

#[test]
fn rejects_stale_pins_gaps_unverified_patches_and_unscoped_requests() {
    let (plan, receipt) = ingest();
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
        |p| p.request.discovery.as_mut().unwrap().intervals[0].batches[0].kind = BatchKind::Delta,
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
        |p| p.jobs[1].role = JobRole::Patch { batch: Some(2) },
        |p| p.jobs[1].id = "validate".into(),
    ];
    for change in mutations {
        let mut bad = plan.clone();
        change(&mut bad);
        bad.seal();
        assert!(bad.validate().is_err());
    }
}

#[test]
fn binds_each_result_to_the_exact_interval_job_and_definition() {
    let (plan, receipt) = ingest();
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
        |r| r.results[0].rows = 1,
        |r| r.results[1].rows = 0,
        |r| r.results[1].id = "validate".into(),
        |r| r.results.clear(),
        |r| r.counters.operations = 0,
        |r| r.counters.rows_after = 2,
        |r| r.counters.deleted = u64::MAX,
        |r| r.counters.inserted = u64::MAX,
        |r| r.counters.written = 0,
    ];
    for change in mutations {
        let mut bad = receipt.clone();
        change(&mut bad);
        assert!(plan.accept(&bad).is_err());
    }
}

#[test]
fn verification_may_advance_only_completion_time() {
    let (mut plan, mut receipt) = ingest();
    plan.action = Action::Verify;
    plan.jobs.clear();
    let d = plan.request.discovery.as_mut().unwrap();
    d.previous = Some(receipt.clone());
    d.now = 57;
    let input = &mut d.intervals[0];
    input.from = Some(input.to.clone());
    input.batches.clear();
    input.breaking = false;
    plan.seal();
    receipt.plan_id = plan.plan_id.clone();
    receipt.completed_at = 58;
    receipt.predecessor = Some(receipt.publication.clone());
    receipt.breaking = false;
    receipt.results.clear();
    receipt.counters = Counters {
        rows_before: 1,
        rows_after: 1,
        ..Counters::default()
    };
    plan.accept(&receipt).unwrap();
    receipt.publication.version += 1;
    assert!(plan.accept(&receipt).is_err());
}

#[test]
fn rejects_disagreeing_common_ancestors_and_cycles() {
    let (mut p, _) = ingest();
    p.action = Action::Initial;
    p.mode = Mode::Full;
    p.definition.mode = Mode::Incremental;
    p.definition.input = None;
    p.jobs[1].role = JobRole::Patch { batch: None };
    p.reads.push(address("dependent"));
    let intervals = &mut p.request.discovery.as_mut().unwrap().intervals;
    intervals[0].batches.clear();
    let mut other = intervals[0].clone();
    other.to = position("dependent", 7);
    other.ancestors.push(position("raw", 1));
    intervals.push(other);
    p.seal();
    p.validate().unwrap();
    for ancestor in [position("raw", 2), position("Deals", 1)] {
        p.request.discovery.as_mut().unwrap().intervals[1].ancestors = vec![ancestor];
        p.seal();
        assert!(p.validate().is_err());
    }
}

#[test]
fn unknown_fields_and_wrong_wire_versions_do_not_roundtrip() {
    let (p, r) = ingest();
    let wire = serde_json::to_vec(&AdapterRequest::Execute(p.clone())).unwrap();
    assert_eq!(
        serde_json::from_slice::<AdapterRequest>(&wire).unwrap(),
        AdapterRequest::Execute(p)
    );
    let mut answer = serde_json::to_value(AdapterResponse::Published(r)).unwrap();
    answer["published"]["positions"][0]["row"] = serde_json::json!([1]);
    assert!(serde_json::from_value::<AdapterResponse>(answer).is_err());
}

#[test]
fn reset_requires_an_explicit_new_source_and_a_fresh_publication_generation() {
    let (mut plan, mut receipt) = ingest();
    plan.request.reset = true;
    plan.action = Action::Reset;
    let d = plan.request.discovery.as_mut().unwrap();
    d.previous = Some(receipt.clone());
    d.now = 57;
    plan.reads[0] = address("raw_v2");
    plan.definition.input = Some(address("raw_v2"));
    d.intervals[0].to.address = address("raw_v2");
    receipt.positions[0].address = address("raw_v2");
    receipt.definition = plan.definition.clone();
    receipt.completed_at = 58;
    receipt.predecessor = Some(receipt.publication.clone());
    plan.seal();
    receipt.plan_id = plan.plan_id.clone();
    assert!(plan.accept(&receipt).is_err());
    receipt.publication.generation = "generation-b".into();
    plan.accept(&receipt).unwrap();
    plan.request.reset = false;
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn an_empty_snapshot_is_explicit_and_registry_numbers_never_wrap() {
    let (p, _) = ingest();
    let mut batch = p
        .request
        .discovery
        .unwrap()
        .intervals
        .remove(0)
        .batches
        .remove(0);
    batch.rows = 0;
    assert!(validate_batches(0, &[]).is_err());
    validate_batches(0, &[batch.clone()]).unwrap();
    validate_batches(1, &[]).unwrap();
    batch.batch_id = 0;
    assert!(validate_batches(u64::MAX, &[batch]).is_err());
}

#[test]
fn receipt_rejects_replaced_read_evidence_and_expired_age() {
    let (mut plan, mut receipt) = ingest();
    receipt.read_equations.push(ReadEquation {
        address: address("raw"),
        formula: "domain".into(),
        columns: vec![],
        fingerprint: "changed".into(),
        used: true,
    });
    assert!(plan.accept(&receipt).is_err());
    plan.definition.input = None;
    plan.definition.max_lag = Some(10);
    let d = plan.request.discovery.as_mut().unwrap();
    d.intervals[0].lag = Some(8);
    let now = d.now;
    assert!(plan.check_freshness(now + 2).is_ok());
    assert!(plan.check_freshness(now + 3).is_err());
    plan.request.discovery.as_mut().unwrap().intervals[0].lag = None;
    assert!(plan.check_freshness(now).is_err());
}

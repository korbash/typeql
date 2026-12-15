use super::*;

mod candidates;
mod facts;
mod history;
mod profiles;
mod schemas;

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
        history: None,
        target: "dwh.Deals".into(),
        refresh_semantics: None,
        fact: None,
        address: address("Deals"),
        key: vec!["ID".into()],
        fixed_key_role: None,
        key_proof: None,
        single_row: None,
        domain: "domain".into(),
        slots: vec![Slot {
            name: "ID".into(),
            ty: "Integer".into(),
            nullable: false,
            formula: "id".into(),
        }],
        contract: "contract".into(),
        catalogs: Default::default(),
        input: Some(address("raw")),
        on_schema_change: SchemaPolicy::default(),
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
        read_strategy: ReadStrategy::Automatic,
        input_issue: None,
        potential_aliases: vec![],
        reads: vec![address("raw"), address("fk")],
        check_reads: vec![(address("fk"), definition.slots.clone())],
        check_definitions: vec![],
        read_equations: vec![],
        order_independent: false,
        migration: Migration::default(),
        schema_changes: vec![],
        schedule: None,
        mode: Mode::Ingest,
        action: Action::Ingest,
        jobs: vec![],
        diagnostics: vec![],
        estimates: Estimates::default(),
    };
    plan.seal();
    let discovery = Discovery {
        history: None,
        version: VERSION,
        schemas: None,
        available_through: None,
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
            publications: vec![],
            volume: None,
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
                published_at_nanos: 0,
                schema_version: None,
                format: None,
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
        history: None,
        version: VERSION,
        plan_id: plan.plan_id.clone(),
        scope,
        definition,
        predecessor: None,
        read_equations: vec![],
        order_independent: false,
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
fn legacy_plan_ids_survive_and_discovery_refusals_are_scoped() {
    let (mut plan, receipt) = ingest();
    let archived = serde_json::to_string(&plan).unwrap();
    assert!(!archived.contains("read_strategy") && !archived.contains("input_issue"));
    assert!(!archived.contains("order_independent"));
    for field in [
        "fact",
        "schema_version",
        "format",
        "published_at_nanos",
        "copies",
        "key_proof",
        "on_schema_change",
        "schemas",
        "schema_changes",
    ] {
        assert!(!archived.contains(&format!("\"{field}\"")));
    }
    let restored: RefreshPlan = serde_json::from_str(&archived).unwrap();
    restored.accept(&receipt).unwrap();

    plan.request.discovery = None;
    plan.jobs.clear();
    plan.diagnostics
        .push("refresh: using managed intermediates".into());
    plan.read_strategy = ReadStrategy::Managed;
    plan.seal();
    assert!(plan.validate().is_err()); // ingestion cannot choose intermediates
    plan.definition.input = None;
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
fn continuation_reports_the_unapplied_tail_without_advancing_positions() {
    let (mut plan, mut receipt) = ingest();
    assert_eq!(plan.continuation(), None);
    let old_wire = serde_json::to_value(&plan).unwrap();
    assert!(old_wire["request"]["discovery"]
        .get("available_through")
        .is_none());
    serde_json::from_value::<RefreshPlan>(old_wire)
        .unwrap()
        .accept(&receipt)
        .unwrap();
    plan.request.discovery.as_mut().unwrap().available_through = Some(3);
    plan.seal();
    assert_eq!(plan.continuation(), Some((1, 3)));
    assert!(plan.accept(&receipt).is_err());
    receipt.plan_id = plan.plan_id.clone();
    plan.accept(&receipt).unwrap();
    receipt.positions[0].version = 3;
    assert!(plan.accept(&receipt).is_err());
    plan.definition.every = Some(60);
    plan.seal();
    assert!(plan.validate().is_err());
    plan.definition.every = None;
    plan.request.discovery.as_mut().unwrap().available_through = Some(1);
    plan.seal();
    assert!(plan.validate().is_err());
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
fn first_snapshot_neither_loses_nor_invents_rows() {
    let (plan, receipt) = ingest();
    for rows in [0, 2] {
        let mut bad = receipt.clone();
        bad.counters.inserted = rows;
        bad.counters.written = rows;
        bad.counters.rows_after = rows;
        bad.results[1].rows = rows;
        assert!(plan.accept(&bad).is_err());
    }
}

// Continue the initial one-row publication. The default result is a net
// no-op, independently of how many intermediate states are reported.
fn followup(batches: &[(BatchKind, u64, u64)]) -> (RefreshPlan, RefreshReceipt) {
    let (mut plan, mut receipt) = ingest();
    let d = plan.request.discovery.as_mut().unwrap();
    d.now = 57;
    d.previous = Some(receipt.clone());
    let input = &mut d.intervals[0];
    input.from = Some(input.to.clone());
    input.batches.clear();
    input.breaking = false;
    receipt.breaking = false;
    receipt.completed_at = 58;
    receipt.predecessor = Some(receipt.publication.clone());
    receipt.publication.version += 1;
    receipt.counters = Counters {
        rows_before: 1,
        rows_after: 1,
        ..Counters::default()
    };
    plan.jobs.clear();
    receipt.results.clear();
    for &(kind, rows, patch) in batches {
        input.to.version += 1;
        let batch_id = input.to.version;
        input.batches.push(Batch {
            batch_id,
            kind,
            rows,
            breaking: false,
            published_at: 56,
            published_at_nanos: 0,
            schema_version: None,
            format: None,
            fingerprint: format!("batch-{batch_id}"),
        });
        receipt.counters.operations += rows;
        for (role, n) in [
            (JobRole::Check, 0),
            (
                JobRole::Patch {
                    batch: Some(batch_id),
                },
                patch,
            ),
        ] {
            let id = plan.jobs.len().to_string();
            plan.jobs.push(Job {
                id: id.clone(),
                role,
                sql: "SELECT 1".into(),
            });
            receipt.results.push(JobResult {
                id,
                rows: n,
                duration_us: None,
            });
        }
    }
    receipt.positions[0] = input.to.clone();
    plan.seal();
    receipt.plan_id = plan.plan_id.clone();
    (plan, receipt)
}

#[test]
fn executable_source_upgrade_requires_a_trustworthy_baseline() {
    let (mut plan, _) = followup(&[(BatchKind::Delta, 1, 0)]);
    let old = serde_json::to_string(&plan).unwrap();
    assert!(!old.contains("refresh_semantics"));
    serde_json::from_str::<RefreshPlan>(&old)
        .unwrap()
        .validate()
        .unwrap();

    plan.definition.slots[0].ty = "decimal".into();
    let state = plan.request.discovery.as_mut().unwrap();
    state.previous.as_mut().unwrap().definition = plan.definition.clone();
    plan.definition.refresh_semantics = Some(RefreshSemantics::V2);
    plan.seal();
    plan.validate().unwrap();

    // The same upgrade after accepting a delta is unsafe, even with
    // matching plan and receipt IDs and a contiguous next delivery.
    let state = plan.request.discovery.as_mut().unwrap();
    state.previous.as_mut().unwrap().positions[0].version = 2;
    let input = &mut state.intervals[0];
    input.from.as_mut().unwrap().version = 2;
    input.to.version = 3;
    input.batches[0].batch_id = 3;
    plan.jobs[1].role = JobRole::Patch { batch: Some(3) };
    plan.seal();
    assert!(plan.validate().is_err());
    plan.request.discovery.as_mut().unwrap().intervals[0].batches[0].kind = BatchKind::Snapshot;
    plan.seal();
    plan.validate().unwrap();
}

#[test]
fn single_batch_requires_exact_changes_and_cannot_inflate_writes() {
    let (plan, mut r) = followup(&[(BatchKind::Delta, 0, 0)]);
    plan.accept(&r).unwrap();
    r.counters.written = 1;
    assert!(plan.accept(&r).is_err());
    r.counters.inserted = 1;
    r.counters.rows_after = 2;
    r.results[1].rows = 1;
    assert!(plan.accept(&r).is_err());

    let (plan, mut r) = followup(&[(BatchKind::Delta, 2, 1)]);
    assert!(plan.accept(&r).is_err());
    r.counters.updated = 1;
    r.counters.written = 1;
    plan.accept(&r).unwrap();

    let (plan, mut r) = followup(&[(BatchKind::Snapshot, 2, 1)]);
    r.counters.updated = 1;
    r.counters.written = 1;
    assert!(plan.accept(&r).is_err());
    r.counters.updated = 0;
    r.counters.inserted = 1;
    r.counters.rows_after = 2;
    plan.accept(&r).unwrap();
}

#[test]
fn each_patch_bounds_the_next_table_even_when_changes_cancel() {
    use BatchKind::{Delta, Snapshot};
    let (plan, r) = followup(&[(Delta, 1, 1), (Snapshot, 1, 1)]);
    plan.accept(&r).unwrap();
    for batches in [
        [(Delta, 0, 1), (Snapshot, 1, 1)],
        [(Snapshot, 1, 3), (Delta, 3, 3)],
        [(Snapshot, 0, 1), (Delta, 0, 0)],
        [(Delta, 1, 1), (Snapshot, 4, 1)],
    ] {
        let (plan, r) = followup(&batches);
        assert!(plan.accept(&r).is_err(), "{batches:?}");
    }
    let (plan, r) = followup(&[(Delta, 1, 1), (Snapshot, 2, 4), (Delta, 3, 3)]);
    plan.accept(&r).unwrap();
}

#[test]
fn unchanged_rows_may_be_written_for_full_refresh_or_new_slots() {
    let (mut plan, mut r) = followup(&[(BatchKind::Delta, 0, 0)]);
    plan.action = Action::Incremental;
    plan.definition.input = None;
    plan.mode = Mode::Incremental;
    plan.definition.mode = Mode::Incremental;
    let d = plan.request.discovery.as_mut().unwrap();
    d.previous.as_mut().unwrap().definition = plan.definition.clone();
    d.intervals[0].batches.clear();
    r.definition = plan.definition.clone();
    plan.jobs[0].role = JobRole::Candidates { slot: None };
    plan.jobs[1].role = JobRole::Patch { batch: None };
    r.results[1].rows = 1;
    r.counters.written = 1;
    plan.seal();
    plan.validate().unwrap();
    r.plan_id = plan.plan_id.clone();
    assert!(plan.accept(&r).is_err());
    plan.action = Action::Full;
    plan.mode = Mode::Full;
    plan.jobs[0].role = JobRole::Check;
    plan.request.full = true;
    plan.seal();
    r.plan_id = plan.plan_id.clone();
    plan.accept(&r).unwrap();
    plan.request.full = false;
    plan.action = Action::Incremental;
    plan.mode = Mode::Incremental;
    plan.migration.added.push("NEW".into());
    plan.migration.backfill.push("NEW".into());
    plan.jobs[0].role = JobRole::Candidates { slot: None };
    plan.jobs.insert(
        1,
        Job {
            id: "new".into(),
            role: JobRole::Candidates {
                slot: Some("NEW".into()),
            },
            sql: "SELECT 1".into(),
        },
    );
    r.results.insert(
        1,
        JobResult {
            id: "new".into(),
            rows: 1,
            duration_us: None,
        },
    );
    plan.definition.slots.push(Slot {
        name: "NEW".into(),
        ..plan.definition.slots[0].clone()
    });
    r.definition = plan.definition.clone();
    plan.seal();
    r.plan_id = plan.plan_id.clone();
    plan.accept(&r).unwrap();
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
    plan.request.discovery.as_mut().unwrap().available_through = Some(2);
    plan.seal();
    assert!(
        plan.validate().is_err(),
        "an empty interval cannot be a prefix"
    );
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
    let mut dependency = p.definition.clone();
    dependency.target = "dwh.dependent".into();
    dependency.address = other.to.address.clone();
    other.definition = Some(dependency.clone());
    other.publications.push(AppliedInput {
        publication: other.to.clone(),
        definition: dependency,
        positions: other.ancestors.clone(),
        read_equations: vec![],
        order_independent: false,
    });
    intervals.push(other);
    p.seal();
    // An ordinary direct read cannot reproduce a different publication's
    // order-sensitive SQLite observation, even at the same position.
    assert!(p.validate().is_err());
    p.request.discovery.as_mut().unwrap().intervals[1].publications[0].order_independent = true;
    p.seal();
    p.validate().unwrap();
    for ancestor in [position("raw", 2), position("Deals", 1)] {
        let other = &mut p.request.discovery.as_mut().unwrap().intervals[1];
        other.ancestors = vec![ancestor];
        other.publications[0].positions = other.ancestors.clone();
        p.seal();
        assert!(p.validate().is_err());
    }
}

#[test]
fn missing_slot_history_requires_a_bound_backfill_and_an_independent_key_source() {
    let (mut plan, mut previous) = ingest();
    plan.action = Action::Incremental;
    plan.mode = Mode::Incremental;
    plan.definition.mode = Mode::Incremental;
    plan.definition.input = None;
    let mut slot = plan.definition.slots[0].clone();
    slot.name = "amount".into();
    slot.formula = "amount".into();
    plan.definition.slots.push(slot);
    previous.definition = plan.definition.clone();
    previous.positions.push(position("amounts", 1));
    plan.reads.push(address("amounts"));
    let d = plan.request.discovery.as_mut().unwrap();
    d.now = 57;
    d.previous = Some(previous);
    let key = &mut d.intervals[0];
    key.from = Some(key.to.clone());
    key.batches.clear();
    key.history = false;
    key.breaking = false;
    let mut input = key.clone();
    input.from = Some(position("amounts", 1));
    input.to = position("amounts", 2);
    input.to.generation = "changed file".into();
    d.intervals.push(input);
    plan.jobs[1].role = JobRole::Patch { batch: None };
    for (id, slot) in [("keys", None), ("slot", Some("amount".into()))] {
        plan.jobs.insert(
            1,
            Job {
                id: id.into(),
                role: JobRole::Candidates { slot },
                sql: "SELECT 1".into(),
            },
        );
    }
    plan.migration.backfill.push("amount".into());
    plan.seal();
    assert!(plan.validate().is_err());
    plan.migration
        .missing_history
        .push((address("amounts"), vec!["amount".into()]));
    plan.seal();
    plan.validate().unwrap();
    for change in [
        (|p: &mut RefreshPlan| p.migration.backfill.clear()) as fn(&mut RefreshPlan),
        |p| p.migration.missing_history[0].0 = address("raw"),
        |p| p.migration.missing_history[0].1.clear(),
        |p| {
            p.request.discovery.as_mut().unwrap().intervals[0]
                .to
                .version += 1
        },
        |p| {
            p.jobs.remove(1);
        },
    ] {
        let mut bad = plan.clone();
        change(&mut bad);
        bad.seal();
        assert!(bad.validate().is_err());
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
    receipt.results[1].rows = 2;
    assert!(plan.accept(&receipt).is_err());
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

#[test]
fn estimates_distinguish_deliveries_journals_and_unknown_groups() {
    let (mut plan, mut previous) = ingest();
    assert_eq!(Estimates::for_plan(&plan).delivery_rows, Some(1));
    plan.definition.input = None;
    plan.definition.mode = Mode::Incremental;
    plan.mode = Mode::Incremental;
    plan.action = Action::Incremental;
    plan.jobs[1].role = JobRole::Patch { batch: None };
    previous.definition = plan.definition.clone();
    let mut discovery = plan.request.discovery.take().unwrap();
    let preview = Estimates::for_plan(&plan);
    assert_eq!(preview.full_rows, None);
    assert_eq!(preview.incremental_rows, None);
    assert_eq!(preview.incremental.unwrap().group_rows, None);

    discovery.now = 60;
    discovery.previous = Some(previous);
    let i = &mut discovery.intervals[0];
    i.from = Some(i.to.clone());
    i.to.version = 2;
    i.batches.clear();
    let mut source = plan.definition.clone();
    source.address = i.to.address.clone();
    source.target = "dwh.raw".into();
    source.domain = "deals".into();
    i.publications.push(AppliedInput {
        publication: i.to.clone(),
        definition: source.clone(),
        positions: vec![],
        read_equations: vec![],
        order_independent: false,
    });
    i.definition = Some(source);
    i.volume = Some(InputVolume {
        scope: discovery.scope.clone(),
        publication: i.to.clone(),
        from: i.from.clone(),
        rows: 10_000,
        journal_rows: Some(1),
    });
    plan.request.discovery = Some(discovery);
    plan.jobs[0].role = JobRole::Candidates { slot: None };
    plan.seal();
    plan.validate().unwrap();
    let estimate = Estimates::for_plan(&plan);
    assert_eq!(estimate.full_rows, Some(10_000));
    assert_eq!(estimate.incremental_rows, Some(1));
    assert_eq!(estimate.previous_rows, Some(1));
    let full = estimate.full.unwrap();
    assert_eq!(full.compared_keys, RowRange { min: 1, max: None });
    assert_eq!(full.written_rows.max, None);
    assert_eq!(estimate.incremental.unwrap().group_rows, None);

    for mutate in [
        (|v: &mut InputVolume| v.scope.role.clear()) as fn(&mut InputVolume),
        |v| v.from = None,
        |v| v.publication.version += 1,
    ] {
        let mut bad = plan.clone();
        mutate(
            bad.request.discovery.as_mut().unwrap().intervals[0]
                .volume
                .as_mut()
                .unwrap(),
        );
        bad.seal();
        assert!(bad.validate().is_err());
    }
    plan.action = Action::FullRequired;
    plan.jobs.clear();
    plan.request.discovery.as_mut().unwrap().intervals[0].history = false;
    plan.seal();
    assert!(plan.validate().is_err());
    plan.request.discovery.as_mut().unwrap().intervals[0]
        .volume
        .as_mut()
        .unwrap()
        .journal_rows = None;
    plan.seal();
    plan.validate().unwrap();
    let estimate = Estimates::for_plan(&plan);
    assert_eq!(estimate.full_rows, Some(10_000));
    assert!(estimate.incremental.is_none());
}

// A full-required preview can lead to either a full comparison or a
// fresh-generation write. Its range must cover both.
#[test]
fn preview_does_not_require_comparing_discarded_keys() {
    let (mut plan, mut previous) = ingest();
    plan.definition.input = None;
    plan.definition.mode = Mode::Incremental;
    plan.mode = Mode::Incremental;
    plan.action = Action::FullRequired;
    plan.jobs.clear();
    previous.definition = plan.definition.clone();
    previous.counters = Counters {
        inserted: 10,
        written: 10,
        rows_after: 10,
        ..Counters::default()
    };
    let d = plan.request.discovery.as_mut().unwrap();
    d.now = 60;
    d.previous = Some(previous);
    let input = &mut d.intervals[0];
    input.from = Some(input.to.clone());
    input.to.generation = "replacement".into();
    input.batches.clear();
    input.history = false;
    input.definition = Some(Definition {
        address: input.to.address.clone(),
        target: "dwh.raw".into(),
        ..plan.definition.clone()
    });
    input.publications.push(AppliedInput {
        publication: input.to.clone(),
        definition: input.definition.clone().unwrap(),
        read_equations: vec![],
        order_independent: false,
        positions: vec![],
    });
    input.volume = Some(InputVolume {
        scope: d.scope.clone(),
        publication: input.to.clone(),
        from: input.from.clone(),
        rows: 2,
        journal_rows: None,
    });
    plan.seal();
    plan.validate().unwrap();
    let preview = Estimates::for_plan(&plan);
    assert_eq!(preview.previous_rows, Some(10));
    assert_eq!(preview.full.unwrap().compared_keys.min, 2);

    plan.request.full = true;
    plan.mode = Mode::Full;
    plan.action = Action::Reset;
    plan.jobs.push(Job {
        id: "rebuild".into(),
        role: JobRole::Patch { batch: None },
        sql: "SELECT 1".into(),
    });
    plan.seal();
    plan.validate().unwrap();
    let reset = Estimates::for_plan(&plan);
    assert_eq!(
        reset.full.unwrap().compared_keys,
        RowRange {
            min: 2,
            max: Some(2)
        }
    );
}

#[test]
fn release_shares_only_the_exact_positions_of_independently_lagging_heads() {
    let (_, old) = ingest();
    let mut current = old.clone();
    current.publication.version = 3;
    current.positions[0].version = 3;
    let derived = |name: &str, input: &RefreshReceipt| {
        let mut r = input.clone();
        r.definition.mode = Mode::Full;
        r.definition.single_row = Some(SingleRow::Required);
        r.definition.input = None;
        r.definition.target = format!("dwh.{name}");
        r.definition.address = address(name);
        r.publication = position(name, 1);
        r.positions = vec![input.publication.clone()];
        r.ancestors = input.positions.clone();
        r
    };
    let heads = vec![
        current.clone(),
        derived("Fast", &current),
        derived("Slow", &old),
    ];
    let request = ReleaseRequest {
        dialect: "sqlite".into(),
        version: VERSION,
        compiler: "engine".into(),
        build: "build".into(),
        scope: current.scope.clone(),
        targets: heads
            .iter()
            .map(|r| (r.definition.target.clone(), r.publication.address.clone()))
            .collect(),
        ordinary: Default::default(),
    };
    let snapshot = ReleaseSnapshot {
        version: VERSION,
        request_id: fingerprint(&request),
        scope: request.scope.clone(),
        pin: "pinned".into(),
        publications: std::iter::once(&old)
            .chain(&heads)
            .map(|r| AppliedInput {
                publication: r.publication.clone(),
                definition: r.definition.clone(),
                positions: r.positions.clone(),
                read_equations: r.read_equations.clone(),
                order_independent: r.order_independent,
            })
            .collect(),
        heads,
    };
    assert_eq!(request.accept(&snapshot).unwrap().len(), 4);
    let changes: &[fn(&mut ReleaseSnapshot)] = &[
        |s| {
            s.publications.remove(0);
        },
        |s| s.publications.insert(1, s.publications[0].clone()),
        |s| {
            let mut unrelated = s.publications[0].clone();
            unrelated.publication.version = 2;
            s.publications.insert(1, unrelated);
        },
        |s| s.heads[2].ancestors[0].version = 3,
        |s| s.heads[1].positions[0].version = 1,
        // Balanced counters alone do not prove the required Unit row.
        |s| s.heads[1].counters = Counters::default(),
    ];
    for change in changes {
        let mut bad = snapshot.clone();
        change(&mut bad);
        assert!(request.accept(&bad).is_err());
    }
}

#[test]
fn transitive_evidence_must_cover_the_exact_reachable_cut() {
    let (mut plan, _) = ingest();
    plan.definition.input = None;
    plan.definition.mode = Mode::Incremental;
    plan.action = Action::Initial;
    plan.mode = Mode::Full;
    plan.jobs[1].role = JobRole::Patch { batch: None };
    let i = &mut plan.request.discovery.as_mut().unwrap().intervals[0];
    i.batches.clear();
    let mut current = plan.definition.clone();
    current.address = i.to.address.clone();
    let mut middle = current.clone();
    middle.address = address("middle");
    i.definition = Some(current.clone());
    i.ancestors = vec![position("middle", 2), position("ordinary", 1)];
    i.publications = vec![
        AppliedInput {
            publication: i.to.clone(),
            definition: current,
            positions: vec![i.ancestors[0].clone()],
            read_equations: vec![],
            order_independent: false,
        },
        AppliedInput {
            publication: i.ancestors[0].clone(),
            definition: middle,
            positions: vec![i.ancestors[1].clone()],
            order_independent: false,
            read_equations: vec![ReadEquation {
                used: true,
                address: address("ordinary"),
                formula: "value".into(),
                columns: vec!["B".into()],
                fingerprint: "identity".into(),
            }],
        },
    ];
    plan.seal();
    plan.validate().unwrap();
    let changes: &[fn(&mut Interval)] = &[
        |i| i.publications.clear(),
        |i| {
            i.publications.pop();
        },
        |i| i.publications.push(i.publications[0].clone()),
        |i| i.publications[0].definition.domain = "wrong".into(),
        |i| i.publications[0].positions[0].version += 1,
        |i| i.publications[1].positions.push(i.to.clone()),
        |i| i.publications[1].read_equations[0].address = address("other"),
        |i| i.ancestors.push(position("other", 1)),
    ];
    for change in changes {
        let mut bad = plan.clone();
        change(&mut bad.request.discovery.as_mut().unwrap().intervals[0]);
        bad.seal();
        assert!(bad.validate().is_err());
    }
}

#[test]
fn empty_key_requires_proof_and_limits_every_staged_state() {
    use BatchKind::{Delta, Snapshot};
    let (mut plan, _) = ingest();
    plan.definition.key.clear();
    plan.definition.single_row = None;
    plan.seal();
    assert!(plan.validate().is_err());

    let singleton = |rule: SingleRow, keyed: bool, batches: &[(BatchKind, u64, u64)]| {
        let (mut plan, mut receipt) = followup(batches);
        if !keyed {
            plan.definition.key.clear();
        }
        plan.definition.single_row = Some(rule);
        receipt.definition = plan.definition.clone();
        let d = plan.request.discovery.as_mut().unwrap();
        d.previous.as_mut().unwrap().definition = plan.definition.clone();
        plan.jobs.push(Job {
            id: "final".into(),
            role: JobRole::Check,
            sql: "SELECT 1 WHERE FALSE".into(),
        });
        receipt.results.push(JobResult {
            id: "final".into(),
            rows: 0,
            duration_us: None,
        });
        plan.seal();
        receipt.plan_id = plan.plan_id.clone();
        (plan, receipt)
    };
    let (plan, mut r) = singleton(SingleRow::Required, false, &[(Delta, 1, 1), (Delta, 1, 1)]);
    plan.accept(&r).unwrap();
    r.counters.deleted = 1;
    r.counters.inserted = 1;
    r.counters.written = 1;
    assert!(plan.accept(&r).is_err());
    for batches in [
        [(Delta, 2, 2), (Delta, 2, 2)],
        [(Snapshot, 0, 1), (Snapshot, 1, 1)],
        [(Snapshot, 2, 1), (Snapshot, 1, 1)],
    ] {
        let (plan, receipt) = singleton(SingleRow::Required, false, &batches);
        assert!(plan.accept(&receipt).is_err(), "{batches:?}");
    }
    let (plan, receipt) = singleton(
        SingleRow::Optional,
        false,
        &[(Snapshot, 0, 1), (Snapshot, 1, 1)],
    );
    plan.accept(&receipt).unwrap();

    let (plan, mut receipt) = singleton(SingleRow::Required, true, &[(Snapshot, 1, 2)]);
    receipt.counters.deleted = 1;
    receipt.counters.inserted = 1;
    receipt.counters.written = 1;
    plan.accept(&receipt).unwrap();
    for invalid in [0, 2] {
        let (plan, receipt) = singleton(
            SingleRow::Required,
            true,
            &[(Snapshot, invalid, 1), (Snapshot, 1, 1)],
        );
        assert!(plan.accept(&receipt).is_err());
    }
}

#[test]
fn singleton_volume_counts_logical_keys_per_publication() {
    let (mut plan, _) = followup(&[(BatchKind::Delta, 2, 1)]);
    plan.definition.input = None;
    plan.definition.mode = Mode::Incremental;
    plan.definition.key.clear();
    plan.action = Action::Incremental;
    // Derived publications made before the empty-key proof was transmitted
    // are still readable. Their physical size is bounded by the empty key.
    let old = serde_json::to_value(&plan.definition).unwrap();
    assert!(old.get("single_row").is_none());
    let previous: Definition = serde_json::from_value(old).unwrap();
    assert!(previous.valid_size(0));
    assert!(!previous.valid_size(2));
    plan.definition.single_row = Some(SingleRow::Required);
    let discovery = plan.request.discovery.as_mut().unwrap();
    let input = &mut discovery.intervals[0];
    input.definition = Some(plan.definition.clone());
    let mut volume = InputVolume {
        scope: discovery.scope.clone(),
        publication: input.to.clone(),
        from: input.from.clone(),
        rows: 1,
        journal_rows: Some(1),
    };
    assert!(volume.matches(input, &discovery.scope));
    volume.rows = 0;
    assert!(!volume.matches(input, &discovery.scope));
    volume.rows = 1;
    volume.journal_rows = Some(2);
    assert!(!volume.matches(input, &discovery.scope));
    let full = Estimates::for_plan(&plan).full.unwrap();
    assert_eq!(
        full.compared_keys,
        RowRange {
            min: 1,
            max: Some(1)
        }
    );
    assert_eq!(full.written_rows, full.compared_keys);
}

#[test]
fn ordinary_scan_order_is_shared_only_by_one_observation() {
    let (plan, _) = ingest();
    let mut d = plan.request.discovery.unwrap();
    let mut ordinary = d.intervals.pop().unwrap();
    ordinary.batches.clear();
    ordinary.history = false;
    let reader = |name: &str, stable: bool| {
        let mut i = ordinary.clone();
        i.to = position(name, 1);
        let mut definition = plan.definition.clone();
        definition.address = i.to.address.clone();
        definition.mode = Mode::Full;
        definition.input = None;
        i.definition = Some(definition.clone());
        i.ancestors = vec![ordinary.to.clone()];
        i.publications = vec![AppliedInput {
            publication: i.to.clone(),
            definition,
            positions: i.ancestors.clone(),
            read_equations: vec![],
            order_independent: stable,
        }];
        i
    };
    let m = reader("M", false);
    let n = reader("N", false);
    let stable = reader("N", true);
    let accepts = |inputs: &[Interval]| {
        Lineage::new(SchemaProfile::Sqlite).compatible(&address("T"), inputs, None)
    };
    assert!(accepts(std::slice::from_ref(&m)));
    assert!(!accepts(&[m.clone(), ordinary.clone()]));
    assert!(accepts(&[stable.clone(), ordinary.clone()]));
    assert!(Lineage::new(SchemaProfile::Snowflake).compatible(
        &address("T"),
        &[m.clone(), n.clone()],
        None
    ));
    assert!(!accepts(&[m.clone(), n]));
    assert!(accepts(&[m.clone(), stable.clone()]));

    // A differently cased alias has no independent SQLite snapshot, even
    // when the original reader did not observe the input order.
    let mut alias = ordinary.clone();
    alias.to.address.table.make_ascii_uppercase();
    assert!(!accepts(&[stable.clone(), alias.clone()]));
    let mut other = m.clone();
    other.ancestors[0] = alias.to.clone();
    other.publications[0].positions[0] = alias.to;
    assert!(!accepts(&[stable, other]));
    let mut managed_alias = ordinary.clone();
    managed_alias.to.address = address("m");
    assert!(!accepts(&[m.clone(), managed_alias]));
    assert!(!Lineage::new(SchemaProfile::Sqlite).compatible(
        &address("RAW"),
        std::slice::from_ref(&m),
        None
    ));

    // Two distinct parents may use exactly the same observation of U.
    let via_m = |name: &str| {
        let mut i = reader(name, false);
        i.publications[0].positions = vec![m.to.clone()];
        i.ancestors.push(m.to.clone());
        i.publications.extend(m.publications.clone());
        i
    };
    assert!(accepts(&[via_m("Left"), via_m("Right")]));

    // A verification report can combine several individually valid
    // endpoints. Apply the same rule across the whole destination cut.
    let mut counters = Lineage::new(SchemaProfile::Sqlite);
    let (_, mut receipt) = ingest();
    receipt.definition = m.definition.clone().unwrap();
    receipt.publication = m.to.clone();
    receipt.positions = vec![ordinary.to.clone()];
    let direct = std::slice::from_ref(&ordinary);
    assert!(counters.compatible(&receipt.publication.address, direct, Some(&receipt)));
    assert!(counters.compatible(&address("T"), &[via_m("Left")], None));
    receipt.publication = position("N", 1);
    assert!(!counters.compatible(&receipt.publication.address, direct, Some(&receipt)));
}

#[test]
fn release_requires_evidence_for_shared_ordinary_reads() {
    let (_, mut m) = ingest();
    m.definition.mode = Mode::Full;
    m.definition.input = None;
    m.definition.target = "dwh.M".into();
    m.definition.address = address("M");
    m.publication = position("M", 1);
    let mut t = m.clone();
    t.definition.target = "dwh.T".into();
    t.definition.address = address("T");
    t.publication = position("T", 1);
    t.positions.push(m.publication.clone());
    let request = ReleaseRequest {
        dialect: "sqlite".into(),
        version: VERSION,
        compiler: "engine".into(),
        build: "build".into(),
        scope: m.scope.clone(),
        targets: [&m, &t]
            .into_iter()
            .map(|r| (r.definition.target.clone(), r.publication.address.clone()))
            .collect(),
        ordinary: [address("raw")].into(),
    };
    let mut snapshot = ReleaseSnapshot {
        version: VERSION,
        request_id: fingerprint(&request),
        scope: request.scope.clone(),
        pin: "pinned".into(),
        publications: [&m, &t]
            .into_iter()
            .map(|r| AppliedInput {
                publication: r.publication.clone(),
                definition: r.definition.clone(),
                positions: r.positions.clone(),
                read_equations: vec![],
                order_independent: false,
            })
            .collect(),
        heads: vec![m, t],
    };
    assert!(request.accept(&snapshot).is_err());
    // Changing only the verification head cannot certify the writing run.
    snapshot.heads[0].order_independent = true;
    assert!(request.accept(&snapshot).is_err());
    snapshot.publications[0].order_independent = true;
    request.accept(&snapshot).unwrap();
    // Disguising a managed head as an ordinary source cannot remove its proof.
    snapshot.heads[1].positions[1].address.table = "m".into();
    snapshot.publications[1].positions = snapshot.heads[1].positions.clone();
    assert!(request.accept(&snapshot).is_err());
}

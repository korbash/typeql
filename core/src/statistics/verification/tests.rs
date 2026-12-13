use super::*;
use typeql_protocol::refresh as wire;

const INPUT: &str = "fixture.deals";

fn baseline() -> FullVerification {
    let (mut manifest, mut run, _) = super::super::tests::fixture();
    let CounterSource::Observation { origin, .. } = &mut manifest.jobs[0].columns[0].source else {
        unreachable!()
    };
    *origin = Origin::FullCount;
    run.results[0].fingerprint = manifest.jobs[0].fingerprint();
    run.sources.insert(
        INPUT.into(),
        SourceEvidence {
            slice: run.slice.clone(),
            ..Default::default()
        },
    );
    FullVerification { manifest, run }
}

fn position(database: &str, version: u64) -> Position {
    Position {
        address: Address {
            database: database.into(),
            table: "deals".into(),
        },
        generation: "g1".into(),
        version,
    }
}

fn publication() -> Publication {
    let scope = wire::AccessScope {
        connection: "account".into(),
        role: "reader".into(),
        policy: "sales".into(),
    };
    let source = position("raw", 8);
    let definition = wire::Definition {
        target: INPUT.into(),
        address: position("fixture", 1).address,
        key: vec!["ID".into()],
        domain: "deal".into(),
        slots: vec![wire::Slot {
            name: "ID".into(),
            ty: "integer".into(),
            nullable: false,
            formula: "id".into(),
        }],
        contract: "rules".into(),
        input: Some(source.address.clone()),
        mode: wire::Mode::Ingest,
        every: None,
        max_lag: None,
    };
    let previous = RefreshReceipt {
        version: wire::VERSION,
        plan_id: "initial".into(),
        scope: scope.clone(),
        definition: definition.clone(),
        predecessor: None,
        publication: position("fixture", 1),
        positions: vec![position("raw", 5)],
        ancestors: vec![],
        breaking: false,
        completed_at: 10,
        counters: wire::Counters {
            inserted: 5,
            written: 5,
            rows_after: 5,
            operations: 5,
            ..Default::default()
        },
        results: vec![],
    };
    let mut jobs = vec![];
    let mut batches = vec![];
    for (batch_id, kind, breaking, rows) in [
        (6, wire::BatchKind::Delta, false, 7),
        (7, wire::BatchKind::Snapshot, false, 4),
        (8, wire::BatchKind::Delta, true, 1),
    ] {
        batches.push(wire::Batch {
            batch_id,
            kind,
            breaking,
            rows,
            published_at: 11,
            fingerprint: format!("batch-{batch_id}"),
        });
        for role in [
            wire::JobRole::Check,
            wire::JobRole::Patch {
                batch: Some(batch_id),
            },
        ] {
            jobs.push(wire::Job {
                id: format!("job-{}", jobs.len()),
                role,
                sql: "SELECT 1".into(),
            });
        }
    }
    let discovery = wire::Discovery {
        version: wire::VERSION,
        plan_id: "static".into(),
        pin: "cut".into(),
        now: 20,
        scope: scope.clone(),
        capabilities: wire::Capabilities {
            transactions: true,
            consistent_inputs: true,
            pinned_reads: true,
            ..Default::default()
        },
        previous: Some(previous),
        intervals: vec![wire::Interval {
            from: Some(position("raw", 5)),
            to: source.clone(),
            ancestors: vec![],
            history: true,
            definition: None,
            breaking: true,
            lag: None,
            batches,
        }],
    };
    let mut plan = RefreshPlan {
        version: wire::VERSION,
        plan_id: String::new(),
        request: wire::RefreshRequest {
            target: INPUT.into(),
            scope: Some(scope.clone()),
            dialect: "sqlite".into(),
            full: false,
            reset: false,
            discovery: Some(discovery),
        },
        definition: definition.clone(),
        reads: vec![source.address.clone()],
        check_reads: vec![],
        compiler: crate::ENGINE_HASH.into(),
        migration: Default::default(),
        schedule: None,
        mode: wire::Mode::Ingest,
        action: wire::Action::Ingest,
        jobs,
        diagnostics: vec![],
        estimates: Default::default(),
    };
    plan.seal();
    let receipt = RefreshReceipt {
        version: wire::VERSION,
        plan_id: plan.plan_id.clone(),
        scope,
        definition,
        predecessor: Some(position("fixture", 1)),
        publication: position("fixture", 2),
        positions: vec![source],
        ancestors: vec![],
        breaking: true,
        completed_at: 25,
        counters: wire::Counters {
            operations: 12,
            inserted: 1,
            deleted: 2,
            updated: 1,
            written: 2,
            rows_before: 5,
            rows_after: 4,
            duration_ms: 3,
        },
        results: plan
            .jobs
            .iter()
            .map(|job| wire::JobResult {
                id: job.id.clone(),
                rows: match job.role {
                    wire::JobRole::Patch { batch: Some(6) } => 2,
                    wire::JobRole::Patch { .. } => 1,
                    _ => 0,
                },
                duration_us: None,
            })
            .collect(),
    };
    plan.accept(&receipt).unwrap();
    Publication { plan, receipt }
}

fn verified(entries: Vec<Publication>, visible: bool) -> Result<publications::Counters> {
    let baseline = baseline();
    let chain = Chain::start(baseline.manifest.clone(), &baseline, 150)?;
    let interval = VerificationInterval {
        from: "42".into(),
        to: "43".into(),
        scope: baseline.run.scope.clone(),
        inputs: Default::default(),
    };
    let mut counters = publications::Counters::default();
    let publications = Publications {
        from: position("fixture", 1),
        to: position("fixture", 2),
        same_visibility: visible,
        entries,
    };
    counters.verify(INPUT, &publications, &chain, &interval)?;
    Ok(counters)
}

#[test]
fn retry_and_operations_cannot_inflate_physical_or_create_logical_counts() -> Result<()> {
    let mut counters = verified(vec![publication(), publication()], true)?;
    assert_eq!(
        counters
            .transitions
            .iter()
            .map(|t| t.checked)
            .collect::<Vec<_>>(),
        [
            TransitionCheck::AllSteps,
            TransitionCheck::Reachability,
            TransitionCheck::Breaking
        ]
    );
    let baseline = baseline();
    let mut current = baseline.manifest.clone();
    current.slice = Some("43".into());
    current.jobs[0]
        .columns
        .retain(|c| matches!(c.source, CounterSource::Violations { .. }));
    let scoped = BTreeSet::from(["summary".into()]);
    counters.plan_counts(&baseline.manifest, &mut current, &scoped)?;
    assert_eq!(current.jobs.len(), 2);
    let mut completed = baseline.run.clone();
    completed.slice = current.slice.clone();
    completed.sources.get_mut(INPUT).unwrap().slice = completed.slice.clone();
    for (result, job) in completed.results.iter_mut().zip(&current.jobs) {
        result.slice = completed.slice.clone();
        result.fingerprint = job.fingerprint();
        result.outcome = Outcome::Summary {
            columns: job.columns.iter().map(|c| c.column.clone()).collect(),
            rows: vec![vec![Datum::Integer(0); job.columns.len()]],
        };
    }
    current.version = VERIFICATION_VERSION;
    completed.version = VERIFICATION_VERSION;
    let context = AcceptanceContext {
        scope: current.scope.clone(),
        slice: current.slice.clone(),
        now: 150,
        max_age: None,
    };
    assert_eq!(
        current.accept(&completed, &context).rejection,
        Some(Rejection::Version)
    );
    counters.check_slice(&completed)?;
    let report = accepted(
        &current,
        &completed,
        150,
        VERIFICATION_VERSION,
        counters.observations,
    )?;
    assert_eq!(report.observations.len(), 1);
    assert_eq!(report.observations[0].origin, Origin::ExactMetadata);
    assert_eq!(
        report.snapshot.get(&ObservationKey::Physical {
            database: "fixture".into(),
            table: "deals".into()
        }),
        Some(4)
    );

    let mut no_counter = verified(vec![publication()], false)?;
    no_counter.plan_counts(&baseline.manifest, &mut current, &scoped)?;
    assert_eq!(current.jobs.len(), 3);
    assert!(matches!(
        current.jobs[2].columns[0].source,
        CounterSource::Observation {
            key: ObservationKey::Physical { .. },
            origin: Origin::FullCount,
            ..
        }
    ));
    Ok(())
}

#[test]
fn incomplete_evidence_and_impossible_counters_are_rejected() {
    assert!(verified(vec![], true).is_err());
    let mut retry = publication();
    retry.receipt.counters.rows_after = 5;
    assert!(verified(vec![publication(), retry.clone()], true).is_err());
    assert!(verified(vec![retry], true).is_err());
    let mut gap = publication();
    gap.plan.request.discovery.as_mut().unwrap().intervals[0].history = false;
    gap.plan.seal();
    gap.receipt.plan_id = gap.plan.plan_id.clone();
    assert!(verified(vec![gap], true).is_err());
    let mut violation = publication();
    violation.receipt.results[0].rows = 1;
    assert!(verified(vec![violation], true).is_err());
}

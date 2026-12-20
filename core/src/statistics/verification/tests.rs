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
        history: Some(wire::HistoryContract {
            identity: "deals".into(),
            key: vec!["id".into()],
            revision: "revision".into(),
            version: "V".into(),
            batch_id: "B".into(),
            generation: "GEN".into(),
            branches: BTreeMap::from([(0, BTreeMap::new()), (1, BTreeMap::new())]),
            branch_formulas: BTreeMap::from([(0, BTreeMap::new()), (1, BTreeMap::new())]),
        }),
        target: INPUT.into(),
        view: false,
        refresh_semantics: None,
        address: position("fixture", 1).address,
        key: vec!["id".into(), "revision".into()],
        fixed_key_role: None,
        key_proof: None,
        on_schema_change: Default::default(),
        single_row: None,
        domain: "deal".into(),
        slots: [
            ("id", "int", false),
            ("revision", "int", false),
            ("V", "int", true),
            ("GEN", "text", false),
            ("B", "int", false),
        ]
        .into_iter()
        .map(|(name, ty, nullable)| wire::Slot {
            name: name.into(),
            ty: ty.into(),
            nullable,
            formula: name.into(),
        })
        .collect(),
        contract: "rules".into(),
        catalogs: Default::default(),
        input: Some(source.address.clone()),
        mode: wire::Mode::Ingest,
        every: None,
        max_lag: None,
    };
    let schema = wire::HistorySchema {
        version: 1,
        address: Address {
            database: "raw".into(),
            table: "part".into(),
        },
        columns: BTreeMap::from([("id".into(), "id".into())]),
        layout: ["_batch_id", "id", "revision"]
            .map(|column| {
                (
                    column.into(),
                    wire::SchemaColumn {
                        ty: "INTEGER".into(),
                        nullable: false,
                    },
                )
            })
            .into(),
    };
    let latest = BTreeMap::from([(1, schema.reference(&source.address, 1))]);
    let previous = RefreshReceipt {
        history: Some(wire::HistoryEvidence {
            version: wire::HISTORY_VERSION,
            latest: latest.clone(),
            digest: "a".repeat(64),
        }),
        read_equations: vec![],
        order_independent: false,
        version: wire::HISTORY_VERSION,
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
    let mut registry = wire::HistoryRegistry {
        previous: latest,
        formats: BTreeMap::from([(1, schema)]),
        ..Default::default()
    };
    for (batch_id, breaking, rows) in [(6, false, 7), (7, false, 4), (8, true, 1)] {
        registry.batches.push(wire::HistoryBatch {
            batch_id,
            breaking,
            published_at: 11,
            published_at_nanos: 0,
            parts: vec![wire::HistoryPart {
                version: 1,
                schema_version: 1,
                rows,
                content_hash: Some(format!("{batch_id:064x}")),
            }],
        });
        for role in std::iter::once(wire::JobRole::Check)
            .chain(wire::JobRole::PAIR_CHECKS)
            .chain([wire::JobRole::Patch {
                batch: Some(batch_id),
            }])
        {
            jobs.push(wire::Job {
                id: format!("job-{}", jobs.len()),
                role,
                sql: "SELECT 1".into(),
            });
        }
    }
    let batches = registry.summaries(&source.address).unwrap();
    let discovery = wire::Discovery {
        history: Some(registry),
        version: wire::HISTORY_VERSION,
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
            publications: vec![],
            volume: None,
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
        version: wire::HISTORY_VERSION,
        schema_changes: vec![],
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
        view_query: None,
        view_check: None,
        read_strategy: wire::ReadStrategy::Automatic,
        input_issue: None,
        potential_aliases: vec![],
        reads: vec![source.address.clone()],
        check_reads: vec![],
        read_equations: vec![],
        order_independent: false,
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
        history: plan.history_evidence().unwrap(),
        read_equations: vec![],
        order_independent: false,
        version: wire::HISTORY_VERSION,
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
            inserted: 12,
            written: 12,
            rows_before: 5,
            rows_after: 17,
            deleted: 0,
            updated: 0,
            duration_ms: 3,
        },
        results: plan
            .jobs
            .iter()
            .map(|job| wire::JobResult {
                id: job.id.clone(),
                rows: match job.role {
                    wire::JobRole::Patch { batch: Some(6) } => 7,
                    wire::JobRole::Patch { batch: Some(7) } => 4,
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
    verify_entries(&chain, entries, visible)
}

fn verify_entries(
    chain: &Chain<'_>,
    entries: Vec<Publication>,
    visible: bool,
) -> Result<publications::Counters> {
    let interval = VerificationInterval {
        from: "42".into(),
        to: "43".into(),
        scope: chain.run.scope.clone(),
        inputs: Default::default(),
    };
    let mut counters = publications::Counters::default();
    let publications = Publications {
        from: position("fixture", 1),
        to: entries
            .last()
            .map_or_else(|| position("fixture", 1), |p| p.receipt.publication.clone()),
        same_visibility: visible,
        entries,
    };
    counters.verify(INPUT, &publications, chain, &interval)?;
    Ok(counters)
}

fn verification(previous: RefreshReceipt) -> Publication {
    let mut plan = publication().plan;
    plan.action = wire::Action::Verify;
    plan.jobs.clear();
    let d = plan.request.discovery.as_mut().unwrap();
    d.now = previous.completed_at + 1;
    d.previous = Some(previous.clone());
    let input = &mut d.intervals[0];
    input.to = previous.positions[0].clone();
    input.from = Some(input.to.clone());
    input.breaking = false;
    input.batches.clear();
    d.history.as_mut().unwrap().batches.clear();
    plan.seal();
    let rows = previous.counters.rows_after;
    let receipt = RefreshReceipt {
        history: plan.history_evidence().unwrap(),
        plan_id: plan.plan_id.clone(),
        predecessor: Some(previous.publication.clone()),
        completed_at: previous.completed_at + 1,
        counters: wire::Counters {
            rows_before: rows,
            rows_after: rows,
            ..Default::default()
        },
        results: vec![],
        ..previous
    };
    plan.accept(&receipt).unwrap();
    Publication { plan, receipt }
}

fn ingest_after(previous: RefreshReceipt) -> Publication {
    let mut entry = publication();
    entry.plan.request.discovery.as_mut().unwrap().previous = Some(previous);
    entry.plan.seal();
    entry.receipt.plan_id = entry.plan.plan_id.clone();
    entry.receipt.history = entry.plan.history_evidence().unwrap();
    entry.plan.accept(&entry.receipt).unwrap();
    entry
}

#[test]
fn comparison_evidence_cannot_relabel_the_previous_slice() {
    let comparison = Comparison {
        previous: "binary-v2".into(),
        current: "binary-v2".into(),
        exact: true,
    };
    assert!(comparison.stable(None));
    assert!(comparison.stable(Some(&comparison.current)));
    assert!(!comparison.stable(Some(&String::from("binary-v1"))));
    assert!(!Comparison::default().stable(None));
}

#[test]
fn each_successful_verification_becomes_the_next_predecessor() -> Result<()> {
    let initial = publication()
        .plan
        .request
        .discovery
        .unwrap()
        .previous
        .unwrap();
    let first = verification(initial);
    let next = verification(first.receipt.clone());
    let ingest = ingest_after(first.receipt.clone());
    let checked = verified(vec![first.clone(), next.clone()], true)?;
    assert_eq!(checked.receipts[INPUT], next.receipt);
    assert!(checked.transitions.is_empty());
    let applied = verified(vec![first, ingest.clone()], true)?;
    assert_eq!(applied.receipts[INPUT], ingest.receipt);
    assert_eq!(applied.transitions.len(), 3);
    Ok(())
}

#[test]
fn next_interval_must_continue_the_exact_receipt_even_at_the_same_version() -> Result<()> {
    let baseline = baseline();
    let mut chain = Chain::start(baseline.manifest.clone(), &baseline, 150)?;
    let initial = publication()
        .plan
        .request
        .discovery
        .unwrap()
        .previous
        .unwrap();
    let first = verification(initial.clone());
    chain.receipts = verify_entries(&chain, vec![first.clone()], true)?.receipts;
    let valid = ingest_after(first.receipt.clone());
    verify_entries(&chain, vec![valid], true)?;
    // All three alternate plans pass their own wire acceptance. Their target
    // version and physical row count also match the end of the prior step.
    let mut rollback = first.receipt.clone();
    rollback.positions[0].version -= 1;
    let mut foreign = first.receipt;
    foreign.history.as_mut().unwrap().digest = "f".repeat(64);
    for substituted in [
        ingest_after(initial),
        verification(rollback),
        ingest_after(foreign),
    ] {
        assert!(verify_entries(&chain, vec![substituted], true).is_err());
    }
    Ok(())
}

#[test]
fn retry_and_deliveries_cannot_inflate_physical_or_create_logical_counts() -> Result<()> {
    let mut counters = verified(vec![publication(), publication()], true)?;
    assert_eq!(
        counters
            .transitions
            .iter()
            .map(|t| t.checked)
            .collect::<Vec<_>>(),
        [TransitionCheck::States; 3]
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
        Some(17)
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

#[test]
fn same_counts_and_position_do_not_bridge_profiles() -> Result<()> {
    let baseline = baseline();
    let mut chain = Chain::start(baseline.manifest.clone(), &baseline, 150)?;
    chain.publication_profile = Some(wire::SchemaProfile::Snowflake);
    assert!(verify_entries(&chain, vec![publication()], true).is_err());
    Ok(())
}

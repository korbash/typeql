use super::*;

fn logical(name: &str) -> ObservationKey {
    ObservationKey::Logical {
        population: name.into(),
    }
}

fn physical() -> ObservationKey {
    ObservationKey::Physical {
        database: "fixture".into(),
        table: "deals".into(),
    }
}

fn check(id: &str) -> Check {
    Check {
        id: id.into(),
        kind: CheckKind::FactKey,
        declarations: vec![],
        guarantee: id.into(),
        prerequisites: vec![],
        unit: Unit::Rows,
        evidence: Evidence::Sql {
            sql: "counterexamples".into(),
            parameters: vec![],
        },
    }
}

fn violations(id: &str) -> Counter {
    Counter {
        column: id.into(),
        source: CounterSource::Violations {
            checks: vec![id.into()],
        },
    }
}

fn observation(column: &str, key: ObservationKey, depends: &[&str]) -> Counter {
    Counter {
        column: column.into(),
        source: CounterSource::Observation {
            key,
            fingerprint: column.into(),
            origin: Origin::Summary,
            prerequisites: depends.iter().map(|id| id.to_string()).collect(),
        },
    }
}

fn job(id: &str, columns: Vec<Counter>) -> Job {
    Job {
        id: id.into(),
        sql: "summary".into(),
        parameters: vec![],
        inputs: BTreeMap::from([("fixture.deals".into(), "contract".into())]),
        columns,
    }
}

fn answer(job: &Job, values: &[u64]) -> JobResult {
    JobResult {
        job: job.id.clone(),
        fingerprint: job.fingerprint(),
        slice: Some("42".into()),
        outcome: Outcome::Summary {
            columns: job
                .columns
                .iter()
                .map(|counter| counter.column.clone())
                .collect(),
            rows: vec![values.iter().copied().map(Datum::Unsigned).collect()],
        },
    }
}

#[test]
fn owner_catalog_checks_references_across_pages_before_execution() {
    let (mut catalog, _, context) = fixture();
    let validate = |m: &StatisticsManifest| m.validate_catalog(&context.scope, Some("42"));
    for i in 0..300 {
        let id = format!("probe_{i}");
        catalog.checks.push(check(&id));
        catalog.jobs.push(job(&id, vec![violations(&id)]));
    }
    catalog.checks[0].prerequisites.push("probe_299".into());
    catalog.jobs.reverse();
    validate(&catalog).unwrap();
    let invalid = |reason: &str| {
        Err(Rejection::InvalidManifest {
            reason: reason.into(),
        })
    };
    let mut broken = catalog.clone();
    broken
        .checks
        .last_mut()
        .unwrap()
        .prerequisites
        .push("missing".into());
    assert_eq!(validate(&broken), invalid("cyclic check prerequisites"));
    let mut broken = catalog.clone();
    broken.jobs[0].columns[0] = violations("not_a_check");
    assert_eq!(
        validate(&broken),
        invalid("invalid or duplicate check binding")
    );
    let mut broken = catalog.clone();
    broken.jobs.push(broken.jobs[0].clone());
    assert_eq!(
        validate(&broken),
        invalid("invalid job identity, SQL, inputs or columns")
    );
    catalog.scope.role = "other".into();
    assert_eq!(validate(&catalog), Err(Rejection::Scope));
    catalog.compiler = "other".into();
    assert_eq!(validate(&catalog), Err(Rejection::Version));
}

pub(super) fn fixture() -> (StatisticsManifest, CompletedRun, AcceptanceContext) {
    let scope = AccessScope {
        connection: "account".into(),
        role: "reader".into(),
        policy: "sales".into(),
    };
    let slice = Some("42".to_string());
    let manifest = StatisticsManifest {
        version: FORMAT_VERSION,
        compiler: crate::ENGINE_HASH.into(),
        model: "model".into(),
        dialect: "fixture".into(),
        scope: scope.clone(),
        slice: slice.clone(),
        checks: vec![
            check("missing"),
            check("status"),
            check("unrelated"),
            Check {
                kind: CheckKind::RowKey,
                unit: Unit::Groups,
                ..check("duplicates")
            },
        ],
        jobs: vec![
            job(
                "summary",
                vec![
                    observation("physical", physical(), &[]),
                    violations("missing"),
                    violations("status"),
                    violations("unrelated"),
                    observation("facts", logical("all"), &["missing", "duplicates"]),
                    observation(
                        "paid",
                        logical("paid"),
                        &["missing", "duplicates", "status"],
                    ),
                ],
            ),
            job("keys", vec![violations("duplicates")]),
        ],
        coverage: vec![],
        subsets: vec![Subset {
            child: logical("paid"),
            parent: logical("all"),
        }],
    };
    let run = CompletedRun {
        version: FORMAT_VERSION,
        compiler: crate::ENGINE_HASH.into(),
        model: manifest.model.clone(),
        dialect: manifest.dialect.clone(),
        scope: scope.clone(),
        slice: slice.clone(),
        observed_at: 100,
        sources: BTreeMap::new(),
        results: vec![
            answer(&manifest.jobs[0], &[5, 0, 0, 1, 2, 1]),
            answer(&manifest.jobs[1], &[0]),
        ],
    };
    (
        manifest,
        run,
        AcceptanceContext {
            scope,
            slice,
            now: 101,
            max_age: None,
        },
    )
}

#[test]
fn explicit_rows_and_prerequisites_are_independent_of_unrelated_failures() {
    let (manifest, mut run, context) = fixture();
    let clean = manifest.accept(&run, &context);
    assert_eq!(clean.snapshot.get(&physical()), Some(5));
    assert_eq!(clean.snapshot.get(&logical("all")), Some(2));
    assert_eq!(clean.snapshot.get(&logical("paid")), Some(1));
    assert_eq!(clean.snapshot.get(&logical("failed")), None);
    assert_eq!(
        clean.checks["unrelated"],
        CheckResult::Fail { violations: 1 }
    );
    run.results[0] = answer(&manifest.jobs[0], &[9, 1, 0, 0, 5, 1]);
    run.results[1] = answer(&manifest.jobs[1], &[1]);
    let broken = manifest.accept(&run, &context);
    assert_eq!(broken.snapshot.get(&physical()), Some(9));
    assert_eq!(broken.snapshot.get(&logical("all")), None);
    assert_eq!(broken.snapshot.get(&logical("paid")), None);
    run.results[0] = answer(&manifest.jobs[0], &[0; 6]);
    run.results[1] = answer(&manifest.jobs[1], &[0]);
    assert_eq!(
        manifest
            .accept(&run, &context)
            .snapshot
            .get(&logical("paid")),
        Some(0)
    );
}

#[test]
fn omitted_job_is_incomplete_but_error_and_no_evidence_are_explicit_gaps() {
    let (mut manifest, mut run, context) = fixture();
    let mut keys = run.results.pop().unwrap();
    let partial = manifest.accept(&run, &context);
    assert_eq!(
        partial.rejection,
        Some(Rejection::MissingJob { job: "keys".into() })
    );
    assert_eq!(partial.snapshot.get(&physical()), None);
    keys.outcome = Outcome::Error {
        reason: "denied".into(),
    };
    run.results.push(keys);
    let error = manifest.accept(&run, &context);
    assert!(matches!(
        error.checks["duplicates"],
        CheckResult::Error { .. }
    ));
    assert_eq!(error.snapshot.get(&physical()), Some(5));
    assert_eq!(error.snapshot.get(&logical("paid")), None);
    run.results[1].outcome = Outcome::NoEvidence {
        reason: "no version".into(),
    };
    let missing = manifest.accept(&run, &context);
    assert!(matches!(
        missing.checks["duplicates"],
        CheckResult::NoEvidence { .. }
    ));
    assert_eq!(missing.snapshot.get(&logical("paid")), None);
    run.results[1] = answer(&manifest.jobs[1], &[0]);
    manifest.checks[1].prerequisites.push("external".into());
    manifest.checks.push(Check {
        evidence: Evidence::NoEvidence {
            reason: "no independent source".into(),
        },
        ..check("external")
    });
    let missing = manifest.accept(&run, &context);
    assert!(matches!(
        missing.checks["status"],
        CheckResult::NoEvidence { .. }
    ));
    assert_eq!(missing.snapshot.get(&logical("all")), Some(2));
    assert_eq!(missing.snapshot.get(&logical("paid")), None);
}

#[test]
fn an_unverified_delivery_blocks_a_clean_conflict_check_but_not_its_counterexample() {
    let (mut manifest, mut run, context) = fixture();
    manifest.checks[1].kind = CheckKind::HistoryConflict;
    manifest.checks[1].unit = Unit::Keys;
    manifest.checks[1].prerequisites.push("observed".into());
    manifest.checks.push(Check {
        kind: CheckKind::HistoryDelivery,
        evidence: Evidence::NoEvidence {
            reason: "unverified delivery".into(),
        },
        ..check("observed")
    });
    let missing = manifest.accept(&run, &context);
    assert!(matches!(
        missing.checks["status"],
        CheckResult::NoEvidence { .. }
    ));
    run.results[0] = answer(&manifest.jobs[0], &[5, 0, 1, 0, 2, 1]);
    let conflict = manifest.accept(&run, &context);
    assert_eq!(
        conflict.checks["status"],
        CheckResult::Fail { violations: 1 }
    );
}

#[test]
fn exactly_one_summary_row_and_integer_counts_are_required() {
    let (manifest, mut run, context) = fixture();
    for invalid in [
        Datum::Integer(-1),
        Datum::Null,
        Datum::Boolean(false),
        Datum::Number(0.5),
        Datum::Number(u64::MAX as f64),
        Datum::String("1".into()),
    ] {
        run.results[1].outcome = Outcome::Summary {
            columns: vec!["duplicates".into()],
            rows: vec![vec![invalid]],
        };
        let report = manifest.accept(&run, &context);
        assert_eq!(report.jobs["keys"], Rejection::InvalidCount);
        assert_eq!(report.snapshot.get(&logical("all")), None);
        assert_eq!(report.snapshot.get(&physical()), Some(5));
    }
    for rows in [vec![], vec![vec![]], vec![vec![Datum::Unsigned(0)]; 2]] {
        run.results[1].outcome = Outcome::Summary {
            columns: vec!["duplicates".into()],
            rows,
        };
        assert_eq!(
            manifest.accept(&run, &context).jobs["keys"],
            Rejection::Shape
        );
    }
    run.results[1].outcome = Outcome::Summary {
        columns: vec!["wrong".into()],
        rows: vec![vec![Datum::Integer(0)]],
    };
    assert_eq!(
        manifest.accept(&run, &context).jobs["keys"],
        Rejection::Shape
    );
    run.results[0] = answer(&manifest.jobs[0], &[u64::MAX, 0, 0, 0, 0, 0]);
    assert_eq!(
        manifest.accept(&run, &context).snapshot.get(&physical()),
        Some(u64::MAX)
    );
}

#[test]
fn retries_are_idempotent_only_when_consistent() {
    let (manifest, mut run, context) = fixture();
    run.results.push(run.results[1].clone());
    run.results.reverse();
    assert_eq!(
        manifest
            .accept(&run, &context)
            .snapshot
            .get(&logical("all")),
        Some(2)
    );
    run.results.push(answer(&manifest.jobs[1], &[1]));
    let report = manifest.accept(&run, &context);
    assert_eq!(report.jobs["keys"], Rejection::InconsistentRetry);
    assert_eq!(report.snapshot.get(&logical("all")), None);
    run.results[0].job = "unknown".into();
    assert!(matches!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::UnknownJob { .. })
    ));
}

#[test]
fn disagreements_and_impossible_subset_counts_exclude_both_sides() {
    let (mut manifest, mut run, context) = fixture();
    run.results[0] = answer(&manifest.jobs[0], &[9, 0, 0, 0, 4, 5]);
    manifest.subsets[0].parent = logical("intermediate");
    manifest.subsets.push(Subset {
        child: logical("intermediate"),
        parent: logical("all"),
    });
    let inconsistent = manifest.accept(&run, &context);
    assert_eq!(inconsistent.snapshot.get(&logical("all")), None);
    assert_eq!(inconsistent.snapshot.get(&logical("paid")), None);
    assert_eq!(inconsistent.snapshot.get(&physical()), Some(9));
    assert_eq!(
        inconsistent.observations[1].rejection,
        Some(Rejection::Conflict)
    );
    manifest.jobs[1]
        .columns
        .push(observation("facts", logical("all"), &["duplicates"]));
    run.results[0] = answer(&manifest.jobs[0], &[9, 0, 0, 0, 4, 1]);
    run.results[1] = answer(&manifest.jobs[1], &[0, 4]);
    assert_eq!(
        manifest
            .accept(&run, &context)
            .snapshot
            .get(&logical("all")),
        Some(4)
    );
    run.results[1] = answer(&manifest.jobs[1], &[0, 3]);
    let disagreement = manifest.accept(&run, &context);
    assert_eq!(disagreement.snapshot.get(&logical("all")), None);
    assert_eq!(disagreement.snapshot.get(&logical("paid")), Some(1));
}

#[test]
fn query_scope_age_and_slices_are_rechecked_even_when_the_run_does_not_change() {
    let (manifest, run, mut context) = fixture();
    context.max_age = Some(0);
    let exact = manifest.accept(&run, &context);
    assert!(!exact.snapshot.observation(&physical()).unwrap().estimated);
    context.slice = Some("43".into());
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::Slice)
    );
    context.slice = None;
    context.max_age = None;
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::UnknownAgePolicy)
    );
    context.max_age = Some(1);
    let estimate = manifest.accept(&run, &context);
    assert!(
        estimate
            .snapshot
            .observation(&physical())
            .unwrap()
            .estimated
    );
    context.now = 102;
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::Expired)
    );
    context.now = 99;
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::Future)
    );
    context.now = 100;
    context.scope.role = "owner".into();
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::Scope)
    );
    context.scope = run.scope.clone();
    context.scope.policy = "hidden".into();
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::Scope)
    );
}

#[test]
fn signed_job_and_envelope_are_bound_to_semantic_inputs() {
    let (mut manifest, mut run, context) = fixture();
    let bytes = rmp_serde::to_vec_named(&manifest).unwrap();
    let decoded: StatisticsManifest = rmp_serde::from_slice(&bytes).unwrap();
    assert_eq!(decoded.jobs[0].fingerprint(), run.results[0].fingerprint);
    let mut forged = WireJob::from(manifest.jobs[0].clone());
    forged.sql.push(' ');
    assert!(rmp_serde::from_slice::<Job>(&rmp_serde::to_vec_named(&forged).unwrap()).is_err());
    run.version += 1;
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::Version)
    );
    run.version = FORMAT_VERSION;
    run.model = "different".into();
    assert_eq!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::Model)
    );
    run.model = manifest.model.clone();
    run.results[0].slice = None;
    assert_eq!(
        manifest.accept(&run, &context).jobs["summary"],
        Rejection::Slice
    );
    run.results[0].slice = run.slice.clone();
    manifest.jobs[0]
        .inputs
        .insert("fixture.deals".into(), "changed".into());
    let changed = manifest.accept(&run, &context);
    assert_eq!(changed.jobs["summary"], Rejection::Fingerprint);
    assert_eq!(changed.snapshot.get(&physical()), None);
}

#[test]
fn unbound_checks_cycles_and_standalone_logical_jobs_are_rejected() {
    let (mut manifest, run, context) = fixture();
    manifest.checks[0].prerequisites = vec!["status".into()];
    manifest.checks[1].prerequisites = vec!["missing".into()];
    assert!(matches!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::InvalidManifest { .. })
    ));
    manifest.checks[0].prerequisites.clear();
    manifest.checks.push(check("unbound"));
    assert!(matches!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::InvalidManifest { .. })
    ));
    manifest.checks.pop();
    manifest.jobs.push(job(
        "extra",
        vec![observation("extra", logical("extra"), &[])],
    ));
    assert!(matches!(
        manifest.accept(&run, &context).rejection,
        Some(Rejection::InvalidManifest { .. })
    ));
}

#[test]
fn planning_reuses_only_identical_jobs_and_their_unchanged_proofs() {
    let (original, run, context) = fixture();
    let mut current = original.clone();
    current.model = "edited".into();
    current.checks[0].declarations.push(DeclarationLocation {
        path: "model.lua".into(),
        line: 12,
    });
    assert_eq!(
        current.accept(&run, &context).rejection,
        Some(Rejection::Model)
    );
    let after_move = current.planning_snapshot(&original, &run, &context);
    assert_eq!(after_move.get(&logical("paid")), Some(1));
    let rows = after_move.retaining(|key| matches!(key, ObservationKey::Physical { .. }));
    assert_eq!(rows.get(&physical()), Some(5));
    assert_eq!(rows.get(&logical("paid")), None);

    // New jobs are absent from this cycle. They cannot supply numbers, but
    // this does not retroactively invalidate the completed original run.
    current.jobs.push(job(
        "extra",
        vec![observation(
            "other",
            ObservationKey::Physical {
                database: "fixture".into(),
                table: "other".into(),
            },
            &[],
        )],
    ));
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&logical("all")),
        Some(2)
    );

    current.checks[1].guarantee = "changed predicate".into();
    let changed = current.planning_snapshot(&original, &run, &context);
    assert_eq!(changed.get(&logical("paid")), None);
    assert_eq!(changed.get(&logical("all")), Some(2));

    // The local revision can collide across stores. A change to a prerequisite
    // job still blocks both logical counts, leaving the full scan intact.
    current.model = original.model.clone();
    current.checks = original.checks.clone();
    current.jobs[1].sql.push_str(" changed");
    let changed = current.planning_snapshot(&original, &run, &context);
    assert_eq!(changed.get(&logical("paid")), None);
    assert_eq!(changed.get(&logical("all")), None);
    assert_eq!(changed.get(&physical()), Some(5));
    current.jobs[0]
        .inputs
        .insert("fixture.deals".into(), "new".into());
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&physical()),
        None
    );
}

#[test]
fn planning_never_completes_an_old_packet_using_the_new_manifest() {
    let (mut original, mut run, mut context) = fixture();
    // Even an untouched job which only counts rows needs a complete cycle.
    original.jobs[0] = job("rows", vec![observation("rows", physical(), &[])]);
    original.checks.retain(|check| check.id == "duplicates");
    run.results[0] = answer(&original.jobs[0], &[5]);
    let missing = run.results.pop().unwrap();
    let mut current = original.clone();
    current.model = "next".into();
    current.jobs.pop();
    current.checks.clear();
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&physical()),
        None
    );
    run.results.push(missing);
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&physical()),
        Some(5)
    );
    context.scope.role = "owner".into();
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&physical()),
        None
    );
    context.scope = run.scope.clone();
    context.slice = Some("43".into());
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&physical()),
        None
    );
    context.slice = None;
    context.max_age = Some(0);
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&physical()),
        None
    );
}

#[test]
fn planning_rechecks_new_subset_constraints_and_preserves_old_rejections() {
    let (original, run, context) = fixture();
    let mut current = original.clone();
    current.subsets.push(Subset {
        child: logical("all"),
        parent: logical("paid"),
    });
    for (before, after) in [(&original, &current), (&current, &original)] {
        let snapshot = after.planning_snapshot(before, &run, &context);
        assert_eq!(snapshot.get(&logical("paid")), None);
        assert_eq!(snapshot.get(&logical("all")), None);
        assert_eq!(snapshot.get(&physical()), Some(5));
    }
}

fn coverage(check: &str) -> Coverage {
    Coverage {
        database: "fixture".into(),
        table: "deals".into(),
        population: "paid".into(),
        prerequisites: vec![check.into()],
    }
}

#[test]
fn failed_coverage_keeps_scan_cost_and_independent_logical_measurements() {
    let (mut manifest, mut run, context) = fixture();
    manifest.checks[1].kind = CheckKind::Subset;
    manifest.checks[1].unit = Unit::Keys;
    manifest.coverage.push(coverage("status"));
    // A passing comparison on the same address cannot override a failure.
    manifest.checks[0].kind = CheckKind::Coverage;
    manifest.checks[0].unit = Unit::Keys;
    manifest.coverage.push(coverage("missing"));
    // The failed summary reports one row. An independent source counts two facts.
    let other = ObservationKey::Physical {
        database: "fixture".into(),
        table: "other".into(),
    };
    let mut independent = job(
        "other",
        vec![
            violations("independent"),
            observation("paid", logical("paid"), &["independent"]),
            observation("rows", other.clone(), &[]),
        ],
    );
    independent.inputs = BTreeMap::from([("fixture.other".into(), "reference".into())]);
    run.results[0] = answer(&manifest.jobs[0], &[1, 0, 1, 0, 2, 1]);
    run.results.push(answer(&independent, &[0, 2, 3]));
    manifest.checks.push(check("independent"));
    manifest.jobs.push(independent);
    manifest.jobs.reverse();
    let report = manifest.accept(&run, &context);
    assert!(report.rejection.is_none());
    assert!(report.observations.iter().any(|item| {
        item.key == logical("paid")
            && item.rejection
                == Some(Rejection::Prerequisite {
                    check: "status".into(),
                })
    }));
    for snapshot in [
        report.snapshot,
        manifest.planning_snapshot(&manifest, &run, &context),
    ] {
        assert_eq!(snapshot.get(&logical("paid")), Some(2));
        let rows = snapshot.observation(&physical()).unwrap();
        assert_eq!(rows.value, 1);
        assert!(!rows.bounds("paid"));
        assert!(rows.bounds("all"));
        assert!(snapshot.observation(&other).unwrap().bounds("paid"));
    }
}

#[test]
fn archived_rows_need_current_coverage_even_without_logical_counters() {
    let (mut original, mut run, context) = fixture();
    let rows = &mut original.jobs[0];
    rows.columns.truncate(4);
    let CounterSource::Observation { origin, .. } = &mut rows.columns[0].source else {
        unreachable!()
    };
    *origin = Origin::FullCount;
    run.results[0] = answer(rows, &[1, 0, 0, 0]);
    original.checks[3].kind = CheckKind::Image;
    original.checks[3].unit = Unit::Keys;
    // A previous envelope may have no coverage field at all.
    let original: StatisticsManifest =
        rmp_serde::from_slice(&rmp_serde::to_vec_named(&original).unwrap()).unwrap();
    let mut current = original.clone();
    current.coverage.push(coverage("duplicates"));
    let usable = |snapshot: StatisticsSnapshot| {
        assert_eq!(snapshot.get(&physical()), Some(1));
        snapshot.observation(&physical()).unwrap().bounds("paid")
    };
    let reused = |manifest: &StatisticsManifest| {
        usable(manifest.planning_snapshot(&original, &run, &context))
    };
    assert!(reused(&current));
    current.jobs[1].sql.push_str(" changed");
    assert!(!reused(&current));
    current.jobs[0].sql.push_str(" new summary");
    assert!(!reused(&current));
    current.jobs.pop();
    current.checks[3].evidence = Evidence::NoEvidence {
        reason: "missing reference".into(),
    };
    assert!(!reused(&current));
    let mut raw = run.clone();
    raw.results = vec![answer(&current.jobs[0], &[1, 0, 0, 0])];
    assert!(!usable(current.accept(&raw, &context).snapshot));
    current.coverage.clear();
    assert!(reused(&current));
}

#[test]
fn coverage_requires_existing_population_checks() {
    let (mut manifest, run, context) = fixture();
    for name in ["unknown", "status", "duplicates"] {
        manifest.coverage = vec![coverage(name)];
        assert!(matches!(
            manifest.accept(&run, &context).rejection,
            Some(Rejection::InvalidManifest { .. })
        ));
    }
}

#[test]
fn full_count_survives_changes_to_the_checks_sharing_its_scan() {
    let (mut original, mut run, mut context) = fixture();
    let summary = &mut original.jobs[0];
    let CounterSource::Observation { origin, .. } = &mut summary.columns[0].source else {
        unreachable!()
    };
    *origin = Origin::FullCount;
    run.results[0] = answer(summary, &[5, 0, 0, 1, 2, 1]);
    let mut current = original.clone();
    current.model = "edited".into();
    let revised = &mut current.jobs[0];
    revised.id = "changed".into();
    revised.sql = "new summary".into();
    revised
        .inputs
        .insert("fixture.deals".into(), "new contract".into());
    revised.columns[0].column = "renamed".into();
    let snapshot = current.planning_snapshot(&original, &run, &context);
    assert_eq!(snapshot.get(&physical()), Some(5));
    assert_eq!(snapshot.get(&logical("all")), None);
    assert_eq!(snapshot.get(&logical("paid")), None);
    assert_eq!(
        current.accept(&run, &context).rejection,
        Some(Rejection::Model)
    );

    let rows = |manifest: &StatisticsManifest, context: &AcceptanceContext| {
        manifest
            .planning_snapshot(&original, &run, context)
            .get(&physical())
    };
    let mut removed = current.clone();
    removed.jobs[0].columns.remove(0);
    assert_eq!(rows(&removed, &context), None);
    let mut moved = current.clone();
    moved.jobs[0].inputs = BTreeMap::from([("fixture.other".into(), "contract".into())]);
    assert_eq!(rows(&moved, &context), None);
    let mut joined = current.clone();
    joined.jobs[0]
        .inputs
        .insert("fixture.users".into(), "other".into());
    assert_eq!(rows(&joined, &context), None);
    let mut changed = current.clone();
    if let CounterSource::Observation { fingerprint, .. } = &mut changed.jobs[0].columns[0].source {
        *fingerprint = "different".into();
    }
    assert_eq!(rows(&changed, &context), None);
    context.scope.policy = "filtered".into();
    assert_eq!(rows(&current, &context), None);
    context.scope = run.scope.clone();
    context.slice = Some("43".into());
    assert_eq!(rows(&current, &context), None);
    context.slice = run.slice.clone();
    run.results[0].fingerprint = "stale".into();
    assert_eq!(
        current
            .planning_snapshot(&original, &run, &context)
            .get(&physical()),
        None
    );
}

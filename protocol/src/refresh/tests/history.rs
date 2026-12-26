use super::*;
use std::collections::BTreeMap;

mod facts;
mod family;
mod receipts;

/// Empty batches and rows of every label share the one registry row.
fn batch(batch_id: u64, rows: u64) -> Batch {
    Batch::registered(&address("raw"), batch_id, batch_id == 1, 42, 7, rows)
}

fn refresh(plan: &mut RefreshPlan) {
    let raw = &mut plan.request.discovery.as_mut().unwrap().intervals[0];
    for b in &mut raw.batches {
        *b = Batch::registered(
            &raw.to.address,
            b.batch_id,
            b.breaking,
            b.published_at,
            b.published_at_nanos,
            b.rows,
        );
    }
    if let Some(batch) = raw.batches.last() {
        raw.to.version = batch.batch_id;
    }
    raw.breaking = raw.batches.iter().any(|b| b.breaking);
    plan.seal();
}

/// Each batch is decoded, checked as rows and checked as pairs.
fn add_delivery_jobs(plan: &mut RefreshPlan, receipt: &mut RefreshReceipt) {
    let checked = plan.jobs.iter().any(|j| j.role == JobRole::Check);
    for index in (0..plan.jobs.len()).rev() {
        let JobRole::Patch { batch: Some(batch) } = plan.jobs[index].role else {
            continue;
        };
        let rows = receipt.results[index].rows;
        let mut add = |index: usize, role: JobRole, rows: u64| {
            let id = format!("{batch}-{role:?}");
            let job = Job {
                id: id.clone(),
                role,
                sql: "SELECT 1".into(),
            };
            plan.jobs.insert(index, job);
            let result = JobResult {
                id,
                rows,
                duration_us: None,
            };
            receipt.results.insert(index, result);
        };
        for role in JobRole::PAIR_CHECKS.into_iter().rev() {
            add(index, role, 0);
        }
        // The row checks of the fixture stand directly before the patch.
        assert!(checked && index > 0);
        add(index - 1, JobRole::Decode { batch }, rows);
    }
}

#[test]
fn each_batch_requires_its_own_decoding_and_the_complete_pair_proof() {
    let (plan, _) = continued(vec![
        (batch(2, 1), 1),
        (batch(3, 0), 0),
    ]);
    for (i, job) in plan.jobs.iter().enumerate() {
        if JobRole::PAIR_CHECKS.contains(&job.role) {
            let mut bad = plan.clone();
            bad.jobs[i].role = JobRole::Check;
            bad.seal();
            assert!(bad.validate().is_err());
        }
    }
    for (i, job) in plan.jobs.iter().enumerate() {
        let JobRole::Decode { batch } = job.role else {
            continue;
        };
        let changes: &[fn(&mut Vec<Job>, usize, u64)] = &[
            |jobs, i, _| {
                jobs.remove(i);
            },
            |jobs, i, batch| jobs[i].role = JobRole::Decode { batch: batch + 1 },
            |jobs, i, _| jobs.swap(i, i + 1),
        ];
        for change in changes {
            let mut bad = plan.clone();
            change(&mut bad.jobs, i, batch);
            bad.seal();
            assert!(bad.validate().is_err());
        }
    }
    let mut bad = plan;
    bad.jobs
        .retain(|job| !JobRole::PAIR_CHECKS.contains(&job.role));
    bad.seal();
    assert!(bad.validate().is_err());
}

#[test]
fn history_roles_admit_primitive_carriers() {
    let (plan, _) = history(1);
    for ty in ["double", "decimal", "bool", "date", "time", "timestamp"] {
        let mut d = plan.definition.clone();
        d.slots[0].ty = ty.into();
        d.history.as_ref().unwrap().validate(&d).unwrap();
    }
}

/// The adapters add these columns to a decoded delivery of the history. In
/// SQLite another spelling is the same column, in Snowflake it is not.
#[test]
fn service_columns_of_a_delivery_cannot_name_a_slot() {
    let named = |name: &str, dialect: &str| {
        let (mut plan, _) = history(1);
        let d = &mut plan.definition;
        d.slots.iter_mut().find(|s| s.name == "VALUE").unwrap().name = name.into();
        let h = d.history.as_mut().unwrap();
        for branch in h.branches.values_mut() {
            if let Some(field) = branch.remove("VALUE") {
                branch.insert(name.into(), field);
            }
        }
        for branch in h.branch_formulas.values_mut() {
            if let Some(formula) = branch.remove("VALUE") {
                branch.insert(name.into(), formula);
            }
        }
        plan.request.dialect = dialect.into();
        plan.seal();
        plan.validate()
    };
    for name in ["_tq_problem", "_tq_label", "_batch_id", "UPDATED_AT"] {
        for dialect in ["sqlite", "snowflake"] {
            let error = named(name, dialect).unwrap_err();
            assert!(error.contains(name), "{error}");
        }
        let other = if name == "UPDATED_AT" { "updated_at".into() } else { name.to_uppercase() };
        let error = named(&other, "sqlite").unwrap_err();
        assert!(error.contains(&other), "{error}");
        named(&other, "snowflake").unwrap();
    }
}

/// Checks of the archive read only these columns, never the stored documents.
#[test]
fn a_pair_is_read_without_its_payload() {
    let (plan, _) = history(1);
    let h = plan.definition.history.as_ref().unwrap();
    assert_eq!(h.pair_fields(), ["id", "revision", "V", "B"]);
}

pub(crate) fn history(rows: u64) -> (RefreshPlan, RefreshReceipt) {
    let (mut plan, mut receipt) = ingest();
    let h = HistoryContract {
        family: false,
        targets: Vec::new(),
        identity: "family".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        version: "V".into(),
        generation: "GEN".into(),
        batch_id: "B".into(),
        branches: BTreeMap::from([
            (DELETED, BTreeMap::new()),
            (1, BTreeMap::from([("VALUE".into(), false)])),
            (2, BTreeMap::from([("VALUE".into(), false)])),
        ]),
        branch_formulas: BTreeMap::from([
            (DELETED, BTreeMap::new()),
            (1, BTreeMap::from([("VALUE".into(), "value1".into())])),
            (2, BTreeMap::from([("VALUE".into(), "value2".into())])),
        ]),
        decoding: "in declaration order".into(),
    };
    let def = &mut plan.definition;
    def.key = vec!["id".into(), "revision".into()];
    def.slots[0].name = "id".into();
    def.slots[0].ty = "int".into();
    for (name, ty, nullable) in [
        ("revision", "int", false),
        ("V", "int", true),
        ("GEN", "text", false),
        ("B", "int", false),
        ("VALUE", "text", true),
    ] {
        def.slots.push(Slot {
            name: name.into(),
            ty: ty.into(),
            nullable,
            formula: name.into(),
        });
    }
    def.history = Some(h);
    plan.version = HISTORY_VERSION;
    let d = plan.request.discovery.as_mut().unwrap();
    d.version = HISTORY_VERSION;
    d.intervals[0].batches = vec![batch(1, rows)];
    add_delivery_jobs(&mut plan, &mut receipt);
    refresh(&mut plan);
    receipt.version = HISTORY_VERSION;
    receipt.definition = plan.definition.clone();
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    for (job, result) in plan.jobs.iter().zip(&mut receipt.results) {
        if matches!(job.role, JobRole::Decode { .. } | JobRole::Patch { .. }) {
            result.rows = rows;
        }
    }
    receipt.counters = Counters {
        operations: rows,
        inserted: rows,
        written: rows,
        rows_after: rows,
        ..Default::default()
    };
    plan.accept(&receipt).unwrap();
    (plan, receipt)
}

#[test]
fn state_wire_is_explicit_and_sealed_independently_of_legacy_deliveries() {
    let (plan, r) = history(0);
    let restored: RefreshPlan =
        serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
    let mut lookup = RecoveryRequest {
        version: HISTORY_VERSION,
        plan_id: plan.plan_id.clone(),
        target: plan.request.target.clone(),
        scope: r.scope.clone(),
        dialect: "sqlite".into(),
    };
    lookup.accept(&restored, &r).unwrap();
    lookup.version = VERSION;
    assert!(lookup.accept(&restored, &r).is_err());
    let bad: &[fn(&mut RefreshPlan)] = &[
        |p| p.version = VERSION,
        |p| p.mode = Mode::Full,
        |p| p.action = Action::MigrationRequired,
        |p| p.request.discovery.as_mut().unwrap().version = VERSION,
        |p| p.definition.history = None,
        |p| p.request.discovery.as_mut().unwrap().intervals[0].batches.clear(),
        |p| p.definition.history.as_mut().unwrap().decoding.clear(),
        |p| p.definition.history.as_mut().unwrap().key.clear(),
        |p| {
            p.definition
                .history
                .as_mut()
                .unwrap()
                .branch_formulas
                .remove(&1)
                .unwrap();
        },
        |p| p.definition.history.as_mut().unwrap().generation = "V".into(),
        |p| p.definition.slots[0].nullable = true,
    ];
    for change in bad {
        let mut next = plan.clone();
        change(&mut next);
        next.seal();
        assert!(next.validate().is_err());
    }
    let mut missing = r.clone();
    missing.history = None;
    assert!(plan.accept(&missing).is_err());
}

#[test]
fn previous_history_protocol_is_rejected() {
    let (mut plan, mut receipt) = history(1);
    receipt.version = HISTORY_VERSION - 1;
    assert!(plan.accept(&receipt).is_err());
    plan.version = HISTORY_VERSION - 1;
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn history_component_names_follow_bound_slots_but_revision_is_reserved() {
    let (plan, _) = history(0);
    for role in ["id", "revision"] {
        let mut d = plan.definition.clone();
        let renamed = role.to_uppercase();
        let slot = d.slots.iter_mut().find(|s| s.name == role).unwrap();
        slot.name = renamed.clone();
        *d.key.iter_mut().find(|k| k.as_str() == role).unwrap() = renamed.clone();
        let h = d.history.as_mut().unwrap();
        if role == "id" {
            h.key = vec![renamed];
        } else {
            h.revision = renamed;
        }
        assert_eq!(
            d.history.as_ref().unwrap().validate(&d).is_ok(),
            role == "id"
        );
    }
}

/// The checks of a batch say nothing about states accepted before it.
fn check_retained(plan: &mut RefreshPlan) {
    let job = Job {
        id: "retained".into(),
        role: JobRole::Check,
        sql: "SELECT 1 WHERE FALSE".into(),
    };
    plan.jobs.insert(0, job);
}

/// Batches with the rows their patches insert.
fn continued(batches: Vec<(Batch, u64)>) -> (RefreshPlan, RefreshReceipt) {
    let (_, prior) = history(1);
    let inserted = batches.iter().map(|(_, n)| n).sum::<u64>();
    let counts = batches.iter().map(|(b, n)| (b.rows, *n)).collect::<Vec<_>>();
    let (mut plan, mut receipt) = followup(&counts);
    add_delivery_jobs(&mut plan, &mut receipt);
    receipt.version = HISTORY_VERSION;
    receipt.definition = prior.definition.clone();
    receipt.counters.inserted = inserted;
    receipt.counters.written = inserted;
    receipt.counters.rows_after += inserted;
    plan.version = HISTORY_VERSION;
    plan.definition = prior.definition.clone();
    let d = plan.request.discovery.as_mut().unwrap();
    d.version = HISTORY_VERSION;
    d.previous = Some(prior);
    d.intervals[0].batches = batches.into_iter().map(|(b, _)| b).collect();
    refresh(&mut plan);
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    plan.accept(&receipt).unwrap();
    (plan, receipt)
}

#[test]
fn receipts_require_one_insert_per_delivered_row() {
    let (mut plan, r) = continued(vec![
        (batch(2, 3), 3),
        (batch(3, 1), 1),
    ]);
    assert_eq!(r.counters.rows_after, 5);
    let changes: &[fn(&mut RefreshReceipt)] = &[
        |r| r.results[2 + JobRole::PAIR_CHECKS.len()].rows -= 1,
        // A row lost while decoding is not a row that fits no branch.
        |r| r.results[0].rows -= 1,
        |r| r.results.last_mut().unwrap().rows += 1,
        |r| {
            r.counters.inserted = 0;
            r.counters.written = 0;
            r.counters.rows_after = 1;
        },
        |r| {
            r.counters.updated = 1;
            r.counters.written += 1;
        },
        |r| {
            r.counters.deleted = 1;
            r.counters.rows_after -= 1;
        },
        |r| r.history.as_mut().unwrap().digest = fingerprint(&"other"),
    ];
    for change in changes {
        let mut next = r.clone();
        change(&mut next);
        assert!(plan.accept(&next).is_err());
    }
    plan.request.discovery.as_mut().unwrap().intervals[0].batches[0].rows += 1;
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn reset_preserves_rows_and_requires_comparable_history() {
    let (mut p, mut r) = history(1);
    let prior = r.clone();
    p.request.reset = true;
    p.action = Action::Reset;
    p.reads[0] = address("replacement");
    p.definition.input = Some(p.reads[0].clone());
    let d = p.request.discovery.as_mut().unwrap();
    d.now = 57;
    d.previous = Some(prior.clone());
    d.intervals[0].to.address = p.reads[0].clone();
    d.intervals[0].to.generation = "generation-b".into();
    r.positions[0] = d.intervals[0].to.clone();
    r.completed_at = 58;
    r.predecessor = Some(prior.publication);
    r.publication.generation = "generation-b".into();

    r.definition = p.definition.clone();
    refresh(&mut p);
    r.plan_id = p.plan_id.clone();
    r.history = p.history_evidence().unwrap();
    assert!(p.accept(&r).is_err());
    r.counters.rows_before = 1;
    r.counters.rows_after = 2;
    p.accept(&r).unwrap();
    p.definition.history.as_mut().unwrap().identity.push('!');
    p.seal();
    assert!(p.validate().is_err());
}

#[test]
fn history_branch_migration_preserves_every_old_projection_and_checks_new_predicates() {
    let (mut p, _) = continued(vec![(batch(2, 0), 0)]);
    let previous = p.definition.clone();
    let h = p.definition.history.as_mut().unwrap();
    h.branch_formulas
        .get_mut(&1)
        .unwrap()
        .insert("VALUE".into(), "new predicate".into());
    p.seal();
    assert!(p.validate().is_err());
    p.migration.transitions = true;
    p.seal();
    assert!(p.validate().is_err());
    check_retained(&mut p);
    p.seal();
    p.validate().unwrap();
    let mut broken = p.clone();
    let h = broken.definition.history.as_mut().unwrap();
    h.branch_formulas.get_mut(&1).unwrap().clear();
    h.branches.get_mut(&1).unwrap().clear();
    broken.seal();
    assert!(broken.validate().is_err());

    let h = p.definition.history.as_mut().unwrap();
    h.branches
        .insert(3, BTreeMap::from([("NEW".into(), false)]));
    h.branch_formulas
        .insert(3, BTreeMap::from([("NEW".into(), "new".into())]));
    let slot = Slot {
        name: "NEW".into(),
        formula: "new".into(),
        ty: "text".into(),
        nullable: true,
    };
    p.definition.slots.push(slot.clone());
    assert!(p.definition.preserves_history(&previous));
    assert_eq!(
        p.definition.history_copy_source(&previous, &slot).unwrap(),
        None
    );
    p.seal();
    assert!(p.validate().is_err());
    p.migration.added.push("NEW".into());
    p.migration.backfill.push("NEW".into());
    p.seal();
    p.validate().unwrap();
    let mut key = p.definition.slots[0].clone();
    key.name = "ID_COPY".into();
    p.definition.slots.push(key.clone());
    assert_eq!(
        p.definition.history_copy_source(&previous, &key).unwrap(),
        Some(&previous.slots[0])
    );
    p.migration.added.push(key.name.clone());
    p.migration.backfill.push(key.name.clone());
    p.seal();
    assert!(p.validate().is_err());
    p.migration.copies.insert(key.name, "id".into());
    p.seal();
    p.validate().unwrap();
}


#[test]
fn an_error_branch_is_a_stored_branch_without_a_live_label() {
    let (plan, _) = history(0);
    let accepts = |change: fn(&mut HistoryContract)| {
        let mut d = plan.definition.clone();
        let h = d.history.as_mut().unwrap();
        change(h);
        h.branch_formulas = h
            .branches
            .iter()
            .map(|(label, fields)| {
                let formulas = fields.keys().map(|f| (f.clone(), "formula".into()));
                (*label, formulas.collect())
            })
            .collect();
        d.validate().is_ok()
    };
    assert!(accepts(|h| {
        h.branches
            .insert(ERROR, BTreeMap::from([("VALUE".into(), true)]));
    }));
    for label in [0, -3] {
        let mut d = plan.definition.clone();
        let h = d.history.as_mut().unwrap();
        h.branches.insert(label, BTreeMap::new());
        h.branch_formulas.insert(label, BTreeMap::new());
        assert!(d.validate().is_err(), "{label}");
    }
    assert!(!accepts(|h| h.branches.retain(|label, _| *label < 0)));
    assert!(!accepts(|h| {
        h.branches.remove(&DELETED);
    }));
    assert!(!accepts(|h| {
        h.branches
            .insert(DELETED, BTreeMap::from([("VALUE".into(), true)]));
    }));
}

#[test]
fn a_batch_is_identified_by_its_registry_row() {
    let (plan, receipt) = history(2);
    let changes: &[fn(&mut Batch)] = &[
        |b| b.rows += 1,
        |b| b.breaking = !b.breaking,
        |b| b.published_at += 1,
        |b| b.published_at_nanos += 1,
        |b| b.fingerprint = fingerprint(&1),
    ];
    for change in changes {
        let mut bad = plan.clone();
        let raw = &mut bad.request.discovery.as_mut().unwrap().intervals[0];
        change(&mut raw.batches[0]);
        raw.breaking = raw.batches[0].breaking;
        bad.seal();
        assert!(bad.validate().is_err());
    }
    let position = &receipt.positions[0];
    plan.definition
        .validate_prefix(position, &[batch(1, 2)])
        .unwrap();
    for batches in [vec![], vec![batch(2, 0)], vec![batch(1, 2), batch(2, 0)]] {
        assert!(plan.definition.validate_prefix(position, &batches).is_err());
    }
}

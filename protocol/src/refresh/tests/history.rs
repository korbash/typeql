use super::*;
use std::collections::BTreeMap;

mod delivery;
mod facts;
mod receipts;
mod schemas;

fn schema(version: u64, name: &str) -> HistorySchema {
    let mut schema = HistorySchema {
        version,
        address: address(&format!("part{version}")),
        layout: Default::default(),
        columns: BTreeMap::from([("id".into(), "id".into())]),
    };
    for column in ["_batch_id", "id", "revision"] {
        schema.layout.insert(
            column.into(),
            SchemaColumn {
                ty: "INTEGER".into(),
                nullable: false,
            },
        );
    }
    if version != 0 {
        schema.columns.insert("VALUE".into(), name.into());
        schema.layout.insert(
            name.into(),
            SchemaColumn {
                ty: "TEXT".into(),
                nullable: false,
            },
        );
    }
    schema
}

fn part(version: u64, schema_version: u64, rows: u64) -> HistoryPart {
    HistoryPart {
        version,
        schema_version,
        rows,
        content_hash: Some(if rows == 0 {
            format!("{:x}", Sha256::digest([]))
        } else {
            fingerprint(&(version, rows))
        }),
    }
}

fn batch(batch_id: u64, parts: Vec<HistoryPart>) -> HistoryBatch {
    HistoryBatch {
        batch_id,
        parts,
        breaking: batch_id == 1,
        published_at: 42,
        published_at_nanos: 7,
    }
}

fn registry(plan: &mut RefreshPlan) -> &mut HistoryRegistry {
    plan.request
        .discovery
        .as_mut()
        .unwrap()
        .history
        .as_mut()
        .unwrap()
}

fn refresh(plan: &mut RefreshPlan) {
    let d = plan.request.discovery.as_mut().unwrap();
    let raw = &mut d.intervals[0];
    raw.batches = d
        .history
        .as_ref()
        .unwrap()
        .summaries(&raw.to.address)
        .unwrap();
    if let Some(batch) = raw.batches.last() {
        raw.to.version = batch.batch_id;
    }
    raw.breaking = raw.batches.iter().any(|b| b.breaking);
    plan.schema_changes = plan
        .definition
        .schema_changes(d, &plan.request.dialect)
        .unwrap();
    plan.seal();
}

fn add_pair_checks(plan: &mut RefreshPlan, receipt: &mut RefreshReceipt) {
    for index in (0..plan.jobs.len()).rev() {
        let JobRole::Patch { batch: Some(batch) } = plan.jobs[index].role else {
            continue;
        };
        for role in JobRole::PAIR_CHECKS.into_iter().rev() {
            let id = format!("pair-{batch}-{role:?}");
            plan.jobs.insert(
                index,
                Job {
                    id: id.clone(),
                    role,
                    sql: "SELECT 1 WHERE FALSE".into(),
                },
            );
            receipt.results.insert(
                index,
                JobResult {
                    id,
                    rows: 0,
                    duration_us: None,
                },
            );
        }
    }
}

#[test]
fn each_batch_requires_the_complete_pair_proof() {
    let (plan, _) = continued(vec![
        (batch(2, vec![part(1, 10, 1)]), 1),
        (batch(3, vec![part(1, 10, 0)]), 0),
    ]);
    for (i, job) in plan.jobs.iter().enumerate() {
        if JobRole::PAIR_CHECKS.contains(&job.role) {
            let mut bad = plan.clone();
            bad.jobs[i].role = JobRole::Check;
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
fn legacy_pair_receipts_require_the_entire_original_proof() {
    let (mut plan, _) = history(1);
    let at = plan
        .jobs
        .iter()
        .position(|job| job.role == JobRole::PAIR_CHECKS[0])
        .unwrap();
    let legacy = JobRole::LEGACY_PAIR_CHECKS.into_iter().map(|role| Job {
        id: format!("legacy-{role:?}"),
        role,
        sql: "SELECT 1 WHERE FALSE".into(),
    });
    plan.jobs
        .splice(at..at + JobRole::PAIR_CHECKS.len(), legacy);
    plan.seal();
    plan.validate().unwrap();
    plan.jobs.remove(at + 2);
    plan.seal();
    assert!(plan.validate().is_err());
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

pub(super) fn history(rows: u64) -> (RefreshPlan, RefreshReceipt) {
    let (mut plan, mut receipt) = ingest();
    let h = HistoryContract {
        identity: "family".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        version: "V".into(),
        generation: "GEN".into(),
        batch_id: "B".into(),
        branches: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("VALUE".into(), false)])),
            (2, BTreeMap::from([("VALUE".into(), false)])),
        ]),
        branch_formulas: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("VALUE".into(), "value1".into())])),
            (2, BTreeMap::from([("VALUE".into(), "value2".into())])),
        ]),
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
    d.history = Some(HistoryRegistry {
        formats: BTreeMap::from([
            (40, schema(0, "")),
            (10, schema(1, "LABEL")),
            (20, schema(2, "LABEL")),
        ]),
        batches: vec![batch(
            1,
            vec![part(0, 40, 0), part(1, 10, rows), part(2, 20, 0)],
        )],
        ..Default::default()
    });
    add_pair_checks(&mut plan, &mut receipt);
    refresh(&mut plan);
    receipt.version = HISTORY_VERSION;
    receipt.definition = plan.definition.clone();
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    receipt.results.last_mut().unwrap().rows = rows;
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
        |p| p.request.discovery.as_mut().unwrap().history = None,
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
    let mut legacy = ingest().0;
    legacy.request.discovery.as_mut().unwrap().history = Some(registry(&mut plan.clone()).clone());
    legacy.seal();
    assert!(legacy.validate().is_err());
}

#[test]
fn previous_history_protocol_is_rejected() {
    let (mut plan, mut receipt) = history(1);
    receipt.version = 2;
    assert!(plan.accept(&receipt).is_err());
    plan.version = 2;
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn manifest_requires_unique_branches_and_immutable_data_even_with_equal_counts() {
    let (mut plan, mut receipt) = history(2);
    let raw = plan.request.discovery.as_ref().unwrap().intervals[0]
        .to
        .clone();
    let valid =
        |r: &HistoryRegistry| r.validate_prefix(&plan.definition, &raw, SchemaProfile::Sqlite);
    let original = plan
        .request
        .discovery
        .as_ref()
        .unwrap()
        .history
        .as_ref()
        .unwrap();
    valid(original).unwrap();
    let changes: &[fn(&mut HistoryRegistry)] = &[
        |r| {
            r.batches[0].parts.remove(0);
        },
        |r| r.batches[0].parts.push(part(2, 20, 0)),
        |r| r.batches[0].parts.swap(1, 2),
        |r| r.batches[0].parts[2].schema_version = 10,
        |r| r.batches[0].parts[0].content_hash = Some(fingerprint(&1)),
        |r| {
            r.batches[0].parts[1].rows = u64::MAX;
            r.batches[0].parts[2] = part(2, 20, 1);
        },
        |r| r.formats.get_mut(&40).unwrap().address = address("PART1"),
        |r| r.formats.get_mut(&40).unwrap().address = address("deals"),
        |r| r.formats.get_mut(&40).unwrap().address = address("DEALS__typeql_batches"),
        |r| {
            r.formats
                .get_mut(&10)
                .unwrap()
                .columns
                .insert("VALUE".into(), "_BATCH_ID".into());
        },
        |r| {
            r.formats
                .get_mut(&20)
                .unwrap()
                .columns
                .insert("revision".into(), "revision".into());
        },
        |r| {
            r.formats
                .get_mut(&20)
                .unwrap()
                .layout
                .get_mut("revision")
                .unwrap()
                .nullable = true;
        },
    ];
    for (i, change) in changes.iter().enumerate() {
        let mut r = original.clone();
        change(&mut r);
        assert!(valid(&r).is_err(), "mutation {i}");
    }
    registry(&mut plan).batches[0].parts[1].content_hash = Some(fingerprint(&"changed"));
    plan.seal();
    assert!(plan.validate().is_err());
    refresh(&mut plan);
    receipt.plan_id = plan.plan_id.clone();
    assert!(plan.accept(&receipt).is_err());
    receipt.history = plan.history_evidence().unwrap();
    plan.accept(&receipt).unwrap();
}

#[test]
fn history_registry_rejects_split_path_aliases_of_reserved_addresses() {
    let (mut plan, _) = history(0);
    plan.definition.address.database = "db.dwh".into();
    let raw = plan.request.discovery.as_ref().unwrap().intervals[0]
        .to
        .clone();
    let mut inputs = registry(&mut plan).clone();
    let validate =
        |r: &HistoryRegistry| r.validate_prefix(&plan.definition, &raw, SchemaProfile::Sqlite);
    validate(&inputs).unwrap();
    for target in [&plan.definition.address, &plan.definition.address.batches()] {
        inputs.formats.get_mut(&40).unwrap().address = Address {
            database: "db".into(),
            table: format!("DWH.{}", target.table),
        };
        assert!(validate(&inputs).is_err());
    }
}

#[test]
fn profile_checks_quoted_names_and_branch_carriers_even_on_empty_deliveries() {
    let (mut p, _) = history(0);
    let mut schema = registry(&mut p).formats[&10].clone();
    let profile = SchemaProfile::Snowflake;
    for column in schema.layout.values_mut() {
        column.ty = if column.ty == "INTEGER" {
            "NUMBER(38,0)"
        } else {
            "VARCHAR"
        }
        .into();
    }
    p.definition
        .validate_history_schema(&schema, profile)
        .unwrap();
    schema.columns.insert("id".into(), "key".into());
    assert!(p
        .definition
        .validate_history_schema(&schema, profile)
        .is_err());
    schema.columns.insert("id".into(), "id".into());
    schema.layout.get_mut("revision").unwrap().ty = "DOUBLE".into();
    assert!(p
        .definition
        .validate_history_schema(&schema, profile)
        .is_err());
}

#[test]
fn history_names_are_exact_even_for_empty_deleted_parts_and_sqlite_aliases() {
    let (plan, _) = history(0);
    for profile in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let validate = |s: &HistorySchema| plan.definition.validate_history_schema(s, profile);
        let mut valid = schema(0, "");
        if profile == SchemaProfile::Snowflake {
            for c in valid.layout.values_mut() {
                c.ty = "NUMBER(38,0)".into();
            }
        }
        validate(&valid).unwrap();
        for name in ["id", "revision", "_batch_id"] {
            let mut changed = valid.clone();
            let col = changed.layout.remove(name).unwrap();
            assert!(validate(&changed).is_err());
            changed.layout.insert(name.to_uppercase(), col);
            assert!(validate(&changed).is_err());
            let mut nullable = valid.clone();
            nullable.layout.get_mut(name).unwrap().nullable = true;
            assert!(validate(&nullable).is_err());
        }
        for (role, raw) in [("id", "ID"), ("id", "other"), ("revision", "other")] {
            let mut changed = valid.clone();
            changed
                .layout
                .insert("other".into(), valid.layout["id"].clone());
            changed.columns.insert(role.into(), raw.into());
            assert!(validate(&changed).is_err());
        }
    }
}

#[test]
fn history_number_keys_keep_one_carrier_across_empty_parts() {
    for role in ["id", "revision"] {
        let (mut plan, _) = history(0);
        let slot = plan
            .definition
            .slots
            .iter_mut()
            .find(|s| s.name == role)
            .unwrap();
        if role == "revision" {
            slot.ty = "decimal".into();
        }
        let input = plan.request.discovery.as_ref().unwrap().intervals[0]
            .to
            .clone();
        let mut prefix = registry(&mut plan).clone();
        let check = |r: &HistoryRegistry| {
            r.validate_prefix(&plan.definition, &input, SchemaProfile::Sqlite)
        };
        let set_type = |r: &mut HistoryRegistry, ty: &str| {
            r.formats
                .get_mut(&40)
                .unwrap()
                .layout
                .get_mut(role)
                .unwrap()
                .ty = ty.into();
        };
        set_type(&mut prefix, "INT");
        check(&prefix).unwrap();
        set_type(&mut prefix, "REAL");
        assert!(check(&prefix).unwrap_err().contains(role));
    }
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

fn continued(parts: Vec<(HistoryBatch, u64)>) -> (RefreshPlan, RefreshReceipt) {
    let (mut original, prior) = history(1);
    let mut formats = registry(&mut original).formats.clone();
    if parts
        .iter()
        .any(|(batch, _)| batch.parts.iter().any(|part| part.schema_version == 11))
    {
        let mut changed = schema(1, "NEW_LABEL");
        changed.address = address("part1_new");
        formats.insert(11, changed);
    }
    let previous = prior.history.as_ref().unwrap().latest.clone();
    let mut inserted = 0;
    let counts = parts
        .iter()
        .map(|(b, n)| {
            inserted += n;
            (b.parts.iter().map(|p| p.rows).sum(), *n)
        })
        .collect::<Vec<_>>();
    let (mut plan, mut receipt) = followup(&counts);
    add_pair_checks(&mut plan, &mut receipt);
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
    d.history = Some(HistoryRegistry {
        formats,
        previous,
        batches: parts.into_iter().map(|(b, _)| b).collect(),
        confirmations: Default::default(),
        trusted: false,
    });
    refresh(&mut plan);
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    plan.accept(&receipt).unwrap();
    (plan, receipt)
}

#[test]
fn branch_formats_are_independent_and_every_transition_including_reversion_must_be_confirmed() {
    let mut empty = batch(4, vec![part(2, 20, 0)]);
    empty.breaking = true;
    let (mut plan, _) = continued(vec![
        (batch(2, vec![part(2, 20, 1)]), 1),
        (batch(3, vec![part(1, 11, 0)]), 0),
        (batch(4, vec![part(2, 20, 0)]), 0),
        (batch(5, vec![part(1, 10, 0)]), 0),
    ]);
    assert_eq!(plan.schema_changes.len(), 2);
    assert_eq!(plan.schema_changes[0].from.version, 2);
    assert_eq!(plan.schema_changes[1].previous.schema_version, 11);
    assert_eq!(plan.schema_changes[1].current.schema_version, 10);
    for change in &plan.schema_changes {
        assert_eq!(change.version, Some(1));
        assert_eq!(change.decision, SchemaDecision::Compatible);
        assert!(change.to_string().contains("NEW_LABEL"));
    }
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    refresh(&mut plan);
    assert!(plan.validate().is_err());
    let mut blocked = plan.clone();
    blocked.action = Action::MigrationRequired;
    blocked.jobs.clear();
    blocked.seal();
    blocked.validate().unwrap();
    for change in plan.schema_changes.clone() {
        assert_eq!(change.decision, SchemaDecision::Stop);
        registry(&mut plan).confirmations.insert(change.id);
    }
    refresh(&mut plan);
    plan.validate().unwrap();
    let mut stale = plan.clone();
    registry(&mut stale).batches[2] = empty;
    refresh(&mut stale);
    assert!(stale.validate().is_err());
    let mut stale = plan.clone();
    stale.definition.contract.push('!');
    refresh(&mut stale);
    assert!(stale.validate().is_err());
    registry(&mut plan)
        .formats
        .get_mut(&11)
        .unwrap()
        .columns
        .clear();
    refresh(&mut plan);
    assert_eq!(
        plan.schema_changes[0].decision,
        SchemaDecision::Incompatible
    );
    assert!(plan.validate().is_err());
}

#[test]
fn receipts_require_one_insert_per_delivered_row() {
    let (mut plan, r) = continued(vec![
        (batch(2, vec![part(1, 10, 3)]), 3),
        (
            batch(3, vec![part(0, 40, 1), part(1, 10, 0), part(2, 20, 0)]),
            1,
        ),
    ]);
    assert_eq!(r.counters.rows_after, 5);
    let changes: &[fn(&mut RefreshReceipt)] = &[
        |r| r.results[1 + JobRole::PAIR_CHECKS.len()].rows -= 1,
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
    registry(&mut plan)
        .formats
        .get_mut(&20)
        .unwrap()
        .columns
        .clear();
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
    let (mut p, _) = continued(vec![(batch(2, vec![part(2, 20, 0)]), 0)]);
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
fn trusted_counts_preserve_part_identity_and_cannot_downgrade_other_deliveries() {
    let (mut plan, _) = history(4);
    let source = plan.definition.input.clone().unwrap();
    let mut evidence = registry(&mut plan).clone();
    assert!(!serde_json::to_value(&evidence)
        .unwrap()
        .as_object()
        .unwrap()
        .contains_key("trusted"));
    evidence.batches[0].trust_counts();
    assert!(evidence.summaries(&source).is_err());
    assert!(evidence.batches[0].content_hash().is_err());
    evidence.trusted = true;
    let summary = evidence.summaries(&source).unwrap();
    let wire = serde_json::to_string(&evidence).unwrap();
    assert!(!wire.contains("content_hash"));
    assert_eq!(
        serde_json::from_str::<HistoryRegistry>(&wire).unwrap(),
        evidence
    );
    assert_eq!(summary[0].rows, 4);
    let mut changed = evidence.clone();
    changed.batches[0].parts.remove(0);
    assert_ne!(changed.summaries(&source).unwrap(), summary);
    changed.batches[0].parts[0].content_hash = Some(fingerprint(&1));
    assert!(changed.summaries(&source).is_err());
    changed.batches[0].parts.clear();
    assert!(changed.summaries(&source).is_err());
    let position = &plan.request.discovery.as_ref().unwrap().intervals[0].to;
    let error = evidence
        .validate_prefix(&plan.definition, position, SchemaProfile::Sqlite)
        .unwrap_err();
    assert!(
        error.contains("trusted batches require Snowflake"),
        "{error}"
    );
}

#[test]
fn batch_hash_orders_nonempty_table_digests_by_schema_number() {
    let mut batch = HistoryBatch {
        batch_id: 1,
        breaking: false,
        published_at: 1,
        published_at_nanos: 0,
        parts: vec![HistoryPart {
            version: 0,
            schema_version: 7,
            rows: 0,
            content_hash: Some(
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            ),
        }],
    };
    assert_eq!(
        batch.content_hash().unwrap(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    batch.parts.extend([
        HistoryPart {
            version: 1,
            schema_version: 3,
            rows: 1,
            content_hash: Some("a".repeat(64)),
        },
        HistoryPart {
            version: 2,
            schema_version: 2,
            rows: 1,
            content_hash: Some("b".repeat(64)),
        },
    ]);
    assert_eq!(
        batch.content_hash().unwrap(),
        "85bd847f072a1a7c2d0a0497416c0d823b478aeb77dccddadbb37bd0f51c47a2"
    );
}

#[test]
fn tuple_roles_cover_deleted_and_wire_rejects_a_scalar_key() {
    let (plan, _) = history(0);
    let mut def = plan.definition;
    let mut old = serde_json::to_value(def.history.as_ref().unwrap()).unwrap();
    old["key"] = "id".into();
    assert!(serde_json::from_value::<HistoryContract>(old).is_err());
    let mut deleted = schema(0, "");
    let check =
        |d: &Definition, raw: &HistorySchema| d.validate_history_schema(raw, SchemaProfile::Sqlite);
    let mut empty = def.clone();
    empty.history.as_mut().unwrap().key.clear();
    empty.slots.remove(0);
    empty.key.remove(0);
    let mut raw = deleted.clone();
    raw.layout.remove("id");
    raw.columns.clear();
    check(&empty, &raw).unwrap();
    assert!(check(&empty, &deleted).is_err());

    def.history.as_mut().unwrap().key.insert(0, "region".into());
    def.key.insert(0, "region".into());
    def.slots.push(Slot {
        name: "region".into(),
        ty: "text".into(),
        nullable: false,
        formula: "region".into(),
    });
    let field = SchemaColumn {
        ty: "TEXT".into(),
        nullable: false,
    };
    assert!(check(&def, &deleted).is_err());
    deleted.layout.insert("region".into(), field.clone());
    deleted.columns.insert("region".into(), "region".into());
    check(&def, &deleted).unwrap();
    let mut wrong_order = def.clone();
    wrong_order.key.swap(0, 1);
    assert!(check(&wrong_order, &deleted).is_err());
    deleted.layout.insert("alias".into(), field);
    deleted.columns.insert("region".into(), "alias".into());
    assert!(check(&def, &deleted).is_err());
    deleted.columns.insert("region".into(), "region".into());
    deleted.layout.get_mut("region").unwrap().nullable = true;
    assert!(check(&def, &deleted).is_err());
}

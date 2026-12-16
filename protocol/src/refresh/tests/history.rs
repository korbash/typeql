use super::*;
use std::collections::BTreeMap;

mod delivery;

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
        content_hash: if rows == 0 {
            format!("{:x}", Sha256::digest([]))
        } else {
            fingerprint(&(version, rows))
        },
    }
}

fn batch(batch_id: u64, kind: BatchKind, parts: Vec<HistoryPart>) -> HistoryBatch {
    HistoryBatch {
        batch_id,
        kind,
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
    raw.to.version = raw.batches.last().unwrap().batch_id;
    raw.breaking = raw.batches.iter().any(|b| b.breaking);
    plan.schema_changes = plan
        .definition
        .schema_changes(d, &plan.request.dialect)
        .unwrap();
    plan.seal();
}

fn history(rows: u64) -> (RefreshPlan, RefreshReceipt) {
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
            BatchKind::Snapshot,
            vec![part(0, 40, 0), part(1, 10, rows), part(2, 20, 0)],
        )],
        ..Default::default()
    });
    refresh(&mut plan);
    receipt.version = HISTORY_VERSION;
    receipt.definition = plan.definition.clone();
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    receipt.results[1].rows = rows;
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
        |p| {
            p.request.discovery.as_mut().unwrap().schemas = Some(SchemaRegistry {
                direct: true,
                previous: None,
                formats: Default::default(),
                confirmations: Default::default(),
            })
        },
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
fn legacy_v2_history_is_recoverable_by_exact_id_but_cannot_be_executed() {
    let (mut plan, mut receipt) = history(1);
    let def = &mut plan.definition;
    let h = def.history.as_mut().unwrap();
    h.key = vec!["ID".into()];
    h.revision = "REV".into();
    def.key = vec!["ID".into(), "REV".into()];
    def.slots[0].name = "ID".into();
    def.slots[1].name = "REV".into();
    let discovery = plan.request.discovery.as_mut().unwrap();
    let input = &mut discovery.intervals[0];
    let formats = discovery.history.as_mut().unwrap();
    for schema in formats.formats.values_mut() {
        for (role, legacy) in [("id", "ID"), ("revision", "REV")] {
            let col = schema.layout.remove(role).unwrap();
            schema.layout.insert(legacy.into(), col);
        }
        schema.columns.remove("id");
        schema.columns.insert("ID".into(), "ID".into());
    }
    input.batches = formats.summaries(&input.to.address).unwrap();
    plan.seal();
    receipt.definition = plan.definition.clone();
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    let lookup = RecoveryRequest {
        version: HISTORY_VERSION,
        plan_id: plan.plan_id.clone(),
        target: plan.request.target.clone(),
        scope: receipt.scope.clone(),
        dialect: plan.request.dialect.clone(),
    };
    lookup.accept(&plan, &receipt).unwrap();
    assert!(plan.validate().is_err());
    assert!(plan.accept(&receipt).is_err());
    receipt.history.as_mut().unwrap().digest = fingerprint(&"tampered");
    assert!(lookup.accept(&plan, &receipt).is_err());
}

#[test]
fn snapshot_requires_exact_branch_set_and_immutable_data_even_with_equal_counts() {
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
        |r| r.batches[0].parts[0].content_hash = fingerprint(&1),
        |r| {
            r.batches[0].parts[1].rows = u64::MAX;
            r.batches[0].parts[2] = part(2, 20, 1);
        },
        |r| r.batches[0].kind = BatchKind::Delta,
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
    registry(&mut plan).batches[0].parts[1].content_hash = fingerprint(&"changed");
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
        slot.ty = "decimal".into();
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
fn history_definition_cannot_rename_a_key_even_with_consistent_slots() {
    let (plan, _) = history(0);
    for role in ["id", "revision"] {
        let mut d = plan.definition.clone();
        let renamed = role.to_uppercase();
        let slot = d.slots.iter_mut().find(|s| s.name == role).unwrap();
        slot.name = renamed.clone();
        *d.key.iter_mut().find(|k| k.as_str() == role).unwrap() = renamed.clone();
        let h = d.history.as_mut().unwrap();
        if role == "id" {
            h.key[0] = renamed;
        } else {
            h.revision = renamed;
        }
        assert!(d
            .history
            .as_ref()
            .unwrap()
            .validate(&d, Validation::Current)
            .is_err());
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
            (b.kind, b.parts.iter().map(|p| p.rows).sum(), *n)
        })
        .collect::<Vec<_>>();
    let (mut plan, mut receipt) = followup(&counts);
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
        delivery_predecessors: None,
    });
    refresh(&mut plan);
    receipt.plan_id = plan.plan_id.clone();
    receipt.history = plan.history_evidence().unwrap();
    plan.accept(&receipt).unwrap();
    (plan, receipt)
}

#[test]
fn branch_formats_are_independent_and_every_transition_including_reversion_must_be_confirmed() {
    let mut empty = batch(4, BatchKind::Delta, vec![part(2, 20, 0)]);
    empty.breaking = true;
    let (mut plan, _) = continued(vec![
        (batch(2, BatchKind::Delta, vec![part(2, 20, 1)]), 1),
        (batch(3, BatchKind::Delta, vec![part(1, 11, 0)]), 0),
        (batch(4, BatchKind::Delta, vec![part(2, 20, 0)]), 0),
        (batch(5, BatchKind::Delta, vec![part(1, 10, 0)]), 0),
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
fn snapshot_after_a_delta_retains_nonmaximal_observations_and_first_batch_evidence() {
    let (mut plan, r) = continued(vec![
        (batch(2, BatchKind::Delta, vec![part(1, 10, 3)]), 2),
        (
            batch(
                3,
                BatchKind::Snapshot,
                vec![part(0, 40, 1), part(1, 10, 0), part(2, 20, 0)],
            ),
            0,
        ),
    ]);
    assert_eq!(r.counters.rows_after, 3);
    let changes: &[fn(&mut RefreshReceipt)] = &[
        |r| r.results[1].rows -= 1,
        |r| r.results[3].rows += 1,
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
fn reset_retains_rows_and_requires_comparable_history() {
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
    r.counters.rows_before = 1;
    r.counters.rows_after = 2;
    r.definition = p.definition.clone();
    refresh(&mut p);
    r.plan_id = p.plan_id.clone();
    r.history = p.history_evidence().unwrap();
    p.accept(&r).unwrap();
    r.counters.rows_before = 0;
    r.counters.rows_after = 1;
    assert!(p.accept(&r).is_err());
    p.definition.history.as_mut().unwrap().identity.push('!');
    p.seal();
    assert!(p.validate().is_err());
}

#[test]
fn snapshots_never_reduce_key_count_or_cover_more_keys_than_history_can_explain() {
    fn snapshot(id: u64, rows: u64) -> HistoryBatch {
        batch(
            id,
            BatchKind::Snapshot,
            vec![part(0, 40, 0), part(1, 10, rows), part(2, 20, 0)],
        )
    }
    let (mut p, mut r) = continued(vec![(snapshot(2, 10), 9), (snapshot(3, 10), 0)]);
    let replace_snapshot = |p: &mut RefreshPlan, r: &mut RefreshReceipt, count| {
        registry(p).batches[1] = snapshot(3, count);
        refresh(p);
        r.counters.operations = 10 + count;
        r.plan_id = p.plan_id.clone();
        r.history = p.history_evidence().unwrap();
    };
    for count in [0, 9, 11, 100] {
        replace_snapshot(&mut p, &mut r, count);
        assert!(p.accept(&r).is_err());
    }
    replace_snapshot(&mut p, &mut r, 10);
    p.accept(&r).unwrap();
    // A check may report no new pairs only for a complete repeat.
    r.results[1].rows = 0;
    r.counters.inserted = 0;
    r.counters.written = 0;
    r.counters.rows_after = 1;
    assert!(p.accept(&r).is_err());
}

#[test]
fn history_branch_migration_preserves_every_old_projection_and_checks_new_predicates() {
    let (mut p, _) = continued(vec![(batch(2, BatchKind::Delta, vec![part(2, 20, 0)]), 0)]);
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
    assert_eq!(p.definition.copy_source(&previous, &slot).unwrap(), None);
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
        p.definition.copy_source(&previous, &key).unwrap(),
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

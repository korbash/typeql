use super::*;
use crate::engine;
use std::collections::BTreeMap;

fn schema(d: &Definition, version: u64) -> InputSchema {
    let mut schema = InputSchema {
        address: d.input.clone().unwrap(),
        columns: BTreeMap::new(),
        fields: BTreeMap::new(),
    };
    let mut add = |name: &str, ty: &str| {
        schema.columns.insert(
            name.into(),
            SchemaColumn {
                ty: ty.into(),
                nullable: true,
            },
        );
    };
    for (name, ty) in [
        ("_batch_id", "INTEGER"),
        ("_seq", "INTEGER"),
        ("_op", "TEXT"),
    ] {
        add(name, ty);
    }
    if version > 1 {
        schema.address.table.push_str(&format!("_V{version}"));
        add("COMMENT", "TEXT");
    }
    for s in &d.slots {
        if d.fact
            .as_ref()
            .is_some_and(|fact| fact.ingested_at == s.name)
        {
            continue;
        }
        add(
            &s.name,
            match s.ty.as_str() {
                "int" => "INTEGER",
                "decimal" => "REAL",
                "text" => "TEXT",
                ty => panic!("unexpected test type {ty}"),
            },
        );
        schema
            .fields
            .insert(s.name.clone(), SchemaField::Column(s.name.clone()));
    }
    schema
}

fn pin(plan: &mut RefreshPlan, versions: Option<&[u64]>) {
    let state = plan.request.discovery.as_mut().unwrap();
    let raw = &mut state.intervals[0];
    let previous = raw.from.as_ref().map(|p| Batch {
        batch_id: p.version,
        schema_version: Some(1),
        format: None,
        kind: BatchKind::Snapshot,
        breaking: true,
        rows: 1,
        published_at: 42,
        published_at_nanos: 0,
        fingerprint: "accepted".into(),
    });
    let mut registry = SchemaRegistry {
        direct: versions.is_none(),
        previous,
        formats: BTreeMap::new(),
        confirmations: Default::default(),
    };
    if let Some(versions) = versions {
        assert_eq!(versions.len(), raw.batches.len());
    }
    for (i, batch) in raw.batches.iter_mut().enumerate() {
        batch.schema_version = Some(versions.map_or(1, |v| v[i]));
    }
    for batch in registry.previous.iter_mut().chain(&mut raw.batches) {
        let version = batch.schema_version.unwrap();
        let d = if versions.is_some() && version == 1 && raw.from.is_some() {
            &state.previous.as_ref().unwrap().definition
        } else {
            &plan.definition
        };
        let format = registry
            .formats
            .entry(version)
            .or_insert_with(|| schema(d, version));
        batch.format = Some(format.fingerprint(&raw.to.address, version));
    }
    state.schemas = Some(registry);
    plan.schema_changes = plan
        .definition
        .schema_changes(state, &plan.request.dialect)
        .unwrap();
}

pub(super) fn direct(plan: &mut RefreshPlan) {
    pin(plan, None);
}

pub(super) fn versioned(plan: &mut RefreshPlan, versions: &[u64]) {
    pin(plan, Some(versions));
}

fn transition(versions: &[u64]) -> (RefreshPlan, RefreshReceipt) {
    let (mut plan, receipt) =
        facts::facts(followup(&vec![(BatchKind::Delta, 0, 0); versions.len()]));
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    versioned(&mut plan, versions);
    (plan, receipt)
}

fn confirm(plan: &mut RefreshPlan, index: usize) {
    let state = plan.request.discovery.as_mut().unwrap();
    state
        .schemas
        .as_mut()
        .unwrap()
        .confirmations
        .insert(plan.schema_changes[index].id.clone());
    plan.schema_changes = plan
        .definition
        .schema_changes(state, &plan.request.dialect)
        .unwrap();
    plan.seal();
}

#[test]
fn decisions_must_cover_the_ordered_cut_even_for_empty_deliveries() {
    let (mut plan, mut receipt) = transition(&[2, 2, 1]);
    let [first, second] = plan.schema_changes.as_slice() else {
        panic!("expected two boundaries")
    };
    assert_eq!(first.from, position("raw", 1));
    assert_eq!(first.batch_id, 2);
    assert_eq!(second.from, position("raw", 3));
    assert_eq!(second.batch_id, 4);
    assert_ne!(first.id, second.id);
    assert!(first.to_string().contains("COMMENT"));
    assert_eq!(first.decision, SchemaDecision::Stop);
    plan.seal();
    assert!(plan.validate().is_err());
    let mut preview = plan.clone();
    preview.action = Action::MigrationRequired;
    preview.jobs.clear();
    preview.seal();
    preview.validate().unwrap();

    confirm(&mut plan, 0);
    assert_eq!(plan.schema_changes[0].decision, SchemaDecision::Confirmed);
    assert!(plan.schema_changes[1].decision.blocking());
    assert!(plan.validate().is_err());
    confirm(&mut plan, 1);
    receipt.definition = plan.definition.clone();
    receipt.plan_id = plan.plan_id.clone();
    plan.accept(&receipt).unwrap();
    let archived = serde_json::to_string(&plan).unwrap();
    let decoded: RefreshPlan = serde_json::from_str(&archived).unwrap();
    decoded.accept(&receipt).unwrap();
    let value = serde_json::to_value(&plan).unwrap();
    let decoded: RefreshPlan = serde_json::from_value(value).unwrap();
    decoded.accept(&receipt).unwrap();
    let decoded: RefreshPlan = engine::decode(&engine::encode(&plan).unwrap()).unwrap();
    decoded.accept(&receipt).unwrap();

    let mutations: &[fn(&mut RefreshPlan)] = &[
        |p| p.schema_changes.clear(),
        |p| p.schema_changes.reverse(),
        |p| p.schema_changes[1].batch_id += 1,
        |p| p.schema_changes[0].id.push('x'),
        |p| p.schema_changes[0].reason.clear(),
        |p| p.schema_changes[0].decision = SchemaDecision::Compatible,
        |p| {
            p.request
                .discovery
                .as_mut()
                .unwrap()
                .schemas
                .as_mut()
                .unwrap()
                .confirmations
                .clear()
        },
        |p| p.request.discovery = None,
    ];
    for change in mutations {
        let mut bad = plan.clone();
        change(&mut bad);
        bad.seal();
        assert!(bad.validate().is_err());
    }
}

#[test]
fn an_initial_snapshot_establishes_only_its_own_format() {
    let (mut plan, _) = transition(&[1, 2]);
    let state = plan.request.discovery.as_mut().unwrap();
    state.previous = None;
    let raw = &mut state.intervals[0];
    raw.from = None;
    raw.to.version = 2;
    raw.batches[0].batch_id = 1;
    raw.batches[0].kind = BatchKind::Snapshot;
    raw.batches[1].batch_id = 2;
    versioned(&mut plan, &[1, 2]);
    assert_eq!(plan.schema_changes.len(), 1);
    assert_eq!(plan.schema_changes[0].batch_id, 2);
    assert_eq!(plan.schema_changes[0].decision, SchemaDecision::Stop);
    let mut state = plan.request.discovery.take().unwrap();
    plan.schema_changes.clear();
    plan.jobs.clear();
    plan.seal();
    state.plan_id = plan.plan_id.clone();
    plan.accept_discovery(&state).unwrap();
    state
        .schemas
        .as_mut()
        .unwrap()
        .confirmations
        .insert("unused".into());
    assert!(plan.accept_discovery(&state).is_err());
}

#[test]
fn physical_schema_requires_a_supported_dialect_but_legacy_inputs_do_not() {
    let (mut legacy, _) = ingest();
    legacy.request.dialect = "snowflake".into();
    legacy.seal();
    legacy.validate().unwrap();

    let (mut registered, _) = transition(&[2]);
    confirm(&mut registered, 0);
    registered.validate().unwrap();
    let mut other = registered.clone();
    other.request.dialect = "snowflake".into();
    other.seal();
    assert!(other.validate().is_err());
    let state = other.request.discovery.as_ref().unwrap();
    let changes = other.definition.schema_changes(state, "snowflake").unwrap();
    assert_ne!(changes[0].id, registered.schema_changes[0].id);
    assert_eq!(changes[0].decision, SchemaDecision::Incompatible);

    for dialect in ["unknown", "Snowflake"] {
        let mut other = registered.clone();
        other.request.dialect = dialect.into();
        other.seal();
        let error = other.validate().unwrap_err();
        assert!(
            error.contains("unsupported input schema profile") && error.contains(dialect),
            "{error}"
        );
        let mut state = other.request.discovery.take().unwrap();
        other.jobs.clear();
        other.schema_changes.clear();
        other.seal();
        state.plan_id = other.plan_id.clone();
        assert!(other
            .accept_discovery(&state)
            .unwrap_err()
            .contains("unsupported input schema profile"));
    }
}

#[test]
fn direct_snowflake_input_requires_its_own_typed_bound_layout() {
    let (mut plan, _) = facts::facts(followup(&[(BatchKind::Delta, 0, 0)]));
    plan.request.dialect = "snowflake".into();
    plan.seal();
    assert!(plan.validate().unwrap_err().contains("_batch_id"));

    let state = plan.request.discovery.as_mut().unwrap();
    let registry = state.schemas.as_mut().unwrap();
    let schema = registry.formats.get_mut(&1).unwrap();
    for (name, column) in &mut schema.columns {
        column.ty = if name == "_op" {
            "VARCHAR"
        } else {
            "NUMBER(38,0)"
        }
        .into();
    }
    let raw = &mut state.intervals[0];
    let format = schema.fingerprint(&raw.to.address, 1);
    for batch in registry.previous.iter_mut().chain(&mut raw.batches) {
        batch.format = Some(format.clone());
    }
    plan.seal();
    plan.validate().unwrap();
}

#[test]
fn approval_identifies_one_boundary_independently_of_run_time_and_tail() {
    let (plan, _) = transition(&[2]);
    let d = &plan.definition;
    let state = plan.request.discovery.as_ref().unwrap();
    let first = |d: &Definition, state: &Discovery| {
        d.schema_changes(state, &plan.request.dialect)
            .unwrap()
            .remove(0)
            .id
    };
    let id = first(d, state);
    assert!(!id.is_empty());
    let (mut later, _) = transition(&[2, 3]);
    let later = later.request.discovery.as_mut().unwrap();
    later.now += 60;
    later.pin.push('x');
    later.plan_id.push('x');
    later.available_through = Some(9);
    assert_eq!(id, first(d, later));
    let mut other = d.clone();
    other.on_schema_change = SchemaPolicy::Compatible;
    assert_ne!(id, first(&other, state));
    let mut other = d.clone();
    other.contract.push('x');
    assert_ne!(id, first(&other, state));
    let changes: &[fn(&mut Discovery)] = &[
        |s| s.scope.role.push('x'),
        |s| s.intervals[0].batches[0].fingerprint.push('x'),
        |s| {
            s.schemas
                .as_mut()
                .unwrap()
                .previous
                .as_mut()
                .unwrap()
                .fingerprint
                .push('x')
        },
        |s| {
            s.intervals[0].from.as_mut().unwrap().generation.push('x');
            s.intervals[0].to.generation.push('x');
        },
    ];
    for change in changes {
        let mut changed = state.clone();
        change(&mut changed);
        assert_ne!(id, first(d, &changed));
    }
    for version in [1, 2] {
        let mut changed = state.clone();
        let registry = changed.schemas.as_mut().unwrap();
        let schema = registry.formats.get_mut(&version).unwrap();
        schema.address.table.push('x');
        let digest = schema.fingerprint(d.input.as_ref().unwrap(), version);
        if version == 1 {
            registry.previous.as_mut().unwrap().format = Some(digest);
        } else {
            changed.intervals[0].batches[0].format = Some(digest);
        }
        assert_ne!(id, first(d, &changed));
    }
}

#[test]
fn registry_requires_exact_coverage_of_predecessor_and_selected_batches() {
    let (mut plan, _) = transition(&[2]);
    plan.definition.on_schema_change = SchemaPolicy::Compatible;
    versioned(&mut plan, &[2]);
    plan.seal();
    plan.validate().unwrap();
    let changes: &[fn(&mut SchemaRegistry)] = &[
        |r| r.direct = true,
        |r| r.previous = None,
        |r| r.previous.as_mut().unwrap().batch_id += 1,
        |r| r.previous.as_mut().unwrap().format = None,
        |r| r.previous.as_mut().unwrap().fingerprint.clear(),
        |r| {
            r.formats.remove(&1);
        },
        |r| {
            r.formats.insert(3, r.formats[&1].clone());
        },
        |r| r.formats.get_mut(&2).unwrap().address.table.push('x'),
        |r| {
            r.formats
                .get_mut(&1)
                .unwrap()
                .columns
                .get_mut("ID")
                .unwrap()
                .nullable = false
        },
        |r| {
            r.formats
                .get_mut(&2)
                .unwrap()
                .fields
                .insert("REV".into(), SchemaField::Version(1));
        },
        |r| {
            r.confirmations.insert("stale".into());
        },
    ];
    for change in changes {
        let mut bad = plan.clone();
        change(
            bad.request
                .discovery
                .as_mut()
                .unwrap()
                .schemas
                .as_mut()
                .unwrap(),
        );
        bad.seal();
        assert!(bad.validate().is_err());
    }
}

#[test]
fn an_incompatible_change_cannot_be_authorized_by_breaking_or_an_approval() {
    let (mut plan, _) = transition(&[2]);
    let state = plan.request.discovery.as_mut().unwrap();
    let registry = state.schemas.as_mut().unwrap();
    let schema = registry.formats.get_mut(&2).unwrap();
    schema.columns.get_mut("REV").unwrap().ty = "TEXT".into();
    let raw = &mut state.intervals[0];
    raw.breaking = true;
    raw.batches[0].breaking = true;
    raw.batches[0].format = Some(schema.fingerprint(&raw.to.address, 2));
    plan.schema_changes = plan
        .definition
        .schema_changes(state, &plan.request.dialect)
        .unwrap();
    assert_eq!(
        plan.schema_changes[0].decision,
        SchemaDecision::Incompatible
    );
    plan.action = Action::MigrationRequired;
    plan.jobs.clear();
    plan.seal();
    plan.validate().unwrap();
    let state = plan.request.discovery.as_mut().unwrap();
    let registry = state.schemas.as_mut().unwrap();
    registry
        .confirmations
        .insert(plan.schema_changes[0].id.clone());
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn a_policy_change_does_not_change_foreign_key_layout_or_require_a_new_delivery() {
    assert!(serde_json::from_str::<SchemaPolicy>(r#""unchecked""#).is_err());
    let (mut plan, _) = facts::facts(followup(&[]));
    let applied = plan.definition.clone();
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    assert!(plan.definition.same_check_layout(&applied, 1));
    plan.seal();
    plan.validate().unwrap();
    plan.request.discovery.as_mut().unwrap().schemas = None;
    plan.seal();
    assert!(plan.validate().is_err());

    let (mut direct, _) = ingest();
    direct.definition.on_schema_change = SchemaPolicy::Stop;
    direct.seal();
    direct.validate().unwrap();
    direct.definition.slots[0].ty = "int".into();
    versioned(&mut direct, &[1]);
    direct.seal();
    direct.validate().unwrap();
    direct.request.discovery.as_mut().unwrap().schemas = None;
    direct.seal();
    assert!(direct.validate().is_err());
    direct.request.discovery = None;
    direct.definition.mode = Mode::Full;
    direct.definition.input = None;
    direct.seal();
    assert!(direct.validate().is_err());
}

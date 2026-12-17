use super::*;
use crate::engine;
fn transition(versions: &[u64]) -> (RefreshPlan, RefreshReceipt) {
    let (mut plan, receipt) = continued(
        versions
            .iter()
            .enumerate()
            .map(|(i, v)| {
                (
                    batch(
                        i as u64 + 2,
                        vec![part(1, if *v == 1 { 10 } else { 11 }, 0)],
                    ),
                    0,
                )
            })
            .collect(),
    );
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    refresh(&mut plan);
    (plan, receipt)
}
fn confirm(plan: &mut RefreshPlan, index: usize) {
    let id = plan.schema_changes[index].id.clone();
    registry(plan).confirmations.insert(id);
    refresh(plan);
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
    assert!(!first.differences.is_empty());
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
    receipt.history = plan.history_evidence().unwrap();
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
                .history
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
fn first_delivery_establishes_only_its_own_formats() {
    let (mut plan, _) = transition(&[1, 2]);
    let state = plan.request.discovery.as_mut().unwrap();
    state.previous = None;
    let raw = &mut state.intervals[0];
    raw.from = None;
    let r = state.history.as_mut().unwrap();
    r.previous.clear();
    r.formats.retain(|_, s| s.version == 1);
    r.batches[0].batch_id = 1;
    r.batches[1].batch_id = 2;
    refresh(&mut plan);
    assert_eq!(plan.schema_changes.len(), 1);
    assert_eq!(plan.schema_changes[0].batch_id, 2);
    assert_eq!(plan.schema_changes[0].decision, SchemaDecision::Stop);
}

#[test]
fn snowflake_requires_typed_columns_and_exact_quoted_names() {
    let (mut plan, _) = history(0);
    plan.request.dialect = "snowflake".into();
    plan.seal();
    assert!(plan.validate().is_err());
    for schema in registry(&mut plan).formats.values_mut() {
        for col in schema.layout.values_mut() {
            col.ty = if col.ty == "INTEGER" {
                "NUMBER(38,0)"
            } else {
                "VARCHAR"
            }
            .into();
        }
    }
    refresh(&mut plan);
    plan.validate().unwrap();
    let mut s = registry(&mut plan).formats[&10].clone();
    let validate = |s: &HistorySchema| {
        plan.definition
            .validate_history_schema(s, SchemaProfile::Snowflake)
    };
    let col = s.layout["LABEL"].clone();
    s.layout.insert("label".into(), col);
    validate(&s).unwrap();
    s.layout.remove("LABEL");
    assert!(validate(&s).is_err());
}

#[test]
fn mappings_cover_keys_and_payload_and_exclude_service_columns() {
    let (mut plan, _) = history(0);
    let mut s = registry(&mut plan).formats[&10].clone();
    let validate = |s: &HistorySchema| {
        plan.definition
            .validate_history_schema(s, SchemaProfile::Sqlite)
    };
    s.layout.insert("COMMENT".into(), s.layout["LABEL"].clone());
    validate(&s).unwrap();
    for slot in ["id", "VALUE"] {
        let mut bad = s.clone();
        bad.columns.remove(slot);
        assert!(validate(&bad).is_err());
    }
    for name in ["_batch_id", "id", "revision", "LABEL"] {
        let mut bad = s.clone();
        bad.layout.remove(name);
        assert!(validate(&bad).is_err());
    }
    for (slot, name) in [
        ("VALUE", "missing"),
        ("VALUE", "updated_at"),
        ("VALUE", "_batch_id"),
        ("B", "COMMENT"),
        ("revision", "COMMENT"),
    ] {
        let mut bad = s.clone();
        bad.columns.insert(slot.into(), name.into());
        assert!(validate(&bad).is_err());
    }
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
    let (mut later, _) = transition(&[2, 1]);
    let later = later.request.discovery.as_mut().unwrap();
    later.now += 60;
    later.pin.push('x');
    later.plan_id.push('x');

    assert_eq!(id, first(d, later));
    let mut other = d.clone();
    other.on_schema_change = SchemaPolicy::Compatible;
    assert_ne!(id, first(&other, state));
    let mut other = d.clone();
    other.contract.push('x');
    assert_ne!(id, first(&other, state));

    for change in [
        (|s: &mut Discovery| s.scope.role.push('x')) as fn(&mut Discovery),
        |s| s.history.as_mut().unwrap().batches[0].published_at += 1,
        |s| {
            s.previous
                .as_mut()
                .unwrap()
                .history
                .as_mut()
                .unwrap()
                .digest = fingerprint(&42)
        },
        |s| {
            s.intervals[0].from.as_mut().unwrap().generation.push('x');
            s.intervals[0].to.generation.push('x');
        },
        |s| {
            s.history
                .as_mut()
                .unwrap()
                .formats
                .get_mut(&11)
                .unwrap()
                .address
                .table
                .push('x')
        },
        |s| {
            let r = s.history.as_mut().unwrap();
            let schema = r.formats.get_mut(&10).unwrap();
            schema.address.table.push('x');
            r.previous.insert(1, schema.reference(&address("raw"), 10));
            s.previous
                .as_mut()
                .unwrap()
                .history
                .as_mut()
                .unwrap()
                .latest = r.previous.clone();
        },
    ] {
        let mut changed = state.clone();
        change(&mut changed);
        changed.intervals[0].batches = changed
            .history
            .as_ref()
            .unwrap()
            .summaries(&address("raw"))
            .unwrap();
        assert_ne!(id, first(d, &changed));
    }
}

#[test]
fn registry_requires_exact_coverage_of_predecessor_and_selected_batches() {
    let (mut plan, _) = transition(&[2]);
    plan.definition.on_schema_change = SchemaPolicy::Compatible;
    refresh(&mut plan);
    plan.validate().unwrap();
    let changes: &[fn(&mut HistoryRegistry)] = &[
        |r| r.previous.clear(),
        |r| r.previous.get_mut(&1).unwrap().schema_version += 1,
        |r| r.previous.get_mut(&1).unwrap().format.clear(),
        |r| {
            r.formats.remove(&10);
        },
        |r| {
            r.formats.insert(3, r.formats[&10].clone());
        },
        |r| r.formats.get_mut(&11).unwrap().address.table.push('x'),
        |r| {
            r.formats
                .get_mut(&10)
                .unwrap()
                .layout
                .get_mut("id")
                .unwrap()
                .nullable = true
        },
        |r| {
            r.formats
                .get_mut(&11)
                .unwrap()
                .columns
                .insert("revision".into(), "id".into());
        },
        |r| {
            r.confirmations.insert("stale".into());
        },
    ];
    for change in changes {
        let mut bad = plan.clone();
        change(registry(&mut bad));
        bad.seal();
        assert!(bad.validate().is_err());
    }
}

#[test]
fn an_incompatible_change_cannot_be_authorized_by_breaking_or_an_approval() {
    let (mut plan, _) = transition(&[2]);
    let r = registry(&mut plan);
    let schema = r.formats.get_mut(&11).unwrap();
    schema.layout.get_mut("NEW_LABEL").unwrap().ty = "INTEGER".into();
    schema.layout.get_mut("NEW_LABEL").unwrap().nullable = true;
    r.batches[0].breaking = true;
    refresh(&mut plan);
    let c = &plan.schema_changes[0];
    assert_eq!(c.decision, SchemaDecision::Incompatible);
    assert!(!c.differences.is_empty());
    plan.action = Action::MigrationRequired;
    plan.jobs.clear();
    plan.seal();
    plan.validate().unwrap();
    confirm(&mut plan, 0);
    assert!(plan.validate().is_err());
}

#[test]
fn a_policy_change_does_not_change_foreign_key_layout_or_require_a_new_delivery() {
    assert!(serde_json::from_str::<SchemaPolicy>(r#""unchecked""#).is_err());
    let (mut plan, _) = continued(vec![]);
    let applied = plan.definition.clone();
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    assert!(plan.definition.same_check_layout(&applied, 1));
    plan.seal();
    plan.validate().unwrap();
    plan.request.discovery.as_mut().unwrap().history = None;
    plan.seal();
    assert!(plan.validate().is_err());
    plan.request.discovery = None;
    plan.definition.mode = Mode::Full;
    plan.definition.input = None;
    plan.definition.history = None;
    plan.version = VERSION;
    plan.seal();
    assert!(plan.validate().is_err());
}

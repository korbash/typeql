use super::*;
use typeql_protocol::refresh::HistoryContract;

fn history() -> Definition {
    let mut d = source();
    d.key = vec!["id".into(), "revision".into()];
    d.slots[0].name = "id".into();
    d.refresh_semantics = Some(RefreshSemantics::V2);
    for role in ["revision", "GENERATION", "BATCH_ID", "VERSION"] {
        d.slots.push(Slot {
            nullable: role == "VERSION",
            ..slot(role, role)
        });
    }
    d.history = Some(HistoryContract {
        identity: "deal.id:Integer,revision:Integer".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        version: "VERSION".into(),
        generation: "GENERATION".into(),
        batch_id: "BATCH_ID".into(),
        branches: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("BUYER_ID".into(), false)])),
        ]),
        branch_formulas: BTreeMap::from([
            (0, BTreeMap::new()),
            (1, BTreeMap::from([("BUYER_ID".into(), "V1.buyer".into())])),
        ]),
    });
    d
}

fn switch(old: &Definition, new: &Definition) -> Decision {
    let mut state = applied(old);
    let mut new = new.clone();
    new.input = Some(address("RESTARTED"));
    let input = &mut state.intervals[0];
    input.to = position("RESTARTED", 1);
    input.to.generation = "two".into();
    input.from = None;
    input.batches.push(batch(1));
    decide(&new, Some(&state), false, true, &[]).unwrap()
}

#[test]
fn reset_requires_the_complete_history_identity_and_an_initial_delta() {
    let old = history();
    let reset = |new| switch(&old, new).action;
    assert_eq!(reset(&old), Action::Reset);

    let mut changed = old.clone();
    changed.history.as_mut().unwrap().identity = "independent family".into();
    assert_eq!(reset(&changed), Action::MigrationRequired);
    let mut changed = old.clone();
    changed
        .slots
        .iter_mut()
        .find(|s| s.name == "revision")
        .unwrap()
        .ty = "Time".into();
    assert_eq!(reset(&changed), Action::MigrationRequired);
    let mut changed = old.clone();
    changed.slots[0].formula = "another key role".into();
    assert_eq!(reset(&changed), Action::MigrationRequired);
    let mut changed = old.clone();
    changed.history.as_mut().unwrap().branches.remove(&1);
    assert_eq!(reset(&changed), Action::MigrationRequired);
}

#[test]
fn only_new_versions_can_introduce_a_field_without_archived_values() {
    let old = history();
    let mut new = old.clone();
    new.slots.push(slot("CURRENCY", "currency"));
    let h = new.history.as_mut().unwrap();
    h.branches
        .insert(3, BTreeMap::from([("CURRENCY".into(), false)]));
    h.branch_formulas.insert(
        3,
        BTreeMap::from([("CURRENCY".into(), "V3.currency".into())]),
    );
    let decision = plan(&new, &applied(&old));
    assert_eq!(decision.action, Action::Ingest);
    assert_eq!(decision.migration.added, ["CURRENCY"]);
    assert!(decision.migration.copies.is_empty());
    assert!(decision.migration.transitions);

    let h = new.history.as_mut().unwrap();
    h.branches
        .get_mut(&1)
        .unwrap()
        .insert("CURRENCY".into(), true);
    h.branch_formulas
        .get_mut(&1)
        .unwrap()
        .insert("CURRENCY".into(), "V1.currency".into());
    assert_eq!(plan(&new, &applied(&old)).action, Action::MigrationRequired);
}

#[test]
fn nullable_version_copy_retains_live_tags_outside_branch_payloads() {
    let old = history();
    let mut new = old.clone();
    new.slots.push(slot("VER2", "VERSION"));
    let decision = plan(&new, &applied(&old));
    assert_eq!(decision.action, Action::Ingest);
    assert_eq!(decision.migration.copies["VER2"], "VERSION");
}

#[test]
fn copied_columns_require_the_same_equation_and_coverage() {
    let old = history();
    let mut new = old.clone();
    new.slots.push(slot("ANOTHER_BUYER", "buyer"));
    let h = new.history.as_mut().unwrap();
    h.branches
        .get_mut(&1)
        .unwrap()
        .insert("ANOTHER_BUYER".into(), false);
    h.branch_formulas
        .get_mut(&1)
        .unwrap()
        .insert("ANOTHER_BUYER".into(), "V1.buyer".into());
    let decision = plan(&new, &applied(&old));
    assert_eq!(decision.action, Action::Ingest);
    assert_eq!(decision.migration.copies["ANOTHER_BUYER"], "BUYER_ID");

    new.history
        .as_mut()
        .unwrap()
        .branch_formulas
        .get_mut(&1)
        .unwrap()
        .insert("ANOTHER_BUYER".into(), "V1.seller".into());
    assert_eq!(plan(&new, &applied(&old)).action, Action::MigrationRequired);
}

#[test]
fn predicate_changes_require_an_archive_check_even_on_an_empty_interval() {
    let old = history();
    let mut new = old.clone();
    new.history
        .as_mut()
        .unwrap()
        .branch_formulas
        .get_mut(&1)
        .unwrap()
        .insert("BUYER_ID".into(), "buyer when paid".into());
    let decision = plan(&new, &applied(&old));
    assert_eq!(decision.action, Action::Ingest);
    assert!(decision.migration.transitions);
    assert_eq!(plan(&old, &applied(&old)).action, Action::Verify);
}

fn next_delivery(d: &Definition) -> Discovery {
    let mut state = applied(d);
    state.intervals[0].to.version += 1;
    state.intervals[0].batches.push(batch(42));
    state
}

fn with_discount(mut d: Definition) -> Definition {
    d.slots.push(slot("DISCOUNT", "discount when version >= 3"));
    let h = d.history.as_mut().unwrap();
    h.branches
        .insert(3, BTreeMap::from([("DISCOUNT".into(), false)]));
    h.branch_formulas.insert(
        3,
        BTreeMap::from([("DISCOUNT".into(), "V3.discount".into())]),
    );
    d
}

#[test]
fn schema_policy_changes_do_not_require_draining_pending_deliveries() {
    use typeql_protocol::refresh::SchemaPolicy;
    for (before, after) in [
        (SchemaPolicy::Stop, SchemaPolicy::Compatible),
        (SchemaPolicy::Compatible, SchemaPolicy::Stop),
    ] {
        let mut d = history();
        d.on_schema_change = before;
        let state = next_delivery(&d);
        d.on_schema_change = after;
        let decision = plan(&d, &state);
        assert_eq!(decision.action, Action::Ingest);
        assert_eq!(decision.migration, Migration::default());
    }
}

#[test]
fn a_new_format_preserves_identity_but_a_new_declaration_does_not() {
    let old = with_discount(history());
    let state = next_delivery(&old);
    let new_format = plan(&old, &state);
    assert_eq!(new_format.action, Action::Ingest);
    assert_eq!(new_format.migration, Migration::default());
    for change in 0..4 {
        let mut edited = old.clone();
        match change {
            0 => edited.history.as_mut().unwrap().identity = "order.id".into(),
            1 => {
                edited
                    .history
                    .as_mut()
                    .unwrap()
                    .branch_formulas
                    .get_mut(&3)
                    .unwrap()
                    .insert("DISCOUNT".into(), "V3.other".into());
                edited.slots.last_mut().unwrap().formula = "other discount".into();
            }
            2 => edited.history.as_mut().unwrap().revision = "BATCH_ID".into(),
            _ => edited.slots.last_mut().unwrap().ty = "text".into(),
        }
        let decision = plan(&edited, &state);
        assert_eq!(decision.action, Action::MigrationRequired, "change {change}");
        assert!(!decision.migration.incompatible.is_empty(), "change {change}");
    }
    assert_eq!(
        plan(&old, &applied(&source())).action,
        Action::MigrationRequired
    );
}

#[test]
fn source_generation_requires_a_new_address_and_an_initial_delivery() {
    let mut new = history();
    let mut state = applied(&new);
    let reset = |def: &Definition, state: &Discovery| {
        decide(def, Some(state), false, true, &[]).unwrap().action
    };
    assert_eq!(reset(&new, &state), Action::MigrationRequired);
    new.input = Some(address("RAW_V2"));
    state.intervals[0].from = None;
    state.intervals[0].to = position("RAW_V2", 1);
    state.intervals[0].batches.push(batch(1));
    assert_eq!(plan(&new, &state).action, Action::MigrationRequired);
    assert_eq!(reset(&new, &state), Action::Reset);
    assert!(decide(&new, Some(&state), true, false, &[]).is_err());
    assert!(decide(&target(), None, false, true, &[]).is_err());
}

#[test]
fn source_checks_distinguish_early_discovery_and_verified_noop() {
    let def = history();
    let mut state = applied(&def);
    assert_eq!(plan(&def, &state).action, Action::Verify);
    state.previous = None;
    state.intervals[0].from = None;
    state.intervals[0].to.version = 0;
    assert_eq!(plan(&def, &state).action, Action::Unavailable);
    state.intervals[0].to.version = 1;
    state.intervals[0].batches.push(batch(1));
    assert_eq!(plan(&def, &state).action, Action::Ingest);
}

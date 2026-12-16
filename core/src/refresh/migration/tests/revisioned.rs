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

fn switch(old: &Definition, new: &Definition, kind: BatchKind) -> Decision {
    let mut state = applied(old);
    let mut new = new.clone();
    new.input = Some(address("RESTARTED"));
    let input = &mut state.intervals[0];
    input.to = position("RESTARTED", 1);
    input.to.generation = "two".into();
    input.from = None;
    input.batches.push(batch(1, kind));
    decide(&new, Some(&state), false, true, &[]).unwrap()
}

#[test]
fn reset_requires_the_complete_history_identity_and_an_initial_snapshot() {
    let old = history();
    let reset = |new| switch(&old, new, BatchKind::Snapshot).action;
    assert_eq!(reset(&old), Action::Reset);
    assert_eq!(
        switch(&old, &old, BatchKind::Delta).action,
        Action::MigrationRequired
    );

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
fn legacy_snapshots_cannot_supply_revisions_or_a_verified_boundary() {
    for old in [facts(), source()] {
        let migration = switch(&old, &history(), BatchKind::Snapshot);
        assert_eq!(migration.action, Action::MigrationRequired);
        assert!(migration.diagnostics.iter().any(|d| d.contains("boundary")));
        assert_eq!(
            switch(&history(), &old, BatchKind::Snapshot).action,
            Action::MigrationRequired
        );
    }
    let old = history();
    let mut missing = next_delivery(&old, BatchKind::Snapshot);
    missing.intervals[0].history = false;
    assert_eq!(plan(&old, &missing).action, Action::Unavailable);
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

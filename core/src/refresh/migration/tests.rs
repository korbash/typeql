mod revisioned;
use super::*;
use typeql_protocol::refresh::{
    AccessScope, Batch, Capabilities, Counters, Interval, Position, RefreshSemantics, Slot, VERSION,
};

fn address(table: &str) -> Address {
    Address {
        database: "dwh".into(),
        table: table.into(),
    }
}

fn position(table: &str, version: u64) -> Position {
    Position {
        address: address(table),
        generation: "one".into(),
        version,
    }
}

fn slot(name: &str, formula: &str) -> Slot {
    Slot {
        name: name.into(),
        ty: "Integer".into(),
        nullable: name != "ID",
        formula: formula.into(),
    }
}

fn target() -> Definition {
    Definition {
        target: "dwh.TOTALS".into(),
        fact: None,
        history: None,
        refresh_semantics: None,
        catalogs: Default::default(),
        address: address("TOTALS"),
        key: vec!["ID".into()],
        fixed_key_role: None,
        key_proof: None,
        on_schema_change: Default::default(),
        single_row: None,
        domain: "paid.buyers".into(),
        slots: vec![
            slot("ID", "buyer"),
            slot("TOTAL", "sum"),
            slot("DEALS", "count"),
        ],
        contract: String::new(),
        input: None,
        mode: Mode::Incremental,
        every: Some(3600),
        max_lag: None,
    }
}

fn source() -> Definition {
    Definition {
        target: "dwh.DEALS".into(),
        address: address("DEALS"),
        input: Some(address("RAW")),
        domain: "deals".into(),
        contract: "immutable_buyer".into(),
        mode: Mode::Ingest,
        every: None,
        slots: vec![slot("ID", "deal_id"), slot("BUYER_ID", "buyer")],
        ..target()
    }
}

fn facts() -> Definition {
    let mut d = source();
    d.slots.extend([
        Slot {
            ty: "int".into(),
            nullable: false,
            ..slot("VERSION", "version")
        },
        Slot {
            ty: "timestamp".into(),
            nullable: false,
            ..slot("INGESTED_AT", "ingested_at")
        },
    ]);
    d.fact = Some(typeql_protocol::refresh::FactContract {
        version: "VERSION".into(),
        ingested_at: "INGESTED_AT".into(),
        identity: "deal.id".into(),
        key: vec!["ID".into()],
        fixed: None,
        properties: d
            .slots
            .iter()
            .map(|s| (s.name.clone(), s.formula.clone()))
            .collect(),
        declarations: Default::default(),
    });
    d.refresh_semantics = Some(RefreshSemantics::V2);
    d
}

fn with_discount(mut d: Definition) -> Definition {
    d.slots.push(slot("DISCOUNT", "discount when version >= 3"));
    d.fact
        .as_mut()
        .unwrap()
        .properties
        .insert("DISCOUNT".into(), "deal.discount".into());
    d
}

fn next_delivery(d: &Definition, kind: BatchKind) -> Discovery {
    let mut state = applied(d);
    state.intervals[0].to.version += 1;
    state.intervals[0].batches.push(Batch {
        schema_version: Some(2),
        format: Some("new format".into()),
        ..batch(42, kind)
    });
    state
}

fn applied(old: &Definition) -> Discovery {
    let scope = AccessScope {
        connection: "test".into(),
        role: "owner".into(),
        policy: "all".into(),
    };
    let to = position(if old.input.is_some() { "RAW" } else { "DEALS" }, 41);
    Discovery {
        version: VERSION,
        schemas: None,
        history: None,
        available_through: None,
        plan_id: "discover".into(),
        scope: scope.clone(),
        pin: "pinned".into(),
        capabilities: Capabilities {
            pinned_reads: true,
            consistent_inputs: true,
            transactions: true,
            atomic_switch: false,
        },
        now: 4601,
        previous: Some(RefreshReceipt {
            history: None,
            version: VERSION,
            plan_id: "applied".into(),
            scope,
            definition: old.clone(),
            read_equations: vec![],
            order_independent: false,
            predecessor: None,
            publication: position(&old.address.table, 1),
            positions: vec![to.clone()],
            ancestors: vec![],
            breaking: false,
            completed_at: 1000,
            counters: Counters::default(),
            results: vec![],
        }),
        intervals: vec![Interval {
            publications: vec![],
            volume: None,
            from: Some(to.clone()),
            to,
            definition: old.input.is_none().then(source),
            history: true,
            ancestors: vec![],
            breaking: false,
            lag: Some(15),
            batches: vec![],
        }],
    }
}

fn batch(batch_id: u64, kind: BatchKind) -> Batch {
    Batch {
        batch_id,
        kind,
        breaking: false,
        rows: 0,
        published_at: 100,
        published_at_nanos: 0,
        schema_version: None,
        format: None,
        fingerprint: "digest".into(),
    }
}

fn plan(definition: &Definition, state: &Discovery) -> Decision {
    decide(definition, Some(state), false, false, &[]).unwrap()
}

#[test]
fn schema_policy_changes_do_not_require_draining_pending_deltas() {
    use typeql_protocol::refresh::SchemaPolicy;
    for (before, after) in [
        (SchemaPolicy::Stop, SchemaPolicy::Compatible),
        (SchemaPolicy::Compatible, SchemaPolicy::Stop),
    ] {
        let mut d = facts();
        d.on_schema_change = before;
        let state = next_delivery(&d, BatchKind::Delta);
        d.on_schema_change = after;
        let decision = plan(&d, &state);
        assert_eq!(decision.action, Action::Ingest);
        assert_eq!(decision.migration, Migration::default());
    }
}

#[test]
fn a_changed_filter_needs_evidence_for_both_selected_keys() {
    let mut old = target();
    let mut new = old.clone();
    let proof = |d: &Definition| typeql_protocol::refresh::KeyProof {
        identity: "Sale.id".into(),
        formula: d.slots[0].formula.clone(),
    };
    new.key_proof = Some(proof(&new));
    // Installing evidence alone must not invalidate an old receipt.
    assert!(plan(&new, &applied(&old)).migration.incompatible.is_empty());
    new.domain = "another filter".into();
    new.slots[0].formula = "the same id on another filter".into();
    new.key_proof = Some(proof(&new));
    assert_eq!(plan(&new, &applied(&old)).action, Action::FullRequired);
    old.key_proof = Some(proof(&old));
    let result = plan(&new, &applied(&old));
    assert_eq!(result.action, Action::Incremental);
    assert!(result.migration.membership);
    assert!(result.migration.backfill.is_empty());
    new.key_proof.as_mut().unwrap().identity = "Sale.order_no".into();
    assert_eq!(plan(&new, &applied(&old)).action, Action::FullRequired);
}

#[test]
fn a_different_fixed_tuple_role_cannot_reuse_the_physical_row_address() {
    let mut def = facts();
    def.fixed_key_role = Some("tenant A".into());
    def.slots[0].nullable = true;
    def.fact.as_mut().unwrap().properties.remove("ID");
    let state = next_delivery(&def, BatchKind::Delta);
    assert_eq!(plan(&def, &state).action, Action::Ingest);
    def.fixed_key_role = Some("tenant B".into());
    let decision = plan(&def, &state);
    assert_eq!(decision.action, Action::MigrationRequired);
    assert!(decision
        .migration
        .incompatible
        .iter()
        .any(|s| s.contains("row key layout")));
}

#[test]
fn nullable_properties_can_continue_deltas_without_weakening_prior_rules() {
    let old = facts();
    let state = next_delivery(&old, BatchKind::Delta);
    let mut new = with_discount(old.clone());
    // A standalone decision has only fingerprints. Only the model reader
    // can confirm the new property was absent from the retained equations.
    assert_eq!(plan(&new, &state).action, Action::MigrationRequired);
    let apply = |new: &Definition, projection: &str| {
        let baseline = SourceBaseline {
            transitions: projection.into(),
            additions: BTreeMap::from([("DISCOUNT".into(), PropertyBaseline::Independent)]),
        };
        decide_with_baseline(new, Some(&state), false, false, &[], Some(&baseline)).unwrap()
    };
    let extended = apply(&new, &old.contract);
    assert_eq!(extended.action, Action::Ingest);
    assert_eq!(extended.migration.added, ["DISCOUNT"]);
    assert_eq!(extended.migration.backfill, ["DISCOUNT"]);
    assert!(!extended.migration.transitions);
    new.contract = "new discount rule".into();
    let projected = apply(&new, &old.contract);
    assert_eq!(projected.action, Action::Ingest);
    assert!(!projected.migration.transitions);
    assert_eq!(
        apply(&new, "changed existing rules").action,
        Action::MigrationRequired
    );
    new.slots.last_mut().unwrap().nullable = false;
    assert_eq!(apply(&new, &old.contract).action, Action::MigrationRequired);
}

#[test]
fn repeated_property_copies_prior_observations_instead_of_assuming_null() {
    let old = with_discount(facts());
    let mut new = old.clone();
    let mut alias = old.slots.last().unwrap().clone();
    alias.name = "ANOTHER".into();
    new.slots.push(alias);
    new.fact
        .as_mut()
        .unwrap()
        .properties
        .insert("ANOTHER".into(), "deal.discount".into());
    for state in [applied(&old), next_delivery(&old, BatchKind::Delta)] {
        let extension = plan(&new, &state);
        assert_eq!(extension.action, Action::Ingest);
        assert_eq!(extension.migration.copies["ANOTHER"], "DISCOUNT");
    }

    // A changed condition or a different physical carrier cannot justify
    // reusing an old observation just from the property's name.
    let mut changed = new.clone();
    changed.slots.last_mut().unwrap().formula = "different condition".into();
    assert_eq!(
        plan(&changed, &applied(&old)).action,
        Action::MigrationRequired
    );
    new.slots.last_mut().unwrap().nullable = false;
    assert_eq!(plan(&new, &applied(&old)).action, Action::MigrationRequired);
}

#[test]
fn recheck_both_directions_of_a_condition_even_without_a_delivery() {
    let mut old = with_discount(facts());
    for next in ["discount when version >= 2", "discount when version >= 4"] {
        let mut new = old.clone();
        new.slots.last_mut().unwrap().formula = next.into();
        let pending = plan(&new, &applied(&old));
        assert_eq!(pending.action, Action::Ingest);
        assert_eq!(pending.migration.backfill, ["DISCOUNT"]);
        assert!(pending.migration.added.is_empty());
        assert!(!pending.migration.transitions);
        assert_eq!(
            plan(&new, &next_delivery(&old, BatchKind::Delta)).action,
            Action::MigrationRequired
        );
        let replacement = plan(&new, &next_delivery(&old, BatchKind::Snapshot));
        assert_eq!(replacement.action, Action::Ingest);
        assert!(replacement
            .diagnostics
            .iter()
            .any(|s| s.contains("replacement snapshot")));
        assert_eq!(plan(&new, &applied(&new)).action, Action::Verify);
        old = new;
    }
}

#[test]
fn a_new_format_preserves_identity_but_a_new_declaration_does_not() {
    let old = with_discount(facts());
    let state = next_delivery(&old, BatchKind::Delta);
    let new_format = plan(&old, &state);
    assert_eq!(new_format.action, Action::Ingest);
    assert_eq!(new_format.migration, Migration::default());
    for change in 0..5 {
        let mut edited = old.clone();
        let fact = edited.fact.as_mut().unwrap();
        match change {
            0 => fact.identity = "order.id".into(),
            1 => {
                fact.properties
                    .insert("DISCOUNT".into(), "other.discount".into());
                edited.slots.last_mut().unwrap().formula = "other discount".into();
            }
            2 => fact.ingested_at = "SEEN".into(),
            3 => edited.slots.last_mut().unwrap().ty = "text".into(),
            _ => edited.fact = None,
        }
        let decision = plan(&edited, &state);
        assert_eq!(decision.action, Action::MigrationRequired);
        assert!(!decision.migration.incompatible.is_empty());
    }
    assert_eq!(
        plan(&old, &applied(&source())).action,
        Action::MigrationRequired
    );
}

#[test]
fn a_reset_preserves_first_ingestion_only_on_matching_typed_keys() {
    let old = facts();
    let mut state = applied(&old);
    let raw = &mut state.intervals[0];
    raw.from = None;
    raw.to = position("RAW_V2", 1);
    raw.batches.push(Batch {
        schema_version: Some(1),
        format: Some("snapshot".into()),
        ..batch(1, BatchKind::Snapshot)
    });
    let mut new = old.clone();
    new.input = Some(address("RAW_V2"));
    assert_eq!(plan(&new, &state).action, Action::MigrationRequired);
    let reset = |d: &Definition| decide(d, Some(&state), false, true, &[]).unwrap();
    let carry = reset(&new);
    assert_eq!(carry.action, Action::Reset);
    assert!(carry
        .diagnostics
        .iter()
        .any(|s| s.contains("including absent facts")));
    new.fact.as_mut().unwrap().identity = "new key".into();
    let boundary = reset(&new);
    assert_eq!(boundary.action, Action::Reset);
    assert!(boundary
        .diagnostics
        .iter()
        .any(|s| s.contains("new history boundary")));
}

#[test]
fn only_consumers_of_new_or_redefined_properties_need_their_stored_result_rechecked() {
    let mut report = target();
    let mut state = applied(&report);
    state.intervals[0].to.version += 1;
    state.intervals[0].definition = Some(with_discount(facts()));
    let column = |name: &str, used| ReadEquation {
        address: address("DEALS"),
        columns: vec![name.into()],
        formula: name.into(),
        fingerprint: name.into(),
        used,
    };
    let old = vec![column("AMOUNT", true), column("VERSION", false)];
    state.previous.as_mut().unwrap().read_equations = old.clone();
    let mut reads = old;
    reads.push(column("DISCOUNT", false));
    let independent = decide(&report, Some(&state), false, false, &reads).unwrap();
    assert_eq!(independent.action, Action::Incremental);
    assert_eq!(independent.migration, Migration::default());
    report.slots[1].formula = "sum_discounts".into();
    reads[1].used = true;
    reads[2].used = true;
    let revised = decide(&report, Some(&state), false, false, &reads).unwrap();
    assert_eq!(revised.action, Action::Incremental);
    assert!(revised.migration.membership);
    assert_eq!(revised.migration.backfill, ["TOTAL", "DEALS"]);
}

#[test]
fn legacy_derived_results_require_an_independent_comparison_even_without_table_reads() {
    let mut def = target();
    let mut state = applied(&def);
    def.refresh_semantics = Some(RefreshSemantics::V2);
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
    state.intervals[0].to.version += 1;
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
    state.intervals.clear();
    state.previous.as_mut().unwrap().positions.clear();
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
    let full = |d: &Definition| decide(d, Some(&state), true, false, &[]).unwrap().action;
    assert_eq!(full(&def), Action::Full);
    def.slots[0].formula = "other key".into();
    assert_eq!(full(&def), Action::Reset);
}

#[test]
fn a_legacy_numeric_source_can_still_prove_identity_for_fk_checks() {
    let mut old = source();
    old.slots[0].ty = "decimal".into();
    let mut new = old.clone();
    new.refresh_semantics = Some(RefreshSemantics::V2);
    assert_ne!(new, old);
    assert!(new.same_check_layout(&old, 3));
    new.slots[0].formula = "another key".into();
    assert!(!new.same_check_layout(&old, 3));
}

#[test]
fn legacy_explicit_unit_checks_require_the_verified_size() {
    use typeql_protocol::refresh::SingleRow;
    let old = source();
    let mut new = old.clone();
    new.contract = "new rules".into();
    assert!(new.same_check_layout(&old, 0));
    new.single_row = Some(SingleRow::Required);
    assert!(!new.same_check_layout(&old, 0));
    assert!(new.same_check_layout(&old, 1));
    assert!(!new.same_check_layout(&old, 2));
    new.input = Some(address("RAW_V2"));
    assert!(!new.same_check_layout(&old, 1));
}

#[test]
fn discovery_distinguishes_static_initial_and_successful_verification() {
    let def = target();
    let mut state = applied(&def);
    let initial = decide(&def, None, false, false, &[]).unwrap();
    assert_eq!(initial.action, Action::Incremental);
    assert_eq!(initial.schedule, None);
    let periodic = plan(&def, &state);
    assert_eq!(periodic.action, Action::Verify);
    assert_eq!(
        periodic.schedule.unwrap(),
        Schedule {
            deadline: Some(4600),
            due: true,
            overdue: true,
            lag: Some(15),
        }
    );
    state.previous = None;
    state.intervals[0].from = None;
    state.intervals[0].history = false;
    state.intervals[0].lag = None;
    let first = plan(&def, &state);
    assert_eq!(first.action, Action::Initial);
    assert_eq!(
        first.schedule.unwrap(),
        Schedule {
            deadline: Some(4601),
            due: true,
            overdue: false,
            lag: None,
        }
    );
}

#[test]
fn settings_only_use_last_success_and_leave_values_alone() {
    let mut new = target();
    let state = applied(&new);
    new.every = Some(7200);
    new.max_lag = Some(0);
    let decision = plan(&new, &state);
    assert_eq!(decision.migration, Migration::default());
    let schedule = decision.schedule.unwrap();
    assert_eq!(schedule.deadline, Some(8200));
    assert!(!schedule.due);
    new.every = Some(u64::MAX);
    assert!(decide(&new, Some(&state), false, false, &[]).is_err());
}

#[test]
fn compare_applied_revision_even_after_multiple_edits_or_failed_publish() {
    let mut edited = target();
    let state = applied(&edited);
    edited.slots.push(slot("MAX", "max"));
    edited.slots[1].formula = "sum_discounts".into();
    let attempted = plan(&edited, &state);
    assert_eq!(attempted.migration.added, ["MAX"]);
    assert_eq!(attempted.migration.backfill, ["TOTAL", "MAX"]);
    assert!(!attempted.migration.membership);
    assert!(!attempted.migration.transitions);
    assert_eq!(attempted.action, Action::Incremental);

    // Failed publication leaves the executor's receipt unchanged.
    edited.slots[1].formula = "sum".into();
    let retry = plan(&edited, &state);
    assert_eq!(retry.migration.added, ["MAX"]);
    assert_eq!(retry.migration.backfill, ["MAX"]);
    let published = applied(&edited);
    assert_eq!(plan(&edited, &published).action, Action::Verify);
    edited.domain = "refunded.buyers".into();
    edited.slots[3].formula = "min".into();
    let changed = plan(&edited, &published);
    assert!(changed.migration.membership);
    assert!(changed.migration.added.is_empty());
    assert_eq!(changed.migration.backfill, ["MAX"]);
}

#[test]
fn physical_addition_upstream_does_not_invalidate_consumer_formulas() {
    let def = target();
    let mut state = applied(&def);
    let input = &mut state.intervals[0];
    input.to.version += 1;
    input
        .definition
        .as_mut()
        .unwrap()
        .slots
        .push(slot("EXTRA", "amount"));
    let decision = plan(&def, &state);
    assert_eq!(decision.action, Action::Incremental);
    assert_eq!(decision.migration, Migration::default());
}

#[test]
fn old_snapshot_requires_proof_for_every_selected_equation() {
    let def = target();
    let mut state = applied(&def);
    let equation = |column: &str, formula: &str, used: bool| ReadEquation {
        used,
        address: address("DEALS"),
        columns: vec![column.into()],
        formula: formula.into(),
        fingerprint: format!("decimal:{formula}"),
    };
    let amount = equation("A", "amount", true);
    let tax = equation("B", "tax", false);
    let action = |state: &Discovery, eq: &[ReadEquation], full| {
        decide(&def, Some(state), full, false, eq).unwrap().action
    };
    let prior = [amount.clone(), tax.clone()];
    assert_eq!(action(&state, &prior, false), Action::FullRequired);
    state.previous.as_mut().unwrap().read_equations = prior.to_vec();
    assert_eq!(action(&state, &prior, false), Action::Verify);
    let swapped = [equation("A", "tax", false), equation("B", "amount", true)];
    assert_eq!(action(&state, &swapped, false), Action::FullRequired);
    assert_eq!(action(&state, &swapped, true), Action::Full);
    let mut revised = prior.clone();
    revised[0].fingerprint.push_str("different domain");
    assert_eq!(action(&state, &revised, false), Action::FullRequired);
    assert_eq!(action(&state, &revised, true), Action::Full);

    state.intervals[0].to.version += 1;
    // A previous calculation under older refresh rules still needs an
    // independent baseline when the input advanced at the same time.
    assert_eq!(action(&state, &revised, false), Action::FullRequired);
    assert_eq!(action(&state, &revised, true), Action::Full);
    let mut added = vec![amount, tax, equation("C", "cost", false)];
    assert_eq!(action(&state, &added, false), Action::Incremental);
    added[2].used = true;
    assert_eq!(action(&state, &added, false), Action::FullRequired);
    added[2] = equation("C", "amount", true);
    added[0].used = false;
    assert_eq!(action(&state, &added, false), Action::Incremental);
    added[2].fingerprint = "integer:amount".into();
    assert_eq!(action(&state, &added, false), Action::FullRequired);
    // Unlike a new column, an existing column cannot be substituted in
    // the old physical snapshot just because its new formula is identical.
    let rebound = [
        equation("A", "amount", false),
        equation("B", "amount", true),
    ];
    assert_eq!(action(&state, &rebound, false), Action::FullRequired);
}

#[test]
fn incompatible_layout_or_identity_never_silently_overwrites_a_generation() {
    let mut def = target();
    def.mode = Mode::Full;
    let state = applied(&def);
    for change in 0..5 {
        let mut edited = def.clone();
        match change {
            0 => edited.slots[0].formula = "country".into(),
            1 => edited.slots[1].nullable = false,
            2 => edited.slots[1].name = "AMOUNT".into(),
            3 => edited.slots[1].ty = "String".into(),
            _ => edited.key.push("DEALS".into()),
        }
        let decision = plan(&edited, &state);
        assert!(!decision.migration.incompatible.is_empty());
        assert_eq!(decision.action, Action::FullRequired);
        assert_eq!(
            decide(&edited, Some(&state), true, false, &[])
                .unwrap()
                .action,
            Action::Reset
        );
    }
    def.address = address("OTHER");
    assert_eq!(
        decide(&def, Some(&state), true, false, &[]).unwrap().action,
        Action::MigrationRequired
    );
}

#[test]
fn future_transition_rules_require_a_clean_boundary_and_state_check() {
    let mut edited = source();
    let mut state = applied(&edited);
    edited.contract = "new_graph".into();
    let decision = plan(&edited, &state);
    assert!(decision.migration.transitions);
    assert!(decision.migration.backfill.is_empty());
    assert_eq!(decision.action, Action::Ingest);
    state.intervals[0].batches.push(batch(42, BatchKind::Delta));
    state.intervals[0].to.version += 1;
    assert_eq!(plan(&edited, &state).action, Action::MigrationRequired);
}

#[test]
fn source_generation_requires_new_address_and_confirmed_initial_snapshot() {
    let mut new = source();
    let mut state = applied(&new);
    let reset = |def: &Definition, state: &Discovery| {
        decide(def, Some(state), false, true, &[]).unwrap().action
    };
    assert_eq!(reset(&new, &state), Action::MigrationRequired);
    new.input = Some(address("RAW_V2"));
    state.intervals[0].from = None;
    state.intervals[0].to = position("RAW_V2", 1);
    state.intervals[0].batches.push(batch(1, BatchKind::Delta));
    assert_eq!(reset(&new, &state), Action::MigrationRequired);
    state.intervals[0].batches[0].kind = BatchKind::Snapshot;
    assert_eq!(plan(&new, &state).action, Action::MigrationRequired);
    assert_eq!(reset(&new, &state), Action::Reset);
    assert!(decide(&new, Some(&state), true, false, &[]).is_err());
    assert!(decide(&target(), None, false, true, &[]).is_err());
}

#[test]
fn lost_history_differs_from_lost_identity_and_breaking_corrections() {
    let def = target();
    let mut state = applied(&def);
    let full = |state: &Discovery| decide(&def, Some(state), true, false, &[]).unwrap().action;
    state.intervals[0].to.version += 1;
    state.intervals[0].breaking = true;
    assert_eq!(plan(&def, &state).action, Action::Incremental);
    state.intervals[0].history = false;
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
    assert_eq!(full(&state), Action::Full);
    state.intervals[0].to.generation = "two".into();
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
    assert_eq!(full(&state), Action::Reset);
}

#[test]
fn changing_paths_cannot_hide_a_stale_shared_ancestor_or_skip_history() {
    let def = target();
    let mut state = applied(&def);
    state
        .previous
        .as_mut()
        .unwrap()
        .ancestors
        .push(position("RAW", 42));
    state.intervals[0].to = position("NEW_PATH", 8);
    state.intervals[0].from = None;
    state.intervals[0].ancestors.push(position("RAW", 41));
    assert_eq!(
        decide(&def, Some(&state), true, false, &[]).unwrap().action,
        Action::Unavailable
    );
    state.intervals[0].ancestors[0].version = 43;
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
}

#[test]
fn atomicity_and_consistency_are_independent_of_strategy() {
    let def = target();
    let mut state = applied(&def);
    state.capabilities.transactions = false;
    assert_eq!(plan(&def, &state).action, Action::Unavailable);
    state.capabilities.atomic_switch = true;
    assert_eq!(plan(&def, &state).action, Action::Verify);
    state.capabilities.consistent_inputs = false;
    assert_eq!(
        decide(&def, Some(&state), true, false, &[]).unwrap().action,
        Action::Unavailable
    );
}

#[test]
fn unchanged_input_publications_must_keep_their_transitive_cut() {
    let def = target();
    let mut state = applied(&def);
    state
        .previous
        .as_mut()
        .unwrap()
        .ancestors
        .push(position("RAW", 42));
    state.intervals[0].ancestors.push(position("RAW", 42));
    assert_eq!(plan(&def, &state).action, Action::Verify);
    state.intervals[0].ancestors[0].version += 1;
    assert_eq!(plan(&def, &state).action, Action::Unavailable);
    state.intervals[0].ancestors.clear();
    assert_eq!(plan(&def, &state).action, Action::Unavailable);
}

#[test]
fn source_checks_distinguish_early_discovery_and_verified_noop() {
    let def = source();
    let mut state = applied(&def);
    assert_eq!(plan(&def, &state).action, Action::Verify);
    state.previous = None;
    state.intervals[0].from = None;
    state.intervals[0].to.version = 0;
    assert_eq!(plan(&def, &state).action, Action::Unavailable);
    state.intervals[0].to.version = 1;
    state.intervals[0]
        .batches
        .push(batch(1, BatchKind::Snapshot));
    assert_eq!(plan(&def, &state).action, Action::Ingest);
}

#[test]
fn missing_history_is_scoped_by_physical_reads_if_another_input_is_covered() {
    let def = target();
    let mut state = applied(&def);
    let mut ordinary = state.intervals[0].clone();
    ordinary.definition = None;
    ordinary.history = false;
    let prior = position("GEOGRAPHY", 1);
    ordinary.from = Some(prior.clone());
    ordinary.to = prior.clone();
    ordinary.to.generation = "different content".into();
    state.previous.as_mut().unwrap().positions.push(prior);
    state.intervals.push(ordinary);
    assert_eq!(plan(&def, &state).action, Action::Incremental);

    state.intervals[0].to.version += 1;
    assert_eq!(plan(&def, &state).action, Action::Incremental);
    state.intervals[0].history = false;
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
    state.intervals[0].history = true;
    state.intervals[0].to.generation = "unknown identities".into();
    assert_eq!(plan(&def, &state).action, Action::FullRequired);
}

#[test]
fn managed_redefinition_rechecks_the_published_target_without_using_obsolete_equations() {
    let mut def = target();
    let mut state = applied(&def);
    let mut read = ReadEquation {
        address: address("DEALS"),
        columns: vec!["AMOUNT".into()],
        formula: "amount".into(),
        fingerprint: "paid".into(),
        used: true,
    };
    state
        .previous
        .as_mut()
        .unwrap()
        .read_equations
        .push(read.clone());
    read.fingerprint = "refunded".into();
    let decide_for = |def: &Definition, state: &Discovery, eq: &ReadEquation| {
        decide(def, Some(state), false, false, std::slice::from_ref(eq)).unwrap()
    };
    def.slots[1].formula = "sum_refunds".into();
    assert_eq!(decide_for(&def, &state, &read).action, Action::FullRequired);
    state.intervals[0].to.version += 1;
    let migrated = decide_for(&def, &state, &read);
    assert_eq!(migrated.action, Action::Incremental);
    assert!(migrated.migration.membership);
    assert_eq!(migrated.migration.backfill, ["TOTAL", "DEALS"]);
    assert_eq!(
        decide_for(&target(), &state, &read).action,
        Action::FullRequired
    );
    let mut renamed = read.clone();
    renamed.columns = vec!["OTHER".into()];
    assert_eq!(
        decide_for(&def, &state, &renamed).action,
        Action::FullRequired
    );
    state.intervals[0].definition = None;
    assert_eq!(decide_for(&def, &state, &read).action, Action::FullRequired);
}

#[test]
fn ordinary_ancestor_snapshots_preserve_managed_and_raw_generation_checks() {
    use typeql_protocol::refresh::AppliedInput;

    let def = target();
    let mut state = applied(&def);
    let report = position("REPORT", 3);
    let deals = position("DEALS", 41);
    let raw = position("RAW", 50);
    let mut geo = position("GEOGRAPHY", 1);
    let prior = state.previous.as_mut().unwrap();
    prior.positions = vec![report.clone()];
    prior.ancestors = vec![deals.clone(), raw.clone(), geo.clone()];
    geo.generation = "new content".into();
    let input = &mut state.intervals[0];
    input.from = Some(report.clone());
    input.to = position("REPORT", 4);
    input.ancestors = vec![deals.clone(), raw.clone(), geo.clone()];
    let published = Definition {
        target: "dwh.REPORT".into(),
        address: report.address,
        ..target()
    };
    input.definition = Some(published.clone());
    input.publications = vec![
        AppliedInput {
            publication: input.to.clone(),
            definition: published,
            positions: vec![deals.clone(), geo],
            read_equations: vec![],
            order_independent: false,
        },
        AppliedInput {
            publication: deals,
            definition: source(),
            positions: vec![raw],
            read_equations: vec![],
            order_independent: false,
        },
    ];
    assert_eq!(plan(&def, &state).action, Action::Incremental);
    for ancestor in [0, 1] {
        let mut reset = state.clone();
        reset.previous.as_mut().unwrap().ancestors[ancestor].generation = "earlier".into();
        assert_eq!(plan(&def, &reset).action, Action::FullRequired);
        assert_eq!(
            decide(&def, Some(&reset), true, false, &[]).unwrap().action,
            Action::Reset
        );
    }
}

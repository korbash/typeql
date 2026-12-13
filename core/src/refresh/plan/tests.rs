use super::*;
use crate::{Engine, Transaction};
use serde_json::json;
use typeql_protocol::refresh::{
    AccessScope, AppliedInput, Batch, BatchKind, Capabilities, Interval, JobRole, Mode, Position,
    RefreshReceipt,
};

/// Publish actual declaration packets. The publication keys deliberately
/// differ from physical addresses and from the raw operation table.
fn model(with_source: bool) -> Result<PublishedModel> {
    model_with_bindings(with_source, false, |_| {})
}

fn model_with_bindings(
    with_source: bool,
    with_ledger: bool,
    configure: impl Fn(&mut serde_json::Value),
) -> Result<PublishedModel> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("refresh_plan")?;
    let location = json!({"path":"refresh_plan.lua","line":1});
    let integer = json!({"$typeql_refinement":{"$typeql_builtin":"Number"},"predicate":"integer"});
    let mut builtins = [
        "Number",
        "String",
        "Null",
        "Bool",
        "Record",
        "Time",
        "TimeOfDay",
        "Duration",
        "CalendarDuration",
        "Unit",
    ]
    .map(|name| json!({"name":name,"input":{"$typeql_builtin":name}}))
    .to_vec();
    builtins.push(json!({"name":"Integer","input":integer}));
    let mut records = vec![
        json!({"kind":"namespace","ref":"@typeql:ns","name":"orders","location":location}),
        json!({"kind":"dimension","ref":"@typeql:d","namespace":"shop","name":"Order",
            "arguments":0,"location":location}),
        json!({"kind":"field","ref":"@typeql:id","domain":"@typeql:d","namespace":"shop",
            "name":"id","returns":integer,"location":location,
            "options":{"kind":"table","entries":{"s:inverse":{"value":true}}}}),
        json!({"kind":"field","ref":"@typeql:amount","domain":"@typeql:d","namespace":"shop",
            "name":"amount","returns":{"$typeql_builtin":"Number"},"location":location}),
        json!({"kind":"field","ref":"@typeql:tax","domain":"@typeql:d","namespace":"shop",
            "name":"tax","returns":{"$typeql_builtin":"Number"},"location":location}),
    ];
    for (name, table) in [("events", "ORDERS"), ("copy", "COPY"), ("ledger", "LEDGER")] {
        if !with_ledger && name == "ledger" {
            continue;
        }
        if !with_source && name == "events" {
            continue;
        }
        let mut storage = json!({"kind":"table","entries":{
            "s:database":{"value":"main"},"s:table":{"value":table}}});
        if name == "events" {
            storage["entries"]["s:changes"] = json!({"kind":"table","entries":{
                "s:input":{"kind":"table","entries":{
                    "s:database":{"value":"raw"},"s:table":{"value":"INPUT"}}},
                "s:mutable":{"kind":"table","entries":{"s:AMOUNT":{"value":true}}}
            }});
        } else {
            storage["entries"]["s:refresh"] = json!({"kind":"table","entries":{
                "s:mode":{"value":"incremental"}}});
        }
        records.push(json!({"kind":"export","ref":format!("@typeql:{name}"),
        "namespace":"@typeql:ns","name":name,"location":location,
        "table":{"domain":"@typeql:d","storage":storage,"scope":{},"columns":[
            {"name":"ID","value":{"reference":"@typeql:id"}},
            {"name":"AMOUNT","value":{"reference":"@typeql:amount"}}
        ]}}));
        if name == "events" {
            configure(&mut records.last_mut().unwrap()["table"]);
        }
    }
    engine.name_facts(
        serde_json::from_value(json!({"builtins":builtins,"records":records})).unwrap(),
        false,
    )?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)?;
    engine.published()
}

fn request(name: &str) -> RefreshRequest {
    RefreshRequest {
        target: format!("orders.{name}"),
        scope: Some(AccessScope {
            connection: "fixture".into(),
            role: "writer".into(),
            policy: "all".into(),
        }),
        dialect: "sqlite".into(),
        full: false,
        reset: false,
        discovery: None,
    }
}

fn binding(plan: &RefreshPlan) -> Discovery {
    Discovery {
        version: VERSION,
        available_through: None,
        plan_id: plan.plan_id.clone(),
        scope: plan.request.scope.clone().unwrap(),
        capabilities: Capabilities {
            transactions: true,
            atomic_switch: false,
            pinned_reads: true,
            consistent_inputs: true,
        },
        pin: "pinned".into(),
        now: 20,
        previous: None,
        intervals: vec![Interval {
            publications: vec![],
            volume: None,
            from: None,
            to: Position {
                address: plan.reads[0].clone(),
                generation: "one".into(),
                version: 1,
            },
            ancestors: vec![],
            definition: None,
            history: true,
            breaking: false,
            lag: None,
            batches: vec![],
        }],
    }
}

fn applied(input: &mut Interval, upstream: &RefreshPlan, positions: Vec<Position>) {
    input.definition = Some(upstream.definition.clone());
    input.ancestors = positions.clone();
    input.publications = vec![AppliedInput {
        publication: input.to.clone(),
        definition: upstream.definition.clone(),
        positions,
        read_equations: upstream.read_equations.clone(),
        order_independent: false,
    }];
}

fn bind_source(input: &mut Interval, source: &RefreshPlan) {
    applied(input, source, vec![binding(source).intervals.remove(0).to]);
}

#[test]
fn raw_budget_accounts_for_the_complete_jobs_and_distinguishes_one_batch() {
    let jobs = [Job {
        id: "check".into(),
        role: JobRole::Check,
        sql: "SELECT 1".into(),
    }];
    let bytes = typeql_protocol::engine::encode(&jobs).unwrap().len();
    let batch = Batch {
        batch_id: 7,
        kind: BatchKind::Delta,
        breaking: false,
        rows: 0,
        published_at: 20,
        fingerprint: "stamp".into(),
    };
    let mut budget = jobs[0].sql.len();
    let err = charge_batch(&mut budget, &jobs, std::slice::from_ref(&batch), 0).unwrap_err();
    assert!(matches!(err, CoreError::Limit(message) if message.contains("single raw batch 7")));
    let batches = [
        batch.clone(),
        Batch {
            batch_id: 8,
            ..batch
        },
    ];
    let mut budget = bytes;
    charge_batch(&mut budget, &jobs, &batches, 0).unwrap();
    let err = charge_batch(&mut budget, &jobs, &batches, 1).unwrap_err();
    assert!(matches!(err, CoreError::Limit(message) if message.contains("at most 1")));
}

#[test]
fn raw_snapshot_is_bound_to_the_actual_source_and_reviewed_before_writing() -> Result<()> {
    let model = model(true)?;
    let mut req = request("events");
    let preview = model.refresh_plan(&req)?;
    assert_eq!(preview.action, Action::Ingest);
    assert!(preview.jobs.is_empty());
    assert_eq!(preview.definition.key, ["ID"]);
    assert_eq!(preview.definition.slots[0].ty, "decimal");
    assert_eq!(preview.definition.slots[1].ty, "int");
    assert_eq!(address(&preview.definition.address), "main.ORDERS");
    assert_eq!(address(&preview.reads[0]), "raw.INPUT");
    let mut d = binding(&preview);
    d.intervals[0].batches.push(Batch {
        batch_id: 1,
        kind: BatchKind::Snapshot,
        breaking: false,
        rows: 0,
        published_at: 15,
        fingerprint: "empty snapshot".into(),
    });
    req.discovery = Some(d);
    let bound = model.refresh_plan(&req)?;
    assert_ne!(bound.plan_id, preview.plan_id);
    assert_eq!(preview.estimates.delivery_rows, None);
    assert_eq!(bound.estimates.delivery_rows, Some(0));
    assert!(matches!(bound.jobs[0].role, JobRole::Check));
    assert!(bound
        .jobs
        .iter()
        .any(|j| matches!(j.role, JobRole::Patch { batch: Some(1) })));
    req.discovery.as_mut().unwrap().plan_id.push('x');
    assert!(model.refresh_plan(&req).is_err());
    Ok(())
}

#[test]
fn derived_initial_population_requires_the_selected_input_definition() -> Result<()> {
    let model = model(true)?;
    let source = model.refresh_plan(&request("events"))?;
    let mut req = request("copy");
    let preview = model.refresh_plan(&req)?;
    assert_eq!(preview.reads, [source.definition.address.clone()]);
    assert_eq!(preview.mode, Mode::Incremental);
    let mut d = binding(&preview);
    bind_source(&mut d.intervals[0], &source);
    d.intervals[0].volume = Some(typeql_protocol::refresh::InputVolume {
        scope: d.scope.clone(),
        publication: d.intervals[0].to.clone(),
        from: None,
        rows: 42,
        journal_rows: None,
    });
    req.discovery = Some(d);
    let bound = model.refresh_plan(&req)?;
    assert_eq!(bound.action, Action::Initial);
    assert_eq!(bound.mode, Mode::Full);
    assert_eq!(bound.estimates.full_rows, Some(42));
    assert!(bound.estimates.incremental.is_none());
    let writes = &bound.estimates.full.as_ref().unwrap().written_rows;
    assert_eq!((writes.min, writes.max), (42, Some(42)));
    assert!(bound
        .jobs
        .iter()
        .any(|j| matches!(j.role, JobRole::Patch { batch: None })));
    let d = req.discovery.as_mut().unwrap();
    d.intervals[0].definition.as_mut().unwrap().slots[0]
        .formula
        .push('x');
    d.intervals[0].publications[0].definition = d.intervals[0].definition.clone().unwrap();
    let unavailable = model.refresh_plan(&req)?;
    assert_eq!(unavailable.action, Action::Unavailable);
    assert_eq!(unavailable.input_issue, None);
    assert!(unavailable.jobs.is_empty());
    Ok(())
}

#[test]
fn stale_input_is_unavailable_even_when_the_old_side_is_lost() -> Result<()> {
    let model = model(true)?;
    let mut source = model.refresh_plan(&request("events"))?;
    let mut req = request("copy");
    let preview = model.refresh_plan(&req)?;
    let mut d = binding(&preview);
    let input = &mut d.intervals[0];
    let old = input.to.clone();
    input.to.version += 1;
    input.from = Some(old.clone());
    input.history = false;
    source.definition.slots[0].formula.push('x');
    bind_source(input, &source);
    d.previous = Some(RefreshReceipt {
        version: VERSION,
        plan_id: "applied".into(),
        scope: d.scope.clone(),
        definition: preview.definition.clone(),
        read_equations: preview.read_equations.clone(),
        order_independent: false,
        predecessor: None,
        publication: Position {
            address: preview.definition.address,
            generation: "one".into(),
            version: 1,
        },
        positions: vec![old],
        ancestors: input.ancestors.clone(),
        breaking: false,
        completed_at: 10,
        counters: Default::default(),
        results: vec![],
    });
    req.discovery = Some(d);
    let plan = model.refresh_plan(&req)?;
    assert_eq!(plan.action, Action::Unavailable);
    assert!(plan.jobs.is_empty());
    assert!(plan
        .diagnostics
        .iter()
        .any(|d| d.starts_with("refresh: upstream unavailable")));
    assert!(!plan.diagnostics.iter().any(|d| d.contains("--full")));
    Ok(())
}

#[test]
fn reset_rebuilds_an_incompatible_derived_generation_as_an_initial_write() -> Result<()> {
    let model = model(true)?;
    let source = model.refresh_plan(&request("events"))?;
    let mut req = request("copy");
    req.full = true;
    let preview = model.refresh_plan(&req)?;
    let mut d = binding(&preview);
    bind_source(&mut d.intervals[0], &source);
    req.discovery = Some(d.clone());
    let initial = model.refresh_plan(&req)?;
    assert_eq!(initial.action, Action::Initial);

    let input = &mut d.intervals[0];
    let mut old = input.to.clone();
    old.generation = "previous".into();
    input.from = Some(old.clone());
    d.previous = Some(RefreshReceipt {
        version: VERSION,
        plan_id: "applied".into(),
        scope: d.scope.clone(),
        definition: preview.definition.clone(),
        read_equations: preview.read_equations.clone(),
        order_independent: false,
        predecessor: None,
        publication: Position {
            address: preview.definition.address,
            generation: "previous".into(),
            version: 1,
        },
        positions: vec![old],
        ancestors: input.ancestors.clone(),
        breaking: false,
        completed_at: 10,
        counters: Default::default(),
        results: vec![],
    });
    req.discovery = Some(d);
    let reset = model.refresh_plan(&req)?;
    assert_eq!(reset.action, Action::Reset);
    assert_eq!(reset.jobs, initial.jobs);
    Ok(())
}

fn ordinary(amount: &str, tax: &str, ledger: bool) -> Result<PublishedModel> {
    model_with_bindings(true, ledger, |table| {
        table["storage"]["entries"]
            .as_object_mut()
            .unwrap()
            .remove("s:changes");
        table["columns"][1]["name"] = json!(amount);
        table["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":tax,"value":{"reference":"@typeql:tax"}}));
    })
}

#[test]
fn ordinary_binding_swap_requires_comparison_even_at_the_same_position() -> Result<()> {
    let mut req = request("copy");
    let prior = ordinary("A", "B", false)?.refresh_plan(&req)?;
    assert!(prior
        .read_equations
        .iter()
        .any(|eq| eq.used && eq.columns == ["A"]));
    let revised = ordinary("B", "A", false)?;
    let preview = revised.refresh_plan(&req)?;
    assert_eq!(prior.definition, preview.definition);
    assert_ne!(prior.read_equations, preview.read_equations);
    let mut d = binding(&preview);
    let position = d.intervals[0].to.clone();
    d.intervals[0].from = Some(position.clone());
    d.intervals[0].history = false;
    d.previous = Some(RefreshReceipt {
        version: VERSION,
        plan_id: "applied".into(),
        scope: d.scope.clone(),
        definition: prior.definition.clone(),
        read_equations: prior.read_equations,
        order_independent: false,
        predecessor: None,
        publication: Position {
            address: prior.definition.address,
            generation: "one".into(),
            version: 1,
        },
        positions: vec![position],
        ancestors: vec![],
        breaking: false,
        completed_at: 10,
        counters: Default::default(),
        results: vec![],
    });
    req.discovery = Some(d);
    let blocked = revised.refresh_plan(&req)?;
    assert_eq!(blocked.action, Action::FullRequired);
    assert!(blocked.jobs.is_empty());
    Ok(())
}

#[test]
fn ordinary_binding_swap_disqualifies_a_stored_copy_but_keeps_bases_available() -> Result<()> {
    let original = ordinary("A", "B", true)?;
    let revised = ordinary("B", "A", true)?;
    let copy = original.refresh_base_plan(&request("copy"))?;
    let updated = revised.refresh_base_plan(&request("copy"))?;
    assert_eq!(copy.definition, updated.definition);
    assert_ne!(copy.read_equations, updated.read_equations);

    // Pin LEDGER -> COPY -> ORDERS regardless of whether an unconstrained
    // search happens to prefer reading the ordinary table directly.
    let mut cut = binding(&copy);
    let input = &mut cut.intervals[0];
    let orders = input.to.clone();
    input.to.address = copy.definition.address.clone();
    applied(input, &copy, vec![orders.clone()]);
    let check = |model: &PublishedModel| {
        model.with_reader_options(None, None, |store, _| {
            let tables = Tables::load(store, "orders.ledger")?;
            let table = tables.target("orders.ledger")?;
            Planner {
                store,
                tables: &tables,
                table,
                target: table.resolve(store)?,
                base_only: false,
            }
            .check_inputs(&cut, "sqlite")
        })
    };
    assert!(check(&original)?.is_none());
    let (issue, _) = check(&revised)?.unwrap();
    assert_eq!(issue, typeql_protocol::refresh::InputIssue::StaleEquations);

    let mut ledger = request("ledger");
    let base = revised.refresh_base_plan(&ledger)?;
    assert_eq!(base.read_strategy, ReadStrategy::BaseOnly);
    assert_eq!(base.reads, [orders.address]);
    ledger.discovery = Some(binding(&base));
    let fresh = revised.refresh_base_plan(&ledger)?;
    assert_eq!(fresh.action, Action::Initial);
    Ok(())
}

#[test]
fn self_is_not_an_independent_implementation_even_for_full_refresh() -> Result<()> {
    let mut req = request("copy");
    req.full = true;
    let plan = model(false)?.refresh_plan(&req)?;
    assert_eq!(plan.action, Action::Unavailable);
    assert!(plan.jobs.is_empty());
    Ok(())
}

use super::*;
use crate::{Engine, Transaction};
use serde_json::json;
use typeql_protocol::refresh::{
    AccessScope, AppliedInput, Batch, BatchKind, Capabilities, Interval, JobRole, Mode, Position,
    RefreshReceipt,
};

mod fact_identity;
mod fixed_reset;

#[test]
fn history_follows_the_recovered_fact_across_physical_row_keys() -> Result<()> {
    let ordinary = model(true)?.refresh_plan(&request("events"))?.definition;
    let by_code = model_with_bindings(true, false, |table| {
        table["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"CODE","value":{"reference":"@typeql:tax"}}));
        table["storage"]["entries"]["s:key"] =
            json!({"kind":"table","entries":{"n:1":{"value":"CODE"}}});
    })?
    .refresh_plan(&request("events"))?
    .definition;
    assert_eq!(by_code.key, ["CODE"]);
    let fact = by_code.fact.unwrap();
    assert_eq!(fact.key, ["ID"]);
    assert_eq!(fact.identity, ordinary.fact.unwrap().identity);
    Ok(())
}

fn with_reference(relationship: &str, key: &str, minimum: u32) -> Result<PublishedModel> {
    model_with_records(
        true,
        false,
        |table| {
            table["columns"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"BUYER_ID","value":{"reference":"@typeql:encoded"}}));
        },
        |records| {
            let at = records
                .iter()
                .position(|r| r["ref"] == "@typeql:events")
                .unwrap();
            let location = records[at]["location"].clone();
            let integer =
                records.iter().find(|r| r["ref"] == "@typeql:id").unwrap()["returns"].clone();
            let user_key = |name| {
                json!({"kind":"field","ref":format!("@typeql:user_{name}"),
                "namespace":"shop","domain":"@typeql:user","name":name,"returns":integer,
                "location":location,"options":{"kind":"table","entries":{"s:inverse":{"value":true}}}})
            };
            records.splice(at..at, [
                json!({"kind":"dimension","ref":"@typeql:user","namespace":"shop","name":"User",
                    "arguments":0,"location":location}),
                user_key("id"),
                user_key("other_id"),
                json!({"kind":"export","ref":"@typeql:users","name":"users","namespace":"@typeql:ns",
                    "location":location,"table":{"domain":"@typeql:user","scope":{},
                    "storage":{"kind":"table","entries":{"s:database":{"value":"main"},
                        "s:table":{"value":"USERS"}}},
                    "columns":[{"name":"ID","value":{"reference":"@typeql:user_id"}},
                               {"name":"OTHER_ID","value":{"reference":"@typeql:user_other_id"}}]}}),
                json!({"kind":"call","ref":"@typeql:active","callee":"@typeql:version","method":"gte",
                    "arguments":[{"value":minimum}],"location":location}),
                json!({"kind":"field","ref":"@typeql:relation","namespace":"shop","domain":"@typeql:d",
                    "name":relationship,"returns":"@typeql:user","location":location,
                    "options":{"kind":"table","entries":{"s:when":{"reference":"@typeql:active"}}}}),
                json!({"kind":"member","ref":"@typeql:encoded","receiver":"@typeql:relation",
                    "name":key,"scope":{"namespace":"shop"},"location":location}),
            ]);
        },
    )
}

#[test]
fn conditional_reference_migrates_only_with_the_same_receiver_and_selected_key() -> Result<()> {
    let before = with_reference("buyer", "id", 2)?.refresh_plan(&request("events"))?;
    assert_eq!(before.action, Action::Ingest, "{:?}", before.diagnostics);
    let switch = |relationship, key| -> Result<RefreshPlan> {
        let model = with_reference(relationship, key, 3)?;
        let mut req = request("events");
        let preview = model.refresh_plan(&req)?;
        let mut state = binding(&preview);
        let raw = state.intervals[0].to.clone();
        state.intervals[0].from = Some(raw.clone());
        pin_direct(&preview.definition, &mut state);
        state.previous = Some(RefreshReceipt {
            history: None,
            version: VERSION,
            plan_id: "applied".into(),
            scope: state.scope.clone(),
            definition: before.definition.clone(),
            read_equations: before.read_equations.clone(),
            order_independent: false,
            predecessor: None,
            publication: Position {
                address: before.definition.address.clone(),
                generation: "one".into(),
                version: 1,
            },
            positions: vec![raw],
            ancestors: vec![],
            breaking: false,
            completed_at: 10,
            counters: Default::default(),
            results: vec![],
        });
        req.discovery = Some(state);
        model.refresh_plan(&req)
    };
    let migrated = switch("buyer", "id")?;
    assert_eq!(
        migrated.action,
        Action::Ingest,
        "{:?}",
        migrated.diagnostics
    );
    assert_eq!(migrated.migration.backfill, ["BUYER_ID"]);
    assert_eq!(migrated.definition.fact, before.definition.fact);
    assert!(migrated.jobs.iter().any(|j| j.id.starts_with("reference_")));
    for (relationship, key) in [("seller", "id"), ("buyer", "other_id")] {
        let rebound = switch(relationship, key)?;
        assert_eq!(
            rebound.action,
            Action::MigrationRequired,
            "{:?}",
            rebound.diagnostics
        );
        assert_ne!(rebound.definition.fact, before.definition.fact);
        let previous = &before.definition.fact.as_ref().unwrap().declarations["BUYER_ID"];
        let current = &rebound.definition.fact.as_ref().unwrap().declarations["BUYER_ID"];
        assert_eq!(
            current.identity == previous.identity,
            relationship == "buyer"
        );
        assert!(current.reference.is_some());
        assert_eq!(current.reference == previous.reference, key == "id");
    }
    Ok(())
}

#[test]
fn transition_fingerprint_separates_new_mutability_from_changes_to_old_columns() -> Result<()> {
    use crate::refresh::{Changes, Mutation};
    let d = model(true)?.refresh_plan(&request("events"))?.definition;
    let mut changes = Changes {
        input: d.input.clone().unwrap(),
        allow_delete: false,
        on_schema_change: Default::default(),
        mutable: [
            ("AMOUNT".into(), Mutation::Any),
            ("DISCOUNT".into(), Mutation::Any),
        ]
        .into(),
    };
    assert!(d.fact.is_some());
    // The v1 publication of this table predates the compact redb codec.
    assert_eq!(
        d.contract,
        "d68efe9019383502e89f42c8b445e1bdaddf2b90a3b246012e9d65dd12c0deb0"
    );
    assert_ne!(definition::transitions(&changes, None)?, d.contract);
    assert_eq!(definition::transitions(&changes, Some(&d))?, d.contract);
    changes.allow_delete = true;
    assert_ne!(definition::transitions(&changes, Some(&d))?, d.contract);
    changes.allow_delete = false;
    changes.mutable.remove("AMOUNT");
    assert_ne!(definition::transitions(&changes, Some(&d))?, d.contract);
    Ok(())
}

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
    model_with_records(with_source, with_ledger, configure, |_| {})
}

fn model_with_records(
    with_source: bool,
    with_ledger: bool,
    configure: impl Fn(&mut serde_json::Value),
    configure_records: impl FnOnce(&mut Vec<serde_json::Value>),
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
        json!({"kind":"field","ref":"@typeql:version","domain":"@typeql:d","namespace":"shop",
            "name":"version","returns":integer,"location":location}),
        json!({"kind":"field","ref":"@typeql:ingested_at","domain":"@typeql:d","namespace":"shop",
            "name":"ingested_at","returns":{"$typeql_builtin":"Time"},"location":location}),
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
            let table = &mut records.last_mut().unwrap()["table"];
            table["columns"].as_array_mut().unwrap().extend([
                json!({"name":"VERSION","value":{"reference":"@typeql:version"}}),
                json!({"name":"INGESTED_AT","value":{"reference":"@typeql:ingested_at"}}),
            ]);
            configure(table);
        }
    }
    configure_records(&mut records);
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
        version: plan.version,
        history: None,
        schemas: None,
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

fn pin_direct(definition: &Definition, state: &mut Discovery) {
    use typeql_protocol::refresh::{InputSchema, SchemaColumn, SchemaField, SchemaRegistry};

    let raw = &mut state.intervals[0];
    let address = raw.to.address.clone();
    let fields = definition
        .slots
        .iter()
        .filter(|s| {
            definition
                .fact
                .as_ref()
                .is_none_or(|f| f.ingested_at != s.name)
        })
        .map(|s| (s.name.clone(), SchemaField::Column(s.name.clone())))
        .collect::<BTreeMap<_, _>>();
    let columns = fields
        .keys()
        .cloned()
        .chain(["_batch_id", "_seq", "_op"].map(String::from))
        .map(|name| {
            (
                name,
                SchemaColumn {
                    ty: String::new(),
                    nullable: true,
                },
            )
        })
        .collect();
    let schema = InputSchema {
        address: address.clone(),
        columns,
        fields,
    };
    let format = schema.fingerprint(&address, 1);
    for batch in &mut raw.batches {
        batch.schema_version = Some(1);
        batch.format = Some(format.clone());
    }
    let previous = raw.from.as_ref().map(|pos| Batch {
        batch_id: pos.version,
        kind: BatchKind::Snapshot,
        breaking: false,
        rows: 0,
        published_at: 5,
        published_at_nanos: 0,
        schema_version: Some(1),
        format: Some(format),
        fingerprint: "accepted snapshot".into(),
    });
    state.schemas = Some(SchemaRegistry {
        direct: true,
        previous,
        formats: [(1, schema)].into(),
        confirmations: Default::default(),
    });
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
        published_at_nanos: 0,
        schema_version: Some(1),
        format: Some("initial".into()),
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
        published_at_nanos: 0,
        schema_version: Some(1),
        format: Some("initial".into()),
        fingerprint: "empty snapshot".into(),
    });
    pin_direct(&preview.definition, &mut d);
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
fn schema_policy_preserves_the_accepted_input_and_its_read_equations() -> Result<()> {
    use typeql_protocol::refresh::SchemaPolicy;
    let original = model(true)?;
    let accepted = original.refresh_plan(&request("events"))?;
    assert_eq!(
        accepted.definition.on_schema_change,
        SchemaPolicy::Compatible
    );
    let copy = original.refresh_plan(&request("copy"))?;
    for (name, policy) in [
        ("compatible", SchemaPolicy::Compatible),
        ("stop", SchemaPolicy::Stop),
    ] {
        let changed = model_with_bindings(true, false, |t| {
            t["storage"]["entries"]["s:changes"]["entries"]["s:on_schema_change"] =
                json!({"value":name});
        })?;
        let current = changed.refresh_plan(&request("events"))?;
        let mut expected = accepted.definition.clone();
        expected.on_schema_change = policy;
        assert_eq!(current.definition, expected);
        assert_eq!(current.plan_id == accepted.plan_id, policy.is_compatible());

        let mut req = request("copy");
        let preview = changed.refresh_plan(&req)?;
        assert_eq!(copy.definition, preview.definition);
        assert_eq!(copy.read_equations, preview.read_equations);
        assert_eq!(copy.plan_id, preview.plan_id);
        let mut state = binding(&preview);
        bind_source(&mut state.intervals[0], &accepted);
        req.discovery = Some(state);
        let bound = changed.refresh_plan(&req)?;
        assert_eq!(bound.action, Action::Initial, "{:?}", bound.diagnostics);
    }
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
        history: None,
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
        history: None,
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
fn only_the_exact_managed_read_can_reuse_a_fact_key() -> Result<()> {
    let model = model_with_bindings(true, false, |table| {
        table["storage"]["entries"]["s:key"] =
            json!({"kind":"table","entries":{"n:1":{"value":"ID"}}});
        table["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"AAA","value":{"reference":"@typeql:id"}}));
    })?;
    let mut source = model.refresh_plan(&request("events"))?.definition;
    let reads = model.refresh_plan(&request("copy"))?.read_equations;
    let read = |name: &str| reads.iter().find(|r| r.columns == [name]).unwrap();
    let alias = read("AAA");
    let key = read("ID");
    assert_ne!(key.formula, alias.formula);
    assert_eq!(copied_key_read(&source, &reads, alias).as_ref(), Some(key));
    let mut unrelated = alias.clone();
    unrelated.fingerprint.push_str("different population");
    assert!(copied_key_read(&source, &reads, &unrelated).is_none());
    source.fact.as_mut().unwrap().properties.remove("AAA");
    assert!(copied_key_read(&source, &reads, alias).is_none());
    Ok(())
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
        history: None,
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
        model.with_reader(|store| {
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
fn writer_and_independence_checks_use_the_request_profile() -> Result<()> {
    let model = model_with_bindings(true, false, |t| {
        t["storage"]["entries"]["s:table"]["value"] = json!("copy");
    })?;
    let mut req = request("copy");
    assert!(model.refresh_plan(&req).is_err());
    let release = |profile| {
        model.with_reader(|store| {
            let tables = Tables::collect(store, None, profile)?;
            let count = tables.publications().count();
            Ok(count)
        })
    };
    use typeql_protocol::refresh::SchemaProfile;
    assert!(release(SchemaProfile::Sqlite).is_err());
    req.dialect = "snowflake".into();
    let static_plan = model.refresh_plan(&req)?;
    assert_eq!(
        static_plan.reads,
        [Address {
            database: "main".into(),
            table: "copy".into(),
        }]
    );
    assert_eq!(release(SchemaProfile::Snowflake)?, 2);

    let split = model_with_records(
        true,
        false,
        |_| {},
        |records| {
            for entry in records.iter_mut().filter(|r| r["kind"] == "export") {
                let (db, table) = if entry["name"] == "events" {
                    ("DB.S", "T")
                } else {
                    ("DB", "S.T")
                };
                let storage = &mut entry["table"]["storage"]["entries"];
                storage["s:database"]["value"] = json!(db);
                storage["s:table"]["value"] = json!(table);
            }
        },
    );
    // Both spellings denote the same writer even before the dialect is known.
    let Err(error) = split else {
        panic!("split path alias was published");
    };
    assert!(
        error.to_string().contains("duplicate writer for DB.S.T"),
        "{error}"
    );
    Ok(())
}

#[test]
fn unselected_writer_can_conflict_with_the_target_in_the_current_database() -> Result<()> {
    let model = model_with_bindings(true, false, |t| {
        let storage = &mut t["storage"]["entries"];
        storage["s:database"]["value"] = json!("DB.main");
        storage["s:table"]["value"] = json!("COPY");
    })?;
    let mut req = request("events");
    req.dialect = "snowflake".into();
    let plan = model.refresh_plan(&req)?;
    let address = |database: &str| Address {
        database: database.into(),
        table: "COPY".into(),
    };
    assert!(plan
        .potential_aliases
        .contains(&(address("main"), address("DB.main"))));
    assert!(!plan.reads.contains(&address("main")));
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

//! Exercise the wire declarations, the prepared descriptor and the published
//! overload family together. Nothing here creates a table or observes rows.
use super::{append_fixture, reference, Result};
use crate::{
    history::{self, Kind},
    module_graph::identity_tests::proven_fixture,
    semantic_plan::{domains::Domain, identity::BuiltinKind, values::StaticType, Type},
    storage::CellNameKey,
    Engine, Transaction,
};
use serde_json::{json, Value};

mod family_contract;

fn named(namespace: &str, name: &str) -> Value {
    json!({"$typeql_name":CellNameKey::object(namespace, name)})
}

fn member(address: &str, receiver: Value, name: &str) -> Value {
    json!({"kind":"member","ref":format!("@typeql:{address}"),"receiver":receiver,"name":name,
        "scope":{"namespace":"metrics"}})
}

// Only a request for the stable key of a state selects H.key first.
fn first_key_part(address: &str, receiver: Value, stable: bool) -> Vec<Value> {
    let identity = format!("{address}:identity");
    let key = format!("{address}:components");
    let mut syntax = Vec::new();
    let value = if stable {
        syntax.push(member(&format!("{address}:stable"), receiver, "key"));
        json!(format!("@typeql:{address}:stable"))
    } else {
        receiver
    };
    syntax.push(member(&identity, value, "id"));
    syntax.push(member(&key, json!(format!("@typeql:{identity}")), "key"));
    syntax.push(
        json!({"kind":"sdk","name":"position","ref":format!("@typeql:{address}"),
        "receiver":format!("@typeql:{key}"),"index":1}),
    );
    syntax
}

fn family(name: &str, payload: &str, returns: Value) -> Vec<Value> {
    let at = json!({"path":"fixture.lua","line":2});
    let token = |suffix: &str| format!("@typeql:{name}:{suffix}");
    vec![
        json!({"kind":"sdk","name":"history_family","ref":token("family"),"namespace":"past",
        "object":name,"argument_count":1,"options":{"kind":"table","entries":{
            "s:id":{"dimension":"integer"},"s:revision":{"dimension":"integer"}
        }}}),
        json!({"kind":"sdk","name":"history_branch","ref":token("v1"),"family":token("family"),
            "label":{"value":1},"argument_count":1}),
        json!({"kind":"sdk","name":"history_branch","ref":token("v4"),"family":token("family"),
            "label":{"value":4},"argument_count":1}),
        json!({"kind":"sdk","name":"history_branch","ref":token("deleted"),"family":token("family"),
            "label":{"value":"deleted"},"argument_count":1}),
        json!({"kind":"field","ref":token("p1"),"domain":token("v1"),"name":payload,
            "namespace":"metrics","returns":returns}),
        json!({"kind":"field","ref":token("p4"),"domain":token("v4"),"name":payload,
            "namespace":"metrics","returns":returns}),
        json!({"kind":"sdk","name":"one_of","ref":token("union"),"alternatives":{"kind":"table",
            "entries":{"n:1":{"reference":token("v4")},"n:2":{"reference":token("deleted")},
                "n:3":{"reference":token("v1")}}},"location":at}),
        json!({"kind":"export","ref":token("states"),"namespace":"@typeql:past","name":name,
            "value":token("union"),"location":at}),
        member(&format!("{name}:key"), named("past", name), "key"),
        json!({"kind":"sdk","name":"image","ref":token("image"),"value":token("key"),"argument_count":0}),
        json!({"kind":"export","ref":token("keys"),"namespace":"@typeql:known","name":name,
            "value":token("image"),"location":at}),
        json!({"kind":"sdk","name":"current","ref":token("current"),"receiver":named("past",name),
            "argument_count":0}),
        json!({"kind":"export","ref":token("live"),"namespace":"@typeql:now","name":name,
            "value":token("current"),"location":at}),
    ]
}

fn declarations(extra: Vec<Value>) -> Result<Engine> {
    let mut engine = Engine::memory()?;
    engine.command(Transaction::Begin)?;
    engine.saved_names_begin("fixture")?;
    declare_in(&engine, "fixture", extra, Some("metrics"))?;
    Ok(engine)
}

fn declare_in(
    engine: &Engine,
    module: &str,
    extra: Vec<Value>,
    default: Option<&str>,
) -> Result<()> {
    let path = format!("{module}.lua");
    let at = json!({"path":path,"line":1});
    let mut records: Vec<_> = ["metrics","past","known","now"].iter()
        .map(|name| json!({"kind":"namespace","ref":format!("@typeql:{name}"),"name":name,"location":at}))
        .collect();
    if let Some(destination) = default {
        records.push(
            json!({"kind":"default_namespace","ref":"@typeql:default","path":path,
        "top_level":true,"namespace":format!("@typeql:{destination}"),"location":at}),
        );
    }
    records.extend(extra.into_iter().map(|mut row| {
        row["location"] = json!({"path":path,"line":2});
        row
    }));
    append_fixture(
        engine,
        proven_fixture(json!({
            "builtins":[
                {"input":"number","name":"Number"},{"input":"integer","name":"Integer"},
                {"input":"boolean","name":"Bool"},{"input":"null","name":"Null"},
                {"input":"string","name":"String"},{"input":{"$typeql_builtin":"Unit"},"name":"Unit"},
                {"input":"time","name":"Time"},{"input":"duration","name":"Duration"},
                {"input":"calendar","name":"CalendarDuration"},{"input":"record","name":"Record"},
                {"input":{"$typeql_builtin":"TimeOfDay"},"name":"TimeOfDay"}
            ],
            "records":records
        })),
    )
}

#[test]
fn field_guards_substitute_the_candidate_not_an_inferred_version_bound() -> Result<()> {
    let mut syntax = family("Event", "code", json!("string"));
    let states = named("past", "Event");
    syntax.extend([
        member("version", states.clone(), "version"),
        member("revision", states.clone(), "revision"),
        json!({"kind":"call","ref":"@typeql:recent","callee":"@typeql:revision",
            "method":"eq","arguments":[{"value":7}]}),
        json!({"kind":"call","ref":"@typeql:filtered","callee":states,
            "method":"filter","arguments":[{"reference":"@typeql:recent"}]}),
        member("filtered_v", json!("@typeql:filtered"), "version"),
        json!({"kind":"call","ref":"@typeql:invalid","callee":"@typeql:filtered_v",
            "method":"eq","arguments":[{"value":1}]}),
        json!({"kind":"call","ref":"@typeql:included","callee":"@typeql:version",
            "method":"is","arguments":[{"kind":"table","entries":{
                "n:1":{"value":1},"n:2":{"value":4}
            }}]}),
        json!({"kind":"call","ref":"@typeql:older","callee":"@typeql:version",
            "method":"lt","arguments":[{"value":4}]}),
        json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:older",
            "method":"not_","arguments":[]}),
        json!({"kind":"call","ref":"@typeql:guard","callee":"@typeql:included",
            "method":"and_","arguments":[{"reference":"@typeql:modern"}]}),
    ]);
    let mut engine = declarations(syntax)?;
    engine.with(|| {
        let c = crate::context::current();
        let graph = c.module_graph.borrow();
        let id = |suffix: &str| reference(&graph, &json!(format!("@typeql:{suffix}")));
        let family = id("Event:family")?;
        let mut fetch = c.store.fetch();
        for (label, expected) in [(1, false), (4, true), (5, false)] {
            let actual = history::predicate::applies(id("guard")?, label, family, &mut fetch)?;
            assert_eq!(actual, expected, "candidate {label}");
        }
        for name in ["recent", "invalid"] {
            let error = history::predicate::applies(id(name)?, 1, family, &mut fetch).unwrap_err();
            assert!(error.to_string().contains("when"), "{error}");
        }
        Ok::<(), crate::CoreError>(())
    })?;
    engine.command(Transaction::Abort)
}

#[test]
fn history_id_uses_state_revision_but_keys_and_current_only_use_the_stable_payload() -> Result<()> {
    let mut syntax = family("Event", "code", json!("string"));
    let states = named("past", "Event");
    syntax.push(member("batch", states.clone(), "batch"));
    syntax.push(member("number", json!("@typeql:batch"), "batch_id"));
    syntax.extend(first_key_part("stable", states.clone(), true));
    syntax.extend(first_key_part("current", named("now", "Event"), false));
    syntax.extend(first_key_part("known", named("known", "Event"), false));
    for (name, value) in [("state", states), ("batch_key", json!("@typeql:batch"))] {
        syntax.extend(first_key_part(name, value, false));
        syntax.push(
            json!({"kind":"sdk","name":"position","ref":format!("@typeql:{name}:second"),
            "receiver":format!("@typeql:{name}:components"),"index":2}),
        );
    }
    let mut engine = declarations(syntax)?;
    engine.with(|| {
        let c = crate::context::current();
        let graph = c.module_graph.borrow();
        let mut fetch = c.store.fetch();
        for (name, kind, expected) in [
            ("state", Kind::History, vec!["id"]),
            ("state:second", Kind::History, vec!["revision"]),
            ("stable", Kind::History, vec!["id"]),
            ("known", Kind::Identity, vec!["id"]),
            ("current", Kind::Current, vec!["id"]),
            ("batch_key", Kind::History, vec!["batch", "generation"]),
            ("batch_key:second", Kind::History, vec!["batch", "id"]),
            ("number", Kind::History, vec!["batch", "id"]),
        ] {
            let cell = reference(&graph, &json!(format!("@typeql:{name}")))?;
            let (origin, path) = history::projection(cell, &mut fetch)?
                .unwrap_or_else(|| panic!("expected a storage projection for {name}"));
            assert_eq!(origin.kind, kind, "{name}");
            assert_eq!(path, expected, "{name}");
        }
        Ok::<(), crate::CoreError>(())
    })?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)
}

#[test]
fn history_state_flattens_named_keys_in_order_and_unit_contributes_no_position() -> Result<()> {
    for empty in [true, false] {
        let mut syntax = family("Event", "code", json!("string"));
        let stable = if empty {
            json!({"$typeql_builtin":"Unit"})
        } else {
            json!("@typeql:tuple")
        };
        syntax[0]["options"]["entries"]["s:id"]["dimension"] = stable;
        if !empty {
            syntax.insert(
                0,
                json!({"kind":"sdk","name":"named_product","ref":"@typeql:tuple",
                "fields":{"kind":"table","entries":{
                   "s:sku":{"dimension":"integer"},"s:origin":{"dimension":"string"}
                }}}),
            );
        }
        let source = named("past", "Event");
        syntax.push(member("state_id", source, "id"));
        syntax.push(member("key", json!("@typeql:state_id"), "key"));
        let mut paths = Vec::new();
        syntax.push(member("current_id", named("now", "Event"), "id"));
        syntax.push(member("current_key", json!("@typeql:current_id"), "key"));
        if !empty {
            paths.extend([vec!["id", "origin"], vec!["id", "sku"]]);
            syntax.push(member("sku", json!("@typeql:current_key"), "sku"));
        }
        paths.push(vec!["revision"]);
        for index in 1..=paths.len() {
            syntax.push(
                json!({"kind":"sdk","name":"position","ref":format!("@typeql:p{index}"),
                "receiver":"@typeql:key","index":index}),
            );
        }
        let mut engine = declarations(syntax)?;
        engine.with(|| {
            let c = crate::context::current();
            let graph = c.module_graph.borrow();
            let mut fetch = c.store.fetch();
            let key = reference(&graph, &json!("@typeql:key"))?;
            let StaticType::Metric(metric) = c.store.require_result(&key)?.r#type else {
                panic!("expected state identity metric")
            };
            let null = Type::builtin(BuiltinKind::Null);
            assert_eq!(
                metric.result.product_layout(&null)?.unwrap().len(),
                paths.len()
            );
            for (i, expected) in paths.iter().enumerate() {
                let pos = reference(&graph, &json!(format!("@typeql:p{}", i + 1)))?;
                let (_, path) = history::projection(pos, &mut fetch)?.unwrap();
                assert_eq!(&path, expected);
            }
            if empty {
                let key = reference(&graph, &json!("@typeql:current_key"))?;
                let StaticType::Metric(metric) = c.store.require_result(&key)?.r#type else {
                    panic!("expected an empty key tuple")
                };
                assert!(metric.result.product_layout(&null)?.unwrap().is_empty());
            } else {
                let sku = reference(&graph, &json!("@typeql:sku"))?;
                let (owner, path) = history::projection(sku, &mut fetch)?.unwrap();
                assert_eq!(owner.kind, Kind::Current);
                assert_eq!(path, ["id", "sku"]);
            }
            Ok::<(), crate::CoreError>(())
        })?;
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        engine.command(Transaction::Commit)?;
    }
    Ok(())
}

/// Population and membership fingerprints of a table storing the history
/// `past.Event` after `edit` has changed its declarations.
fn log_fingerprints(edit: impl FnOnce(&mut Vec<Value>)) -> Result<(String, String)> {
    let mut rows = family("Event", "value", json!("string"));
    let domain = named("past", "Event");
    rows.extend(first_key_part("id", domain.clone(), true));
    for slot in ["revision", "version", "value", "batch"] {
        rows.push(member(slot, domain.clone(), slot));
    }
    rows.push(member("batch_id", json!("@typeql:batch"), "batch_id"));
    rows.push(member("generation", json!("@typeql:batch"), "generation"));
    let columns = [
        "id",
        "revision",
        "version",
        "value",
        "batch_id",
        "generation",
    ]
    .map(|name| json!({"name":name,"value":{"reference":format!("@typeql:{name}")}}));
    rows.push(
        json!({"kind":"export","ref":"@typeql:log","namespace":"@typeql:past","name":"Log",
        "table":{"domain":domain,"storage":{"kind":"table","entries":{
            "s:database":{"value":"main"},"s:table":{"value":"LOG"},
            "s:changes":{"kind":"table","entries":{"s:input":{"kind":"table","entries":{
                "s:database":{"value":"raw"},"s:table":{"value":"source"}
            }}}}
        }},"scope":{"namespace":"metrics"},"columns":columns}}),
    );
    edit(&mut rows);
    let mut engine = declarations(rows)?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)?;
    engine.published()?.population_fingerprints("past.Log")
}

#[test]
fn history_population_fingerprint_follows_the_branch_contract_alone() -> Result<()> {
    // No value is pinned: a pinned hash cannot tell an intended change of
    // the encoding from a regression. The contract is what must show.
    let row = |rows: &mut Vec<Value>, address: &str| {
        let index = rows
            .iter()
            .position(|row| row["ref"] == format!("@typeql:Event:{address}"))
            .expect("fixture declaration");
        rows.remove(index)
    };
    let original = log_fingerprints(|_| {})?;
    assert_eq!(log_fingerprints(|_| {})?, original);

    // Declarations outside the branches of this history change nothing:
    // another family, one more metric over the same states, and the order
    // in which the author listed the alternatives.
    let unrelated = log_fingerprints(|rows| {
        rows.extend(family("Other", "note", json!("integer")));
        rows.push(member("again", named("past", "Event"), "revision"));
        let mut union = row(rows, "union");
        let entries = &mut union["alternatives"]["entries"];
        let (first, last) = (entries["n:1"].take(), entries["n:3"].take());
        (entries["n:1"], entries["n:3"]) = (last, first);
        rows.insert(6, union);
    })?;
    assert_eq!(unrelated, original);

    // The contract of a branch is its label and its properties.
    let retyped = log_fingerprints(|rows| {
        for (address, at) in [("p1", 4), ("p4", 5)] {
            let mut field = row(rows, address);
            field["returns"] = json!("integer");
            rows.insert(at, field);
        }
    })?;
    let relabelled = log_fingerprints(|rows| {
        let mut branch = row(rows, "v4");
        branch["label"]["value"] = json!(5);
        rows.insert(2, branch);
    })?;
    let mut seen = vec![original];
    for changed in [retyped, relabelled] {
        assert!(!seen.contains(&changed), "{changed:?} repeats {seen:?}");
        seen.push(changed);
    }
    Ok(())
}

#[test]
fn branch_properties_of_different_kinds_project_their_union() -> Result<()> {
    // One branch refers to a user and the other holds a string. Branches
    // are disjoint, so the property needs no common type or kind.
    let mut syntax = family("User", "name", json!("string"));
    let mut deal = family("Deal", "buyer", named("known", "User"));
    let late = deal
        .iter_mut()
        .find(|row| row["ref"] == "@typeql:Deal:p4")
        .expect("fixture declaration");
    late["returns"] = json!("string");
    syntax.extend(deal);
    let engine = declarations(syntax)?;
    engine.with(|| {
        let c = crate::context::current();
        let mut fetch = c.store.fetch();
        let object = |ns, name| {
            c.store
                .cell_name(ns, name)
                .map(|name| name.expect("published history").cell)
        };
        let result = |cell| -> Result<Type> {
            match c.store.require_result(&cell)?.r#type {
                StaticType::Metric(metric) => Ok(metric.result),
                other => panic!("expected a metric, got {other:?}"),
            }
        };
        let past = history::domain(object("past", "Deal")?, &mut fetch)?.unwrap();
        let now = history::domain(object("now", "Deal")?, &mut fetch)?.unwrap();
        let user = history::domain(object("known", "User")?, &mut fetch)?.unwrap();
        let null = Type::builtin(BuiltinKind::Null);
        let either = user.key_type().union(&Type::builtin(BuiltinKind::String))?;
        assert_eq!(result(past.fields["buyer"])?, either.union(&null)?);
        assert_eq!(result(now.fields["buyer"])?, either);
        Ok::<(), crate::CoreError>(())
    })?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    Ok(())
}

#[test]
fn history_identity_and_live_keys_share_one_family_without_sharing_populations() -> Result<()> {
    let mut syntax = family("User", "name", json!("string"));
    syntax.extend(family("Deal", "buyer", named("known", "User")));
    syntax.extend([
        member("buyer", named("now", "Deal"), "buyer"),
        member("live_name", json!("@typeql:buyer"), "name"),
        member("batch", named("past", "Deal"), "batch"),
        member("generation", json!("@typeql:batch"), "generation"),
    ]);
    syntax.extend(first_key_part("foreign_id", json!("@typeql:buyer"), false));
    let mut engine = declarations(syntax)?;
    engine.with(|| {
        let c = crate::context::current();
        let graph = c.module_graph.borrow();
        let mut fetch = c.store.fetch();
        let lookup = |address: &str| reference(&graph, &json!(format!("@typeql:{address}")));
        let metric = |cell| -> Result<_> {
            let value = c.store.require_result(&cell)?;
            let StaticType::Metric(metric) = value.r#type else {
                panic!("expected a metric, got {:?}", value.value)
            };
            Ok(metric.result)
        };
        let object = |ns, name| {
            c.store
                .cell_name(ns, name)
                .map(|name| name.expect("published history").cell)
        };
        let past = history::domain(object("past", "Deal")?, &mut fetch)?.unwrap();
        let known = history::domain(object("known", "Deal")?, &mut fetch)?.unwrap();
        let now = history::domain(object("now", "Deal")?, &mut fetch)?.unwrap();
        let buyer = history::domain(object("known", "User")?, &mut fetch)?.unwrap();
        assert_eq!(past.branches.keys().copied().collect::<Vec<_>>(), [1, 4]);
        let v1 = Domain::dimension_cell(&past.variants[&Some(1)], &mut fetch)?.unwrap();
        let v4 = Domain::dimension_cell(&past.variants[&Some(4)], &mut fetch)?.unwrap();
        assert!(v1.upper().disjoint(v4.upper())?);
        assert!(matches!(
            v1.compatibility(&v4)?,
            crate::semantic_plan::domains::Compatibility::Compatible
        ));
        assert_eq!(past.family, now.family);
        assert!(known.key_type().disjoint(&buyer.key_type())?);
        assert_eq!(known.kind, Kind::Identity);
        assert_eq!(now.kind, Kind::Current);
        let all_keys = Domain::dimension_cell(&known.cell, &mut fetch)?.unwrap();
        let live_keys = Domain::dimension_cell(&now.cell, &mut fetch)?.unwrap();
        assert!(all_keys.covers(&live_keys)?);
        assert!(!live_keys.covers(&all_keys)?);
        let null = Type::builtin(BuiltinKind::Null);
        let string = Type::builtin(BuiltinKind::String);
        assert_eq!(
            metric(past.fields["buyer"])?,
            buyer.key_type().union(&null)?
        );
        assert_eq!(metric(now.fields["buyer"])?, buyer.key_type());
        assert_eq!(metric(lookup("foreign_id")?)?, buyer.id.union(&null)?);
        assert_eq!(metric(lookup("live_name")?)?, string.union(&null)?);
        assert_eq!(metric(lookup("generation")?)?, string);
        assert_eq!(
            history::projection(lookup("foreign_id")?, &mut fetch)?
                .unwrap()
                .1,
            ["buyer", "id"]
        );
        assert_eq!(
            history::projection(lookup("generation")?, &mut fetch)?
                .unwrap()
                .1,
            ["batch", "generation"]
        );
        for (id, expected) in [
            (past.fields["id"], false),
            (past.state_key.unwrap(), true),
            (known.fields["id"], true),
            (now.fields["id"], true),
        ] {
            assert_eq!(
                crate::invertibility::invertibility(&id, &mut fetch)?.is_some(),
                expected
            );
        }
        Ok::<(), crate::CoreError>(())
    })?;
    engine.saved_names_finish()?;
    engine.command(Transaction::Commit)?;
    let errors = engine.declaration_diagnostics(None)?;
    assert!(errors.is_empty(), "{errors:?}");
    Ok(())
}

#[test]
fn history_member_lookup_only_visits_formats_of_the_selected_family() -> Result<()> {
    let mut syntax = family("Alpha", "reading", json!("string"));
    syntax.extend(family("Beta", "reading", json!("integer")));
    let mut engine = declarations(syntax)?;
    let verify = || -> Result<()> {
        let c = crate::context::current();
        let mut fetch = c.store.fetch();
        let key = CellNameKey::MetricFamily {
            namespace: "metrics".into(),
            name: "reading".into(),
        };
        let all = c.store.cell_selector_bindings(&key)?;
        for name in ["Alpha", "Beta"] {
            let id = c.store.cell_name("past", name)?.unwrap().cell;
            let roots = Domain::dimension_cell(&id, &mut fetch)?
                .unwrap()
                .nominal_roots()
                .unwrap();
            let (selected, _) = c.store.nominal_selection_bindings(&key, &roots)?;
            assert!(!selected.is_empty() && selected.len() < all.len());
            for binding in &all {
                let domain = Domain::metric_cell(&binding.cell, &mut fetch)?.unwrap();
                assert_eq!(
                    selected.iter().any(|entry| entry.key == binding.key),
                    domain.nominal_roots().as_ref() == Some(&roots)
                );
            }
        }
        Ok(())
    };
    engine.with(verify)?;
    engine.saved_names_finish()?;
    engine.command(Transaction::Commit)?;
    engine.with(verify)?;
    let errors = engine.declaration_diagnostics(None)?;
    assert!(errors.is_empty(), "{errors:?}");
    Ok(())
}

#[test]
fn history_rejects_repeated_labels_missing_deleted_and_invalid_role_declarations() -> Result<()> {
    for case in ["repeated", "missing", "role"] {
        let mut syntax = family("Deal", "amount", json!("number"));
        syntax.truncate(7);
        match case {
            "repeated" => syntax[2]["label"]["value"] = json!(1),
            "missing" => {
                let entries = syntax[6]["alternatives"]["entries"]
                    .as_object_mut()
                    .unwrap();
                let v1 = entries.remove("n:3").unwrap();
                entries.insert("n:2".into(), v1);
            }
            "role" => syntax[4]["name"] = json!("version"),
            _ => unreachable!(),
        }
        let mut engine = declarations(syntax)?;
        engine.saved_names_finish()?;
        engine.command(Transaction::Commit)?;
        let errors = engine.declaration_diagnostics(None)?;
        assert!(
            errors.iter().any(|e| e.message.contains("history")),
            "{case}: {errors:?}"
        );
    }
    Ok(())
}

#[test]
fn history_keys_and_revisions_exclude_empty_nullable_and_mixed_carriers() -> Result<()> {
    for (operator, right) in [
        ("intersection", "string"),
        ("public_union", "null"),
        ("public_union", "string"),
    ] {
        for role in ["id", "revision"] {
            let mut rows = family("Reading", "label", json!("string"));
            rows[0]["options"]["entries"][format!("s:{role}")]["dimension"] =
                json!("@typeql:invalid");
            rows.insert(
                0,
                json!({"kind":"sdk","name":"set_operation","operator":operator,
                "ref":"@typeql:invalid","left":{"dimension":"integer"},
                "right":{"dimension":right}}),
            );
            let mut engine = declarations(rows)?;
            engine.saved_names_finish()?;
            engine.command(Transaction::Commit)?;
            let errors = engine.declaration_diagnostics(None)?;
            assert!(
                errors
                    .iter()
                    .any(|e| e.message.contains(&format!("history {role}"))),
                "{role} with {operator} {right}: {errors:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn current_keys_belong_to_the_image_of_the_same_history_slice() -> Result<()> {
    let mut syntax = family("Reading", "label", json!("string"));
    syntax.extend(family("Other", "label", json!("string")));
    syntax.push(member("revision", named("past", "Reading"), "revision"));
    for (name, limit) in [("early", 3), ("late", 9)] {
        let token = |suffix: &str| format!("@typeql:{name}:{suffix}");
        syntax.extend([
            json!({"kind":"call","ref":token("before"),"callee":"@typeql:revision",
                "method":"lte","arguments":[{"value":limit}]}),
            json!({"kind":"call","ref":token("states"),"callee":named("past", "Reading"),
                "method":"filter","arguments":[{"reference":token("before")}]}),
            member(&format!("{name}:key"), json!(token("states")), "key"),
            json!({"kind":"sdk","name":"image","ref":token("keys"),
                "value":token("key"),"argument_count":0}),
            json!({"kind":"sdk","name":"current","ref":token("live"),
                "receiver":token("states"),"argument_count":0}),
        ]);
    }
    let mut engine = declarations(syntax)?;
    engine.with(|| {
        let c = crate::context::current();
        let graph = c.module_graph.borrow();
        let mut fetch = c.store.fetch();
        let mut lookup = |address: &str| -> Result<_> {
            let cell = reference(&graph, &json!(format!("@typeql:{address}")))?;
            Ok(Domain::dimension_cell(&cell, &mut fetch)?.expect("history population"))
        };
        let keys = lookup("Reading:image")?;
        let early = lookup("early:keys")?;
        let live = lookup("early:live")?;
        let later = lookup("late:live")?;
        assert!(keys.covers(&early)?);
        assert!(early.covers(&live)?);
        // Deletions stay in the image. A later slice can also see new keys.
        assert!(!live.covers(&early)?);
        assert!(!early.covers(&later)?);
        assert!(!early.covers(&keys)?);
        let family = keys.nominal_roots().expect("KeyOf family");
        assert_eq!(live.nominal_roots().as_ref(), Some(&family));
        assert_eq!(later.nominal_roots().as_ref(), Some(&family));
        assert!(live.disjoint(&lookup("Other:current")?)?);
        assert!(live.disjoint(&lookup("early:states")?)?);
        assert!(live.upper().disjoint(&Type::builtin(BuiltinKind::Number))?);
        Ok::<(), crate::CoreError>(())
    })?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)?;
    Ok(())
}

#[test]
fn history_subsets_preserve_identity_but_have_different_current_sets() -> Result<()> {
    let mut syntax = family("Deal", "amount", json!("number"));
    let mut part = syntax[6].clone();
    part["ref"] = json!("@typeql:part");
    part["alternatives"]["entries"] = json!({
        "n:1":{"reference":"@typeql:Deal:v1"},
        "n:2":{"reference":"@typeql:Deal:deleted"},
    });
    syntax.extend([
        part,
        json!({"kind":"sdk","name":"current","ref":"@typeql:part_current",
        "receiver":"@typeql:part","argument_count":0}),
    ]);
    let mut engine = declarations(syntax)?;
    engine.with(|| {
        let c = crate::context::current();
        let graph = c.module_graph.borrow();
        let mut fetch = c.store.fetch();
        let mut lookup = |address: &str| -> Result<_> {
            let cell = reference(&graph, &json!(format!("@typeql:{address}")))?;
            Ok(history::domain(cell, &mut fetch)?.unwrap())
        };
        let full = lookup("Deal:union")?;
        let part = lookup("part")?;
        let live = lookup("Deal:current")?;
        let narrow = lookup("part_current")?;
        assert_eq!(full.family, part.family);
        assert_ne!(part.key_type(), full.key_type());
        assert!(part.key_type().subtype(&full.key_type())?);
        let mut domain = |d: &history::Domain| -> Result<_> {
            Ok(Domain::dimension_cell(&d.cell, &mut fetch)?.unwrap())
        };
        assert!(domain(&full)?.covers(&domain(&part)?)?);
        assert!(!domain(&part)?.covers(&domain(&full)?)?);
        assert!(!domain(&live)?.covers(&domain(&narrow)?)?);
        assert!(!domain(&narrow)?.covers(&domain(&live)?)?);
        Ok::<(), crate::CoreError>(())
    })?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)?;
    Ok(())
}

fn save(engine: &Engine, module: &str, syntax: Vec<Value>, default: bool) -> Result<()> {
    save_into(engine, module, syntax, default.then_some("metrics"))
}

fn save_into(
    engine: &Engine,
    module: &str,
    syntax: Vec<Value>,
    default: Option<&str>,
) -> Result<()> {
    engine.saved_name_scope(module, false, true)?;
    declare_in(engine, module, syntax, default)?;
    engine.save_module_return(crate::lua_boundary::ModuleSave {
        name: module.into(),
        path: format!("{module}.lua"),
        output: crate::lua_boundary::LuaValue::Literal(crate::datum::Datum::Boolean(true)),
        callables: Default::default(),
        conservative: Vec::new(),
    })?;
    engine.saved_name_scope_finish(module, false)
}

#[test]
fn history_consumers_recover_current_and_key_image_when_provider_changes() -> Result<()> {
    fn build(engine: &mut Engine, first: bool, v4: bool) -> Result<Vec<crate::storage::CellId>> {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("z")?;
        let previous_keys = engine.with(|| {
            let store = &crate::context::current().store;
            let mut keys = Vec::new();
            for ns in ["past", "known", "now"] {
                if let Some(name) = store.cell_name(ns, "Deal")? {
                    keys.push((ns, store.cell_dimension_domain(&name.cell)?.unwrap().key()?));
                }
            }
            Ok::<_, crate::CoreError>(keys)
        })?;
        let mut provider = family("Deal", "amount", json!("number"));
        let mut reader = provider.split_off(8);
        reader[3]["receiver"] = named("past", "Alias");
        if first {
            save(engine, "a", reader, true)?;
        }
        provider.push(
            json!({"kind":"export","ref":"@typeql:alias","namespace":"@typeql:past",
            "name":"Alias","value":named("past", "Deal")}),
        );
        if v4 {
            let mut field = provider[5].clone();
            field["ref"] = json!("@typeql:currency");
            field["name"] = json!("currency");
            field["returns"] = json!("string");
            provider.insert(6, field);
        } else {
            let entries = provider[6]["alternatives"]["entries"]
                .as_object_mut()
                .unwrap();
            let v1 = entries.remove("n:3").unwrap();
            entries.insert("n:1".into(), v1);
            provider.remove(5);
            provider.remove(2);
        }
        save(engine, "z", provider, true)?;
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        let snapshot = engine.with(|| {
            let store = &crate::context::current().store;
            let mut cells = Vec::new();
            for ns in ["past", "known", "now"] {
                let cell = store.cell_name(ns, "Deal")?.unwrap().cell;
                let key = store.cell_dimension_domain(&cell)?.unwrap().key()?;
                for (_, previous) in previous_keys
                    .iter()
                    .filter(|(old_ns, previous)| *old_ns == ns && *previous != key)
                {
                    for field in ["id", "amount", "currency"] {
                        let address = CellNameKey::metric("metrics", field, *previous);
                        assert!(
                            store.cell_get_name(&address)?.is_none(),
                            "stale {ns}.{field}"
                        );
                    }
                }
                let d = history::domain(cell, &mut store.fetch())?.unwrap();
                cells.push(cell);
                for name in ["id", "amount", "currency"] {
                    let address = CellNameKey::metric("metrics", name, key);
                    let actual = store.cell_get_name(&address)?.map(|x| x.cell);
                    let present = name != "id" && ns != "known" && (name != "currency" || v4);
                    assert_eq!(actual.is_some(), present, "{ns}.{name}, v4={v4}");
                    assert_eq!(
                        actual.as_ref(),
                        d.fields.get(name).filter(|_| name != "id"),
                        "{ns}.{name}"
                    );
                    cells.extend(actual);
                }
            }
            Ok::<_, crate::CoreError>(cells)
        })?;
        engine.command(Transaction::Commit)?;
        Ok(snapshot)
    }

    let mut warm = Engine::memory()?;
    let initial = build(&mut warm, true, false)?;
    let expanded = build(&mut warm, false, true)?;
    assert_eq!(expanded, build(&mut Engine::memory()?, true, true)?);
    assert_eq!(initial, build(&mut warm, false, false)?);
    Ok(())
}

#[test]
fn history_image_needs_no_metric_namespace_and_rejects_reserved_id_after_late_import() -> Result<()>
{
    for duplicate in [false, true] {
        let mut engine = Engine::memory()?;
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("a")?;
        let mut provider = family("Deal", "amount", json!("number"));
        let mut consumer = provider.split_off(8);
        consumer.truncate(3);
        if duplicate {
            consumer[1]["names"] = json!({"kind":"table","entries":{"n:1":{"value":"id"}}});
            consumer[1]["argument_count"] = json!(1);
        }
        save(&engine, "a", consumer, duplicate)?;
        save(&engine, "z", provider, true)?;
        engine.saved_names_finish()?;
        let errors = engine.declaration_diagnostics(None)?;
        if duplicate {
            assert!(
                errors
                    .iter()
                    .any(|e| e.message.contains("reserved") && e.message.contains("id")),
                "{errors:?}"
            );
        } else {
            assert!(errors.is_empty(), "{errors:?}");
            engine.with(|| {
                let store = &crate::context::current().store;
                let published = store.cell_name("known", "Deal")?.unwrap();
                let image = history::domain(published.cell, &mut store.fetch())?.unwrap();
                assert_eq!(image.kind, Kind::Identity);
                Ok::<(), crate::CoreError>(())
            })?;
        }
        engine.command(Transaction::Commit)?;
    }
    Ok(())
}

#[test]
fn history_image_rechecks_a_previously_ordinary_image_without_registering_id() -> Result<()> {
    for explicit_name in [false, true] {
        let mut engine = Engine::memory()?;
        for (index, history) in [false, true, false].into_iter().enumerate() {
            engine.command(Transaction::Begin)?;
            engine.saved_names_begin("z")?;
            let mut provider = family("Deal", "amount", json!("number"));
            let mut consumer = provider.split_off(8);
            if !history {
                provider = vec![
                    json!({"kind":"dimension","ref":"@typeql:ordinary","namespace":"past",
                        "name":"Deal","arguments":1,"options":{"kind":"table",
                        "entries":{"s:key":{"dimension":{"$typeql_builtin":"Number"}}}}}),
                    json!({"kind":"export","ref":"@typeql:exported","namespace":"@typeql:past",
                        "name":"Deal","value":"@typeql:ordinary"}),
                    json!({"kind":"field","ref":"@typeql:raw","domain":"@typeql:ordinary",
                        "name":"key","namespace":"metrics","returns":"integer"}),
                ];
            }
            save(&engine, "z", provider, true)?;
            if index == 0 {
                consumer.truncate(3);
                if explicit_name {
                    consumer[1]["names"] =
                        json!({"kind":"table","entries":{"n:1":{"value":"object"}}});
                    consumer[1]["argument_count"] = json!(1);
                }
                save(&engine, "a", consumer, explicit_name)?;
            }
            engine.saved_names_finish()?;
            let errors = engine.declaration_diagnostics(None)?;
            assert!(errors.is_empty(), "{errors:?}");
            engine.with(|| {
                let store = &crate::context::current().store;
                let published = store.cell_name("known", "Deal")?.unwrap();
                let value = store.require_result(&published.cell)?;
                assert_eq!(
                    {
                        assert!(matches!(value.r#type, StaticType::Set(_)));
                        history::domain(published.cell, &mut store.fetch())?.is_some()
                    },
                    history,
                    "image was not rechecked on revision {index}"
                );
                Ok::<(), crate::CoreError>(())
            })?;
            engine.command(Transaction::Commit)?;
        }
    }
    Ok(())
}

fn published_branches(family_name: &str, currency: bool) -> Vec<Value> {
    let mut provider = family(family_name, "amount", json!("number"));
    provider.truncate(8);
    if currency {
        let mut field = provider[4].clone();
        field["ref"] = json!("@typeql:currency");
        field["name"] = json!("currency");
        field["returns"] = json!("string");
        provider.insert(6, field);
    }
    for (name, variant) in [("V", "v1"), ("D", "deleted")] {
        provider.push(json!({"kind":"export","ref":format!("@typeql:branch:{name}"),
            "namespace":"@typeql:past","name":name,"value":format!("@typeql:{family_name}:{variant}")}));
    }
    provider
}

fn branch_reader() -> Vec<Value> {
    let mut batch = member("batch", named("known", "H"), "batch");
    let mut batch_id = member("batch_id", json!("@typeql:batch"), "batch_id");
    for read in [&mut batch, &mut batch_id] {
        read["scope"]["namespace"] = json!("known");
    }
    vec![
        json!({"kind":"sdk","name":"one_of","ref":"@typeql:imported",
            "alternatives":{"kind":"table","entries":{
                "n:1":{"dimension":named("past", "V")},"n:2":{"dimension":named("past","D")}}}}),
        json!({"kind":"export","ref":"@typeql:published","namespace":"@typeql:known",
            "name":"H","value":"@typeql:imported"}),
        json!({"kind":"sdk","name":"current","ref":"@typeql:current",
            "argument_count":0,"receiver":named("known","H")}),
        json!({"kind":"export","ref":"@typeql:current_export","namespace":"@typeql:known",
            "name":"C","value":"@typeql:current"}),
        batch,
        batch_id,
        json!({"kind":"unused_read","input":"@typeql:batch_id"}),
    ]
}

#[test]
fn history_one_of_imported_branches_tracks_fields_registry_and_family_in_both_orders() -> Result<()>
{
    fn run(consumer_first: bool) -> Result<Vec<Vec<crate::storage::CellId>>> {
        let mut engine = Engine::memory()?;
        let mut snapshots = Vec::new();
        let mut old_batch = None;
        for (index, (name, currency)) in [
            ("Deal", false),
            ("Deal", true),
            ("Deal", false),
            ("Other", false),
        ]
        .into_iter()
        .enumerate()
        {
            engine.command(Transaction::Begin)?;
            engine.saved_names_begin("z")?;
            if index == 0 && consumer_first {
                save_into(&engine, "a", branch_reader(), Some("known"))?;
            }
            save(&engine, "z", published_branches(name, currency), true)?;
            if index == 0 && !consumer_first {
                save_into(&engine, "a", branch_reader(), Some("known"))?;
            }
            engine.saved_names_finish()?;
            engine.validate_declarations()?;
            let snapshot = engine.with(|| {
                let store = &crate::context::current().store;
                let mut fetch = store.fetch();
                let source = store.cell_name("past", name)?.unwrap().cell;
                let source = history::domain(source, &mut fetch)?.unwrap();
                let mut cells = Vec::new();
                for (object, kind) in [("H", Kind::History), ("C", Kind::Current)] {
                    let cell = store.cell_name("known", object)?.unwrap().cell;
                    let d = history::domain(cell, &mut fetch)?.expect("history recognised");
                    assert_eq!(d.kind, kind);
                    assert_eq!(d.family, source.family);
                    assert_eq!(d.branches.len(), 1);
                    let domain = store.cell_dimension_domain(&cell)?.unwrap().key()?;
                    cells.push(cell);
                    for field in ["id", "amount", "currency"] {
                        let address = CellNameKey::metric("known", field, domain);
                        let actual = store.cell_get_name(&address)?.map(|x| x.cell);
                        assert_eq!(
                            actual.is_some(),
                            field != "id" && (field != "currency" || currency)
                        );
                        assert_eq!(
                            actual.as_ref(),
                            d.fields.get(field).filter(|_| field != "id")
                        );
                        cells.extend(actual);
                    }
                }
                let registry = history::recipe(
                    crate::storage::cell_operation::Operation::HistoryBatch,
                    [source.declaration],
                )
                .id()?;
                let key = store.cell_dimension_domain(&registry)?.unwrap().key()?;
                let address = CellNameKey::metric("known", "batch_id", key);
                let batch = store.cell_get_name(&address)?.expect("batch id").cell;
                assert_eq!(batch, history::field(registry, "id").id()?);
                if let Some(previous) = old_batch
                    .replace(address.clone())
                    .filter(|old| *old != address)
                {
                    assert!(store.cell_get_name(&previous)?.is_none());
                }
                cells.push(batch);
                Ok::<_, crate::CoreError>(cells)
            })?;
            engine.command(Transaction::Commit)?;
            snapshots.push(snapshot);
        }
        assert_eq!(snapshots[0], snapshots[2]);
        assert_ne!(snapshots[2], snapshots[3]);
        Ok(snapshots)
    }
    assert_eq!(run(true)?, run(false)?);
    Ok(())
}

#[test]
fn history_reference_id_keeps_filters_on_the_selected_current_or_known_keys() -> Result<()> {
    for (namespace, kind) in [
        ("now", Kind::Current),
        ("known", Kind::Identity),
        ("past", Kind::Filtered),
    ] {
        let mut syntax = family("User", "name", json!("string"));
        syntax.extend(first_key_part(
            "user_id",
            named(namespace, "User"),
            kind == Kind::Filtered,
        ));
        syntax.extend([
            json!({"kind":"call","ref":"@typeql:positive","callee":"@typeql:user_id",
                "method":"gt","arguments":[{"value":0}]}),
            json!({"kind":"call","ref":"@typeql:some","callee":named(namespace,"User"),
                "method":"filter","arguments":[{"reference":"@typeql:positive"}]}),
        ]);
        syntax.extend(family("Deal", "buyer", json!("@typeql:some")));
        syntax.push(member("buyer", named("now", "Deal"), "buyer"));
        syntax.extend(first_key_part(
            "buyer_id",
            json!("@typeql:buyer"),
            kind == Kind::Filtered,
        ));
        let mut engine = declarations(syntax)?;
        engine.with(|| {
            let c = crate::context::current();
            let graph = c.module_graph.borrow();
            let mut fetch = c.store.fetch();
            let lookup = |address: &str| reference(&graph, &json!(format!("@typeql:{address}")));
            let target = history::reference(lookup("buyer")?, &mut fetch)?.unwrap();
            assert_eq!(target.cell, lookup("some")?);
            assert_eq!(target.kind, kind);
            let (origin, path) = history::projection(lookup("buyer_id")?, &mut fetch)?.unwrap();
            assert_eq!(origin.kind, Kind::Current);
            assert_eq!(path, ["buyer", "id"]);
            if kind != Kind::Filtered {
                let source = history::source_history(target.cell, &mut fetch)?.unwrap();
                assert_eq!(
                    source.cell,
                    c.store.cell_name("past", "User")?.unwrap().cell
                );
            }
            Ok::<(), crate::CoreError>(())
        })?;
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        engine.command(Transaction::Commit)?;
    }
    Ok(())
}

#[test]
fn history_imported_one_of_recovers_a_partial_alias_without_losing_repeated_labels() -> Result<()> {
    let mut engine = Engine::memory()?;
    for (revision, alias) in ["V", "D"].into_iter().enumerate() {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("b")?;
        if revision == 0 {
            save(&engine, "provider", published_branches("Deal", false), true)?;
            let mut reader = branch_reader();
            reader[0]["alternatives"]["entries"]["n:2"]["dimension"] = named("past", "Later");
            save_into(&engine, "a", reader, Some("known"))?;
        }
        save(
            &engine,
            "b",
            vec![json!({"kind":"export","ref":"@typeql:later",
            "namespace":"@typeql:past","name":"Later","value":named("past",alias)})],
            true,
        )?;
        engine.saved_names_finish()?;
        if revision == 0 {
            let errors = engine.declaration_diagnostics(None)?;
            assert!(
                errors
                    .iter()
                    .any(|e| e.message.contains("distinct versions")),
                "{errors:?}"
            );
        } else {
            engine.validate_declarations()?;
            engine.with(|| {
                let store = &crate::context::current().store;
                let current = store.cell_name("known", "C")?.unwrap().cell;
                let d = history::domain(current, &mut store.fetch())?.unwrap();
                assert_eq!(d.kind, Kind::Current);
                assert!(d.fields.contains_key("amount"));
                Ok::<(), crate::CoreError>(())
            })?;
        }
        engine.command(Transaction::Commit)?;
    }
    Ok(())
}

#[test]
fn history_tracks_added_and_withdrawn_branch_declarations_in_another_module() -> Result<()> {
    let mut engine = Engine::memory()?;
    for (revision, present) in [false, true, false].into_iter().enumerate() {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("fields")?;
        if revision == 0 {
            let mut base = family("Deal", "amount", json!("number"));
            base.push(
                json!({"kind":"export","ref":"@typeql:version","namespace":"@typeql:past",
                "name":"V4","value":"@typeql:Deal:v4"}),
            );
            save(&engine, "provider", base, true)?;
        }
        let extra = present.then(|| json!({"kind":"field","ref":"@typeql:currency",
            "domain":named("past", "V4"),"name":"currency","namespace":"metrics","returns":"string"}));
        save(&engine, "fields", extra.into_iter().collect(), true)?;
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        engine.with(|| {
            let store = &crate::context::current().store;
            for ns in ["past", "now"] {
                let cell = store.cell_name(ns, "Deal")?.unwrap().cell;
                let d = history::domain(cell, &mut store.fetch())?.unwrap();
                let key = store.cell_dimension_domain(&cell)?.unwrap().key()?;
                let address = CellNameKey::metric("metrics", "currency", key);
                let actual = store.cell_get_name(&address)?.map(|x| x.cell);
                assert_eq!(actual.is_some(), present, "{ns}, revision {revision}");
                assert_eq!(actual.as_ref(), d.fields.get("currency"));
            }
            Ok::<(), crate::CoreError>(())
        })?;
        engine.command(Transaction::Commit)?;
    }
    Ok(())
}

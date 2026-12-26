use super::*;
use crate::storage::{CellInput, ProjectName, ReadCells};

fn header(name: &str, waiting: bool) -> Value {
    let mut entry = json!({"kind":"sdk", "name":"family","ref":format!("@typeql:{name}"),
    "argument_count":1,"options":{"kind":"table","entries":{
        "s:name":{"value":format!("shop.{name}")},
        "s:key":{"dimension":"integer"},"s:revision":{"dimension":"integer"}
    }}});
    if waiting {
        entry["options"]["entries"]["s:versions"] = json!({"kind":"table","entries":{
             "n:1":{"value":1},"n:2":{"value":0}
        }});
    }
    entry
}

fn field(owner: &str, name: &str, target: &str) -> Value {
    json!({"kind":"field","ref":format!("@typeql:{owner}:{name}"),
        "domain":format!("@typeql:{owner}"), "name":name, "returns":target})
}

fn published(name: &str, objects: bool) -> Result<history::Domain> {
    let store = &crate::context::current().store;
    let name = format!("shop.{name}");
    let key = CellNameKey::Project(if objects {
        ProjectName::FamilyObjects(name)
    } else {
        ProjectName::Family(name)
    });
    let descriptor = store
        .cell_get_name(&key)?
        .ok_or("missing family publication")?;
    Ok(history::domain(descriptor.cell, &mut store.fetch())?.ok_or("missing family domain")?)
}

#[test]
fn disjoint_guards_select_a_json_name_or_a_direct_key_component() -> Result<()> {
    let mut entry = header("Deal", false);
    entry["options"]["entries"]["s:versions"] = json!({"kind":"table","entries":{
        "n:1":{"value":-1}, "n:2":{"value":2}, "n:3":{"value":1}, "n:4":{"value":-2}
    }});
    let h = json!("@typeql:Deal");
    let mut syntax = vec![entry, member("v", h.clone(), "version")];
    syntax.extend(first_key_part("stable", h, true));
    for (version, name, returns, from) in [
        (
            -1,
            "deleted",
            json!({"$typeql_literal":{"dtype":{"$typeql_builtin":"Bool"},"value":true}}),
            json!({"value":"gone"}),
        ),
        (
            2,
            "code",
            json!("integer"),
            json!({"reference":"@typeql:stable"}),
        ),
        (1, "code", json!("string"), json!({"value":"external"})),
        (-2, "problem", json!("string"), json!({"value":"code"})),
    ] {
        let guard = format!("@typeql:guard:{version}");
        syntax.push(json!({"kind":"call","ref":guard,"callee":"@typeql:v",
            "method":"eq","arguments":[{"value":version}]}));
        syntax.push(
            json!({"kind":"field","ref":format!("@typeql:field:{version}"),
            "domain":"@typeql:Deal", "name":name, "returns":returns,
            "options":{"kind":"table","entries":{
                "s:from":from,"s:when":{"reference":guard}
            }}}),
        );
    }
    for row in &mut syntax {
        if row["kind"] == "member" {
            row["scope"] = json!({"path":"fixture.lua"});
        }
    }
    let mut engine = declarations(syntax)?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.with(|| {
        let h = published("Deal", false)?;
        assert_eq!(
            h.input_field(2, "code").unwrap().source,
            history::FieldSource::Key(vec![])
        );
        assert_eq!(
            h.input_field(1, "code").unwrap().source,
            history::FieldSource::Json("external".into())
        );
        assert!(h.input_field(-1, "code").is_none());
        assert!(h.input_field(-2, "code").is_none());
        Ok::<(), crate::CoreError>(())
    })?;
    engine.command(Transaction::Commit)
}

#[test]
fn derived_links_keep_the_target_key_after_image_and_case() -> Result<()> {
    let mut syntax = vec![
        header("User", true),
        header("Deal", false),
        field("Deal", "buyer", "@typeql:User:objects"),
        field("Deal", "seller", "@typeql:User:objects"),
        member("buyer", json!("@typeql:Deal"), "buyer"),
        member("seller", json!("@typeql:Deal"), "seller"),
        member("rev", json!("@typeql:Deal"), "revision"),
        json!({"kind":"sdk","name":"image","ref":"@typeql:buyers","argument_count":0,"value":"@typeql:buyer"}),
        json!({"kind":"call","ref":"@typeql:early","callee":"@typeql:rev","method":"lte","arguments":[{"value":7}]}),
        json!({"kind":"call","ref":"@typeql:chosen","callee":"@typeql:Deal","method":"case","arguments":[{"kind":"table","entries":{
            "n:1":{"kind":"table","entries":{"n:1":{"reference":"@typeql:early"},"n:2":{"reference":"@typeql:buyer"}}},
            "s:default":{"reference":"@typeql:seller"}
        }}]}),
    ];
    for (name, value) in [
        ("image_id", "@typeql:buyers"),
        ("case_id", "@typeql:chosen"),
    ] {
        syntax.extend(first_key_part(name, json!(value), false));
    }
    for row in &mut syntax {
        if row["kind"] == "member" {
            row["scope"] = json!({"path":"fixture.lua"});
        }
    }
    let mut engine = declarations(syntax)?;
    engine.check_references(&["@typeql:image_id".into(), "@typeql:case_id".into()])?;
    engine.with(|| {
        let context = crate::context::current();
        let graph = context.module_graph.borrow();
        let mut fetch = context.store.fetch();
        let target =
            history::domain(reference(&graph, &json!("@typeql:User"))?, &mut fetch)?.unwrap();
        for address in ["@typeql:image_id", "@typeql:case_id"] {
            let id = reference(&graph, &json!(address))?;
            let StaticType::Metric(metric) = &fetch.cell(&id)?.result.r#type else {
                panic!("expected target id at {address}")
            };
            assert_eq!(metric.result, target.id);
        }
        Ok::<(), crate::CoreError>(())
    })?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.command(Transaction::Commit)
}

#[test]
fn reciprocal_links_depend_only_on_headers_and_direct_witnesses() -> Result<()> {
    let mut engine = declarations(vec![
        header("User", true),
        header("Deal", false),
        header("Other", false),
        field("User", "last_deal", "@typeql:Deal:objects"),
        field("Deal", "buyer", "@typeql:User:objects"),
        field("Deal", "seller", "@typeql:User:objects"),
        field("User", "manager", "@typeql:User:objects"),
    ])?;
    engine.saved_names_finish()?;
    engine.validate_declarations()?;
    engine.with(|| {
        let store = &crate::context::current().store;
        let mut fetch = store.fetch();
        for (own, target, waiting) in [("User", "Deal", true), ("Deal", "User", false)] {
            let h = published(own, false)?;
            let j = published(target, false)?;
            let k = published(own, true)?;
            assert_eq!(h.kind, Kind::History);
            assert_eq!(k.kind, Kind::Known);
            assert_eq!(
                fetch.cell(&h.cell)?.formula.inputs,
                vec![
                    CellInput::Cell(h.declaration),
                    CellInput::Cell(j.declaration)
                ]
            );
            assert_eq!(
                fetch.cell(&k.cell)?.formula.inputs,
                vec![
                    CellInput::Cell(h.cell),
                    CellInput::Cell(j.cell),
                    CellInput::Name(CellNameKey::Project(ProjectName::Families))
                ]
            );
            let null = Type::builtin(BuiltinKind::Null);
            let zero = Type::builtin(BuiltinKind::Number).literal(&0_i64.into())?;
            for (id, variant, intersects) in [
                (k.fields["latest"], &null, waiting),
                (k.fields["version"], &zero, waiting),
                (h.fields["version"], &zero, false),
            ] {
                let StaticType::Metric(metric) = &fetch.cell(&id)?.result.r#type else {
                    panic!("expected history metric")
                };
                assert_eq!(!metric.result.disjoint(variant)?, intersects);
            }
        }
        Ok::<(), crate::CoreError>(())
    })?;
    engine.command(Transaction::Commit)
}

#[test]
fn another_module_can_retarget_a_family_reference_without_replaying_the_reader() -> Result<()> {
    let mut engine = Engine::memory()?;
    for (round, target) in ["Person", "Company", "Person"].into_iter().enumerate() {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("a")?;
        let provider = vec![
            header("Person", true),
            header("Company", true),
            json!({"kind":"export","ref":"@typeql:target","namespace":"@typeql:known",
                "name":"Contact","value":format!("@typeql:{target}:objects")}),
        ];
        save(&engine, "a", provider, true)?;
        if round == 0 {
            let mut field = field("Deal", "buyer", "integer");
            field["returns"] = named("known", "Contact");
            save(&engine, "z", vec![header("Deal", false), field], true)?;
        }
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        engine.with(|| {
            let deal = published("Deal", false)?;
            let context = crate::context::current();
            let mut fetch = context.store.fetch();
            let linked = history::reference(deal.fields["buyer"], &mut fetch)?
                .ok_or("lost declared reference")?;
            assert_eq!(linked.family, published(target, false)?.family);
            for name in ["Person", "Company"] {
                let object = published(name, true)?;
                let node = fetch.cell(&object.cell)?;
                assert_eq!(
                    node.formula.inputs.contains(&CellInput::Cell(deal.cell)),
                    name == target
                );
            }
            Ok::<(), crate::CoreError>(())
        })?;
        engine.command(Transaction::Commit)?;
    }
    Ok(())
}

#[test]
fn key_and_revision_read_the_new_schema_after_a_public_alias_changes() -> Result<()> {
    let mut engine = Engine::memory()?;
    let mut roots = vec![];
    for (round, kind) in [
        BuiltinKind::String,
        BuiltinKind::Number,
        BuiltinKind::String,
    ]
    .into_iter()
    .enumerate()
    {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("a")?;
        save(
            &engine,
            "a",
            vec![
                json!({"kind":"export","ref":"@typeql:schema","namespace":"@typeql:known",
                "name":"Schema","value":{"$typeql_builtin":kind}}),
            ],
            true,
        )?;
        if round == 0 {
            let mut reader = header("Deal", false);
            for key in ["s:key", "s:revision"] {
                reader["options"]["entries"][key]["dimension"] = named("known", "Schema");
            }
            let point = json!({"kind":"sdk","name":"named_product","ref":"@typeql:point",
            "fields":{"kind":"table","entries":{
               "s:x":{"dimension":named("known","Schema")},"s:y":{"dimension":"integer"}
            }}});
            save(
                &engine,
                "z",
                vec![
                    reader,
                    header("Other", false),
                    point,
                    field("Other", "point", "@typeql:point"),
                ],
                true,
            )?;
        }
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        engine.with(|| {
            let history = published("Deal", false)?;
            assert_eq!(history.id, Type::builtin(kind.clone()));
            assert_eq!(history.revision, history.id);
            let other = published("Other", false)?;
            let point = other
                .input_field(1, "point")
                .ok_or("missing point declaration")?;
            let x = point
                .dtype
                .project_roles(&["x".into()], &Type::builtin(BuiltinKind::Null))?;
            assert_eq!(x, Some(Type::builtin(kind)));
            roots.push(history.family);
            Ok::<(), crate::CoreError>(())
        })?;
        engine.command(Transaction::Commit)?;
    }
    assert_ne!(roots[0], roots[1]);
    assert_eq!(roots[0], roots[2]);
    Ok(())
}

#[test]
fn field_order_is_irrelevant_and_a_new_reference_changes_only_the_target_objects() -> Result<()> {
    let mut engine = Engine::memory()?;
    let mut build = |reference: bool, reverse: bool| -> Result<_> {
        engine.command(Transaction::Begin)?;
        engine.saved_names_begin("z")?;
        let mut syntax = vec![
            header("User", true),
            header("Deal", false),
            field("User", "code", "string"),
            field("User", "rank", "integer"),
        ];
        if reverse {
            syntax.swap(2, 3);
        }
        if reference {
            syntax.push(field("Deal", "buyer", "@typeql:User:objects"));
        }
        save(&engine, "z", syntax, true)?;
        engine.saved_names_finish()?;
        engine.validate_declarations()?;
        let ids = engine.with(|| {
            let h = published("User", false)?;
            let k = published("User", true)?;
            Ok::<_, crate::CoreError>((h.cell, k.cell, k.fields["latest"]))
        })?;
        engine.command(Transaction::Commit)?;
        Ok(ids)
    };
    let baseline = build(false, false)?;
    let changed = build(true, false)?;
    assert_eq!(baseline.0, changed.0);
    assert_ne!(baseline.1, changed.1);
    assert_ne!(baseline.2, changed.2);
    assert_eq!(changed, build(true, true)?);
    assert_eq!(baseline, build(false, true)?);
    Ok(())
}

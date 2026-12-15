use super::*;

fn at(source: &str, needle: &str, inside: usize) -> Position {
    let offset = source.find(needle).unwrap() + inside;
    utf16_position(source, offset)
}

#[test]
fn saved_namespace_view_uses_the_same_literal_address() {
    let source = "\nlocal ns=tq.namespace('demo')\nlocal x=ns.amount:abs()\n";
    let syntax = hover(source, at(source, "abs", 1)).unwrap().unwrap();
    assert_eq!(syntax.role, HoverRole::Method);
    assert_eq!(syntax.receiver.as_deref(), Some("ns.amount"));
    assert!(matches!(
        saved_namespace_reference(source, source.find("abs").unwrap(), "ns.amount"),
        Some(Reference::Namespace { namespace: Namespace::Global(namespace), object: Some(name) })
            if namespace == "demo" && name == "amount"
    ));
    let removed_alias = source.replace("tq.namespace(", "tq.ns(");
    assert!(saved_namespace_reference(&removed_alias, removed_alias.len(), "ns.amount").is_none());
    let source = "\nlocal ns=tq.namespace('demo'):only{'amount'}\nlocal x=ns.amount\n";
    assert!(saved_namespace_reference(source, source.len(), "ns.amount").is_none());
}

#[test]
fn incomplete_access_preserves_each_view_and_its_order() {
    let source = r#"local a = tq.namespace("a")
local fields = a:only{"buyer", "price"}:hide{"price"}:rename{buyer="customer"}
local deal = tq.namespace("shop").Deal
local x = deal:with_namespace(fields).customer:with_namespace(tq.file_namespace():prefix("a_"):suffix("_b"))."#;
    let completion = completion(source, utf16_position(source, source.len()))
        .unwrap()
        .unwrap();
    let reference =
        saved_namespace_reference(source, completion.receiver_end, &completion.receiver);
    let Some(Reference::Qualified {
        receiver,
        qualification,
    }) = reference
    else {
        panic!("missing completion receiver")
    };
    assert!(matches!(qualification.namespace, Namespace::File(None)));
    assert_eq!(qualification.views.len(), 2);
    assert_eq!(qualification.views[0].prefix, "a_");
    assert_eq!(qualification.views[1].suffix, "_b");
    let Reference::Member { receiver, name } = *receiver else {
        panic!("missing intermediate member")
    };
    assert_eq!(name, "customer");
    let Reference::Qualified { qualification, .. } = *receiver else {
        panic!("missing intermediate qualification")
    };
    assert!(matches!(qualification.namespace, Namespace::Global(ns) if ns == "a"));
    assert_eq!(qualification.views.len(), 3);
    assert_eq!(
        qualification.views[0].only,
        Some(["buyer".into(), "price".into()].into())
    );
    assert!(qualification.views[1].hide.contains("price"));
    assert_eq!(qualification.views[2].rename["buyer"], "customer");
}

#[test]
fn namespace_recovery_rejects_dynamic_views_and_use_returns_the_original_namespace() {
    let source = "local a=tq.namespace('a')\nlocal v=a:only{'buyer'}\nlocal ns=tq.use(v)\n";
    let read = |expression| saved_namespace_reference(source, source.len(), expression);
    assert!(matches!(read("ns.Deal"),
        Some(Reference::Namespace { namespace: Namespace::Global(ns), object: Some(name) })
            if ns == "a" && name == "Deal"));
    for expr in [
        "v.Deal",
        "ns.Deal:with_namespace(a:only{dynamic})",
        "ns.Deal:with_namespace(a:rename{[dynamic]='alias'})",
        "ns.Deal:with_namespace(a:rename{buyer='end'})",
        "ns.Deal:with_namespace(a:prefix('!'))",
        "ns.Deal:with_namespace(a:suffix(f()))",
    ] {
        assert!(read(expr).is_none(), "{expr}");
    }
}

#[test]
fn access_offsets_follow_stable_local_aliases_only() {
    let source = r#"local first = (deal.buyer.email)
local alias = first
local third = alias
local second = deal.buyer.email
local result = third
deal.buyer.email = second
local first, old = deal.buyer.id, first
local original = old
local late = deal.buyer.price
late = other
return late"#;
    let access = |needle, inside| {
        let syntax = hover(source, at(source, needle, inside)).unwrap().unwrap();
        access_offset(source, &syntax)
    };
    let mut fields = source.match_indices("email").map(|(offset, _)| offset);
    let first = Some(fields.next().unwrap());
    let second = Some(fields.next().unwrap());
    assert_eq!(access("email", 1), first);
    assert_eq!(access("first =", 1), first);
    assert_eq!(access("alias =", 1), first);
    assert_eq!(access("third\n", 1), first);
    assert_eq!(access("second =", 2), second);
    assert_eq!(access("email = second", "email = ".len()), second);
    assert_eq!(access("email =", 1), None);
    assert_eq!(access("old\n", 1), first);
    assert_eq!(access("return late", 8), None);
}

#[test]
fn assignment_and_alias_slots_follow_names_and_values_without_extras() {
    let source = r#"local n = tq.namespace("shop")
local x <const>, --[[ name ]] y, z = n.A, --[[ value ]] n.B, n.C
local copy = z
local z, z = n.D, n.E
local last = z
"#;
    for (needle, offset, target) in [
        ("x <", 0, "A"),
        ("y, z", 0, "B"),
        ("z = n.A", 0, "C"),
        ("copy = z", 7, "C"),
        ("z, z =", 0, "D"),
        ("z, z =", 3, "E"),
        ("last = z", 7, "E"),
    ] {
        let syntax = hover(source, at(source, needle, offset)).unwrap().unwrap();
        assert_eq!(
            access_offset(source, &syntax),
            source.find(&format!("n.{target}")).map(|at| at + 2),
            "{needle}"
        );
    }
    for (alias, target) in [("copy", "C"), ("last", "E")] {
        assert!(
            matches!(saved_namespace_reference(source, source.len(), alias),
            Some(Reference::Namespace { object: Some(name), .. }) if name == target)
        );
    }
}

#[test]
fn unresolved_local_slots_shadow_outer_aliases_on_declaration_and_use() {
    for declaration in ["local z", "local _, z = pair()", "local z, z = pair()"] {
        let source = format!("local n=tq.namespace('shop')\nlocal z=n.A\n{declaration}\nreturn z");
        let slot = source.rfind(declaration).unwrap() + declaration.rfind('z').unwrap();
        for offset in [slot, source.len() - 1] {
            let syntax = hover(&source, utf16_position(&source, offset))
                .unwrap()
                .unwrap();
            assert_eq!(access_offset(&source, &syntax), None, "{source}");
            assert_eq!(local_definition(&source, &syntax), None, "{source}");
            if offset == slot {
                assert!(syntax.assigned_local);
                assert!(syntax.expression.is_none());
            }
        }
        assert!(
            saved_namespace_reference(&source, source.len(), "z").is_none(),
            "{source}"
        );
        let incomplete = format!("{source}.");
        let query = completion(&incomplete, utf16_position(&incomplete, incomplete.len()))
            .unwrap()
            .unwrap();
        assert!(
            saved_namespace_reference(&incomplete, query.receiver_end, &query.receiver).is_none()
        );
    }
}

#[test]
fn local_definition_never_falls_through_to_an_outer_alias() {
    let source = r#"local x = n.A
local function f(x) return x end
for x = 1, 2 do x:method() end
for _, x in pairs(t) do x:method() end
return x"#;
    for (offset, _) in source.match_indices('x') {
        let syntax = hover(source, utf16_position(source, offset))
            .unwrap()
            .unwrap();
        if offset == source.len() - 1 {
            assert_eq!(
                local_definition(source, &syntax),
                Some(Position {
                    line: 0,
                    character: 1
                })
            );
            assert_eq!(access_offset(source, &syntax), source.find('A'));
        } else {
            assert_eq!(local_definition(source, &syntax), None, "offset {offset}");
            if offset != source.find('x').unwrap() {
                assert_eq!(access_offset(source, &syntax), None, "offset {offset}");
            }
        }
    }
}

#[test]
fn local_functions_and_implicit_method_receivers_shadow_only_visible_aliases() {
    let source = r#"local n = tq.namespace("shop")
local x, self = n.A, n.B
do
  local function x() return x end
  local after = x
end
local t = {}
function t:f() return self end
function t.g() return self end
return x"#;
    for (needle, name, field) in [
        ("function x", "x", None),
        ("x() return x", "x", None),
        ("after = x", "x", None),
        ("t:f() return self", "self", None),
        ("t.g() return self", "self", Some('B')),
        ("end\nreturn x", "x", Some('A')),
    ] {
        let offset = source.find(needle).unwrap() + needle.rfind(name).unwrap();
        let syntax = hover(source, utf16_position(source, offset))
            .unwrap()
            .unwrap();
        assert_eq!(
            access_offset(source, &syntax),
            field.and_then(|key| source.find(key)),
            "{needle}"
        );
        assert_eq!(
            local_definition(source, &syntax).is_some(),
            field.is_some(),
            "{needle}"
        );
        assert_eq!(
            saved_namespace_reference(source, offset, name).is_some(),
            field.is_some(),
            "{needle}"
        );
    }
}

#[test]
fn parameter_and_loop_shadows_apply_only_in_their_bodies() {
    let source = r#"local a = tq.namespace(--[[ name ]] "a")
local deal = tq.namespace("shop").Deal
local function f(a) local inside = deal:with_namespace(a).one end
for a = 1, 2 do local num = deal:with_namespace(a).two end
for _, a in pairs(values) do local gen = deal:with_namespace(a).three end
local out = deal:with_namespace(--[[ view ]] (--[[ alias ]] a)).four
"#;
    for (needle, available) in [
        (".one", false),
        (".two", false),
        (".three", false),
        (".four", true),
    ] {
        let query = completion(source, at(source, needle, 1)).unwrap().unwrap();
        let reference = saved_namespace_reference(source, query.receiver_end, &query.receiver);
        assert_eq!(
            matches!(reference, Some(Reference::Qualified { .. })),
            available,
            "{needle}"
        );
    }
}

#[test]
fn rejects_strings_and_resolves_member_calls() {
    let source = r#"local model = rows:filter(rows.ok)
local value = model.seller
model:named("DealAttempt", "doc")
"#;
    assert!(hover(source, at(source, "DealAttempt", 3))
        .unwrap()
        .is_none());
    let seller = hover(source, at(source, "seller", 3)).unwrap().unwrap();
    assert_eq!(seller.role, HoverRole::Member);
    assert_eq!(seller.receiver.as_deref(), Some("model"));
    assert_eq!(seller.expression.as_deref(), Some("model.seller"));
    let filter = hover(source, at(source, "filter", 3)).unwrap().unwrap();
    assert_eq!(filter.role, HoverRole::Method);
    assert_eq!(filter.receiver.as_deref(), Some("rows"));
}

#[test]
fn resolves_local_bindings_and_ignores_bare_keys_and_strings() {
    let source = r#"local rows = source.rows
local filtered = rows:filter(rows.active)
local selected = filtered.price
local options = { label = "Description" }
"#;
    let declared = hover(source, at(source, "filtered =", 2)).unwrap().unwrap();
    assert_eq!(
        declared.expression.as_deref(),
        Some("rows:filter(rows.active)")
    );
    assert_eq!(declared.assigned_target.as_deref(), Some("filtered"));
    let field = hover(source, at(source, "filtered.price", 10))
        .unwrap()
        .unwrap();
    assert_eq!(field.role, HoverRole::Member);
    assert_eq!(field.bindings.len(), 2);
    assert_eq!(field.bindings[1].name, "filtered");

    for token in ["label", "Description"] {
        assert!(hover(source, at(source, token, 2)).unwrap().is_none());
    }
}

#[test]
fn keeps_bindings_inside_their_lexical_scope() {
    let source = r#"local value = source.outer
do
  local value = source.inner
  local inside = value.metric
end
local outside = value.metric
"#;
    let inside = hover(source, at(source, "value.metric", 2))
        .unwrap()
        .unwrap();
    let inside_values: Vec<_> = inside
        .bindings
        .iter()
        .filter(|binding| binding.name == "value")
        .collect();
    assert_eq!(inside_values.len(), 2);
    assert_eq!(inside_values[1].expression, "source.inner");

    let outside_source = &source[source.find("local outside").unwrap()..];
    let outside_position = at(outside_source, "value.metric", 2);
    let outside_offset = source.find("local outside").unwrap();
    let outside = hover(
        source,
        utf16_position(
            source,
            outside_offset + byte_offset(outside_source, outside_position).unwrap(),
        ),
    )
    .unwrap()
    .unwrap();
    let outside_values: Vec<_> = outside
        .bindings
        .iter()
        .filter(|binding| binding.name == "value")
        .collect();
    assert_eq!(outside_values.len(), 1);
    assert_eq!(outside_values[0].expression, "source.outer");
}

#[test]
fn ordinary_record_keys_do_not_resolve_as_lua_variables() {
    let source = "local project=source.rows\nreturn {project=project,[project]=project}\n";
    let key = source.find("{project").unwrap() + 1;
    assert!(hover(source, utf16_position(source, key))
        .unwrap()
        .is_none());
    for offset in [
        source.find("=project,").unwrap() + 1,
        source.find("[project]").unwrap() + 1,
    ] {
        let syntax = hover(source, utf16_position(source, offset))
            .unwrap()
            .unwrap();
        assert_eq!(syntax.expression.as_deref(), Some("project"));
    }
}

#[test]
fn completion_does_not_treat_concatenation_or_varargs_as_member_access() {
    let source = "if false then print('-- ' .. name .. '\\n') end\nreturn ...\n";
    for offset in 0..=source.len() {
        assert!(
            completion(source, utf16_position(source, offset))
                .unwrap()
                .is_none(),
            "offset {offset}"
        );
    }
}

#[test]
fn completion_keeps_valid_receivers_and_source_intact() {
    for (source, offset) in [("row.", 4), ("row.field = 1", 4), ("row:method()", 4)] {
        let query = completion(source, utf16_position(source, offset))
            .unwrap()
            .unwrap();
        assert_eq!(query.read_offset, None, "{source}");
    }
    let source = "local result = tq.project()\nlocal value = row.amount\nrow:round(2)\n";
    for offset in [0, 1, 2] {
        assert!(completion(source, at(source, "tq.project", offset))
            .unwrap()
            .is_none());
    }
    // Completion filters by text before the caret, including when an
    // existing identifier continues to its right. The full saved member
    // and its range must still be available to hover/source navigation.
    for (needle, offset, prefix, method) in [
        ("row.amount", 4, "", false),
        ("row.amount", 5, "a", false),
        ("row.amount", 7, "amo", false),
        ("row.amount", 10, "amount", false),
        ("row:round", 4, "", true),
        ("row:round", 6, "ro", true),
        ("row:round", 9, "round", true),
    ] {
        let syntax = completion(source, at(source, needle, offset))
            .unwrap()
            .unwrap();
        assert_eq!(syntax.receiver, "row");
        assert_eq!(syntax.prefix, prefix);
        assert_eq!(syntax.method_access, method);
        assert_eq!(
            syntax.read_offset,
            (!method).then(|| source.find("amount").unwrap())
        );

        let member = hover(source, at(source, needle, 4)).unwrap().unwrap();
        assert_eq!(
            member.identifier.name,
            if method { "round" } else { "amount" }
        );
        assert_eq!(member.identifier.range.start, at(source, needle, 4));
        assert_eq!(
            member.identifier.range.end,
            at(source, needle, needle.len())
        );
    }
}
#[test]
fn completes_empty_and_partial_fields_from_the_ast() {
    let empty = "local rows = source.rows\nrows.\n";
    let syntax = completion(empty, at(empty, "rows.", 5)).unwrap().unwrap();
    assert_eq!(syntax.receiver, "rows");
    assert_eq!(syntax.prefix, "");

    let partial = "local rows = source.rows\nrows.sel\n";
    let syntax = completion(partial, at(partial, "rows.sel", 8))
        .unwrap()
        .unwrap();
    assert_eq!(syntax.receiver, "rows");
    assert_eq!(syntax.prefix, "sel");
}

#[test]
fn rejects_comments_and_all_lua_string_forms() {
    let source = r#"-- model.seller must stay plain text
local quoted = "model.seller"
local long = [[model.seller]]
local model = source.rows
"#;
    assert!(hover(source, at(source, "model.seller", 8))
        .unwrap()
        .is_none());

    let quoted = &source[source.find('\n').unwrap() + 1..];
    assert!(hover(quoted, at(quoted, "model.seller", 8))
        .unwrap()
        .is_none());

    let long = &quoted[quoted.find('\n').unwrap() + 1..];
    assert!(hover(long, at(long, "model.seller", 8)).unwrap().is_none());

    assert!(completion(
        "local text = [[model.]]",
        Position {
            line: 0,
            character: 21
        }
    )
    .unwrap()
    .is_none());
}

#[test]
fn converts_lsp_utf16_positions_without_losing_the_identifier_range() {
    let source = "local emoji = '😀'\nlocal model = source.rows\nmodel.seller\n";
    let syntax = hover(source, at(source, "seller", 3)).unwrap().unwrap();
    assert_eq!(syntax.identifier.name, "seller");
    assert_eq!(
        syntax.identifier.range.start,
        Position {
            line: 2,
            character: 6
        }
    );
    assert_eq!(
        syntax.identifier.range.end,
        Position {
            line: 2,
            character: 12
        }
    );
    assert_eq!(
        byte_offset(
            source,
            Position {
                line: 0,
                character: 17
            }
        )
        .unwrap(),
        19
    );
    assert!(byte_offset(
        source,
        Position {
            line: 0,
            character: 16
        }
    )
    .is_err());
}

pub(crate) fn function_starts_on_line(source: &str, line: usize) -> Result<bool, String> {
    fn visit(node: Node<'_>, line: usize) -> bool {
        if line < node.start_position().row + 1 || line > node.end_position().row + 1 {
            return false;
        }
        (matches!(node.kind(), "function_definition" | "function_declaration")
            && node.start_position().row + 1 == line)
            || named_children(node)
                .into_iter()
                .any(|child| visit(child, line))
    }
    Ok(visit(parse(source)?.root_node(), line))
}

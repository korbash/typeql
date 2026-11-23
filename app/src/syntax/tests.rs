use super::*;

fn at(source: &str, needle: &str, inside: usize) -> Position {
    let offset = source.find(needle).unwrap() + inside;
    utf16_position(source, offset)
}

#[test]
fn saved_namespace_view_uses_the_same_literal_address() {
    let source =
        "local tq=require('typeql')\nlocal ns=tq.namespace('demo')\nlocal x=ns.amount:abs()\n";
    let syntax = hover(source, at(source, "abs", 1)).unwrap().unwrap();
    assert_eq!(syntax.role, HoverRole::Method);
    assert_eq!(syntax.receiver.as_deref(), Some("ns.amount"));
    assert!(matches!(
        saved_namespace_reference(source, source.find("abs").unwrap(), "ns.amount"),
        Some(Reference::Namespace { namespace: Namespace::Global(namespace), members, qualification: None })
            if namespace == "demo" && members == ["amount"]
    ));
    let removed_alias = source.replace("tq.namespace(", "tq.ns(");
    assert!(saved_namespace_reference(&removed_alias, removed_alias.len(), "ns.amount").is_none());
    let source="local tq=require('typeql')\nlocal ns=tq.namespace('demo'):only{'amount'}\nlocal x=ns.amount\n";
    assert!(saved_namespace_reference(source, source.len(), "ns.amount").is_none());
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

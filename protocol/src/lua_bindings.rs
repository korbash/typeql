//! Lexical bindings used by module and constructor effect analysis.
use tree_sitter::Node;

// Adding a function to a fresh lexical export table does not mutate globals or
// an imported module. Find the closest preceding local binding, respecting
// block shadowing. Other assignments remain conservative in module_policy.
pub(super) fn fresh_export_table(mut node: Node<'_>, name: Node<'_>, source: &str) -> bool {
    let Some(table) = name.child_by_field_name("table") else {
        return false;
    };
    if table.kind() != "identifier" {
        return false;
    }
    let wanted = &source[table.byte_range()];
    while let Some(parent) = node.parent() {
        if parent.kind() == "for_statement" {
            if let Some(clause) = parent.child_by_field_name("clause") {
                let mut cursor = clause.walk();
                if clause
                    .child_by_field_name("name")
                    .is_some_and(|name| &source[name.byte_range()] == wanted)
                    || clause
                        .named_children(&mut cursor)
                        .filter(|child| child.kind() == "variable_list")
                        .any(|variables| {
                            let mut cursor = variables.walk();
                            let shadows = variables
                                .children_by_field_name("name", &mut cursor)
                                .any(|name| &source[name.byte_range()] == wanted);
                            shadows
                        })
                {
                    return false;
                }
            }
        }
        if matches!(parent.kind(), "chunk" | "block") {
            let mut cursor = parent.walk();
            let preceding = parent
                .named_children(&mut cursor)
                .take_while(|child| child.end_byte() <= node.start_byte())
                .filter(|child| {
                    child.kind() == "variable_declaration"
                        || child.kind() == "function_declaration"
                            && source[child.byte_range()]
                                .trim_start()
                                .starts_with("local ")
                })
                .collect::<Vec<_>>();
            for local in preceding.into_iter().rev() {
                if local.kind() == "function_declaration" {
                    if local
                        .child_by_field_name("name")
                        .is_some_and(|name| &source[name.byte_range()] == wanted)
                    {
                        return false;
                    }
                    continue;
                }
                let mut cursor = local.walk();
                let declaration = local
                    .named_children(&mut cursor)
                    .find(|child| matches!(child.kind(), "assignment_statement" | "variable_list"));
                let Some(declaration) = declaration else {
                    continue;
                };
                let mut cursor = declaration.walk();
                let children = declaration.named_children(&mut cursor).collect::<Vec<_>>();
                let variables = if declaration.kind() == "variable_list" {
                    Some(declaration)
                } else {
                    children
                        .iter()
                        .copied()
                        .find(|child| child.kind() == "variable_list")
                };
                let Some(variables) = variables else { continue };
                let mut cursor = variables.walk();
                let position = variables
                    .children_by_field_name("name", &mut cursor)
                    .position(|name| &source[name.byte_range()] == wanted);
                if let Some(position) = position {
                    let Some(values) = children
                        .iter()
                        .find(|child| child.kind() == "expression_list")
                    else {
                        return false;
                    };
                    let mut cursor = values.walk();
                    return values
                        .named_children(&mut cursor)
                        .filter(|child| child.kind() != "comment")
                        .nth(position)
                        .is_some_and(|value| value.kind() == "table_constructor");
                }
            }
        }
        node = parent;
    }
    false
}

pub(super) fn lexical_identifier(mut node: Node<'_>, wanted: &str, source: &str) -> bool {
    while let Some(parent) = node.parent() {
        if matches!(
            parent.kind(),
            "function_declaration" | "function_definition"
        ) {
            if let Some(parameters) = parent.child_by_field_name("parameters") {
                let mut cursor = parameters.walk();
                if parameters
                    .named_children(&mut cursor)
                    .any(|name| name.kind() == "identifier" && &source[name.byte_range()] == wanted)
                {
                    return true;
                }
            }
            if source[parent.byte_range()]
                .trim_start()
                .starts_with("local function ")
                && parent
                    .child_by_field_name("name")
                    .is_some_and(|name| &source[name.byte_range()] == wanted)
            {
                return true;
            }
        }
        if parent.kind() == "for_statement"
            && parent
                .child_by_field_name("body")
                .is_some_and(|body| body.start_byte() <= node.start_byte())
        {
            if let Some(clause) = parent.child_by_field_name("clause") {
                if clause
                    .child_by_field_name("name")
                    .is_some_and(|name| &source[name.byte_range()] == wanted)
                {
                    return true;
                }
                let mut cursor = clause.walk();
                for variables in clause
                    .named_children(&mut cursor)
                    .filter(|child| child.kind() == "variable_list")
                {
                    let mut cursor = variables.walk();
                    if variables
                        .children_by_field_name("name", &mut cursor)
                        .any(|name| &source[name.byte_range()] == wanted)
                    {
                        return true;
                    }
                }
            }
        }
        if matches!(parent.kind(), "chunk" | "block") {
            let mut cursor = parent.walk();
            for local in parent
                .named_children(&mut cursor)
                .take_while(|child| child.end_byte() <= node.start_byte())
            {
                if local.kind() == "function_declaration"
                    && source[local.byte_range()]
                        .trim_start()
                        .starts_with("local ")
                    && local
                        .child_by_field_name("name")
                        .is_some_and(|name| &source[name.byte_range()] == wanted)
                {
                    return true;
                }
                if local.kind() != "variable_declaration" {
                    continue;
                }
                let mut cursor = local.walk();
                let declaration = local
                    .named_children(&mut cursor)
                    .find(|child| matches!(child.kind(), "assignment_statement" | "variable_list"));
                if let Some(declaration) = declaration {
                    let mut cursor = declaration.walk();
                    let variables = if declaration.kind() == "variable_list" {
                        Some(declaration)
                    } else {
                        declaration
                            .named_children(&mut cursor)
                            .find(|child| child.kind() == "variable_list")
                    };
                    if let Some(variables) = variables {
                        let mut cursor = variables.walk();
                        if variables
                            .children_by_field_name("name", &mut cursor)
                            .any(|name| &source[name.byte_range()] == wanted)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        node = parent;
    }
    false
}

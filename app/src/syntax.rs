use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser, Tree};
use typeql_core::{
    datum::Datum,
    read_model::{BinaryOperator, Namespace, Qualification, Reference, SdkCallable},
    Operator,
};

const COMPLETION_SENTINEL: &str = "__TYPEQL_COMPLETION_CURSOR__";
pub(crate) mod namespace;
mod sdk;
pub(crate) use sdk::{saved_callable, SdkIndex};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Identifier {
    pub name: String,
    pub range: Range,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Binding {
    pub name: String,
    pub expression: String,
    pub declaration_start_offset: usize,
    #[serde(skip)]
    /// None for a shadowing name without its own explicit initializer.
    expression_start: Option<usize>,
    #[serde(skip)]
    local_dimension: Option<(u64, u64)>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HoverRole {
    Identifier,
    Member,
    Method,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct HoverSyntax {
    pub identifier: Identifier,
    pub role: HoverRole,
    pub expression: Option<String>,
    pub receiver: Option<String>,
    pub assigned_target: Option<String>,
    pub bindings: Vec<Binding>,
    pub identifier_offset: usize,
    pub assigned_local: bool,
    pub local_dimension: Option<u64>,
    /// Full invocation when the selected member may return a namespace.
    #[serde(skip)]
    pub namespace_call: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CompletionSyntax {
    pub method_access: bool,
    pub receiver: String,
    pub prefix: String,
    pub receiver_end: usize,
    pub read_offset: Option<usize>,
}

fn parser() -> Result<Parser, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_lua::LANGUAGE.into())
        .map_err(|failure| failure.to_string())?;
    Ok(parser)
}

fn parse(source: &str) -> Result<Tree, String> {
    thread_local! {
        static TREES:std::cell::RefCell<std::collections::VecDeque<(String,Tree)>>=const {std::cell::RefCell::new(std::collections::VecDeque::new())};
    }
    if let Some(tree) = TREES.with(|trees| {
        trees
            .borrow()
            .iter()
            .find(|(text, _)| text == source)
            .map(|(_, tree)| tree.clone())
    }) {
        return Ok(tree);
    }
    let tree = parser()?
        .parse(source, None)
        .ok_or_else(|| "Tree-sitter did not return a Lua syntax tree".to_string())?;
    if source.len() <= 1024 * 1024 {
        TREES.with(|trees| {
            let mut trees = trees.borrow_mut();
            while trees.len() >= 8
                || trees.iter().map(|(text, _)| text.len()).sum::<usize>() + source.len()
                    > 2 * 1024 * 1024
            {
                trees.pop_front();
            }
            trees.push_back((source.into(), tree.clone()));
        });
    }
    Ok(tree)
}

fn text(source: &str, node: Node<'_>) -> String {
    source[node.byte_range()].to_string()
}

fn utf16_position(source: &str, byte_offset: usize) -> Position {
    let prefix = &source[..source.floor_char_boundary(byte_offset)];
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    Position {
        line: prefix.bytes().filter(|byte| *byte == b'\n').count(),
        character: prefix[line_start..].encode_utf16().count(),
    }
}

fn range(source: &str, node: Node<'_>) -> Range {
    Range {
        start: utf16_position(source, node.start_byte()),
        end: utf16_position(source, node.end_byte()),
    }
}

pub fn byte_offset(
    source: &str,
    position: Position,
) -> Result<usize, crate::saved::RequestFailure> {
    let mut line_start = 0;
    for _ in 0..position.line {
        let relative = source[line_start..].find('\n').ok_or_else(|| {
            crate::saved::RequestFailure::invalid("position line is outside the document")
        })?;
        line_start += relative + 1;
    }
    let line_end = source[line_start..]
        .find('\n')
        .map_or(source.len(), |relative| line_start + relative);
    let line = &source[line_start..line_end];
    let mut utf16_units = 0;
    for (relative, character) in line.char_indices() {
        if utf16_units == position.character {
            return Ok(line_start + relative);
        }
        utf16_units += character.len_utf16();
        if utf16_units > position.character {
            return Err(crate::saved::RequestFailure::invalid(
                "position splits a UTF-16 surrogate pair",
            ));
        }
    }
    if utf16_units == position.character {
        Ok(line_end)
    } else {
        Err(crate::saved::RequestFailure::invalid(
            "position character is outside the line",
        ))
    }
}

fn ancestor_of_kind<'tree>(mut node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    loop {
        if node.kind() == kind {
            return Some(node);
        }
        node = node.parent()?;
    }
}

fn inside_literal_or_comment(mut node: Node<'_>) -> bool {
    loop {
        if matches!(node.kind(), "string" | "comment") {
            return true;
        }
        let Some(parent) = node.parent() else {
            return false;
        };
        node = parent;
    }
}

fn identifier_at<'tree>(root: Node<'tree>, source: &str, offset: usize) -> Option<Node<'tree>> {
    let source_len = source.len();
    let candidates = [offset.min(source_len), offset.saturating_sub(1)];
    for candidate in candidates {
        let end = (candidate + 1).min(source_len);
        let Some(node) = root.descendant_for_byte_range(candidate, end) else {
            continue;
        };
        if inside_literal_or_comment(node) {
            continue;
        }
        if let Some(identifier) = ancestor_of_kind(node, "identifier") {
            return Some(identifier);
        }
        if let Some(parent) = node
            .parent()
            .filter(|parent| parent.kind() == "bracket_index_expression")
        {
            if let Some(field) = parent.child_by_field_name("field").filter(|field| {
                field.kind() == "number"
                    && crate::lua_worker::integer_token(&source[field.byte_range()])
                        .is_some_and(|index| index > 0)
                    && (field.id() == node.id() || matches!(node.kind(), "[" | "]"))
            }) {
                return Some(field);
            }
        }
    }
    None
}

fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn expression_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| !child.is_extra())
        .collect()
}

fn single_expression(node: Node<'_>) -> Option<Node<'_>> {
    match expression_children(node).as_slice() {
        [expr] => Some(*expr),
        _ => None,
    }
}

fn assignment_parts(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let assignment = if node.kind() == "assignment_statement" {
        node
    } else {
        node.parent()
            .filter(|parent| parent.kind() == "assignment_statement")?
    };
    let children = named_children(assignment);
    let variables = children
        .iter()
        .copied()
        .find(|child| child.kind() == "variable_list")?;
    let expressions = children
        .iter()
        .copied()
        .find(|child| child.kind() == "expression_list")?;
    Some((variables, expressions))
}

/// A comment or an attribute never takes a Lua slot. A name without its
/// own RHS still shadows earlier locals, even for multiple return values.
fn assignment_slots(variables: Node<'_>) -> Vec<(Node<'_>, Option<Node<'_>>)> {
    let mut cursor = variables.walk();
    let names = variables
        .children_by_field_name("name", &mut cursor)
        .filter(|child| !child.is_extra());
    let Some((_, expressions)) = assignment_parts(variables) else {
        return names.map(|name| (name, None)).collect();
    };
    let mut values_cursor = expressions.walk();
    let mut values = expressions
        .children_by_field_name("value", &mut values_cursor)
        .filter(|child| !child.is_extra());
    names.map(|name| (name, values.next())).collect()
}

fn assignment_target<'tree>(
    identifier: Node<'tree>,
) -> Option<(Node<'tree>, Option<Node<'tree>>, bool)> {
    let parent = identifier.parent()?;
    if parent.kind() == "parameters"
        || (parent.kind() == "for_numeric_clause"
            && parent.child_by_field_name("name") == Some(identifier))
        || (parent.kind() == "variable_list"
            && parent
                .parent()
                .is_some_and(|node| node.kind() == "for_generic_clause"))
    {
        return Some((identifier, None, true));
    }
    let variable = identifier
        .parent()
        .filter(|parent| {
            parent.kind() == "dot_index_expression"
                && parent.child_by_field_name("field") == Some(identifier)
        })
        .unwrap_or(identifier);
    let variables = variable
        .parent()
        .filter(|parent| parent.kind() == "variable_list")?;
    let assignment = variables.parent()?;
    let local = match assignment.kind() {
        "variable_declaration" => true,
        "assignment_statement" => assignment
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration"),
        _ => return None,
    };
    let (_, expression) = assignment_slots(variables)
        .into_iter()
        .find(|(name, _)| name.id() == variable.id())?;
    Some((variable, expression, local))
}

fn scope_ids(mut node: Node<'_>) -> Vec<usize> {
    let mut result = Vec::new();
    loop {
        if matches!(node.kind(), "block" | "chunk") {
            result.push(node.id());
        }
        let Some(parent) = node.parent() else {
            return result;
        };
        node = parent;
    }
}

fn containing_scope(mut node: Node<'_>) -> Option<Node<'_>> {
    loop {
        if matches!(node.kind(), "block" | "chunk") {
            return Some(node);
        }
        node = node.parent()?;
    }
}

fn local_dimension(source: &str, mut expression: Node<'_>) -> Option<u64> {
    while expression.kind() == "parenthesized_expression" {
        expression = single_expression(expression)?;
    }
    if expression.kind() != "function_call" {
        return None;
    }
    let callee = expression.child_by_field_name("name")?;
    let (name, constructor) = match callee.kind() {
        "method_index_expression" => (callee.child_by_field_name("method")?, "image"),
        "dot_index_expression" => (callee.child_by_field_name("field")?, "product"),
        _ => return None,
    };
    if text(source, name) != constructor {
        return None;
    }
    Some((name.start_position().row as u64) + 1)
}

fn is_local_function(node: Node<'_>) -> bool {
    node.kind() == "function_declaration"
        && node.child(0).is_some_and(|token| token.kind() == "local")
}

fn collect_bindings(
    source: &str,
    node: Node<'_>,
    before_offset: usize,
    visible_scopes: &[usize],
    output: &mut Vec<Binding>,
) {
    if node.start_byte() > before_offset {
        return;
    }
    let mut bind = |name: String, declaration_start_offset: usize, expression: Option<Node<'_>>| {
        output.push(Binding {
            name,
            expression: expression
                .map(|expr| text(source, expr))
                .unwrap_or_default(),
            declaration_start_offset,
            expression_start: expression.map(|expr| expr.start_byte()),
            local_dimension: expression
                .and_then(|expr| local_dimension(source, expr))
                .map(|line| {
                    (
                        line,
                        (utf16_position(source, before_offset).line as u64) + 1,
                    )
                }),
        });
    };
    if node.kind() == "variable_declaration"
        && node.end_byte() <= before_offset
        && containing_scope(node).is_some_and(|scope| visible_scopes.contains(&scope.id()))
    {
        let variables = named_children(node)
            .into_iter()
            .find_map(|child| match child.kind() {
                "variable_list" => Some(child),
                "assignment_statement" => assignment_parts(child).map(|(variables, _)| variables),
                _ => None,
            });
        if let Some(variables) = variables {
            for (variable, expression) in assignment_slots(variables) {
                if variable.kind() == "identifier" {
                    bind(text(source, variable), node.start_byte() + 1, expression);
                }
            }
        }
    } else if is_local_function(node)
        && containing_scope(node).is_some_and(|scope| visible_scopes.contains(&scope.id()))
    {
        // A local function can already refer to itself in its own body.
        if let Some(name) = node.child_by_field_name("name") {
            bind(text(source, name), name.start_byte(), None);
        }
    } else if node.kind() == "block" && visible_scopes.contains(&node.id()) {
        // Parameters and loop variables shadow only inside their own body.
        let names = node.parent().and_then(|owner| {
            if let Some(method) = owner
                .child_by_field_name("name")
                .filter(|name| name.kind() == "method_index_expression")
            {
                bind("self".into(), method.start_byte(), None);
            }
            owner.child_by_field_name("parameters").or_else(|| {
                let clause = owner.child_by_field_name("clause")?;
                match clause.kind() {
                    "for_numeric_clause" => Some(clause),
                    "for_generic_clause" => named_children(clause)
                        .into_iter()
                        .find(|child| child.kind() == "variable_list"),
                    _ => None,
                }
            })
        });
        if let Some(names) = names {
            for name in names.children_by_field_name("name", &mut names.walk()) {
                bind(text(source, name), name.start_byte(), None);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_bindings(source, child, before_offset, visible_scopes, output);
    }
}

fn bindings(
    source: &str,
    tree: &Tree,
    cursor_node: Node<'_>,
    before_offset: usize,
) -> Vec<Binding> {
    let scopes = scope_ids(cursor_node);
    let mut result = Vec::new();
    collect_bindings(
        source,
        tree.root_node(),
        before_offset,
        &scopes,
        &mut result,
    );
    result.sort_by_key(|binding| binding.declaration_start_offset);
    result
}

fn unsafe_name(source: &str, node: Node<'_>, name: &str) -> bool {
    if node.kind() == "function_declaration"
        && !is_local_function(node)
        && node
            .child_by_field_name("name")
            .is_some_and(|n| text(source, n) == name)
    {
        return true;
    }
    if node.kind() == "assignment_statement"
        && node
            .parent()
            .is_none_or(|p| p.kind() != "variable_declaration")
    {
        if assignment_parts(node).is_some_and(|(vars, _)| {
            named_children(vars)
                .iter()
                .any(|n| text(source, *n) == name)
        }) {
            return true;
        }
    }
    named_children(node)
        .into_iter()
        .any(|child| unsafe_name(source, child, name))
}

fn lexical_alias<'a>(bindings: &'a [Binding], name: &str) -> Option<(&'a Binding, &'a [Binding])> {
    let binding = bindings.iter().rfind(|b| b.name == name)?;
    // In `local a, b = ..., a`, both initializers see the outer `a`.
    let before =
        bindings.partition_point(|b| b.declaration_start_offset < binding.declaration_start_offset);
    Some((binding, &bindings[..before]))
}

/// A failed semantic lookup may navigate to the local initializer only for a
/// read. A declaration cannot use the binding it is about to shadow.
pub(crate) fn local_definition(source: &str, syntax: &HoverSyntax) -> Option<Position> {
    if syntax.role != HoverRole::Identifier || syntax.assigned_target.is_some() {
        return None;
    }
    let (binding, _) = lexical_alias(&syntax.bindings, &syntax.identifier.name)?;
    binding.expression_start?;
    Some(utf16_position(source, binding.declaration_start_offset))
}

/// Only follow a stable lexical alias to its exact initializer. Positions stay
/// in the editor request and are never inputs to semantic evaluation.
fn bound_expression<'tree, 'a>(
    source: &str,
    tree: &'tree Tree,
    bindings: &'a [Binding],
    name: &str,
) -> Option<(Node<'tree>, &'a [Binding])> {
    let (binding, outer) = lexical_alias(bindings, name)?;
    if unsafe_name(source, tree.root_node(), name) {
        return None;
    }
    let start = binding.expression_start?;
    let end = start + binding.expression.len();
    let node = tree
        .root_node()
        .named_descendant_for_byte_range(start, end)?;
    (node.byte_range() == (start..end) && !node.has_error()).then_some((node, outer))
}

/// Byte offset of a terminal read, including the RHS of local aliases.
pub fn access_offset(source: &str, syntax: &HoverSyntax) -> Option<usize> {
    match syntax.role {
        HoverRole::Member => {
            return syntax
                .assigned_target
                .is_none()
                .then_some(syntax.identifier_offset)
        }
        HoverRole::Identifier if syntax.assigned_target.is_none() || syntax.assigned_local => {}
        _ => return None,
    }
    let tree = parse(source).ok()?;
    let mut expr = identifier_at(tree.root_node(), source, syntax.identifier_offset)?;
    if syntax.assigned_local {
        expr = assignment_target(expr)?.1?;
    }
    let mut bindings = syntax.bindings.as_slice();
    for _ in 0..=32 {
        match expr.kind() {
            "parenthesized_expression" => expr = single_expression(expr)?,
            "identifier" => {
                (expr, bindings) = bound_expression(source, &tree, bindings, &text(source, expr))?
            }
            "dot_index_expression" if !expr.has_error() => {
                return Some(expr.child_by_field_name("field")?.start_byte())
            }
            _ => return None,
        }
    }
    None
}

fn clean_string(s: &str) -> Option<String> {
    let s = s.trim();
    let quote = s.chars().next()?;
    if !matches!(quote, '\'' | '"') || !s.ends_with(quote) || s.len() < 2 {
        return None;
    }
    let value = &s[1..s.len() - 1];
    (!value.contains(['\\', '\n', '\r', quote])).then(|| value.to_owned())
}

/// Navigate conservative Lua aliases to saved global Names. Literal SDK calls
/// supply addresses; file_namespace uses the canonical access-file address.
/// Assignments and parameters are deliberately unsupported, rather than guessed.
pub(crate) fn saved_namespace_reference(
    source: &str,
    offset: usize,
    expression: &str,
) -> Option<Reference> {
    fn namespace_reference(namespace: Namespace) -> Reference {
        Reference::Namespace {
            namespace,
            object: None,
        }
    }
    fn view(
        source: &str,
        tree: &Tree,
        input: &str,
        expr: Node<'_>,
        bindings: &[Binding],
        depth: usize,
    ) -> Option<Qualification> {
        if depth > 32 {
            return None;
        }
        match expr.kind() {
            "identifier" => {
                let (value, outer) = bound_expression(source, tree, bindings, &text(input, expr))?;
                view(source, tree, source, value, outer, depth + 1)
            }
            "parenthesized_expression" => view(
                source,
                tree,
                input,
                single_expression(expr)?,
                bindings,
                depth + 1,
            ),
            "function_call" => {
                let call = expr.child_by_field_name("name")?;
                if call.kind() == "method_index_expression" {
                    let receiver = call.child_by_field_name("table")?;
                    let mut view = view(source, tree, input, receiver, bindings, depth + 1)?;
                    let method = text(input, call.child_by_field_name("method")?);
                    let args = expr.child_by_field_name("arguments")?;
                    view.views.push(namespace::options(input, &method, args)?);
                    return Some(view);
                }
                let Reference::Namespace {
                    namespace,
                    object: None,
                } = walk(source, tree, &text(input, expr), bindings, depth + 1)?
                else {
                    return None;
                };
                Some(Qualification {
                    namespace,
                    views: Vec::new(),
                })
            }
            _ => None,
        }
    }
    fn walk(
        source: &str,
        tree: &Tree,
        expression: &str,
        bindings: &[Binding],
        depth: usize,
    ) -> Option<Reference> {
        if depth > 32 {
            return None;
        }
        // Parse as an initializer so the expression grammar is unambiguous.
        let wrapped = format!("local __alias = {expression}");
        let expr_tree = parse(&wrapped).ok()?;
        if expr_tree.root_node().has_error() {
            return None;
        }
        let assignment = named_children(expr_tree.root_node()).into_iter().next()?;
        let assign = named_children(assignment)
            .into_iter()
            .find(|n| n.kind() == "assignment_statement")?;
        let (_, values) = assignment_parts(assign)?;
        let expr = single_expression(values)?;
        match expr.kind() {
            "parenthesized_expression" => walk(
                source,
                tree,
                &text(&wrapped, single_expression(expr)?),
                bindings,
                depth + 1,
            ),
            "number" => Some(Reference::Literal(Datum::Number(
                text(&wrapped, expr).parse().ok()?,
            ))),
            "string" => Some(Reference::Literal(Datum::String(clean_string(&text(
                &wrapped, expr,
            ))?))),
            "true" | "false" => Some(Reference::Literal(Datum::Boolean(expr.kind() == "true"))),
            "nil" => Some(Reference::Literal(Datum::Null)),
            "unary_expression" => {
                let value = expr
                    .child_by_field_name("operand")
                    .or_else(|| expr.named_child(0))?;
                if wrapped[expr.start_byte()..value.start_byte()].trim() != "-" {
                    return None;
                }
                Some(Reference::Unary {
                    operand: Box::new(walk(
                        source,
                        tree,
                        &text(&wrapped, value),
                        bindings,
                        depth + 1,
                    )?),
                })
            }
            "binary_expression" => {
                let left = expr.child_by_field_name("left")?;
                let right = expr.child_by_field_name("right")?;
                let operator = wrapped[left.end_byte()..right.start_byte()].trim();
                let binary = |operator| {
                    Some(Reference::Binary {
                        operator,
                        operands: [
                            Box::new(walk(
                                source,
                                tree,
                                &text(&wrapped, left),
                                bindings,
                                depth + 1,
                            )?),
                            Box::new(walk(
                                source,
                                tree,
                                &text(&wrapped, right),
                                bindings,
                                depth + 1,
                            )?),
                        ],
                    })
                };
                let operator = match operator {
                    "+" => Operator::Add,
                    "-" => Operator::Subtract,
                    "*" => Operator::Multiply,
                    "/" => Operator::Divide,
                    "%" => Operator::Modulo,
                    ".." => Operator::Concat,
                    "==" => Operator::Equal,
                    "~=" => Operator::NotEqual,
                    "<" => Operator::Less,
                    ">" => Operator::Greater,
                    "<=" => Operator::LessEqual,
                    ">=" => Operator::GreaterEqual,
                    "^" => return binary(BinaryOperator::Power),
                    _ => return None,
                };
                binary(BinaryOperator::Scalar(operator))
            }
            "identifier" => {
                let name = text(&wrapped, expr);
                if unsafe_name(source, tree.root_node(), &name) {
                    return None;
                }
                let Some((binding, outer)) = lexical_alias(bindings, &name) else {
                    if name == "tq" {
                        return Some(namespace_reference(Namespace::Sdk));
                    }
                    // These Lua 5.4 base functions are SDK language facts. A
                    // local initializer or assignment always wins; no runtime
                    // global, local or upvalue is inspected.
                    return [
                        "assert",
                        "error",
                        "pcall",
                        "xpcall",
                        "ipairs",
                        "pairs",
                        "next",
                        "select",
                        "tonumber",
                        "tostring",
                        "type",
                        "rawequal",
                        "rawget",
                        "rawset",
                        "rawlen",
                        "setmetatable",
                        "getmetatable",
                        "print",
                    ]
                    .contains(&name.as_str())
                    .then_some(Reference::LuaGlobal(name));
                };
                binding.expression_start?;
                if let Some((constructor_line, before_line)) = binding.local_dimension {
                    return Some(Reference::LocalDimension {
                        constructor_line,
                        before_line,
                    });
                }
                walk(source, tree, &binding.expression, outer, depth + 1)
            }
            "bracket_index_expression" => {
                let field = expr.child_by_field_name("field")?;
                let index = crate::lua_worker::integer_token(&text(&wrapped, field))?;
                if index < 1 {
                    return None;
                }
                let table = expr.child_by_field_name("table")?;
                let receiver = walk(source, tree, &text(&wrapped, table), bindings, depth + 1)?;
                Some(Reference::Member {
                    receiver: Box::new(receiver),
                    name: index.to_string(),
                })
            }
            "dot_index_expression" => {
                let table = expr.child_by_field_name("table")?;
                let field = expr.child_by_field_name("field")?;
                let receiver = walk(source, tree, &text(&wrapped, table), bindings, depth + 1)?;
                let name = text(&wrapped, field);
                match receiver {
                    Reference::Namespace {
                        namespace,
                        object: None,
                    } => Some(Reference::Namespace {
                        namespace,
                        object: Some(name),
                    }),
                    Reference::Literal(_) | Reference::LuaGlobal(_) => None,
                    _ => Some(Reference::Member {
                        receiver: Box::new(receiver),
                        name,
                    }),
                }
            }
            "function_call" => {
                let call = expr.child_by_field_name("name")?;
                if call.kind() == "method_index_expression" {
                    let receiver = call.child_by_field_name("table")?;
                    let method = text(&wrapped, call.child_by_field_name("method")?);
                    if matches!(
                        method.as_str(),
                        "with_fields_in" | "only" | "hide" | "rename" | "prefix" | "suffix"
                    ) {
                        // Only the original namespace exposes objects. A view
                        // is meaningful here as an argument to use/with_namespace.
                        return None;
                    }
                    if method == "with_namespace" {
                        let reference =
                            walk(source, tree, &text(&wrapped, receiver), bindings, depth + 1)?;
                        let args = expr.child_by_field_name("arguments")?;
                        let qualification = view(
                            source,
                            tree,
                            &wrapped,
                            single_expression(args)?,
                            bindings,
                            depth + 1,
                        )?;
                        // Requalifying the same receiver replaces its view. A
                        // member in between starts a new, independent access.
                        let receiver = match reference {
                            Reference::Qualified { receiver, .. } => receiver,
                            _ => Box::new(reference),
                        };
                        return Some(Reference::Qualified {
                            receiver,
                            qualification,
                        });
                    }
                    if method == "materialized_as" || method == "changes" {
                        // `D:materialized_as{database=..., table=...}` is a local
                        // table; `t.name` reads the metric `name` of `D`.
                        let arguments = expr.child_by_field_name("arguments")?;
                        let options = if arguments.kind() == "table_constructor" {
                            arguments
                        } else {
                            match expression_children(arguments).as_slice() {
                                [options] if options.kind() == "table_constructor" => *options,
                                _ => return None,
                            }
                        };
                        let mut storage = std::collections::BTreeMap::new();
                        for field in named_children(options) {
                            if let (Some(name), Some(value)) = (
                                field.child_by_field_name("name"),
                                field.child_by_field_name("value"),
                            ) {
                                storage.insert(text(&wrapped, name), text(&wrapped, value));
                            }
                        }
                        let literal = |key: &str| clean_string(storage.get(key)?);
                        return Some(Reference::Table {
                            domain: Box::new(walk(
                                source,
                                tree,
                                &text(&wrapped, receiver),
                                bindings,
                                depth + 1,
                            )?),
                            database: literal("database")?,
                            table: literal("table")?,
                        });
                    }
                    let arguments = expression_children(expr.child_by_field_name("arguments")?)
                        .into_iter()
                        .map(|arg| walk(source, tree, &text(&wrapped, arg), bindings, depth + 1))
                        .collect::<Option<Vec<_>>>()?;
                    return Some(Reference::Call {
                        method,
                        receiver: Box::new(walk(
                            source,
                            tree,
                            &text(&wrapped, receiver),
                            bindings,
                            depth + 1,
                        )?),
                        arguments,
                    });
                }
                if call.kind() != "dot_index_expression" {
                    return None;
                }
                let receiver = text(&wrapped, call.child_by_field_name("table")?);
                let method = text(&wrapped, call.child_by_field_name("field")?);
                if !matches!(method.as_str(), "namespace" | "use" | "file_namespace") {
                    return None;
                }
                if unsafe_name(source, tree.root_node(), &receiver) {
                    return None;
                }
                let reference = walk(source, tree, &receiver, bindings, depth + 1)?;
                if !matches!(
                    reference,
                    Reference::Namespace {
                        namespace: Namespace::Sdk,
                        object: None
                    }
                ) {
                    return None;
                }
                let args = expression_children(expr.child_by_field_name("arguments")?);
                if method == "file_namespace" {
                    let suffix = match args.as_slice() {
                        [] => None,
                        [value] => Some(clean_string(&text(&wrapped, *value))?),
                        _ => return None,
                    };
                    return Some(namespace_reference(Namespace::File(suffix)));
                }
                let count = args.len();
                if count != 1 && !(method == "use" && count == 2) {
                    return None;
                }
                let argument = text(&wrapped, args[0]);
                if method == "use" && clean_string(&argument).is_none() {
                    let import = view(source, tree, &wrapped, args[0], bindings, depth + 1)?;
                    return Some(namespace_reference(import.namespace));
                }
                let namespace = clean_string(&argument)?;
                // A literal namespace is an address of an existing global Name.
                Some(namespace_reference(Namespace::Global(namespace)))
            }
            _ => None,
        }
    }
    let tree = parse(source).ok()?;
    let node = tree
        .root_node()
        .descendant_for_byte_range(offset.min(source.len()), offset.min(source.len()))?;
    let bindings = bindings(source, &tree, node, offset);
    walk(source, &tree, expression, &bindings, 0)
}

fn namespace_call<'tree>(source: &str, callee: Node<'tree>) -> Option<Node<'tree>> {
    let call = callee.parent()?;
    if call.kind() != "function_call"
        || call.child_by_field_name("name")? != callee
        || callee.kind() != "dot_index_expression"
    {
        return None;
    }
    let field = callee.child_by_field_name("field")?;
    matches!(
        &source[field.byte_range()],
        "namespace" | "file_namespace" | "use"
    )
    .then_some(call)
}

/// Only the first literal argument of a namespace call can address a namespace.
/// The ordinary lexical resolver still has to prove that the receiver is the SDK.
fn namespace_literal<'tree>(
    source: &str,
    root: Node<'tree>,
    offset: usize,
) -> Option<(Node<'tree>, String)> {
    let node = root.descendant_for_byte_range(offset, (offset + 1).min(source.len()))?;
    let literal = ancestor_of_kind(node, "string")?;
    let args = literal.parent()?;
    if args.kind() != "arguments" || *expression_children(args).first()? != literal {
        return None;
    }
    let call = namespace_call(source, args.parent()?.child_by_field_name("name")?)?;
    Some((literal, text(source, call)))
}

pub fn hover(
    source: &str,
    position: Position,
) -> Result<Option<HoverSyntax>, crate::saved::RequestFailure> {
    let offset = byte_offset(source, position)?;
    let tree = parse(source)?;
    let root = tree.root_node();
    let (identifier_node, literal_call) = match identifier_at(root, source, offset) {
        Some(identifier) => (identifier, None),
        None => match namespace_literal(source, root, offset) {
            Some((literal, call)) => (literal, Some(call)),
            None => return Ok(None),
        },
    };
    let name = text(source, identifier_node);
    let identifier = Identifier {
        name: name.clone(),
        range: range(source, identifier_node),
    };
    let mut role = HoverRole::Identifier;
    let assignment = assignment_target(identifier_node);
    let mut expression = match assignment {
        Some((_, value, _)) => value.map(|value| text(source, value)),
        None => Some(literal_call.unwrap_or_else(|| name.clone())),
    };
    let mut receiver = None;

    if let Some(parent) = identifier_node.parent() {
        if matches!(
            parent.kind(),
            "dot_index_expression" | "bracket_index_expression"
        ) && parent
            .child_by_field_name("field")
            .is_some_and(|field| field.id() == identifier_node.id())
        {
            role = HoverRole::Member;
            receiver = parent
                .child_by_field_name("table")
                .map(|node| text(source, node));
            expression = Some(text(source, parent));
        } else if parent.kind() == "method_index_expression"
            && parent
                .child_by_field_name("method")
                .is_some_and(|method| method.id() == identifier_node.id())
            && parent
                .parent()
                .is_some_and(|node| node.kind() == "function_call")
        {
            role = HoverRole::Method;
            receiver = parent
                .child_by_field_name("table")
                .map(|node| text(source, node));
            expression = None;
        }
    }

    // Bare record keys are string literals, not reads of same-named globals.
    if role == HoverRole::Identifier
        && identifier_node.parent().is_some_and(|field| {
            field.kind() == "field"
                && field.start_byte() == identifier_node.start_byte()
                && field.child_by_field_name("name") == Some(identifier_node)
        })
    {
        return Ok(None);
    }

    Ok(Some(HoverSyntax {
        identifier,
        namespace_call: if role == HoverRole::Member {
            identifier_node
                .parent()
                .and_then(|callee| namespace_call(source, callee))
                .map(|call| text(source, call))
        } else {
            None
        },
        role,
        expression,
        receiver,
        assigned_target: assignment.map(|(target, _, _)| text(source, target)),
        assigned_local: assignment.is_some_and(|(_, _, local)| local),
        local_dimension: match assignment {
            Some((_, Some(value), true)) => local_dimension(source, value),
            _ => None,
        },
        bindings: bindings(source, &tree, identifier_node, identifier_node.start_byte()),
        identifier_offset: identifier_node.start_byte(),
    }))
}

fn find_sentinel_identifier<'tree>(source: &str, node: Node<'tree>) -> Option<Node<'tree>> {
    if node.kind() == "identifier" && text(source, node).contains(COMPLETION_SENTINEL) {
        return Some(node);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(found) = find_sentinel_identifier(source, child) {
            return Some(found);
        }
    }
    None
}

pub fn completion(
    source: &str,
    position: Position,
) -> Result<Option<CompletionSyntax>, crate::saved::RequestFailure> {
    let offset = byte_offset(source, position)?;
    let mut access = offset;
    while access > 0
        && (source.as_bytes()[access - 1].is_ascii_alphanumeric()
            || source.as_bytes()[access - 1] == b'_')
    {
        access -= 1;
    }
    while access > 0 && source.as_bytes()[access - 1].is_ascii_whitespace() {
        access -= 1;
    }
    if access == 0 || !matches!(source.as_bytes()[access - 1], b'.' | b':') {
        return Ok(None);
    }
    if source.as_bytes()[access - 1] == b'.'
        && (access > 1 && source.as_bytes()[access - 2] == b'.'
            || source.as_bytes().get(access) == Some(&b'.'))
    {
        return Ok(None);
    }
    let method_access = access > 0 && source.as_bytes()[access - 1] == b':';
    let mut completed = String::with_capacity(source.len() + COMPLETION_SENTINEL.len());
    completed.push_str(&source[..offset]);
    completed.push_str(COMPLETION_SENTINEL);
    completed.push_str(&source[offset..]);
    // Treat a method without arguments as a field while locating its receiver.
    if method_access {
        completed.replace_range(access - 1..access, ".");
    }
    let completed_tree = parse(&completed)?;
    let Some(identifier) = find_sentinel_identifier(&completed, completed_tree.root_node()) else {
        return Ok(None);
    };
    if inside_literal_or_comment(identifier) {
        return Ok(None);
    }
    let Some(index) = identifier
        .parent()
        .filter(|parent| parent.kind() == "dot_index_expression")
    else {
        return Ok(None);
    };
    let Some(table) = index.child_by_field_name("table") else {
        return Ok(None);
    };
    if index
        .child_by_field_name("field")
        .is_none_or(|field| field.id() != identifier.id())
    {
        return Ok(None);
    }
    let field = text(&completed, identifier);
    let prefix = field
        .split_once(COMPLETION_SENTINEL)
        .map(|(prefix, _)| prefix)
        .unwrap_or("")
        .to_owned();
    Ok(Some(CompletionSyntax {
        method_access,
        receiver: text(&completed, table),
        prefix,
        receiver_end: table.end_byte(),
        // The sentinel can stand in for a missing field after a trailing dot.
        read_offset: (!method_access
            && field != COMPLETION_SENTINEL
            && assignment_target(identifier).is_none())
        .then_some(identifier.start_byte()),
    }))
}

#[cfg(test)]
pub(crate) mod tests;

pub fn document_symbols(source: &str) -> Result<serde_json::Value, String> {
    fn indexed_range(source: &str, lines: &[usize], n: Node<'_>) -> Range {
        let point = |offset: usize| {
            let line = lines
                .partition_point(|&start| start <= offset)
                .saturating_sub(1);
            Position {
                line,
                character: source[lines[line]..offset].encode_utf16().count(),
            }
        };
        Range {
            start: point(n.start_byte()),
            end: point(n.end_byte()),
        }
    }
    fn visit(n: Node<'_>, source: &str, lines: &[usize], items: &mut Vec<serde_json::Value>) {
        if n.kind() == "variable_declaration" {
            if let Some(assignment) = named_children(n)
                .into_iter()
                .find(|n| n.kind() == "assignment_statement")
            {
                if let Some((variables, _)) = assignment_parts(assignment) {
                    for name in named_children(variables) {
                        items.push(serde_json::json!({"name":text(source,name),"kind":13,"range":indexed_range(source,lines,n),"selectionRange":indexed_range(source,lines,name)}));
                    }
                }
            }
        } else if n.kind() == "function_declaration" {
            if let Some(name) = n.child_by_field_name("name") {
                items.push(serde_json::json!({"name":text(source,name),"kind":12,"range":indexed_range(source,lines,n),"selectionRange":indexed_range(source,lines,name)}));
            }
        }
        for child in named_children(n) {
            visit(child, source, lines, items);
        }
    }
    let tree = parse(source)?;
    let mut items = Vec::new();
    let mut lines = vec![0];
    lines.extend(source.match_indices('\n').map(|(at, _)| at + 1));
    visit(tree.root_node(), source, &lines, &mut items);
    Ok(serde_json::json!(items))
}
pub fn semantic_tokens(source: &str) -> Result<serde_json::Value, String> {
    fn visit(
        n: Node<'_>,
        source: &str,
        lines: &[usize],
        tokens: &mut Vec<(usize, usize, u32, u32)>,
    ) {
        let kind = match n.kind() {
            "comment" => Some(9),
            "string" => Some(7),
            "number" => Some(8),
            "identifier" => Some(if n.parent().is_some_and(|p| p.kind() == "parameters") {
                4
            } else {
                3
            }),
            _ if n.child_count() == 0 => {
                Some(if n.kind().chars().all(|c| c.is_ascii_alphabetic()) {
                    6
                } else {
                    10
                })
            }
            _ => None,
        };
        if let Some(kind) = kind {
            let mut offset = n.start_byte();
            for line in source[n.byte_range()].split_inclusive('\n') {
                let text = line.trim_end_matches(['\r', '\n']);
                if !text.is_empty() {
                    let line = lines
                        .partition_point(|&start| start <= offset)
                        .saturating_sub(1);
                    let p = Position {
                        line,
                        character: source[lines[line]..offset].encode_utf16().count(),
                    };
                    tokens.push((
                        p.line,
                        p.character,
                        text.encode_utf16().count() as u32,
                        kind,
                    ));
                }
                offset += line.len();
            }
        } else {
            let mut cursor = n.walk();
            for child in n.children(&mut cursor) {
                visit(child, source, lines, tokens)
            }
        }
    }
    let tree = parse(source)?;
    let mut tokens = Vec::new();
    let mut lines = vec![0];
    lines.extend(
        source
            .bytes()
            .enumerate()
            .filter_map(|(i, b)| (b == b'\n').then_some(i + 1)),
    );
    visit(tree.root_node(), source, &lines, &mut tokens);
    tokens.sort();
    let mut result = Vec::new();
    let (mut line, mut column) = (0, 0);
    for (l, c, len, kind) in tokens {
        result.extend([
            l as u32 - line as u32,
            if l == line {
                c as u32 - column as u32
            } else {
                c as u32
            },
            len,
            kind,
            0,
        ]);
        line = l;
        column = c;
    }
    Ok(serde_json::json!({"data":result}))
}
#[cfg(test)]
mod cold_start_tests;

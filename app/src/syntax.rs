use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use tree_sitter::{Node, Parser, Tree};
use typeql_core::{
    read_model::{BinaryOperator, Literal, Namespace, Reference, SdkCallable},
    Operator,
};

const COMPLETION_SENTINEL: &str = "__TYPEQL_COMPLETION_CURSOR__";
mod sdk;
pub(crate) fn sdk_callables(library: &std::path::Path) -> (Vec<SdkCallable>, Vec<String>) {
    sdk::entries(library)
}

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
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HoverRole {
    Identifier,
    Member,
    Method,
    MetricField,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct HoverSyntax {
    pub lexical_scopes: Vec<LexicalScope>,
    pub identifier: Identifier,
    pub role: HoverRole,
    pub line_start_offset: usize,
    pub expression: Option<String>,
    pub receiver: Option<String>,
    pub call: Option<String>,
    pub runtime_expression: Option<String>,
    pub evaluation_line: usize,
    pub bindings: Vec<Binding>,
    pub probe_offset: Option<usize>,
    pub probe_offsets: Vec<usize>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CompletionSyntax {
    pub method_access: bool,
    pub lexical_scopes: Vec<LexicalScope>,
    pub receiver: String,
    pub prefix: String,
    pub line_start_offset: usize,
    pub evaluation_line: usize,
    pub bindings: Vec<Binding>,
    pub probe_offset: Option<usize>,
    pub probe_offsets: Vec<usize>,
    pub runtime_source: Option<String>,
}

// Byte boundaries, not line numbers: declarations can share a line, contain
// multiline strings, or end immediately before their enclosing `end`.
fn statement(node: Node<'_>) -> Option<Node<'_>> {
    let mut current = node;
    while let Some(parent) = current.parent() {
        if matches!(parent.kind(), "block" | "chunk") {
            return Some(current);
        }
        current = parent;
    }
    None
}

fn collect_probe_offsets(node: Node<'_>, offsets: &mut BTreeSet<usize>, functions: bool) {
    if !functions && matches!(node.kind(), "function_definition" | "function_declaration") {
        return;
    }
    if matches!(node.kind(), "block" | "chunk") {
        for child in named_children(node) {
            if matches!(child.kind(), "comment" | "hash_bang_line")
                || child.is_error()
                || child.is_missing()
            {
                continue;
            }
            offsets.insert(child.start_byte());
            if matches!(
                child.kind(),
                "variable_declaration"
                    | "assignment_statement"
                    | "function_call"
                    | "function_declaration"
            ) {
                offsets.insert(child.end_byte());
            }
        }
    }
    for child in named_children(node) {
        collect_probe_offsets(child, offsets, functions);
    }
}

fn tree_probe_offsets(tree: &Tree) -> Vec<usize> {
    let mut offsets = BTreeSet::new();
    collect_probe_offsets(tree.root_node(), &mut offsets, true);
    offsets.into_iter().collect()
}

pub fn probe_offsets(source: &str) -> Result<Vec<usize>, String> {
    Ok(tree_probe_offsets(&parse(source)?))
}

pub fn module_probe_offsets(source: &str) -> Result<Vec<usize>, String> {
    let mut offsets = BTreeSet::new();
    collect_probe_offsets(parse(source)?.root_node(), &mut offsets, false);
    Ok(offsets.into_iter().collect())
}

#[derive(Serialize)]
pub struct CallableBinding {
    body_start: usize,
    first: usize,
    last: usize,
    start: usize,
    end: usize,
    offset: usize,
    method: bool,
    expression: String,
}
pub fn callable_bindings(source: &str) -> Result<Vec<CallableBinding>, String> {
    fn visit(source: &str, node: Node<'_>, bindings: &mut Vec<CallableBinding>) {
        if matches!(node.kind(), "function_definition" | "function_declaration") {
            if let (Some(parameters), Some(statement)) =
                (node.child_by_field_name("parameters"), statement(node))
            {
                let after = matches!(
                    statement.kind(),
                    "variable_declaration"
                        | "assignment_statement"
                        | "function_call"
                        | "function_declaration"
                );
                let method = node
                    .child_by_field_name("name")
                    .is_some_and(|name| name.kind() == "method_index_expression");
                let expression = if method {
                    let has_arguments = named_children(parameters)
                        .into_iter()
                        .any(|p| matches!(p.kind(), "identifier" | "vararg_expression"));
                    format!(
                        "function(self{}{}",
                        if has_arguments { "," } else { "" },
                        &source[parameters.start_byte() + 1..node.end_byte()]
                    )
                } else {
                    format!(
                        "function{}",
                        &source[parameters.start_byte()..node.end_byte()]
                    )
                };
                bindings.push(CallableBinding {
                    body_start: parameters.end_byte(),
                    first: node.start_position().row + 1,
                    last: node.end_position().row + 1,
                    start: parameters.start_byte(),
                    end: node.end_byte(),
                    offset: if after {
                        statement.end_byte()
                    } else {
                        statement.start_byte()
                    },
                    method,
                    expression,
                });
            }
        }
        for child in named_children(node) {
            visit(source, child, bindings)
        }
    }
    let tree = parse(source)?;
    let mut bindings = Vec::new();
    visit(source, tree.root_node(), &mut bindings);
    Ok(bindings)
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
    let prefix = &source[..byte_offset.min(source.len())];
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    Position {
        line: prefix.bytes().filter(|byte| *byte == b'\n').count(),
        character: source[line_start..byte_offset.min(source.len())]
            .encode_utf16()
            .count(),
    }
}

fn range(source: &str, node: Node<'_>) -> Range {
    Range {
        start: utf16_position(source, node.start_byte()),
        end: utf16_position(source, node.end_byte()),
    }
}

pub fn byte_offset(source: &str, position: Position) -> Result<usize, String> {
    let mut line_start = 0;
    for _ in 0..position.line {
        let relative = source[line_start..]
            .find('\n')
            .ok_or_else(|| "position line is outside the document".to_string())?;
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
            return Err("position splits a UTF-16 surrogate pair".to_string());
        }
    }
    if utf16_units == position.character {
        Ok(line_end)
    } else {
        Err("position character is outside the line".to_string())
    }
}

fn line_start_offset(source: &str, byte_offset: usize) -> usize {
    source[..byte_offset]
        .rfind('\n')
        .map_or(1, |index| index + 2)
}

fn node_at(root: Node<'_>, source_len: usize, offset: usize) -> Option<Node<'_>> {
    let candidates = [offset.min(source_len), offset.saturating_sub(1)];
    for candidate in candidates {
        let end = (candidate + 1).min(source_len);
        if let Some(node) = root.descendant_for_byte_range(candidate, end) {
            return Some(node);
        }
    }
    None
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

fn identifier_at(root: Node<'_>, source_len: usize, offset: usize) -> Option<Node<'_>> {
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
    }
    None
}

fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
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

fn assignment_target<'tree>(
    identifier: Node<'tree>,
) -> Option<(Node<'tree>, Node<'tree>, Node<'tree>)> {
    let mut variable = identifier;
    let variables = loop {
        let parent = variable.parent()?;
        if parent.kind() == "variable_list" {
            break parent;
        }
        if matches!(parent.kind(), "expression_list" | "field" | "arguments") {
            return None;
        }
        variable = parent;
    };
    let assignment = variables.parent()?;
    let (variables, expressions) = assignment_parts(assignment)?;
    let variable_nodes = named_children(variables);
    let expression_nodes = named_children(expressions);
    let index = variable_nodes
        .iter()
        .position(|candidate| candidate.id() == variable.id())?;
    let expression = *expression_nodes.get(index)?;
    let statement = assignment
        .parent()
        .filter(|parent| parent.kind() == "variable_declaration")
        .unwrap_or(assignment);
    Some((variable, expression, statement))
}

fn enclosing_value_assignment<'tree>(
    node: Node<'tree>,
) -> Option<(Node<'tree>, Node<'tree>, Node<'tree>)> {
    let mut expression = node;
    while let Some(parent) = expression.parent() {
        if parent.kind() == "expression_list" {
            let assignment = parent
                .parent()
                .filter(|candidate| candidate.kind() == "assignment_statement")?;
            let (variables, expressions) = assignment_parts(assignment)?;
            let expression_nodes = named_children(expressions);
            let index = expression_nodes
                .iter()
                .position(|candidate| candidate.id() == expression.id())?;
            let target = *named_children(variables).get(index)?;
            let statement = assignment
                .parent()
                .filter(|candidate| candidate.kind() == "variable_declaration")
                .unwrap_or(assignment);
            return Some((target, expression, statement));
        }
        if matches!(parent.kind(), "block" | "chunk") {
            return None;
        }
        expression = parent;
    }
    None
}

fn enclosing_assign_call(source: &str, identifier: Node<'_>) -> Option<String> {
    let field = identifier.parent().filter(|node| node.kind() == "field")?;
    if field
        .child_by_field_name("name")
        .is_none_or(|name| name.id() != identifier.id())
    {
        return None;
    }
    let mut current = field;
    while let Some(parent) = current.parent() {
        if parent.kind() == "function_call" {
            let name = parent.child_by_field_name("name")?;
            if name.kind() == "method_index_expression" {
                let method = name.child_by_field_name("method")?;
                if text(source, method) == "assign" {
                    return Some(text(source, parent));
                }
            }
        }
        current = parent;
    }
    None
}

fn native_metrics_receiver(source: &str, identifier: Node<'_>) -> Option<String> {
    let field = identifier.parent().filter(|n| n.kind() == "field")?;
    if field.child_by_field_name("name")?.id() != identifier.id() {
        return None;
    }
    let table = field.parent().filter(|n| n.kind() == "table_constructor")?;
    let arguments = table.parent().filter(|n| n.kind() == "arguments")?;
    let call = arguments.parent().filter(|n| n.kind() == "function_call")?;
    let method = call
        .child_by_field_name("name")?
        .child_by_field_name("method")?;
    if text(source, method) != "metrics" {
        return None;
    }
    Some(text(source, arguments.named_child(0)?))
}

fn constructed_metric(source: &str, call: Node<'_>) -> Option<String> {
    let method = call
        .child_by_field_name("name")?
        .child_by_field_name("method")?;
    let arguments = call.child_by_field_name("arguments")?;
    let domain = arguments.named_child(0)?;
    match text(source, method).as_str() {
        "metric" => {
            let name = arguments.named_child(1).filter(|n| n.kind() == "string")?;
            Some(format!("{}[{}]", text(source, domain), text(source, name)))
        }
        "metrics" => Some(text(source, domain)),
        _ => None,
    }
}

fn constructor_hover(source: &str, tree: &Tree, offset: usize) -> Option<HoverSyntax> {
    let token = ancestor_of_kind(node_at(tree.root_node(), source.len(), offset)?, "string")?;
    let arguments = token.parent().filter(|n| n.kind() == "arguments")?;
    let call = arguments.parent().filter(|n| n.kind() == "function_call")?;
    let method = call
        .child_by_field_name("name")?
        .child_by_field_name("method")?;
    if !matches!(
        text(source, method).as_str(),
        "dimension" | "metric" | "values" | "table"
    ) {
        return None;
    }
    let assignment = enclosing_value_assignment(call);
    let runtime = assignment
        .map(|(target, _, _)| text(source, target))
        .or_else(|| constructed_metric(source, call));
    Some(HoverSyntax {
        lexical_scopes: tree_lexical_scopes(tree),
        identifier: Identifier {
            name: text(source, token).trim_matches(['\'', '"']).to_string(),
            range: range(source, token),
        },
        role: HoverRole::Identifier,
        line_start_offset: line_start_offset(source, call.start_byte()),
        expression: runtime.clone(),
        receiver: None,
        call: None,
        runtime_expression: runtime,
        evaluation_line: assignment.map_or(call.end_position().row + 2, |(_, _, st)| {
            st.end_position().row + 2
        }),
        bindings: bindings(source, tree, token, token.start_byte()),
        probe_offset: statement(call).map(|st| st.end_byte()),
        probe_offsets: tree_probe_offsets(tree),
    })
}

fn enclosing_schema_field_call(source: &str, identifier: Node<'_>) -> Option<String> {
    let field = identifier.parent().filter(|node| node.kind() == "field")?;
    if field
        .child_by_field_name("name")
        .is_none_or(|name| name.id() != identifier.id())
    {
        return None;
    }
    let table = field
        .parent()
        .filter(|node| node.kind() == "table_constructor")?;
    let group = table.parent().filter(|node| node.kind() == "field")?;
    let group_name = group.child_by_field_name("name")?;
    if !matches!(text(source, group_name).as_str(), "metrics" | "relations") {
        return None;
    }
    let mut current = group;
    while let Some(parent) = current.parent() {
        if parent.kind() == "function_call" {
            let name = parent.child_by_field_name("name")?;
            if name.kind() == "method_index_expression" {
                let method = name.child_by_field_name("method")?;
                if matches!(
                    text(source, method).as_str(),
                    "dimension" | "derive" | "catalog" | "table"
                ) {
                    return Some(text(source, parent));
                }
            }
            return None;
        }
        current = parent;
    }
    None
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

fn collect_bindings(
    source: &str,
    node: Node<'_>,
    before_offset: usize,
    visible_scopes: &[usize],
    output: &mut Vec<Binding>,
) {
    if node.start_byte() >= before_offset {
        return;
    }
    if node.kind() == "variable_declaration"
        && node.end_byte() <= before_offset
        && containing_scope(node).is_some_and(|scope| visible_scopes.contains(&scope.id()))
    {
        if let Some(assignment) = named_children(node)
            .into_iter()
            .find(|child| child.kind() == "assignment_statement")
        {
            if let Some((variables, expressions)) = assignment_parts(assignment) {
                let variable_nodes = named_children(variables);
                let expression_nodes = named_children(expressions);
                for (variable, expression) in variable_nodes.iter().zip(expression_nodes.iter()) {
                    if variable.kind() == "identifier" {
                        output.push(Binding {
                            name: text(source, *variable),
                            expression: text(source, *expression),
                            declaration_start_offset: node.start_byte() + 1,
                        });
                    }
                }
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
            members: Vec::new(),
            qualification: None,
        }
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
    fn unsafe_name(source: &str, node: Node<'_>, name: &str) -> bool {
        if node.kind() == "function_declaration"
            && node
                .child_by_field_name("name")
                .is_some_and(|n| text(source, n) == name)
        {
            return true;
        }
        if node.kind() == "parameters"
            && named_children(node)
                .iter()
                .any(|n| text(source, *n) == name)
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
        let expr = values.named_child(0)?;
        match expr.kind() {
            "parenthesized_expression" => walk(
                source,
                tree,
                &text(&wrapped, expr.named_child(0)?),
                bindings,
                depth + 1,
            ),
            "number" => Some(Reference::Literal(Literal::Number(
                text(&wrapped, expr).parse().ok()?,
            ))),
            "string" => Some(Reference::Literal(Literal::String(clean_string(&text(
                &wrapped, expr,
            ))?))),
            "true" | "false" => Some(Reference::Literal(Literal::Boolean(expr.kind() == "true"))),
            "nil" => Some(Reference::Literal(Literal::Nil)),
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
                let Some((index, binding)) = bindings
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, b)| b.name == name)
                else {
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
                        "require",
                    ]
                    .contains(&name.as_str())
                    .then_some(Reference::LuaGlobal(name));
                };
                walk(
                    source,
                    tree,
                    &binding.expression,
                    &bindings[..index],
                    depth + 1,
                )
            }
            "dot_index_expression" => {
                let table = expr.child_by_field_name("table")?;
                let field = expr.child_by_field_name("field")?;
                let mut reference =
                    walk(source, tree, &text(&wrapped, table), bindings, depth + 1)?;
                match &mut reference {
                    Reference::Namespace { members, .. } => members.push(text(&wrapped, field)),
                    Reference::Literal(_) | Reference::LuaGlobal(_) => return None,
                    _ => {
                        return Some(Reference::Member {
                            receiver: Box::new(reference),
                            name: text(&wrapped, field),
                        })
                    }
                }
                Some(reference)
            }
            "function_call" => {
                let call = expr.child_by_field_name("name")?;
                if call.kind() == "method_index_expression" {
                    let receiver = call.child_by_field_name("table")?;
                    let method = text(&wrapped, call.child_by_field_name("method")?);
                    let arguments = named_children(expr.child_by_field_name("arguments")?)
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
                if text(&wrapped, call) == "require" {
                    let args = expr.child_by_field_name("arguments")?;
                    if args.named_child_count() == 1
                        && !bindings.iter().any(|binding| binding.name == "require")
                    {
                        let module = clean_string(&text(&wrapped, args.named_child(0)?))?;
                        return Some(namespace_reference(if module == "typeql" {
                            Namespace::Sdk
                        } else {
                            Namespace::Module(module)
                        }));
                    }
                }
                if call.kind() != "dot_index_expression" {
                    return None;
                }
                let receiver = text(&wrapped, call.child_by_field_name("table")?);
                let method = text(&wrapped, call.child_by_field_name("field")?);
                if method == "with_namespace" {
                    let mut reference = walk(source, tree, &receiver, bindings, depth + 1)?;
                    let args = expr.child_by_field_name("arguments")?;
                    if args.named_child_count() != 1 {
                        return None;
                    }
                    let namespace = walk(
                        source,
                        tree,
                        &text(&wrapped, args.named_child(0)?),
                        bindings,
                        depth + 1,
                    )?;
                    let Reference::Namespace {
                        namespace, members, ..
                    } = namespace
                    else {
                        return None;
                    };
                    if !members.is_empty() {
                        return None;
                    }
                    return Some(match &mut reference {
                        Reference::Namespace { qualification, .. } => {
                            *qualification = Some(namespace);
                            reference
                        }
                        Reference::Qualified { qualification, .. } => {
                            *qualification = namespace;
                            reference
                        }
                        _ => Reference::Qualified {
                            receiver: Box::new(reference),
                            qualification: namespace,
                        },
                    });
                }
                if !matches!(method.as_str(), "namespace" | "ns" | "file_namespace") {
                    return None;
                }
                if unsafe_name(source, tree.root_node(), &receiver) {
                    return None;
                }
                let tq = bindings.iter().rev().find(|b| b.name == receiver)?;
                let compact = tq.expression.replace(' ', "");
                if !matches!(
                    compact.as_str(),
                    "require('typeql')" | "require(\"typeql\")"
                ) {
                    return None;
                }
                let args = expr.child_by_field_name("arguments")?;
                if method == "file_namespace" {
                    let suffix = match args.named_child_count() {
                        0 => None,
                        1 => Some(clean_string(&text(&wrapped, args.named_child(0)?))?),
                        _ => return None,
                    };
                    return Some(namespace_reference(Namespace::File(suffix)));
                }
                if args.named_child_count() != 1 {
                    return None;
                }
                let namespace = clean_string(&text(&wrapped, args.named_child(0)?))?;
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

fn model_name_hover(source: &str, tree: &Tree, offset: usize) -> Option<HoverSyntax> {
    let node = node_at(tree.root_node(), source.len(), offset)?;
    let token =
        ancestor_of_kind(node, "string").or_else(|| ancestor_of_kind(node, "identifier"))?;
    let field = token.parent().filter(|node| node.kind() == "field")?;
    if text(source, field.child_by_field_name("name")?) != "name" {
        return None;
    }
    let table = field
        .parent()
        .filter(|node| node.kind() == "table_constructor")?;
    let arguments = table.parent().filter(|node| node.kind() == "arguments")?;
    let call = arguments
        .parent()
        .filter(|node| node.kind() == "function_call")?;
    let method = call
        .child_by_field_name("name")?
        .child_by_field_name("method")?;
    if !matches!(
        text(source, method).as_str(),
        "dimension" | "derive" | "catalog" | "table"
    ) {
        return None;
    }
    let assignment = enclosing_value_assignment(call);
    Some(HoverSyntax {
        lexical_scopes: tree_lexical_scopes(tree),
        identifier: Identifier {
            name: text(source, token).trim_matches(['\'', '"']).to_string(),
            range: range(source, token),
        },
        role: HoverRole::Identifier,
        line_start_offset: line_start_offset(source, call.start_byte()),
        expression: Some(text(source, assignment.map_or(call, |(_, value, _)| value))),
        receiver: None,
        call: None,
        runtime_expression: assignment.map(|(target, _, _)| text(source, target)),
        evaluation_line: assignment.map_or(call.end_position().row + 2, |(_, _, statement)| {
            statement.end_position().row + 2
        }),
        bindings: bindings(source, tree, token, token.start_byte()),
        probe_offset: assignment
            .map(|(_, _, statement)| statement.end_byte())
            .or_else(|| statement(call).map(|node| node.start_byte())),
        probe_offsets: tree_probe_offsets(tree),
    })
}

pub fn hover(source: &str, position: Position) -> Result<Option<HoverSyntax>, String> {
    let offset = byte_offset(source, position)?;
    let tree = parse(source)?;
    let root = tree.root_node();
    if let Some(context) =
        constructor_hover(source, &tree, offset).or_else(|| model_name_hover(source, &tree, offset))
    {
        return Ok(Some(context));
    }
    let Some(identifier_node) = identifier_at(root, source.len(), offset) else {
        return Ok(None);
    };
    let name = text(source, identifier_node);
    let identifier = Identifier {
        name: name.clone(),
        range: range(source, identifier_node),
    };
    let mut role = HoverRole::Identifier;
    let assignment = assignment_target(identifier_node);
    let mut expression = assignment
        .map(|(_, value, _)| text(source, value))
        .or_else(|| Some(name.clone()));
    let mut receiver = None;
    let mut call = None;
    let mut runtime_expression = assignment.map(|(target, _, _)| text(source, target));
    let mut evaluation_line = assignment.map_or(position.line + 1, |(_, _, statement)| {
        statement.end_position().row + 2
    });
    let mut probe_offset = assignment
        .map(|(_, _, statement)| statement.end_byte())
        .or_else(|| statement(identifier_node).map(|node| node.start_byte()));

    if let Some(parent) = identifier_node.parent() {
        if parent.kind() == "dot_index_expression"
            && parent
                .child_by_field_name("field")
                .is_some_and(|field| field.id() == identifier_node.id())
        {
            role = HoverRole::Member;
            receiver = parent
                .child_by_field_name("table")
                .map(|node| text(source, node));
            expression = Some(text(source, parent));
            if name == "with_namespace"
                && parent.parent().is_some_and(|n| n.kind() == "function_call")
            {
                role = HoverRole::Method;
            }
        } else if parent.kind() == "method_index_expression"
            && parent
                .child_by_field_name("method")
                .is_some_and(|method| method.id() == identifier_node.id())
        {
            if let Some(function_call) = parent
                .parent()
                .filter(|candidate| candidate.kind() == "function_call")
            {
                role = HoverRole::Method;
                receiver = parent
                    .child_by_field_name("table")
                    .map(|node| text(source, node));
                call = Some(text(source, function_call));
                expression = None;
                runtime_expression = enclosing_value_assignment(function_call)
                    .map(|(target, _, _)| text(source, target))
                    .or_else(|| constructed_metric(source, function_call));
                if let Some(st) = statement(function_call).filter(|st| {
                    st.kind() != "return_statement"
                        && (runtime_expression.is_some()
                            || matches!(
                                name.as_str(),
                                "from"
                                    | "export"
                                    | "namespace"
                                    | "materialized_as"
                                    | "import_namespaces"
                                    | "describe_namespaces"
                            ))
                }) {
                    probe_offset = Some(st.end_byte());
                    evaluation_line = st.end_position().row + 2;
                }
            }
        } else if let Some(domain) = native_metrics_receiver(source, identifier_node) {
            role = HoverRole::MetricField;
            receiver = Some(domain.clone());
            runtime_expression = Some(domain);
            expression = None;
            if let Some(st) = statement(identifier_node) {
                probe_offset = Some(st.end_byte());
                evaluation_line = st.end_position().row + 2;
            }
        } else if let Some(assign_call) = enclosing_assign_call(source, identifier_node)
            .or_else(|| enclosing_schema_field_call(source, identifier_node))
        {
            role = HoverRole::MetricField;
            expression = None;
            call = Some(assign_call);
            if let Some((target, _, statement)) = enclosing_value_assignment(identifier_node) {
                let target_expression = text(source, target);
                receiver = Some(target_expression.clone());
                runtime_expression = Some(target_expression);
                evaluation_line = statement.end_position().row + 2;
                probe_offset = Some(statement.end_byte());
            }
        }
    }

    // Bare record keys are string literals, not reads of same-named globals.
    // SDK schema fields above retain their semantic MetricField context.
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
        lexical_scopes: tree_lexical_scopes(&tree),
        identifier,
        role,
        line_start_offset: line_start_offset(source, identifier_node.start_byte()),
        expression,
        receiver,
        call,
        runtime_expression,
        evaluation_line,
        bindings: bindings(source, &tree, identifier_node, identifier_node.start_byte()),
        probe_offset,
        probe_offsets: tree_probe_offsets(&tree),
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

pub fn completion(source: &str, position: Position) -> Result<Option<CompletionSyntax>, String> {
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
    // A method being typed may have no argument list yet. Read its receiver
    // as a field in the probe-only source, preserving every byte position.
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
    let original_tree = parse(source)?;
    let cursor_node = node_at(
        original_tree.root_node(),
        source.len(),
        identifier.start_byte(),
    )
    .unwrap_or(original_tree.root_node());
    // An unfinished `model.` cannot be loaded as Lua. The sentinel repairs
    // only the field under completion; the probe still runs before that
    // statement, with all preceding unsaved declarations intact.
    let needs_repair = original_tree.root_node().has_error();
    Ok(Some(CompletionSyntax {
        method_access,
        lexical_scopes: tree_lexical_scopes(&original_tree),
        receiver: text(&completed, table),
        prefix,
        line_start_offset: line_start_offset(source, offset),
        evaluation_line: position.line + 1,
        bindings: bindings(source, &original_tree, cursor_node, offset),
        probe_offset: statement(if needs_repair {
            identifier
        } else {
            cursor_node
        })
        .map(|node| node.start_byte()),
        probe_offsets: tree_probe_offsets(if needs_repair {
            &completed_tree
        } else {
            &original_tree
        }),
        runtime_source: needs_repair.then_some(completed),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callable_source_uses_parsed_method_parameters_and_preserves_comments() {
        for source in [
            "function t:run(a, ...) return a end",
            "function t:run(-- note\n) return self end",
        ] {
            let bindings = callable_bindings(source).unwrap();
            assert_eq!(bindings.len(), 1);
            assert!(bindings[0].expression.starts_with("function(self"));
            assert!(!parse(&format!("return {}", bindings[0].expression))
                .unwrap()
                .root_node()
                .has_error());
        }
    }

    fn at(source: &str, needle: &str, inside: usize) -> Position {
        let offset = source.find(needle).unwrap() + inside;
        utf16_position(source, offset)
    }

    #[test]
    fn saved_namespace_short_alias_uses_the_same_literal_address() {
        for call in ["namespace", "ns"] {
            let source = format!(
                "local tq=require('typeql')\nlocal ns=tq.{call}('demo')\nlocal x=ns.amount:abs()\n"
            );
            let syntax = hover(&source, at(&source, "abs", 1)).unwrap().unwrap();
            assert_eq!(syntax.role, HoverRole::Method);
            assert_eq!(syntax.receiver.as_deref(), Some("ns.amount"));
            assert!(matches!(
                saved_namespace_reference(&source, source.find("abs").unwrap(), "ns.amount"),
                Some(Reference::Namespace { namespace: Namespace::Global(namespace), members, qualification: None })
                    if namespace == "demo" && members == ["amount"]
            ));
        }
        let source="local tq=require('typeql')\nlocal ns=tq.ns('demo'):only{'amount'}\nlocal x=ns.amount\n";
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
        assert_eq!(filter.call.as_deref(), Some("rows:filter(rows.ok)"));
    }

    #[test]
    fn resolves_declarations_assign_fields_and_visible_bindings() {
        let source = r#"local rows = source.rows
local union = rows:assign {
  price = rows.amount + 1,
}
local selected = union.price
"#;
        let union = hover(source, at(source, "union =", 2)).unwrap().unwrap();
        assert_eq!(
            union.expression.as_deref(),
            Some("rows:assign {\n  price = rows.amount + 1,\n}")
        );
        assert_eq!(union.runtime_expression.as_deref(), Some("union"));
        assert_eq!(union.evaluation_line, 5);
        let price = hover(source, at(source, "price =", 2)).unwrap().unwrap();
        assert_eq!(price.role, HoverRole::MetricField);
        assert!(price.call.as_deref().unwrap().starts_with("rows:assign"));
        assert_eq!(price.receiver.as_deref(), Some("union"));
        assert_eq!(price.runtime_expression.as_deref(), Some("union"));
        assert_eq!(price.evaluation_line, 5);
        let selected = hover(source, at(source, "union.price", 8))
            .unwrap()
            .unwrap();
        assert_eq!(selected.bindings.len(), 2);
        assert_eq!(selected.bindings[1].name, "union");
    }

    #[test]
    fn constructor_hovers_read_the_completed_declaration() {
        let source =
            "local Item = p:dimension(\"Item\", tq.String)\np:metric(Item, \"label\", tq.String)\n";
        for token in ["dimension", "\"Item\""] {
            let syntax = hover(source, at(source, token, 1)).unwrap().unwrap();
            assert_eq!(syntax.runtime_expression.as_deref(), Some("Item"));
            assert_eq!(syntax.probe_offset, Some(source.find('\n').unwrap()));
        }
        for token in ["metric", "\"label\""] {
            let syntax = hover(source, at(source, token, 1)).unwrap().unwrap();
            assert_eq!(
                syntax.runtime_expression.as_deref(),
                Some("Item[\"label\"]")
            );
            assert_eq!(syntax.probe_offset, Some(source.len() - 1));
        }
        let source = "local f = function(user)\n  return user.name:upper()\nend\n";
        let syntax = hover(source, at(source, "upper", 1)).unwrap().unwrap();
        assert_eq!(syntax.probe_offset, source.find("return"));
        assert!(syntax.probe_offsets.contains(&syntax.probe_offset.unwrap()));
    }

    #[test]
    fn resolves_metric_fields_in_model_builders() {
        let source = r#"local goods = project:derive {
  metrics = {
    good_id = good.id,
  },
}
"#;
        let field = hover(source, at(source, "good_id", 3)).unwrap().unwrap();
        assert_eq!(field.role, HoverRole::MetricField);
        assert_eq!(field.receiver.as_deref(), Some("goods"));
        assert_eq!(field.runtime_expression.as_deref(), Some("goods"));
        assert_eq!(field.evaluation_line, 6);
        assert!(field.call.as_deref().unwrap().starts_with("project:derive"));
    }

    #[test]
    fn resolves_model_names_but_ignores_ordinary_strings() {
        let source = "local goods = project:derive {\n  name = \"SampleItems\",\n  doc = \"Description\",\n}\nlocal other = { name = \"Unrelated\" }\n";
        for token in ["SampleItems", "name ="] {
            let model = hover(source, at(source, token, 2)).unwrap().unwrap();
            assert_eq!(model.role, HoverRole::Identifier);
            assert_eq!(model.runtime_expression.as_deref(), Some("goods"));
            assert_eq!(model.evaluation_line, 5);
            assert!(model
                .expression
                .as_deref()
                .unwrap()
                .starts_with("project:derive"));
        }
        for token in ["Description", "Unrelated"] {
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
    fn module_probes_include_branches_without_claiming_uncalled_function_bodies() {
        let source = "if false then print('branch') end\nlocal function f() local n=1;return n end\nreturn function() print('body') end\n";
        let probes = module_probe_offsets(source).unwrap();
        assert!(probes.contains(&source.find("print('branch')").unwrap()));
        assert!(!probes.contains(&source.find("local n").unwrap()));
        assert!(!probes.contains(&source.find("print('body')").unwrap()));
        let all = probe_offsets(source).unwrap();
        assert!(probes.iter().all(|offset| all.contains(offset)));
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
            assert!(syntax.runtime_source.is_none());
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
}

/// Lexical block intervals used by the Lua runtime as well as editor analysis.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct LexicalScope {
    pub id: usize,
    pub parent: Option<usize>,
    pub start_line: usize,
    pub end_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

pub fn lexical_scopes(source: &str) -> Result<Vec<LexicalScope>, String> {
    Ok(tree_lexical_scopes(&parse(source)?))
}

/// Declaration-only navigation is available before the semantic owner starts.
pub fn lexical_definition(source: &str, position: Position) -> Result<Option<Range>, String> {
    let Some(context) = hover(source, position)? else {
        return Ok(None);
    };
    if context.role != HoverRole::Identifier {
        return Ok(None);
    }
    let Some(binding) = context
        .bindings
        .iter()
        .rev()
        .find(|b| b.name == context.identifier.name)
    else {
        let tree = parse(source)?;
        let offset = byte_offset(source, position)?;
        let Some(mut cursor) = identifier_at(tree.root_node(), source.len(), offset) else {
            return Ok(None);
        };
        loop {
            if let Some(parameters) = cursor.child_by_field_name("parameters") {
                if let Some(parameter) = named_children(parameters)
                    .into_iter()
                    .find(|n| text(source, *n) == context.identifier.name)
                {
                    return Ok(Some(range(source, parameter)));
                }
            }
            if matches!(cursor.kind(), "block" | "chunk") {
                let declaration = named_children(cursor)
                    .into_iter()
                    .rev()
                    .filter(|n| n.start_byte() < offset && n.kind() == "function_declaration")
                    .filter_map(|n| n.child_by_field_name("name"))
                    .find(|n| text(source, *n) == context.identifier.name);
                if let Some(name) = declaration {
                    return Ok(Some(range(source, name)));
                }
            }
            let Some(parent) = cursor.parent() else { break };
            cursor = parent;
        }
        return Ok(None);
    };
    let start = binding.declaration_start_offset.saturating_sub(1);
    let tree = parse(source)?;
    let Some(statement) = tree
        .root_node()
        .named_descendant_for_byte_range(start, start + 1)
    else {
        return Ok(None);
    };
    let mut node = statement;
    while node.kind() != "variable_declaration" {
        let Some(parent) = node.parent() else {
            return Ok(None);
        };
        node = parent;
    }
    let Some(assignment) = named_children(node)
        .into_iter()
        .find(|n| n.kind() == "assignment_statement")
    else {
        return Ok(None);
    };
    let Some((variables, _)) = assignment_parts(assignment) else {
        return Ok(None);
    };
    Ok(named_children(variables)
        .into_iter()
        .find(|n| text(source, *n) == binding.name)
        .map(|n| range(source, n)))
}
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
fn tree_lexical_scopes(tree: &Tree) -> Vec<LexicalScope> {
    fn walk(node: Node<'_>, parent: Option<usize>, scopes: &mut Vec<LexicalScope>) {
        let parent = if matches!(node.kind(), "chunk" | "block") {
            let id = scopes.len();
            scopes.push(LexicalScope {
                id,
                parent,
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
            });
            Some(id)
        } else {
            parent
        };
        for child in named_children(node) {
            walk(child, parent, scopes);
        }
    }
    let mut scopes = Vec::new();
    walk(tree.root_node(), None, &mut scopes);
    scopes
}

pub fn diagnostics(source: &str) -> Result<Vec<serde_json::Value>, String> {
    fn visit(node: Node<'_>, source: &str, items: &mut Vec<serde_json::Value>) {
        if node.is_error() || node.is_missing() {
            items.push(serde_json::json!({"range":range(source,node),"severity":1,"source":"TypeQL","message":if node.is_missing(){format!("Expected {}",node.kind())}else{"Invalid Lua syntax".into()}}));
        } else {
            for child in named_children(node) {
                visit(child, source, items);
            }
        }
    }
    let mut items = Vec::new();
    visit(parse(source)?.root_node(), source, &mut items);
    Ok(items)
}

#[cfg(test)]
mod cold_start_tests {
    use super::*;
    #[test]
    fn navigation_symbols_and_highlighting_do_not_need_a_model() {
        let source =
            "local value=1\nlocal function f(argument)\n  return argument + value\nend\nf(value)\n";
        let start = std::time::Instant::now();
        assert_eq!(
            lexical_definition(
                source,
                Position {
                    line: 4,
                    character: 4
                }
            )
            .unwrap()
            .unwrap()
            .start
            .line,
            0
        );
        assert_eq!(
            lexical_definition(
                source,
                Position {
                    line: 2,
                    character: 10
                }
            )
            .unwrap()
            .unwrap()
            .start
            .line,
            1
        );
        assert_eq!(
            lexical_definition(
                source,
                Position {
                    line: 4,
                    character: 0
                }
            )
            .unwrap()
            .unwrap()
            .start
            .line,
            1
        );
        assert!(document_symbols(source).unwrap().as_array().unwrap().len() >= 2);
        assert!(!semantic_tokens(source).unwrap()["data"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }
    #[test]
    #[ignore = "isolated timing check: make responsiveness-check"]
    fn large_document_tokens_are_linear_in_lines_and_keep_utf16_columns() {
        let source = (0..10000)
            .map(|i| format!("local x{i}='😀' -- строка\n"))
            .collect::<String>();
        let start = std::time::Instant::now();
        let tokens = semantic_tokens(&source).unwrap();
        assert!(tokens["data"].as_array().unwrap().len() > 100000);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
    }
}

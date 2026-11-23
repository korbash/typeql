//! Module effects and reusable code exports.
use tree_sitter::{Node, Parser};

#[path = "lua_bindings.rs"]
mod bindings;
use bindings::{fresh_export_table, lexical_identifier};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModulePolicy {
    pub imports: Vec<String>,
    /// Static require calls whose result is available to ordinary Lua code.
    #[serde(default)]
    pub value_imports: Vec<String>,
    pub conservative: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_conservative: Option<Vec<String>>,
}
/// Reasons that an exported constructor must execute instead of using memo.
/// This deliberately accepts fewer programs than ordinary module export reuse.
/// In particular, module-local state can be changed by another exported function.
pub fn constructor_policy(source: &str) -> ModulePolicy {
    policy(source, true)
}
fn constructor_effects(root: Node<'_>, source: &str, policy: &mut ModulePolicy) {
    let reasons = &mut policy.conservative;
    if policy
        .imports
        .iter()
        .any(|name| name.starts_with("typeql."))
    {
        reasons.push("runtime SDK access bypasses declared handles".into());
    }
    fn visit(node: Node<'_>, source: &str, reasons: &mut Vec<String>) {
        if node.kind() == "identifier" {
            let name = &source[node.byte_range()];
            let parent = node.parent();
            if name == "namespace"
                && parent.is_some_and(|parent| {
                    matches!(
                        parent.kind(),
                        "dot_index_expression" | "method_index_expression"
                    )
                })
            {
                reasons.push("reads mutable namespace state".into());
            }
            let key = parent.is_some_and(|parent| {
                matches!(
                    parent.kind(),
                    "variable_list" | "parameters" | "label_statement" | "goto_statement"
                ) || matches!(
                    parent.kind(),
                    "dot_index_expression"
                        | "method_index_expression"
                        | "function_declaration"
                        | "for_numeric_clause"
                ) && ["field", "method", "name"].into_iter().any(|field| {
                    parent
                        .child_by_field_name(field)
                        .is_some_and(|key| key.id() == node.id())
                }) || parent.kind() == "field"
                    && !source[parent.byte_range()].trim_start().starts_with('[')
                    && parent
                        .child_by_field_name("name")
                        .is_some_and(|key| key.id() == node.id())
            });
            if name == "debug" {
                reasons.push("mutable debug environment".into());
            }
            if !key
                && !matches!(
                    name,
                    "require"
                        | "assert"
                        | "error"
                        | "type"
                        | "tostring"
                        | "tonumber"
                        | "select"
                        | "pairs"
                        | "ipairs"
                        | "next"
                        | "pcall"
                        | "xpcall"
                        | "math"
                        | "string"
                        | "table"
                        | "utf8"
                        | "coroutine"
                        | "os"
                        | "io"
                        | "package"
                        | "print"
                        | "warn"
                        | "rawget"
                        | "rawset"
                        | "rawequal"
                        | "rawlen"
                        | "getmetatable"
                        | "setmetatable"
                        | "load"
                        | "loadfile"
                        | "dofile"
                        | "collectgarbage"
                        | "_VERSION"
                )
                && !lexical_identifier(node, name, source)
            {
                reasons.push(format!("untracked global read: {name}"));
            }
        }
        if node.kind() == "bracket_index_expression" {
            reasons.push("dynamic Lua member access".into());
        }
        if node.kind() == "assignment_statement"
            && node
                .parent()
                .is_none_or(|p| p.kind() != "variable_declaration")
        {
            reasons.push("assignment not proven local to the constructor".into());
        }
        if node.kind() == "identifier" && matches!(&source[node.byte_range()], "_G" | "_ENV") {
            reasons.push("mutable global environment".into());
        }
        if node.kind() == "function_call" {
            if let Some(name) = node.child_by_field_name("name") {
                let target = &source[name.byte_range()];
                let method = target.rsplit(['.', ':']).next().unwrap_or(target);
                if matches!(
                    method,
                    "getenv"
                        | "open"
                        | "lines"
                        | "read"
                        | "write"
                        | "input"
                        | "output"
                        | "execute"
                        | "popen"
                        | "time"
                        | "clock"
                        | "date"
                        | "random"
                        | "randomseed"
                        | "load"
                        | "loadfile"
                        | "dofile"
                        | "rawset"
                        | "setmetatable"
                        | "setfenv"
                        | "insert"
                        | "remove"
                        | "sort"
                ) {
                    reasons.push(format!("mutable or external call: {target}"));
                }
                if matches!(target, "pairs" | "ipairs" | "next") {
                    reasons.push("iteration over Lua state is not proven immutable".into());
                }
            }
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            visit(child, source, reasons);
        }
    }
    visit(root, source, reasons);
}
pub fn module_policy(source: &str) -> ModulePolicy {
    policy(source, false)
}
fn policy(source: &str, constructors: bool) -> ModulePolicy {
    let mut policy = ModulePolicy::default();
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_lua::LANGUAGE.into())
        .is_err()
    {
        policy.conservative.push("parser unavailable".into());
        return policy;
    }
    let Some(tree) = parser.parse(source, None) else {
        policy.conservative.push("parse failure".into());
        return policy;
    };
    if tree.root_node().has_error() {
        policy.conservative.push("invalid syntax".into());
    }
    fn visit(n: Node<'_>, source: &str, p: &mut ModulePolicy) {
        let text = &source[n.byte_range()];
        let mut parent = n.parent();
        let mut deferred = false;
        while let Some(ancestor) = parent {
            if matches!(
                ancestor.kind(),
                "function_definition" | "function_declaration"
            ) {
                deferred = true;
                break;
            }
            parent = ancestor.parent();
        }
        if !deferred
            && n.kind() == "assignment_statement"
            && n.parent()
                .is_none_or(|parent| parent.kind() != "variable_declaration")
        {
            p.conservative
                .push("module mutation outside a local declaration".into());
        }
        if !deferred
            && n.kind() == "function_declaration"
            && !text.trim_start().starts_with("local ")
            && !n
                .child_by_field_name("name")
                .is_some_and(|name| fresh_export_table(n, name, source))
        {
            p.conservative.push("global function declaration".into());
        }
        if n.kind() == "identifier" && text == "require" {
            let call = n.parent().filter(|n| n.kind() == "function_call");
            let imported = call
                .and_then(|call| call.child_by_field_name("arguments"))
                .and_then(|args| {
                    let mut cursor = args.walk();
                    let children = args.named_children(&mut cursor).collect::<Vec<_>>();
                    if children.len() != 1 || children[0].kind() != "string" {
                        return None;
                    }
                    let text = &source[children[0].byte_range()];
                    if text.len() > 1
                        && matches!(text.as_bytes()[0], b'\'' | b'"')
                        && !text.contains('\\')
                    {
                        Some(text[1..text.len() - 1].to_owned())
                    } else {
                        None
                    }
                });
            match imported {
                Some(name) => {
                    if !call.and_then(|call| call.parent()).is_some_and(|parent| matches!(parent.kind(), "chunk" | "block")) {
                        p.value_imports.push(name.clone());
                    }
                    p.imports.push(name);
                }
                None => p.conservative.push("dynamic or aliased require".into()),
            }
        }
        if n.kind() == "function_call" {
            if let Some(name) = n.child_by_field_name("name") {
                let target = &source[name.byte_range()];
                if matches!(
                    target,
                    "os.execute"
                        | "io.popen"
                        | "io.write"
                        | "dofile"
                        | "loadfile"
                        | "load"
                        | "rawset"
                        | "os.time"
                        | "os.clock"
                        | "os.date"
                        | "math.random"
                        | "math.randomseed"
                        | "io.read"
                        | "io.input"
                        | "io.output"
                ) || target.starts_with("debug.")
                {
                    p.conservative.push(format!("untracked effect: {target}"));
                }
                if !deferred
                    && (target == "io.open"
                        || !target.contains('.')
                            && !target.rsplit_once(':').is_some_and(|(_, method)| {
                                matches!(
                                    method,
                                    "dimension"
                                        | "metric"
                                        | "namespace"
                                        | "export"
                                )
                            })
                            && !matches!(
                                target,
                                "require"
                                    | "assert"
                                    | "type"
                                    | "pairs"
                                    | "ipairs"
                                    | "next"
                                    | "select"
                                    | "tostring"
                                    | "tonumber"
                                    | "pcall"
                                    | "xpcall"
                                    | "setmetatable"
                                    | "getmetatable"
                            ))
                {
                    p.conservative
                        .push(format!("untracked module call: {target}"));
                }
            }
        }
        let mut cursor = n.walk();
        for child in n.children(&mut cursor) {
            visit(child, source, p)
        }
    }
    visit(tree.root_node(), source, &mut policy);
    policy.conservative.sort();
    policy.conservative.dedup();
    if constructors {
        policy.module_conservative = Some(policy.conservative.clone());
    }
    if constructors && policy.conservative.is_empty() {
        constructor_effects(tree.root_node(), source, &mut policy);
    }
    policy.imports.sort();
    policy.imports.dedup();
    policy.value_imports.sort();
    policy.value_imports.dedup();
    policy.conservative.sort();
    policy.conservative.dedup();
    policy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_colon_names_do_not_exempt_calls_from_effect_tracking() {
        for name in [
            "metrics",
            "import_namespaces",
            "describe_namespaces",
            "derive",
            "catalog",
            "model",
            "materialize",
        ] {
            let source = format!("return receiver:{name}()");
            assert_eq!(
                module_policy(&source).conservative,
                [format!("untracked module call: receiver:{name}")]
            );
        }
        let source = "local tq=require('typeql');return tq.catalog{'a'}";
        assert!(module_policy(source).conservative.is_empty());
    }
    #[test]
    fn constructor_memo_does_not_hide_mutation_in_another_export_or_external_reads() {
        assert_eq!(
            constructor_policy("local other=require('other');return other").imports,
            ["other"]
        );
        for source in [
            "local tq=require('typeql');local M={};function M.declare(p) return p:dimension('Item',tq.Number) end;return M",
            "local tq=require('typeql');local helper=tq.Number;return function(p) return p:dimension('Item',helper) end",
        ] { assert!(constructor_policy(source).conservative.is_empty(), "{source}"); }
        for source in [
            "local counter=0;local M={};function M.tick() counter=counter+1 end;function M.declare(p) return p:dimension(tostring(counter)) end;return M",
            "return function(p) return p:dimension(os.getenv('NAME')) end",
            "local env=os;return function(p) return p:dimension(env.getenv('NAME')) end",
            "return function(p) return p:dimension(_G.name) end",
            "return function(p) return p:dimension(dynamic_name) end",
            "return function(p) return p:dimension(dynamic_name()) end",
            "return function(p, options) return p:dimension(options[dynamic_name]) end",
            "return function(p) for i=i,2 do p:dimension(tostring(i)) end end",
            "local function unrelated(dynamic_name) return dynamic_name end;return function(p) return p:dimension(dynamic_name) end",
            "return function(p) local f=io.open('model');return p:dimension(f:read('*a')) end",
            "return function(p) return p:namespace('base').Row.amount+1 end",
            "return function(p) local get=p.namespace;return get(p,'base').Row end",
            "return function(p,key) local get=p[key];return get(p,'base').Row end",
            "local ns=require('typeql.namespaces');return function(p) return ns.get(p,'base').Row end",
        ] { assert!(!constructor_policy(source).conservative.is_empty(), "{source}"); }
    }
    #[test]
    fn local_export_function_declarations_are_not_global_mutations() {
        for source in [
            "local M={};function M.declare(p) return p:dimension('Item') end;return M",
            "local M, other={},42;function M:declare(p) return p:dimension('Item') end;return M",
            "local M={};do function M.declare(p) return p:dimension('Item') end end;return M",
        ] {
            assert!(module_policy(source).conservative.is_empty(), "{source}");
        }
        for source in [
            "function M.declare(p) return p end;return M",
            "local M=require('child');function M.declare(p) return p end;return M",
            "local M={};do local M=require('child');function M.declare(p) return p end end;return M",
            "local M={};do local M;function M.declare(p) return p end end;return M",
            "local M={};M=require('child');function M.declare(p) return p end;return M",
            "local M={};do local function M() end;function M.declare(p) return p end end;return M",
            "local M={};for _,M in ipairs({require('child')}) do function M.declare(p) return p end end;return M",
        ] {
            assert!(!module_policy(source).conservative.is_empty(), "{source}");
        }
    }
}

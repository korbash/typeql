//! Semantic source identity shared by input observation and editor adapters.
//! Token boundaries are hashed too: `a b` must never alias `ab`. String tokens
//! retain all bytes, including long-string newlines and significant whitespace.
use sha2::{Digest, Sha256};
use tree_sitter::{Node, Parser};

#[derive(Clone, Debug)]
pub struct Tokens {
    pub hash: String,
    pub spans: Vec<(usize, usize)>,
}
impl Tokens {
    pub fn parse(source: &str) -> Option<Self> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_lua::LANGUAGE.into())
            .ok()?;
        let tree = parser.parse(source, None)?;
        if tree.root_node().has_error() {
            return None;
        }
        fn visit(node: Node<'_>, source: &str, hash: &mut Sha256, spans: &mut Vec<(usize, usize)>) {
            if matches!(node.kind(), "comment" | "hash_bang_line") {
                return;
            }
            if node.child_count() == 0 || node.kind() == "string" {
                let text = &source.as_bytes()[node.byte_range()];
                hash.update((node.kind().len() as u64).to_le_bytes());
                hash.update(node.kind());
                hash.update((text.len() as u64).to_le_bytes());
                hash.update(text);
                spans.push((node.start_byte(), node.end_byte()));
            } else {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    visit(child, source, hash, spans);
                }
            }
        }
        let mut hash = Sha256::new();
        hash.update(b"typeql-lua-tokens-v1");
        let mut spans = Vec::new();
        visit(tree.root_node(), source, &mut hash, &mut spans);
        Some(Self {
            hash: format!("{:x}", hash.finalize()),
            spans,
        })
    }
    /// Stable boundary between tokens, independent of comments and indentation.
    pub fn boundary(&self, byte: usize) -> usize {
        self.spans.partition_point(|(_, end)| *end <= byte)
    }
    pub fn map_byte(&self, next: &Self, byte: usize) -> usize {
        let i = self.spans.partition_point(|(_, end)| *end <= byte);
        match (self.spans.get(i), next.spans.get(i)) {
            (Some(&(start, end)), Some(&(new_start, new_end))) => {
                new_start
                    + byte
                        .saturating_sub(start)
                        .min((end - start).min(new_end - new_start))
            }
            _ => next.spans.last().map_or(0, |s| s.1),
        }
    }
}
pub fn fingerprint(source: &str) -> String {
    Tokens::parse(source)
        .map(|t| t.hash)
        .unwrap_or_else(|| format!("invalid:{:x}", Sha256::digest(source.as_bytes())))
}
pub fn equivalent(before: &str, after: &str) -> bool {
    match (Tokens::parse(before), Tokens::parse(after)) {
        (Some(a), Some(b)) => a.hash == b.hash,
        _ => false,
    }
}
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ModulePolicy {
    pub imports: Vec<String>,
    pub conservative: Vec<String>,
}
pub fn module_policy(source: &str) -> ModulePolicy {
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
                Some(name) => p.imports.push(name),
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
    policy.imports.sort();
    policy.imports.dedup();
    policy.conservative.sort();
    policy.conservative.dedup();
    policy
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modules_with_untracked_inputs_or_mutations_are_conservative() {
        for source in [
            "return os.time()",
            "return math.random()",
            "global=1;return global",
            "_G.value=1;return 1",
            "function exported() end;return exported",
            "local r=require;return r('child')",
            "local f=io.open('out','w');return true",
        ] {
            assert!(!module_policy(source).conservative.is_empty(), "{source}");
        }
        assert!(module_policy(
            "local tq=require('typeql');return function(p) return p:dimension('Model') end"
        )
        .conservative
        .is_empty());
    }
    #[test]
    fn trivia_is_ignored_but_literals_and_invalid_syntax_are_not() {
        let a = "local x='hello world'; return x";
        let b = "-- comment\nlocal  x = 'hello world' ; --[[ long comment ]]\nreturn x";
        assert!(equivalent(a, b));
        assert!(!equivalent(a, "local x='hello  world'; return x"));
        assert!(!equivalent("local x=", "local x= "));
        assert!(!equivalent("return a.b", "return ab"));
        assert!(!equivalent("return [[a b]]", "return [[a  b]]"));
        let old = Tokens::parse(a).unwrap();
        let new = Tokens::parse(b).unwrap();
        assert_eq!(&b[old.map_byte(&new, a.rfind('x').unwrap())..], "x");
    }
}

//! Semantic source identity shared by input observation and editor adapters.
//! Token boundaries are hashed too: `a b` must never alias `ab`. String tokens
//! retain all bytes, including long-string newlines and significant whitespace.
use sha2::{Digest, Sha256};
use tree_sitter::{Node, Parser};
static PARSE_WORK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn parse_work() -> u64 {
    PARSE_WORK.load(std::sync::atomic::Ordering::Relaxed)
}

#[path = "lua_recovery.rs"]
mod recovery;
pub use recovery::{syntax_errors, SyntaxError, SyntaxPosition, SyntaxRange};

#[derive(Clone, Debug)]
pub struct Tokens {
    pub hash: String,
    pub spans: Vec<(usize, usize)>,
    /// Adjacent line documentation, keyed by the following declaration line.
    pub documentation: std::collections::BTreeMap<usize, String>,
}
impl Tokens {
    pub fn parse(source: &str) -> Option<Self> {
        Self::parse_mode(source, false)
    }
    pub fn recovering(source: &str) -> Option<Self> {
        Self::parse_mode(source, true)
    }
    fn parse_mode(source: &str, tolerant: bool) -> Option<Self> {
        PARSE_WORK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_lua::LANGUAGE.into())
            .ok()?;
        let tree = parser.parse(source, None)?;
        if !tolerant && tree.root_node().has_error() {
            return None;
        }
        fn visit(node: Node<'_>, source: &str, hash: &mut Sha256, spans: &mut Vec<(usize, usize)>, comments: &mut std::collections::BTreeMap<usize, String>) {
            if node.kind() == "comment" {
                let text = &source[node.byte_range()];
                if let Some(doc) = text.strip_prefix("---").filter(|doc| !doc.contains('\n')) {
                    if source[..node.start_byte()].rsplit('\n').next().unwrap_or("").trim().is_empty() {
                        comments.insert(node.start_position().row + 1, doc.strip_prefix(' ').unwrap_or(doc).trim_end_matches('\r').into());
                    }
                }
            }
            if matches!(node.kind(), "comment" | "hash_bang_line") {
                return;
            }
            if node.child_count() == 0 || node.kind() == "string" {
                let text = &source.as_bytes()[node.byte_range()];
                if text.is_empty() {
                    return;
                }
                hash.update((node.kind().len() as u64).to_le_bytes());
                hash.update(node.kind());
                hash.update((text.len() as u64).to_le_bytes());
                hash.update(text);
                spans.push((node.start_byte(), node.end_byte()));
            } else {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    visit(child, source, hash, spans, comments);
                }
            }
        }
        let mut hash = Sha256::new();
        hash.update(b"typeql-lua-tokens-v1");
        let mut spans = Vec::new();
        let mut comments = std::collections::BTreeMap::new();
        visit(tree.root_node(), source, &mut hash, &mut spans, &mut comments);
        let mut documentation = std::collections::BTreeMap::new();
        let mut block = Vec::new();
        let mut previous = 0;
        for (line, text) in &comments {
            if *line != previous + 1 { block.clear(); }
            block.push(text.as_str());
            if !comments.contains_key(&(line + 1)) {
                documentation.insert(line + 1, block.join("\n"));
            }
            previous = *line;
        }
        // Lua can report a multiline assignment at its closing expression.
        // Both boundaries address the same saved declaration, never a local
        // value or a different statement elsewhere in the file.
        fn declarations(node: Node<'_>, adjacent: &std::collections::BTreeMap<usize, String>, output: &mut std::collections::BTreeMap<usize, String>) {
            if (node.kind() == "field" || node.parent().is_some_and(|p| matches!(p.kind(), "chunk" | "block")))
                && !matches!(node.kind(), "comment" | "hash_bang_line") {
                if let Some(doc) = adjacent.get(&(node.start_position().row + 1)) {
                    output.insert(node.start_position().row + 1, doc.clone());
                    output.insert(node.end_position().row + 1, doc.clone());
                }
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) { declarations(child, adjacent, output); }
        }
        let mut declarations_docs = std::collections::BTreeMap::new();
        declarations(tree.root_node(), &documentation, &mut declarations_docs);
        Some(Self {
            hash: format!("{:x}", hash.finalize()),
            spans,
            documentation: declarations_docs,
        })
    }
    /// Stable boundary between tokens, independent of comments and indentation.
    pub fn boundary(&self, byte: usize) -> usize {
        self.spans.partition_point(|(_, end)| *end <= byte)
    }
    pub fn map_byte(&self, next: &Self, byte: usize) -> usize {
        self.map_boundary(next, byte, false)
    }
    /// Exclusive range ends stay attached to the preceding token.
    pub fn map_end_byte(&self, next: &Self, byte: usize) -> usize {
        self.map_boundary(next, byte, true)
    }
    fn map_boundary(&self, next: &Self, byte: usize, end_boundary: bool) -> usize {
        let i = self.spans.partition_point(|(_, end)| {
            if end_boundary {
                *end < byte
            } else {
                *end <= byte
            }
        });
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
        .unwrap_or_else(|| invalid_fingerprint(source))
}
pub fn invalid_fingerprint(source: &str) -> String {
    format!("invalid:{:x}", Sha256::digest(source.as_bytes()))
}
/// Canonical wire spelling of a file namespace with an explicit suffix.
pub fn named_file_namespace(base: &str, suffix: &str) -> String {
    format!("file-named:{}", serde_json::json!([base, suffix]))
}
pub fn equivalent(before: &str, after: &str) -> bool {
    match (Tokens::parse(before), Tokens::parse(after)) {
        (Some(a), Some(b)) => a.hash == b.hash,
        _ => false,
    }
}
#[path = "lua_module_policy.rs"]
mod policy;
pub use policy::{constructor_policy, module_policy, ModulePolicy};
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn documentation_is_adjacent_contiguous_and_lexical() {
        let source = "--- Привет 🐾\n--- second line\nns.first=value\n--- separated\n\nns.second=value\nlocal text=[[\n--- string content\n]]\nns.third=value\nns.fourth=value -- trailing\n--- final\nns.fifth=value\n";
        let tokens = Tokens::parse(source).unwrap();
        assert_eq!(tokens.documentation.get(&3).map(String::as_str), Some("Привет 🐾\nsecond line"));
        assert!(!tokens.documentation.contains_key(&6));
        assert!(!tokens.documentation.contains_key(&10));
        assert_eq!(tokens.documentation.get(&13).map(String::as_str), Some("final"));
        assert!(equivalent(source, &source.replace("Привет 🐾", "changed")));
        let multiline = Tokens::parse("--- Multiline\nns.value=tq.metric(\n Row,\n String\n)\n").unwrap();
        assert_eq!(multiline.documentation.get(&2).map(String::as_str), Some("Multiline"));
        assert_eq!(multiline.documentation.get(&5).map(String::as_str), Some("Multiline"));
    }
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
        assert!(equivalent("", "-- trivia\n"));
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
        let old = Tokens::parse("local x=1\nreturn x").unwrap();
        let next = Tokens::parse("-- heading\nlocal x = 1\nreturn x").unwrap();
        assert_eq!(old.map_end_byte(&next, 9), 22);
    }
}

/// A token edit, with byte ranges in both versions. Trivia has no edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenEdit {
    pub before: std::ops::Range<usize>,
    pub after: std::ops::Range<usize>,
}
/// Compare token streams with a bounded Myers diff. Small edits cost O(ND),
/// independent edits stay independent, and a large rewrite falls back to one
/// conservative range instead of spending quadratic time in the editor.
pub fn token_edits(before: &str, after: &str) -> Option<Vec<TokenEdit>> {
    token_diff(before, after, false)
}
pub fn token_edits_recover(before: &str, after: &str) -> Option<Vec<TokenEdit>> {
    token_diff(before, after, true)
}
fn token_diff(before: &str, after: &str, tolerant: bool) -> Option<Vec<TokenEdit>> {
    let a = Tokens::parse_mode(before, tolerant)?;
    let b = Tokens::parse_mode(after, tolerant)?;
    if a.hash == b.hash {
        return Some(Vec::new());
    }
    let eq = |i: usize, j: usize| {
        before[a.spans[i].0..a.spans[i].1] == after[b.spans[j].0..b.spans[j].1]
    };
    let mut prefix = 0;
    while prefix < a.spans.len().min(b.spans.len()) && eq(prefix, prefix) {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.spans.len().min(b.spans.len()) - prefix
        && eq(a.spans.len() - 1 - suffix, b.spans.len() - 1 - suffix)
    {
        suffix += 1;
    }
    let n = a.spans.len() - prefix - suffix;
    let m = b.spans.len() - prefix - suffix;
    let limit = (n + m).min(128);
    let offset = limit as isize + 1;
    let mut frontier = vec![0isize; 2 * limit + 3];
    let mut trace = Vec::new();
    let mut distance = None;
    'search: for d in 0..=limit {
        trace.push(frontier.clone());
        for k in (-(d as isize)..=d as isize).step_by(2) {
            let p = (offset + k) as usize;
            let mut x =
                if k == -(d as isize) || k != d as isize && frontier[p - 1] < frontier[p + 1] {
                    frontier[p + 1]
                } else {
                    frontier[p - 1] + 1
                };
            let mut y = x - k;
            while x < n as isize && y < m as isize && eq(prefix + x as usize, prefix + y as usize) {
                x += 1;
                y += 1;
            }
            frontier[p] = x;
            if x == n as isize && y == m as isize {
                distance = Some(d);
                break 'search;
            }
        }
    }
    let mut pairs = (0..prefix).map(|i| (i, i)).collect::<Vec<_>>();
    if let Some(distance) = distance {
        let (mut x, mut y) = (n as isize, m as isize);
        let mut tail = Vec::new();
        for d in (0..=distance).rev() {
            let k = x - y;
            let v = &trace[d];
            let p = (offset + k) as usize;
            let previous_k = if k == -(d as isize) || k != d as isize && v[p - 1] < v[p + 1] {
                k + 1
            } else {
                k - 1
            };
            let previous_x = v[(offset + previous_k) as usize];
            let previous_y = previous_x - previous_k;
            while x > previous_x && y > previous_y {
                x -= 1;
                y -= 1;
                tail.push((prefix + x as usize, prefix + y as usize));
            }
            if d > 0 {
                x = previous_x;
                y = previous_y;
            }
        }
        tail.reverse();
        pairs.extend(tail);
    }
    pairs.extend((0..suffix).map(|i| (a.spans.len() - suffix + i, b.spans.len() - suffix + i)));
    pairs.push((a.spans.len(), b.spans.len()));
    let bytes = |spans: &[(usize, usize)], start: usize, end: usize, len: usize| {
        let from = spans.get(start).map_or(len, |s| s.0);
        let to = if start == end { from } else { spans[end - 1].1 };
        from..to
    };
    let (mut i, mut j) = (0, 0);
    let mut edits = Vec::new();
    for (x, y) in pairs {
        if x > i || y > j {
            edits.push(TokenEdit {
                before: bytes(&a.spans, i, x, before.len()),
                after: bytes(&b.spans, j, y, after.len()),
            });
        }
        i = x + 1;
        j = y + 1;
    }
    if edits.is_empty() {
        edits.push(TokenEdit {
            before: 0..before.len(),
            after: 0..after.len(),
        });
    }
    Some(edits)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub name: Option<String>,
    pub start: usize,
    pub end: usize,
    pub first_line: usize,
    pub last_line: usize,
}
/// Candidate declaration boundaries. The runtime associates the statement
/// which actually produced a model with its stable model ID in redb.
pub fn statements(source: &str) -> Option<Vec<Statement>> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_lua::LANGUAGE.into())
        .ok()?;
    let tree = parser.parse(source, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    fn visit(node: Node<'_>, source: &str, output: &mut Vec<Statement>) {
        let field = node.kind() == "field";
        if field
            || (node
                .parent()
                .is_some_and(|p| matches!(p.kind(), "chunk" | "block"))
                && !matches!(
                    node.kind(),
                    "comment" | "hash_bang_line" | "return_statement"
                ))
        {
            output.push(Statement {
                name: if field {
                    node.child_by_field_name("name")
                        .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                        .map(|s| s.trim_matches(['\'', '"']).to_owned())
                } else {
                    None
                },
                start: node.start_byte(),
                end: node.end_byte(),
                first_line: node.start_position().row + 1,
                last_line: node.end_position().row + 1,
            });
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            visit(child, source, output);
        }
    }
    let mut output = Vec::new();
    visit(tree.root_node(), source, &mut output);
    Some(output)
}

#[cfg(test)]
mod edit_tests {
    use super::*;
    #[test]
    fn token_diff_keeps_independent_changes_separate_and_ignores_trivia() {
        let before = "local a=1\nlocal b=2\nlocal c=3\nreturn a+b+c";
        let after = "-- shifted\nlocal a=9\nlocal b = 2\nlocal c=7\nreturn a+b+c";
        let edits = token_edits(before, after).unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(&before[edits[0].before.clone()], "1");
        assert_eq!(&after[edits[0].after.clone()], "9");
        assert_eq!(&before[edits[1].before.clone()], "3");
        assert!(token_edits(before, &format!("-- hello\n{before}"))
            .unwrap()
            .is_empty());
        assert!(token_edits(before, "local a=").is_none());
    }
    #[test]
    fn token_diff_handles_insertions_deletions_empty_streams_and_large_rewrites() {
        for (a, b) in [
            ("", "local x=1"),
            ("return 1", ""),
            ("local a=1;return a", "local a=1;local b=2;return a"),
            ("return 1+2", "return 2"),
        ] {
            let edits = token_edits(a, b).unwrap();
            assert!(!edits.is_empty(), "{a} -> {b}");
            for e in edits {
                assert!(e.before.end <= a.len() && e.after.end <= b.len());
            }
        }
        let a = (0..200)
            .map(|i| format!("local x{i}={i}\n"))
            .collect::<String>();
        let b = (0..200)
            .map(|i| format!("local y{i}={}\n", i + 1000))
            .collect::<String>();
        assert!(!token_edits(&a, &b).unwrap().is_empty());
    }
}

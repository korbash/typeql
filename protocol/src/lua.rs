//! Semantic source identity shared by input observation and editor adapters.
//! Token boundaries are hashed too: `a b` must never alias `ab`. String tokens
//! retain all bytes, including long-string newlines and significant whitespace.
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
use tree_sitter::{Node, Parser};

/// Parse work of one owner (a model), counted on every thread that enters its
/// scope. Parses outside any scope belong to no owner and are not counted.
#[derive(Clone, Debug, Default)]
pub struct ParseWork(Arc<ParseCounts>);

#[derive(Debug, Default)]
struct ParseCounts {
    token_requests: AtomicU64,
    parser_runs: AtomicU64,
    view_requests: AtomicU64,
}

thread_local! {
    static CURRENT_PARSE_WORK: RefCell<Option<ParseWork>> = const { RefCell::new(None) };
}

impl ParseWork {
    pub(crate) fn current() -> Option<Self> {
        CURRENT_PARSE_WORK.with(|current| current.borrow().clone())
    }

    /// Historical total of token and returned-view requests, including memo hits.
    pub fn count(&self) -> u64 {
        self.token_requests() + self.0.view_requests.load(Ordering::Relaxed)
    }
    pub fn token_requests(&self) -> u64 {
        self.0.token_requests.load(Ordering::Relaxed)
    }
    /// Tree-sitter runs for tokens, charged to the owner filling the memo.
    pub fn parser_runs(&self) -> u64 {
        self.0.parser_runs.load(Ordering::Relaxed)
    }
    /// Attribute parses on this thread to this owner until the scope drops;
    /// the previous owner is restored afterwards.
    pub fn enter(&self) -> ParseWorkScope {
        let previous = CURRENT_PARSE_WORK.with(|current| current.replace(Some(self.clone())));
        ParseWorkScope {
            previous,
            _thread: std::marker::PhantomData,
        }
    }
    fn record(counter: impl FnOnce(&ParseCounts) -> &AtomicU64) {
        CURRENT_PARSE_WORK.with(|current| {
            if let Some(work) = current.borrow().as_ref() {
                counter(&work.0).fetch_add(1, Ordering::Relaxed);
            }
        });
    }
}

/// Restores the previously entered owner; bound to the thread that entered.
#[must_use]
pub struct ParseWorkScope {
    previous: Option<ParseWork>,
    _thread: std::marker::PhantomData<*const ()>,
}

impl Drop for ParseWorkScope {
    fn drop(&mut self) {
        let previous = self.previous.take();
        CURRENT_PARSE_WORK.with(|current| *current.borrow_mut() = previous);
    }
}

#[path = "lua_memo.rs"]
pub mod memo;
use memo::Memo;
#[path = "lua_recovery.rs"]
mod recovery;
pub use recovery::{syntax_errors, SyntaxError, SyntaxPosition, SyntaxRange};

fn has_invalid_identifier(source: &str, node: Node<'_>) -> bool {
    if recovery::invalid_identifier(source, node) {
        return true;
    }
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|child| has_invalid_identifier(source, child));
    found
}

#[derive(Clone, Debug)]
pub struct Tokens {
    pub hash: String,
    pub spans: Vec<(usize, usize)>,
    /// Adjacent line documentation, keyed by the following declaration line.
    pub documentation: std::collections::BTreeMap<usize, String>,
}
impl Tokens {
    /// A token's position within the saved Lua syntax survives whitespace and
    /// comment edits, including edits made while a factory closure stays live.
    pub fn token_at_start(&self, byte: usize) -> Option<usize> {
        self.spans
            .binary_search_by_key(&byte, |&(start, _)| start)
            .ok()
    }

    pub fn parse(source: &str) -> Option<Self> {
        Self::parse_mode(source, false)
    }
    pub fn recovering(source: &str) -> Option<Self> {
        Self::parse_mode(source, true)
    }
    fn parse_mode(source: &str, tolerant: bool) -> Option<Self> {
        static STRICT: Memo<Option<Tokens>> = Memo::new();
        static TOLERANT: Memo<Option<Tokens>> = Memo::new();
        ParseWork::record(|work| &work.token_requests);
        if tolerant { &TOLERANT } else { &STRICT }
            .get(source, || Self::analyze(source, tolerant))
    }
    fn analyze(source: &str, tolerant: bool) -> Option<Self> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_lua::LANGUAGE.into())
            .ok()?;
        ParseWork::record(|work| &work.parser_runs);
        let tree = parser.parse(source, None)?;
        if !tolerant
            && (tree.root_node().has_error() || has_invalid_identifier(source, tree.root_node()))
        {
            return None;
        }
        fn visit(
            node: Node<'_>,
            source: &str,
            hash: &mut Sha256,
            spans: &mut Vec<(usize, usize)>,
            comments: &mut std::collections::BTreeMap<usize, String>,
        ) {
            if node.kind() == "comment" {
                let text = &source[node.byte_range()];
                if let Some(doc) = text.strip_prefix("---").filter(|doc| !doc.contains('\n')) {
                    if source[..node.start_byte()]
                        .rsplit('\n')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .is_empty()
                    {
                        comments.insert(
                            node.start_position().row + 1,
                            doc.strip_prefix(' ')
                                .unwrap_or(doc)
                                .trim_end_matches('\r')
                                .into(),
                        );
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
        visit(
            tree.root_node(),
            source,
            &mut hash,
            &mut spans,
            &mut comments,
        );
        let mut documentation = std::collections::BTreeMap::new();
        let mut block = Vec::new();
        let mut previous = 0;
        for (line, text) in &comments {
            if *line != previous + 1 {
                block.clear();
            }
            block.push(text.as_str());
            if !comments.contains_key(&(line + 1)) {
                documentation.insert(line + 1, block.join("\n"));
            }
            previous = *line;
        }
        // Lua can report a multiline assignment at its closing expression.
        // Both boundaries address the same saved declaration, never a local
        // value or a different statement elsewhere in the file.
        fn declarations(
            node: Node<'_>,
            adjacent: &std::collections::BTreeMap<usize, String>,
            output: &mut std::collections::BTreeMap<usize, String>,
        ) {
            if (node.kind() == "field"
                || node
                    .parent()
                    .is_some_and(|p| matches!(p.kind(), "chunk" | "block")))
                && !matches!(node.kind(), "comment" | "hash_bang_line")
            {
                if let Some(doc) = adjacent.get(&(node.start_position().row + 1)) {
                    output.insert(node.start_position().row + 1, doc.clone());
                    output.insert(node.end_position().row + 1, doc.clone());
                }
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                declarations(child, adjacent, output);
            }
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
}
pub fn fingerprint(source: &str) -> String {
    Tokens::parse(source)
        .map(|t| t.hash)
        .unwrap_or_else(|| invalid_fingerprint(source))
}
pub fn invalid_fingerprint(source: &str) -> String {
    format!("invalid:{:x}", Sha256::digest(source.as_bytes()))
}
/// A saved module follows its full relative file path. Escape literal dots
/// and percent signs so a dotted filename cannot alias a nested source.
pub fn saved_module_name(path: &str) -> String {
    path.strip_suffix(".lua").unwrap_or(path)
        .replace('%', "%25").replace('.', "%2E").replace('/', ".")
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
pub use policy::{constructor_policy, module_paths, module_policy, ModulePolicy};
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn documentation_is_adjacent_contiguous_and_lexical() {
        let source = "--- Привет 🐾\n--- second line\nns.first=value\n--- separated\n\nns.second=value\nlocal text=[[\n--- string content\n]]\nns.third=value\nns.fourth=value -- trailing\n--- final\nns.fifth=value\n";
        let tokens = Tokens::parse(source).unwrap();
        assert_eq!(
            tokens.documentation.get(&3).map(String::as_str),
            Some("Привет 🐾\nsecond line")
        );
        assert!(!tokens.documentation.contains_key(&6));
        assert!(!tokens.documentation.contains_key(&10));
        assert_eq!(
            tokens.documentation.get(&13).map(String::as_str),
            Some("final")
        );
        assert!(equivalent(source, &source.replace("Привет 🐾", "changed")));
        let multiline =
            Tokens::parse("--- Multiline\nns.value=tq.metric(\n Row,\n String\n)\n").unwrap();
        assert_eq!(
            multiline.documentation.get(&2).map(String::as_str),
            Some("Multiline")
        );
        assert_eq!(
            multiline.documentation.get(&5).map(String::as_str),
            Some("Multiline")
        );
    }
    #[test]
    fn modules_with_untracked_inputs_or_mutations_are_conservative() {
        for source in [
            "return os.time()",
            "return math.random()",
            "global=1;return global",
            "_G.value=1;return 1",
            "function exported() end;return exported",
            "local r=dynamic;return r('child')",
            "local f=io.open('out','w');return true",
        ] {
            assert!(!module_policy(source).conservative.is_empty(), "{source}");
        }
        assert!(module_policy(
            "return function(p) return p:dimension('Model') end"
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
    }
}

/// A positional edit with UTF-8 boundaries in both versions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenEdit {
    pub before: std::ops::Range<usize>,
    pub after: std::ops::Range<usize>,
}
/// Align tokens with a bounded Myers diff, then map changes between aligned
/// tokens, including trivia. Source identity is still determined by the token
/// hash. Large rewrites use the common tokens at either end as anchors.
pub fn token_edits_recover(before: &str, after: &str) -> Option<Vec<TokenEdit>> {
    let a = Tokens::parse_mode(before, true)?;
    let b = Tokens::parse_mode(after, true)?;
    Some(a.position_edits(&b, before, after))
}

impl Tokens {
    pub fn position_edits(&self, next: &Self, before: &str, after: &str) -> Vec<TokenEdit> {
        let pairs = matching_tokens(self, next, before, after);
        let mut edits = Vec::new();
        let mut start = (0, 0);
        let mut token = (0, 0);
        for (i, j) in pairs
            .into_iter()
            .chain([(self.spans.len(), next.spans.len())])
        {
            let a = self
                .spans
                .get(i)
                .copied()
                .unwrap_or((before.len(), before.len()));
            let b = next
                .spans
                .get(j)
                .copied()
                .unwrap_or((after.len(), after.len()));
            let replaced_a = &self.spans[token.0..i];
            let replaced_b = &next.spans[token.1..j];
            let prefix = replaced_a.first().map_or(a.0, |s| s.0) - start.0;
            let suffix = a.0 - replaced_a.last().map_or(start.0, |s| s.1);
            let prefix = prefix.min(replaced_b.first().map_or(b.0, |s| s.0) - start.1);
            let suffix = suffix.min(b.0 - replaced_b.last().map_or(start.1, |s| s.1));
            if let Some(edit) =
                position_edit(before, start.0..a.0, after, start.1..b.0, prefix, suffix)
            {
                edits.push(edit);
            }
            start = (a.1, b.1);
            token = (i + 1, j + 1);
        }
        edits
    }
}

fn position_edit(
    before: &str,
    mut a: std::ops::Range<usize>,
    after: &str,
    mut b: std::ops::Range<usize>,
    prefix: usize,
    suffix: usize,
) -> Option<TokenEdit> {
    // Keep replacements whole when the changed text is inside a token.
    // The start and end of that token must map to the new token boundaries.
    let first = &before.as_bytes()[a.clone()];
    let second = &after.as_bytes()[b.clone()];
    if first == second {
        return None;
    }
    let prefix = first
        .iter()
        .zip(second)
        .take(prefix)
        .take_while(|(x, y)| x == y)
        .count();
    let prefix = before.floor_char_boundary(a.start + prefix) - a.start;
    a.start += prefix;
    b.start += prefix;
    let suffix = first[prefix..]
        .iter()
        .rev()
        .zip(second[prefix..].iter().rev())
        .take(suffix)
        .take_while(|(x, y)| x == y)
        .count();
    let suffix = a.end - before.ceil_char_boundary(a.end - suffix);
    a.end -= suffix;
    b.end -= suffix;
    Some(TokenEdit {
        before: a,
        after: b,
    })
}

fn matching_tokens(a: &Tokens, b: &Tokens, before: &str, after: &str) -> Vec<(usize, usize)> {
    let before = before.as_bytes();
    let after = after.as_bytes();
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
    pairs
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub name: Option<String>,
    pub start: usize,
    pub end: usize,
    pub first_line: usize,
    pub last_line: usize,
}

/// A saved file's top-level return, excluding returns inside functions and
/// text in strings/comments. This is diagnostic position data only.
pub fn returned_view_line(source: &str) -> Option<usize> {
    static MEMO: Memo<Option<usize>> = Memo::new();
    ParseWork::record(|work| &work.view_requests);
    MEMO.get(source, || view_line(source))
}
fn view_line(source: &str) -> Option<usize> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_lua::LANGUAGE.into())
        .ok()?;
    let tree = parser.parse(source, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut cursor = tree.root_node().walk();
    let line = tree
        .root_node()
        .named_children(&mut cursor)
        .find(|node| node.kind() == "return_statement")
        .map(|node| node.start_position().row + 1);
    line
}

#[test]
fn returned_view_positions_ignore_nested_returns_and_saved_trivia() {
    let source = "-- return wrong\nlocal f=function() return 'return wrong' end\n\nreturn\n f()\n";
    assert_eq!(returned_view_line(source), Some(4));
    assert_eq!(returned_view_line("local f=function() return 1 end"), None);
    assert_eq!(returned_view_line("local x ="), None);
}
/// Candidate declaration boundaries. The runtime associates the statement
/// which actually produced a model with its stable model ID in redb.
pub fn statements(source: &str) -> Option<Vec<Statement>> {
    static MEMO: Memo<Option<Vec<Statement>>> = Memo::new();
    MEMO.get(source, || parse_statements(source))
}
fn parse_statements(source: &str) -> Option<Vec<Statement>> {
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
    fn token_diff_keeps_independent_changes_and_tracks_trivia() {
        let before = "local a=1\nlocal b=2\nlocal c=3\nreturn a+b+c";
        let after = "-- shifted\nlocal a=9\nlocal b = 2\nlocal c=7\nreturn a+b+c";
        let edits = token_edits_recover(before, after).unwrap();
        let replacements: Vec<_> = edits
            .iter()
            .filter(|edit| !edit.before.is_empty())
            .map(|edit| (&before[edit.before.clone()], &after[edit.after.clone()]))
            .collect();
        assert_eq!(replacements, [("1", "9"), ("3", "7")]);
        let prefixed = format!("-- привет\n{before}");
        let edits = token_edits_recover(before, &prefixed).unwrap();
        assert_eq!(
            edits,
            [TokenEdit {
                before: 0..0,
                after: 0.."-- привет\n".len()
            }]
        );
        assert!(equivalent(before, &prefixed));
        assert!(!token_edits_recover(before, "local a=").unwrap().is_empty());
    }
    #[test]
    fn token_diff_handles_insertions_deletions_empty_streams_and_large_rewrites() {
        for (a, b) in [
            ("", "local x=1"),
            ("return 1", ""),
            ("local a=1;return a", "local a=1;local b=2;return a"),
            ("return 1+2", "return 2"),
        ] {
            let edits = token_edits_recover(a, b).unwrap();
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
        assert!(!token_edits_recover(&a, &b).unwrap().is_empty());
    }
}

#[cfg(test)]
mod parse_work_tests {
    use super::*;
    #[test]
    fn parse_work_counts_only_the_entered_owner_on_its_thread() {
        let model = ParseWork::default();
        let other = ParseWork::default();
        Tokens::parse("return 1").unwrap();
        assert_eq!(model.count(), 0);
        {
            let _model = model.enter();
            Tokens::parse("return 1").unwrap();
            {
                let _other = other.enter();
                Tokens::recovering("return (").unwrap();
            }
            token_edits_recover("return 1", "return 2").unwrap();
            let unscoped = std::thread::spawn(|| Tokens::parse("return 3").is_some());
            assert!(unscoped.join().unwrap());
        }
        Tokens::parse("return 4").unwrap();
        assert_eq!((model.count(), other.count()), (3, 1));
    }
}

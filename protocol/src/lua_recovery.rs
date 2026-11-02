//! Conservative statement recovery. Execution uses complete last-good operators;
//! the original source and error ranges remain the editor's source of truth.
use super::{token_edits_recover, Tokens};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use tree_sitter::{Node, Parser};
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Recovery {
    pub runtime_source: Option<String>,
    pub errors: Vec<SyntaxError>,
    pub localized: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyntaxError {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub message: String,
    pub operator: Option<Range<usize>>,
    pub previous: Option<Range<usize>>,
}
fn parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_lua::LANGUAGE.into())
        .expect("Lua grammar");
    parser
}
fn errors(node: Node<'_>, result: &mut Vec<SyntaxError>) {
    if node.is_error() || node.is_missing() {
        result.push(SyntaxError {
            start: node.start_byte(),
            end: node.end_byte(),
            line: node.start_position().row + 1,
            message: if node.is_missing() {
                format!("Expected {}", node.kind())
            } else {
                "Invalid Lua syntax".into()
            },
            operator: None,
            previous: None,
        });
        if node.is_error() {
            return;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.has_error() || child.is_error() || child.is_missing() {
            errors(child, result);
        }
    }
}
fn operators(node: Node<'_>, out: &mut Vec<Range<usize>>) {
    if node
        .parent()
        .is_some_and(|p| matches!(p.kind(), "chunk" | "block"))
        && !matches!(node.kind(), "comment" | "hash_bang_line" | "ERROR")
    {
        out.push(node.byte_range());
    }
    // A broken function is replaced as a whole, never patched inside its body.
    if matches!(node.kind(), "function_definition" | "function_declaration") {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        operators(child, out);
    }
}
/// `previous` is the last executable text, possibly recovered from an earlier
/// edit. A failed recovery never overwrites that text.
pub fn recover(previous: Option<&str>, source: &str) -> Recovery {
    let tree = parser().parse(source, None).expect("Lua parser");
    if !tree.root_node().has_error() {
        return Recovery {
            runtime_source: Some(source.into()),
            localized: true,
            errors: vec![],
        };
    }
    let mut result = Recovery::default();
    errors(tree.root_node(), &mut result.errors);
    // Missing block delimiters and unterminated long strings/comments cannot
    // establish reliable statement boundaries, even if recovery invents one.
    if result.errors.iter().any(|e| e.message == "Expected end")
        || unterminated_long(source)
        || unclosed_block(source)
    {
        return result;
    }
    let Some(previous) = previous.filter(|s| Tokens::parse(s).is_some()) else {
        return result;
    };
    let old_tree = parser().parse(previous, None).unwrap();
    let mut old = Vec::new();
    operators(old_tree.root_node(), &mut old);
    let Some(edits) = token_edits_recover(previous, source) else {
        return result;
    };
    let map = |byte: usize, end: bool| {
        let mut delta = 0isize;
        for e in &edits {
            if byte < e.before.start {
                break;
            }
            if byte <= e.before.end {
                return if byte == e.before.start && !end {
                    e.after.start
                } else if byte == e.before.end || end {
                    e.after.end
                } else {
                    e.after.start
                };
            }
            delta += e.after.len() as isize - e.before.len() as isize;
        }
        byte.saturating_add_signed(delta)
    };
    let broken = old
        .iter()
        .filter_map(|r| {
            let mapped = map(r.start, false)..map(r.end, true);
            source
                .get(mapped.clone())
                .filter(|s| Tokens::parse(s).is_none())
                .map(|_| (mapped, r.clone()))
        })
        .collect::<Vec<_>>();
    let mut replacements = Vec::<(Range<usize>, Option<Range<usize>>)>::new();
    for error in &mut result.errors {
        let inserted = edits
            .iter()
            .filter(|e| {
                if !e.before.is_empty() {
                    return false;
                }
                let text = &source[e.after.clone()];
                let tree = parser().parse(text, None).unwrap();
                tree.root_node().has_error()
                    && tree.root_node().named_child_count() == 1
                    && (e.after.start <= error.start && error.end <= e.after.end
                        || e.after.end <= error.start
                            && !source[e.after.end..error.start]
                                .trim_start_matches(char::is_whitespace)
                                .contains('\n'))
            })
            .collect::<Vec<_>>();
        if inserted.len() == 1 {
            error.operator = Some(inserted[0].after.clone());
            replacements.push((inserted[0].after.clone(), None));
            continue;
        }
        let mut candidates = old
            .iter()
            .filter_map(|r| {
                let mapped = map(r.start, false)..map(r.end, true);
                (mapped.start <= error.start && error.end <= mapped.end)
                    .then_some((mapped, r.clone()))
            })
            .collect::<Vec<_>>();
        // A dangling member access can consume the next statement's first
        // identifier. The old statement boundaries disambiguate this recovery:
        // replace the independently invalid operator, not the following one.
        if candidates.iter().all(|(r, _)| {
            source
                .get(r.clone())
                .is_some_and(|s| Tokens::parse(s).is_some())
        }) {
            let adjacent = broken
                .iter()
                .filter(|(range, _)| {
                    range.end <= error.start
                        && !source[range.end..error.start]
                            .trim_start_matches(char::is_whitespace)
                            .contains('\n')
                })
                .collect::<Vec<_>>();
            if adjacent.len() == 1 {
                candidates = vec![adjacent[0].clone()];
            }
        }
        candidates.sort_by_key(|(r, _)| r.len());
        if let Some((range, before)) = candidates.into_iter().next() {
            // Keep only an operator with an unchanged prefix before the edit.
            // An ERROR that swallowed a preceding/following operator is rejected
            // by the final parse plus the mapped boundary containment above.
            error.operator = Some(range.clone());
            error.previous = Some(before.clone());
            replacements.push((range, Some(before)));
        } else {
            let mut current = Vec::new();
            operators(tree.root_node(), &mut current);
            current.sort_by_key(Range::len);
            let Some(range) = current
                .into_iter()
                .find(|r| r.start <= error.start && error.end <= r.end)
            else {
                return result;
            };
            if !edits.iter().any(|e| {
                e.before.is_empty() && e.after.start <= range.start && range.end <= e.after.end
            }) {
                return result;
            }
            error.operator = Some(range.clone());
            replacements.push((range, None));
        }
    }
    replacements.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
    replacements.dedup_by(|b, a| a.0.start <= b.0.start && b.0.end <= a.0.end);
    if replacements.windows(2).any(|p| p[0].0.end > p[1].0.start) {
        return result;
    }
    // Operator ranges used for readiness belong to the executable source;
    // diagnostic start/end positions continue to address the editor text.
    let mut shift = 0isize;
    let original_operators = result
        .errors
        .iter()
        .map(|e| e.operator.clone())
        .collect::<Vec<_>>();
    for (range, before) in &replacements {
        let text = before.as_ref().map(|r| &previous[r.clone()]).unwrap_or("");
        let trailing = source[range.clone()].len()
            - source[range.clone()]
                .trim_end_matches(char::is_whitespace)
                .len();
        let start = range.start.saturating_add_signed(shift);
        let end = start + text.len() + trailing;
        for (error, original) in result.errors.iter_mut().zip(&original_operators) {
            if original
                .as_ref()
                .is_some_and(|op| range.start <= op.start && op.end <= range.end)
            {
                error.operator = Some(start..end);
            }
        }
        shift += (text.len() + trailing) as isize - range.len() as isize;
    }
    let mut runtime = source.to_owned();
    for (range, before) in replacements.into_iter().rev() {
        let text = before.map(|r| &previous[r]).unwrap_or("");
        let whitespace = source[range.clone()]
            .trim_end_matches(|c: char| c.is_whitespace())
            .len();
        let replacement = format!("{text}{}", &source[range.clone()][whitespace..]);
        runtime.replace_range(range, &replacement);
    }
    if Tokens::parse(&runtime).is_some() {
        result.runtime_source = Some(runtime);
        result.localized = true;
    }
    result
}
fn unterminated_long(source: &str) -> bool {
    // Tree-sitter treats an unfinished long comment as an ERROR. Reject it even
    // when a previous assignment happens to span the parser's recovery range.
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                let closed = bytes[i] == quote;
                i += 1;
                if closed {
                    break;
                }
            }
            continue;
        }
        if bytes[i..].starts_with(b"--") {
            let mut end = i + 2;
            if bytes.get(end) == Some(&b'[') {
                end += 1;
                while bytes.get(end) == Some(&b'=') {
                    end += 1;
                }
                if bytes.get(end) == Some(&b'[') {
                    i += 2;
                    continue;
                }
            }
            i = source[i..]
                .find('\n')
                .map_or(bytes.len(), |end| i + end + 1);
            continue;
        }
        if bytes[i] == b'[' {
            let mut j = i + 1;
            while bytes.get(j) == Some(&b'=') {
                j += 1;
            }
            if bytes.get(j) == Some(&b'[') {
                let close = format!("]{}]", "=".repeat(j - i - 1));
                let Some(end) = source[j + 1..].find(&close) else {
                    return true;
                };
                i = j + 1 + end + close.len();
                continue;
            }
        }
        i += 1;
    }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restores_whole_broken_assignment_and_executes_other_edits() {
        let before = "local core={}\ncore.x = foo.value\ncore.y = 1\nreturn core\n";
        let after = "local core={}\ncore.x = foo.\ncore.y = 2\nreturn core\n";
        let r = recover(Some(before), after);
        assert!(r.localized, "{r:?}");
        assert_eq!(
            r.runtime_source.as_deref(),
            Some("local core={}\ncore.x = foo.value\ncore.y = 2\nreturn core\n")
        );
        assert!(!r.errors.is_empty());
    }
    #[test]
    fn separate_errors_restore_separate_operators() {
        let before = "local a=1\nlocal b=2\nreturn {a,b}\n";
        let r = recover(Some(before), "local a=)\nlocal b=)\nreturn {a,b}\n");
        assert!(r.localized, "{r:?}");
        assert_eq!(r.runtime_source.as_deref(), Some(before));
    }
    #[test]
    fn bracket_text_in_short_strings_and_comments_does_not_block_recovery() {
        let before = "local label='[['\n-- a literal [[ marker\nlocal value=1\nreturn value\n";
        let after = before.replace("value=1", "value=)");
        assert!(recover(Some(before), &after).localized);
    }
    #[test]
    fn new_broken_operator_is_skipped_and_an_extra_end_is_not_guessed() {
        let before = "local a=1\nreturn a\n";
        let r = recover(Some(before), "local a=1\nnew.value=foo.\nreturn a\n");
        assert!(
            r.localized,
            "{r:?}, edits={:?}",
            token_edits_recover(before, "local a=1\nnew.value=foo.\nreturn a\n")
        );
        assert!(!r.runtime_source.unwrap().contains("new.value"));
        assert!(!recover(Some(before), &format!("{before}end")).localized);
    }
    #[test]
    fn open_comment_or_function_does_not_execute_the_module() {
        let before = "local x=1\nlocal y=2\nreturn x+y";
        for after in [
            "local x=1\n--[[\nlocal y=2",
            "local x=function()\nlocal y=2",
        ] {
            let r = recover(Some(before), after);
            assert!(!r.localized, "{r:?}");
            assert!(r.runtime_source.is_none());
        }
    }
}

fn unclosed_block(source: &str) -> bool {
    let Some(tokens) = Tokens::recovering(source) else {
        return true;
    };
    let mut stack = Vec::new();
    let mut loop_header = false;
    for (start, end) in tokens.spans {
        match &source[start..end] {
            "function" | "if" | "repeat" => {
                stack.push(&source[start..end]);
                loop_header = false;
            }
            "for" | "while" => {
                stack.push(&source[start..end]);
                loop_header = true;
            }
            "do" if loop_header => {
                loop_header = false;
            }
            "do" => {
                stack.push("do");
            }
            "end" | "until" => {
                if stack.pop().is_none() {
                    return true;
                }
            }
            _ => (),
        }
    }
    !stack.is_empty()
}

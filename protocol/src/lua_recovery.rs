//! Locate Lua parse errors in the current saved source.
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser, Point};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyntaxError {
    pub line: usize,
    pub message: String,
    #[serde(default)]
    pub range: SyntaxRange,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SyntaxRange {
    pub start: SyntaxPosition,
    pub end: SyntaxPosition,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SyntaxPosition {
    pub line: usize,
    pub character: usize,
}

fn position(source: &str, byte: usize, point: Point) -> SyntaxPosition {
    let start = source.floor_char_boundary(byte.saturating_sub(point.column));
    let end = source.floor_char_boundary(byte);
    SyntaxPosition {
        line: point.row,
        character: source[start..end].encode_utf16().count(),
    }
}

fn errors(source: &str, node: Node<'_>, result: &mut Vec<SyntaxError>) {
    if node.is_error() || node.is_missing() {
        let start = position(source, node.start_byte(), node.start_position());
        let end = position(source, node.end_byte(), node.end_position());
        result.push(SyntaxError {
            line: start.line + 1,
            message: if node.is_missing() {
                format!("Expected {}", node.kind())
            } else {
                "Invalid Lua syntax".into()
            },
            range: SyntaxRange { start, end },
        });
        if node.is_error() {
            return;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.has_error() || child.is_error() || child.is_missing() {
            errors(source, child, result);
        }
    }
}

pub fn syntax_errors(source: &str) -> Vec<SyntaxError> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_lua::LANGUAGE.into())
        .expect("Lua grammar");
    let tree = parser.parse(source, None).expect("Lua parser");
    let mut result = Vec::new();
    if tree.root_node().has_error() {
        errors(source, tree.root_node(), &mut result);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_current_utf16_span_after_trivia_shifts() {
        let valid = "local x='😀'; ";
        assert!(syntax_errors(valid).is_empty());
        for (line, prefix) in [(0, ""), (2, "-- saved shift\n\n")] {
            let errors = syntax_errors(&format!("{prefix}{valid})"));
            assert_eq!(errors.len(), 1, "{errors:?}");
            let range = &errors[0].range;
            let column = valid.encode_utf16().count();
            assert_eq!(
                range.start,
                SyntaxPosition {
                    line,
                    character: column
                }
            );
            assert_eq!(
                range.end,
                SyntaxPosition {
                    line,
                    character: column + 1
                }
            );
        }
    }
}

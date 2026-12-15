//! Literal namespace views used by the editor's saved-expression grammar.
use super::{clean_string, named_children, single_expression, text, Node};
use typeql_core::lua_boundary::ViewOptions;

const LUA_KEYWORDS: [&str; 22] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// Characters that may continue a Lua name.
pub(crate) fn name_characters(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

/// A metric produced by a view is read as `x.name`, so it must be a Lua name.
pub(crate) fn lua_name(text: &str) -> bool {
    text.bytes()
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && name_characters(text)
        && !LUA_KEYWORDS.contains(&text)
}

/// Recover a single step without executing Lua. The shared semantic selector
/// applies the resulting sequence in order, just as for executed imports.
pub(super) fn options(source: &str, method: &str, args: Node<'_>) -> Option<ViewOptions> {
    let argument = match args.kind() {
        "table_constructor" | "string" => args,
        _ => single_expression(args)?,
    };
    let mut view = ViewOptions::default();
    match method {
        "prefix" | "suffix" => {
            let value = clean_string(&text(source, argument))?;
            match method {
                "prefix" if value.is_empty() || lua_name(&format!("{value}_")) => {
                    view.prefix = value
                }
                "suffix" if name_characters(&value) => view.suffix = value,
                _ => return None,
            }
        }
        "only" | "hide" | "rename" if argument.kind() == "table_constructor" => {
            if method == "only" {
                view.only = Some(Default::default());
            }
            for field in named_children(argument)
                .into_iter()
                .filter(|n| !n.is_extra())
            {
                let value = clean_string(&text(source, field.child_by_field_name("value")?))?;
                let key = field.child_by_field_name("name");
                match (method, key) {
                    ("rename", Some(key)) if lua_name(&value) => {
                        let original = match key.kind() {
                            "identifier" if key.start_byte() == field.start_byte() => {
                                text(source, key)
                            }
                            "string" => clean_string(&text(source, key))?,
                            _ => return None,
                        };
                        if view.rename.insert(original, value).is_some() {
                            return None;
                        }
                    }
                    ("only" | "hide", None) => {
                        view.only.as_mut().unwrap_or(&mut view.hide).insert(value);
                    }
                    _ => return None,
                }
            }
        }
        _ => return None,
    }
    Some(view)
}

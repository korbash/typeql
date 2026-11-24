//! Syntax adapters that need the arguments as Lua tables or ordinary facts.
use super::*;

fn strings(value: LuaValue, option: &str) -> Result<Value, String> {
    let error = || format!("{option} expects a list of metric names");
    let LuaValue::Table(table) = value else {
        return Err(error());
    };
    let len = table.raw_len();
    let mut values = vec![Value::Null; len];
    let mut count = 0;
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (LuaValue::Integer(index), LuaValue::String(name)) = pair.map_err(|_| error())? else {
            return Err(error());
        };
        let index = usize::try_from(index)
            .ok()
            .and_then(|index| index.checked_sub(1))
            .filter(|index| *index < len)
            .ok_or_else(error)?;
        values[index] = Value::String(name.to_str().map_err(|_| error())?.to_string());
        count += 1;
    }
    if count != len {
        return Err(error());
    }
    Ok(Value::Array(values))
}

const LUA_KEYWORDS: [&str; 22] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];
/// Characters that may continue a Lua name.
fn name_characters(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}
/// A metric produced by a view is read as `x.name`, so it must be a Lua name.
fn lua_name(text: &str) -> bool {
    text.bytes()
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && name_characters(text)
        && !LUA_KEYWORDS.contains(&text)
}

fn namespace_option(option: &str, value: LuaValue) -> Result<Value, String> {
    match option {
        "only" | "hide" => strings(value, option),
        "rename" => {
            let error = || "rename expects a map of metric names".to_owned();
            let LuaValue::Table(table) = value else {
                return Err(error());
            };
            let mut names = serde_json::Map::new();
            for pair in table.pairs::<LuaValue, LuaValue>() {
                let (LuaValue::String(from), LuaValue::String(to)) = pair.map_err(|_| error())?
                else {
                    return Err(error());
                };
                let to = to.to_str().map_err(|_| error())?.to_string();
                if !lua_name(&to) {
                    return Err(format!("rename target {to:?} is not a Lua name"));
                }
                names.insert(
                    from.to_str().map_err(|_| error())?.to_string(),
                    Value::String(to),
                );
            }
            Ok(Value::Object(names))
        }
        "prefix" | "suffix" => {
            let error = || format!("{option} expects a string");
            let LuaValue::String(value) = value else {
                return Err(error());
            };
            let value = value.to_str().map_err(|_| error())?.to_string();
            // The prefix starts and the suffix continues a metric name.
            let valid = if option == "prefix" {
                value.is_empty() || lua_name(&format!("{value}_"))
            } else {
                name_characters(&value)
            };
            if !valid {
                return Err(format!(
                    "{option} {value:?} cannot {} a Lua name",
                    if option == "prefix" {
                        "start"
                    } else {
                        "continue"
                    }
                ));
            }
            Ok(Value::String(value))
        }
        _ => Err(format!("unknown namespace view option {option}")),
    }
}

fn namespace_options(option: Option<String>, value: LuaValue) -> Result<Value, String> {
    if let Some(option) = option {
        let value = namespace_option(&option, value)?;
        return Ok(Value::Object([(option, value)].into_iter().collect()));
    }
    let LuaValue::Table(table) = value else {
        return Err("namespace view options must be a table".into());
    };
    let mut entries = std::collections::BTreeMap::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (LuaValue::String(key), value) = pair.map_err(|error| error.to_string())? else {
            return Err("namespace view options require string keys".into());
        };
        let key = key.to_str().map_err(|error| error.to_string())?.to_string();
        entries.insert(key, value);
    }
    let values = entries
        .into_iter()
        .map(|(key, value)| namespace_option(&key, value).map(|value| (key, value)))
        .collect::<Result<_, _>>()?;
    Ok(Value::Object(values))
}

pub(super) fn install(lua: &Lua, module: &Table, sources: Rc<Sources>) -> mlua::Result<()> {
    module.set(
        "saved_callable",
        lua.create_function(|lua, (source, first, last): (mlua::String, usize, usize)| {
            let source = source.to_str()?;
            crate::syntax::saved_callable(source.as_ref(), first, last)
                .map(|definition| lua.to_value(&definition))
                .transpose()
        })?,
    )?;
    module.set(
        "namespace_options",
        lua.create_function(
            |lua, (option, value)| match namespace_options(option, value) {
                Ok(options) => Ok((to_lua(lua, &options)?, None)),
                Err(error) => Ok((LuaValue::Nil, Some(error))),
            },
        )?,
    )?;
    module.set(
        "witness_form",
        lua.create_function(|lua, syntax: LuaValue| {
            use typeql_core::lua_boundary::{WitnessForm, WitnessSyntax};
            let syntax: WitnessSyntax =
                serde_json::from_value(from_lua(lua, syntax)?).map_err(external)?;
            Ok(match syntax.form() {
                WitnessForm::Unit => Some("unit"),
                WitnessForm::Null => Some("null"),
                WitnessForm::Symbolic | WitnessForm::Invalid => None,
            })
        })?,
    )?;
    module.set(
        "callable_file",
        lua.create_function(move |_, callable: Function| Ok(sources.callable_file(&callable)))?,
    )?;
    module.set(
        "namespace_name",
        lua.create_function(|_, (value, file): (LuaValue, Option<bool>)| {
            let message = "namespace name must be a non-empty string";
            let LuaValue::String(name) = value else {
                return Ok(Some(message.to_owned()));
            };
            let Ok(name) = name.to_str() else {
                return Ok(Some(message.to_owned()));
            };
            if name.is_empty() || name.as_bytes().contains(&0) {
                return Ok(Some(message.to_owned()));
            }
            if file != Some(true) && typeql_core::file_namespace_address(&name) {
                return Ok(Some(format!(
                    "namespace name {} is reserved for tq.file_namespace",
                    &*name
                )));
            }
            Ok(None)
        })?,
    )?;
    Ok(())
}

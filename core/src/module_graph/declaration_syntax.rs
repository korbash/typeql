//! Validate Lua packet contents before lowering logical or physical declarations.
use super::*;
use crate::lua_boundary::{DimensionInput, LuaArgument, TableBinding};
use crate::storage::cell_operation::{Datum, TableKey};

pub(super) fn record_field<'a>(key: &'a TableKey, constructor: &str) -> Result<&'a str> {
    match key {
        TableKey::Name(name) if crate::semantics::identifier(name) => Ok(name),
        _ => Err(format!("named {constructor} field name must be an identifier").into()),
    }
}

pub(super) type Entries = BTreeMap<TableKey, LuaArgument>;

pub(super) fn option<'a>(entries: &'a Entries, name: &str) -> Option<&'a LuaArgument> {
    entries.get(&TableKey::Name(name.into()))
}

pub(super) fn options<'a>(argument: &'a LuaArgument, message: &str) -> Result<&'a Entries> {
    argument.entries().ok_or_else(|| message.into())
}

pub(super) fn option_names(entries: &Entries, accepted: &[&str], context: &str) -> Result<()> {
    for key in entries.keys() {
        match key {
            TableKey::Name(name) if accepted.contains(&name.as_str()) => {}
            TableKey::Name(name) => return Err(format!("unknown {context} option {name}").into()),
            _ => return Err(format!("{context} options require string keys").into()),
        }
    }
    Ok(())
}

pub(super) fn dense_list<'a>(entries: &'a Entries, message: &str) -> Result<Vec<&'a LuaArgument>> {
    (1..=entries.len())
        .map(|index| {
            entries
                .get(&TableKey::Index(index))
                .ok_or_else(|| message.into())
        })
        .collect()
}

pub(super) fn table_binding(storage: &LuaArgument) -> Result<TableBinding> {
    let message = "materialized_as expects database and table";
    let storage = options(storage, message)?;
    option_names(storage, &["database", "table"], "materialized_as")?;
    let string = |name| {
        option(storage, name)
            .and_then(LuaArgument::string)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| CoreError::Invalid(message.into()))
    };
    Ok(TableBinding {
        database: string("database")?,
        table: string("table")?,
    })
}

type CatalogRows = Vec<BTreeMap<String, Datum>>;

pub(super) fn catalog(
    argument: &LuaArgument,
) -> Result<(DimensionInput, CatalogRows, Option<String>)> {
    let argument = options(argument, "catalog requires a dimension schema")?;
    option_names(argument, &["schema", "rows", "name"], "catalog")?;
    let domain = option(argument, "schema")
        .and_then(|schema| schema.reference().or_else(|| schema.dimension()))
        .cloned()
        .ok_or("catalog requires a dimension schema")?;
    let label = option(argument, "name")
        .map(|name| {
            name.string()
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .ok_or("catalog name must be a nonempty string")
        })
        .transpose()?;
    let rows = option(argument, "rows")
        .and_then(LuaArgument::entries)
        .ok_or("catalog requires an explicit rows list")?;
    let rows = dense_list(rows, "catalog rows must be a dense list")?
        .into_iter()
        .map(|row| {
            options(row, "catalog rows must contain column records")?
                .iter()
                .map(|(key, value)| {
                    let TableKey::Name(name) = key else {
                        return Err("catalog columns require nonempty string names".into());
                    };
                    if name.is_empty() {
                        return Err("catalog columns require nonempty string names".into());
                    }
                    let value = value
                        .scalar()
                        .filter(|value| !value.requires_cell())
                        .ok_or("catalog values must be scalar literals")?
                        .datum();
                    match value {
                        Datum::Number(value) if !value.is_finite() => {
                            Err("catalog literals must be finite".into())
                        }
                        Datum::Null
                        | Datum::Boolean(_)
                        | Datum::String(_)
                        | Datum::Integer(_)
                        | Datum::Unsigned(_)
                        | Datum::Number(_) => Ok((name.to_owned(), value)),
                        _ => Err("catalog values must be scalar literals".into()),
                    }
                })
                .collect::<Result<BTreeMap<_, _>>>()
        })
        .collect::<Result<CatalogRows>>()?;
    Ok((domain, rows, label))
}

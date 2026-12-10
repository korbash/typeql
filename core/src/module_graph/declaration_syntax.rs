//! Validate Lua packet contents before lowering logical or physical declarations.
use super::*;
use crate::lua_boundary::{LuaArgument, TableBinding};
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
    crate::semantics::option_names(entries.keys(), accepted, context)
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
    option_names(storage, &["database", "table", "key", "optional"], "materialized_as")?;
    let string = |name| {
        option(storage, name)
            .and_then(LuaArgument::string)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| CoreError::Invalid(message.into()))
    };
    // An explicit row key lists physical column names; it is a trusted
    // uniqueness condition (semantics §5.4).
    let key = option(storage, "key")
        .map(|key| {
            let message = "materialized_as key expects a list of physical column names";
            let names = dense_list(options(key, message)?, message)?
                .into_iter()
                .map(|name| {
                    name.string()
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                        .ok_or_else(|| CoreError::Invalid(message.into()))
                })
                .collect::<Result<Vec<_>>>()?;
            let mut seen = BTreeSet::new();
            for name in &names {
                if !seen.insert(name) {
                    return Err(CoreError::Invalid(format!(
                        "materialized_as key repeats column {name}"
                    )));
                }
            }
            Ok(names)
        })
        .transpose()?;
    // A table of the whole set whose row a fact may lack (semantics §5.3).
    let optional = match option(storage, "optional").map(|value| value.scalar().map(|value| &value.value)) {
        None => false,
        Some(Some(crate::lua_boundary::LuaDatum::Boolean(value))) => *value,
        Some(_) => return Err("materialized_as optional expects a boolean".into()),
    };
    Ok(TableBinding {
        database: string("database")?,
        table: string("table")?,
        key,
        optional,
    })
}

type CatalogRows = Vec<BTreeMap<String, Datum>>;

/// `tq.catalog { schema = D, rows = {...} }`: records keyed by column names.
pub(super) fn catalog_rows(
    argument: &LuaArgument,
    mut typed: impl FnMut(&crate::lua_boundary::ScalarSyntax) -> Result<Datum>,
) -> Result<CatalogRows> {
    let argument = options(argument, "catalog requires a dimension schema")?;
    option_names(argument, &["schema", "rows"], "catalog")?;
    option(argument, "schema")
        .and_then(|schema| schema.reference().or_else(|| schema.dimension()))
        .ok_or("catalog requires a dimension schema")?;
    let rows = option(argument, "rows")
        .and_then(LuaArgument::entries)
        .ok_or("catalog requires an explicit rows list")?;
    dense_list(rows, "catalog rows must be a dense list")?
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
                    let scalar = value
                        .scalar()
                        .ok_or("catalog values must be scalar literals")?;
                    let value = if scalar.requires_cell() {
                        typed(scalar)?
                    } else {
                        scalar.datum()
                    };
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
        .collect::<Result<CatalogRows>>()
}

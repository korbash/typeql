//! Validate Lua packet contents before lowering logical or physical declarations.
use super::*;
use crate::lua_boundary::{DimensionInput, LuaArgument, TableBinding};
use crate::refresh::{
    Address, Changes, Fill, Mutation, Refresh, RefreshMode, SchemaPolicy, TransitionGraph,
};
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

pub(super) fn storage_tables(argument: &LuaArgument) -> Result<Vec<Option<DimensionInput>>> {
    let message = "require_storage from expects a non-empty list of published tables";
    let entries = options(argument, message)?;
    if entries.is_empty() {
        return Err(message.into());
    }
    dense_list(entries, message)?
        .into_iter()
        .map(|table| {
            let reference = table.reference().ok_or(message)?;
            Ok(Some(reference.clone()))
        })
        .collect()
}

/// Read only the SDK duration constructor. The evaluated temporal value is
/// floating point, so use the original count to preserve large integers.
pub(super) fn max_lag(graph: &Graph, entries: &Entries) -> Result<Option<u64>> {
    duration(graph, entries, "max_lag")
}

fn duration(graph: &Graph, entries: &Entries, field: &str) -> Result<Option<u64>> {
    use crate::semantic_plan::values::StaticType;
    use crate::storage::CellInput;

    let Some(argument) = option(entries, field) else {
        return Ok(None);
    };
    let message = if field == "every" {
        "refresh.every expects a positive integer duration in minutes or hours"
    } else {
        "max_lag expects a non-negative integer duration in minutes or hours"
    };
    let cell = graph.syntax_cell(argument.reference().ok_or(message)?.clone())?;
    let store = &crate::context::current().store;
    let lifted = store.formula(&cell)?.ok_or(message)?;
    let (Operation::LiftLiteral, [_, CellInput::Cell(literal)]) =
        (lifted.operation, lifted.inputs.as_slice())
    else {
        return Err(message.into());
    };
    let literal = store.formula(literal)?.ok_or(message)?;
    let (
        Operation::TypedLiteral {
            value,
            duration: true,
            ..
        },
        [CellInput::Cell(unit)],
    ) = (literal.operation, literal.inputs.as_slice())
    else {
        return Err(message.into());
    };
    let StaticType::Set(unit) = store.require_result(unit)?.r#type else {
        return Err(message.into());
    };
    let step = if unit == graph.builtin_type("Minutes")? {
        60
    } else if unit == graph.builtin_type("Hours")? {
        3600
    } else {
        return Err(message.into());
    };
    let count = if field == "max_lag" && value.as_f64() == Some(0.) {
        0
    } else {
        value.positive_integer().ok_or(message)?
    };
    let seconds = count
        .checked_mul(step)
        .ok_or_else(|| format!("{field} overflows seconds"))?;
    Ok(Some(seconds))
}

fn mutation(column: &str, value: &LuaArgument) -> Result<Mutation> {
    let path = format!("changes.mutable.{column}");
    if matches!(
        value.scalar().map(|s| &s.value),
        Some(crate::lua_boundary::LuaDatum::Boolean(true))
    ) {
        return Ok(Mutation::Any);
    }
    let entries = options(value, &format!("{path} expects true or a transition graph"))?;
    let mut graph = TransitionGraph::new();
    for (state, edges) in entries {
        let TableKey::Name(state) = state else {
            return Err(format!("{path} requires string states").into());
        };
        let message = format!("{path}.{state} expects a dense list of destination strings");
        let mut targets = BTreeSet::new();
        for target in dense_list(options(edges, &message)?, &message)? {
            let target = target.string().ok_or(message.as_str())?;
            if !entries.contains_key(&TableKey::Name(target.into())) {
                return Err(format!("{path}.{state} names undeclared state {target}").into());
            }
            if !targets.insert(target.to_owned()) {
                return Err(format!("{path}.{state} repeats destination {target}").into());
            }
        }
        // A self-loop is implicit, but an explicitly repeated edge is an error.
        targets.remove(state);
        graph.insert(state.clone(), targets);
    }
    Ok(Mutation::Graph(graph))
}

pub(super) fn legacy_changes_option(storage: &LuaArgument) -> Option<String> {
    let changes = option(storage.entries()?, "changes")?.entries()?;
    ["allow_delete", "mutable"]
        .into_iter()
        .find(|key| option(changes, key).is_some())
        .map(str::to_owned)
}

fn table_fill(graph: &Graph, storage: &Entries) -> Result<Fill> {
    match (option(storage, "changes"), option(storage, "refresh")) {
        (None, None) => Ok(Fill::Unmanaged),
        (Some(_), Some(_)) => {
            Err("materialized_as changes and refresh are mutually exclusive".into())
        }
        (Some(changes), None) => {
            let changes = options(changes, "changes expects a table")?;
            option_names(
                changes,
                &["input", "on_schema_change", "allow_delete", "mutable"],
                "changes",
            )?;
            let input = option(changes, "input")
                .and_then(LuaArgument::entries)
                .ok_or("changes.input requires a table address")?;
            option_names(input, &["database", "table"], "changes.input")?;
            let field = |key| {
                option(input, key)
                    .and_then(LuaArgument::string)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("changes.input.{key} requires a nonempty string"))
            };
            let input = Address {
                database: field("database")?,
                table: field("table")?,
            };
            let on_schema_change =
                match option(changes, "on_schema_change") {
                    None => SchemaPolicy::default(),
                    Some(value) => match value
                        .string()
                        .filter(|_| value.scalar().is_some_and(|s| !s.requires_cell()))
                    {
                        Some("compatible") => SchemaPolicy::Compatible,
                        Some("stop") => SchemaPolicy::Stop,
                        _ => return Err(
                            "changes.on_schema_change expects the string 'compatible' or 'stop'"
                                .into(),
                        ),
                    },
                };
            let allow_delete =
                match option(changes, "allow_delete").map(|v| v.scalar().map(|s| &s.value)) {
                    None => false,
                    Some(Some(crate::lua_boundary::LuaDatum::Boolean(value))) => *value,
                    _ => return Err("changes.allow_delete expects a boolean".into()),
                };
            let mut mutable = BTreeMap::new();
            if let Some(fields) = option(changes, "mutable") {
                for (column, value) in options(fields, "changes.mutable expects a table")? {
                    let name = record_field(column, "changes.mutable")?;
                    mutable.insert(name.to_owned(), mutation(name, value)?);
                }
            }
            Ok(Fill::Changes(Changes {
                input,
                on_schema_change,
                allow_delete,
                mutable,
            }))
        }
        (None, Some(refresh)) => {
            let refresh = options(refresh, "refresh expects a table")?;
            option_names(refresh, &["mode", "every"], "refresh")?;
            let mode = match option(refresh, "mode").and_then(LuaArgument::string) {
                Some("full") => RefreshMode::Full,
                Some("incremental") => RefreshMode::Incremental,
                _ => return Err("refresh.mode must be full or incremental".into()),
            };
            Ok(Fill::Refresh(Refresh {
                mode,
                every: duration(graph, refresh, "every")?,
            }))
        }
    }
}

pub(super) fn table_binding(graph: &Graph, storage: &LuaArgument) -> Result<TableBinding> {
    let message = "materialized_as expects database and table";
    let storage = options(storage, message)?;
    option_names(
        storage,
        &[
            "database", "table", "key", "optional", "max_lag", "changes", "refresh",
        ],
        "materialized_as",
    )?;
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
    let optional =
        match option(storage, "optional").map(|value| value.scalar().map(|value| &value.value)) {
            None => false,
            Some(Some(crate::lua_boundary::LuaDatum::Boolean(value))) => *value,
            Some(_) => return Err("materialized_as optional expects a boolean".into()),
        };
    Ok(TableBinding {
        database: string("database")?,
        table: string("table")?,
        key,
        optional,
        max_lag: max_lag(graph, storage)?,
        fill: table_fill(graph, storage)?,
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

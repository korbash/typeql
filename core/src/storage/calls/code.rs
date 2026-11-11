//! Canonical constructor arguments and code dependencies. No read-proof groups.
use super::*;
use crate::storage::facade::Definition;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(tag = "kind", content = "value")]
enum Argument {
    Literal(Value),
    Object(Value),
    List(Vec<Argument>),
    Map(BTreeMap<String, Argument>),
}

fn reference(value: &Value) -> Result<Value> {
    crate::module_graph::resolve(value)
}
fn type_argument(key: &str) -> Result<Value> {
    crate::context::with(|c| {
        let cell = c.module_graph.borrow().type_cell(key)?;
        Ok(json!({"type":cell}))
    })
}

fn unavailable(reason: impl std::fmt::Display) -> CoreError {
    CoreError::Invalid(format!("constructor memo: {reason}"))
}
fn definition(db: &Store, id: u64) -> Result<Definition> {
    db.record_bytes(Role::Definition, &id)?
        .map(|(_, bytes)| decode::<Record<Definition>>(&bytes))
        .transpose()?
        .filter(|row| !row.deleted)
        .map(|row| row.body)
        .ok_or_else(|| unavailable(format!("missing code or argument {id}")))
}
fn callable(db: &Store, id: u64) -> Result<Definition> {
    definition(db, id).map_err(|error| unavailable(format!("function {id}: {error}")))
}
fn object(db: &Store, id: u64) -> Result<Value> {
    if crate::project_stores::temporary(id) {
        return Err(unavailable("temporary project argument"));
    }
    match definition(db, id)? {
        Definition::Project { name, dialect, .. } => {
            Ok(json!({"project":true,"name":name,"dialect":dialect}))
        }
        Definition::Dimension {
            cell: Some(cell), ..
        } => {
            let composition = db.cell_name(&cell, "*")?.map(|name| name.cell);
            Ok(json!({"cell":cell,"composition":composition}))
        }
        Definition::Expression {
            cell: Some(cell), ..
        }
        | Definition::Metric {
            cell: Some(cell), ..
        } => Ok(json!({"cell":cell})),
        Definition::Dimension {
            key, owner: None, ..
        } => type_argument(&key),
        Definition::Literal { value } => Ok(json!({"literal":value})),
        _ => Err(unavailable(
            "argument or capture contains mutable Lua state",
        )),
    }
}
fn argument(db: &Store, arg: &Argument) -> Result<Value> {
    Ok(match arg {
        Argument::Literal(value) => json!({"literal":value}),
        Argument::Object(value) => {
            let value = reference(value)?;
            match (value.as_u64(), value.as_str()) {
                (Some(id), _) => object(db, id)?,
                (_, Some(key)) => type_argument(key)?,
                _ => return Err(unavailable("unsupported symbolic argument")),
            }
        }
        Argument::List(values) => {
            json!({"list":values.iter().map(|v| argument(db,v)).collect::<Result<Vec<_>>>()?})
        }
        Argument::Map(values) => {
            json!({"map":values.iter().map(|(k,v)| Ok((k,argument(db,v)?))).collect::<Result<BTreeMap<_,_>>>()?})
        }
    })
}
pub(super) fn argument_handles(db: &Store, request: &Value) -> Result<Value> {
    fn visit(db: &Store, arg: &Argument, path: Vec<Value>, out: &mut Vec<Value>) -> Result<()> {
        match arg {
            Argument::Object(value) => {
                if let Some(id) = reference(value)?.as_u64() {
                    let refresh = matches!(
                        definition(db, id)?,
                        Definition::Dimension { owner: Some(_), .. }
                    );
                    out.push(json!({"path":path,"id":id,"refresh":refresh}));
                }
            }
            Argument::List(values) => {
                for (i, value) in values.iter().enumerate() {
                    let mut next = path.clone();
                    next.push(json!(i + 1));
                    visit(db, value, next, out)?;
                }
            }
            Argument::Map(values) => {
                for (name, value) in values {
                    let mut next = path.clone();
                    next.push(json!(name));
                    visit(db, value, next, out)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let arguments: Vec<Argument> = serde_json::from_value(request["arguments"].clone())
        .map_err(|_| unavailable("invalid arguments"))?;
    let mut handles = Vec::new();
    for (i, arg) in arguments.iter().enumerate() {
        visit(db, arg, vec![json!(i + 1)], &mut handles)?;
    }
    Ok(json!(handles))
}
fn standard(name: &str) -> bool {
    name == "typeql"
        || name.starts_with("typeql.")
        || matches!(
            name,
            "math" | "string" | "table" | "os" | "io" | "utf8" | "coroutine" | "debug" | "package"
        )
}
fn module(
    db: &Store,
    name: &str,
    versions: &mut BTreeMap<String, String>,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    if standard(name) || !seen.insert(name.into()) {
        return Ok(());
    }
    let id = db
        .find_selected_id(Role::Definition, &format!("module:{name}"))?
        .ok_or_else(|| unavailable(format!("module code unavailable: {name}")))?;
    let Definition::Module { path, .. } = definition(db, id)? else {
        return Err(unavailable("invalid module code"));
    };
    source(db, &path, versions, seen)
}
fn source(
    db: &Store,
    path: &str,
    versions: &mut BTreeMap<String, String>,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    if versions.contains_key(path) {
        return Ok(());
    }
    let file = db
        .source_record(path)?
        .ok_or_else(|| unavailable("source unavailable"))?;
    if !file.syntax.is_empty() {
        return Err(unavailable("syntax recovery is active"));
    }
    let source = file
        .source
        .as_deref()
        .ok_or_else(|| unavailable("source unavailable"))?;
    let policy = typeql_protocol::lua::constructor_policy(source);
    if !policy.is_empty() {
        return Err(unavailable(policy.join("; ")));
    }
    versions.insert(
        path.into(),
        file.semantic_hash
            .ok_or_else(|| unavailable("semantic source hash unavailable"))?,
    );
    for child in typeql_protocol::lua::module_policy(source).imports {
        module(db, &child, versions, seen)?;
    }
    Ok(())
}
pub(super) fn signature(db: &Store, request: &Value) -> Result<String> {
    let id = request["function_id"]
        .as_u64()
        .ok_or_else(|| unavailable("missing function"))?;
    let Definition::Function {
        path,
        selector,
        opaque,
        captures,
        module_name,
        literals,
        ..
    } = callable(db, id)?
    else {
        return Err(unavailable("not an exported function"));
    };
    if opaque {
        return Err(unavailable("opaque closure state"));
    }
    let mut versions = BTreeMap::new();
    let mut seen = BTreeSet::new();
    source(db, &path, &mut versions, &mut seen)?;
    let module_value = if let Some(name) = module_name.as_deref() {
        match db
            .find_selected_id(Role::Definition, &format!("module:{name}"))?
            .map(|id| definition(db, id))
            .transpose()?
        {
            Some(Definition::Module { value, .. }) => value,
            _ => None,
        }
    } else {
        None
    };
    let mut environment = Vec::new();
    for capture in captures {
        match definition(db, capture)
            .map_err(|error| unavailable(format!("capture {capture}: {error}")))?
        {
            Definition::Module { name, .. } => module(db, &name, &mut versions, &mut seen)?,
            Definition::Group { .. } if Some(capture) == module_value => {}
            Definition::Function { .. } => {
                return Err(unavailable("captured callable needs a fresh invocation"))
            }
            _ => environment.push(object(db, capture)?),
        }
    }
    let arguments: Vec<Argument> = serde_json::from_value(request["arguments"].clone())
        .map_err(|_| unavailable("closure or unsupported argument"))?;
    let arguments = arguments
        .iter()
        .map(|value| argument(db, value))
        .collect::<Result<Vec<_>>>()?;
    let sdk = db
        .project
        .borrow()
        .as_ref()
        .map(|project| project.sdk_semantics_hash.clone())
        .unwrap_or_default();
    let bytes = canonical_key(&(
        SEMANTICS_VERSION,
        sdk,
        path,
        selector,
        versions,
        literals,
        environment,
        arguments,
    ))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

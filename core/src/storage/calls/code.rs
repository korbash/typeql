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
    if let Some(value) = crate::context::with(|c| {
        std::ptr::eq(c.store.as_ref(), db)
            .then(|| c.views.borrow().get(&id).cloned())
            .flatten()
    }) {
        return serde_json::from_value(value).map_err(|e| CoreError::Internal(e.to_string()));
    }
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
    let definition = definition(db, id)?;
    if matches!(
        &definition,
        Definition::Expression { .. } | Definition::NamespaceEntry { .. }
    ) {
        if let Some(CellInput::Name(name)) = definition.memo_reference(db)? {
            return Ok(json!({"name":name}));
        }
    }
    match definition {
        Definition::Project { name, dialect, .. } => {
            Ok(json!({"project":true,"name":name,"dialect":dialect}))
        }
        Definition::Dimension {
            cell: Some(cell), ..
        } => Ok(json!({"cell":cell})),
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
fn module(db: &Store, name: &str, versions: &mut BTreeMap<String, String>) -> Result<()> {
    if standard(name) {
        return Ok(());
    }
    let id = db
        .find_selected_id(Role::Definition, &format!("module:{name}"))?
        .ok_or_else(|| unavailable(format!("module code unavailable: {name}")))?;
    if modules::cell_exports(db, id, &mut HashSet::new())? {
        return Ok(());
    }
    let Definition::Module { path, .. } = definition(db, id)? else {
        return Err(unavailable("invalid module code"));
    };
    source(db, &path, versions)
}
fn source(db: &Store, path: &str, versions: &mut BTreeMap<String, String>) -> Result<()> {
    if versions.contains_key(path) {
        return Ok(());
    }
    let mut file = db
        .source_record(path)?
        .ok_or_else(|| unavailable("source unavailable"))?;
    if !file.syntax.is_empty() {
        return Err(unavailable("syntax recovery is active"));
    }
    let policy = db.code_policy(&mut file)?;
    versions.insert(
        path.into(),
        file.semantic_hash
            .ok_or_else(|| unavailable("semantic source hash unavailable"))?,
    );
    for child in policy.imports {
        module(db, &child, versions)?;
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
    source(db, &path, &mut versions)?;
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
            Definition::Module { name, .. } => module(db, &name, &mut versions)?,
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
        // The actual declaring module is an implicit canonical argument.
        // Its identity, not its code version, separates nominal construction.
        db.saved_name_context().map(|v|v.0),
        sdk,
        path,
        selector,
        versions,
        literals,
        environment,
        arguments,
    ))?;
    Ok(format!("{:x}",Sha256::digest(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_argument_keeps_its_exact_name_across_rebind_without_merging_aliases() {
        let db = Store::memory().unwrap();
        let save = |value: Value| {
            let id = db.allocate().unwrap();
            let body: Definition = serde_json::from_value(value).unwrap();
            db.save(Role::Definition, &id, &body).unwrap();
            id
        };
        let literal=|number| {
            use crate::semantic_plan::{Expr,identity::{BaseIdentity,BuiltinKind},values::{Completed,StaticType,Value as V}};
            let cell=db.cell_put(&CellFormula{operation:"literal".into(),inputs:vec![],literals:json!(number)}).unwrap();
            let expression=Expr::Node(Box::new(crate::formula::Expression::Literal{meta:Default::default(),value:json!(number)}));
            db.cell_complete(&cell,&Completed::new(V::Literal{expression},StaticType::Literal(crate::semantic_plan::Type::Base(BaseIdentity::Builtin(BuiltinKind::Number)))).unwrap()).unwrap();cell
        };
        let old=literal(1);let new=literal(2);
        let key=CellNameKey{namespace:"core".into(),name:"a".into()};
        for name in ["a","b"] {db.cell_bind("core",name,&CellName{cell:old.clone(),metadata:json!({})}).unwrap();}
        let named=|name:&str,cell:&CellId|save(json!({"kind":"Expression","cell":cell.0,"syntax":{"value":1,"dtype":2,"memo_name":{"namespace":"core","name":name}}}));
        let a=object(&db,named("a",&old)).unwrap();
        assert_eq!(a,json!({"name":{"namespace":"core","name":"a"}}));
        db.cell_retarget_candidate(&key,"",&old,&new).unwrap();
        assert_eq!(a,object(&db,named("a",&new)).unwrap());
        assert_ne!(a,object(&db,named("b",&old)).unwrap(),"aliases preserve their exact selected Name context");
        let anonymous=save(json!({"kind":"Expression","cell":old.0,"syntax":{"value":1,"dtype":2}}));
        assert_eq!(object(&db,anonymous).unwrap(),json!({"cell":old.0}));
    }

    #[test]
    fn write_only_code_does_not_disable_memo_or_add_output_files_to_its_key() {
        let root = std::env::temp_dir().join(format!(
            "typeql-call-code-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("consumer.lua");
        std::fs::write(&path,"return function() local out=assert(io.open('witness','ab'));out:write('x');out:close();return 1 end\n").unwrap();
        let db = Store::memory().unwrap();
        db.prepare(root.to_str().unwrap(), "engine").unwrap();
        db.file(path.to_str().unwrap()).unwrap();
        let id = db.allocate().unwrap();
        let function = |opaque| {
            serde_json::from_value::<Definition>(json!({"kind":"Function","path":path,"selector":"returned","native_id":null,"line":1,"last":1,"parameters":[],"vararg":false,"documentation":null,"opaque":opaque})).unwrap()
        };
        db.save(Role::Definition, &id, &function(false)).unwrap();
        let request = json!({"function_id":id,"arguments":[]});
        let before = signature(&db, &request).unwrap();
        std::fs::write(root.join("witness"), "xxx").unwrap();
        assert_eq!(before, signature(&db, &request).unwrap());
        assert!(
            db.source_record(root.join("witness").to_str().unwrap())
                .unwrap()
                .is_none(),
            "write-only outputs are not source inputs"
        );
        let group = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &group,
            &Definition::Group {
                members: BTreeMap::new(),
            },
        )
        .unwrap();
        // Validate the same object-argument semantic body without a wire
        // reference adapter or an unrelated active engine context.
        assert!(object(&db, group)
            .unwrap_err()
            .to_string()
            .contains("mutable Lua state"));
        db.save(Role::Definition, &id, &function(true)).unwrap();
        assert!(signature(&db, &request)
            .unwrap_err()
            .to_string()
            .contains("opaque closure state"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

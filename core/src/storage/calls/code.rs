//! Canonical exported Lua-call arguments and executable dependencies.
use super::*;
use crate::lua_boundary::{ArgumentHandle, ArgumentKey, CallArgument, CallableKey, DimensionInput, LuaScalar, NamespaceView};
use crate::storage::facade::Definition;

#[derive(Serialize)]
enum CanonicalArgument {
    Literal(Option<LuaScalar>),
    Symbol(CellInput, Option<NamespaceView>),
    Namespace(NamespaceView),
    List(Vec<CanonicalArgument>),
    Map(BTreeMap<String, CanonicalArgument>),
}

pub(super) fn unavailable(reason: impl std::fmt::Display) -> CoreError {
    CoreError::Invalid(format!("exported Lua memo: {reason}"))
}
pub(super) fn definition(db: &Store, id: u64) -> Result<Definition> {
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
#[cfg(test)]
fn object(db: &Store, id: u64) -> Result<Value> {
    if crate::project_stores::temporary(id) {
        return Err(unavailable("temporary project argument"));
    }
    let definition = definition(db, id)?;
    let resolve_type = |key: &str| crate::context::with(|c| c.module_graph.borrow().type_cell(key));
    if matches!(
        &definition,
        Definition::Expression { .. }
    ) {
        if let Some(CellInput::Name(name)) = definition.memo_reference(db, resolve_type)? {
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
        } => Ok(json!({"cell":resolve_type(&key)?})),
        Definition::Literal { value } => Ok(json!({"literal":value})),
        _ => Err(unavailable(
            "argument or capture contains mutable Lua state",
        )),
    }
}
fn argument(
    mut path: Vec<ArgumentKey>,
    value: CallArgument,
    resolve: &mut impl FnMut(DimensionInput) -> Result<CellInput>,
    handles: &mut Vec<ArgumentHandle>,
) -> Result<CanonicalArgument> {
    Ok(match value {
        CallArgument::Literal(value) => CanonicalArgument::Literal(value),
        CallArgument::Object { input, view } => {
            let input = resolve(input)?;
            handles.push(ArgumentHandle { path, input: input.clone(), view: view.clone() });
            CanonicalArgument::Symbol(input, view)
        }
        CallArgument::List(values) => CanonicalArgument::List(values.into_iter().enumerate().map(|(i, value)| {
            path.push(ArgumentKey::Index(i + 1));
            let value = argument(path.clone(), value, resolve, handles);
            path.pop();
            value
        }).collect::<Result<Vec<_>>>()?),
        CallArgument::Namespace(view) => CanonicalArgument::Namespace(view),
        CallArgument::Map(values) => CanonicalArgument::Map(values.into_iter().map(|(key, value)| {
            path.push(ArgumentKey::Field(key.clone()));
            let value = argument(path.clone(), value, resolve, handles);
            path.pop();
            Ok((key, value?))
        }).collect::<Result<BTreeMap<_, _>>>()?),
    })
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
    let module = db.module_definition(name)?.ok_or_else(|| unavailable(format!("module code unavailable: {name}")))?;
    if let Some(bindings) = module.binding_addresses() {
        if !bindings.is_empty() {
            let hash = format!("{:x}", Sha256::digest(canonical_key(&bindings)?));
            versions.insert(format!("module:{name}"), hash);
        }
        return Ok(());
    }
    source(db, &module.path, versions)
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
    for child in policy.value_imports {
        module(db, &child, versions)?;
    }
    Ok(())
}
pub(super) fn signature(
    db: &Store,
    key: &CallableKey,
    arguments: Vec<CallArgument>,
    mut resolve: impl FnMut(DimensionInput) -> Result<CellInput>,
) -> Result<(String, Vec<ArgumentHandle>)> {
    let code = db.module_callable(key)?.ok_or_else(|| unavailable("exported function is unavailable"))?;
    if code.opaque {
        return Err(unavailable("opaque closure state"));
    }
    let mut versions = BTreeMap::new();
    source(db, &code.path, &mut versions)?;
    let mut handles = Vec::new();
    let arguments = arguments.into_iter().enumerate().map(|(i, value)| {
        argument(vec![ArgumentKey::Index(i + 1)], value, &mut resolve, &mut handles)
    }).collect::<Result<Vec<_>>>()?;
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
        key,
        code.path,
        versions,
        arguments,
    ))?;
    Ok((format!("{:x}", Sha256::digest(bytes)), handles))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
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
        let key=CellNameKey{domain:None,namespace:"core".into(),name:"a".into()};
        for name in ["a","b"] {db.cell_bind("core",name,&CellName{source:None,cell:old.clone(),metadata:json!({})}).unwrap();}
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
        let key = CallableKey { module:"consumer".into(),selector:"returned".into() };
        let save_code = |opaque| db.save_module(&modules::ModuleRecord {
            name:key.module.clone(),path:path.to_string_lossy().into(),
            callables:BTreeMap::from([(key.selector.clone(), test_code(&path, opaque))]),..Default::default()
        }).unwrap();
        save_code(false);
        let signature = || signature(&db, &key, vec![], |_| unreachable!()).map(|(key, _)| key);
        let before = signature().unwrap();
        std::fs::write(root.join("witness"), "xxx").unwrap();
        assert_eq!(before, signature().unwrap());
        assert!(
            db.source_record(root.join("witness").to_str().unwrap())
                .unwrap()
                .is_none(),
            "write-only outputs are not source inputs"
        );
        save_code(true);
        assert!(signature()
            .unwrap_err()
            .to_string()
            .contains("opaque closure state"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
pub(super) fn test_code(path: &std::path::Path, opaque: bool) -> crate::lua_boundary::CallableCode {
    crate::lua_boundary::CallableCode {
        path:path.to_string_lossy().into(),line:1,last:1,parameters:vec![],vararg:false,
        documentation:None,fallbacks:Default::default(),opaque,
    }
}

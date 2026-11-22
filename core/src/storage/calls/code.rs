//! Canonical exported Lua-call arguments and executable dependencies.
use super::*;
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::lua_boundary::{
    ArgumentHandle, ArgumentKey, CallableKey, DimensionInput, MemoValue, NamespaceView,
};

#[derive(Serialize)]
enum CanonicalArgument {
    Literal(crate::datum::Datum),
    Symbol(CellInput, Option<NamespaceView>),
    Namespace(NamespaceView),
    List(Vec<CanonicalArgument>),
    Map(BTreeMap<String, CanonicalArgument>),
}

pub(super) fn unavailable(reason: impl std::fmt::Display) -> CoreError {
    CoreError::Invalid(format!("exported Lua memo: {reason}"))
}
fn argument(
    mut path: Vec<ArgumentKey>,
    value: MemoValue<DimensionInput>,
    resolve: &mut impl FnMut(DimensionInput) -> Result<CellInput>,
    handles: &mut Vec<ArgumentHandle>,
) -> Result<CanonicalArgument> {
    Ok(match value {
        MemoValue::Literal(value)
            if !matches!(
                value,
                crate::datum::Datum::List(_) | crate::datum::Datum::Record(_)
            ) =>
        {
            CanonicalArgument::Literal(value)
        }
        MemoValue::Symbolic { input, view, .. } => {
            let input = resolve(input)?;
            handles.push(ArgumentHandle {
                path,
                input: input.clone(),
                view: view.clone(),
            });
            CanonicalArgument::Symbol(input, view)
        }
        MemoValue::List(values) => CanonicalArgument::List(
            values
                .into_iter()
                .enumerate()
                .map(|(i, value)| {
                    path.push(ArgumentKey::Index(i + 1));
                    let value = argument(path.clone(), value, resolve, handles);
                    path.pop();
                    value
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        MemoValue::Namespace(view) => CanonicalArgument::Namespace(view),
        MemoValue::Map(values) => CanonicalArgument::Map(
            values
                .into_iter()
                .map(|(key, value)| {
                    path.push(ArgumentKey::Field(key.clone()));
                    let value = argument(path.clone(), value, resolve, handles);
                    path.pop();
                    Ok((key, value?))
                })
                .collect::<Result<BTreeMap<_, _>>>()?,
        ),
        _ => return Err("invalid memo argument value".into()),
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
    let module = db
        .module_definition(name)?
        .ok_or_else(|| unavailable(format!("module code unavailable: {name}")))?;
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
    arguments: Vec<MemoValue<DimensionInput>>,
    mut resolve: impl FnMut(DimensionInput) -> Result<CellInput>,
) -> Result<(String, Vec<ArgumentHandle>)> {
    let code = db
        .module_callable(key)?
        .ok_or_else(|| unavailable("exported function is unavailable"))?;
    if code.opaque {
        return Err(unavailable("opaque closure state"));
    }
    let mut versions = BTreeMap::new();
    source(db, &code.path, &mut versions)?;
    let mut handles = Vec::new();
    let arguments = arguments
        .into_iter()
        .enumerate()
        .map(|(i, value)| {
            argument(
                vec![ArgumentKey::Index(i + 1)],
                value,
                &mut resolve,
                &mut handles,
            )
        })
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
        db.saved_name_context().map(|v| v.0),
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
    #[test]
    fn named_argument_keeps_its_exact_name_across_rebind_without_merging_aliases() {
        let db = Store::memory().unwrap();
        let literal = |number: i64| {
            use crate::semantic_plan::{
                identity::{BaseIdentity, BuiltinKind},
                values::{Completed, StaticType, Value as V},
                Expr,
            };
            let cell = db
                .cell_put(&CellFormula {
                    operation: crate::storage::cell_operation::Operation::Literal(number.into()),
                    inputs: vec![],
                })
                .unwrap();
            let expression = Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: number.into(),
                },
            }));
            db.cell_complete(
                &cell,
                &Completed::new(
                    V::Literal { expression },
                    StaticType::Literal(crate::semantic_plan::Type::Base(BaseIdentity::Builtin(
                        BuiltinKind::Number,
                    ))),
                )
                .unwrap(),
            )
            .unwrap();
            cell
        };
        let old = literal(1);
        let new = literal(2);
        let key = CellNameKey::object("core", "a");
        for name in ["a", "b"] {
            db.cell_bind(
                "core",
                name,
                &CellName {
                    source: None,
                    cell: old.clone(),
                    metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                },
            )
            .unwrap();
        }
        let bind = |input: DimensionInput| {
            let value = MemoValue::Symbolic {
                input,
                shape: crate::lua_boundary::LogicalShape::Dimension,
                view: None,
                    local_fields: false,
                construction: None,
            };
            let mut handles = Vec::new();
            serde_json::to_value(
                argument(
                    Vec::new(),
                    value,
                    &mut |input| match input {
                        DimensionInput::Name { key } => Ok(CellInput::Name(key)),
                        DimensionInput::Cell { cell } => Ok(CellInput::Cell(cell)),
                        _ => unreachable!(),
                    },
                    &mut handles,
                )
                .unwrap(),
            )
            .unwrap()
        };
        let a = bind(DimensionInput::Name { key: key.clone() });
        assert!(db
            .cell_retarget_candidate(&key, "fixture", &old, &new)
            .unwrap());
        assert_eq!(a, bind(DimensionInput::Name { key: key.clone() }));
        assert_ne!(
            a,
            bind(DimensionInput::Name {
                key: CellNameKey::object("core", "b")
            })
        );
        assert_ne!(a, bind(DimensionInput::Cell { cell: old }));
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
        let key = CallableKey {
            module: "consumer".into(),
            selector: "returned".into(),
        };
        let save_code = |opaque| {
            db.save_module(&modules::ModuleRecord {
                name: key.module.clone(),
                path: path.to_string_lossy().into(),
                callables: BTreeMap::from([(key.selector.clone(), test_code(&path, opaque))]),
                ..Default::default()
            })
            .unwrap()
        };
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
        path: path.to_string_lossy().into(),
        line: 1,
        last: 1,
        parameters: vec![],
        vararg: false,
        documentation: None,
        fallbacks: Default::default(),
        opaque,
    }
}

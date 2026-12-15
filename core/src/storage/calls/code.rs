//! Canonical exported Lua-call arguments and executable dependencies.
use super::*;
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::lua_boundary::{
    CallableKey, DimensionInput, MemoValue, NamespaceView,
};

#[derive(Serialize)]
enum CanonicalArgument {
    Literal(crate::datum::Datum),
    Symbol(CellInput, Option<NamespaceView>),
    Namespace(NamespaceView),
}

pub(super) fn unavailable(reason: impl std::fmt::Display) -> CoreError {
    CoreError::Invalid(format!("exported Lua memo: {reason}"))
}
fn argument(
    value: MemoValue<DimensionInput>,
    resolve: &mut impl FnMut(DimensionInput) -> Result<CellInput>,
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
            // A direct :declare result is consumed as its declaration cell.
            // Its public key omits the type and condition, and the domain can
            // move in a name wave without rerunning the caller. Ordinary
            // member reads have their own expression cell and remain eligible.
            if matches!(input, CellInput::Name(CellNameKey::Metric { .. })) {
                return Err(unavailable("metric declaration argument"));
            }
            CanonicalArgument::Symbol(input, view)
        }
        MemoValue::Namespace(view) => CanonicalArgument::Namespace(view),
        // A structural key cannot replay mutation or return the original table.
        MemoValue::List(_) | MemoValue::Map(_) => {
            return Err(unavailable("mutable Lua table argument"));
        }
        _ => return Err("invalid memo argument value".into()),
    })
}
pub(super) fn signature(
    db: &Store,
    key: &CallableKey,
    arguments: Vec<MemoValue<DimensionInput>>,
    mut resolve: impl FnMut(DimensionInput) -> Result<CellInput>,
) -> Result<String> {
    let code = db
        .module_callable(key)?
        .ok_or_else(|| unavailable("exported function is unavailable"))?;
    if code.opaque {
        return Err(unavailable("opaque closure state"));
    }
    let version = db.callable_version(&key.module)?
        .ok_or_else(|| unavailable("semantic source hash unavailable"))?;
    let arguments = arguments
        .into_iter()
        .map(|value| argument(value, &mut resolve))
        .collect::<Result<Vec<_>>>()?;
    let sdk = db
        .project
        .borrow()
        .as_ref()
        .map(|project| project.sdk_semantics_hash.clone())
        .unwrap_or_default();
    let bytes = crate::canonical::key(&(
        SEMANTICS_VERSION,
        "exact-argument-slots-v1",
        // The actual declaring module is an implicit canonical argument.
        // Its identity, not its code version, separates nominal construction.
        db.saved_name_context().map(|v| v.0),
        sdk,
        key,
        version,
        arguments,
    ))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structural_table_arguments_bypass_before_resolving_children() {
        let nested = || MemoValue::Symbolic {
            input: DimensionInput::Name {
                key: CellNameKey::object("core", "a"),
            },
            shape: crate::lua_boundary::LogicalShape::Dimension,
            view: None,
            construction: None,
        };
        for value in [
            MemoValue::List(vec![nested()]),
            MemoValue::Map(BTreeMap::from([("child".into(), nested())])),
        ] {
            let result = argument(value, &mut |_| unreachable!());
            assert!(matches!(result, Err(CoreError::Invalid(_))));
        }
    }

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
                construction: None,
            };
            serde_json::to_value(
                argument(
                    value,
                    &mut |input| match input {
                        DimensionInput::Name { key } => Ok(CellInput::Name(key)),
                        DimensionInput::Cell { cell } => Ok(CellInput::Cell(cell)),
                        _ => unreachable!(),
                    },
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
    fn unrelated_project_files_do_not_enter_an_exported_function_key() {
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
        std::fs::write(&path, "return function() return 1 end\n").unwrap();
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
        let signature = || signature(&db, &key, vec![], |_| unreachable!());
        let before = signature().unwrap();
        std::fs::write(root.join("witness"), "xxx").unwrap();
        assert_eq!(before, signature().unwrap());
        assert!(
            db.source_record(root.join("witness").to_str().unwrap())
                .unwrap()
                .is_none(),
            "files the code does not require are not source inputs"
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

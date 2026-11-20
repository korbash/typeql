//! Immutable memo output data. Logical leaves are Names, never native handles.
//! Container paths preserve aliasing and return slots; they are not cell IDs.
use super::*;
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::lua_boundary::{DimensionInput, MemoValue, OutputKey as Key};
#[cfg(test)]
use crate::semantic_plan::Type;

pub(super) type Output = MemoValue<CellNameKey>;
struct Capture<'a> {
    db: &'a Store,
    call: String,
    containers: BTreeSet<Vec<Key>>,
    anonymous: BTreeMap<CellId, CellNameKey>,
    roots: Vec<(CellNameKey, CellId)>,
}
impl Capture<'_> {
    fn leaf(&mut self, input: CellInput, path: &[Key]) -> Result<CellNameKey> {
        match input {
            CellInput::Name(key) => Ok(key),
            CellInput::Cell(cell) => {
                self.db.cell_result_required(&cell)?;
                if let Some(key) = self.anonymous.get(&cell) {
                    return Ok(key.clone());
                }
                let name = canonical_key(&path)?
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                let key = CellNameKey::Project(ProjectName::CallOutput {
                    call: self.call.clone(),
                    name,
                });
                self.anonymous.insert(cell.clone(), key.clone());
                self.roots.push((key.clone(), cell));
                Ok(key)
            }
        }
    }
    fn value(
        &mut self,
        syntax: MemoValue<DimensionInput>,
        path: Vec<Key>,
        resolve: &mut impl FnMut(DimensionInput) -> Result<CellInput>,
    ) -> Result<Output> {
        Ok(match syntax {
            MemoValue::Literal(value) => Output::Literal(value),
            MemoValue::Symbolic { input, shape, view } => {
                let key = self.leaf(resolve(input)?, &path)?;
                Output::Symbolic {
                    input: key,
                    shape,
                    view,
                }
            }
            MemoValue::Fact {
                dtype,
                literal,
                unit,
                annotated,
            } => {
                let dtype = self.leaf(resolve(dtype)?, &path)?;
                Output::Fact {
                    dtype,
                    literal,
                    unit,
                    annotated,
                }
            }
            MemoValue::Namespace(namespace) => Output::Namespace(namespace),
            MemoValue::Container {
                path: address,
                entries,
            } => {
                if path != address || !self.containers.insert(path.clone()) {
                    return Err("invalid Lua return table address".into());
                }
                let entries = entries
                    .into_iter()
                    .map(|(key, value)| {
                        let mut child = path.clone();
                        child.push(key.clone());
                        Ok((key, self.value(value, child, resolve)?))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Output::Container { path, entries }
            }
            MemoValue::Alias(path) if self.containers.contains(&path) => Output::Alias(path),
            MemoValue::Alias(_) => return Err("missing Lua return table alias".into()),
            _ => return Err("invalid memo return value".into()),
        })
    }
}
pub(super) fn capture(
    db: &Store,
    key: &str,
    caller: &NameOwner,
    results: Vec<MemoValue<DimensionInput>>,
    mut resolve: impl FnMut(DimensionInput) -> Result<CellInput>,
) -> Result<Vec<Output>> {
    let mut capture = Capture {
        db,
        call: key.into(),
        containers: BTreeSet::new(),
        anonymous: BTreeMap::new(),
        roots: Vec::new(),
    };
    let outputs = results
        .into_iter()
        .enumerate()
        .map(|(index, value)| capture.value(value, vec![Key::Return(index)], &mut resolve))
        .collect::<Result<Vec<_>>>()?;
    // No partial cache roots if a later output is unsupported.
    for (key, cell) in capture.roots {
        db.cell_put_name(
            &key,
            &CellName {
                source: None,
                cell,
                metadata: NameMetadata::new(
                    caller.clone(),
                    NameProvenance::CallResult { declaration: None },
                ),
            },
        )?;
    }
    Ok(outputs)
}

pub(super) fn cache_names(outputs: &[Output]) -> BTreeSet<CellNameKey> {
    fn collect(value: &Output, keys: &mut BTreeSet<CellNameKey>) {
        match value {
            Output::Symbolic { input: key, .. } | Output::Fact { dtype: key, .. }
                if key.call_output() =>
            {
                keys.insert(key.clone());
            }
            Output::Container { entries, .. } => {
                for (_, value) in entries {
                    collect(value, keys)
                }
            }
            _ => (),
        }
    }
    let mut keys = BTreeSet::new();
    for value in outputs {
        collect(value, &mut keys)
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lua_boundary::{LogicalShape, LuaScalar};
    use serde_json::json;
    fn module(db: &Store, name: &str) {
        db.save_module(&crate::storage::modules::ModuleRecord {
            name: name.into(),
            path: format!("/{name}.lua"),
            code: "fixture".into(),
            exports: vec![],
            requires: vec![],
            conservative: vec![],
            ..Default::default()
        })
        .unwrap();
    }
    fn expression(db: &Store) -> CellId {
        use crate::semantic_plan::{
            identity::{BaseIdentity, BuiltinKind},
            values::{Completed, StaticType, Value as V},
            Expr,
        };
        let cell = db
            .cell_put(&CellFormula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(7),
                ),
                inputs: vec![],
            })
            .unwrap();
        let value = V::Literal {
            expression: Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: json!(7) },
            })),
        };
        db.cell_complete(
            &cell,
            &Completed::new(
                value,
                StaticType::Literal(Type::Base(BaseIdentity::Builtin(BuiltinKind::Number))),
            )
            .unwrap(),
        )
        .unwrap();
        cell
    }
    #[test]
    fn literals_containers_aliases_and_nil_keep_their_data_shape() {
        let db = Store::memory().unwrap();
        let table = MemoValue::Container {
            path: vec![Key::Return(0)],
            entries: vec![
                (
                    Key::Number("1".into()),
                    MemoValue::Literal(Some(LuaScalar::Integer(0))),
                ),
                (Key::Number("2".into()), MemoValue::Literal(None)),
                (
                    Key::String("flag".into()),
                    MemoValue::Literal(Some(LuaScalar::Boolean(false))),
                ),
                (
                    Key::String("empty".into()),
                    MemoValue::Literal(Some(LuaScalar::String(String::new()))),
                ),
            ],
        };
        let outputs = capture(
            &db,
            "key",
            &NameOwner::from_module("caller"),
            vec![table, MemoValue::Alias(vec![Key::Return(0)])],
            |_| unreachable!(),
        )
        .unwrap();
        let Output::Container { path, entries } = &outputs[0] else {
            panic!("container lost")
        };
        assert_eq!(path, &vec![Key::Return(0)]);
        assert_eq!(entries.len(), 4);
        let values = entries
            .iter()
            .map(|(key, value)| {
                (
                    key,
                    match value {
                        Output::Literal(value) => serde_json::to_value(value).unwrap(),
                        _ => panic!("literal type lost"),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(values[&Key::Number("1".into())], json!(0));
        assert_eq!(values[&Key::Number("2".into())], serde_json::Value::Null);
        assert_eq!(values[&Key::String("flag".into())], json!(false));
        assert_eq!(values[&Key::String("empty".into())], json!(""));
        assert!(matches!(&outputs[1],Output::Alias(path)if path==&vec![Key::Return(0)]));
        let restored: Vec<Output> = decode(&encode(&outputs).unwrap()).unwrap();
        assert_eq!(
            canonical_key(&outputs).unwrap(),
            canonical_key(&restored).unwrap()
        );
        assert!(cache_names(&outputs).is_empty());
    }
    #[test]
    fn anonymous_aliases_share_one_cache_name_and_caller_roots_retire_atomically() {
        let db = Store::memory().unwrap();
        let code_root = std::env::temp_dir().join(format!(
            "typeql-memo-callers-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&code_root).unwrap();
        let path = code_root.join("factory.lua");
        std::fs::write(&path, "return function() return 1 end").unwrap();
        db.prepare(code_root.to_str().unwrap(), "engine").unwrap();
        db.file(path.to_str().unwrap()).unwrap();
        let function = crate::lua_boundary::CallableKey {
            module: "factory".into(),
            selector: "returned".into(),
        };
        db.save_module(&modules::ModuleRecord {
            name: function.module.clone(),
            path: path.to_string_lossy().into(),
            callables: BTreeMap::from([(
                function.selector.clone(),
                super::super::code::test_code(&path, false),
            )]),
            ..Default::default()
        })
        .unwrap();
        let signature = || {
            super::super::code::signature(&db, &function, vec![], |_| unreachable!())
                .unwrap()
                .0
        };
        let cell = expression(&db);
        let resolve = |input| match input {
            DimensionInput::Cell { cell } => Ok(CellInput::Cell(cell)),
            _ => unreachable!(),
        };
        let values = || {
            vec![
                MemoValue::Symbolic {
                    input: DimensionInput::Cell { cell: cell.clone() },
                    shape: LogicalShape::Metric,
                    view: None,
                },
                MemoValue::Symbolic {
                    input: DimensionInput::Cell { cell: cell.clone() },
                    shape: LogicalShape::Metric,
                    view: None,
                },
            ]
        };
        for name in ["a", "b"] {
            module(&db, name);
        }
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("a", true, true).unwrap();
        let first_key = signature();
        let first = capture(
            &db,
            &first_key,
            &db.name_owner(None).unwrap(),
            values(),
            resolve,
        )
        .unwrap();
        let roots = cache_names(&first);
        assert_eq!(roots.len(), 1);
        let root = roots.iter().next().unwrap();
        assert!(
            matches!((&first[0],&first[1]),(Output::Symbolic{input:a,..},Output::Symbolic{input:b,..})if a==b)
        );
        db.saved_name_scope("b", true, true).unwrap();
        // code::signature includes the actual caller module. Distinct callers
        // have distinct existing memo Names while sharing one immutable cell.
        let second_key = signature();
        assert_ne!(first_key, second_key);
        let second = capture(
            &db,
            &second_key,
            &db.name_owner(None).unwrap(),
            values(),
            resolve,
        )
        .unwrap();
        let second_root = cache_names(&second).into_iter().next().unwrap();
        assert_ne!(*root, second_root);
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        assert_eq!(db.cell_refcount(&cell).unwrap(), 2);
        assert!(db.cell_get_name(&root).unwrap().is_some());
        db.commit().unwrap();
        db.begin().unwrap();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("a", true, true).unwrap();
        assert!(
            db.cell_get_name(&root).unwrap().is_some(),
            "start of execution must not evict a continuously used memo"
        );
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        db.cell_collect_garbage().unwrap();
        assert_eq!(db.cell_refcount(&cell).unwrap(), 1);
        assert_eq!(
            db.cell_get_name(&second_root)
                .unwrap()
                .unwrap()
                .metadata
                .owner(),
            "b"
        );
        db.commit().unwrap();
        db.begin().unwrap();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("b", true, true).unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_get_name(&root).unwrap().is_none());
        assert!(db.cell_get_name(&second_root).unwrap().is_none());
        assert!(db.cell_result(&cell).unwrap().is_none());
        std::fs::remove_dir_all(code_root).unwrap();
    }
}

pub(super) fn project(
    db: &Store,
    outputs: &[Output],
    handles: &[crate::lua_boundary::ArgumentHandle],
) -> Result<Vec<MemoValue<CellInput>>> {
    fn reference(db: &Store, key: &CellNameKey) -> Result<CellInput> {
        if key.call_output() {
            let binding = db
                .cell_get_name(&key)?
                .ok_or("memo output name is absent")?;
            return Ok(CellInput::Cell(binding.cell));
        }
        Ok(CellInput::Name(key.clone()))
    }

    fn project_value(
        db: &Store,
        output: &Output,
        handles: &[crate::lua_boundary::ArgumentHandle],
    ) -> Result<MemoValue<CellInput>> {
        Ok(match output {
            Output::Symbolic {
                input: key,
                shape,
                view,
            } => {
                let input = reference(db, key)?;
                match handles
                    .iter()
                    .find(|handle| handle.input == input && handle.view == *view)
                {
                    Some(handle) => MemoValue::Argument(handle.path.clone()),
                    None => MemoValue::Symbolic {
                        input,
                        shape: *shape,
                        view: view.clone(),
                    },
                }
            }
            Output::Namespace(view) => MemoValue::Namespace(view.clone()),
            Output::Fact {
                dtype,
                literal,
                unit,
                annotated,
            } => MemoValue::Fact {
                dtype: reference(db, dtype)?,
                literal: literal.clone(),
                unit: *unit,
                annotated: *annotated,
            },
            Output::Container { path, entries } => MemoValue::Container {
                path: path.clone(),
                entries: entries
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), project_value(db, value, handles)?)))
                    .collect::<Result<Vec<_>>>()?,
            },
            Output::Literal(value) => MemoValue::Literal(value.clone()),
            Output::Alias(path) => MemoValue::Alias(path.clone()),
            _ => return Err("invalid stored memo return value".into()),
        })
    }

    outputs
        .iter()
        .map(|output| project_value(db, output, handles))
        .collect()
}

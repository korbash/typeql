//! Immutable memo output data. Logical leaves are Names, never native handles.
//! Container paths preserve aliasing and return slots; they are not cell IDs.
use super::*;
#[cfg(test)]
use crate::semantic_plan::Type;
use crate::lua_boundary::{CallOutput, DimensionInput, LogicalShape, LuaDatum, LuaScalar, NamespaceView, OutputKey as Key};

pub(in crate::storage) const CACHE_PREFIX: &str = "@project/calls/";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub(super) enum Output {
    Literal(Option<LuaScalar>),
    Fact { dtype: CellNameKey, literal: LuaDatum, unit: bool, #[serde(default)] annotated: bool },
    Namespace(NamespaceView),
    Name { key: CellNameKey, shape: LogicalShape, view: Option<NamespaceView> },
    Container {
        path: Vec<Key>,
        entries: Vec<(Key, Output)>,
    },
    Alias(Vec<Key>),
}
struct Capture<'a> {
    db: &'a Store,
    namespace: String,
    containers: BTreeMap<u64, Vec<Key>>,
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
                let key = CellNameKey {domain:None,
                    namespace: self.namespace.clone(),
                    name,
                };
                self.anonymous.insert(cell.clone(), key.clone());
                self.roots.push((key.clone(), cell));
                Ok(key)
            }
        }
    }
    fn value(
        &mut self,
        syntax: CallOutput,
        path: Vec<Key>,
        resolve: &mut impl FnMut(DimensionInput) -> Result<CellInput>,
    ) -> Result<Output> {
        Ok(match syntax {
            CallOutput::Literal(value) => Output::Literal(value),
            CallOutput::Symbolic { input, shape, view } => {
                let key = self.leaf(resolve(input)?, &path)?;
                Output::Name { key, shape, view }
            }
            CallOutput::Fact { dtype, literal, unit, annotated } => {
                let dtype = self.leaf(resolve(dtype)?, &path)?;
                Output::Fact { dtype, literal, unit, annotated }
            }
            CallOutput::Namespace(namespace) => Output::Namespace(namespace),
            CallOutput::Container { id, entries } => {
                if self.containers.insert(id, path.clone()).is_some() {
                    return Err("duplicate Lua return table".into());
                }
                let entries = entries.into_iter().map(|(key, value)| {
                    let mut child = path.clone();
                    child.push(key.clone());
                    Ok((key, self.value(value, child, resolve)?))
                }).collect::<Result<Vec<_>>>()?;
                Output::Container { path, entries }
            }
            CallOutput::Alias(id) => Output::Alias(self.containers.get(&id)
                .ok_or("missing Lua return table alias")?.clone()),
        })
    }
}
pub(super) fn capture(
    db: &Store,
    key: &str,
    caller: &str,
    results: Vec<CallOutput>,
    mut resolve: impl FnMut(DimensionInput) -> Result<CellInput>,
) -> Result<Vec<Output>> {
    let mut capture = Capture {
        db,
        namespace: format!("{CACHE_PREFIX}{key}"),
        containers: BTreeMap::new(),
        anonymous: BTreeMap::new(),
        roots: Vec::new(),
    };
    let outputs = results.into_iter().enumerate()
        .map(|(index, value)| capture.value(value, vec![Key::Return(index)], &mut resolve))
        .collect::<Result<Vec<_>>>()?;
    // No partial cache roots if a later output is unsupported.
    for (key, cell) in capture.roots {
        db.cell_bind(
            &key.namespace,&key.storage_name(),
            &CellName {source:None,
                cell,
                metadata: NameMetadata {
                    declared_by: Some(caller.into()), kind: Some(NameKind::CallOutput),
                    declaration_phase: Some(DeclarationPhase::from_factory(db.saved_name_owner.borrow().as_ref().is_some_and(|(_, factory)| *factory))),
                    ..Default::default()
                },
            },
        )?;
    }
    Ok(outputs)
}

pub(super) fn cache_names(outputs: &[Output]) -> BTreeSet<CellNameKey> {
    fn collect(value: &Output, keys: &mut BTreeSet<CellNameKey>) {
        match value {
            Output::Name { key, .. } | Output::Fact { dtype: key, .. } if key.namespace.starts_with(CACHE_PREFIX) => {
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
            .cell_put(&CellFormula { operation: crate::storage::cell_operation::Operation::Literal(crate::storage::cell_operation::Datum::Integer(7)), inputs: vec![] })
            .unwrap();
        let value = V::Literal {
            expression: Expr::Node(Box::new(crate::formula::Expression::Literal {
                meta: Default::default(),
                value: json!(7),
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
        let table = CallOutput::Container { id: 1, entries: vec![
            (Key::Number("1".into()), CallOutput::Literal(Some(LuaScalar::Integer(0)))),
            (Key::Number("2".into()), CallOutput::Literal(None)),
            (Key::String("flag".into()), CallOutput::Literal(Some(LuaScalar::Boolean(false)))),
            (Key::String("empty".into()), CallOutput::Literal(Some(LuaScalar::String(String::new())))),
        ]};
        let outputs = capture(&db, "key", "caller", vec![table, CallOutput::Alias(1)], |_| unreachable!()).unwrap();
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
        let code_root=std::env::temp_dir().join(format!("typeql-memo-callers-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&code_root).unwrap();let path=code_root.join("factory.lua");std::fs::write(&path,"return function() return 1 end").unwrap();
        db.prepare(code_root.to_str().unwrap(),"engine").unwrap();db.file(path.to_str().unwrap()).unwrap();
        let function=crate::lua_boundary::CallableKey{module:"factory".into(),selector:"returned".into()};
        db.save_module(&modules::ModuleRecord {name:function.module.clone(),path:path.to_string_lossy().into(),
            callables:BTreeMap::from([(function.selector.clone(),super::super::code::test_code(&path,false))]),..Default::default()}).unwrap();
        let signature = || super::super::code::signature(&db, &function, vec![], |_| unreachable!()).unwrap().0;
        let cell = expression(&db);
        let resolve = |input| match input {
            DimensionInput::Cell { cell } => Ok(CellInput::Cell(cell)),
            _ => unreachable!(),
        };
        let values = || vec![CallOutput::Symbolic { input: DimensionInput::Cell { cell: cell.clone() }, shape: LogicalShape::Metric, view:None },
            CallOutput::Symbolic { input: DimensionInput::Cell { cell: cell.clone() }, shape: LogicalShape::Metric, view:None }];
        for name in ["a", "b"] {
            module(&db, name);
        }
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("a", true, true).unwrap();
        let first_key=signature();
        let first = capture(&db, &first_key, "a", values(), resolve).unwrap();
        let roots = cache_names(&first);
        assert_eq!(roots.len(), 1);
        let root = roots.iter().next().unwrap();
        assert!(matches!((&first[0],&first[1]),(Output::Name{key:a,..},Output::Name{key:b,..})if a==b));
        db.saved_name_scope("b", true, true).unwrap();
        // code::signature includes the actual caller module. Distinct callers
        // have distinct existing memo Names while sharing one immutable cell.
        let second_key=signature();assert_ne!(first_key,second_key);
        let second=capture(&db, &second_key, "b", values(), resolve).unwrap();
        let second_root=cache_names(&second).into_iter().next().unwrap();
        assert_ne!(*root,second_root);
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        assert_eq!(db.cell_refcount(&cell).unwrap(), 2);
        assert_eq!(
            db.cell_candidates(&root.namespace, &root.name)
                .unwrap()
                .len(),
            1
        );
        db.commit().unwrap();
        db.begin().unwrap();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("a", true, true).unwrap();
        assert!(
            db.cell_name(&root.namespace, &root.name).unwrap().is_some(),
            "start of execution must not evict a continuously used memo"
        );
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        db.cell_collect_garbage().unwrap();
        assert_eq!(db.cell_refcount(&cell).unwrap(), 1);
        assert_eq!(
            db.cell_candidates(&second_root.namespace, &second_root.name).unwrap()[0].metadata.owner(),
            "b"
        );
        db.commit().unwrap();
        db.begin().unwrap();
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("b", true, true).unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_candidates(&root.namespace, &root.name).unwrap().is_empty());
        assert!(db.cell_candidates(&second_root.namespace, &second_root.name).unwrap().is_empty());
        assert!(db.cell_result(&cell).unwrap().is_none());
        std::fs::remove_dir_all(code_root).unwrap();
    }
}


pub(super) fn project(
    db: &Store,
    outputs: &[Output],
    handles: &[crate::lua_boundary::ArgumentHandle],
) -> Result<Vec<crate::lua_boundary::ProjectedCallOutput>> {
    use crate::lua_boundary::ProjectedCallOutput as Projected;

    fn reference(db: &Store, key: &CellNameKey) -> Result<CellInput> {
        if key.namespace.starts_with(CACHE_PREFIX) {
            let binding = db.cell_name(&key.namespace, &key.storage_name())?.ok_or("memo output name is absent")?;
            return Ok(CellInput::Cell(binding.cell));
        }
        Ok(CellInput::Name(key.clone()))
    }

    fn project_value(db: &Store, output: &Output, handles: &[crate::lua_boundary::ArgumentHandle])
        -> Result<Projected>
    {
        Ok(match output {
            Output::Name { key, shape, view } => {
                let input = reference(db, key)?;
                match handles.iter().find(|handle| handle.input == input && handle.view == *view) {
                    Some(handle) => Projected::Argument(handle.path.clone()),
                    None => Projected::Symbolic { input, shape: *shape, view: view.clone() },
                }
            }
            Output::Namespace(view) => Projected::Namespace(view.clone()),
            Output::Fact { dtype, literal, unit, annotated } => Projected::Fact {
                dtype: reference(db, dtype)?, literal: literal.clone(), unit: *unit, annotated: *annotated,
            },
            Output::Container { path, entries } => Projected::Container {
                path: path.clone(),
                entries: entries.iter().map(|(key, value)| {
                    Ok((key.clone(), project_value(db, value, handles)?))
                }).collect::<Result<Vec<_>>>()?,
            },
            Output::Literal(value) => Projected::Literal(value.clone()),
            Output::Alias(path) => Projected::Alias(path.clone()),
        })
    }

    outputs.iter().map(|output| project_value(db, output, handles)).collect()
}

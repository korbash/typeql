//! Immutable memo output data. Logical leaves are Names, never native handles.
//! Container paths preserve aliasing and return slots; they are not cell IDs.
use super::*;
use crate::semantic_plan::Type;
use crate::storage::facade::Definition;
use serde_json::Value;

pub(in crate::storage) const CACHE_PREFIX: &str = "@project/calls/";
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Key {
    Return(usize),
    String(String),
    Number(String),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub(super) enum Output {
    Literal(Value),
    Fact {
        dtype: Type,
        value: Value,
    },
    // This is only the retained SDK builder transport context, not a model.
    Project {
        name: String,
        dialect: String,
        store: String,
    },
    Namespace(String),
    Name { key:CellNameKey, source:Option<CellNameKey> },
    Container {
        path: Vec<Key>,
        entries: Vec<(Key, Output)>,
    },
    Alias(Vec<Key>),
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
        .ok_or_else(|| CoreError::Invalid(format!("missing memo output declaration {id}")))
}
fn unkey(key: &str) -> Result<Key> {
    if let Some(value) = key.strip_prefix("s:") {
        Ok(Key::String(value.into()))
    } else if let Some(value) = key.strip_prefix("n:") {
        Ok(Key::Number(value.into()))
    } else {
        Err(CoreError::Invalid("unsupported memo container key".into()))
    }
}
struct Capture<'a> {
    db: &'a Store,
    namespace: String,
    containers: BTreeMap<u64, Vec<Key>>,
    anonymous: BTreeMap<CellId, CellNameKey>,
    roots: Vec<(CellNameKey, CellId)>,
}
impl Capture<'_> {
    fn leaf(&mut self, input: CellInput, path: &[Key], source:Option<CellNameKey>) -> Result<Output> {
        match input {
            CellInput::Name(key) => Ok(Output::Name{key,source}),
            CellInput::Cell(cell) => {
                self.db.cell_result_required(&cell)?;
                if let Some(key) = self.anonymous.get(&cell) {
                    return Ok(Output::Name{key:key.clone(),source});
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
                Ok(Output::Name{key,source})
            }
        }
    }
    fn value(&mut self, id: u64, path: Vec<Key>) -> Result<Output> {
        let value = definition(self.db, id)?;
        if let Some(input) = value.memo_reference(self.db)? {
            return self.leaf(input, &path,value.name_reference().cloned());
        }
        Ok(match value {
            Definition::Literal { value } => Output::Literal(value),
            Definition::Fact { dtype, value } => {
                let Definition::Dimension { key, .. } = definition(self.db, dtype)? else {
                    return Err(CoreError::Internal(
                        "fact output has no type declaration".into(),
                    ));
                };
                let dtype = crate::context::with_sets(|sets| Type::capture(sets, &key))?;
                Output::Fact { dtype, value }
            }
            Definition::Project { name, dialect, .. } => Output::Project {
                name,
                dialect,
                store: self.db.database_id()?,
            },
            Definition::Namespace { name, .. } => Output::Namespace(name),
            Definition::Group { members } => {
                if let Some(previous) = self.containers.get(&id) {
                    return Ok(Output::Alias(previous.clone()));
                }
                self.containers.insert(id, path.clone());
                let mut entries = Vec::new();
                for (key, id) in members {
                    let key = unkey(&key)?;
                    let mut child = path.clone();
                    child.push(key.clone());
                    entries.push((key, self.value(id, child)?));
                }
                Output::Container { path, entries }
            }
            Definition::Presentation { target, .. } => return self.value(target, path),
            Definition::Function { .. } => {
                return Err(CoreError::Invalid(
                    "constructor memo output: callable value has no symbolic output codec".into(),
                ))
            }
            _ => {
                return Err(CoreError::Internal(
                    "SDK output has no immutable cell reference".into(),
                ))
            }
        })
    }
}
pub(super) fn capture(db: &Store, key: &str, caller: &str, results: &[u64]) -> Result<Vec<Output>> {
    let mut capture = Capture {
        db,
        namespace: format!("{CACHE_PREFIX}{key}"),
        containers: BTreeMap::new(),
        anonymous: BTreeMap::new(),
        roots: Vec::new(),
    };
    let outputs = results
        .iter()
        .enumerate()
        .map(|(index, id)| capture.value(*id, vec![Key::Return(index)]))
        .collect::<Result<Vec<_>>>()?;
    // No partial cache roots if a later output is unsupported.
    for (key, cell) in capture.roots {
        db.cell_bind(
            &key.namespace,&key.storage_name(),
            &CellName {source:None,
                cell,
                metadata: json!({"declared_by":caller,"kind":"call-output","declaration_phase":if db.saved_name_owner.borrow().as_ref().is_some_and(|(_,factory)|*factory){"factory"}else{"module"}}),
            },
        )?;
    }
    Ok(outputs)
}

pub(super) fn cache_names(outputs: &[Output]) -> BTreeSet<CellNameKey> {
    fn collect(value: &Output, keys: &mut BTreeSet<CellNameKey>) {
        match value {
            Output::Name{key,..} if key.namespace.starts_with(CACHE_PREFIX) => {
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
    fn save(db: &Store, body: Definition) -> u64 {
        let id = db.allocate().unwrap();
        db.save(Role::Definition, &id, &body).unwrap();
        id
    }
    fn module(db: &Store, name: &str) {
        let id = db
            .selected_id(Role::Definition, &format!("module:{name}"))
            .unwrap();
        db.save(
            Role::Definition,
            &id,
            &Definition::Module {
                display_dimension: None,
                display_view: None,
                name: name.into(),
                path: format!("/{name}.lua"),
                code: "fixture".into(),
                exports: vec![],
                barrier_reads: vec![],
                requires: vec![],
                value: None,
                conservative: vec![],
            },
        )
        .unwrap();
    }
    fn expression(db: &Store) -> (u64, CellId) {
        use crate::semantic_plan::{
            identity::{BaseIdentity, BuiltinKind},
            values::{Completed, StaticType, Value as V},
            Expr,
        };
        let cell = db
            .cell_put(&CellFormula {
                operation: "literal".into(),
                inputs: vec![],
                literals: json!(7),
            })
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
        let body = serde_json::from_value(
            json!({"kind":"Expression","cell":cell.0,"syntax":{"value":77,"dtype":78}}),
        )
        .unwrap();
        (save(db, body), cell)
    }
    #[test]
    fn literals_containers_aliases_and_nil_keep_their_data_shape() {
        let db = Store::memory().unwrap();
        let mut members = BTreeMap::new();
        for (key, value) in [
            ("n:1", json!(0)),
            ("n:2", Value::Null),
            ("s:flag", json!(false)),
            ("s:empty", json!("")),
        ] {
            members.insert(key.into(), save(&db, Definition::Literal { value }));
        }
        let group = save(&db, Definition::Group { members });
        let outputs = capture(&db, "key", "caller", &[group, group]).unwrap();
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
                        Output::Literal(value) => value.clone(),
                        _ => panic!("literal type lost"),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(values[&Key::Number("1".into())], json!(0));
        assert_eq!(values[&Key::Number("2".into())], Value::Null);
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
        let function=save(&db,serde_json::from_value(json!({"kind":"Function","path":path,"selector":"returned","native_id":null,"line":1,"last":1,"parameters":[],"vararg":false,"documentation":null,"opaque":false})).unwrap());
        let request=json!({"function_id":function,"arguments":[]});
        let (value, cell) = expression(&db);
        for name in ["a", "b"] {
            module(&db, name);
        }
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("a", true, true).unwrap();
        let first_key=super::super::code::signature(&db,&request).unwrap();
        let first = capture(&db, &first_key, "a", &[value, value]).unwrap();
        let roots = cache_names(&first);
        assert_eq!(roots.len(), 1);
        let root = roots.iter().next().unwrap();
        assert!(matches!((&first[0],&first[1]),(Output::Name{key:a,..},Output::Name{key:b,..})if a==b));
        db.saved_name_scope("b", true, true).unwrap();
        // code::signature includes the actual caller module. Distinct callers
        // have distinct existing memo Names while sharing one immutable cell.
        let second_key=super::super::code::signature(&db,&request).unwrap();assert_ne!(first_key,second_key);
        let second=capture(&db, &second_key, "b", &[value, value]).unwrap();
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
            db.cell_candidates(&second_root.namespace, &second_root.name).unwrap()[0].metadata["declared_by"],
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

/// DTO projection is transport only. The persisted Output is unchanged.
pub(super) fn project(db: &Store, outputs: &[Output]) -> Result<Vec<Value>> {
    if !crate::context::with(|c| std::ptr::eq(c.store.as_ref(), db)) {
        return Err("memo projection belongs to another store".into());
    }
    fn project_value(db: &Store, output: &Output) -> Result<Value> {
        Ok(match output {
            Output::Name{key,source} => {
                let id = crate::context::with(|c| c.module_graph.borrow().name_view(key))?;
                if let Some(source)=source {crate::context::with(|c|->Result<()> {let mut body=c.store.read_definition(id)?;body["name_reference"]=serde_json::json!(source);c.views.borrow_mut().insert(id,body);Ok(())})?;}
                json!({"kind":"Reference","value":id})
            }
            Output::Project {
                name,
                dialect,
                store,
            } => {
                if store != &db.database_id()? {
                    return Err("memo project belongs to another store".into());
                }
                let id =
                    crate::context::with(|c| c.module_graph.borrow().context_view(name, dialect))?;
                json!({"kind":"Reference","value":id})
            }
            Output::Namespace(_) => {
                return Err(CoreError::Internal(
                    "memo namespace output projection is not connected".into(),
                ))
            }
            Output::Fact { dtype, value } => {
                let dtype = crate::context::with(|c| c.module_graph.borrow().type_view(dtype))?;
                json!({"kind":"Fact","value":{"dtype":dtype,"value":value}})
            }
            Output::Container { path, entries } => {
                json!({"kind":"Container","value":{"path":path,"entries":entries.iter().map(|(key,output)|Ok((key,project_value(db,output)?))).collect::<Result<Vec<_>>>()?}})
            }
            _ => serde_json::to_value(output).map_err(|e| CoreError::Internal(e.to_string()))?,
        })
    }
    outputs
        .iter()
        .map(|output| project_value(db, output))
        .collect()
}

//! Saved module code observations, separate from immutable declaration values.
use super::facade::Definition;
use super::*;
use serde_json::{json, Value};
pub(super) const MODULES: TableDefinition<&str, u64> = TableDefinition::new("modules.by_name");
/// Executable observations live in the existing module metadata. Cell exports
/// are symbolic references; importing them does not observe their current value.
#[derive(Deserialize)]
struct ModuleRecord {
    path: String,
    code: String,
    value: Option<u64>,
    #[serde(default)]
    display_dimension: Option<CellInput>,
    #[serde(default)]
    display_view: Option<crate::scope::Import>,
}
fn module_record(db: &Store, id: u64) -> Result<Option<ModuleRecord>> {
    db.record_bytes(Role::Definition, &id)?
        .map(|(_, bytes)| decode::<Record<ModuleRecord>>(&bytes))
        .transpose()
        .map(|row| row.filter(|row| !row.deleted).map(|row| row.body))
}
pub(super) fn cell_exports(db: &Store, id: u64, seen: &mut HashSet<u64>) -> Result<bool> {
    if !seen.insert(id) {
        return Ok(true);
    }
    let Some((_, bytes)) = db.record_bytes(Role::Definition, &id)? else {
        return Ok(false);
    };
    let row: Record<Definition> = decode(&bytes)?;
    if row.deleted {
        return Ok(false);
    }
    Ok(match row.body {
        Definition::Project { .. }
        | Definition::Dimension { .. }
        | Definition::Expression { .. }
        | Definition::Metric { .. } => true,
        Definition::Module {display_dimension:Some(_),..} => true,
        Definition::Module {
            value: Some(value), ..
        } => cell_exports(db, value, seen)?,
        Definition::Group { members } | Definition::Namespace { members, .. } => {
            let mut cells = true;
            for member in members.values() {
                cells &= cell_exports(db, *member, seen)?;
            }
            cells
        }
        _ => false,
    })
}
pub(super) fn code_version(db: &Store, path: &str, seen: &mut HashSet<String>) -> Result<String> {
    if !seen.insert(path.into()) {
        return Ok(String::new());
    }
    let Some(mut file) = db.source_record(path)? else {
        return Ok(String::new());
    };
    let mut imports = std::collections::BTreeMap::new();
    for name in db.code_policy(&mut file)?.imports {
        let Some(id) = db.find_selected_id(Role::Definition, &format!("module:{name}"))? else {
            imports.insert(name, None);
            continue;
        };
        if cell_exports(db, id, &mut HashSet::new())? {
            continue;
        }
        if let Some(module) = module_record(db, id)? {
            imports.insert(name, Some(code_version(db, &module.path, seen)?));
        }
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(canonical_key(&(file.semantic_hash, imports))?)
    ))
}

pub(super) fn evaluate(db: &Store, request: &Value) -> Result<Value> {
    let method = request["method"].as_str().unwrap_or("");
    if method == "module_work" {
        let graph_modules = crate::module_graph::saved_wave_modules(request["finalize"]==true)?;
        let entries = read!(db, tx, {
            let table = match tx.open_table(MODULES) {
                Ok(t) => t,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
                Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
            };
            let entries = table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    entry
                        .map(|(name, id)| (name.value().to_owned(), id.value()))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(entries)
        })?;
        let selection = request["modules"].as_array();
        let requested = selection.or_else(|| request["roots"].as_array());
        let requested_ids = requested
            .into_iter()
            .flatten()
            .filter_map(|row| row["name"].as_str())
            .map(|name| {
                Ok((
                    name.to_owned(),
                    db.selected_id(Role::Definition, &format!("module:{name}"))?,
                ))
            })
            .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
        let mut candidates = entries
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        if let Some(requested) = requested {
            if selection.is_some() {
                candidates.retain(|name, _| requested_ids.contains_key(name));
            }
            for row in requested {
                if let Some(name) = row["name"].as_str() {
                    candidates.insert(name.into(), requested_ids[name]);
                }
            }
        }
        for name in request["exclude"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !graph_modules.contains(name) {candidates.remove(name); }
        }
        let mut pending = std::collections::BTreeMap::new();
        for (name, id) in candidates {
            let planned = requested.and_then(|rows| rows.iter().find(|row| row["name"] == name));
            let row = module_record(db, id)?;
            let path = planned
                .and_then(|row| row["path"].as_str())
                .or_else(|| row.as_ref().map(|row| row.path.as_str()));
            let Some(path) = path else { continue };
            let current = code_version(db, path, &mut HashSet::new())?;
            if !graph_modules.contains(&name) && row
                .as_ref()
                .is_some_and(|row| row.path == path && row.code == current)
            {
                continue;
            }
            if db
                .source_record(path)?
                .is_none_or(|file| file.active_hash.is_none())
            {
                continue;
            }
            let mut file = db.source_record(path)?.ok_or("missing module source")?;
            let requires = db.code_policy(&mut file)?.imports;
            let inputs = requires
                .iter()
                .filter_map(|name| {
                    db.find_selected_id(Role::Definition, &format!("module:{name}"))
                        .transpose()
                })
                .collect::<Result<Vec<_>>>()?;
            pending.insert(
                id,
                json!({"id":id,"name":name,"path":path,"inputs":inputs,
                "exists":row.is_some(),"affects_project":true,"force":graph_modules.contains(&name)}),
            );
        }
        let mut ordered = Vec::new();
        while !pending.is_empty() {
            let ready = pending
                .iter()
                .filter(|(_, row)| {
                    !row["inputs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64)
                        .any(|id| pending.contains_key(&id))
                })
                .map(|(&id, _)| id)
                .collect::<Vec<_>>();
            if ready.is_empty() {
                for (_, mut row) in pending {
                    row["cycle"] = json!(true);
                    ordered.push(row)
                }
                break;
            }
            for id in ready {
                ordered.push(pending.remove(&id).unwrap());
            }
        }
        return Ok(json!(ordered));
    }
    let name = request["name"].as_str().ok_or("missing module name")?;
    let path = request["path"].as_str().ok_or("missing module path")?;
    let id = db.selected_id(Role::Definition, &format!("module:{name}"))?;
    if method == "module_get" {
        db.file(path)?;
        db.observe_module_sources(name)?;
        let mut file = db.source_record(path)?.ok_or("missing module source")?;
        if !file.syntax.is_empty() && !file.localized {
            let previous = db
                .record_bytes(Role::Definition, &id)?
                .map(|(_, bytes)| decode::<Record<Definition>>(&bytes))
                .transpose()?;
            if let Some(Record {
                body: Definition::Module { value, .. },
                ..
            }) = previous
            {
                return Ok(json!({"id":id,"value":value,"last_good":true}));
            }
            return Err(format!("Syntax error cannot be localized in {path}").into());
        }
        let mut policy = db.code_policy(&mut file)?;
        policy.conservative = policy
            .module_conservative
            .take()
            .unwrap_or(policy.conservative);
        let cached = module_record(db, id)?;
        let current = code_version(db, path, &mut HashSet::new())?;
        if !db.read_only && cached.as_ref().is_none_or(|row|row.path!=path || row.code!=current) {
            // Record the current attempt before Lua can fail. Otherwise repair
            // to the previous successful bytes looks unchanged after restart.
            // Keep current ownership until the existing execution scope retires
            // it; successful module_put supplies the new exported Lua value.
            db.save(Role::Definition, &id, &Definition::Module {
                display_dimension: None,
                display_view: None,
                name:name.into(), path:path.into(), code:current.clone(), value:None,
                exports:db.cell_module_exports(name)?, barrier_reads:db.module_barrier_reads(name)?,
                requires:policy.imports.clone(), conservative:policy.conservative.clone(),
            })?;
            index_module(db,name,file.id,id)?;
        }
        // Ordinary imports can progress independently of a failed saved
        // factory. Registry construction owns the saved-builder guard.
        return Ok(match cached {
            Some(ModuleRecord {
                value,
                display_dimension,
                display_view,
                path: cached_path,
                code,
                ..
            }) if cached_path == path && code == current => {
                json!({"id":id,"value":value,"display_dimension":display_dimension,"display_view":display_view,"policy":policy})
            }
            _ => json!({"id":id,"policy":policy}),
        });
    }
    if method != "module_put" {
        return Err("unknown module operation".into());
    }
    let conservative = serde_json::from_value(request["conservative"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("module policy: {e}")))?;
    let mut source = db.source_record(path)?.ok_or("missing module source")?;
    let requires = if let Some(values) = request["requires"].as_array() {
        values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    } else if source.syntax.is_empty() {
        db.code_policy(&mut source)?.imports
    } else {
        source
            .source
            .as_deref()
            .map(typeql_protocol::lua::module_policy)
            .map(|policy| policy.imports)
            .unwrap_or_default()
    };
    let display_dimension:Option<CellInput>=serde_json::from_value(request["display_dimension"].clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
    let display_dimension=match display_dimension {
        Some(CellInput::Cell(cell))=> {
            let key=CellNameKey{domain:None,namespace:"@project/module-returns".into(),name:name.into()};
            db.cell_bind(&key.namespace,&key.name,&CellName{source:None,cell,metadata:json!({"declared_by":name,"declaration_phase":"module","definition":{"path":path,"line":1}})})?;
            Some(CellInput::Name(key))
        },
        other=>other,
    };
    let code = code_version(db, path, &mut HashSet::new())?;
    db.save(
        Role::Definition,
        &id,
        &Definition::Module {
            display_dimension: display_dimension.clone(),
            display_view: serde_json::from_value(request["display_view"].clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?,
            name: name.into(),
            path: path.into(),
            code,
            exports: db.cell_module_exports(name)?,
            barrier_reads: db.module_barrier_reads(name)?,
            requires,
            // Code observations belong to the workspace, but values of a
            // disposable project must never become durable module exports.
            value: if display_dimension.is_some() {None}else {Some(request["value"].as_u64().ok_or("missing module value")?)
                .filter(|id| !crate::project_stores::temporary(*id))},
            conservative,
        },
    )?;
    index_module(db,name,source.id,id)?;
    Ok(json!(id))
}

fn index_module(db:&Store,name:&str,file_id:u64,id:u64)->Result<()> {
    db.write(|tx| {
        tx.open_table(MODULES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .insert(name, id)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        tx.open_multimap_table(source::MODULE_FILES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .insert(file_id, id)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        Ok(())
    })?;
    Ok(())
}

impl Store {
    pub(crate) fn module_return(&self,path:&str)->Result<Option<(CellInput,Option<crate::scope::Import>)>> {
        let path=self.canonical_file_path(path);
        for row in self.module_inventory()?["modules"].as_array().into_iter().flatten() {
            if row["path"].as_str().map(|p|self.canonical_file_path(p)).as_deref()!=Some(path.as_str()) {continue;}
            let Some(file)=self.source_record(row["path"].as_str().ok_or("missing module path")?)? else {return Ok(None)};
            if file.disk_hash.is_none() {return Ok(None);}
            // A previous return is not evidence that it is independent of a
            // syntax error in the current saved file. Refuse the whole return.
            if !file.syntax.is_empty() {return Err("saved file has syntax errors; returned dimension is unavailable".into());}
            let name=row["name"].as_str().ok_or("missing module name")?;
            let Some(id)=self.find_selected_id(Role::Definition,&format!("module:{name}"))? else {continue};
            if let Some(Definition::Module{display_dimension:Some(value),display_view,..})=self.load(Role::Definition,&id)? {return Ok(Some((value,display_view)));}
        }
        Ok(None)
    }

    /// A cached execution still reads the saved source of its imported code.
    /// These are command-local conflict guards, with no persisted record edges.
    pub(super) fn observe_module_sources(&self, name: &str) -> Result<()> {
        if self.read_only { return Ok(()); }
        let closure = self.module_closure(&json!({"module":name}))?;
        for file in closure["files"].as_array().into_iter().flatten() {
            if let Some(path) = file["path"].as_str() { self.file(path)?; }
        }
        Ok(())
    }
    pub(super) fn module_barrier_reads(&self, name: &str) -> Result<Vec<cells::users::ModuleRead>> {
        if let Some(reads)=self.name_draft.borrow().as_ref().and_then(|draft|draft.barrier_reads.get(name)) { return Ok(reads.iter().cloned().collect()); }
        let Some(id)=self.find_selected_id(Role::Definition,&format!("module:{name}"))? else { return Ok(vec![]) };
        let Some((_,bytes))=self.record_bytes(Role::Definition,&id)? else { return Ok(vec![]) };
        Ok(match decode::<Record<Definition>>(&bytes)?.body {Definition::Module{barrier_reads,..}=>barrier_reads,_=>vec![]})
    }
    pub(super) fn module_save_barrier_reads(&self, name: &str, reads: Vec<cells::users::ModuleRead>) -> Result<()> {
        let Some(id)=self.find_selected_id(Role::Definition,&format!("module:{name}"))? else { return Ok(()) };
        let Some((_,bytes))=self.record_bytes(Role::Definition,&id)? else { return Ok(()) };
        let mut row=decode::<Record<Definition>>(&bytes)?;
        if let Definition::Module{barrier_reads,..}=&mut row.body { if *barrier_reads!=reads { *barrier_reads=reads;self.save(Role::Definition,&id,&row.body)?; } }
        Ok(())
    }
    pub(super) fn module_export_names(&self, name: &str) -> Result<Vec<CellNameKey>> {
        let Some(id) = self.find_selected_id(Role::Definition, &format!("module:{name}"))? else {
            return Ok(Vec::new());
        };
        let Some((_, bytes)) = self.record_bytes(Role::Definition, &id)? else {
            return Ok(Vec::new());
        };
        Ok(match decode::<Record<Definition>>(&bytes)?.body {
            Definition::Module { exports, .. } => exports,
            _ => Vec::new(),
        })
    }
    pub(super) fn module_save_exports(&self, name: &str, exports: Vec<CellNameKey>) -> Result<()> {
        let Some(id) = self.find_selected_id(Role::Definition, &format!("module:{name}"))? else {
            return Ok(());
        };
        let Some((_, bytes)) = self.record_bytes(Role::Definition, &id)? else {
            return Ok(());
        };
        let mut row = decode::<Record<Definition>>(&bytes)?;
        if let Definition::Module {
            exports: previous, ..
        } = &mut row.body
        {
            if *previous != exports {
                *previous = exports;
                self.save(Role::Definition, &id, &row.body)?;
            }
        }
        Ok(())
    }
}

impl Store {
    /// Editor reads require an existing saved model module, including modules
    /// which only read Names and publish no exports of their own.
    pub(crate) fn source_has_module(&self, path: &str) -> Result<bool> {
        let Some(file) = self.source_record(path)? else { return Ok(false); };
        let ids = read!(self, tx, {
            let modules = tx.open_multimap_table(source::MODULE_FILES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut ids = Vec::new();
            for id in modules.get(file.id)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                ids.push(id.map_err(|e| crate::CoreError::Storage(e.to_string()))?.value());
            }
            Ok(ids)
        })?;
        for id in ids {
            if module_record(self, id)?.is_some() { return Ok(true); }
        }
        Ok(false)
    }

    pub(crate) fn module_inventory(&self) -> Result<Value> {
        #[derive(Deserialize)]
        struct ModuleHeader {
            path: String,
            #[serde(default)]
            requires: Vec<String>,
            #[serde(default)]
            conservative: Vec<String>,
        }
        read!(self, tx, {
            let names = match tx.open_table(MODULES) {
                Ok(t) => t,
                Err(redb::TableError::TableDoesNotExist(_)) => return Ok(json!({"modules":[]})),
                Err(e) => return Err(crate::CoreError::Storage(e.to_string())),
            };
            let objects = tx
                .open_table(OBJECTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut rows = Vec::new();
            for row in names
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (name, id) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let header = objects
                    .inspect(id.value(), |bytes| {
                        decode::<Record<ModuleHeader>>(bytes)
                            .map_err(|e| redb::StorageError::Corrupted(e.to_string()))
                    })
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if let Some(header) = header.filter(|header| !header.deleted) {
                    let body = header.body;
                    rows.push(json!({"name":name.value(),"path":body.path,"requires":body.requires,"conservative":body.conservative}));
                }
            }
            Ok(json!({"modules":rows}))
        })
    }



}

impl Store {
    /// Public declaration sources are indexed by their mutable Name owner,
    /// independently of the module which invoked a constructor or any SDK facade.
    pub(crate) fn source_export_names(&self, path: &str) -> Result<Vec<CellNameKey>> {
        let owners=read!(self,tx,{
            let mut owners=Vec::new();
            if let Some(file)=tx.open_table(FILE_PATHS).map_err(|e|crate::CoreError::Storage(e.to_string()))?.get(path).map_err(|e|crate::CoreError::Storage(e.to_string()))? {
                let regions=tx.open_table(source::REGIONS).map_err(|e|crate::CoreError::Storage(e.to_string()))?;
                for row in tx.open_multimap_table(source::REGION_FILES).map_err(|e|crate::CoreError::Storage(e.to_string()))?.get(file.value()).map_err(|e|crate::CoreError::Storage(e.to_string()))? {
                    if let Some(region)=regions.get(row.map_err(|e|crate::CoreError::Storage(e.to_string()))?.value()).map_err(|e|crate::CoreError::Storage(e.to_string()))? {
                        owners.push(decode::<source::Region>(region.value())?.owner);
                    }
                }
            }
            Ok(owners)
        })?;
        let mut names=std::collections::BTreeSet::new();
        for owner in owners {
            let source::RegionOwner::Name{key,declared_by}=owner else {continue};
            if self.cell_candidates(&key.namespace,&key.storage_name())?.iter().any(|candidate|candidate.metadata["declared_by"].as_str().unwrap_or("")==declared_by
                && candidate.metadata["definition"]["path"].as_str().is_some_and(|definition|self.canonical_file_path(definition)==self.canonical_file_path(path))) {names.insert(key);}
        }
        Ok(names.into_iter().collect())
    }
    pub(crate) fn module_closure(&self, request: &Value) -> Result<Value> {
        let roots = read!(self, tx, {
            let mut roots = Vec::new();
            if let Some(name) = request["module"].as_str() {
                if let Some(row) = tx
                    .open_table(MODULES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(name)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    roots.push(row.value());
                }
            } else if let Some(path) = request["path"].as_str() {
                if let Some(id) = tx
                    .open_table(FILE_PATHS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(path)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    for row in tx
                        .open_multimap_table(source::MODULE_FILES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .get(id.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    {
                        roots.push(
                            row.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                .value(),
                        );
                    }
                }
            }
            Ok(roots)
        })?;
        let conservative = roots.is_empty();
        let mut todo = roots;
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some((_, bytes)) = self.record_bytes(Role::Definition, &id)? {
                let row: Record<Definition> = decode(&bytes)?;
                if let Definition::Module { path, requires, .. } = row.body {
                    if let Some(file) = self.source_record(&path)? {
                        files.push(json!({"path":file.path,"hash":file.semantic_hash}));
                    }
                    for name in requires {
                        if let Some(id) = self.find_selected_id(Role::Definition, &format!("module:{name}"))? {
                            todo.push(id);
                        }
                    }
                }
            }
        }
        Ok(json!({"files":files,"conservative":conservative}))
    }
}

#[cfg(test)]
mod code_observation_tests {
    use super::*;
    struct Fixture {
        root: std::path::PathBuf,
        db: std::rc::Rc<Store>,
        child: std::path::PathBuf,
        parent: std::path::PathBuf,
    }
    impl Fixture {
        fn new(export: Definition) -> Self {
            let root = std::env::temp_dir().join(format!(
                "typeql-module-code-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&root).unwrap();
            let child = root.join("child.lua");
            let parent = root.join("parent.lua");
            std::fs::write(&child, "return 1\n").unwrap();
            std::fs::write(&parent, "local child=require('child');return child\n").unwrap();
            let db = Store::memory().unwrap();
            db.prepare(root.to_str().unwrap(), "engine").unwrap();
            db.file(child.to_str().unwrap()).unwrap();
            db.file(parent.to_str().unwrap()).unwrap();
            let value = db.allocate().unwrap();
            db.save(Role::Definition, &value, &export).unwrap();
            evaluate(&db,&json!({"method":"module_put","name":"child","path":child,"value":value,"requires":[],"conservative":[]})).unwrap();
            Self {
                root,
                db,
                child,
                parent,
            }
        }
        fn version(&self) -> String {
            code_version(&self.db, self.parent.to_str().unwrap(), &mut HashSet::new()).unwrap()
        }
        fn edit(&self) {
            self.db.commit().unwrap();
            std::fs::write(&self.child, "return 2\n").unwrap();
            self.db.start_command().unwrap();
            self.db
                .prepare(self.root.to_str().unwrap(), "engine")
                .unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    fn namespace() -> Definition {
        serde_json::from_value(json!({"kind":"Namespace","project":1,"native_id":2,"name":"demo","imports":[],"members":{},"definitions":{},"title":null,"description":null,"layer":null})).unwrap()
    }
    #[test]
    fn first_failed_module_preserves_direct_reads_and_repeated_get_is_noop() {
        let fixture=Fixture::new(namespace());let db=&fixture.db;
        let path=fixture.root.join("fresh.lua");std::fs::write(&path,"return true").unwrap();
        let request=json!({"method":"module_get","name":"fresh","path":path});
        evaluate(db,&request).unwrap();let writes=db.row_writes.get();
        evaluate(db,&request).unwrap();assert_eq!(db.row_writes.get(),writes,"existing module registration is read-only");
        db.saved_names_begin("fresh").unwrap();db.saved_name_scope("fresh",false,true).unwrap();
        let scope=crate::scope::FileScope::default();let cell=db.cell_put(&cells::Formula{operation:"scope".into(),inputs:vec![],literals:json!(scope)}).unwrap();
        db.cell_complete(&cell,&crate::semantic_plan::values::Completed::new(crate::semantic_plan::values::Value::Scope(scope),crate::semantic_plan::values::StaticType::Scope).unwrap()).unwrap();
        db.cell_observe_module_read(cells::Input::Cell(cell.clone())).unwrap();db.saved_name_failure("fresh",false).unwrap();
        db.cell_names_finish().unwrap();db.saved_names_end();db.commit().unwrap();db.begin().unwrap();
        assert_eq!(db.module_barrier_reads("fresh").unwrap().len(),1);assert_eq!(db.cell_refcount(&cell).unwrap(),1);
        db.saved_names_begin("fresh").unwrap();db.saved_name_scope("fresh",false,true).unwrap();
        assert!(db.module_barrier_reads("fresh").unwrap().is_empty());assert!(db.cell_users(&cell).unwrap().is_empty());
    }
    #[test]
    fn cell_exports_do_not_change_consumer_executable_version() {
        let fixture = Fixture::new(namespace());
        let before = fixture.version();
        fixture.edit();
        assert_eq!(before, fixture.version());
    }
    #[test]
    fn scalar_import_changes_consumer_executable_version() {
        let fixture = Fixture::new(Definition::Literal { value: json!(1) });
        let before = fixture.version();
        fixture.edit();
        assert_ne!(before, fixture.version());
    }
    #[test]
    fn callable_import_changes_consumer_executable_version() {
        let callable=serde_json::from_value(json!({"kind":"Function","native_id":null,"selector":"helper","path":"helper.lua","line":1,"last":1,"parameters":[],"vararg":false,"documentation":null})).unwrap();
        let fixture = Fixture::new(callable);
        let before = fixture.version();
        fixture.edit();
        assert_ne!(before, fixture.version());
    }
    #[test]
    fn absent_export_descriptor_is_not_a_cell_export() {
        let db = Store::memory().unwrap();
        assert!(!cell_exports(&db, 123, &mut HashSet::new()).unwrap());
        let id = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &id,
            &Definition::Module {
                display_dimension: None,
                display_view: None,
                name: "unknown".into(),
                path: "missing.lua".into(),
                code: "unknown".into(),
                exports: vec![],
                barrier_reads: vec![],
                requires: vec![],
                value: None,
                conservative: vec![],
            },
        )
        .unwrap();
        assert!(!cell_exports(&db, id, &mut HashSet::new()).unwrap());
    }
}

#[cfg(test)]
mod returned_dimension_tests {
    use super::*;
    use crate::semantic_plan::{Type,identity::{BaseIdentity,BuiltinKind},values::{Completed,StaticType,SetPlan,Value as OwnedValue}};
    #[test]
    fn anonymous_module_return_uses_export_users_and_retires_with_its_module() {
        let root=std::env::temp_dir().join(format!("typeql-return-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();let path=root.join("model.lua");std::fs::write(&path,"return true\n").unwrap();
        let db=Store::memory().unwrap();db.prepare(root.to_str().unwrap(),"engine").unwrap();db.file(path.to_str().unwrap()).unwrap();
        let dtype=Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        let cell=db.cell_put(&CellFormula{operation:"anonymous-return-fixture".into(),inputs:vec![],literals:json!(1)}).unwrap();
        db.cell_complete(&cell,&Completed::new(OwnedValue::Set{plan:SetPlan::Static(dtype.clone()),source:None},StaticType::Set(dtype)).unwrap()).unwrap();
        db.saved_names_begin("model").unwrap();db.saved_name_scope("model",false,true).unwrap();
        evaluate(&db,&json!({"method":"module_put","name":"model","path":path,"display_dimension":CellInput::Cell(cell.clone()),"requires":[],"conservative":[]})).unwrap();
        db.cell_names_finish().unwrap();db.saved_names_end();db.cell_collect_garbage().unwrap();
        assert_eq!(db.cell_refcount(&cell).unwrap(),1);
        let (CellInput::Name(key),_)=db.module_return(path.to_str().unwrap()).unwrap().unwrap() else {panic!("return must retain a live Name")};
        assert!(db.cell_module_exports("model").unwrap().contains(&key));assert_eq!(db.cell_name(&key.namespace,&key.name).unwrap().unwrap().cell,cell);
        let cached=evaluate(&db,&json!({"method":"module_get","name":"model","path":path})).unwrap();assert_eq!(cached["display_dimension"],json!(CellInput::Name(key.clone())));assert!(cached["value"].is_null());
        db.saved_names_begin("model").unwrap();db.saved_name_scope("model",false,true).unwrap();
        let value=db.allocate().unwrap();db.save(Role::Definition,&value,&Definition::Literal{value:json!(true)}).unwrap();
        evaluate(&db,&json!({"method":"module_put","name":"model","path":path,"value":value,"requires":[],"conservative":[]})).unwrap();
        db.cell_names_finish().unwrap();db.saved_names_end();db.cell_collect_garbage().unwrap();
        assert!(db.cell_name(&key.namespace,&key.name).unwrap().is_none());assert!(db.cell_formula(&cell).unwrap().is_none());assert!(db.module_return(path.to_str().unwrap()).unwrap().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}

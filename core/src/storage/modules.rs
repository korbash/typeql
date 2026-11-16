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
        if cached.is_none() && !db.read_only {
            // A first execution can fail after observing a barrier. Its existing
            // Module row must already own the direct facts needed to detach
            // ModuleUsers on retry; successful module_put supplies the value.
            db.save(Role::Definition, &id, &Definition::Module {
                name:name.into(), path:path.into(), code:current.clone(), value:None,
                exports:Vec::new(), barrier_reads:Vec::new(),
                requires:policy.imports.clone(), conservative:policy.conservative.clone(),
            })?;
            index_module(db,name,file.id,id)?;
        }
        // Ordinary imports can progress independently of a failed saved
        // factory. Registry construction owns the saved-builder guard.
        return Ok(match cached {
            Some(ModuleRecord {
                value,
                path: cached_path,
                code,
                ..
            }) if cached_path == path && code == current => {
                json!({"id":id,"value":value,"policy":policy})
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
    let code = code_version(db, path, &mut HashSet::new())?;
    db.save(
        Role::Definition,
        &id,
        &Definition::Module {
            name: name.into(),
            path: path.into(),
            code,
            exports: db.cell_module_exports(name)?,
            barrier_reads: db.module_barrier_reads(name)?,
            requires,
            // Code observations belong to the workspace, but values of a
            // disposable project must never become durable module exports.
            value: Some(request["value"].as_u64().ok_or("missing module value")?)
                .filter(|id| !crate::project_stores::temporary(*id)),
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
    /// Editor declarations follow saved source regions and current Name users,
    /// including exports created by a constructor for its calling module.
    pub(crate) fn source_export_names(&self, path: &str) -> Result<Vec<CellNameKey>> {
        let owners = read!(self, tx, {
            let mut owners = Vec::new();
            if let Some(file) = tx.open_table(FILE_PATHS).map_err(|e| crate::CoreError::Storage(e.to_string()))?.get(path).map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                let regions = tx.open_table(source::REGIONS).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                for row in tx.open_multimap_table(source::REGION_FILES).map_err(|e| crate::CoreError::Storage(e.to_string()))?.get(file.value()).map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                    let id = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?.value();
                    if let Some(region) = regions.get(id).map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                        owners.push(decode::<source::Region>(region.value())?.owner);
                    }
                }
            }
            Ok(owners)
        })?;
        let mut names = std::collections::BTreeSet::new();
        let modules = read!(self, tx, {
            let mut ids = Vec::new();
            if let Some(file) = tx.open_table(FILE_PATHS).map_err(|e| crate::CoreError::Storage(e.to_string()))?.get(path).map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                for row in tx.open_multimap_table(source::MODULE_FILES).map_err(|e| crate::CoreError::Storage(e.to_string()))?.get(file.value()).map_err(|e| crate::CoreError::Storage(e.to_string()))? {
                    ids.push(row.map_err(|e| crate::CoreError::Storage(e.to_string()))?.value());
                }
            }
            Ok(ids)
        })?;
        for module in modules {
            if let Some((_, bytes)) = self.record_bytes(Role::Definition, &module)? {
                let row: Record<Definition> = decode(&bytes)?;
                if !row.deleted {
                    if let Definition::Module {exports, ..} = row.body { names.extend(exports); }
                }
            }
        }
        for owner in owners {
            let Some((_, bytes)) = self.record_bytes(Role::Definition, &owner)? else { continue };
            let row: Record<Definition> = decode(&bytes)?;
            if row.deleted { continue; }
            let cell = match row.body {
                Definition::Dimension { cell, .. } | Definition::Expression { cell, .. }
                | Definition::Metric { cell, .. } => cell,
                _ => None,
            };
            let Some(cell) = cell.map(CellId) else { continue };
            for user in self.cell_users(&cell)? {
                if let CellUser::Name { key, declared_by } = user {
                    if self.cell_candidates(&key.namespace, &key.name)?.iter().any(|candidate|
                        candidate.cell == cell && candidate.metadata["declared_by"].as_str() == Some(&declared_by)) {
                        names.insert(key);
                    }
                }
            }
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

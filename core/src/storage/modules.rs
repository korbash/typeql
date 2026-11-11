//! Module rebuild units depend on child results, not their flattened file trees.
use super::facade::Definition;
use super::*;
use serde_json::{json, Value};
pub(super) const MODULES: TableDefinition<&str, u64> = TableDefinition::new("modules.by_name");
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_an_input_preserves_proofs_for_import_pruning() {
        let root = std::env::temp_dir().join(format!(
            "typeql-module-proofs-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let child = root.join("child.lua");
        let parent = root.join("parent.lua");
        std::fs::write(&child, "return 1\n").unwrap();
        std::fs::write(&parent, "return require('child')\n").unwrap();
        let db = Store::memory().unwrap();
        db.prepare(root.to_str().unwrap(), "engine").unwrap();
        let child_file = db.file(child.to_str().unwrap(), None).unwrap();
        let parent_file = db.file(parent.to_str().unwrap(), None).unwrap();
        let value = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &value,
            &Definition::Literal { value: json!(1) },
        )
        .unwrap();
        let publish = |name: &str, path: &Path, inputs: Vec<u64>| {
            evaluate(&db, &json!({"method":"module_put","name":name,"path":path,"value":value,"inputs":inputs,"conservative":[]})).unwrap()
        };
        let child_id = publish("child", &child, vec![child_file]).as_u64().unwrap();
        let parent_id = publish("parent", &parent, vec![parent_file, child_id])
            .as_u64()
            .unwrap();
        db.commit().unwrap();
        std::fs::write(&child, "local unused=2\nreturn 1\n").unwrap();
        db.start_command().unwrap();
        db.prepare(root.to_str().unwrap(), "engine").unwrap();
        db.start_command().unwrap();
        assert!(db.saved_checks(parent_id).unwrap().is_some());
        publish("child", &child, vec![child_file]);
        let work = evaluate(&db, &json!({"method":"module_work"})).unwrap();
        assert_eq!(
            work,
            json!([]),
            "An unchanged export must prune its importer"
        );
        db.commit().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
pub(super) fn evaluate(db: &Store, request: &Value) -> Result<Value> {
    let method = request["method"].as_str().unwrap_or("");
    if method == "module_work" {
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
            candidates.remove(name);
        }
        let mut pending = std::collections::BTreeMap::new();
        let project_roots = request["project"]
            .as_str()
            .map(|name| {
                let mut roots = vec![db.selected_id(Role::Definition, &format!("module:{name}"))?];
                if let Some(registry) = db.find_selected_id(Role::Definition, name)? {
                    roots.push(registry);
                }
                Ok::<_, crate::CoreError>(roots)
            })
            .transpose()?;
        // Conservative units invalidate their consumers before selecting work.
        for &id in candidates.values() {
            let conservative = read!(db, tx, {
                let table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| decode::<Record<Value>>(r.value()))
                    .transpose()?
                    .is_some_and(|r| {
                        r.body["conservative"]
                            .as_array()
                            .is_some_and(|v| !v.is_empty())
                    }))
            })?;
            if conservative && db.overlay.is_none() {
                db.invalidate(&[id])?;
            }
        }
        // Module selection needs the import/export proof graph. Runtime
        // observations inside construction calls are checked by the following
        // recalculation phase, after these module inputs have settled.
        db.check_roots(&candidates.values().copied().collect::<Vec<_>>())?;
        for (name, id) in candidates {
            let planned = requested.and_then(|rows| rows.iter().find(|row| row["name"] == name));
            let row = read!(db, tx, {
                let table = tx
                    .open_table(OBJECTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(table
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| decode::<Record<Value>>(r.value()))
                    .transpose()?)
            })?;
            let path_changed = planned.is_some_and(|planned| {
                row.as_ref()
                    .is_none_or(|row| row.body["path"] != planned["path"])
            });
            if !path_changed && (!db.invalidated(id)? || db.check_current(id)?) {
                continue;
            }
            if row.as_ref().is_some_and(|row| row.deleted) {
                let path = planned
                    .and_then(|p| p["path"].as_str())
                    .or_else(|| row.as_ref().and_then(|r| r.body["path"].as_str()));
                if path
                    .map(|path| db.source_record(path))
                    .transpose()?
                    .flatten()
                    .is_none_or(|file| file.active_hash.is_none())
                {
                    continue;
                }
            }
            let path = planned
                .map(|p| p["path"].clone())
                .or_else(|| row.as_ref().map(|r| r.body["path"].clone()))
                .unwrap_or(Value::Null);
            let inputs = row
                .as_ref()
                .map(|r| r.body["inputs"].clone())
                .unwrap_or_else(|| json!([]));
            let mut inputs = inputs.as_array().cloned().unwrap_or_default();
            if let Some(planned) = planned {
                for dependency in planned["requires"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some(id) = requested_ids.get(dependency) {
                        if !inputs.contains(&json!(id)) {
                            inputs.push(json!(id));
                        }
                    }
                }
            }
            let mut work =
                json!({"id":id,"name":name,"path":path,"inputs":inputs,"exists":row.is_some()});
            if let Some(roots) = &project_roots {
                work["affects_project"] = json!(read!(db, tx, {
                    let reverse = tx
                        .open_multimap_table(DEPENDENTS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let mut seen = HashSet::new();
                    let mut todo = vec![id];
                    let mut reaches_project = false;
                    while let Some(dependency) = todo.pop() {
                        if roots.contains(&dependency) {
                            reaches_project = true;
                            break;
                        }
                        if !seen.insert(dependency) {
                            continue;
                        }
                        for dependent in reverse
                            .get(dependency)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        {
                            todo.push(
                                dependent
                                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                                    .value(),
                            );
                        }
                    }
                    Ok(reaches_project)
                })?);
            }
            pending.insert(id, work);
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
        db.file(path, None)?;
        let file = db.source_record(path)?;
        if file.as_ref().is_some_and(|file| !file.syntax.is_empty() && !file.localized) {
            let previous = db
                .record_bytes(Role::Definition, &id)?
                .map(|(_, bytes)| decode::<Record<Definition>>(&bytes))
                .transpose()?;
            if let Some(Record { body: Definition::Module { value, inputs, .. }, .. }) = previous {
                return Ok(json!({"id":id,"value":value,"inputs":inputs,"last_good":true,"version":db.saved_checks(id)?}));
            }
            return Err(format!("Syntax error cannot be localized in {path}").into());
        }
        // Module and constructor eligibility share one versioned source analysis.
        // Recovery must analyze its selected last_good source, not active code.
        let policy = file.and_then(|file| {
            file.constructor.filter(|_| file.syntax.is_empty()).and_then(|policy| {
                Some(typeql_protocol::lua::ModulePolicy {
                    imports: policy.imports, conservative: policy.module_conservative?,
                    ..Default::default()
                })
            }).or_else(|| {
                let source = if file.localized && !file.syntax.is_empty() { file.last_good } else { file.source };
                source.as_deref().map(typeql_protocol::lua::module_policy)
            })
        }).unwrap_or_else(|| typeql_protocol::lua::ModulePolicy {
            conservative: vec!["source unavailable".into()], ..Default::default()
        });
        let mut cached = if db.overlay.is_some() || policy.conservative.is_empty() {
            db.load::<_, Definition>(Role::Definition, &id)?
        } else { None };
        // Export reuse does not imply that every requested lexical capture is
        // current. A change wave must publish those captures before readers run.
        for offset in request["offsets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            let offset = db.canonical_offset(path, offset)?;
            let selector = format!("lexical:{}:{path}:{offset}:1", path.len());
            let scope = db.find_selected_id(Role::Definition, &selector)?;
            let current = match scope {
                Some(scope) => !db.invalidated(scope)?,
                None => false,
            };
            if !current {
                cached = None;
                break;
            }
        }
        // Ordinary imports can progress independently of a failed saved
        // factory. Registry construction owns the saved-builder guard.
        return Ok(match cached {
            Some(Definition::Module {
                value,
                inputs,
                conservative,
                path: cached_path,
                ..
            }) if (db.overlay.is_some() || conservative.is_empty()) && cached_path == path => {
                json!({"id":id,"value":value,"version":db.saved_checks(id)?,"inputs":inputs,"policy":policy})
            }
            _ => json!({"id":id,"policy":policy}),
        });
    }
    if method != "module_put" {
        return Err("unknown module operation".into());
    }
    let inputs = serde_json::from_value(request["inputs"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("module inputs: {e}")))?;
    let conservative = serde_json::from_value(request["conservative"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("module policy: {e}")))?;
    let source = db.source_record(path)?;
    let requires = if let Some(values) = request["requires"].as_array() {
        values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    } else {
        source
            .as_ref()
            .and_then(|file| file.source.as_deref())
            .map(typeql_protocol::lua::module_policy)
            .map(|policy| policy.imports)
            .unwrap_or_default()
    };
    db.save(
        Role::Definition,
        &id,
        &Definition::Module {
            name: name.into(),
            path: path.into(),
            requires,
            // Code observations belong to the workspace, but values of a
            // disposable project must never become durable module exports.
            value: Some(request["value"].as_u64().ok_or("missing module value")?)
                .filter(|id| !crate::project_stores::temporary(*id)),
            inputs,
            conservative,
        },
    )?;
    db.write(|tx| {
        tx.open_table(MODULES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .insert(name, id)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        Ok(())
    })?;
    let file = source.as_ref().ok_or("missing module source")?.id;
    db.write(|tx| {
        tx.open_multimap_table(source::MODULE_FILES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .insert(file, id)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        Ok(())
    })?;
    db.clear_failure(id)?;
    Ok(json!(id))
}

impl Store {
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
    fn descriptor_inputs_unchanged(&self, id: u64) -> Result<bool> {
        let versions = self.saved_checks(id)?;
        let Some(versions) = versions else {
            return Ok(false);
        };
        let owner = self
            .record_bytes(Role::Definition, &id)?
            .map(|(_, bytes)| decode::<Record<Value>>(&bytes))
            .transpose()?;
        let registry = owner
            .as_ref()
            .is_some_and(|row| row.body["kind"] == "Registry");
        let factory = owner
            .as_ref()
            .and_then(|row| row.body["factory_id"].as_u64());
        let references = self.reference_only(id)?;
        for (input, expected) in versions {
            if self.semantic_version(input)? == expected {
                continue;
            }
            if references
                && owner.as_ref().is_some_and(|row| {
                    matches!(row.body["kind"].as_str(), Some("Group" | "Namespace"))
                        && row.body["members"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .any(|(_, member)| member.as_u64() == Some(input))
                })
            {
                // A container holds the member's identity. Extra observed
                // inputs remain value proofs and follow the checks below.
                continue;
            }
            let safe = read!(self, tx, {
                // A source edit must execute its module. Metadata parents may
                // be resealed when only stable SDK/function references changed.
                if tx
                    .open_table(FILE_INPUTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(input)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .is_some()
                    || tx
                        .open_table(source::REGIONS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .get(input)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .is_some()
                {
                    return Ok(false);
                }
                Ok(true)
            })?;
            if !safe {
                if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                    eprintln!("typeql-propagation: descriptor {id} source input {input} changed");
                }
                return Ok(false);
            }
            if let Some((_, bytes)) = self.record_bytes(Role::Definition, &input)? {
                let row: Record<Value> = decode(&bytes)?;
                if matches!(
                    row.body["kind"].as_str(),
                    Some("Application" | "Environment" | "FileBytes" | "Literal" | "Fact")
                ) {
                    return Ok(false);
                }
                if row.body["kind"] == "Module" {
                    if !self.reference_exports(
                        row.body["value"].as_u64().unwrap_or(0),
                        &mut HashSet::new(),
                    )? {
                        return Ok(false);
                    }
                    if registry
                        && factory.is_none_or(|factory| row.body["value"].as_u64() == Some(factory))
                    {
                        // The registry stores a factory's result, rather than
                        // the factory handle. Its direct value captures must
                        // stay unchanged even when the closure can be rebound.
                        let export = row.body["value"].as_u64().unwrap_or(0);
                        if let Some((_, bytes)) = self.record_bytes(Role::Definition, &export)? {
                            let factory: Record<Value> = decode(&bytes)?;
                            for capture in factory.body["captures"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_u64)
                            {
                                if !self.reference_exports(capture, &mut HashSet::new())? {
                                    return Ok(false);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(true)
    }
    pub(super) fn reference_exports(&self, id: u64, seen: &mut HashSet<u64>) -> Result<bool> {
        if !seen.insert(id) {
            return Ok(true);
        }
        let Some((_, bytes)) = self.record_bytes(Role::Definition, &id)? else {
            return Ok(false);
        };
        let row: Record<Value> = decode(&bytes)?;
        Ok(match row.body["kind"].as_str() {
            Some("Project" | "Namespace" | "Expression" | "Metric") => true,
            // Primitive/structural types are values. A changed import from
            // String to Number changes the factory's captured value; it cannot
            // be adopted as if it were a mutable declaration with a stable ID.
            Some("Dimension") => row.body["owner"]["project"].is_u64() && row.body["alias"] != true,
            Some("Module") => {
                self.reference_exports(row.body["value"].as_u64().unwrap_or(0), seen)?
            }
            Some("Function") => {
                row.body["opaque"] != true
                    && row.body["literals"]
                        .as_object()
                        .is_none_or(|m| m.is_empty())
            }
            Some("Group") => {
                let mut safe = true;
                for id in row.body["members"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(_, id)| id.as_u64())
                {
                    safe &= self.reference_exports(id, seen)?;
                }
                safe
            }
            _ => false,
        })
    }
    /// Reseal metadata which holds references, not evaluated Lua values. This
    /// lets a parent module and the project registry keep their construction
    /// after a child's model changes, without invoking the project factory.
    pub(super) fn refresh_descriptors(&self, ids: &[u64]) -> Result<()> {
        let mut pending = std::collections::HashMap::new();
        let mut waiting = std::collections::HashMap::<u64, Vec<u64>>::new();
        let mut ready = std::collections::VecDeque::new();
        for &id in ids {
            if !self.invalidated(id)? {
                continue;
            }
            let Some((_, bytes)) = self.record_bytes(Role::Definition, &id)? else {
                continue;
            };
            let row: Record<Value> = decode(&bytes)?;
            if row.deleted
                || !matches!(
                    row.body["kind"].as_str(),
                    Some(
                        "Function"
                            | "Module"
                            | "Registry"
                            | "Group"
                            | "Project"
                            | "Namespace"
                            | "LexicalMap"
                            | "LexicalScope"
                    )
                )
            {
                continue;
            }
            if row.body["opaque"] == true
                || row.body["conservative"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty())
            {
                continue;
            }
            let dependencies = self.dependencies_of(id)?;
            let mut blocked = false;
            for &input in &dependencies {
                if input != id && self.invalidated(input)? {
                    waiting.entry(input).or_default().push(id);
                    blocked = true;
                }
            }
            if !blocked {
                ready.push_back(id);
            }
            pending.insert(id, (row, dependencies));
        }
        // Each edge wakes its parent once. Repeatedly scanning the pending
        // set makes chains of metadata quadratic and rereads blocked payloads.
        while let Some(id) = ready.pop_front() {
            let Some((row, dependencies)) = pending.get(&id) else {
                continue;
            };
            let mut blocked = false;
            for &input in dependencies {
                if input != id && self.invalidated(input)? {
                    blocked = true;
                    break;
                }
            }
            if blocked {
                continue;
            }
            if row.body["kind"] == "Module"
                && !self.reference_exports(
                    row.body["value"].as_u64().unwrap_or(0),
                    &mut HashSet::new(),
                )?
            {
                continue;
            }
            if !self.descriptor_inputs_unchanged(id)? {
                if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                    eprintln!(
                        "typeql-propagation: {} {id} needs execution",
                        row.body["kind"]
                    );
                }
                continue;
            }
            let (row, dependencies) = pending.remove(&id).unwrap();
            let definition: Definition = serde_json::from_value(row.body)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.save_batch_with_inputs(Role::Definition, &[(id, &definition)], &dependencies)?;
            self.checked.set(self.checked.get() + 1);
            ready.extend(waiting.remove(&id).into_iter().flatten());
        }
        Ok(())
    }
}

impl Store {
    /// The same observed dependency edges used by invalidation determine unit
    /// inputs. No app-side reconstruction of the require graph is needed.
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
            let input = read!(self, tx, {
                Ok(tx
                    .open_table(FILE_INPUTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .get(id)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| decode::<FileInput>(r.value()))
                    .transpose()?)
            })?;
            if let Some(input) = input {
                files.push(json!({"path":input.path,"hash":input.semantic_hash}));
            }
            todo.extend(self.dependencies_of(id)?);
        }
        Ok(json!({"files":files,"conservative":conservative}))
    }
}

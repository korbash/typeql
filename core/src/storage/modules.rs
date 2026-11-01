//! Module rebuild units depend on child results, not their flattened file trees.
use super::facade::Definition;
use super::*;
use serde_json::{json, Value};
pub(super) const MODULES: TableDefinition<&str, u64> = TableDefinition::new("modules.by_name");
pub(super) fn evaluate(db: &Store, request: &Value) -> Result<Value> {
    let method = request["method"].as_str().unwrap_or("");
    if method == "module_work" {
        // Preserve the saved builder's output cutoff. Private contexts check
        // module proofs here and their full graph once before the factory.
        if db.overlay.is_none() {
            db.check_dirty()?;
        }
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
        let requested = request["modules"].as_array();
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
            candidates.retain(|name, _| requested_ids.contains_key(name));
            for row in requested {
                if let Some(name) = row["name"].as_str() {
                    candidates.insert(name.into(), requested_ids[name]);
                }
            }
        }
        let mut pending = std::collections::BTreeMap::new();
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
            let mut scopes_current = true;
            for scope in row
                .as_ref()
                .into_iter()
                .flat_map(|r| r.body["declarations"].as_array())
                .flatten()
                .filter_map(Value::as_u64)
            {
                scopes_current &= !db.invalidated(scope)? || db.check_current(scope)?;
            }
            if !path_changed && scopes_current && (!db.invalidated(id)? || db.check_current(id)?) {
                continue;
            }
            if row.as_ref().is_some_and(|row| row.deleted) {
                continue;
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
            pending.insert(
                id,
                json!({"id":id,"name":name,"path":path,"inputs":inputs,"exists":row.is_some()}),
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
        db.file(path, None)?;
        let source = db.source_record(path)?.and_then(|file| file.source);
        let policy = source
            .as_deref()
            .map(typeql_protocol::lua::module_policy)
            .unwrap_or_else(|| typeql_protocol::lua::ModulePolicy {
                imports: Vec::new(),
                conservative: vec!["source unavailable".into()],
            });
        let mut cached = if db.overlay.is_some() || policy.conservative.is_empty() {
            db.load::<_, Definition>(Role::Definition, &id)?
        } else {
            None
        };
        if let Some(Definition::Module { declarations, .. }) = &cached {
            for &scope in declarations {
                if db.invalidated(scope)? {
                    cached = None;
                    break;
                }
            }
        }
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
        if cached.is_none() {
            db.context_compute(Some(id), Some(path))?;
        }
        return Ok(match cached {
            Some(Definition::Module {
                value,
                inputs,
                conservative,
                path: cached_path,
                ..
            }) if (db.overlay.is_some() || conservative.is_empty()) && cached_path == path => {
                json!({"id":id,"value":value,"inputs":inputs,"policy":policy})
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
    db.save(
        Role::Definition,
        &id,
        &Definition::Module {
            name: name.into(),
            path: path.into(),
            value: request["value"].as_u64().ok_or("missing module value")?,
            inputs,
            declarations: request["declarations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .collect(),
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
    db.clear_failure(id)?;
    Ok(json!(id))
}

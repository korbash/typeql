//! Memo outputs belong to a whole exported call, never to constructor steps.
use super::*;
use crate::CoreError;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
mod code;
mod outputs;
pub(super) use outputs::CACHE_PREFIX;

pub(super) const CALLS: TableDefinition<&str, &[u8]> = TableDefinition::new("cells.calls");

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    outputs: Vec<outputs::Output>,
    names: Vec<(CellNameKey, CellNameKey)>,
}
pub(super) struct Frame {
    key: String,
    caller: String,
    names: BTreeMap<(CellNameKey, CellId), CellName>,
    observed_barrier: bool,
}
impl Store {
    pub(crate) fn call_observed_barrier(&self) {
        // Every enclosing exported call ran user Lua that observed the result.
        // No enclosing call may replay that branch from memo on the next run.
        // The mark dies with the frame (including cancellation/transaction abort).
        for frame in self.call_frames.borrow_mut().iter_mut() { frame.observed_barrier=true; }
    }
    pub(super) fn capture_name(&self, scope: &str, name: &str, value: &CellName) {
        if scope.starts_with(CACHE_PREFIX) || name=="*" { return; }
        let owner = value.metadata["declared_by"].as_str().unwrap_or("");
        for frame in self.call_frames.borrow_mut().iter_mut() {
            if owner == frame.caller {
                frame.names.insert((CellNameKey {
                    namespace: scope.into(),
                    name: name.into(),
                },value.cell.clone()),value.clone());
            }
        }
    }
    fn call_begin(&self, key: &str) {
        let caller = self
            .saved_name_owner
            .borrow()
            .as_ref()
            .map(|(name, _)| name.clone())
            .unwrap_or_default();
        self.call_frames.borrow_mut().push(Frame {
            key: key.into(),
            caller,
            names: BTreeMap::new(),
            observed_barrier: false,
        });
    }
    fn call_cancel(&self, key: &str) -> Result<Frame> {
        let mut frames = self.call_frames.borrow_mut();
        if !frames.last().is_some_and(|frame| frame.key == key) {
            return Err("unbalanced exported call memo".into());
        }
        Ok(frames.pop().unwrap())
    }
    fn call_name_candidate(
        &self,
        key: &CellNameKey,
        caller: &str,
        cache: bool,
    ) -> Result<Option<CellName>> {
        let mut values = self.cell_candidates(&key.namespace, &key.name)?;
        if values.is_empty() {
            values = self.cell_previous_candidates(&key.namespace, &key.name)?;
        }
        let cells = values
            .iter()
            .map(|value| &value.cell)
            .collect::<BTreeSet<_>>();
        if cells.len() > 1 {
            return Err(CoreError::Invalid(format!(
                "ambiguous memo name {}.{}",
                key.namespace, key.name
            )));
        }
        let Some(mut value) = values.into_iter().next() else {
            return Ok(None);
        };
        self.cell_result_required(&value.cell)?;
        if cache || key.name != "*" {
            value.metadata["declared_by"] = json!(caller);
            let factory = self
                .saved_name_owner
                .borrow()
                .as_ref()
                .is_some_and(|(_, factory)| *factory);
            value.metadata["declaration_phase"] = json!(if factory { "factory" } else { "module" });
        }
        Ok(Some(value))
    }
}

pub(super) fn evaluate(db: &Store, request: &Value) -> Result<Value> {
    let method = request["method"].as_str().unwrap_or("");
    if method == "constructor_cancel" {
        db.call_cancel(
            request["key"]
                .as_str()
                .ok_or("missing constructor memo key")?,
        )?;
        return Ok(json!(true));
    }
    if method == "constructor_get" {
        if let Some(reason) = request["reason"].as_str() {
            eprintln!("constructor memo: {reason}");
            return Ok(json!({"bypass":true,"reason":reason}));
        }
        let key = match code::signature(db, request) {
            Ok(key) => key,
            Err(CoreError::Invalid(reason)) if reason.starts_with("constructor memo:") => {
                eprintln!("{reason}");
                return Ok(json!({"bypass":true,"reason":reason}));
            }
            Err(error) => return Err(error),
        };
        if db.call_frames.borrow().iter().any(|frame| frame.key == key) {
            return Err(CoreError::Invalid(
                "recursive exported call with identical arguments".into(),
            ));
        }
        let saved: Option<Saved> = read!(db, tx, {
            tx.open_table(CALLS)
                .map_err(|e| CoreError::Storage(e.to_string()))?
                .get(key.as_str())
                .map_err(|e| CoreError::Storage(e.to_string()))?
                .map(|data| decode(data.value()))
                .transpose()
        })?;
        if let Some(saved) = saved {
            let caller = db
                .saved_name_owner
                .borrow()
                .as_ref()
                .map(|(name, _)| name.clone())
                .unwrap_or_default();
            let mut available = true;
            let mut bindings = Vec::new();
            let mut domains = BTreeMap::new();
            for (public,cache) in &saved.names {
                match db.call_name_candidate(cache,&caller,true)? {
                    Some(value)=>{
                        let mut cache_value=value.clone();
                        let mut public_value=value;
                        // Presentation remains in ordinary current Name candidates,
                        // never in the immutable memo entry.
                        let current=db.cell_candidates(&public.namespace,&public.name)?;
                        let current=if current.is_empty(){db.cell_previous_candidates(&public.namespace,&public.name)?}else{current};
                        if let Some(current)=current.iter().find(|value|value.metadata["declared_by"]==caller).or_else(||current.first()) {
                            // Memo outputs are logical Names. Reattach only this
                            // call's saved dimension transport views before a raw
                            // metric output asks for its source adapter.
                            if let Some(facade) = current.metadata["facade"].as_u64() {
                                let spec = db.read_definition(facade)?;
                                if spec["kind"] == "Dimension"
                                    && spec["cell"].as_str() == Some(public_value.cell.0.as_str())
                                    && spec["owner"]["value"].is_u64()
                                {
                                    domains.insert(facade, spec);
                                }
                            }
                            for key in ["definition","doc","bindings","facade","order"] {
                                if matches!(key,"facade"|"order") && public.namespace!=PROJECT_NAMESPACES {continue;}
                                if let Some(value)=current.metadata.get(key){public_value.metadata[key]=value.clone();cache_value.metadata[key]=value.clone();}
                            }
                        }
                        bindings.push((cache.clone(),cache_value));
                        bindings.push((public.clone(),public_value));
                    }
                    None=>available=false,
                }
            }
            for name in outputs::cache_names(&saved.outputs) {
                let cache=true;
                match db.call_name_candidate(&name, &caller, cache)? {
                    Some(value) => bindings.push((name, value)),
                    None => available = false,
                }
            }
            if available {
                for (facade, spec) in domains {
                    crate::context::with(|c| c.module_graph.borrow_mut().restore(&json!({
                        "ref":format!("@typeql:memo-domain:{facade}"),"id":facade,"spec":spec
                    })))?;
                }
                for (name, value) in bindings {
                    db.cell_bind(&name.namespace, &name.name, &value)?;
                }
                let namespaces = db
                    .cell_members(PROJECT_NAMESPACES)?
                    .into_iter()
                    .filter_map(|(_, value)| value.metadata["facade"].as_u64())
                    .collect::<Vec<_>>();
                return Ok(
                    json!({"key":key,"hit":true,"outputs":outputs::project(db,&saved.outputs)?,"namespaces":namespaces,"handles":code::argument_handles(db,request)?}),
                );
            }
            // Collected internal cache roots evict the memo. There is no
            // readiness/proof check and no saved Cell/native result to replay.
            db.write(|tx| {
                tx.open_table(CALLS)
                    .map_err(|e| CoreError::Storage(e.to_string()))?
                    .remove(key.as_str())
                    .map_err(|e| CoreError::Storage(e.to_string()))?;
                Ok(())
            })?;
        }
        db.call_begin(&key);
        return Ok(json!({"key":key,"hit":false}));
    }
    if method != "constructor_put" {
        return Err("unknown constructor memo request".into());
    }
    let key = request["key"]
        .as_str()
        .ok_or("missing constructor memo key")?;
    let frame = db.call_cancel(key)?;
    // Re-execution must actually cross the barrier and re-read its Lua value.
    if frame.observed_barrier { return Ok(json!({"stored":false})); }
    let results: Vec<u64> = serde_json::from_value(request["results"].clone())
        .map_err(|e| CoreError::Invalid(format!("invalid constructor output references: {e}")))?;
    let outputs = outputs::capture(db, key, &frame.caller, &results)?;
    let mut names=Vec::new();
    for ((public,initial),mut value) in frame.names {
        // A produced declaration is rooted independently of its mutable public
        // binding. Borrowed Name outputs do not enter this map.
        let name=format!("declaration/{:x}",Sha256::digest(canonical_key(&(&public,initial))?));
        let cache=CellNameKey {namespace:format!("{CACHE_PREFIX}{key}"),name};
        if let Some(metadata)=value.metadata.as_object_mut() {
            // Namespace code descriptors are existing mutable transport metadata.
            // Stripping their facade would overwrite the public Name with an
            // unusable descriptor on replay. It is never a logical cache key.
            for key in ["facade","declaration","returns","type"] {if public.namespace!=PROJECT_NAMESPACES || key!="facade" {metadata.remove(key);}}
            // Preserve real declaration flags; the cache namespace/key already
            // identifies this call root and aliases must not invent nominality.
        }
        db.cell_bind(&cache.namespace,&cache.name,&value)?;
        names.push((public,cache));
    }
    let saved = Saved { outputs, names };
    let bytes = encode(&saved)?;
    db.write(|tx| {
        tx.open_table(CALLS)
            .map_err(|e| CoreError::Storage(e.to_string()))?
            .insert(key, bytes.as_slice())
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        db.row_writes.set(db.row_writes.get() + 1);
        db.row_write_bytes
            .set(db.row_write_bytes.get() + bytes.len() as u64);
        db.changed.set(true);
        Ok(())
    })?;
    Ok(json!({"stored":true}))
}

#[cfg(test)]
mod barrier_tests {
    use super::*;
    #[test]
    fn rollback_discards_observed_frames_before_the_next_call() {
        let db=Store::memory().unwrap();db.call_begin("failed");db.call_observed_barrier();db.abort().unwrap();
        assert!(db.call_frames.borrow().is_empty());db.begin().unwrap();db.call_begin("retry");
        assert!(!db.call_cancel("retry").unwrap().observed_barrier);
    }
    #[test]
    fn an_actual_inner_barrier_prevents_memo_for_every_active_outer_call() {
        let db=Store::memory().unwrap();
        db.call_begin("outer");db.call_begin("inner");
        db.call_observed_barrier();
        assert!(db.call_cancel("inner").unwrap().observed_barrier);
        assert!(db.call_cancel("outer").unwrap().observed_barrier);
    }
}

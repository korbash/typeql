//! Memo outputs belong to a whole exported call, never to constructor steps.
use super::*;
use crate::CoreError;
use crate::lua_boundary::{CallMemo, CallStart, DimensionInput};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
mod code;
mod outputs;
pub(super) use outputs::CACHE_PREFIX;

pub(super) const CALLS: TableDefinition<&str, &[u8]> = TableDefinition::new("calls");

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    inputs: modules::CodeInputs,
    outputs: Vec<outputs::Output>,
    names: Vec<(CellNameKey, CellNameKey)>,
}
pub(super) struct Frame {
    key: String,
    caller: String,
    pub(super) inputs: modules::CodeInputs,
    names: BTreeMap<(CellNameKey, CellId), CellName>,
}
impl Store {
    pub(super) fn capture_name(&self, scope: &str, name: &str, value: &CellName) {
        if scope.starts_with(CACHE_PREFIX) || name=="*" { return; }
        let owner = value.metadata["declared_by"].as_str().unwrap_or("");
        for frame in self.call_frames.borrow_mut().iter_mut() {
            if owner == frame.caller {
                frame.names.insert((CellNameKey {domain:None,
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
            inputs: Default::default(),
            names: BTreeMap::new(),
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
        let mut values = self.cell_candidates(&key.namespace,&key.storage_name())?;
        if values.is_empty() {
            values = self.cell_previous_candidates(&key.namespace,&key.storage_name())?;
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

impl Store {
    pub(crate) fn start_exported_call(
        &self,
        request: CallStart,
        resolve: impl FnMut(DimensionInput) -> Result<CellInput>,
    ) -> Result<CallMemo> {
        let db = self;
        let bypass = |reason: String| {
            eprintln!("exported Lua memo: {reason}");
            CallMemo::Bypass { bypass: true, reason }
        };
        if let Some(reason) = request.reason {
            return Ok(bypass(reason));
        }
        let (key, handles) = match code::signature(db, &request.code, request.arguments, resolve) {
            Ok(signature) => signature,
            Err(CoreError::Invalid(reason)) => return Ok(bypass(reason)),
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
            let mut available = saved.inputs == saved.inputs.current(db)?;
            let mut bindings = Vec::new();
            for (public,cache) in &saved.names {
                match db.call_name_candidate(cache,&caller,true)? {
                    Some(value)=>{
                        let mut cache_value=value.clone();
                        let mut public_value=value;
                        // Presentation remains in ordinary current Name candidates,
                        // never in the immutable memo entry.
                        let current=db.cell_candidates(&public.namespace,&public.storage_name())?;
                        let current=if current.is_empty(){db.cell_previous_candidates(&public.namespace,&public.storage_name())?}else{current};
                        if let Some(current)=current.iter().find(|value|value.metadata["declared_by"]==caller).or_else(||current.first()) {
                            for key in ["definition","doc","bindings","facade","order"] {
                                if matches!(key,"facade"|"order") {continue;}
                                if let Some(value)=current.metadata.get(key){public_value.metadata[key]=value.clone();cache_value.metadata[key]=value.clone();}
                            }
                        }
                        bindings.push((cache.clone(),cache_value));
                        if !public.namespace.starts_with('@') {db.cell_check_export(&public.namespace,&public.storage_name(),None,&Value::Null)?;}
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
                saved.inputs.observe(db)?;
                saved.inputs.record_in_caller(db);
                for (name, value) in bindings {
                    db.cell_bind(&name.namespace,&name.storage_name(), &value)?;
                }
                let outputs = outputs::project(db, &saved.outputs, &handles)?;
                return Ok(CallMemo::Hit { key, hit: true, outputs });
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
        Ok(CallMemo::Miss { key, hit: false })
    }

    pub(crate) fn cancel_exported_call(&self, key: &str) -> Result<()> {
        self.call_cancel(key).map(|_| ())
    }
    pub(crate) fn memo_definition_reference(
        &self,
        id: u64,
        resolve_type: impl FnOnce(&str) -> Result<CellId>,
    ) -> Result<Option<CellInput>> {
        code::definition(self, id)?.memo_reference(self, resolve_type)
    }

    pub(crate) fn finish_exported_call(
        &self,
        request: crate::lua_boundary::CallFinish,
        resolve: impl FnMut(crate::lua_boundary::DimensionInput) -> Result<CellInput>,
    ) -> Result<()> {
        let key = request.key;
        let frame = self.call_cancel(&key)?;
        let outputs = outputs::capture(self, &key, &frame.caller, request.results, resolve)?;
        let mut names=Vec::new();
        for ((public,initial),mut value) in frame.names {
            // A produced declaration is rooted independently of its mutable public
            // binding. Borrowed Name outputs do not enter this map.
            let name=format!("declaration/{:x}",Sha256::digest(canonical_key(&(&public,initial))?));
            let cache=CellNameKey {domain:None,namespace:format!("{CACHE_PREFIX}{key}"),name};
            if let Some(metadata)=value.metadata.as_object_mut() {
                for key in ["facade", "declaration", "returns", "type"] { metadata.remove(key); }
                // Preserve real declaration flags; the cache namespace/key already
                // identifies this call root and aliases must not invent nominality.
            }
            self.cell_bind(&cache.namespace,&cache.name,&value)?;
            names.push((public,cache));
        }
        let saved = Saved { inputs: frame.inputs, outputs, names };
        let bytes = encode(&saved)?;
        self.write(|tx| {
            tx.open_table(CALLS)
                .map_err(|e| CoreError::Storage(e.to_string()))?
                .insert(key.as_str(), bytes.as_slice())
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + bytes.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        Ok(())
    }
}

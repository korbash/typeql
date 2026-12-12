//! Memo outputs belong to a whole exported call, never to constructor steps.
use super::*;
use crate::lua_boundary::{CallMemo, CallStart, DimensionInput};
use crate::CoreError;
use std::collections::{BTreeMap, BTreeSet};
mod code;
mod outputs;

pub(super) const CALLS: TableDefinition<&str, &[u8]> = TableDefinition::new("calls");

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    inputs: modules::CodeInputs,
    outputs: Vec<outputs::Output>,
    names: Vec<(CellNameKey, CellNameKey)>,
    diagnostics: BTreeSet<CellNameKey>,
}
pub(super) struct Frame {
    arity: usize,
    key: String,
    caller: NameOwner,
    pub(super) inputs: modules::CodeInputs,
    names: BTreeMap<CellNameKey, CellName>,
    diagnostics: BTreeSet<CellNameKey>,
}
impl Store {
    pub(super) fn capture_name(&self, key: &CellNameKey, value: &CellName) {
        if key.call_output() || matches!(key, CellNameKey::Project(ProjectName::Composition(_))) {
            return;
        }
        let key = match key {
            // A parked publication can move to its ordinary address without
            // reexecuting the call. Use that address in both cases.
            CellNameKey::Project(ProjectName::Parked { key, .. }) => key.as_ref(),
            _ => key,
        };
        let owner = value.metadata.owner();
        for frame in self.call_frames.borrow_mut().iter_mut() {
            if owner == frame.caller.declared_by {
                if matches!(key, CellNameKey::Diagnostic { .. }) {
                    // Track the diagnostic address without keeping a second
                    // root alive after the graph resolves a transient error.
                    frame.diagnostics.insert(key.clone());
                } else {
                    frame.names.insert(key.clone(), value.clone());
                }
            }
        }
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
        caller: &NameOwner,
    ) -> Result<Option<CellName>> {
        let value = match self.cell_get_name(key)? {
            Some(value) => Some(value),
            None => self.cell_saved_name(key)?,
        };
        let Some(mut value) = value else {
            return Ok(None);
        };
        self.require_result(&value.cell)?;
        value.metadata = value.metadata.with_owner(caller.clone());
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
        let bypass = |reason: String| CallMemo::Bypass {
            bypass: true,
            reason,
        };
        if let Some(reason) = request.reason {
            return Ok(bypass(reason));
        }
        let arity = request.arguments.len();
        let key = match code::signature(db, &request.code, request.arguments, resolve) {
            Ok(signature) => signature,
            Err(CoreError::Invalid(reason)) => return Ok(bypass(reason)),
            Err(error) => return Err(error),
        };
        let caller = db.name_owner(None)?;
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
            let mut available = saved.inputs == saved.inputs.current(db)?;
            for name in &saved.diagnostics {
                // Starting the caller retires old diagnostics in the draft.
                // If one was still active before retirement, rerun the call
                // so its diagnostic is recomputed at the current location.
                if db.cell_stored_name(name)?.is_some() || db.cell_saved_name(name)?.is_some() {
                    available = false;
                    break;
                }
            }
            let mut bindings = Vec::new();
            for (public, cache) in &saved.names {
                match db.call_name_candidate(cache, &caller)? {
                    Some(value) => {
                        let public = db.cell_current_domain_key(public, &value.cell)?;
                        let mut cache_value = value.clone();
                        let mut public_value = value;
                        public_value.metadata.restore_declaration()?;
                        // Presentation remains in ordinary current Name candidates,
                        // never in the immutable memo entry.
                        let current = db.cell_get_name(&public)?;
                        let current = if current.is_none() {
                            db.cell_saved_name(&public)?
                        } else {
                            current
                        };
                        if let Some(current) = current.filter(|name| name.metadata.owner() == caller.declared_by) {
                            public_value
                                .metadata
                                .refresh_from_publication(&current.metadata);
                            cache_value
                                .metadata
                                .refresh_from_publication(&current.metadata);
                        }
                        bindings.push((cache.clone(), cache_value));
                        // A repeated publication is diagnosed where the
                        // function publishes it, as in an unmemoized call.
                        if public.public_export() && db.cell_check_export(&public, None).is_err() {
                            return Ok(bypass(format!("{public} is already published")));
                        }
                        bindings.push((public, public_value));
                    }
                    None => available = false,
                }
            }
            for name in outputs::cache_names(&saved.outputs) {
                match db.call_name_candidate(&name, &caller)? {
                    Some(value) => bindings.push((name, value)),
                    None => available = false,
                }
            }
            if available {
                saved.inputs.record_in_caller(db)?;
                for (name, value) in bindings {
                    if matches!(name, CellNameKey::Project(ProjectName::Namespace(_))) {
                        db.cell_put_shared_name(&name, &value)?;
                    } else {
                        db.cell_put_name(&name, &value)?;
                    }
                }
                let outputs = saved
                    .outputs
                    .iter()
                    .map(|output| outputs::project(db, output))
                    .collect::<Result<_>>()?;
                return Ok(CallMemo::Hit {
                    key,
                    hit: true,
                    outputs,
                });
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
        db.call_frames.borrow_mut().push(Frame {
            arity,
            key: key.clone(),
            caller,
            inputs: Default::default(),
            names: BTreeMap::new(),
            diagnostics: BTreeSet::new(),
        });
        Ok(CallMemo::Miss { key, hit: false })
    }

    pub(crate) fn cancel_exported_call(&self, key: &str) -> Result<()> {
        self.call_cancel(key).map(|_| ())
    }
    pub(crate) fn finish_exported_call(
        &self,
        request: crate::lua_boundary::CallFinish,
        resolve: impl FnMut(crate::lua_boundary::DimensionInput) -> Result<CellInput>,
    ) -> Result<()> {
        let key = request.key;
        let frame = self.call_cancel(&key)?;
        let outputs = outputs::capture(self, &key, &frame.caller, frame.arity, request.results, resolve)?;
        let mut names = Vec::new();
        for (public, mut value) in frame.names {
            // A produced declaration is rooted independently of its mutable public
            // binding. Borrowed Name outputs do not enter this map.
            let name = format!(
                "declaration/{:x}",
                Sha256::digest(canonical_key(&public)?)
            );
            let cache = CellNameKey::Project(ProjectName::CallOutput {
                call: key.clone(),
                name,
            });
            value.metadata.blocked_metric_key = None;
            value.metadata.cache_result();
            self.cell_put_name(&cache, &value)?;
            names.push((public, cache));
        }
        let saved = Saved {
            inputs: frame.inputs,
            outputs,
            names,
            diagnostics: frame.diagnostics,
        };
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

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
    // Transporting a metric argument leaves its read pending until the
    // function uses it. Replay just those uses, independent of call identity.
    consumed: Vec<usize>,
    // A hit also consumes the private result names produced by nested
    // calls. No recursive lookup of those calls or their code is needed.
    #[serde(default)]
    nested_roots: BTreeSet<CellNameKey>,
}
pub(super) struct Frame {
    arity: usize,
    key: String,
    // The module of the called function, and the modules whose functions
    // ran inside this call without leaving a memo.
    module: String,
    closures: BTreeSet<String>,
    caller: NameOwner,
    pub(super) inputs: modules::CodeInputs,
    // The slot belongs to the call's private outputs, never to a formula
    // or a public key. The same key written again updates its original slot.
    names: BTreeMap<CellNameKey, (usize, CellName)>,
    nested_roots: BTreeSet<CellNameKey>,
    diagnostics: BTreeSet<CellNameKey>,
}
impl Store {
    /// Roots created inside a memoized call are restored with that call.
    pub(crate) fn current_call_key(&self) -> Option<String> {
        self.rebuilding()?
            .call_frames
            .borrow()
            .last()
            .map(|frame| frame.key.clone())
    }

    pub(super) fn capture_name(&self, key: &CellNameKey, value: &CellName) {
        if matches!(key, CellNameKey::Project(ProjectName::Composition(_))) {
            return;
        }
        // A shared namespace has one declaration site per module. A
        // public export may instead have both a holder and a different
        // parked candidate in this very call.
        let key = match key {
            CellNameKey::Project(ProjectName::Parked { key, .. }) if !key.single_publication() => {
                key.as_ref()
            }
            _ => key,
        };
        let owner = value.metadata.owner();
        let Some(wave) = self.rebuilding() else {
            return;
        };
        for frame in wave.call_frames.borrow_mut().iter_mut() {
            if owner == frame.caller.declared_by {
                if let CellNameKey::Project(ProjectName::CallOutput { call, .. }) = key {
                    if call != &frame.key {
                        frame.nested_roots.insert(key.clone());
                    }
                } else if matches!(key, CellNameKey::Diagnostic { .. }) {
                    // Track the diagnostic address without keeping a second
                    // root alive after the graph resolves a transient error.
                    frame.diagnostics.insert(key.clone());
                } else {
                    let slot = frame.names.len();
                    frame
                        .names
                        .entry(key.clone())
                        .and_modify(|(_, previous)| {
                            if !matches!(key, CellNameKey::Project(ProjectName::Namespace(_))) {
                                previous.clone_from(value);
                            }
                        })
                        .or_insert_with(|| (slot, value.clone()));
                }
            }
        }
    }
    fn call_cancel(&self, key: &str) -> Result<Frame> {
        let mut frames = self.writer()?.call_frames.borrow_mut();
        if !frames.last().is_some_and(|frame| frame.key == key) {
            return Err("unbalanced exported call memo".into());
        }
        Ok(frames.pop().unwrap())
    }

    /// The bodies of these modules' functions ran and left no memo: the next
    /// execution of the same caller runs them again and needs their closures.
    /// A call that leaves a memo answers for the calls nested in it.
    fn closures_needed(&self, modules: impl IntoIterator<Item = String>) {
        let Some(wave) = self.rebuilding() else {
            return;
        };
        if let Some(frame) = wave.call_frames.borrow_mut().last_mut() {
            frame.closures.extend(modules);
        } else if let Some((owner, _)) = self.saved_name_context() {
            wave.module_closures
                .borrow_mut()
                .entry(owner)
                .or_default()
                .extend(modules);
        }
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
        let module = request.code.module.clone();
        let bypass = |reason: String| {
            db.closures_needed([module.clone()]);
            CallMemo::Bypass {
                bypass: true,
                reason,
            }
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
        if db
            .writer()?
            .call_frames
            .borrow()
            .iter()
            .any(|frame| frame.key == key)
        {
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
            let mut publications = BTreeSet::new();
            for (public, cache) in &saved.names {
                match db.call_name_candidate(cache, &caller)? {
                    Some(value) => {
                        let public = db.cell_current_domain_key(public, &value.cell)?;
                        if public.single_publication() {
                            // Candidates can converge on one domain. No
                            // binding has been installed yet. Run the normal
                            // publication path to park and diagnose them.
                            if !publications.insert(public.clone()) {
                                available = false;
                                break;
                            }
                            if let Err(error) = db.cell_check_export(&public, None) {
                                if error.invalidates_command() {
                                    return Err(error);
                                }
                                // Repeating the same call must leave its first
                                // result intact. A different call gets its own
                                // result and can park behind the holder.
                                if db.cell_emitted_in_draft(&caller.declared_by, cache) {
                                    return Ok(bypass(format!("{public} is already published")));
                                }
                                available = false;
                                break;
                            }
                        }
                        let mut public_value = value;
                        public_value.metadata.restore_declaration()?;
                        // The holder at this key can be another call of the
                        // same module, even with the same cell. The output's
                        // own token has already been mapped to the current text.
                        if public.public_export() {
                            let metadata = &mut public_value.metadata;
                            if let Some(site) = metadata.definition() {
                                let doc =
                                    db.source_documentation(site, metadata.definition_token())?;
                                metadata.refresh_source_doc(doc);
                            }
                        }
                        let mut cache_value = public_value.clone();
                        cache_value.metadata.cache_result();
                        bindings.push((cache.clone(), cache_value));
                        bindings.push((public, public_value));
                    }
                    None => available = false,
                }
            }
            let mut roots = outputs::cache_names(&saved.outputs);
            roots.extend(saved.nested_roots);
            for name in roots {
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
                        if matches!(
                            name,
                            CellNameKey::LocalValidation { .. } | CellNameKey::ViewValidation { .. }
                        ) {
                            // A previously successful check can have failed
                            // in a later graph wave without rerunning Lua.
                            db.cell_publish_error(
                                &value.cell,
                                &value.metadata,
                                DiagnosticSubject::Name(name),
                            )?;
                        }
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
                    consumed: saved.consumed,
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
        db.writer()?.call_frames.borrow_mut().push(Frame {
            arity,
            key: key.clone(),
            module,
            closures: BTreeSet::new(),
            caller,
            inputs: Default::default(),
            names: BTreeMap::new(),
            nested_roots: BTreeSet::new(),
            diagnostics: BTreeSet::new(),
        });
        Ok(CallMemo::Miss { key, hit: false })
    }

    pub(crate) fn cancel_exported_call(&self, key: &str) -> Result<()> {
        let mut frame = self.call_cancel(key)?;
        frame.closures.insert(frame.module);
        self.closures_needed(frame.closures);
        Ok(())
    }
    pub(crate) fn finish_exported_call(
        &self,
        request: crate::lua_boundary::CallFinish,
        resolve: impl FnMut(crate::lua_boundary::DimensionInput) -> Result<CellInput>,
        finish_reads: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let key = request.key;
        let (caller, arity, publishes_function) = self
            .writer()?
            .call_frames
            .borrow()
            .last()
            .filter(|frame| frame.key == key)
            .map(|frame| {
                let publishes_function = frame
                    .names
                    .values()
                    .any(|(_, name)| name.metadata.is_function());
                (frame.caller.clone(), frame.arity, publishes_function)
            })
            .ok_or("unbalanced exported call memo")?;
        if request.consumed.iter().any(|&i| i == 0 || i > arity) {
            return Err("invalid consumed argument in exported call memo".into());
        }
        // Replaying the saved cells cannot reinstall an exported closure.
        // Leave no memo output roots for a call that cannot be replayed.
        if publishes_function {
            finish_reads()?;
            return self.cancel_exported_call(&key);
        }
        // Resolve every returned metric while its read scope and frame are live.
        let outputs = outputs::capture(self, &key, &caller, arity, request.results, resolve)?;
        finish_reads()?;
        let frame = self.call_cancel(&key)?;
        // A metric domain, member read or local check can be rekeyed by a
        // graph wave without running Lua. Its cache address must not depend
        // on that key, even via the key's position in the ordered map.
        // Replay in first publication order so an enclosing call sees the
        // same sequence on a nested hit and a nested miss.
        let mut declarations = frame.names.into_iter().collect::<Vec<_>>();
        declarations.sort_unstable_by_key(|(_, (slot, _))| *slot);
        let mut names = Vec::with_capacity(declarations.len());
        for (public, (slot, mut value)) in declarations {
            // A holder and its parked candidate own separate slots. Only
            // now may both record the same logical publication address.
            let public = match public {
                CellNameKey::Project(ProjectName::Parked { key, .. }) => *key,
                key => key,
            };
            let cache = CellNameKey::Project(ProjectName::CallOutput {
                call: key.clone(),
                name: format!("declaration/{slot}"),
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
            consumed: request.consumed,
            nested_roots: frame.nested_roots,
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

//! Saved recomputation and inspection requests.
use super::*;
use crate::storage::DiagnosticSubject;

struct CallbackTimer<'a> {
    start: std::time::Instant,
    total: &'a std::cell::Cell<std::time::Duration>,
}

impl Drop for CallbackTimer<'_> {
    fn drop(&mut self) {
        self.total.set(self.total.get() + self.start.elapsed());
    }
}

/// Rebind table keys, changes claims and declarations against the same
/// name view as ordinary selection in this wave.
fn reselect(
    evaluator: &mut crate::semantic_plan::evaluation::Evaluator,
    formula: &CellFormula,
    mut names: impl crate::semantic_plan::evaluation::ReadNames + Copy,
    mut fetch: impl crate::storage::ReadCells,
) -> Result<CellFormula> {
    use crate::storage::{bindings::fact, CellInput, CellNameKey, ProjectName};

    if matches!(formula.operation, Operation::Family { .. } | Operation::FamilyHistory(_) | Operation::FamilyChecks) {
        return Graph::select_family(formula, &mut names, &mut fetch);
    }

    if matches!(formula.operation, Operation::KnownKeys)
        && formula.inputs.iter().any(|i| matches!(i, CellInput::Name(CellNameKey::Project(ProjectName::Families))))
    {
        let Some(CellInput::Cell(states)) = formula.inputs.first() else {
            return Err("missing states of known objects".into());
        };
        return crate::history::known(*states, &mut names, &mut fetch);
    }

    if let Operation::ImplementationRepresentation { storage, .. } = &formula.operation {
        let mut selected = formula.clone();
        bindings::select_input_slots(storage, &mut selected.inputs, &mut fetch)?;
        bindings::select_row_slots(&mut selected.inputs, &mut fetch)?;
        bindings::select_representation_key(&mut selected.inputs, names, &mut fetch)?;
        return Ok(selected);
    }

    if matches!(formula.operation, Operation::SourceField { .. }) {
        let marker = match formula.inputs.last() {
            Some(CellInput::Name(key)) => Some(key.clone()),
            _ => None,
        };
        let target = formula.source_declared_type().ok_or("missing field type")?;
        if let Some((key, wrapper)) = Graph::field_reference(target, marker.clone(), &mut fetch)? {
            let mut selected = formula.clone();
            if let Some(cell) = Graph::history_identity_type(&key, &mut names, &mut fetch)? {
                selected.inputs[1] = CellInput::Cell(Graph::wrap_field_type(cell, wrapper)?);
                if marker.is_none() {
                    selected.inputs.push(CellInput::Name(key));
                }
            } else if marker.is_some() {
                selected.inputs.pop();
                let lookup = CellFormula {
                    operation: Operation::NamedValue {
                        key: key.clone(),
                        condition: None,
                    },
                    inputs: vec![CellInput::Name(key)],
                };
                let lookup = evaluator
                    .select_decision(
                        &lookup,
                        names,
                        &mut fetch as &mut dyn crate::storage::ReadCells,
                    )?
                    .formula;
                let named = complete_with(lookup, Some(evaluator))?;
                selected.inputs[1] = CellInput::Cell(Graph::wrap_field_type(named, wrapper)?);
            }
            // The receiver may also have changed. Recompute the declaration
            // domain just as for every other source field.
            return Ok(evaluator.select_decision(&selected, names, fetch)?.formula);
        }
    }

    if matches!(formula.operation, Operation::OneOf | Operation::History) {
        let mut selected = formula.clone();
        Graph::select_history_schema(&mut selected, &mut fetch)?;
        return Ok(selected);
    }

    if let (
        Operation::ImplementationWriter(binding),
        [CellInput::Cell(writer), CellInput::Cell(domain), CellInput::Name(CellNameKey::Project(ProjectName::ArrivalOwner(_))), ..],
    ) = (&formula.operation, formula.inputs.as_slice())
    {
        let root = fact::owner_key(*writer, &mut fetch)?;
        return bindings::arrival_claim(binding, *writer, *domain, root, |key| names.bindings(key));
    }
    Ok(evaluator.select_decision(formula, names, fetch)?.formula)
}

pub(crate) fn advance_saved_wave() -> Result<()> {
    crate::context::with(|c| {
        let start = crate::interrupt::storage_trace().then(std::time::Instant::now);
        let trace = |stage: &str| {
            if let Some(start) = start {
                eprintln!("typeql-saved-wave: stage={stage} elapsed_ms={}", start.elapsed().as_millis());
            }
        };
        let mut graph = c.module_graph.borrow_mut();
        trace("prepare_names");
        c.store.cell_names_prepare()?;
        trace("sync_roots");
        c.store.cell_sync_draft_roots()?;
        // Lua has finished. Discard anonymous recipes without live users
        // before following reverse edges from the staged declarations.
        trace("collect_garbage");
        c.store.cell_collect_garbage()?;
        trace("cells");
        let result = graph.saved_cell_wave().map(|_| ());
        trace(if result.is_ok() { "complete" } else { "failed" });
        result
    })
}

pub(crate) fn stage_saved_bindings() -> Result<()> {
    crate::context::with(|c| {
        c.store.cell_sync_draft_roots()?;
        let changed = c.store.take_cell_name_changes()?;
        if changed.is_empty() {
            return Ok(());
        }
        let evaluator = std::cell::RefCell::new(cell_evaluator()?);
        // Alias and parked-export bindings participate in the next Lua unit's
        // code selection. Formula users can wait for the definitive bindings.
        let aliases = c.store.cell_reselect_aliases(
            &changed,
            &mut |formula| {
                reselect(
                    &mut evaluator.borrow_mut(),
                    formula,
                    c.store.names(),
                    c.store.fetch(),
                )
            },
            &mut |formula| complete_with(formula, Some(&mut evaluator.borrow_mut())),
        )?;
        c.store.cell_sync_draft_roots()?;
        let mut graph = c.module_graph.borrow_mut();
        graph.saved_name_changes.extend(changed);
        graph.saved_name_changes.extend(aliases);
        graph.saved_name_changes.extend(c.store.take_cell_name_changes()?);
        Ok(())
    })
}
pub(crate) fn finish_names(c: &crate::context::CoreContext) -> Result<()> {
    c.module_graph.borrow_mut().finish_families()?;
    let outer = c.store.cell_names_outermost();
    // Nested Lua calls may still bind their anonymous results.
    if outer {
        c.store.cell_names_prepare()?;
        let mut graph = c.module_graph.borrow_mut();
        graph.saved_cell_wave()?;
        graph.publish_recoveries()?;
    }
    c.store.cell_names_finish()?;
    if outer {
        c.store.cell_collect_garbage()?;
    }
    Ok(())
}

pub(crate) fn unresolved_call(
    c: &crate::context::CoreContext,
    module: crate::ModulePath,
    call: crate::lua_boundary::DeferredCall,
) -> Result<()> {
    let message = format!("no exported Lua function {}.{}", call.namespace, call.name);
    c.store.clear_module_diagnostics(&module.name)?;
    let cell = complete(CellFormula { operation: Operation::Error(message), inputs: vec![] })?;
    let mut site = DiagnosticSite::from(call.location);
    site.code = Some(crate::storage::DiagnosticCode::ModuleFailure);
    site.related = call.chain.into_iter().map(Into::into).collect();
    c.store.cell_publish_error_subject_at(
        &cell,
        site,
        Some(NameOwner::from_module(&module.name)),
        DiagnosticSubject::ExportWait { namespace: call.namespace.clone(), name: call.name.clone() },
    )?;
    c.store.record_failed_execution(&module.name, &module.path, Some((call.namespace, call.name)))
}

pub(crate) fn module_failure(
    c: &crate::context::CoreContext,
    name: Option<&str>,
    path: &str,
    message: &str,
    dependency: Option<&str>,
) -> Result<()> {
    let mut graph = c.module_graph.borrow_mut();
    if let Some(name) = name {
        if c.store
            .record_syntax_failure(name, path, dependency, Some(message))?
        {
            return Ok(());
        }
        // This execution is discarded. Keep only the failure that caused
        // the rollback, including when its unfinished formulas lose names.
        c.store.clear_module_diagnostics(name)?;
    }
    graph.reject_module(
        None,
        crate::lua_boundary::DeclarationLocation {
            path: path.into(),
            line: 1,
        },
        Some(crate::storage::DiagnosticCode::ModuleFailure),
        name,
        message,
    )?;
    if let Some(name) = name {
        c.store
            .record_failed_execution(name, path, None)?;
    }
    Ok(())
}
impl Graph {
    pub(crate) fn saved_cell_wave(&mut self) -> Result<crate::storage::CellWave> {
        let evaluator = std::cell::RefCell::new(cell_evaluator()?);
        crate::context::with(|c| {
            c.store.cell_sync_draft_roots()?;
            let mut changed = std::mem::take(&mut self.saved_name_changes);
            changed.extend(c.store.take_cell_name_changes()?);
            // A withdrawn `from` has no live recipe to evaluate. Its absence
            // can still resolve a duplicate over a different table, so let
            // publish_recoveries reconsider rejected declarations in this wave.
            for key in &changed {
                if matches!(key, crate::storage::CellNameKey::Project(
                    crate::storage::ProjectName::Recovery { .. }
                )) && c.store.cell_get_name(key)?.is_none() {
                    self.affected_recoveries.insert(key.clone());
                }
            }
            let mut case_repairs = Vec::new();
            let mut input_tables = BTreeSet::new();
            // Count callbacks, not distinct cells. A single cell can be
            // reconsidered several times during a substitution.
            let start = crate::interrupt::storage_trace().then(std::time::Instant::now);
            let counters = std::cell::Cell::new((0_u64, 0_u64, 0_u64));
            let selection = std::cell::Cell::new(std::time::Duration::ZERO);
            let evaluation = std::cell::Cell::new(std::time::Duration::ZERO);
            let progress = |selected: u64, evaluated: u64| {
                let Some(start) = start else { return };
                let (s, e, last) = counters.get();
                let (s, e) = (s + selected, e + evaluated);
                let elapsed = start.elapsed();
                let report = elapsed.as_secs() >= last + 5 || selected + evaluated == 0;
                if report {
                    eprintln!(
                        "typeql-cell-wave: elapsed_ms={} reselected={s} evaluated={e} selection_ms={} evaluation_ms={}",
                        elapsed.as_millis(), selection.get().as_millis(), evaluation.get().as_millis()
                    );
                }
                counters.set((s, e, if report { elapsed.as_secs() } else { last }));
            };
            progress(0, 0);
            let wave = crate::semantic_plan::Type::with_proof_memo(|| {
                c.store.cell_substitute(
                    BTreeMap::new(),
                    &changed,
                    |formula, wave| {
                        progress(1, 0);
                        let _timer = start.map(|_| CallbackTimer {
                            start: std::time::Instant::now(),
                            total: &selection,
                        });
                        let names = c.store.names();
                        if let Some(wave) = wave {
                            // Cached visits describe the stored graph. Selection
                            // against the in-flight substitutions needs fresh visits.
                            reselect(&mut cell_evaluator()?, formula, names, wave.view(&c.store))
                        } else {
                            reselect(&mut evaluator.borrow_mut(), formula, names, c.store.fetch())
                        }
                    },
                    |mut formula, previous| {
                        progress(0, 1);
                        let _timer = start.map(|_| CallbackTimer {
                            start: std::time::Instant::now(),
                            total: &evaluation,
                        });
                        // A read is rebuilt outside the evaluation of a cell,
                        // which alone turns an error of the model into a value.
                        let read = Self::normalized_read(&formula).map_err(|error| match error {
                            CoreError::Invalid(_) | CoreError::Semantic(_) => {
                                CoreError::Internal(format!(
                                    "{error} (rebuilding the read {:?} of cell {})",
                                    formula.operation,
                                    previous.map_or_else(String::new, ToString::to_string),
                                ))
                            }
                            error => error,
                        })?;
                        if let Some(read) = read {
                            return Ok(read);
                        }
                        if matches!(formula.operation, Operation::PreparedFields(_)) {
                            Self::refresh_history_descriptor(&mut formula)?;
                        }
                        if let Operation::ImplementationRecovery { binding, recovery } =
                            &formula.operation
                        {
                            self.affected_recoveries.insert(recovery.name(binding));
                        }
                        let repairs = if matches!(formula.operation, Operation::Case) {
                            Self::scope_case_values(&mut formula.inputs, None)?
                        } else {
                            BTreeSet::new()
                        };
                        let history = matches!(formula.operation, Operation::History);
                        let id = complete_with(formula, Some(&mut evaluator.borrow_mut()))?;
                        if history && self.error_message(&id)?.is_none() {
                            Self::history_projections(id)?;
                        }
                        if matches!(
                            c.store.require_cell(&id)?.formula.operation,
                            Operation::ImplementationRepresentation { .. }
                        ) {
                            input_tables.insert(id);
                        }
                        if let Some(previous) = previous.filter(|_| !repairs.is_empty()) {
                            if matches!(
                                c.store.require_cell(&id)?.result.value,
                                crate::semantic_plan::values::Value::Error(_)
                            ) {
                                return Ok(id);
                            }
                            // The case and the branch diagnostics share an owner
                            // even when a qualified lookup has no FileScope input.
                            let mut paths = BTreeSet::new();
                            for user in c.store.cell_users(previous)? {
                                let crate::storage::CellUser::Name { key, .. } = user else {
                                    continue;
                                };
                                if let Some(binding) = c
                                    .store
                                    .cell_get_name(&key)?
                                    .filter(|binding| binding.cell == *previous)
                                {
                                    if let Some(site) = binding.metadata.diagnostic() {
                                        paths.insert(
                                            c.store.canonical_file_path(&site.location.path),
                                        );
                                    }
                                }
                            }
                            if !paths.is_empty() {
                                case_repairs.push((id, repairs, paths));
                            }
                        }
                        Ok(id)
                    },
                )
            });
            progress(0, 0);
            let wave = wave?;
            // Slots added with a branch or relabelled by a replaced equation
            // are new inputs of the table, not substitutions of its old
            // ones. Move their Names explicitly.
            for table in &input_tables {
                bindings::name_input_slots(&c.store, wave.current(table))?;
            }
            if !case_repairs.is_empty() {
                let mut repaired = BTreeMap::<CellId, BTreeSet<String>>::new();
                for (case, repairs, paths) in case_repairs {
                    let result = c.store.require_result(wave.current(&case))?;
                    if !matches!(result.value, crate::semantic_plan::values::Value::Error(_)) {
                        for cell in repairs {
                            repaired.entry(cell).or_default().extend(paths.iter().cloned());
                            repaired.entry(*wave.current(&cell)).or_default().extend(paths.iter().cloned());
                        }
                    }
                }
                for (key, name) in c.store.cell_diagnostic_names(None)? {
                    if matches!(name.metadata.diagnostic_subject(), Some(DiagnosticSubject::Site { .. }))
                        && name.metadata.diagnostic().is_some_and(|site| {
                            repaired.get(&name.cell).is_some_and(|paths| {
                                paths.contains(&c.store.canonical_file_path(&site.location.path))
                            })
                        })
                    {
                        c.store.cell_delete_name(&key)?;
                    }
                }
            }
            // The topological wave already processed its retargeted Names.
            c.store.cell_sync_draft_roots()?;
            c.store.take_cell_name_changes()?;
            Ok(wave)
        })
    }

    /// A producer can be saved after a module which reads its key, and a
    /// receiver can move. Normalize such reads exactly as on a cold build.
    pub(super) fn normalized_read(formula: &CellFormula) -> Result<Option<CellId>> {
        if let Some(key) = Self::reselect_key(formula)? {
            return Ok(Some(key));
        }
        let (Operation::Member(member), Some(crate::storage::CellInput::Cell(id))) =
            (&formula.operation, formula.inputs.first())
        else {
            return Ok(None);
        };
        let Some(name) = member.name.as_deref() else {
            return Ok(None);
        };
        if matches!(name, "key" | "type") && member.scope.is_some() {
            return Self::identity_part(*id, name);
        }
        // A named role of an optional key is read on the key itself, as the
        // constructor of the member reads it. A key that cannot be read
        // leaves the member to report its receiver.
        if name != "id" && member.scope.is_some() && !member.projection {
            match Self::identity_part(*id, name) {
                Ok(Some(role)) => return Ok(Some(role)),
                Ok(None) | Err(CoreError::Invalid(_) | CoreError::Semantic(_)) => {}
                Err(error) => return Err(error),
            }
        }
        match name.parse::<usize>() {
            Ok(index) if member.projection => Self::key_position(*id, index),
            _ => Ok(None),
        }
    }

    pub(super) fn reject_module(
        &mut self,
        reference: Option<&str>,
        mut location: crate::lua_boundary::DeclarationLocation,
        code: Option<crate::storage::DiagnosticCode>,
        owner: Option<&str>,
        message: &str,
    ) -> Result<CellId> {
        let message = lua_failure_cause(message, &mut location);
        let formula = CellFormula {
            operation: Operation::Error(message.into()),
            inputs: vec![],
        };
        let cell = complete(formula)?;
        let mut site = DiagnosticSite::from(location);
        site.code = code;
        let owner = owner.map(NameOwner::from_module);
        crate::context::with(|c| {
            c.store
                .cell_publish_error_at(&cell, site, owner, "", "failure")
        })?;
        if let Some(reference) = reference {
            self.values
                .insert(reference.into(), AddressValue::Cell(cell.clone()));
        }
        Ok(cell)
    }
}

fn lua_failure_cause<'a>(
    message: &'a str,
    location: &mut crate::lua_boundary::DeclarationLocation,
) -> &'a str {
    let Some((source, line, mut cause)) = lua_error_frame(message) else {
        return message;
    };
    // Lua shortens long source paths by putting an ellipsis before the suffix.
    // Keep the canonical module path when the abbreviated source matches it.
    let suffix = source.strip_prefix("...").unwrap_or(source);
    if std::path::Path::new(source).is_absolute() {
        location.path = source.into();
        location.line = line;
    } else if location.path.ends_with(suffix) {
        location.line = line;
    }
    while let Some((_, _, nested)) = lua_error_frame(cause) {
        cause = nested;
    }
    cause
}

fn lua_error_frame(message: &str) -> Option<(&str, u64, &str)> {
    let (frame, cause) = message.split_once(": ")?;
    let (source, line) = frame.rsplit_once(':')?;
    let line = line.parse().ok()?;
    (line > 0 && source.ends_with(".lua") && !source.contains('\n'))
        .then_some((source, line, cause))
}

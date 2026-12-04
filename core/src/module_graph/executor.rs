//! Saved recomputation and inspection requests.
use super::*;
use crate::storage::DiagnosticSubject;

pub(crate) fn advance_saved_wave(finalize: bool) -> Result<()> {
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        if finalize {
            c.store.cell_names_prepare()?;
        }
        graph.saved_cell_wave().map(|_| ())
    })
}
pub(crate) fn finish_names(c: &crate::context::CoreContext) -> Result<()> {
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
            graph.saved_cell_wave()?;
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
            let changed = c.store.take_cell_name_changes()?;
            let wave = c.store.cell_substitute(
                BTreeMap::new(),
                &changed,
                |formula, changed| {
                    evaluator.borrow_mut().select_changed(
                        formula,
                        changed,
                        |key| c.store.cell_selector_bindings(key),
                        crate::storage::CURRENT_CELLS,
                    )
                },
                |formula| {
                    if let Operation::ImplementationRecovery { binding, recovery } =
                        &formula.operation
                    {
                        self.affected_recoveries.insert(recovery.name(binding));
                    }
                    let mut formula = formula.clone();
                    if matches!(formula.operation, Operation::Case) {
                        Self::scope_case_values(&mut formula.inputs, None)?;
                    }
                    let value = evaluator
                        .borrow_mut()
                        .evaluate(&formula, crate::storage::CURRENT_CELLS)?;
                    Ok((formula, value))
                },
            )?;
            // The topological wave already processed its retargeted Names.
            c.store.cell_sync_draft_roots()?;
            c.store.take_cell_name_changes()?;
            Ok(wave)
        })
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

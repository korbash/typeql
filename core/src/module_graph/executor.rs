//! Saved recomputation and inspection requests.
use super::*;

/// Lua source prefixes and tracebacks are diagnostic context, not cell identity.
fn module_failure_message(message: &str) -> String {
    let message = message
        .split("\nstack traceback:")
        .next()
        .unwrap_or(message);
    let mut cause = message.to_owned();
    loop {
        if let Some(message) = cause.strip_prefix("runtime error: ") {
            cause = message.to_owned();
            continue;
        }
        let Some((source, rest)) = cause.split_once(".lua:") else {
            break;
        };
        let Some((line, text)) = rest.split_once(':') else {
            break;
        };
        if source.contains('\n') || line.is_empty() || !line.bytes().all(|b| b.is_ascii_digit()) {
            break;
        }
        cause = text.strip_prefix(' ').unwrap_or(text).to_owned();
    }
    cause
}
pub(crate) fn advance_saved_wave(finalize: bool) -> Result<()> {
    crate::context::with(|c| {
        let mut graph=c.module_graph.borrow_mut();
        if finalize {c.store.cell_names_prepare()?;}
        graph.saved_cell_wave().map(|_| ())
    })
}
pub(crate) fn finish_names(c: &crate::context::CoreContext) -> Result<()> {
    let outer = c.store.cell_names_outermost();
    // Nested Lua calls may still bind their anonymous results.
    if outer {
        c.store.cell_names_prepare()?;
        c.module_graph.borrow_mut().saved_cell_wave()?;
    }
    c.store.cell_names_finish()?;
    if outer {
        c.store.cell_collect_garbage()?;
    }
    Ok(())
}

pub(crate) fn module_failure(c: &crate::context::CoreContext, failure: crate::lua_boundary::ModuleFailure) -> Result<()> {
    let mut graph = c.module_graph.borrow_mut();
    let message = failure.message.as_deref().unwrap_or("Module failed");
    if let Some(name) = failure.name.as_deref() {
        if c.store.record_syntax_failure(name, &failure.path, failure.dependency.as_deref(), Some(&module_failure_message(message)))? {
            graph.saved_cell_wave()?;
            return Ok(());
        }
    }
    graph.reject_module(
        None,
        crate::lua_boundary::DeclarationLocation { path: failure.path, line: 1 },
        Some(failure.code.unwrap_or(crate::storage::DiagnosticCode::ModuleFailure)),
        failure.name.as_deref(),
        message,
    )
}
impl Graph {
    pub(crate) fn saved_cell_wave(&mut self)->Result<crate::storage::CellWave> {
        let evaluator=std::cell::RefCell::new(cell_evaluator()?);
        crate::context::with(|c| {
            c.store.cell_sync_draft_roots()?;
            let mut changed=c.store.take_cell_name_changes()?;
            if !c.store.cell_repair_metric_keys(&changed)?.is_empty() {
                c.store.cell_sync_draft_roots()?;
                changed.extend(c.store.take_cell_name_changes()?);
            }
            let wave=c.store.cell_substitute(BTreeMap::new(),&changed,|formula,changed| {
                evaluator.borrow_mut().select_changed(formula,changed,|key|c.store.cell_selector_bindings(key),|id|Ok((c.store.cell_formula(id)?.ok_or("missing selection formula")?,c.store.cell_result_required(id)?)))
            },|formula| {
                let value=evaluator.borrow_mut().evaluate(formula,|id|Ok((c.store.cell_formula(id)?.ok_or("missing saved formula")?,c.store.cell_result_required(id)?)))?;
                Ok((formula.clone(),value))
            })?;
            // The topological wave already processed its retargeted Names.
            c.store.cell_sync_draft_roots()?;
            c.store.take_cell_name_changes()?;
            Ok(wave)
        })
    }
    pub(super) fn reject_module(&mut self, reference: Option<&str>, location: crate::lua_boundary::DeclarationLocation,
        code: Option<crate::storage::DiagnosticCode>, owner: Option<&str>, message: &str,
    ) -> Result<()> {
        let formula = CellFormula { operation: Operation::Error(module_failure_message(message)), inputs: vec![] };
        let cell = complete(formula)?;
        let mut site = DiagnosticSite::from(location);
        site.code = code;
        let metadata = NameMetadata { declared_by: owner.map(str::to_owned), diagnostic: Some(site), ..Default::default() };
        crate::context::with(|c| c.store.cell_publish_error(&cell, &metadata, "", "failure"))?;
        if let Some(reference) = reference {
            self.values.insert(reference.into(), AddressValue::Cell(cell));
        }
        Ok(())
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;
    #[test]
    fn module_errors_keep_semantic_causes_without_source_prefixes_or_tracebacks() {
        for message in [
            "/first/model.lua:4: root cause\nstack traceback:\n\t/first/model.lua:4",
            "/moved/model.lua:90: root cause\nstack traceback:\n\t/moved/model.lua:90",
            "runtime error: runtime error: root cause\nstack traceback:",
        ] {
            assert_eq!(module_failure_message(message), "root cause");
        }
        assert_eq!(module_failure_message("root cause"), "root cause");
    }
}

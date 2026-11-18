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
pub(crate) fn execute(request: &Value) -> Result<Value> {
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        match request["method"].as_str().unwrap_or("") {
            "editor_candidates" => graph.editor_candidates(request),
            "file_entries" => graph.file_entries(request),
            "namespace_catalog" => graph.namespace_catalog(),
            "names_begin" => {
                c.store.cell_names_begin();
                Ok(json!(true))
            }
            "names_finish" => {
                let outer=c.store.cell_names_outermost();
                // Nested Lua calls may still bind their anonymous results.
                if outer {c.store.cell_names_prepare()?;graph.saved_cell_wave()?;}
                c.store.cell_names_finish()?;
                if outer {c.store.cell_collect_garbage()?;}
                Ok(json!(true))
            }
            "cell_wave" => {let wave=graph.saved_cell_wave()?;Ok(json!({"changed":wave.replacements.len()}))}
            "module_failure" => {
                let path = text(&request["path"])?;
                let message = request["message"].as_str().unwrap_or("Module failed");
                if let Some(name) = request["name"].as_str() {
                    if c.store.record_syntax_failure(name, path, request["dependency"].as_str(), Some(&module_failure_message(message)))? {
                        graph.saved_cell_wave()?;
                        return Ok(json!(true));
                    }
                }
                graph.reject_module(None, crate::lua_boundary::DeclarationLocation {
                    path: path.into(), line: 1,
                }, Some(request["code"].as_str().unwrap_or("module_failure")), request["name"].as_str(), message)?;
                Ok(json!(true))
            }
            "diagnostics" => {
                
                c.store.cell_errors(request["path"].as_str())
            }
            "resolve" => {
                
                graph.resolve(&request["value"])
            }
            "type_facade" => {
                
                graph.publish_type(request)
            }
            "interface" => {
                
                graph.member_interface(request)
            }
            "resolve_member" => {
                
                graph.resolve_member(request)
            }
            _ => Err("unknown module graph method".into()),
        }
    })
}
pub(crate) fn single(request: Value) -> Result<Value> {
    let request = crate::context::with(|c| c.module_graph.borrow().resolve(&request))?;
    let mut result = crate::execute_operation(request.clone())?;
    if request["operation"] == "storage" && request["method"] == "definition_get" {
        if let Some(record) = crate::context::with(|c| {
            c.module_graph
                .borrow()
                .projections
                .get(&request["id"].as_u64().unwrap_or(0))
                .cloned()
        }) {
            result["_record"] = json!(record);
        }
    }
    if request["operation"] == "sets" && request["method"] == "matrix" {
        if let Some(rows) = result["value"].as_array_mut() {
            for row in rows {
                if let Some(reference) = crate::context::with(|c| {
                    c.module_graph
                        .borrow()
                        .projections
                        .get(&row["id"].as_u64().unwrap_or(0))
                        .cloned()
                }) {
                    row["_record"] = json!(reference);
                }
            }
        }
    }
    Ok(result)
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
                let value=evaluator.borrow_mut().evaluate(formula,|id|Ok((c.store.cell_formula(id)?.ok_or("missing saved formula")?,c.store.cell_result_required(id)?)),crate::semantics::binary_type)?;
                Ok((formula.clone(),value))
            })?;
            // The topological wave already processed its retargeted Names.
            c.store.cell_sync_draft_roots()?;
            c.store.take_cell_name_changes()?;
            Ok(wave)
        })
    }
    pub(super) fn reject_module(&mut self, reference: Option<&str>, location: crate::lua_boundary::DeclarationLocation,
        code: Option<&str>, owner: Option<&str>, message: &str,
    ) -> Result<()> {
        let formula = CellFormula { operation: "error".into(), inputs: vec![], literals: json!(module_failure_message(message)) };
        let cell = complete_at(formula, &json!({"path":location.path,"line":location.line,"code":code}), &Value::Null, owner, "failure")?;
        if let Some(reference) = reference {
            let facade = self.cell_view(&cell, None)?;
            self.cells.insert(facade, cell);
            self.values.insert(reference.into(), AddressValue::Handle(facade));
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

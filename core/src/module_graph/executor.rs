//! Record execution and the legacy request boundary.
use super::*;
/// Lua source prefixes and tracebacks are diagnostic context, not cell identity.
fn module_failure_message(message: &str) -> String {
    let message = message
        .split("\nstack traceback:")
        .next()
        .unwrap_or(message);
    let mut cause = message.to_owned();
    loop {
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
pub(crate) fn append(
    record: &Value,
    error: Option<CoreError>,
    builtin_context: &Value,
) -> Result<()> {
    let mut record = record.clone();
    if record.get("project").is_some() {
        record["project"] = json!("");
    }
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        let outcome = error.map_or_else(|| graph.append(&mut record, builtin_context), Err);
        match outcome {
            Err(error @ CoreError::Invalid(_)) => graph.reject(&record, error),
            result => result,
        }
    })
}
pub(crate) fn refresh_call_declarations(keys: &[crate::storage::CellNameKey]) -> Result<()> {
    let scopes=keys.iter().map(|key|key.namespace.clone()).collect::<std::collections::BTreeSet<_>>();
    for scope in scopes {
        let domain=CellId(scope.clone());
        let current=crate::context::with(|c|c.store.cell_result(&domain))?;
        if !current.is_some_and(|value|matches!(value.r#type,crate::semantic_plan::values::StaticType::Set(_))) {continue;}
        let mut constraints=Vec::new();
        let previous=crate::context::with(|c|c.store.cell_name(&scope,"*"))?;
        if let Some(previous)=&previous {
            if let crate::semantic_plan::values::Value::Composition{constraints:old,..}=crate::context::with(|c|c.store.cell_result_required(&previous.cell))?.value {
                constraints=old;
            }
        }
        let cell=compose_current_names(&scope,constraints)?;
        crate::context::with(|c|c.store.cell_bind_composition(&scope,&CellName{cell,metadata:previous.map(|name|name.metadata).unwrap_or_else(||json!({}))}))?;
    }
    Ok(())
}
pub(crate) fn observe_materialized(value: &Value) -> Result<()> {
    crate::context::with(|c|c.module_graph.borrow_mut().observe_materialization(value))
}
pub(crate) fn saved_wave_modules(finalize: bool) -> Result<std::collections::BTreeSet<String>> {
    crate::context::with(|c| {
        let mut graph=c.module_graph.borrow_mut();graph.flush()?;
        if finalize {c.store.cell_names_prepare()?;}
        let wave=graph.saved_cell_wave()?;
        let mut modules=c.store.cell_take_module_users();modules.extend(wave.modules);Ok(modules)
    })
}
pub(crate) fn execute(request: &Value) -> Result<Value> {
    if request["method"] == "append" {
        for record in request["records"]
            .as_array()
            .ok_or("missing module records")?
        {
            append(
                record,
                None,
                if record["builtin_context"] == true {
                    &request["builtin_context"]
                } else {
                    &Value::Null
                },
            )?;
        }
        return Ok(json!(true));
    }
    crate::context::with(|c| {
        let mut graph = c.module_graph.borrow_mut();
        match request["method"].as_str().unwrap_or("") {
            "names_begin" => {
                c.store.cell_names_begin();
                Ok(json!(true))
            }
            "names_finish" => {
                graph.flush()?;
                let outer=c.store.cell_names_outermost();
                // Nested Lua publication must not consume a ModuleUser frontier
                // or collect returned anonymous values before callers bind them.
                if outer {c.store.cell_names_prepare()?;graph.saved_cell_wave()?;}
                let compositions = c.store.cell_names_finish()?;
                graph.refresh_compositions(&compositions)?;
                if outer {c.store.cell_collect_garbage()?;}
                Ok(json!(true))
            }
            "cell_wave" => {graph.flush()?;let wave=graph.saved_cell_wave()?;Ok(json!({"modules":wave.modules,"changed":wave.replacements.len()}))}
            "module_failure" => {
                let record = json!({"kind":"module","name":"failure","declared_by":request["name"],"location":{"path":request["path"],"line":1,"code":request["code"]}});
                graph.reject(
                    &record,
                    CoreError::Invalid(module_failure_message(
                        request["message"].as_str().unwrap_or("Module failed"),
                    )),
                )?;
                Ok(json!(true))
            }
            "diagnostics" => {
                graph.flush()?;
                c.store.cell_errors(request["path"].as_str())
            }
            "resolve" => {
                graph.flush()?;
                let value=graph.resolve(&request["value"])?;
                if request["_construction_barrier"]==true {graph.observe_materialization(&value)?;}
                Ok(value)
            }
            "type_facade" => {
                graph.flush()?;
                graph.publish_type(request)
            }
            "interface" => {
                graph.flush()?;
                graph.member_interface(request)
            }
            "resolve_member" => {
                graph.flush()?;
                graph.resolve_member(request)
            }
            _ => Err("unknown module graph method".into()),
        }
    })
}
pub(crate) fn single(request: Value) -> Result<Value> {
    crate::context::with(|c| c.module_graph.borrow_mut().flush())?;
    let mut request = crate::context::with(|c| c.module_graph.borrow().resolve(&request))?;
    if request["operation"] == "storage" && request["method"] == "source_symbol" {
        let proposed = text(&request["proposed"])?;
        request["proposed"] = json!(crate::context::with(|c| c
            .module_graph
            .borrow_mut()
            .legacy_symbol(proposed, &request["project"])));
    }
    let mut result = crate::execute_operation(request.clone())?;
    if request["operation"] == "storage" && request["method"] == "definition_get" {
        if let Some(record) = crate::context::with(|c| {
            c.module_graph
                .borrow()
                .projections
                .get(&request["id"].as_u64().unwrap_or(0))
                .cloned()
        }) {
            if let Some(declaration) = crate::context::with(|c| {
                c.module_graph
                    .borrow()
                    .projection_declarations
                    .get(&record)
                    .cloned()
            }) {
                result["syntax"]["decl_reference"] = json!(declaration);
            }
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
    fn observe_materialization(&mut self, value: &Value) -> Result<()> {
        // Finish earlier mutations before attaching this read. They must not
        // schedule the new reader retroactively.
        if crate::context::with(|c|c.store.cell_names_active()) {self.saved_cell_wave()?;}
        let Some(id)=value.as_u64() else {return Ok(())};
        let Some(cell)=self.cells.get(&id) else {return Ok(())};
        let spec=formulas::read(id)?;
        crate::context::with(|c| {
            c.store.cell_observe_module_read(crate::storage::CellInput::Cell(cell.clone()))?;
            let name=if let Some(name)=spec["syntax"].get("memo_name").filter(|name|name.is_object()) {
                Some(serde_json::from_value::<crate::storage::CellNameKey>(name.clone()).map_err(|e|CoreError::Internal(e.to_string()))?)
            } else if spec["syntax"]["declaration"]==true {
                let domain=formulas::read(integer(&spec["syntax"]["domain"])?)?;
                Some(crate::storage::CellNameKey{namespace:text(&domain["cell"])?.into(),name:text(&spec["syntax"]["name"])?.into()})
            } else {None};
            if let Some(name)=name {c.store.cell_observe_module_read(crate::storage::CellInput::Name(name))?;}
            Ok(())
        })
    }
    pub(super) fn append(&mut self, record: &mut Value, builtin_context: &Value) -> Result<()> {
        fn include_sets(record: &Value) -> Result<()> {
            if let Some(nodes) = record["sets"]
                .as_array()
                .or_else(|| record["sets"]["nodes"].as_array())
            {
                crate::context::with_sets(|e| {
                    for node in nodes {
                        e.insert(
                            serde_json::from_value(node.clone())
                                .map_err(|e| CoreError::Invalid(e.to_string()))?,
                        )?;
                    }
                    Ok(())
                })?;
            }
            if let Some(values) = record.as_object() {
                for (key, value) in values {
                    if key != "sets" {
                        include_sets(value)?;
                    }
                }
            }
            if let Some(values) = record.as_array() {
                for value in values {
                    include_sets(value)?;
                }
            }
            Ok(())
        }
        include_sets(record)?;
        include_sets(builtin_context)?;
        self.register_builtins(builtin_context)?;
        if record["kind"] != "project" {
            self.register_builtins(record)?;
        }
        fn names(graph: &Graph, value: &mut Value) -> Result<()> {
            if let Some(metadata) = value["sets"]["expression_names"].as_array().cloned() {
                for annotation in metadata {
                    let key = graph.resolve(&annotation["value"])?;
                    value["sets"]["names"][text(&key)?] = annotation["metadata"].clone();
                }
                value["sets"]
                    .as_object_mut()
                    .unwrap()
                    .remove("expression_names");
            }
            if let Some(values) = value.as_object_mut() {
                for (key, value) in values {
                    if key != "sets" {
                        names(graph, value)?;
                    }
                }
            }
            if let Some(values) = value.as_array_mut() {
                for value in values {
                    names(graph, value)?;
                }
            }
            Ok(())
        }
        names(self, record)?;
        match record["kind"].as_str().unwrap_or("") {
            "project" => self.project(record),
            "restore" => self.restore(record),
            "dimension" => self.dimension(record),
            "field" => self.field(record),
            "member" | "call" | "binary" | "unary" | "formula" | "sdk" => self.formula(record),
            "set_source" => self.set_source(record),
            "variants" => self.variants(record),
            "metric_view" | "reference_group" => self.reference_view(record),
            "project_member" => self.project_metadata(record),
            "namespace" => self.namespace(record),
            "callable" => self.callable(record),
            "namespace_metadata" => self.namespace_metadata(record),
            "export" => self.export(record),
            kind => Err(format!("unknown module declaration {kind}").into()),
        }
    }
    pub(super) fn saved_cell_wave(&mut self)->Result<crate::storage::CellWave> {
        let mut evaluator=cell_evaluator()?;
        crate::context::with(|c| {
            c.store.cell_sync_draft_roots()?;
            let changed=c.store.take_cell_name_changes()?;
            let wave=c.store.cell_substitute(BTreeMap::new(),&changed,|formula| {
                let formula=evaluator.select(formula,|key|Ok(c.store.cell_candidates(&key.namespace,&key.name)?.into_iter().map(|binding|binding.cell).collect::<std::collections::BTreeSet<_>>().into_iter().collect()),|id|Ok((c.store.cell_formula(id)?.ok_or("missing selection formula")?,c.store.cell_result_required(id)?)))?;
                let value=evaluator.evaluate(&formula,|id|Ok((c.store.cell_formula(id)?.ok_or("missing saved formula")?,c.store.cell_result_required(id)?)),crate::semantics::binary_type)?;
                Ok((formula,value))
            })?;
            // Rewrites above are part of this wave, not another direct root
            // assignment. The topological traversal already included its Names.
            c.store.cell_sync_draft_roots()?;
            c.store.take_cell_name_changes()?;
            c.store.cell_queue_module_users(wave.modules.iter().cloned());
            Ok(wave)
        })
    }
    pub(super) fn reject(&mut self, record: &Value, error: CoreError) -> Result<()> {
        if std::env::var("TYPEQL_STORAGE_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "module graph rejected {} {} {} at {}:{}: {}",
                record["kind"],
                record["name"],
                record["ref"],
                record["location"]["path"],
                record["location"]["line"],
                error
            );
        }
        let formula=if record["kind"]=="module" {
            CellFormula{operation:"error".into(),inputs:vec![],literals:json!(module_failure_message(&error.to_string()))}
        } else {self.construction_formula(record)?};
        let cell=complete_record(record,formula)?;
        // A rejected public declaration is still the candidate of its original
        // operation. Its Name and checked inputs keep recovery live without Lua.
        if record["kind"]=="formula" {
            let domain=self.expression(&record["domain"])?;
            crate::context::with(|c|c.store.cell_bind(&domain.cell.0,text(&record["name"])?,&CellName{cell:cell.clone(),
                metadata:json!({"definition":record["location"],"doc":record["doc"]})}))?;
        }
        let facade=self.cell_view(&cell,None)?;
        self.cells.insert(facade,cell);
        if let Some(reference)=record["ref"].as_str() {
            self.values.remove(&format!("{reference}:native"));
            self.values.remove(&format!("{reference}:type"));
            self.values.insert(reference.into(),json!(facade));
        }
        Ok(())
    }
    pub(super) fn callable(&mut self, record: &Value) -> Result<()> {
        let token = text(&record["ref"])?;
        let id = crate::allocate()?;
        // Self captures resolve to this callable; code remains Lua code.
        self.values.insert(token.into(), json!(id));
        let mut body = self.resolve(&record["spec"])?;
        body["native_id"] = json!(id);
        definition(id, body)?;
        self.projections.insert(id, token.into());
        Ok(())
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        for (project, dimension, null) in std::mem::take(&mut self.pending_dimensions) {
            self.finish_dimension(&project, &dimension, &null)?;
        }
        let mut namespaces: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
        for (project, namespace) in std::mem::take(&mut self.pending_namespaces) {
            namespaces.entry(project).or_default().insert(namespace);
        }
        for (project, namespaces) in namespaces {
            self.projects
                .get(&project)
                .ok_or("unknown pending project")?
                .publish_namespaces(&namespaces)?;
        }
        loop {
            let projections = crate::context::with(|c| c.store.take_composition_projections());
            if projections.is_empty() {
                break;
            }
            self.refresh_compositions(&projections)?;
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
        ] {
            assert_eq!(module_failure_message(message), "root cause");
        }
        assert_eq!(module_failure_message("root cause"), "root cause");
    }
}

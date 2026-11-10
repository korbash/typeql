//! Record execution and the legacy request boundary.
use super::*;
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
            "diagnostics" => {
                graph.flush()?;
                c.store.cell_errors(request["path"].as_str())
            }
            "resolve" => {
                graph.flush()?;
                graph.resolve(&request["value"])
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
    // Type-only copies keep their declaration cell instead of re-entering
    // legacy publication hashing through the mutable native type projection.
    if request["operation"] == "storage"
        && matches!(
            request["method"].as_str(),
            Some("definition_put" | "definitions_put")
        )
    {
        let method = request["method"].as_str().unwrap_or("").to_owned();
        crate::context::with(|c| {
            let graph = c.module_graph.borrow();
            let attach = |packet: &mut Value| -> Result<()> {
                let body = &mut packet["definition"];
                if body["kind"] == "Dimension" && body["owner"].is_null() && body["cell"].is_null()
                {
                    let mut cell = body["key"]
                        .as_str()
                        .and_then(|key| graph.named_types.get(key))
                        .cloned();
                    if cell.is_none() {
                        if let Some(name) = body["name"].as_str() {
                            if let Some((_, _, binding)) =
                                c.store.cell_names()?.into_iter().find(|(_, key, binding)| {
                                    key == name && binding.metadata["type"] == body["key"]
                                })
                            {
                                cell = Some(binding.cell);
                            }
                        }
                    }
                    if let Some(cell) = cell {
                        body["cell"] = json!(cell.0);
                    }
                }
                Ok(())
            };
            if method == "definition_put" {
                attach(&mut request)?;
            } else if method == "definitions_put" {
                for packet in request["definitions"].as_array_mut().into_iter().flatten() {
                    attach(packet)?;
                }
            }
            Ok::<(), CoreError>(())
        })?;
    }
    let mut result = crate::execute_operation(request.clone())?;
    // Formula lowering still publishes its facade through the definition
    // adapter. Keep that reference in the executor's single project directory
    // so a later member publication cannot remove the registered formula.
    if request["operation"] == "storage" {
        let definitions = match request["method"].as_str() {
            Some("definition_put") => std::slice::from_ref(&request),
            Some("definitions_put") => request["definitions"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            _ => &[],
        };
        for entry in definitions {
            let syntax = &entry["definition"]["syntax"];
            if entry["definition"]["kind"] != "Expression" || syntax["declaration"] != true {
                continue;
            }
            if let (Some(project), Some(native), Some(facade)) = (
                syntax["project"].as_u64(),
                syntax["native_id"].as_u64(),
                entry["id"].as_u64(),
            ) {
                crate::context::with(|c| -> Result<()> {
                    let mut graph = c.module_graph.borrow_mut();
                    let key = graph.projects.iter_mut().find_map(|(key, p)| {
                        if p.facade != project
                            || p.inherited_declarations.get(&native.to_string()) == Some(&facade)
                        {
                            return None;
                        }
                        p.inherited_declarations.insert(native.to_string(), facade);
                        Some(key.clone())
                    });
                    if let Some(key) = key {
                        graph.pending_projects.insert(key);
                    }
                    Ok(())
                })?;
            }
        }
    }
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
        let project = record["project"]
            .as_str()
            .and_then(|id| self.projects.get(id))
            .map(|p| p.facade)
            .unwrap_or(0);
        let mut inputs = Vec::new();
        let mut scope = String::new();
        if let Some(domain) = record["domain"]
            .as_str()
            .and_then(|id| self.dimension_reference(id).ok())
            .and_then(|id| self.projects.values().find_map(|p| p.dimensions.get(&id)))
        {
            inputs.push(domain.cell.clone());
            scope = domain.cell.0.clone();
        }
        if let Ok(value) = self.resolve(&record["returns"]) {
            if let Some(key) = value.as_str() {
                inputs.push(type_cell(key, &self.named_types)?);
            }
        }
        let syntax = self
            .rejected_syntax(record, &mut inputs)
            .unwrap_or(Value::Null);
        // A rejected formula has no computed result. Diagnostics belong to
        // name metadata, so their text cannot mutate a shared formula cell.
        let cell = crate::context::with(|c| {
            c.store.cell_put(&CellFormula {
                operation: format!("invalid-{}", record["kind"].as_str().unwrap_or("node")),
                inputs,
                literals: json!({"name":record["name"],"unique":record["unique"],"identity":record["identity"],"nullable":record["nullable"],"syntax":syntax}),
            })
        })?;
        let mut diagnostic = record["location"].clone();
        diagnostic["message"] = json!(error.to_string());
        let name = format!("@error:{}:{}", cell.0, hash(&record["location"])?);
        crate::context::with(|c| {
            c.store.cell_bind(
                &scope,
                &name,
                &CellName {
                    cell: cell.clone(),
                    metadata: json!({"diagnostic":diagnostic}),
                },
            )
        })?;
        // Rejections have no result. Their causes belong to reference metadata;
        // two references to one unresolved formula may carry different causes.
        // Keep those metadata facades separate without putting positions into IDs.
        let facade = handle("cell-error-facade", &(&cell, error.to_string()))?;
        definition(
            facade,
            json!({"kind":"Error","cell":cell.0,"project":project,
            "definition":record["location"],"message":error.to_string()}),
            false,
        )?;
        self.cells.insert(facade, cell);
        if let Some(reference) = record["ref"].as_str() {
            self.values.remove(&format!("{reference}:native"));
            self.values.remove(&format!("{reference}:type"));
            self.values.insert(reference.into(), json!(facade));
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
        definition(id, body, false)?;
        self.projections.insert(id, token.into());
        Ok(())
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        for (project, dimension, null) in std::mem::take(&mut self.pending_dimensions) {
            self.finish_dimension(&project, &dimension, &null)?;
        }
        for project in std::mem::take(&mut self.pending_projects) {
            self.projects
                .get(&project)
                .ok_or("unknown pending project")?
                .publish()?;
        }
        Ok(())
    }
}

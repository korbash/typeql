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
                let compositions = c.store.cell_names_finish()?;
                graph.refresh_compositions(&compositions)?;
                Ok(json!(true))
            }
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
                graph.resolve(&request["value"])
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
        // Error causes are semantic literals. Positions remain name metadata.
        let cause = error.to_string();
        let cell = crate::context::with(|c| {
            let cell = c.store.cell_put(&CellFormula {
                operation: format!("invalid-{}", record["kind"].as_str().unwrap_or("node")),
                inputs,
                literals: json!({"name":record["name"],"unique":record["unique"],"identity":record["identity"],"nullable":record["nullable"],"syntax":syntax,"error":cause}),
            })?;
            c.store.cell_complete(
                &cell,
                &CellResult {
                    type_hash: hash(&json!({"kind":"error"}))?,
                    value: json!({"error":cause}),
                },
            )?;
            Ok::<_, CoreError>(cell)
        })?;
        let diagnostic = record["location"].clone();
        let name = format!("{}:{}", cell.0, hash(&record["location"])?);
        // `scope` and `name` let dependents of a rejected declaration report
        // this original cause (architecture §3.8).
        let mut metadata = json!({"diagnostic":diagnostic,"scope":scope,"name":record["name"]});
        if let Some(module) = record["declared_by"].as_str() {
            metadata["declared_by"] = json!(module);
            metadata["declaration_phase"] = json!("module");
        }
        crate::context::with(|c| {
            c.store.cell_bind_error(
                &name,
                CellName {
                    cell: cell.clone(),
                    metadata,
                },
            )
        })?;
        // The retained Lua bridge surfaces the cell error through this facade.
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

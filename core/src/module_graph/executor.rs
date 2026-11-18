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
pub(crate) fn observe_type_name(binding:&Value)->Result<()> {
    crate::context::with(|c|{let mut graph=c.module_graph.borrow_mut();graph.flush()?;let cell=graph.name_input(binding)?;graph.observe_read(crate::storage::CellInput::Cell(cell))})
}
pub(crate) fn observe_materialized(value: &Value) -> Result<()> {
    crate::context::with(|c|c.module_graph.borrow_mut().observe_materialization(value))
}
pub(crate) fn saved_wave_modules(finalize: bool) -> Result<std::collections::BTreeSet<String>> {
    // A frontier can contain a module already run in this rebuild: a later
    // external writer still requires a fresh Lua branch. Cycles are diagnosed
    // from the actual read, never hidden by an executed-modules filter.
    crate::context::with(|c| {
        let mut graph=c.module_graph.borrow_mut();graph.flush()?;
        if finalize {c.store.cell_names_prepare()?;}
        let wave=graph.saved_cell_wave()?;
        let mut modules=c.store.cell_take_module_users();modules.extend(wave.modules);
        // Enumeration does not execute work. Keep unchosen rows in the existing
        // transient frontier until module scope entry (or failure) acknowledges it.
        c.store.cell_queue_module_users(modules.iter().cloned());Ok(modules)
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
            "module_dimension_view" => {
                graph.flush()?;
                let input:crate::storage::CellInput=serde_json::from_value(request["input"].clone()).map_err(|e|CoreError::Invalid(e.to_string()))?;
                let view=match input {
                    crate::storage::CellInput::Name(key)=> {
                        let view=graph.name_view(&key)?;
                        let mut descriptor=c.store.read_definition(view)?;
                        descriptor["name_reference"]=json!(key);
                        c.views.borrow_mut().insert(view,descriptor);
                        view
                    },
                    crate::storage::CellInput::Cell(cell)=>graph.cell_view(&cell,None)?,
                };
                Ok(json!(view))
            },
            "editor_candidates" => {graph.flush()?;graph.editor_candidates(request)},
            "file_entries" => {graph.flush()?;graph.file_entries(request)},
            "namespace_catalog" => {graph.flush()?;graph.namespace_catalog()},
            "namespace_exports" => {graph.flush()?;graph.namespace_exports(&request["value"])},
            "namespace_member" => {graph.flush()?;graph.namespace_member(text(&request["namespace"])?,text(&request["name"])?)},
            "namespace_names" => {
                graph.flush()?;
                let scope=crate::scope::FileScope{imports:vec![crate::scope::Import{namespace:text(&request["namespace"])?.into(),views:serde_json::from_value(request.get("views").cloned().unwrap_or_else(||json!([]))).map_err(|error|CoreError::Invalid(error.to_string()))?}]};
                let (names,_)=graph.file_scope_names(&scope)?;Ok(json!(names.into_iter().map(|(_,name)|name).collect::<std::collections::BTreeSet<_>>()))
            },
            "cell_identity" => {graph.flush()?;Ok(json!(graph.reference_identity(&request["value"])?.0))},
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
                if request["blocked"]==true {c.store.cell_ack_module_work(text(&request["name"])?);}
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
                if request["_construction_barrier"]==true {
                    if let Some(binding)=request["value"].get("$typeql_name") {let cell=graph.name_input(binding)?;graph.observe_read(crate::storage::CellInput::Cell(cell))?;}else{graph.observe_materialization(&value)?;}
                }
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
pub(crate) fn single(mut request: Value) -> Result<Value> {
    crate::context::with(|c| c.module_graph.borrow_mut().flush())?;
    if request["operation"]=="module_graph" && request["method"]=="cell_identity" {return execute(&request);}
    // The typed memo argument codec resolves its own object references. Keep
    // explicit Name facts intact instead of projecting them to type keys here.
    let display=if request["operation"]=="storage" && request["method"]=="module_put" {request.get_mut("display_dimension").map(std::mem::take).filter(|value|!value.is_null()).map(|reference|crate::context::with(|c|c.module_graph.borrow().returned_reference(&reference))).transpose()?}else{None};
    let arguments=if request["operation"]=="storage" && request["method"]=="constructor_get" {request.get_mut("arguments").map(std::mem::take)}else{None};
    let mut request = crate::context::with(|c| c.module_graph.borrow().resolve(&request))?;
    if let Some(arguments)=arguments {request["arguments"]=arguments;}
    if let Some(display)=display {request["display_dimension"]=json!(display);}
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
    fn fail_module_cycle(&mut self,cycle:Vec<(String,Value)>)->Result<()> {
        let mut failed=std::collections::BTreeMap::new();
        for (module,metadata) in cycle {failed.entry(module).or_insert(metadata);}
        let reads=crate::context::with(|c|->Result<_> {
            let mut reads=Vec::new();
            for module in failed.keys() {reads.push((module.clone(),c.store.cell_detach_module_reads(module)?));}
            for module in failed.keys() {c.store.saved_name_failure(module,false)?;}
            Ok(reads)
        })?;
        // No Lua runs during cleanup. Ordinary selection/cell substitution
        // retargets detached reads, preserving external recovery subscriptions.
        let cleanup=self.saved_cell_wave()?;
        crate::context::with(|c|->Result<()> {
            for (module,reads) in reads {c.store.cell_restore_module_reads(&module,reads,&cleanup.replacements)?;}
            for (module,metadata) in &failed {c.store.cell_publish_module_cycle(module,metadata)?;}
            let mut modules=c.store.cell_take_module_users();modules.retain(|module|!failed.contains_key(module));c.store.cell_queue_module_users(modules);Ok(())
        })
    }
    pub(crate) fn check_module_barriers(&mut self,module:&str)->Result<bool> {Ok(!self.module_barrier_failures(module)?.is_empty())}
    fn module_barrier_failures(&mut self,module:&str)->Result<std::collections::BTreeSet<String>> {
        let mut evaluator=cell_evaluator()?;
        let cycle=crate::context::with(|c|->Result<_> {
            c.store.cell_sync_draft_roots()?;
            c.store.cell_module_cycle(module,|formula|Ok(evaluator.select_with_names(formula,
                |key|c.store.cell_selector_bindings(key),
                |id|Ok((c.store.cell_formula(id)?.ok_or("missing barrier formula")?,c.store.cell_result_required(id)?)))?.1))
        })?;
        if let Some(cycle)=cycle {let failed=cycle.iter().map(|(module,_)|module.clone()).collect();self.fail_module_cycle(cycle)?;return Ok(failed)}
        Ok(std::collections::BTreeSet::new())
    }
    pub(super) fn observe_read(&mut self,input:crate::storage::CellInput)->Result<()> {
        crate::context::with(|c|c.store.cell_observe_module_read(input.clone()))?;
        let Some((module,_))=crate::context::with(|c|c.store.saved_model_context()) else{return Ok(())};
        let mut evaluator=cell_evaluator()?;
        let direct=crate::context::with(|c|c.store.cell_barrier_cycle(&input,&module,|formula|Ok(evaluator.select_with_names(formula,
            |key|c.store.cell_selector_bindings(key),
            |id|Ok((c.store.cell_formula(id)?.ok_or("missing barrier formula")?,c.store.cell_result_required(id)?)))?.1)))?;
        let failed=if self.check_module_barriers(&module)? {true}else if let Some(metadata)=direct {self.fail_module_cycle(vec![(module.clone(),metadata)])?;true}else{false};
        if failed {return Err(CoreError::Invalid(format!("cyclic module barrier dependency {module}")))}
        Ok(())
    }
    fn observe_materialization(&mut self, value: &Value) -> Result<()> {
        // Finish earlier mutations before attaching this read. They must not
        // schedule the new reader retroactively.
        if crate::context::with(|c|c.store.cell_names_active()) {self.saved_cell_wave()?;}
        let Some(id)=value.as_u64() else {return Ok(())};
        let Some(cell)=self.cells.get(&id).cloned() else {return Ok(())};
        let spec=formulas::read(id)?;
        let name=if let Some(name)=spec["syntax"].get("memo_name").filter(|name|name.is_object()) {
                Some(serde_json::from_value::<crate::storage::CellNameKey>(name.clone()).map_err(|e|CoreError::Internal(e.to_string()))?)
            } else if spec["syntax"]["declaration"]==true {
                let domain=formulas::read(integer(&spec["syntax"]["domain"])?)?;
                Some(crate::storage::CellNameKey{domain:None,namespace:text(&domain["cell"])?.into(),name:text(&spec["syntax"]["name"])?.into()})
            } else {None};
        // The facade supplies a binding context for a directly materialized
        // declaration. Cell users alone cannot distinguish equal CSE aliases.
        if let Some(name)=name {crate::context::with(|c|c.store.cell_observe_module_read(crate::storage::CellInput::Name(name)))?;}
        self.observe_read(crate::storage::CellInput::Cell(cell))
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
        if record["kind"]=="default_namespace" {
            let path=text(&record["path"])?;let path=crate::context::with(|c|c.store.canonical_file_path(path));
            return crate::context::with(|c| {
                c.store.cell_check_export("@project/default-namespaces",&path,None,&Value::Null)?;
                let cell=complete(CellFormula{operation:"namespace".into(),inputs:vec![],literals:record["namespace"].clone()})?;
                c.store.cell_bind("@project/default-namespaces",&path,&CellName{source:None,cell,metadata:json!({"namespace":record["namespace"],"definition":record["location"]})})
            });
        }
        if matches!(record["kind"].as_str(),Some("field"|"formula")) && record["namespace"].is_null() {
            let path=crate::context::with(|c|c.store.canonical_file_path(record["access_path"].as_str().or(record["location"]["path"].as_str()).unwrap_or("")));
            let namespace=crate::context::with(|c| {
                let binding=c.store.cell_name("@project/default-namespaces",&path)?;
                Ok::<_,CoreError>(binding.filter(|binding|!c.store.saved_name_context().is_some_and(|(owner,_)|binding.metadata["declared_by"]==owner && c.store.cell_declaration_retiring(&owner,&crate::storage::CellNameKey{domain:None,namespace:"@project/default-namespaces".into(),name:path.clone()}))))
            })?.ok_or("metric publication requires set_default_namespace or with_namespace")?;
            record["namespace"]=namespace.metadata["namespace"].clone();
        }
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
            "file_scope" => self.file_scope(record),
            "callable" => self.callable(record),
            "namespace_metadata" => self.namespace_metadata(record),
            "namespace_include" => self.namespace_include(record),
            "export" => self.export(record),
            kind => Err(format!("unknown module declaration {kind}").into()),
        }
    }
    pub(crate) fn saved_cell_wave(&mut self)->Result<crate::storage::CellWave> {
        let evaluator=std::cell::RefCell::new(cell_evaluator()?);
        crate::context::with(|c| {
            c.store.cell_sync_draft_roots()?;
            let mut changed=c.store.take_cell_name_changes()?;
            if !c.store.cell_repair_metric_keys(&changed)?.is_empty() {
                c.store.cell_sync_draft_roots()?;
                changed.extend(c.store.take_cell_name_changes()?);
            }
            let mut wave=c.store.cell_substitute(BTreeMap::new(),&changed,|formula,changed| {
                evaluator.borrow_mut().select_changed(formula,changed,|key|c.store.cell_selector_bindings(key),|id|Ok((c.store.cell_formula(id)?.ok_or("missing selection formula")?,c.store.cell_result_required(id)?)))
            },|formula| {
                let value=evaluator.borrow_mut().evaluate(formula,|id|Ok((c.store.cell_formula(id)?.ok_or("missing saved formula")?,c.store.cell_result_required(id)?)),crate::semantics::binary_type)?;
                Ok((formula.clone(),value))
            })?;
            // A later declaration can close a cycle after Lua already read an
            // earlier selection. Inspect the changed read results through the
            // same selector before scheduling any module again. External late
            // writers remain ordinary work, even for an already-run reader.
            // Rewrites above are part of this wave, not another direct root
            // assignment. The topological traversal already included its Names.
            c.store.cell_sync_draft_roots()?;
            c.store.take_cell_name_changes()?;
            let mut scope_failures=BTreeMap::new();let mut read_changes=BTreeMap::<String,bool>::new();
            let mut direct_names=std::collections::BTreeSet::new();
            for key in &changed {for user in c.store.name_users(key)? {if let crate::storage::CellUser::Module(module)=user {direct_names.insert(module);}}}
            for (old,new) in &wave.replacements {
                let users=c.store.cell_users(old)?.into_iter().filter_map(|user|if let crate::storage::CellUser::Module(module)=user {Some(module)}else{None}).collect::<Vec<_>>();
                if users.is_empty() {continue;}
                let changed_read=!c.store.cell_equivalent_observation(old,new)?;
                let owners=c.store.cell_consumed_scope_owners(old,&changed)?;
                for module in users {
                    *read_changes.entry(module.clone()).or_default()|=changed_read;
                    if changed_read {if let Some(metadata)=owners.get(&module) {scope_failures.insert(module,metadata.clone());}}
                }
            }
            wave.modules.extend(c.store.cell_retarget_module_reads(&wave.replacements)?);
            let mut failed=std::collections::BTreeSet::new();
            for module in wave.modules.clone() {
                if !failed.contains(&module) {failed.extend(self.module_barrier_failures(&module)?);}
            }
            scope_failures.retain(|module,_|!failed.contains(module));
            if !scope_failures.is_empty() {
                failed.extend(scope_failures.keys().cloned());
                self.fail_module_cycle(scope_failures.into_iter().collect())?;
            }
            // Check the entire affected module graph before the observation
            // cutoff: an equal value can still close a module cycle. Moving a
            // read subscription never implies that Lua must replay unchanged
            // chosen computations merely because checked inventory changed.
            wave.modules.retain(|module|!failed.contains(module) && (direct_names.contains(module) || read_changes.get(module)!=Some(&false)));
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
        let duplicate=error.to_string().starts_with("duplicate export ") || error.to_string().starts_with("duplicate metric domain ");
        let formula=if record["kind"]=="module" || record["kind"]=="export" || record["kind"]=="sdk" && matches!(record["name"].as_str(),Some("binding_source"|"binding_catalog"|"binding_read"|"binding_from")) || duplicate {
            CellFormula{operation:"error".into(),inputs:vec![],literals:json!(module_failure_message(&error.to_string()))}
        } else {self.construction_formula(record)?};
        let mut diagnostic=record.clone();
        if duplicate {
            let namespace=record["namespace"].as_str().unwrap_or("");
            let namespace=self.projects.get("").and_then(|p|p.namespaces.get(namespace)).map(|ns|ns.name.as_str()).unwrap_or(namespace);
            let previous=if matches!(record["kind"].as_str(),Some("field"|"formula")) {
                let domain=self.construction_input(&record["domain"])?;
                let key=metric_declaration_key(record,&domain)?;
                crate::context::with(|c|c.store.cell_equal_metric_candidate(&key,&domain))?
            }else{crate::context::with(|c|c.store.cell_name(namespace,record["name"].as_str().unwrap_or("")))?};
            if let Some(previous)=previous {
                diagnostic["related"]=json!([previous.metadata["definition"],record["location"]]);
            } else if let Some(binding)=self.namespace_code_binding(namespace,record["name"].as_str().unwrap_or(""))? {
                let path=crate::context::with(|c|c.store.native_source_path(binding["file_id"].as_u64()))?;
                diagnostic["related"]=json!([{"path":path,"line":binding["line"]},record["location"]]);
            }
        }
        let cell=complete_record(&diagnostic,formula)?;
        // A rejected public declaration is still the candidate of its original
        // operation. Its Name and checked inputs keep recovery live without Lua.
        if record["kind"]=="formula" && !duplicate {
            let domain_cell=self.construction_input(&record["domain"])?;
            // A failed source read has no valid declaration domain. Its Error
            // already owns the primary cause; do not project its facade again
            // while recording a dependent decoder publication.
            if !matches!(crate::context::with(|c|c.store.cell_result_required(&domain_cell))?.value,crate::semantic_plan::values::Value::Error(_)) {
                let domain=self.expression(&record["domain"])?;
                crate::context::with(|c|c.store.cell_bind(&domain.cell.0,text(&record["name"])?,&CellName{source:None,cell:cell.clone(),
                    metadata:json!({"definition":record["location"],"doc":record["doc"]})}))?;
            }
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
    fn module_work_enumeration_retains_unstarted_rows_and_a_later_external_event() {
        let mut engine=crate::Engine::memory().unwrap();engine.command("begin").unwrap();engine.saved_names_begin("entry").unwrap();
        engine.with(||crate::context::with(|c|c.store.cell_queue_module_users(["a".into(),"b".into()])));
        let both=std::collections::BTreeSet::from(["a".to_owned(),"b".to_owned()]);
        for _ in 0..2 {assert_eq!(engine.with(||saved_wave_modules(false)).unwrap(),both);}
        engine.saved_name_scope("a",false,true).unwrap();
        assert_eq!(engine.with(||saved_wave_modules(false)).unwrap(),std::collections::BTreeSet::from(["b".into()]));
        engine.with(||crate::context::with(|c|c.store.cell_queue_module_users(["a".into()])));
        assert_eq!(engine.with(||saved_wave_modules(false)).unwrap(),both,"a new external event after start remains work");
        engine.command("abort").unwrap();
    }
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

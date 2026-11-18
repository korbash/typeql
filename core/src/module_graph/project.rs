//! One store project and its namespace bindings.
use super::*;

impl Graph {
    pub(in crate::module_graph) fn validate_metric_family(&self,record:&Value,key:&crate::semantic_plan::identity::MetricDeclKey)->Result<()> {
        let family=crate::storage::CellNameKey{domain:Some("*".into()),namespace:key.namespace.clone(),name:key.name.clone()};
        let recipe=CellFormula{operation:"metric-family".into(),inputs:vec![],literals:json!(family)};
        let formula=cell_evaluator()?.select(&recipe,|key|crate::context::with(|c|c.store.cell_selector_bindings(key)),|id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing family candidate")?,c.store.cell_result_required(id)?))))?;
        let cell=complete_record(record,formula)?;
        crate::context::with(|c|c.store.cell_bind(&format!("@metric-validation/{}",c.store.saved_name_context().map(|(module,_)|module).unwrap_or_default()),&format!("{}.{}",key.namespace,key.name),&CellName{source:None,cell,metadata:json!({"definition":record["location"],"name":key.name})}))
    }

    pub(super) fn file_scope(&mut self, record:&Value)->Result<()> {
        let mut scope:crate::scope::FileScope=serde_json::from_value(record["scope"].clone()).map_err(|error|CoreError::Invalid(error.to_string()))?;
        // Only source provenance belongs to candidate metadata. Views and their
        // semantic identity remain exclusively in the immutable Scope cell.
        let import_locations=record["scope"]["imports"].as_array().into_iter().flatten()
            .map(|import|json!({"namespace":import["namespace"],"definition":import["definition"]})).collect::<Vec<_>>();
        scope.canonicalize();
        let formula=cell_evaluator()?.select(&CellFormula{operation:"scope".into(),inputs:vec![],literals:json!(scope)},
            |key|crate::context::with(|c|c.store.cell_selector_bindings(key)),
            |id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing scope input")?,c.store.cell_result_required(id)?))))?;
        let mut declaration=record.clone();declaration["location"]=json!({"path":record["path"],"line":1});
        let cell=complete_record(&declaration,formula)?;
        crate::context::with(|c| {
            let key=crate::storage::CellNameKey{domain:None,namespace:crate::scope::FILE_SCOPES.into(),name:c.store.canonical_file_path(text(&record["path"])?)};
            let owner=c.store.saved_name_context().map(|(module,_)|module).unwrap_or_default();
            for old in c.store.cell_candidates(&key.namespace,&key.storage_name())?.into_iter().filter(|old|old.metadata["declared_by"].as_str().unwrap_or("")==owner) {
                c.store.cell_retarget_candidate(&key,&owner,&old.cell,&cell)?;
            }
            c.store.cell_bind(&key.namespace,&key.storage_name(),&CellName{source:None,cell,metadata:json!({"definition":{"path":record["path"],"line":1},"import_locations":import_locations})})
        })?;
        Ok(())
    }
    pub(super) fn project(&mut self, record: &Value) -> Result<()> {
        self.declaration_bindings.clear();
        let token = text(&record["ref"])?;
        let native = handle("store-project", &())?;
        crate::context::with(|c| {
            c.store
                .evaluate(&json!({"method":"scope","id":native,"selector":"project:model"}))
        })?;
        let facade = handle("store-project-facade", &())?;
        let project = Project {
            display_sequence: 0,
            native,
            facade,
            name: record["name"].as_str().unwrap_or("typeql").into(),
            dialect: record["dialect"].as_str().unwrap_or("snowflake").into(),
            dimensions: BTreeMap::new(),
            namespaces: BTreeMap::new(),
            namespace_order: Vec::new(),
            namespace_facades: BTreeMap::new(),
        };
        definition(
            facade,
            json!({"kind":"Project","native_id":native,"name":project.name,"dialect":project.dialect,
            "namespaces":{},"namespace_order":[],"declarations":{},"models":{},"materializations":{},"reverse":{}}))?;
        self.register_builtins(record)?;
        self.values.insert(format!("{token}:native"), json!(native));
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.projects.insert(String::new(), project);
        Ok(())
    }
    pub(super) fn project_metadata(&mut self, record: &Value) -> Result<()> {
        let value = self.resolve(&record["value"])?;
        let project = text(&record["project"])?;
        if !self.projects.contains_key(project) {
            return Err("unknown metadata project".into());
        }
        let scope = match record["slot"].as_str() {
            Some("models") => crate::storage::PROJECT_MODELS,
            Some("materializations") => crate::storage::PROJECT_MATERIALIZATIONS,
            _ => return Err("unknown project reference slot".into()),
        };
        let expression = self.expression(&value)?;
        crate::context::with(|c| {
            c.store.cell_bind(
                scope,
                text(&record["name"])?,
                &CellName {source:None,
                    cell: expression.cell,
                    metadata: json!({"facade":value,"explicit":true}),
                },
            )
        })?;
        Ok(())
    }
    pub(super) fn namespace(&mut self, record: &Value) -> Result<()> {
        let p = self
            .projects
            .get_mut(text(&record["project"])?)
            .ok_or("unknown namespace project")?;
        let token = text(&record["ref"])?;
        let name = text(&record["name"])?;
        let native = integer(&crate::context::with(|c| {
            c.store.evaluate(&json!({"method":"scope","parent_id":p.native,"selector":format!("namespace:{name}"),"path":record["location"]["path"]}))
        })?)?;
        let facade = handle("namespace-facade", &name)?;
        self.values.insert(token.into(), json!(facade));
        self.projections.insert(facade, token.into());
        self.values.insert(format!("{token}:native"), json!(native));
        p.namespaces.insert(
            token.into(),
            Namespace {
                native,
                facade,
                name: name.into(),
                members: BTreeMap::new(),
                definitions: BTreeMap::new(),
                imports: Vec::new(),
                presentation: json!({}),
            },
        );
        p.namespace_facades.insert(format!("s:{name}"), facade);
        p.namespace_order.push(name.into());
        let cell = complete_record(record,
            CellFormula {
                operation: "namespace".into(),
                inputs: vec![],
                literals: json!(name),
            })?;
        crate::context::with(|c| {
            c.store.cell_bind(
                crate::storage::PROJECT_NAMESPACES,
                name,
                &CellName {source:None,
                    cell,
                    metadata: json!({"facade":facade,"order":p.namespace_order.len(),"definition":record["location"]}),
                },
            )
        })?;
        self.pending_namespaces
            .insert((text(&record["project"])?.into(), token.into()));
        Ok(())
    }
    pub(super) fn namespace_metadata(&mut self, record: &Value) -> Result<()> {
        let project = text(&record["project"])?;
        let p = self
            .projects
            .get_mut(project)
            .ok_or("unknown namespace project")?;
        let ns = p
            .namespaces
            .get_mut(text(&record["namespace"])?)
            .ok_or("unknown namespace")?;
        if let Some(imports) = record["imports"].as_array() {
            ns.imports = imports
                .iter()
                .map(|v| text(v).map(str::to_owned))
                .collect::<Result<_>>()?;
        }
        if record["presentation"].is_object() {
            ns.presentation = record["presentation"].clone();
        }
        self.pending_namespaces
            .insert((project.into(), text(&record["namespace"])?.into()));
        Ok(())
    }
    pub(super) fn namespace_include(&self,record:&Value)->Result<()> {
        let import:crate::scope::Import=serde_json::from_value(record["view"].clone()).map_err(|error|CoreError::Invalid(error.to_string()))?;
        let cell=complete(CellFormula{operation:"scope".into(),inputs:vec![],literals:json!(crate::scope::FileScope{imports:vec![import]})})?;
        let namespace=text(&record["namespace"])?;
        crate::context::with(|c|c.store.cell_bind(namespace,&format!("@include/{}",cell.0),&CellName{source:None,cell:cell.clone(),metadata:json!({"definition":record["location"]})}))?;
        Ok(())
    }
    /// Read the ordinary selector without publishing an inspection cell or Scope.
    pub(super) fn editor_candidates(&self, request:&Value)->Result<Value> {
        let receiver=match request["receiver_cell"].as_str() {Some(cell)=>CellId(cell.into()),None=>self.reference_cell(&request["receiver"])?};
        let decision=crate::context::with(|c|crate::dimension_display::select(&c.store,&receiver,&request["scope"]))?;
        let mut candidates=Vec::new();
        for (index,(key,cell)) in decision.candidates.iter().enumerate() {
            let binding=crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))?.into_iter().find(|binding|binding.cell==*cell).ok_or("missing editor candidate")?;
            let mut row=decision.declarations[index].clone();
            row["result_type"]=json!(decision.result_types.get(row["name"].as_str().unwrap_or("")));
            row["cell"]=json!(cell.0);
            row["reference"]=json!(self.cell_view(cell,Some(key))?);
            row["binding"]=crate::read_model::binding_descriptor(key,cell,&row["name"],&binding.metadata,request["scope"]["path"].as_str());
            row["definition"]=binding.metadata["definition"].clone();row["doc"]=binding.metadata["doc"].clone();candidates.push(row);
        }
        Ok(json!({"response":decision.response,"candidates":candidates}))
    }
    pub(super) fn file_entries(&self,request:&Value)->Result<Value> {
        let scope=self.existing_scope(request)?.map(|(_,scope)|scope).unwrap_or_default();
        let (names,_)=if request["types"]==true {self.object_scope_names(&scope)?}else{self.file_scope_names(&scope)?};let mut entries=Vec::new();
        // A type alias spelling must name one Cell, even when two conflicting
        // objects happen to have equivalent types. Scope diagnostics stay intact.
        let mut visible = BTreeMap::<String, std::collections::BTreeSet<CellId>>::new();
        if request["types"]==true {
            for (key,name) in &names {
                for binding in crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))? {
                    visible.entry(name.clone()).or_default().insert(binding.cell);
                }
            }
        }
        for (key,name) in names {
            if request["name"].as_str().is_some_and(|wanted|wanted!=name) {continue;}
            if request["types"]==true && visible.get(&name).is_some_and(|cells|cells.len()!=1) {continue;}
            for binding in crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))? {
                let result=crate::context::with(|c|c.store.cell_result_required(&binding.cell))?;
                let kind=match result.r#type {crate::semantic_plan::values::StaticType::Set(_)=>"dimension",crate::semantic_plan::values::StaticType::Metric(_)=>"metric",_=>continue};
                if request["types"]==true && kind!="dimension" {continue;}
                entries.push(json!({"reference":self.cell_view(&binding.cell,Some(&key))?,"name":name,"kind":kind,"definition":binding.metadata["definition"]}));
            }
        }
        Ok(json!(entries))
    }
    pub(super) fn namespace_catalog(&self)->Result<Value> {
        let mut spaces=Vec::new();
        for (name,_) in crate::context::with(|c|c.store.cell_members(crate::storage::PROJECT_NAMESPACES))? {
            let exports=crate::context::with(|c|c.store.cell_members(&name))?.into_iter().filter(|(name,_)|name!="*" && !name.starts_with("@include/")).map(|(member,binding)|json!({"name":member,"path":format!("namespaces.{name}.{member}"),"definition":binding.metadata["definition"]})).collect::<Vec<_>>();
            spaces.push(json!({"name":name,"exports":exports}));
        }
        Ok(json!(spaces))
    }
    pub(super) fn namespace_exports(&self,reference:&Value)->Result<Value> {
        let cell=self.reference_cell(reference)?;
        let mut exports=Vec::new();
        for user in crate::context::with(|c|c.store.cell_users(&cell))? {
            let crate::storage::CellUser::Name{key,..}=user else {continue};
            if key.namespace.starts_with('@') || key.name=="*" {continue;}
            for binding in crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))?.into_iter().filter(|binding|binding.cell==cell) {
                exports.push(json!({"namespace":key.namespace,"name":key.name,"path":format!("namespaces.{}.{}",key.namespace,key.name),"definition":binding.metadata["definition"]}));
            }
        }
        Ok(json!(exports))
    }
    pub(super) fn namespace_code_binding(&self,namespace:&str,name:&str)->Result<Option<Value>> {
        let Some(ns)=self.projects.values().flat_map(|p|p.namespaces.values()).find(|ns|ns.name==namespace) else{return Ok(None)};
        let rows=crate::context::with(|c|c.store.evaluate(&json!({"method":"name","scope_id":ns.native,"name":name})))?;
        Ok(rows.as_array().and_then(|rows|rows.first()).map(|row|row["binding"].clone()))
    }
    pub(super) fn namespace_member(&self,namespace:&str,name:&str)->Result<Value> {
        let candidates=crate::context::with(|c|c.store.cell_candidates(namespace,name))?;
        let unique=candidates.iter().map(|binding|binding.cell.clone()).collect::<std::collections::BTreeSet<_>>();
        if unique.len()>1 {return Err(format!("ambiguous namespace export {namespace}.{name}").into());}
        match unique.into_iter().next() {
            Some(cell)=>{
                if let crate::semantic_plan::values::Completed{value:crate::semantic_plan::values::Value::Set{source,..},r#type:crate::semantic_plan::values::StaticType::Set(dtype),..}=crate::context::with(|c|c.store.cell_result_required(&cell))? {
                    if matches!(source,None | Some(crate::semantic_plan::values::Source::Product{..} | crate::semantic_plan::values::Source::Union(_) | crate::semantic_plan::values::Source::Input(_))) {
                    let facade=if source.is_some() {self.cell_view(&cell,None)?} else {self.type_view(&dtype)?};
                    let mut body=crate::context::with(|c|c.store.read_definition(facade))?;
                    body["cell"]=json!(cell.0);body["name_reference"]=json!(crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()});
                    // This is an explicit namespace alias, never the canonical builtin.
                    body["alias"]=json!(true);body["named"]=json!(true);body["name"]=json!(name);
                    crate::context::with(|c|{c.views.borrow_mut().insert(facade,body);});
                    return Ok(json!(facade));
                    }
                }
                let facade=self.cell_view(&cell,Some(&crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()}))?;
                let mut body=crate::context::with(|c|c.store.read_definition(facade))?;
                body["name_reference"]=json!(crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()});
                crate::context::with(|c|{c.views.borrow_mut().insert(facade,body);});
                Ok(json!(facade))
            },None=>Ok(self.namespace_code_binding(namespace,name)?.map(|binding|binding["target_id"].clone()).unwrap_or(Value::Null))
        }
    }
    pub(super) fn export(&mut self, record: &Value) -> Result<()> {
        let namespace=self.projects.get(text(&record["project"])?)
            .and_then(|p|p.namespaces.get(record["namespace"].as_str()?)).ok_or("unknown export namespace")?.name.clone();
        let name=record["name"].as_str().filter(|name| {
            let mut chars=name.chars();chars.next().is_some_and(|c|c.is_ascii_alphabetic() || c=='_') && chars.all(|c|c.is_ascii_alphanumeric() || c=='_')
        }).ok_or("export name must be an identifier")?;
        let code=self.namespace_code_binding(&namespace,name)?;
        if record["invalid"]==true {
            if code.is_some() {return Err(format!("duplicate export {namespace}.{name}; step 5: callable replacement is unsupported").into());}
            crate::context::with(|c|c.store.cell_check_export(&namespace,name,None,&Value::Null))?;
            return Err("namespace exports must be dimensions, metrics or functions".into());
        }
        let source:Option<crate::storage::CellNameKey>=record.get("source").filter(|v|!v.is_null()).cloned().map(serde_json::from_value).transpose().map_err(|e|CoreError::Invalid(e.to_string()))?;
        let target = self.resolve(&record["value"])?;
        if code.is_some() {
            return Err(format!("duplicate export {namespace}.{name}; step 5: callable replacement is unsupported").into());
        }
        if let Some(previous)=crate::context::with(|c|c.store.cell_name(&namespace,name))? {
            let retiring=crate::context::with(|c|c.store.saved_name_context().is_some_and(|(module,_)|previous.metadata["declared_by"]==module && c.store.cell_declaration_retiring(&module,&crate::storage::CellNameKey{domain:None,namespace:namespace.clone(),name:name.into()})));
            if !retiring && (previous.metadata.get("export_definition").is_some() || previous.metadata["declaration_ref"]!=record["value"]) {
                return Err(format!("duplicate export {namespace}.{name}").into());
            }
        }
        let value = if let Some(id) = target.as_u64() {
            id
        } else {
            type_facade(
                text(&target)?,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?
        };
        if let Some(cell)=self.cells.get(&value) {
            if matches!(crate::context::with(|c|c.store.cell_result_required(cell))?.r#type,crate::semantic_plan::values::StaticType::Metric(_)) {return Err("publish metrics through Receiver.name".into());}
        }
        let exported_cell = if let Some(source)=&source {
            Some(crate::context::with(|c|c.store.cell_name(&source.namespace,&source.storage_name()))?.ok_or("alias source is absent")?.cell)
        } else if let Some(cell) = self.cells.get(&value) {
            Some(cell.clone())
        } else if let Some(key) = target.as_str() {
            Some(type_cell(&key, &self.named_types)?)
        } else {
            None
        };
        let p = self
            .projects
            .get_mut(text(&record["project"])?)
            .ok_or("unknown export project")?;
        let ns = p
            .namespaces
            .get_mut(text(&record["namespace"])?)
            .ok_or("unknown export namespace")?;
        let name = text(&record["name"])?;
        ns.members.insert(format!("s:{name}"), value);
        // Callable exports are Lua code, rather than formula declarations.
        // Keep their code aliases until the remaining code-binding index goes.
        if exported_cell.is_none() {
            crate::context::with(|c| {
                c.store.evaluate(&json!({"method":"bind","scope_id":ns.native,"name":name,"target_id":value,"path":record["location"]["path"],"line":record["location"]["line"]}))
            })?;
        }
        ns.definitions
            .insert(name.into(), record["location"].clone());
        if let Some(cell) = exported_cell {
            crate::context::with(|c| {
                c.store.cell_bind(
                    &ns.name,
                    name,
                    &CellName {source:source.clone(),
                        cell: cell.clone(),
                        metadata: {
                            let module=c.store.saved_name_context().map(|(module,_)|module).unwrap_or_default();
                            let mut metadata=c.store.cell_candidates(&ns.name,name)?.into_iter().find(|candidate|candidate.cell==cell && candidate.metadata["declared_by"].as_str().unwrap_or("")==module).map(|candidate|candidate.metadata).unwrap_or_else(||json!({"kind":"export"}));
                            metadata["export_definition"]=record["location"].clone();
                            metadata["facade"]=json!(value);metadata["definition"]=record["location"].clone();
                            metadata["explicit_doc"]=record["doc"].clone();
                            metadata["doc"]=c.store.name_documentation(&record["location"], &record["doc"])?;
                            if metadata.get("declaration_ref").is_none() {metadata["declaration_ref"]=record["value"].clone();}
                            metadata
                        },
                    },
                )
            })?;
        }
        self.pending_namespaces.insert((
            text(&record["project"])?.into(),
            text(&record["namespace"])?.into(),
        ));
        Ok(())
    }
}
impl Project {
    pub(super) fn publish_namespaces(
        &self,
        changed: &std::collections::BTreeSet<String>,
    ) -> Result<()> {
        for ns in changed.iter().filter_map(|key| self.namespaces.get(key)) {
            let imports = ns
                .imports
                .iter()
                .map(|name| {
                    self.namespaces
                        .values()
                        .find(|ns| &ns.name == name)
                        .map(|ns| ns.native)
                        .ok_or_else(|| CoreError::Invalid(format!("unknown namespace {name}")))
                })
                .collect::<Result<Vec<_>>>()?;
            crate::context::with(|c| {
                c.store.evaluate(&json!({"method":"scope","id":ns.native,"parent_id":self.native,"selector":format!("namespace:{}",ns.name),"imports":imports}))
            })?;
        }
        for ns in changed.iter().filter_map(|key| self.namespaces.get(key)) {
            let mut members = BTreeMap::new();
            for (name, fallback) in &ns.members {
                // Logical members are current Names, never saved transport IDs.
                // Only ordinary Lua callable values need the retained code facade.
                if crate::context::with(|c|c.store.cell_name(&ns.name,name.trim_start_matches("s:")))?.is_none() {
                    members.insert(name.clone(),*fallback);
                }
            }
            let descriptor = json!({"kind":"Namespace","project":self.facade,"native_id":ns.native,"name":ns.name,
                "imports":ns.imports,"members":members,"definitions":ns.definitions,"title":ns.presentation["title"],"description":ns.presentation["description"],"layer":ns.presentation["layer"]});
            let descriptor = crate::context::with(|c| c.store.cell_namespace_view(descriptor))?;
            definition(ns.facade, descriptor)?;
        }
        Ok(())
    }
}

//! One store project and its namespace bindings.
use super::*;

impl Graph {
    pub(super) fn validate_family_at(&self, location: &Value, related: &Value, owner: Option<&str>, diagnostic_name: &str, namespace: &str, name: &str) -> Result<()> {
        let family=crate::storage::CellNameKey{domain:Some("*".into()),namespace:namespace.into(),name:name.into()};
        let recipe=CellFormula{operation:"metric-family".into(),inputs:vec![],literals:json!(family)};
        let formula=cell_evaluator()?.select(&recipe,|key|crate::context::with(|c|c.store.cell_selector_bindings(key)),|id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing family candidate")?,c.store.cell_result_required(id)?))))?;
        let cell=complete_at(formula,location,related,owner,diagnostic_name)?;
        crate::context::with(|c|c.store.cell_bind(&format!("@metric-validation/{}",c.store.saved_name_context().map(|(module,_)|module).unwrap_or_default()),&format!("{namespace}.{name}"),&CellName{source:None,cell,metadata:json!({"definition":location,"name":name})}))
    }

    pub(crate) fn name_fact(&mut self, fact: crate::lua_boundary::NameFact, foreign: bool) -> Result<()> {
        use crate::lua_boundary::NameFact;
        match fact {
            NameFact::Project(declaration) => self.project(declaration),
            NameFact::Dimension(declaration) => self.dimension(declaration, foreign),
            NameFact::Binary(binary) => self.binary(binary, foreign),
            NameFact::Unary(unary) => self.unary(unary, foreign),
            NameFact::MetricView(view) => self.metric_view(view),
            NameFact::SetSource(declaration) => {
                let site = declaration.site.clone();
                let result = if foreign { Err("value belongs to another project".into()) } else { self.set_source(declaration) };
                match result {
                    Err(CoreError::Invalid(cause)) => self.constructor_error(&site, "set_source", cause),
                    result => result,
                }
            }
            NameFact::Member(member) => self.member(member, foreign),
            NameFact::Call(call) => self.call(call, foreign),
            NameFact::Sdk(construction) => self.sdk(construction, foreign),
            NameFact::Export(declaration) => self.export(declaration, foreign),
            NameFact::Namespace(declaration) => self.namespace(declaration),
            NameFact::Field(field) => self.publish_field(field, foreign),
            NameFact::Formula(formula) => self.publish_formula(formula, foreign),
            NameFact::FileScope { path, scope } => self.file_scope(path, scope),
            NameFact::DefaultNamespace { path, namespace, location } => {
                let path = crate::context::with(|c| c.store.canonical_file_path(&path));
                crate::context::with(|c| {
                    let scope = "@project/default-namespaces";
                    let cell = match c.store.cell_check_export(scope, &path, None, &Value::Null) {
                        Ok(_) => complete(CellFormula { operation: "namespace".into(), inputs: vec![], literals: json!(namespace) })?,
                        Err(CoreError::Invalid(cause)) => {
                            complete_at(CellFormula { operation: "error".into(), inputs: vec![], literals: json!(cause) },
                                &json!(location), &Value::Null, None, "")?;
                            return Ok(());
                        }
                        Err(error) => return Err(error),
                    };
                    c.store.cell_bind(scope, &path, &CellName {
                        source: None, cell, metadata: json!({"namespace":namespace,"definition":location}),
                    })
                })
            }
            NameFact::NamespaceInclude { namespace, view, location } => {
                let scope = crate::scope::FileScope { imports: vec![view] };
                let cell = complete(CellFormula { operation: "scope".into(), inputs: vec![], literals: json!(scope) })?;
                let location = json!(location);
                crate::context::with(|c| c.store.cell_bind(&namespace, &format!("@include/{}", cell.0), &CellName {
                    source: None, cell, metadata: json!({"definition":location}),
                }))?;
                self.validate_family_at(&location, &Value::Null, None, "", &namespace, "*")
            }
        }
    }
    fn file_scope(&self, path: String, scope: crate::lua_boundary::ExecutedScope) -> Result<()> {
        let import_locations = scope.imports.iter().map(|import| {
            json!({"namespace":import.view.namespace,"definition":import.definition})
        }).collect::<Vec<_>>();
        let mut scope = crate::scope::FileScope { imports: scope.imports.into_iter().map(|import| import.view).collect() };
        scope.canonicalize();
        let formula = cell_evaluator()?.select(
            &CellFormula { operation: "scope".into(), inputs: vec![], literals: json!(scope) },
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |id| crate::context::with(|c| Ok((c.store.cell_formula(id)?.ok_or("missing scope input")?, c.store.cell_result_required(id)?))),
        )?;
        let location = json!({"path":path,"line":1});
        let cell = complete_at(formula, &location, &Value::Null, None, "")?;
        crate::context::with(|c| {
            let key = crate::storage::CellNameKey {
                domain: None, namespace: crate::scope::FILE_SCOPES.into(), name: c.store.canonical_file_path(&path),
            };
            let owner = c.store.saved_name_context().map(|(module, _)| module).unwrap_or_default();
            for old in c.store.cell_candidates(&key.namespace, &key.storage_name())?.into_iter()
                .filter(|old| old.metadata["declared_by"].as_str().unwrap_or("") == owner)
            {
                c.store.cell_retarget_candidate(&key, &owner, &old.cell, &cell)?;
            }
            c.store.cell_bind(&key.namespace, &key.storage_name(), &CellName {
                source: None, cell, metadata: json!({"definition":location,"import_locations":import_locations}),
            })
        })
    }
    fn project(&mut self, declaration: crate::lua_boundary::ProjectDeclaration) -> Result<()> {
        let token = declaration.reference;
        let name = declaration.name.unwrap_or_else(|| "typeql".into());
        let dialect = declaration.dialect.unwrap_or_else(|| "snowflake".into());
        let native = handle("store-project", &())?;
        crate::context::with(|c| {
            c.store.save_scope(Some(native), None, "project:model", None, Vec::new())
        })?;
        let facade = handle("store-project-facade", &())?;
        let project = Project {
            display_sequence: 0,
            native,
            facade,
            dimensions: BTreeMap::new(),
        };
        definition(
            facade,
            json!({"kind":"Project","native_id":native,"name":name,"dialect":dialect}))?;
        self.register_builtins(declaration.builtins)?;
        self.values.insert(format!("{token}:native"), AddressValue::Handle(native));
        self.values.insert(token.clone(), AddressValue::Handle(facade));
        self.projections.insert(facade, token);
        self.project = Some(project);
        Ok(())
    }
    fn namespace(&mut self, declaration: crate::lua_boundary::NamespaceDeclaration) -> Result<()> {
        let name = declaration.name;
        self.values.insert(declaration.reference, AddressValue::Namespace(name.clone()));
        if declaration.borrowed { return Ok(()); }
        let location = json!(declaration.location);
        let cell = complete_at(CellFormula { operation: "namespace".into(), inputs: vec![], literals: json!(name) },
            &location, &Value::Null, None, &name)?;
        crate::context::with(|c| c.store.cell_bind(
            crate::storage::PROJECT_NAMESPACES, &name, &CellName {
                source: None, cell, metadata: json!({"definition":location}),
            },
        ))?;
        Ok(())
    }
    /// Read the ordinary selector without publishing an inspection cell or Scope.
    pub(super) fn editor_candidates(&self, request:&Value)->Result<Value> {
        let receiver=match request["receiver_cell"].as_str() {Some(cell)=>CellId(cell.into()),None=>self.reference_cell(&request["receiver"])?};
        let decision=crate::context::with(|c|crate::dimension_display::select(&c.store,&receiver,&crate::dimension_display::scope_input(&request["scope"])?))?;
        let mut candidates=Vec::new();
        for (index,(key,cell)) in decision.candidates.iter().enumerate() {
            let binding=crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))?.into_iter().find(|binding|binding.cell==*cell).ok_or("missing editor candidate")?;
            let mut row=json!(decision.declarations[index]);
            row["result_type"]=json!(decision.result_types.get(row["name"].as_str().unwrap_or("")));
            row["cell"]=json!(cell.0);
            row["reference"]=json!(self.cell_view(cell,Some(key))?);
            row["binding"]=crate::read_model::binding_descriptor(key,cell,&row["name"],&binding.metadata,request["scope"]["path"].as_str());
            row["definition"]=binding.metadata["definition"].clone();row["doc"]=binding.metadata["doc"].clone();candidates.push(row);
        }
        Ok(json!({"response":{"value":decision.response},"candidates":candidates}))
    }

    fn file_entry_rows(&self, path: &str, wanted: Option<&str>, types_only: bool) -> Result<Vec<(crate::storage::CellNameKey, String, CellName, crate::semantic_plan::values::StaticType)>> {
        use crate::semantic_plan::values::StaticType;
        let scope = self.existing_scope_at(path)?.map(|(_, scope)| scope).unwrap_or_default();
        let (names, _) = if types_only { self.object_scope_names(&scope)? } else { self.file_scope_names(&scope)? };
        let mut visible = BTreeMap::<String, std::collections::BTreeSet<CellId>>::new();
        let mut options = Vec::new();
        for (key, name) in names {
            if wanted.is_some_and(|wanted| wanted != name) {
                continue;
            }
            for binding in crate::context::with(|c| c.store.cell_candidates(&key.namespace, &key.storage_name()))? {
                if types_only {
                    visible.entry(name.clone()).or_default().insert(binding.cell.clone());
                }
                options.push((key.clone(), name.clone(), binding));
            }
        }
        let mut entries = Vec::new();
        for (key, name, binding) in options {
            if types_only && visible.get(&name).is_some_and(|cells| cells.len() != 1) {
                continue;
            }
            let result = crate::context::with(|c| c.store.cell_result_required(&binding.cell))?;
            if matches!(result.r#type, StaticType::Set(_)) || !types_only && matches!(result.r#type, StaticType::Metric(_)) {
                entries.push((key, name, binding, result.r#type));
            }
        }
        Ok(entries)
    }
    pub(crate) fn visible_types(&self, path: &str) -> Result<Vec<(String, crate::semantic_plan::Type, Value)>> {
        use crate::semantic_plan::values::StaticType;
        Ok(self.file_entry_rows(path, None, true)?.into_iter().filter_map(|(_, name, binding, dtype)| match dtype {
            StaticType::Set(dtype) => Some((name, dtype, binding.metadata["definition"].clone())),
            _ => None,
        }).collect())
    }
    pub(super) fn file_entries(&self, request: &Value) -> Result<Value> {
        use crate::semantic_plan::values::StaticType;
        let rows = self.file_entry_rows(request["scope"]["path"].as_str().unwrap_or(""), request["name"].as_str(), request["types"] == true)?;
        Ok(json!(rows.into_iter().map(|(key, name, binding, dtype)| {
            let kind = if matches!(dtype, StaticType::Set(_)) { "dimension" } else { "metric" };
            Ok(json!({"reference":self.cell_view(&binding.cell,Some(&key))?,"name":name,"kind":kind,"definition":binding.metadata["definition"]}))
        }).collect::<Result<Vec<_>>>()?))
    }

    pub(super) fn namespace_catalog(&self)->Result<Value> {
        let mut spaces=Vec::new();
        for (name,_) in crate::context::with(|c|c.store.cell_members(crate::storage::PROJECT_NAMESPACES))? {
            let exports=crate::context::with(|c|c.store.cell_members(&name))?.into_iter().filter(|(name,_)|name!="*" && !name.starts_with("@include/")).map(|(member,binding)|json!({"name":member,"path":format!("namespaces.{name}.{member}"),"definition":binding.metadata["definition"]})).collect::<Vec<_>>();
            spaces.push(json!({"name":name,"exports":exports}));
        }
        Ok(json!(spaces))
    }
    pub(crate) fn namespace_exports(
        &self, request: crate::lua_boundary::NamespaceExports,
    ) -> Result<Vec<crate::lua_boundary::PublishedExport>> {
        use crate::lua_boundary::PublishedExport;
        let cell = match (request.value, request.callable) {
            (Some(value), None) => self.projected_identity(value)?,
            (None, Some(key)) => CellFormula { operation: "code-export".into(), inputs: vec![], literals: json!(key) }.id()?,
            _ => return Err("expected a logical object or callable".into()),
        };
        let mut exports = Vec::new();
        for user in crate::context::with(|c| c.store.cell_users(&cell))? {
            let crate::storage::CellUser::Name { key, .. } = user else { continue; };
            if key.namespace.starts_with('@') || key.name == "*" { continue; }
            for binding in crate::context::with(|c| c.store.cell_candidates(&key.namespace, &key.storage_name()))?
                .into_iter().filter(|binding| binding.cell == cell)
            {
                exports.push(PublishedExport {
                    path: format!("namespaces.{}.{}", key.namespace, key.name),
                    namespace: key.namespace.clone(),
                    name: key.name.clone(),
                    definition: serde_json::from_value(binding.metadata["definition"].clone())
                        .map_err(|error| CoreError::Internal(error.to_string()))?,
                });
            }
        }
        Ok(exports)
    }
    pub(crate) fn namespace_object(&self, namespace: &str, name: &str) -> Result<crate::lua_boundary::NamespaceObject> {
        use crate::lua_boundary::NamespaceObject::*;
        let Some(binding) = crate::context::with(|c| c.store.cell_name(namespace, name))? else { return Ok(Missing) };
        let formula = crate::context::with(|c| c.store.cell_formula(&binding.cell))?.ok_or("object has no formula")?;
        if formula.operation == "code-export" {
            let key = serde_json::from_value(formula.literals).map_err(|error| CoreError::Invalid(error.to_string()))?;
            crate::context::with(|c| c.store.observe_namespace_callable(&key))?;
            return Ok(Callable(key));
        }
        Ok(Dimension(crate::storage::CellNameKey::stored(namespace, name)))
    }
    pub(crate) fn namespace_names(&self, namespace: &str, views: Vec<crate::scope::View>) -> Result<Vec<String>> {
        let scope = crate::scope::FileScope { imports: vec![crate::scope::Import { namespace: namespace.into(), views }] };
        let (names, _) = self.file_scope_names(&scope)?;
        Ok(names.into_iter().map(|(_, name)| name).collect::<std::collections::BTreeSet<_>>().into_iter().collect())
    }
    pub(crate) fn namespace_member(&self, namespace: &str, name: &str) -> Result<Option<u64>> {
        let candidates=crate::context::with(|c|c.store.cell_candidates(namespace,name))?;
        let unique=candidates.iter().map(|binding|binding.cell.clone()).collect::<std::collections::BTreeSet<_>>();
        if unique.len()>1 {return Err(format!("ambiguous namespace export {namespace}.{name}").into());}
        match unique.into_iter().next() {
            Some(cell)=>{
                if crate::context::with(|c| c.store.cell_formula(&cell))?.is_some_and(|formula| formula.operation == "code-export") { return Ok(None); }
                if let crate::semantic_plan::values::Completed{value:crate::semantic_plan::values::Value::Set{source,..},r#type:crate::semantic_plan::values::StaticType::Set(dtype),..}=crate::context::with(|c|c.store.cell_result_required(&cell))? {
                    if matches!(source,None | Some(crate::semantic_plan::values::Source::Product{..} | crate::semantic_plan::values::Source::Union(_) | crate::semantic_plan::values::Source::Input(_))) {
                    let facade=if source.is_some() {self.cell_view(&cell,None)?} else {self.type_view(&dtype)?};
                    let mut body=crate::context::with(|c|c.store.read_definition(facade))?;
                    body["cell"]=json!(cell.0);body["name_reference"]=json!(crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()});
                    // This is an explicit namespace alias, never the canonical builtin.
                    body["alias"]=json!(true);body["named"]=json!(true);body["name"]=json!(name);
                    crate::context::with(|c|{c.views.borrow_mut().insert(facade,body);});
                    return Ok(Some(facade));
                    }
                }
                let facade=self.cell_view(&cell,Some(&crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()}))?;
                let mut body=crate::context::with(|c|c.store.read_definition(facade))?;
                body["name_reference"]=json!(crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()});
                crate::context::with(|c|{c.views.borrow_mut().insert(facade,body);});
                Ok(Some(facade))
            },None=>Ok(None)
        }
    }
    fn export(&mut self, declaration: crate::lua_boundary::ExportDeclaration, foreign: bool) -> Result<()> {
        let reference = declaration.reference.clone();
        let location = json!(declaration.location);
        let name = declaration.name.clone().unwrap_or_default();
        let namespace = match self.values.get(&declaration.namespace) {
            Some(AddressValue::Namespace(name)) => Some(name.clone()),
            _ => None,
        };
        match self.bind_export(declaration, foreign, &location) {
            Err(CoreError::Invalid(cause)) => {
                let previous = if let Some(namespace) = namespace.filter(|_| cause.starts_with("duplicate export ")) {
                    crate::context::with(|c| c.store.cell_name(&namespace, &name))?
                } else { None };
                let related = previous.map(|binding| json!([binding.metadata["definition"], location])).unwrap_or(Value::Null);
                let cell = complete_at(CellFormula { operation: "error".into(), inputs: vec![], literals: json!(cause) },
                    &location, &related, None, &name)?;
                let facade = self.cell_view(&cell, None)?;
                self.cells.insert(facade, cell);
                self.values.insert(reference, AddressValue::Handle(facade));
                Ok(())
            }
            outcome => outcome,
        }
    }
    fn bind_export(
        &mut self, declaration: crate::lua_boundary::ExportDeclaration, foreign: bool, location: &Value,
    ) -> Result<()> {
        use crate::lua_boundary::DimensionInput;
        use crate::storage::{CellInput, CellNameKey};

        if foreign { return Err("value belongs to another project".into()); }
        let AddressValue::Namespace(namespace) = self.address_value(&declaration.namespace)? else {
            return Err("unknown export namespace".into());
        };
        let namespace = namespace.clone();
        let name = declaration.name.as_deref().filter(|name| {
            let mut chars = name.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }).ok_or("export name must be an identifier")?;
        if declaration.invalid {
            crate::context::with(|c| c.store.cell_check_export(&namespace, name, None, &Value::Null))?;
            return Err("namespace exports must be dimensions, metrics or functions".into());
        }
        let key = CellNameKey { domain: None, namespace: namespace.clone(), name: name.into() };
        if let Some(previous) = crate::context::with(|c| c.store.cell_name(&namespace, name))? {
            let retiring = crate::context::with(|c| c.store.saved_name_context().is_some_and(|(module, _)| {
                previous.metadata["declared_by"] == module && c.store.cell_declaration_retiring(&module, &key)
            }));
            let initial_declaration = matches!(&declaration.value, Some(DimensionInput::Address(reference)) if previous.metadata["declaration_ref"] == *reference);
            if !retiring && (previous.metadata.get("export_definition").is_some() || !initial_declaration) {
                return Err(format!("duplicate export {namespace}.{name}").into());
            }
        }
        if let Some(callable) = declaration.callable {
            crate::context::with(|c| c.store.define_namespace_callable(&callable.key, callable.code))?;
            let cell = complete_at(CellFormula { operation: "code-export".into(), inputs: vec![], literals: json!(callable.key) },
                location, &Value::Null, None, name)?;
            return crate::context::with(|c| c.store.cell_bind(&namespace, name, &CellName {
                source: None, cell, metadata: json!({"kind":"function","definition":location,"export_definition":location}),
            }));
        }
        let input = self.returned_reference(declaration.value.ok_or("namespace object has no logical declaration")?)?;
        let (cell, source) = match (declaration.source, input) {
            (Some(source), _) | (None, CellInput::Name(source)) => {
                let binding = crate::context::with(|c| c.store.cell_name(&source.namespace, &source.storage_name()))?.ok_or("alias source is absent")?;
                // A nominal declaration may already bind its own key before the
                // export site is attached. Only true aliases follow another Name.
                let owner = (source != key).then_some(source);
                (binding.cell, owner)
            }
            (None, CellInput::Cell(cell)) => (cell, None),
        };
        if matches!(crate::context::with(|c| c.store.cell_result_required(&cell))?.r#type, crate::semantic_plan::values::StaticType::Metric(_)) {
            return Err("publish metrics through Receiver.name".into());
        }
        let doc = json!(declaration.doc);
        crate::context::with(|c| {
            let module = c.store.saved_name_context().map(|(module, _)| module).unwrap_or_default();
            let mut metadata = c.store.cell_candidates(&namespace, name)?.into_iter()
                .find(|candidate| candidate.cell == cell && candidate.metadata["declared_by"].as_str().unwrap_or("") == module)
                .map(|candidate| candidate.metadata).unwrap_or_else(|| json!({"kind":"export"}));
            metadata["export_definition"] = location.clone();
            metadata["definition"] = location.clone();
            metadata["explicit_doc"] = doc.clone();
            metadata["doc"] = c.store.name_documentation(location, &doc)?;
            c.store.cell_bind(&namespace, name, &CellName { source, cell, metadata })
        })?;
        Ok(())
    }
}

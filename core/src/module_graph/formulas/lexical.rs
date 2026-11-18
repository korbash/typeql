//! Candidates come exclusively from the executed imports of the access file.
//! Namespace exports do not grant visibility and source positions never rank.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn file_scope_key(record:&Value)->crate::storage::CellNameKey {
        crate::storage::CellNameKey{domain:None,namespace:crate::scope::FILE_SCOPES.into(),name:crate::context::with(|c|c.store.canonical_file_path(record["scope"]["path"].as_str().or_else(||record["location"]["path"].as_str()).unwrap_or("")))}
    }
    pub(in crate::module_graph) fn selection_scope_key(record:&Value)->crate::storage::CellNameKey {
        if record["scope"]["namespace"].is_string() || record["scope"].get("source").is_some() {
            crate::storage::CellNameKey { domain: None, namespace: crate::scope::FILE_SCOPES.into(), name: "@project/qualified-binding".into() }
        } else {Self::file_scope_key(record)}
    }
    pub(in crate::module_graph) fn existing_scope(&self,record:&Value)->Result<Option<(CellId,crate::scope::FileScope)>> {
        let key=Self::file_scope_key(record);
        if let Some(binding)=crate::context::with(|c|c.store.cell_name(&key.namespace,&key.storage_name()))? {
            if let Some(formula)=crate::context::with(|c|c.store.cell_formula(&binding.cell))? {
                if let Some(scope)=crate::semantic_plan::saved::Evaluator::scope_context(&formula)? {return Ok(Some((binding.cell,scope)));}
            }
        }
        Ok(None)
    }
    pub(in crate::module_graph) fn file_scope_value(&self,record:&Value)->Result<(CellId,crate::scope::FileScope)> {
        if let Some(source)=record["scope"].get("source") {
            let mut record=record.clone();
            let id=integer(&self.resolve(source)?)?;let handle=read(id)?;
            if handle["kind"]!="PhysicalSource"{return Err("column view requires a physical source handle".into());}
            record["scope"]["namespace"]=json!(format!("@project/source-columns/{}",text(&handle["key"])?));
            record["scope"].as_object_mut().unwrap().remove("source");
            return self.file_scope_value(&record);
        }
        if let Some(namespace)=record["scope"]["namespace"].as_str() {
            let scope=crate::scope::FileScope{imports:vec![crate::scope::Import{namespace:namespace.into(),views:serde_json::from_value(record["scope"].get("views").cloned().unwrap_or_else(||json!([]))).map_err(|e|CoreError::Invalid(e.to_string()))?}]};
            return Ok((complete(CellFormula{operation:"scope".into(),inputs:vec![],literals:json!(scope)})?,scope));
        }
        if let Some(scope)=self.existing_scope(record)? {return Ok(scope);}
        let scope=crate::scope::FileScope::default();
        let cell=complete(CellFormula{operation:"scope".into(),inputs:vec![],literals:json!(scope)})?;
        Ok((cell,scope))
    }
    pub(super) fn file_candidates(&self,record:&Value,receiver:&Expression)->Result<Vec<Value>> {
        let decision=self.lookup_decision(record,receiver,Some("interface"))?;self.selection_descriptors(&decision)
    }
    pub(super) fn selection_descriptors(&self,decision:&crate::semantic_plan::saved::Selection)->Result<Vec<Value>> {
        let mut rows=Vec::new();
        for (index,(key,cell)) in decision.candidates.iter().enumerate() {
            let mut row=decision.declarations[index].clone();
            let candidates=crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))?;
            let binding=candidates.into_iter().find(|binding|binding.cell==*cell).ok_or("selected binding disappeared during presentation")?;
            let facade=self.cell_view(cell,Some(key))?;
            let declaration=binding.metadata["facade"].as_u64().and_then(|facade|read(facade).ok())
                .filter(|body|body["cell"]==cell.0 && body["syntax"]["declaration"]==true)
                .and_then(|body|body["syntax"]["native_id"].as_u64());
            row["name_key"]=json!(key);row["facade"]=json!(facade);row["declaration"]=json!(declaration);row["reference"]=json!(facade);
            row["definition"]=binding.metadata["definition"].clone();row["doc"]=binding.metadata["doc"].clone();row["export_path"]=json!(format!("{}.{}",key.namespace,key.name));
            rows.push(row);
        }
        Ok(rows)
    }
    pub(in crate::module_graph) fn file_scope_names(&self,scope:&crate::scope::FileScope)->Result<(std::collections::BTreeSet<(crate::storage::CellNameKey,String)>,std::collections::BTreeSet<crate::storage::CellNameKey>)> {
        self.scope_inventory(scope,false)
    }
    pub(in crate::module_graph) fn object_scope_names(&self,scope:&crate::scope::FileScope)->Result<(std::collections::BTreeSet<(crate::storage::CellNameKey,String)>,std::collections::BTreeSet<crate::storage::CellNameKey>)> {
        self.scope_inventory(scope,true)
    }
    // Object/type presentation uses original export names. It does not alter
    // metric selection or infer a value family from an optional key domain.
    fn scope_inventory(&self,scope:&crate::scope::FileScope,objects:bool)->Result<(std::collections::BTreeSet<(crate::storage::CellNameKey,String)>,std::collections::BTreeSet<crate::storage::CellNameKey>)> {
        let mut scope=scope.clone();
        if objects {for import in &mut scope.imports {import.views.clear();}}
        crate::scope::visible_names(&scope,None,|namespace| {
            let mut members=Vec::new();let mut includes=Vec::new();
            let key=crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:"*".into()};
            for crate::semantic_plan::saved::NameBinding{name,cell,..} in crate::context::with(|c|c.store.cell_selector_bindings(&key))? {
                if name.starts_with("@include/") {if let crate::semantic_plan::values::Value::Scope(scope)=crate::context::with(|c|c.store.cell_result_required(&cell))?.value {includes.extend(scope.imports);}}
                else if name!="*" && !name.starts_with('@') && (!objects || !name.contains('\0')) {members.push(name);}
            }
            if objects {for import in &mut includes {import.views.clear();}}
            Ok((members,includes))
        })
    }
    pub(super) fn lookup_formula(&self,record:&Value,receiver:&Expression,method:Option<&str>)->Result<CellFormula> {Ok(self.lookup_decision(record,receiver,method)?.formula)}
    pub(in crate::module_graph) fn lookup_decision(&self,record:&Value,receiver:&Expression,method:Option<&str>)->Result<crate::semantic_plan::saved::Selection> {
        let (scope,_)=self.file_scope_value(record)?;
        let formula=CellFormula{operation:if method.is_some(){"lookup-read"}else{"member"}.into(),
            inputs:vec![crate::storage::CellInput::Cell(receiver.cell.clone()),crate::storage::CellInput::Cell(scope),crate::storage::CellInput::Name(Self::selection_scope_key(record))],
            literals:json!({"lookup":{"name":record["name"],"method":method,"qualified":record["scope"]["namespace"].is_string() || record["scope"].get("source").is_some(),"file_scope":Self::selection_scope_key(record)}})};
        let mut evaluator=cell_evaluator()?;
        evaluator.select_decision(&formula,|key|crate::context::with(|c|c.store.cell_selector_bindings(key)),
            |cell|crate::context::with(|c|Ok((c.store.cell_formula(cell)?.ok_or("missing selection input")?,c.store.cell_result_required(cell)?))))
    }
}

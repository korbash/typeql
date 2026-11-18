//! Candidates come exclusively from the executed imports of the access file.
//! Namespace exports do not grant visibility and source positions never rank.
use super::*;
use crate::lua_boundary::DisplayScope;
impl Graph {
    fn file_scope_key(path: &str) -> crate::storage::CellNameKey {
        crate::storage::CellNameKey {
            domain: None, namespace: crate::scope::FILE_SCOPES.into(),
            name: crate::context::with(|c| c.store.canonical_file_path(path)),
        }
    }
    pub(in crate::module_graph) fn display_scope(record: &Value) -> Result<DisplayScope> {
        record.get("scope").filter(|scope| !scope.is_null())
            .map(|scope| serde_json::from_value(scope.clone()).map_err(|error| CoreError::Invalid(error.to_string())))
            .transpose().map(Option::unwrap_or_default)
    }
    pub(in crate::module_graph) fn selection_scope_key_for(scope: &DisplayScope, path: Option<&str>) -> crate::storage::CellNameKey {
        if scope.namespace.is_some() || scope.source.is_some() {
            crate::storage::CellNameKey { domain: None, namespace: crate::scope::FILE_SCOPES.into(), name: "@project/qualified-binding".into() }
        } else {
            Self::file_scope_key(scope.path.as_deref().or(path).unwrap_or(""))
        }
    }
    pub(in crate::module_graph) fn existing_scope(&self, record: &Value) -> Result<Option<(CellId, crate::scope::FileScope)>> {
        self.existing_scope_at(record["scope"]["path"].as_str().or_else(|| record["location"]["path"].as_str()).unwrap_or(""))
    }
    fn existing_scope_at(&self, path: &str) -> Result<Option<(CellId, crate::scope::FileScope)>> {
        let key = Self::file_scope_key(path);
        if let Some(binding) = crate::context::with(|c| c.store.cell_name(&key.namespace, &key.storage_name()))? {
            if let Some(formula) = crate::context::with(|c| c.store.cell_formula(&binding.cell))? {
                if let Some(scope) = crate::semantic_plan::saved::Evaluator::scope_context(&formula)? {
                    return Ok(Some((binding.cell, scope)));
                }
            }
        }
        Ok(None)
    }
    pub(in crate::module_graph) fn file_scope_value_for(&self, input: &DisplayScope, path: Option<&str>) -> Result<(CellId, crate::scope::FileScope)> {
        let namespace = if let Some(source) = &input.source {
            Some(format!("@project/source-columns/{}", self.physical_binding_key(source.clone())?))
        } else {
            input.namespace.clone()
        };
        let scope = if let Some(namespace) = namespace {
            crate::scope::FileScope { imports: vec![crate::scope::Import { namespace, views: input.views.clone().unwrap_or_default() }] }
        } else if let Some(scope) = self.existing_scope_at(input.path.as_deref().or(path).unwrap_or(""))? {
            return Ok(scope);
        } else {
            crate::scope::FileScope::default()
        };
        let cell = complete(CellFormula { operation: "scope".into(), inputs: vec![], literals: json!(scope) })?;
        Ok((cell, scope))
    }
    pub(super) fn selection_descriptors(&self,decision:&crate::semantic_plan::saved::Selection)->Result<Vec<Value>> {
        let mut rows=Vec::new();
        for (index,(key,cell)) in decision.candidates.iter().enumerate() {
            let mut row=json!(decision.declarations[index]);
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
    pub(in crate::module_graph) fn lookup_decision(&self, record: &Value, receiver: &Expression, method: Option<&str>) -> Result<crate::semantic_plan::saved::Selection> {
        self.lookup_decision_for(record["name"].as_str(), &Self::display_scope(record)?, record["location"]["path"].as_str(), receiver, method)
    }
    pub(super) fn lookup_decision_for(&self, name: Option<&str>, context: &DisplayScope, path: Option<&str>, receiver: &Expression, method: Option<&str>) -> Result<crate::semantic_plan::saved::Selection> {
        let (scope, _) = self.file_scope_value_for(context, path)?;
        let scope_key = Self::selection_scope_key_for(context, path);
        let formula = CellFormula {
            operation: if method.is_some() { "lookup-read" } else { "member" }.into(),
            inputs: vec![
                crate::storage::CellInput::Cell(receiver.cell.clone()),
                crate::storage::CellInput::Cell(scope),
                crate::storage::CellInput::Name(scope_key.clone()),
            ],
            literals: json!({"lookup":{"name":name,"method":method,"qualified":context.namespace.is_some() || context.source.is_some(),"file_scope":scope_key}}),
        };
        let mut evaluator = cell_evaluator()?;
        evaluator.select_decision(&formula, |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |cell| crate::context::with(|c| Ok((c.store.cell_formula(cell)?.ok_or("missing selection input")?, c.store.cell_result_required(cell)?))))
    }
}

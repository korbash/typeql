//! Expression restoration, formula results and symbolic arguments.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn expression(&self, reference: &Value) -> Result<Expression> {
        let reference = serde_json::from_value(reference.clone())
            .map_err(|error| CoreError::Invalid(error.to_string()))?;
        self.expression_for(reference)
    }
    pub(in crate::module_graph) fn expression_for(&self, input: crate::lua_boundary::DimensionInput) -> Result<Expression> {
        use crate::lua_boundary::DimensionInput;
        let (id, symbolic_cell) = match input {
            DimensionInput::Handle(id) => (id, None),
            DimensionInput::Address(address) if address.starts_with("@typeql:") => {
                let value = self.address_value(&address)?;
                if let Some(key) = value.as_type() {
                    let cell = self.type_cell(key)?;
                    (self.cell_view(&cell, None)?, Some(cell))
                } else {
                    (value.as_u64().ok_or("expected a logical reference")?, None)
                }
            }
            input => {
                let cell = self.syntax_cell(input)?;
                (self.cell_view(&cell, None)?, Some(cell))
            }
        };
        if let Some(value) = self.expressions.get(&id) {
            return Ok(value.clone());
        }
        let spec = read(id)?;
        if spec["kind"] == "Error" {
            return Err(text(&spec["message"])?.into());
        }
        let (raw, dtype, project, source, dimension) = match spec["kind"].as_str() {
            Some("Metric") => {
                let raw = integer(&spec["native_id"])?;
                let metric = crate::catalog::metric_data(raw)?;
                (
                    raw,
                    metric.returns.clone(),
                    spec["project"].as_u64().unwrap_or(0),
                    None,
                    false,
                )
            }
            Some("Dimension") => {
                let owner = &spec["owner"];
                (
                    if owner["value"].is_null() {0} else {integer(&read(integer(&owner["value"])?)?["native_id"])?},
                    text(&spec["key"])?.into(),
                    owner["project"].as_u64().or_else(|| self.project.as_ref().map(|p| p.facade)).unwrap_or(0),
                    Some(id),
                    true,
                )
            }
            Some("Expression") => {
                let syntax = &spec["syntax"];
                (
                    syntax["value"].as_u64().unwrap_or(0),
                    key(integer(&syntax["dtype"])?)?,
                    syntax["project"]
                        .as_u64()
                        .or_else(|| self.project.as_ref().map(|p| p.facade))
                        .unwrap_or(0),
                    syntax["source"].as_u64(),
                    false,
                )
            }
            _ => return Err("expected a dimension or expression reference".into()),
        };
        let binding=spec.get("name_reference").filter(|value|value.is_object());
        let cell = if let Some(cell) = symbolic_cell {cell} else if let Some(binding)=binding {self.name_input(binding)?} else {self
            .cells
            .get(&id)
            .cloned()
            .or_else(|| spec["cell"].as_str().map(|s| CellId(s.into())))
            .map(Ok)
            .unwrap_or_else(|| self.formula_input(raw, &dtype))?};
        let projection = spec["syntax"]["projection"]
            .as_object()
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, facade)| {
                        let field = read(integer(facade)?)?;
                        let raw = field["native_id"]
                            .as_u64()
                            .or_else(|| field["syntax"]["value"].as_u64())
                            .ok_or("invalid projection metric")?;
                        Ok((name.clone(), raw))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()
            })
            .transpose()?;
        Ok(Expression {
            cell,
            facade: id,
            raw,
            dtype,
            project,
            source,
            dimension,
            method: None,
            namespace: None,
            projection,
        })
    }
    pub(in crate::module_graph) fn expose_operand_view(&self, id: u64, raw: bool) -> Result<()> {
        let Some(value) = self.expressions.get(&id) else { return Ok(()); };
        if raw {
            crate::context::with(|c| c.views.borrow_mut().insert(id, json!({
                "kind":"Metric","cell":value.cell.0,"native_id":value.raw,"project":(value.project != 0).then_some(value.project),
            })));
        } else if value.method.is_some() || value.namespace.is_some() {
            let dtype = type_facade(&value.dtype, &self.type_facades, &self.named_types, None, &Value::Null)?;
            let raw_call = value.method.is_some() && read(value.facade)?["kind"] == "Metric";
            let syntax = json!({
                "value":value.raw,"dtype":dtype,"project":(value.project != 0).then_some(value.project),
                "source":value.source,"method_name":value.method,"method_receiver":value.method.as_ref().map(|_|value.facade),
                "member_namespace":value.namespace,"namespace_receiver":value.namespace.as_ref().map(|_|value.facade),
                "raw_call":raw_call,"components":[],
            });
            crate::context::with(|c| c.views.borrow_mut().insert(id, json!({"kind":"Expression","cell":value.cell.0,"syntax":syntax})));
        }
        Ok(())
    }

    pub(super) fn expression_result_at(
        &mut self, site: &crate::lua_boundary::ExpressionSite, name: &str,
        input: &Expression, raw: u64, dtype: &str, operation: &str, formula: CellFormula, declaration: Option<u64>,
    ) -> Result<()> {
        let cell = complete_at(formula, &json!(site.location), &Value::Null, None, name)?;
        let facade = handle("cell-expression-facade", &(&cell, declaration))?;
        let projection = if operation == "member" {
            input.projection.clone()
        } else {
            None
        };
        let mut projected = BTreeMap::new();
        for (name, native) in projection.as_ref().into_iter().flatten() {
            let metric = handle("cell-projection-metric", &(&cell, name))?;
            definition(
                metric,
                json!({"kind":"Metric","native_id":native,"project":input.project}))?;
            projected.insert(name.clone(), metric);
        }
        let preferred = read(declaration.unwrap_or(input.facade))
            .ok()
            .and_then(|v| {
                v["syntax"]["dtype"]
                    .as_u64()
                    .or_else(|| v["owner"]["dtype"].as_u64())
            })
            .filter(|id| key(*id).is_ok_and(|key| key == dtype));
        let dtype_facade = match preferred {
            Some(id) => id,
            None => type_facade(
                dtype,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?,
        };
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":raw,"dtype":dtype_facade,"project":if input.project==0{None}else{Some(input.project)},"source":input.source,
            "decl":declaration,"projection":if projection.is_some(){json!(projected)}else{Value::Null},"declaration":false,"components":[]}}))?;
        let value = Expression {
            cell: cell.clone(),
            facade,
            raw,
            dtype: dtype.into(),
            project: input.project,
            source: input.source,
            dimension: false,
            method: None,
            namespace: None,
            projection,
        };
        self.expressions.insert(facade, value);
        self.cells.insert(facade, cell);
        self.values.insert(site.reference.clone(), AddressValue::Handle(facade));
        self.projections.insert(facade, site.reference.clone());
        Ok(())
    }
    pub(in crate::module_graph) fn complete_expression(&mut self, site: &crate::lua_boundary::ExpressionSite, name: &str, formula: CellFormula) -> Result<()> {
        let cell = complete_at(formula, &json!(site.location), &Value::Null, None, name)?;
        let view = self.cell_view(&cell, None)?;
        self.cells.insert(view, cell);
        self.values.insert(site.reference.clone(), AddressValue::Handle(view));
        self.projections.insert(view, site.reference.clone());
        Ok(())
    }
    pub(in crate::module_graph) fn constructor_error(&mut self, site: &crate::lua_boundary::ExpressionSite, name: &str, cause: String) -> Result<()> {
        self.complete_expression(site, name, CellFormula { operation: "error".into(), inputs: vec![], literals: json!(cause) })
    }
    pub(in crate::module_graph) fn reference_cell(&self,reference:&Value)->Result<CellId> {
        if reference.get("$typeql_set").is_some() || reference.get("$typeql_cell").is_some() {
            return self.type_reference_cell(reference);
        }
        if let Some(binding) = reference.get("$typeql_name") { return self.name_input(binding); }
        let resolved = self.resolve(reference)?;
        // Canonical type keys and symbolic/numeric views share one identity
        // boundary. Reading a type identity never publishes its formula cells.
        if let Some(key) = resolved.as_str() {
            return super::super::cell_facades::type_cell_id(key, &self.named_types);
        }
        let id=integer(&resolved)?;
        let spec=read(id)?;
        if let Some(binding)=spec.get("name_reference").filter(|value|value.is_object()) {return self.name_input(binding);}
        if let Some(cell)=self.cells.get(&id) {return Ok(cell.clone())}
        spec["cell"].as_str().map(|s|CellId(s.into())).ok_or_else(||CoreError::Internal("reference has no immutable cell".into()))
    }
    pub(in crate::module_graph) fn name_input(&self,binding:&Value)->Result<CellId> {
        let key:crate::storage::CellNameKey=serde_json::from_value(binding.clone()).map_err(|e|CoreError::Invalid(e.to_string()))?;
        self.named_input(key)
    }
    pub(in crate::module_graph) fn named_input(&self,key:crate::storage::CellNameKey)->Result<CellId> {
        let formula=CellFormula{operation:"lookup-read".into(),inputs:vec![crate::storage::CellInput::Name(key.clone())],literals:json!({"lookup":{"binding":key,"method":"value"}})};
        let formula=cell_evaluator()?.select(&formula,|key|crate::context::with(|c|c.store.cell_selector_bindings(key)),|id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing namespace type formula")?,c.store.cell_result_required(id)?))))?;
        complete(formula)
    }
    pub(in crate::module_graph) fn type_reference_cell(&self,reference:&Value)->Result<CellId> {
        if reference.is_object() {
            let input = serde_json::from_value(reference.clone()).map_err(|error| CoreError::Invalid(error.to_string()))?;
            self.syntax_cell(input)
        } else {type_cell(text(&self.resolve(reference)?)?,&self.named_types)}
    }
    pub(in crate::module_graph) fn nullable_type_input(&self,input:CellId)->Result<CellId> {
        let null=self.semantics()?["null"].clone();
        let null=type_cell(text(&null)?,&self.named_types)?;
        complete(CellFormula{operation:"set".into(),inputs:vec![crate::storage::CellInput::Cell(input),crate::storage::CellInput::Cell(null)],literals:json!({"key":"","tag":"union","parts":[0,1],"base_union":true})})
    }
}

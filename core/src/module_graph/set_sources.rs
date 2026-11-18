//! Sources of set expressions are constructed by the record executor.
use super::formulas::{project_native_id, read};
use super::*;
use crate::lua_boundary::SetSourceDeclaration;
impl Graph {
    pub(super) fn set_row(
        &self,
        project: u64,
        plan: u64,
        dtype: &str,
        schema: &[crate::catalog::Column],
    ) -> Result<u64> {
        let null = self.semantics()?["null"].clone();
        let native = project_native_id(project)?;
        let source_plan = crate::context::with(|c| c.catalog.borrow().plans.get(&plan))?
            .ok_or("missing set source plan")?;
        let source = json!({"tag":"plan","id":plan,"dependency_tag":source_plan.tag});
        let mut fields = BTreeMap::new();
        let mut ordered = Vec::new();
        for column in schema {
            let name = column.name.as_str();
            let dtype = column.type_key.as_deref().ok_or("missing set source type")?;
            let expression = json!({"tag":"field","plan":plan,"name":name});
            let formula = column.formula.map_or_else(|| expression.clone(), |formula| json!(formula));
            let value = crate::metric_create::evaluate(
                &json!({"scalar":{"method":"scalar_result","left":dtype,"null":(null)},"expression":expression,"formula":formula,
                "metric":{"project_id":native,"shape":"scalar","source":source,"name":name,"doc":column.description,"explicit_returns":true,"unique":column.unique,
                    "nullable":column.nullable,"unused":column.unused,"annotations":{"physical":column.physical}}}),
            )?;
            let id = integer(&value["id"])?;
            fields.insert(name, id);
            ordered.push(id);
        }
        let expression = json!({"tag":"record","plan":plan});
        let result = crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":(null)},"expression":expression,"formula":expression,
            "metric":{"project_id":native,"shape":"row","source":source,"plan":plan,"name":source_plan.name,"explicit_returns":true,"fields":fields,"ordered_fields":ordered}}),
        )?;
        integer(&result["id"])
    }
    pub(super) fn set_source(&mut self, declaration: SetSourceDeclaration) -> Result<()> {
        let SetSourceDeclaration { site, dtype, name, operation, identity, left, right, scalar_type, element_type, sets } = declaration;
        let mut source = operation.as_deref().unwrap_or("union");
        if source == "product" { return Err("product dimensions use their owned set cell".into()); }
        crate::context::with_sets(|engine| {
            for node in sets.nodes { engine.insert(node)?; }
            Ok(())
        })?;
        let mut names = sets.names;
        for annotation in sets.expression_names {
            names.insert(self.project_type(annotation.value)?, annotation.metadata);
        }
        let project = self
            .project
            .as_ref()
            .ok_or("missing set source project")?
            .facade;
        let target_type = self.declaration_operand(dtype.clone(), true)?;
        let dtype = self.project_type(dtype)?;
        let mut inputs = vec![target_type.clone()];
        let left = left.and_then(|operand| operand.reference)
            .map(|operand| self.expression_for(operand))
            .transpose()?;
        let right = right.and_then(|operand| operand.reference)
            .map(|operand| self.expression_for(operand))
            .transpose()?;
        if let Some(left) = &left {
            inputs.push(left.cell.clone());
        }
        if let Some(right) = &right {
            inputs.push(right.cell.clone());
        }
        let semantics = self.semantics()?;
        let identity = identity.as_deref().unwrap_or("value");
        let element_type = element_type.map(|input| self.project_type(input)).transpose()?;
        let fallback = element_type.as_deref().unwrap_or_else(|| semantics["builtins"]["String"].as_str().unwrap_or(""));
        let intersection = (source == "intersection")
            .then(|| (left.as_ref().map(|value| value.dtype.as_str()), right.as_ref().map(|value| value.dtype.as_str())));
        let finite = crate::context::with_sets(|engine| crate::semantics::finite_values(engine, &dtype, intersection, fallback))?;
        if finite.is_none() {
            source = "virtual";
        }
        let formula = CellFormula {
            operation: format!("set-source-{source}"),
            inputs: (inputs)
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
            literals: json!({"identity":identity,"values":finite.as_ref().map(|finite| &finite.values)}),
        };
        let cell = complete_at(formula, &json!(site.location), &Value::Null, None, name.as_deref().unwrap_or(""))?;
        let plan = handle("set-source-plan", &cell)?;
        let raw = {
            let scalar = scalar_type
                .map(|input| self.project_type(input))
                .transpose()?
                .unwrap_or_else(|| finite.as_ref().map(|finite| finite.dtype.clone()).unwrap_or_else(|| dtype.clone()));
            let schema = vec![crate::catalog::Column {
                name: identity.into(), type_key: Some(scalar), unique: true, ..Default::default()
            }];
            let rows = finite.as_ref()
                .map(|finite| &finite.values)
                .into_iter()
                .flatten()
                .map(|value| BTreeMap::from([(identity.to_owned(), value.clone())]))
                .collect::<Vec<_>>();
            let fact_domain = if source == "virtual" {
                None
            } else {
                finite.as_ref().map(|finite| crate::context::with_sets(|e| e.carrier(&finite.dtype))).transpose()?
            };
            let name = match name.as_deref() {
                Some(name) => name.to_owned(),
                None => crate::context::with_sets(|e| {
                    let names = names.iter()
                        .filter(|(_, metadata)| metadata.named)
                        .map(|(key, metadata)| (key.clone(), json!(metadata.name)))
                        .collect::<serde_json::Map<_, _>>();
                    crate::type_presentation::source_name(
                        e,
                        &dtype,
                        text(&semantics["builtins"]["Bool"])?,
                        &Value::Object(names),
                    )
                })?,
            };
            crate::catalog::register_plans(vec![crate::catalog::Plan {
                id: plan as usize, tag: if source == "virtual" { "model" } else { "values" }.into(),
                name, identity: Some(identity.into()), fact_domain, schema: schema.clone(), rows,
                ..Default::default()
            }])?;
            self.set_row(
                project,
                plan,
                text(&semantics["builtins"]["Record"])?,
                &schema,
            )?
        };
        let facade = handle("set-source-facade", &cell)?;
        let metric = handle("set-source-row", &cell)?;
        definition(
            metric,
            json!({"kind":"Metric","native_id":raw,"project":project}))?;
        let ty = type_facade(
            &dtype,
            &self.type_facades,
            &self.named_types,
            name.as_deref(),
            &json!(names),
        )?;
        let mut body = read(ty)?;
        body["cell"] = json!(cell.0);
        body["owner"] = json!({"project":project,"dtype":ty,"value":metric,"catalog":[facade],"lifted_fields":{},"row_fields":false,"operation":source,"enumerated":source!="virtual"});
        definition(facade, body)?;
        self.cells.insert(facade, cell.clone());
        self.expressions.insert(
            facade,
            super::formulas::Expression {
                cell,
                facade,
                raw,
                dtype: dtype.clone(),
                project,
                source: Some(facade),
                dimension: true,
                method: None,
                namespace: None,
                projection: None,
            },
        );
        let reference = site.reference.as_str();
        self.values.insert(reference.into(), AddressValue::Handle(facade));
        self.values
            .insert(format!("{reference}:type"), AddressValue::Type(dtype));
        self.values.insert(format!("{reference}:row"), AddressValue::Handle(raw));
        self.projections.insert(facade, reference.into());
        Ok(())
    }
}

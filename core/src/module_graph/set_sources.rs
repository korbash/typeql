//! Sources of set expressions are constructed by the record executor.
use super::formulas::read;
use super::*;
impl Graph {
    pub(super) fn set_row(
        &self,
        project: u64,
        plan: u64,
        dtype: &str,
        schema: &[Value],
    ) -> Result<u64> {
        let null = self.semantics()?["null"].clone();
        let native = integer(&read(project)?["native_id"])?;
        let source_plan = crate::context::with(|c| c.catalog.borrow().plans.get(&plan))?
            .ok_or("missing set source plan")?;
        let source = json!({"tag":"plan","id":plan,"dependency_tag":source_plan.tag});
        let mut fields = BTreeMap::new();
        let mut ordered = Vec::new();
        for column in schema {
            let name = text(&column["name"])?;
            let dtype = text(&column["type_key"])?;
            let expression = json!({"tag":"field","plan":plan,"name":name});
            let formula = column
                .get("formula")
                .filter(|value| !value.is_null())
                .unwrap_or(&expression);
            let value = crate::metric_create::evaluate(
                &json!({"scalar":{"method":"scalar_result","left":dtype,"null":(null)},"expression":expression,"formula":formula,
                "metric":{"project_id":native,"shape":"scalar","source":source,"name":name,"doc":column["description"],"explicit_returns":true,"unique":column["unique"]==true,
                    "nullable":column["nullable"],"unused":column["unused"]==true,"unused_origins":column["unused_origins"],"annotations":{"physical":column["physical"]}}}),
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
    fn cross_source(&self, left: u64, right: u64, plan: u64, project: u64) -> Result<u64> {
        let left = crate::catalog::metric_data(left)?;
        let mut right = crate::catalog::metric_data(right)?;
        fn column(name: &str, id: u64) -> Result<Value> {
            let metric = crate::catalog::metric_data(id)?;
            Ok(
                json!({"name":name,"kind":storage(&metric.dtype)?["kind"],"type_key":metric.returns,"nullable":metric.nullable,"unique":metric.unique,
                "expression":metric.expression,"formula":metric.formula,"description":metric.doc,"unused":metric.unused}),
            )
        }
        fn key(row: &crate::catalog::Metric) -> Result<u64> {
            let plan = crate::context::with(|c| {
                c.catalog
                    .borrow()
                    .plans
                    .get(&row.plan.ok_or("product component needs a source plan")?)
            })?
            .ok_or("missing product source plan")?;
            if let Some(name) = plan.identity.as_deref() {
                if let Some(id) = row.fields.get(name) {
                    return Ok(*id);
                }
            }
            for name in ["__fact", "value"] {
                if let Some(id) = row.fields.get(name) {
                    return Ok(*id);
                }
            }
            let ids = &row.ordered_fields;
            let first = *ids
                .first()
                .ok_or("product component needs at least one metric")?;
            if ids.len() == 1 {
                return Ok(first);
            }
            let inputs = ids
                .iter()
                .skip(1)
                .map(|id| json!({"handle":id}))
                .collect::<Vec<_>>();
            let mut semantics = json!({"method":"scalar_result","null":"0","builtins":{}});
            crate::context::with(|c| -> Result<()> {
                for (name, binding) in c.store.cell_members("@sdk")? {
                    semantics["builtins"][&name] = binding.metadata["key"].clone();
                }
                Ok(())
            })?;
            semantics["null"] = semantics["builtins"]["Null"].clone();
            integer(
                &crate::metric_operation::apply(
                    crate::metric_operation::Operation::Call,
                    first,
                    &inputs,
                    &json!({"call":"tuple"}),
                    &semantics,
                    None,
                )?["id"],
            )
        }
        if left.plan == right.plan {
            let duplicate = handle("cross-right-source", &plan)?;
            let schema = right
                .ordered_fields
                .iter()
                .map(|id| {
                    let metric = crate::catalog::metric_data(*id)?;
                    column(metric.name.as_deref().ok_or("unnamed product field")?, *id)
                })
                .collect::<Result<Vec<_>>>()?;
            crate::catalog::evaluate(
                &json!({"method":"register","plans":[{"id":duplicate,"tag":"project","input":right.plan,"schema":schema}]}),
            )?;
            right = crate::catalog::metric_data(self.set_row(
                project,
                duplicate,
                &right.returns,
                &schema,
            )?)?;
        }
        let mut schema = vec![column("left", key(&left)?)?, column("right", key(&right)?)?];
        let mut projections = json!({"left":{},"right":{}});
        for (side, row) in [("left", left.as_ref()), ("right", right.as_ref())] {
            for (index, id) in row.ordered_fields.iter().enumerate() {
                let field = crate::catalog::metric_data(*id)?;
                let name = format!("__{side}_{}", index + 1);
                schema.push(column(&name, *id)?);
                projections[side][field.name.as_deref().ok_or("unnamed product field")?] =
                    json!(name);
            }
        }
        crate::catalog::evaluate(
            &json!({"method":"register","plans":[{"id":plan,"tag":"cross","name":"CartesianProduct","left":left.plan,"right":right.plan,"schema":schema,"projections":projections}]}),
        )?;
        let record = self.semantics()?["builtins"]["Record"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| left.dtype.clone());
        self.set_row(project, plan, &record, &schema)
    }
    pub(super) fn set_source(&mut self, record: &Value) -> Result<()> {
        self.flush()?;
        let project = self
            .projects
            .get("")
            .ok_or("missing set source project")?
            .facade;
        let dtype = text(&self.resolve(&record["dtype"])?)?.to_owned();
        let target_type = type_cell(&dtype, &self.named_types)?;
        let mut inputs = vec![target_type.clone()];
        let mut source = record["operation"].as_str().unwrap_or("union");
        let left = record["left"]["reference"]
            .is_null()
            .then_some(None)
            .unwrap_or_else(|| Some(record["left"]["reference"].clone()))
            .map(|v| self.expression(&v))
            .transpose()?;
        let right = record["right"]["reference"]
            .is_null()
            .then_some(None)
            .unwrap_or_else(|| Some(record["right"]["reference"].clone()))
            .map(|v| self.expression(&v))
            .transpose()?;
        if let Some(left) = &left {
            inputs.push(left.cell.clone());
        }
        if let Some(right) = &right {
            inputs.push(right.cell.clone());
        }
        let semantics = self.semantics()?;
        let identity = record["identity"].as_str().unwrap_or("value");
        let finite = if source == "product" {
            Value::Null
        } else {
            crate::set_requests::evaluate(&json!({"method":"finite_values","left":dtype,"null":semantics["null"],"string":semantics["builtins"]["String"],
            "set_operation":source,"element_type":self.resolve(&record["element_type"])?,"candidate_left":left.as_ref().map(|v|&v.dtype),"candidate_right":right.as_ref().map(|v|&v.dtype)}))?["value"].clone()
        };
        if source != "product" && finite.is_null() {
            source = "virtual";
        }
        let formula = CellFormula {
            operation: format!("set-source-{source}"),
            inputs,
            literals: json!({"identity":identity,"values":finite["values"]}),
        };
        let type_hash = crate::context::with(|c| c.store.cell_result(&target_type))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let cell = complete(formula, type_hash, json!({"type":target_type}))?;
        let plan = handle("set-source-plan", &cell)?;
        let raw = if source == "product" {
            self.cross_source(
                left.as_ref().ok_or("product has no left source")?.raw,
                right.as_ref().ok_or("product has no right source")?.raw,
                plan,
                project,
            )?
        } else {
            let scalar = record
                .get("scalar_type")
                .map(|v| self.resolve(v))
                .transpose()?
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| finite["type"].as_str().unwrap_or(&dtype).to_owned());
            let schema = vec![
                json!({"name":identity,"kind":storage(&scalar)?["kind"],"type_key":scalar,"nullable":false,"unique":true}),
            ];
            let rows = finite["values"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|value| json!({(identity):value}))
                .collect::<Vec<_>>();
            let fact_domain = if source == "virtual" {
                None
            } else {
                Some(crate::context::with_sets(|e| {
                    e.carrier(text(&finite["type"])?)
                })?)
            };
            let name = match record["name"].as_str() {
                Some(name) => name.to_owned(),
                None => crate::context::with_sets(|e| {
                    let names = record["sets"]["names"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter(|(_, metadata)| metadata["named"] == true)
                        .map(|(key, metadata)| (key.clone(), metadata["name"].clone()))
                        .collect::<serde_json::Map<_, _>>();
                    crate::type_presentation::source_name(
                        e,
                        &dtype,
                        text(&semantics["builtins"]["Bool"])?,
                        &Value::Object(names),
                    )
                })?,
            };
            crate::catalog::evaluate(
                &json!({"method":"register","plans":[{"id":plan,"tag":if source=="virtual"{"model"}else{"values"},
                "name":name,"identity":identity,"fact_domain":fact_domain,"schema":schema,"rows":rows}]}),
            )?;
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
            json!({"kind":"Metric","native_id":raw,"project":project}),
            false,
        )?;
        let ty = type_facade(
            &dtype,
            &self.type_facades,
            &self.named_types,
            record["name"].as_str(),
            &record["sets"]["names"],
        )?;
        let mut body = read(ty)?;
        body["cell"] = json!(cell.0);
        body["owner"] = json!({"project":project,"dtype":ty,"value":metric,"catalog":[facade],"lifted_fields":{},"row_fields":false,"operation":source,"enumerated":source!="product" && source!="virtual"});
        definition(facade, body, false)?;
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
                declaration: None,
                dimension: true,
                method: None,
                namespace: None,
                projection: None,
            },
        );
        let reference = text(&record["ref"])?;
        self.values.insert(reference.into(), json!(facade));
        self.values
            .insert(format!("{reference}:type"), json!(dtype));
        self.values.insert(format!("{reference}:row"), json!(raw));
        self.projections.insert(facade, reference.into());
        Ok(())
    }
}

//! Names and storage annotations do not participate in formula identity.
use super::*;
impl Graph {
    pub(super) fn relation_call(
        &mut self,
        record: &Value,
        callee: &Expression,
        arguments: &[Value],
        inputs: Vec<CellId>,
        syntax: Value,
    ) -> Result<()> {
        let method = callee.method.as_deref().unwrap();
        let receiver =
            self.expression(&arguments.first().ok_or("lookup needs a receiver")?["reference"])?;
        let target = crate::catalog::metric_data(callee.raw)?;
        let source = crate::context::with(|c| c.catalog.borrow().sources.expand(target.source_id))?;
        let dimensions = source["dimension_metrics"]
            .as_array()
            .ok_or("computed tq.relation requires exactly one grouping metric")?;
        if dimensions.len() != 1 {
            return Err("computed tq.relation requires exactly one grouping metric".into());
        }
        let by = crate::catalog::metric_data(integer(&dimensions[0])?)?;
        let mut parent = crate::catalog::metric_data(receiver.raw)?;
        if parent.shape == crate::catalog::MetricShape::Row {
            let plan = parent
                .plan
                .map(|id| crate::context::with(|c| c.catalog.borrow().plans.get(&id)))
                .transpose()?
                .flatten();
            let identity = plan
                .as_ref()
                .and_then(|p| p.identity.as_deref())
                .unwrap_or("__fact");
            parent = crate::catalog::metric_data(
                *parent
                    .fields
                    .get(identity)
                    .or_else(|| parent.fields.get("id"))
                    .ok_or("lookup receiver needs an identity")?,
            )?;
        }
        let mut dtype = callee.dtype.clone();
        if parent.nullable || method == "asof" {
            let null = self.semantics(receiver.project)?["null"].clone();
            dtype = crate::context::with_sets(|e| e.combine("union", &dtype, text(&null)?))?;
        }
        let fallback = arguments
            .get(1)
            .and_then(|v| v["entries"]["s:fallback"]["value"].as_str())
            .unwrap_or("none");
        if method == "asof" && fallback != "none" && fallback != "next" {
            return Err("asof fallback must be 'next'".into());
        }
        let expression = json!({"tag":"metric_relation","name":method,"parent":parent.expression,"key":by.expression,"value":target.expression,"value_source":source,"asof":if method=="asof"{json!(fallback)}else{Value::Null}});
        let result = crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":self.semantics(receiver.project)?["null"]},
            "expression":expression,"formula":expression,"metric":{"project_id":parent.project_id,"shape":"scalar","source":parent.source(),"explicit_returns":true,"parents":[parent.id,by.id,target.id]}}),
        )?;
        self.expression_result(
            record,
            &receiver,
            metric_id(&result)?,
            &dtype,
            "call",
            inputs,
            json!({"method":method,"arguments":syntax}),
            None,
        )
    }
    pub(super) fn project_component(
        &self,
        receiver: &Expression,
        side: &str,
        internal: bool,
    ) -> Result<Expression> {
        let raw = crate::catalog::metric_data(receiver.raw)?;
        if side != "left" && side != "right" {
            let mut semantics = self.semantics(receiver.project)?;
            semantics["method"] = json!("named_path");
            semantics["left"] = json!(receiver.dtype);
            semantics["name"] = json!(side);
            let path = crate::set_requests::evaluate(&semantics)?["value"].clone();
            if let Some(path) = path.as_array() {
                let mut value = receiver.clone();
                for step in path {
                    value = self.project_component(&value, text(step)?, true)?;
                }
                return Ok(value);
            }
        }
        let mut semantics = self.semantics(receiver.project)?;
        semantics["left"] = json!(receiver.dtype);
        let grouped = crate::rows::project_group(
            &json!({"receiver":receiver.raw,"path":[side],"semantics":semantics}),
        )?;
        let (raw, dtype) = if grouped.is_object() {
            (
                metric_id(&grouped)?,
                text(&grouped["scalar"]["value"]["returns"])?.into(),
            )
        } else {
            semantics["method"] = json!("component");
            semantics["left"] = json!(receiver.dtype);
            semantics["name"] = json!(side);
            semantics["internal"] = json!(internal);
            let dtype = crate::set_requests::evaluate(&semantics)?["value"]
                .as_str()
                .ok_or("not a product component")?
                .to_owned();
            let mapped = receiver.projection.as_ref().unwrap_or(&raw.fields);
            if let Some(id) = mapped.get(side) {
                let mut plan_id = raw.plan;
                if plan_id.is_none() {
                    for source in self
                        .expressions
                        .values()
                        .filter(|e| e.dimension && e.dtype == receiver.dtype)
                    {
                        if let Ok(row) = crate::catalog::metric_data(source.raw) {
                            if row.plan.is_some() {
                                plan_id = row.plan;
                                break;
                            }
                        }
                    }
                }
                let plan = plan_id
                    .map(|id| crate::context::with(|c| c.catalog.borrow().plans.get(&id)))
                    .transpose()?
                    .flatten();
                let projection = plan
                    .as_ref()
                    .and_then(|p| p.projections.get(side))
                    .map(|names| {
                        names
                            .iter()
                            .filter_map(|(name, field)| {
                                mapped.get(field).map(|id| (name.clone(), *id))
                            })
                            .collect()
                    });
                return Ok(Expression {
                    raw: *id,
                    dtype,
                    dimension: false,
                    declaration: None,
                    method: None,
                    projection,
                    ..receiver.clone()
                });
            }
            if raw.shape == crate::catalog::MetricShape::Scalar
                && raw.annotations.components.len() == 2
            {
                let component = raw.annotations.components[usize::from(side == "right")];
                if crate::catalog::metric_data(component)?.source_id == raw.source_id {
                    return Ok(Expression {
                        raw: component,
                        dtype,
                        dimension: false,
                        declaration: None,
                        method: None,
                        projection: None,
                        ..receiver.clone()
                    });
                }
            }
            let kind = storage(&dtype)?["kind"]
                .as_str()
                .ok_or("missing component kind")?
                .to_owned();
            let result = crate::metric_operation::evaluate(
                &json!({"name":"call","receiver":receiver.raw,"arguments":[],
                "options":{"call":format!("tuple_{side}_{kind}"),"returns":dtype},"semantics":semantics}),
            )?;
            (metric_id(&result)?, dtype)
        };
        Ok(Expression {
            raw,
            dtype,
            dimension: false,
            declaration: None,
            method: None,
            ..receiver.clone()
        })
    }
    pub(super) fn apply_declaration(&self, receiver: &Expression, syntax: &Value) -> Result<Value> {
        let domain = self.expression(&syntax["domain"])?;
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let raw_domain = crate::catalog::metric_data(domain.raw)?;
        let result_type = key(integer(&syntax["dtype"])?)?;
        let mut semantics = self.semantics(receiver.project)?;
        semantics["method"] = json!("application");
        semantics["left"] = json!(receiver.dtype);
        semantics["domain"] = json!(domain.dtype);
        semantics["result"] = json!(result_type);
        semantics["domain_chain"] = json!([receiver.dtype]);
        semantics["dimension"] = json!(receiver.dimension);
        semantics["identity"] = syntax["identity"].clone();
        semantics["formula"] = syntax["formula"].clone();
        semantics["projection"] = json!(receiver.projection.is_some());
        semantics["lifted"] = syntax["lifted"].clone();
        let fact = if receiver.dimension {
            raw.fields
                .get("__fact")
                .or_else(|| raw.fields.get("id"))
                .copied()
        } else {
            Some(receiver.raw)
        };
        crate::lowering::apply(
            &json!({"semantics":semantics,"project":read(receiver.project)?["native_id"],"receiver":receiver.raw,"value":syntax["value"],
            "domain":domain.raw,"fact":fact,"internal":syntax["internal"],"name":syntax["name"],"source_type":raw_domain.source(),"projection":receiver.projection,
            "graph":{"version":1,"arena":true,"plans":[],"source":{"tag":"unit"}}}),
        )
    }
    pub(super) fn presentation_call(
        &mut self,
        record: &Value,
        receiver: &Expression,
        arguments: &[Value],
        inputs: Vec<CellId>,
        syntax: Value,
    ) -> Result<()> {
        let method = receiver.method.as_deref().unwrap();
        let parent = crate::catalog::metric_data(receiver.raw)?;
        let mut changes = json!({});
        let mut label = None;
        let cell = if method == "doc" {
            changes["doc"] = arguments
                .first()
                .map(|v| v["value"].clone())
                .unwrap_or(Value::Null);
            self.expression(&json!(receiver.facade))?.cell
        } else if method == "named" {
            let name = text(&arguments.first().ok_or("named expects a name")?["value"])?;
            if name.is_empty() {
                return Err("invalid metric name".into());
            }
            label = Some(name.to_owned());
            changes["name"] = json!(name);
            changes["annotations"] = serde_json::to_value(&parent.annotations)
                .map_err(|e| CoreError::Invalid(e.to_string()))?;
            changes["annotations"]["definition"] = record["location"].clone();
            self.expression(&json!(receiver.facade))?.cell
        } else {
            if parent.shape != crate::catalog::MetricShape::Row {
                return Err("materialized_as expects a model".into());
            }
            if parent.annotations.materialization.is_some() {
                return Err("model is already materialized".into());
            }
            let entries = &arguments
                .first()
                .ok_or("materialized_as expects database and table")?["entries"];
            if entries.get("s:name").is_some() || entries.get("s:columns").is_some() {
                return Err("materialized_as accepts only database and table; column names are model field names".into());
            }
            let database = text(&entries["s:database"]["value"])?;
            let table = text(&entries["s:table"]["value"])?;
            if database.is_empty() || table.is_empty() {
                return Err("invalid materialized storage name".into());
            }
            changes["annotations"] = serde_json::to_value(&parent.annotations)
                .map_err(|e| CoreError::Invalid(e.to_string()))?;
            changes["annotations"]["materialization"] = json!({"database":database,"table":table});
            changes["annotations"]["materialization_definition"] = record["location"].clone();
            changes["annotations"]["materialization_origin"] = json!(receiver.raw);
            let mut inputs = inputs;
            if let Some(domain) = read(receiver.facade)?["cell"].as_str() {
                if let Some(composition) = crate::context::with(|c| c.store.cell_name(domain, "*"))?
                {
                    inputs.push(composition.cell);
                }
            }
            let type_cell = type_cell(&receiver.dtype, &self.named_types)?;
            let type_hash = crate::context::with(|c| c.store.cell_result(&type_cell))?
                .ok_or(CoreError::Preparing)?
                .type_hash;
            complete(
                CellFormula {
                    operation: method.into(),
                    inputs,
                    literals: syntax,
                },
                type_hash,
                json!({"type":type_cell}),
            )?
        };
        let raw = self.clone_formula(receiver.raw, &receiver.dtype, &changes)?;
        let metric = handle("cell-presentation-value", &(cell.clone(), method, &label))?;
        definition(
            metric,
            json!({"kind":"Metric","native_id":raw,"project":receiver.project}),
            false,
        )?;
        if method == "materialized_as" {
            let p = self
                .projects
                .get_mut("")
                .ok_or("missing materialization project")?;
            let name = parent
                .name
                .as_ref()
                .ok_or("materialized model needs a name")?;
            if p.materializations
                .insert(format!("s:{name}"), metric)
                .is_some()
            {
                return Err(format!("duplicate materialization {name}").into());
            }
            self.pending_projects.insert(String::new());
        }
        if !receiver.dimension {
            return self.expression_result(
                record,
                receiver,
                raw,
                &receiver.dtype,
                "presentation",
                vec![cell],
                Value::Null,
                None,
            );
        }
        let facade = handle("cell-presentation-facade", &(cell.clone(), method, &label))?;
        let mut body = read(receiver.facade)?;
        body["cell"] = json!(cell.0);
        body["owner"]["value"] = json!(metric);
        if method == "doc" {
            body["owner"]["doc"] = changes["doc"].clone();
        }
        if let Some(name) = label {
            body["name"] = json!(name);
            body["named"] = json!(true);
            body["alias"] = json!(true);
            body["owner"]["dtype"] = json!(type_facade(
                &receiver.dtype,
                &self.type_facades,
                &self.named_types,
                Some(&name),
                &Value::Null
            )?);
        }
        definition(facade, body, false)?;
        self.cells.insert(facade, cell.clone());
        self.expressions.insert(
            facade,
            Expression {
                cell,
                facade,
                raw,
                method: None,
                ..receiver.clone()
            },
        );
        self.values.insert(
            format!("{}:type", text(&record["ref"])?),
            json!(receiver.dtype),
        );
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        Ok(())
    }
}

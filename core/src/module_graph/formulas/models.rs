//! Model declarations infer their source and columns after symbolic resolution.
use super::rows::{RowField, RowOutput};
use super::*;

impl Graph {
    pub(super) fn semantic_metric(&self, value: &Expression) -> Result<u64> {
        let raw = crate::catalog::metric_data(value.raw)?;
        if let Some(declaration) = value.declaration {
            let syntax = read(declaration)?["syntax"].clone();
            if syntax["identity"] == true || syntax["internal"] == "__fact" {
                let domain = self.expression(&syntax["domain"])?;
                let own_domain = value
                    .source
                    .map(|id| self.expression(&json!(id)))
                    .transpose()?
                    .map(|source| {
                        crate::context::with_sets(|sets| sets.subtype(&source.dtype, &domain.dtype))
                    })
                    .transpose()?
                    .unwrap_or(false);
                if !own_domain {
                    return Ok(raw.id);
                }
                let dtype = if raw.nullable {
                    let semantics = self.semantics()?;
                    crate::context::with_sets(|sets| {
                        sets.combine("union", &domain.dtype, text(&semantics["null"])?)
                    })?
                } else {
                    domain.dtype
                };
                return self.clone_formula(raw.id, &dtype, &json!({}));
            }
        }
        Ok(raw.id)
    }
    pub(super) fn model(&mut self, record: &Value) -> Result<()> {
        let name = text(&record["label"])?;
        let physical = record["name"] == "physical";
        let project = self.projects.get("").ok_or("missing model project")?.facade;
        let semantics = self.semantics()?;
        let explicit = record
            .get("source")
            .filter(|v| !v.is_null())
            .map(|v| self.expression(v))
            .transpose()?;
        let mut entries = Vec::new();
        let mut inputs = Vec::new();
        let mut anchor = explicit;
        let mut grouped = false;
        if let Some(reference) = record["fields"].get("reference") {
            let value = self.expression(reference)?;
            let raw = crate::catalog::metric_data(value.raw)?;
            if raw.shape != crate::catalog::MetricShape::Row {
                return Err("model metrics must be a field map or row metric".into());
            }
            inputs.push(value.cell.clone());
            if let Some(composition) =
                crate::context::with(|c| c.store.cell_name(&value.cell.0, "*"))?
            {
                inputs.push(composition.cell);
            }
            grouped = read(value.facade)?["owner"]["group_result"] == true;
            for id in &raw.ordered_fields {
                let field = crate::catalog::metric_data(*id)?;
                let field_name = field.name.clone().ok_or("unnamed model field")?;
                entries.push((
                    field_name,
                    json!({"native":id,"dtype":field.returns}),
                    json!(field.doc),
                ));
            }
            anchor = Some(value);
        } else {
            for field in record["fields"]["entries"]
                .as_array()
                .ok_or("model expects fields")?
            {
                entries.push((
                    text(&field["name"])?.to_owned(),
                    field["value"].clone(),
                    field["doc"].clone(),
                ));
            }
        }
        let mut descriptions = Vec::new();
        let mut public_types = BTreeMap::new();
        let mut origin = None;
        for (name, argument, _) in &mut entries {
            if let Some(reference) = argument.get("reference") {
                let value = self.expression(reference)?;
                if physical && origin.is_none() {
                    origin = value
                        .source
                        .map(|id| self.expression(&json!(id)))
                        .transpose()?;
                }
                inputs.push(value.cell.clone());
                let raw = crate::catalog::metric_data(self.semantic_metric(&value)?)?;
                // Public identity navigation exposes its representation, while
                // a stored key still identifies the declared semantic domain.
                if let Some(dtype) = read(value.facade)?["syntax"]["dtype"].as_u64() {
                    public_types.insert(name.clone(), dtype);
                }
                *argument = json!({"native":raw.id,"dtype":raw.returns});
                let source =
                    crate::context::with(|c| c.catalog.borrow().sources.expand(raw.source_id))?;
                descriptions.push(json!({"name":name,"metric":true,"same_project":value.project==0 || value.project==project,"source":source}));
                if anchor.is_none() && source["tag"] != "unit" {
                    anchor = Some(value);
                }
            } else if argument["native"].is_u64() {
                let raw = crate::catalog::metric_data(integer(&argument["native"])?)?;
                let source =
                    crate::context::with(|c| c.catalog.borrow().sources.expand(raw.source_id))?;
                descriptions
                    .push(json!({"name":name,"metric":true,"same_project":true,"source":source}));
            } else {
                descriptions.push(
                    json!({"name":name,"declared":argument["kind"]=="declaration","metric":false}),
                );
            }
        }
        let analysis = crate::metrics::model_source(name, &descriptions)?;
        if analysis["formula"] == true && anchor.is_none() {
            return Err(format!("derived model {name} needs a source dimension; set source = Rows or include a metric backed by a row model").into());
        }
        if let Some(value) = &anchor {
            if value.project != project {
                return Err("derive source belongs to another project".into());
            }
            inputs.push(value.cell.clone());
            if let Some(selected) = analysis["source"].as_u64() {
                let source = &descriptions[selected as usize - 1]["source"];
                let raw = crate::catalog::metric_data(value.raw)?;
                let current =
                    crate::context::with(|c| c.catalog.borrow().sources.expand(raw.source_id))?;
                if source != &current {
                    return Err("derive source conflicts with metric sources".into());
                }
            }
        }
        let dtype = if physical {
            origin
                .as_ref()
                .ok_or("physical table needs at least one semantic metric")?
                .dtype
                .clone()
        } else if grouped {
            anchor.as_ref().unwrap().dtype.clone()
        } else {
            let domain_formula = CellFormula {
                operation: "model-domain".into(),
                inputs: vec![],
                literals: json!({"namespace":crate::context::with(|c| c.store.module_namespace(record["location"]["path"].as_str().unwrap_or(""))),"name":name}),
            };
            let domain = complete_record(record,domain_formula.clone())?;
            let key = format!("r{}", handle("cell-model-type", &domain)?);
            let mut node = crate::sets::Node::syntax(key.clone(), "atom");
            node.name = name.into();
            node.base_union = true;
            crate::context::with_sets(|sets| sets.insert(node))?;
            self.named_types.insert(key.clone(), domain);
            key
        };
        let mut fields: Vec<RowField> = Vec::new();
        let mut schema = Vec::new();
        for (field_name, argument, doc) in &entries {
            let (raw, returns) = if let Some(id) = argument["native"].as_u64() {
                (Some(id), text(&argument["dtype"])?.to_owned())
            } else if argument["kind"] == "declaration" {
                let returns = text(&self.resolve(&argument["dtype"])?)?.to_owned();
                inputs.push(type_cell(&returns, &self.named_types)?);
                (None, returns)
            } else if let Some(anchor) = &anchor {
                let (raw, returns, cell) = self.literal(argument, anchor)?;
                inputs.push(cell);
                (Some(raw), returns)
            } else {
                return Err(format!("source-free model field {name}.{field_name} requires an explicit return declaration").into());
            };
            let scalar = crate::set_requests::evaluate(
                &json!({"method":"scalar_result","left":returns,"null":semantics["null"]}),
            )?;
            let metric = raw.map(crate::catalog::metric_data).transpose()?;
            let doc = if !doc.is_null() {
                doc.clone()
            } else if let Some(doc) = metric.as_ref().and_then(|value| value.doc.as_ref()) {
                json!(doc)
            } else {
                argument["doc"].clone()
            };
            schema.push(json!({"name":field_name,"kind":storage(&returns)?["kind"],"type_key":returns,
                "nullable":scalar["value"]["nullable"],"unique":metric.as_ref().map_or(argument["unique"]==true, |m| m.unique),
                "unused":metric.as_ref().map_or(argument["unused"]==true, |m| m.unused),
                "unused_origins":if argument["unused"]==true {json!([format!("{name}.{field_name}")])}else{metric.as_ref().map(|m|json!(m.unused_origins)).unwrap_or(Value::Null)},
                "expression":metric.as_ref().and_then(|m|m.expression),"formula":metric.as_ref().and_then(|m|m.formula),"description":doc,
                "physical":metric.as_ref().and_then(|m|m.annotations.physical.clone())}));
        }
        let formula = CellFormula {
            operation: if physical { "physical" } else { "model" }.into(),
            inputs: (inputs)
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
            literals: json!({"name":name,"fields":entries.iter().map(|v|&v.0).collect::<Vec<_>>(),"identity":record["identity"],"storage":record["storage"]}),
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let plan = handle("cell-model-plan", &cell)?;
        let input = anchor
            .as_ref()
            .map(|value| {
                let raw = crate::catalog::metric_data(value.raw)?;
                let source =
                    crate::context::with(|c| c.catalog.borrow().sources.expand(raw.source_id))?;
                if grouped {
                    return Ok(crate::catalog::metric_data(self.result_plan(value)?)?.plan);
                }
                raw.plan
                    .or_else(|| source["id"].as_u64())
                    .map(Some)
                    .ok_or_else(|| {
                        CoreError::Invalid(format!("derived model {name} needs a source dimension"))
                    })
            })
            .transpose()?
            .flatten();
        if let Some(input) = input {
            for field in &mut schema {
                if field["expression"].is_null() {
                    let expression = json!({"tag":if field["unused"]==true {"unused"}else{"field"},"plan":input,"name":field["name"]});
                    field["expression"] = json!(crate::arena::put(expression.clone())?);
                    field["formula"] = field["expression"].clone();
                }
            }
        }
        crate::catalog::register_plans(decode_plans(
            json!([{"id":plan,"tag":if input.is_some(){"project"}else{"model"},
            "name":name,"input":input,"schema":schema,"identity":record["identity"],
            "fact_domain":if record["dimension_result"]==true && !grouped && !physical {Some(&dtype)}else{None}}]),
        )?)?;
        let mut raw = self.set_row(
            project,
            plan,
            text(&semantics["builtins"]["Record"])?,
            &schema,
        )?;
        if physical {
            let value = crate::catalog::metric_data(raw)?;
            let mut annotations = serde_json::to_value(&value.annotations)
                .map_err(|e| CoreError::Internal(e.to_string()))?;
            annotations["materialization"] = json!({"database":record["storage"]["database"].as_str().unwrap_or("DEFAULT"),
                "table":record["storage"]["table"].as_str().unwrap_or(name)});
            annotations["materialization_definition"] = record["location"].clone();
            raw = self.clone_formula(raw, &value.returns, &json!({"annotations":annotations}))?;
        }
        let value = crate::catalog::metric_data(raw)?;
        for column in &schema {
            let name = text(&column["name"])?;
            fields.push((
                name.into(),
                value.fields[name],
                text(&column["type_key"])?.into(),
                column["description"].clone(),
            ));
        }
        let facade = type_facade(
            &dtype,
            &self.type_facades,
            &self.named_types,
            Some(name),
            &Value::Null,
        )?;
        let receiver = Expression {
            cell: cell.clone(),
            facade,
            raw,
            dtype: dtype.clone(),
            project,
            source: None,
            declaration: None,
            dimension: true,
            method: None,
            namespace: None,
            projection: None,
        };
        let owner = origin
            .as_ref()
            .map(|value| read(value.facade).map(|body| body["owner"].clone()))
            .transpose()?
            .unwrap_or(Value::Null);
        let public_name = if physical {
            read(origin.as_ref().unwrap().facade)?["name"].clone()
        } else {
            json!(name)
        };
        let mut presentation = record.clone();
        if physical {
            presentation["location"] = read(origin.as_ref().unwrap().facade)?["definition"].clone();
        }
        self.row_output(&presentation,&receiver,RowOutput{raw,fields,formula,cell,owner,
            info:json!({"type":dtype,"name":public_name,"shape":read(facade)?["shape"],"action":if physical{"view"}else{"infer"},"inherit_catalog":physical,
                "physical":physical,"group_result":grouped,"public_types":public_types,"masked":{},"imported":null})})?;
        if physical {
            let id = integer(&self.resolve(&json!(format!("{}:value", text(&record["ref"])?)))?)?;
            let value = self.expression(&record["ref"])?;
            crate::context::with(|c| {
                for scope in [
                    crate::storage::PROJECT_MODELS,
                    crate::storage::PROJECT_MATERIALIZATIONS,
                ] {
                    c.store.cell_bind(
                        scope,
                        name,
                        &CellName {source:None,
                            cell: value.cell.clone(),
                            metadata: json!({"facade":id,"explicit":true}),
                        },
                    )?;
                }
                Ok::<(), CoreError>(())
            })?;
        }
        Ok(())
    }
}

//! Reverse builders supply syntax; native rows prove coverage and build reads.
use super::rows::{RowField, RowOutput};
use super::*;

impl Graph {
    fn reverse_plan(&self, target: &Expression) -> Result<u64> {
        let row = crate::catalog::metric_data(target.raw)?;
        let plan = row.plan.ok_or("reverse_from expects a virtual row model")?;
        if self
            .projects
            .get("")
            .is_some_and(|p| p.reverse.contains_key(&plan.to_string()))
        {
            return Err(format!(
                "reverse_from is already registered for {}",
                row.name.as_deref().unwrap_or("<model>")
            )
            .into());
        }
        Ok(plan)
    }
    fn reverse_identity(&self, raw: u64, target: &Expression) -> Result<u64> {
        let value = crate::catalog::metric_data(raw)?;
        let dtype = if value.nullable {
            let semantics = self.semantics(target.project)?;
            crate::context::with_sets(|sets| {
                sets.combine("union", &target.dtype, text(&semantics["null"])?)
            })?
        } else {
            target.dtype.clone()
        };
        self.clone_formula(raw, &dtype, &json!({}))
    }
    pub(super) fn inverse_call(
        &mut self,
        record: &Value,
        callee: &Expression,
        arguments: &[Value],
        inputs: Vec<CellId>,
        syntax: Value,
    ) -> Result<()> {
        let argument = arguments.first().ok_or("inverse needs a value")?;
        if argument["kind"] == "nil" {
            let (raw, dtype, _) = self.literal(argument, callee)?;
            let raw = self.clone_formula(raw, &dtype, &json!({"source":{"tag":"unit"}}))?;
            let receiver = Expression {
                source: None,
                ..callee.clone()
            };
            return self.expression_result(
                record, &receiver, raw, &dtype, "inverse", inputs, syntax, None,
            );
        }
        let declaration =
            read(callee.declaration.ok_or("metric is not invertible")?)?["syntax"].clone();
        let domain = self.expression(&declaration["domain"])?;
        let row = crate::catalog::metric_data(domain.raw)?;
        let plan = crate::context::with(|c| {
            c.catalog
                .borrow()
                .plans
                .get(&row.plan.ok_or("inverse domain has no plan")?)
        })?
        .ok_or("missing inverse plan")?;
        if plan.reverse.is_none() {
            return Err(
                "inverse application requires an explicitly selected physical source".into(),
            );
        }
        let identity = *row
            .fields
            .get(plan.identity.as_deref().unwrap_or("__fact"))
            .or_else(|| row.fields.get("id"))
            .ok_or("inverse domain needs an identity")?;
        let semantics = self.semantics(domain.project)?;
        let identity_key = declaration["identity"] == true || declaration["internal"] == "__fact";
        let key = crate::catalog::metric_data(callee.raw)?;
        let (raw, receiver) = if let Some(reference) = argument.get("reference") {
            let value = self.expression(reference)?;
            let mut raw = value.raw;
            let parent = crate::catalog::metric_data(raw)?;
            let semantic_domain = if parent.nullable {
                crate::context::with_sets(|sets| {
                    sets.combine("union", &domain.dtype, text(&semantics["null"])?)
                })?
            } else {
                domain.dtype.clone()
            };
            if identity_key
                && crate::context::with_sets(|sets| {
                    sets.subtype(&parent.returns, &semantic_domain)
                })?
            {
                let dtype = if parent.nullable {
                    crate::context::with_sets(|sets| {
                        sets.combine("union", &key.returns, text(&semantics["null"])?)
                    })?
                } else {
                    key.returns.clone()
                };
                raw = self.clone_formula(raw, &dtype, &json!({}))?;
            }
            (raw, value)
        } else {
            let mut literal = argument.clone();
            literal["dtype"] = json!(key.returns);
            (self.literal(&literal, callee)?.0, callee.clone())
        };
        let parent = crate::catalog::metric_data(raw)?;
        let target = metric_id(&crate::metric_operation::evaluate(
            &json!({"name":"aggregate","receiver":identity,"arguments":[{"handle":key.id}],"options":{"aggregate":"min"},"semantics":semantics}),
        )?)?;
        let target = crate::catalog::metric_data(target)?;
        crate::metrics::evaluate(
            &json!({"method":"relation_key","left_type":parent.dtype,"right_type":key.dtype,"same_project":parent.project_id==key.project_id}),
        )?;
        let dtype = crate::context::with_sets(|s| {
            s.combine("union", &domain.dtype, text(&semantics["null"])?)
        })?;
        let source = crate::context::with(|c| c.catalog.borrow().sources.expand(target.source_id))?;
        let expression = json!({"tag":"metric_relation","name":"inverse","inverse":true,"parent":parent.expression,"key":key.expression,"value":target.expression,"value_source":source});
        let formula = json!({"tag":"metric_relation","name":"inverse","inverse":true,"parent":parent.formula,"key":key.formula,"value":target.formula,"value_source":source});
        let value = metric_id(&crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":expression,"formula":formula,
            "metric":{"project_id":parent.project_id,"shape":"scalar","source":parent.source(),"explicit_returns":true,"parents":[raw,key.id,target.id]}}),
        )?)?;
        self.expression_result(
            record, &receiver, value, &dtype, "inverse", inputs, syntax, None,
        )
    }
    fn reverse_request(&self, method: &str, values: &[u64], options: Value) -> Result<Value> {
        let mut roots = Vec::new();
        for id in values {
            let row = crate::catalog::metric_data(*id)?;
            let fields = if row.shape == crate::catalog::MetricShape::Scalar {
                vec![*id]
            } else {
                row.ordered_fields.clone()
            };
            let fields = fields.into_iter().map(|id| {
                let value = crate::catalog::metric_data(id)?;
                let dtype = type_facade(&value.returns,&self.type_facades,&self.named_types,None,&Value::Null)?;
                Ok(json!({"name":value.name.as_deref().unwrap_or("value"),"expression":value.expression,
                    "formula":value.formula.or(value.expression),"type_key":value.dtype,"nullable":value.nullable,
                    "returns_name":read(dtype)?["name"],"unused":value.unused}))
            }).collect::<Result<Vec<_>>>()?;
            roots.push(json!({"name":row.name,"shape":row.shape,"project":row.project_id.unwrap_or(0),"plan":row.plan,
                "source":crate::context::with(|c| c.catalog.borrow().sources.expand(row.source_id))?,
                "materialization":row.annotations.materialization.is_some(),"fields":fields,"unused":row.unused}));
        }
        let graph = crate::arena::capture(
            &json!({"version":1,"arena":true,"plans":[],"roots":roots,"source":{"tag":"unit"}}),
        )?;
        let mut request = options;
        request["method"] = json!(method);
        request["graph"] = graph;
        crate::arena::finish(crate::reverse::evaluate(&request)?)
    }

    pub(super) fn reverse_read(&mut self, record: &Value) -> Result<()> {
        let source = self.expression(&record["source"])?;
        let original = crate::catalog::metric_data(source.raw)?;
        let finite = if record["target"].is_null() {
            false
        } else {
            let target = self.expression(&record["target"])?;
            self.reverse_plan(&target)?;
            self.reverse_request(
                "prepare",
                &[target.raw, source.raw],
                json!({"builder_valid":true}),
            )?["sources"][0]["finite"]
                == true
        };
        let storage = original.annotations.materialization.as_ref();
        let formula = CellFormula {
            operation: "physical-read".into(),
            inputs: vec![source.cell.clone()],
            literals: json!({"storage":storage,"finite":finite}),
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let raw = if finite {
            source.raw
        } else {
            let storage = storage.ok_or("expected a materialization")?;
            let dialect = read(source.project)?["dialect"].clone();
            let schema = original.ordered_fields.iter().map(|id| {
                let field = crate::catalog::metric_data(*id)?;
                let name = field.name.as_deref().ok_or("unnamed physical column")?;
                Ok(json!({"name":name,"type_key":field.returns,"kind":storage_kind(&field.dtype)?,"nullable":field.nullable,
                    "unique":field.unique,"unused":field.unused,"unused_origins":field.unused_origins,"description":field.doc,
                    "physical":{"table":format!("{}.{}",storage.database,storage.table),
                        "column":if dialect=="snowflake"{name.to_uppercase()}else{name.to_owned()},"type":field.dtype,
                        "nullable":field.nullable,"unique":field.unique}}))
            }).collect::<Result<Vec<_>>>()?;
            let plan = handle("cell-physical-read-plan", &cell)?;
            crate::catalog::evaluate(
                &json!({"method":"register","plans":[{"id":plan,"tag":"table","name":original.name,
                "table":format!("{}.{}",storage.database,storage.table),"schema":schema}]}),
            )?;
            let record_type = self.semantics(source.project)?["builtins"]["Record"].clone();
            self.set_row(source.project, plan, text(&record_type)?, &schema)?
        };
        let row = crate::catalog::metric_data(raw)?;
        let fields = row
            .ordered_fields
            .iter()
            .map(|id| {
                let value = crate::catalog::metric_data(*id)?;
                Ok((
                    value.name.clone().ok_or("unnamed read field")?,
                    *id,
                    value.returns.clone(),
                    json!(value.doc),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let body = read(source.facade)?;
        let mut presentation = record.clone();
        if body["definition"].is_object() {
            presentation["location"] = body["definition"].clone();
        }
        self.row_output(&presentation,&source,RowOutput{raw,fields,formula,cell,owner:body["owner"].clone(),
            info:json!({"type":if record["raw_result"]==true{&row.returns}else{&source.dtype},"name":body["name"].as_str().or(original.name.as_deref()).unwrap_or("Record"),"action":"view","inherit_catalog":true,
                "physical":true,"masked":{},"imported":null})})
    }

    fn inverse_roots(
        &self,
        project: u64,
        values: &mut Vec<u64>,
        inputs: &mut Vec<CellId>,
    ) -> Result<Vec<Value>> {
        let mut facades = std::collections::BTreeSet::new();
        for p in self.projects.values().filter(|p| p.facade == project) {
            facades.extend(p.inherited_declarations.values().copied());
            for d in p.dimensions.values() {
                facades.extend(d.fields.values().map(|f| f.facade));
            }
        }
        let mut facades = facades
            .into_iter()
            .map(|facade| Ok((self.expression(&json!(facade))?.cell.0, facade)))
            .collect::<Result<Vec<_>>>()?;
        facades.sort();
        let mut inverses = Vec::new();
        for (_, facade) in facades {
            let body = read(facade)?;
            let syntax = &body["syntax"];
            if syntax["inverse"] != true {
                continue;
            }
            let domain = self.expression(&syntax["domain"])?;
            let row = crate::catalog::metric_data(domain.raw)?;
            let plan = row
                .plan
                .map(|id| crate::context::with(|c| c.catalog.borrow().plans.get(&id)))
                .transpose()?
                .flatten();
            let identity = plan
                .as_ref()
                .and_then(|p| p.identity.as_deref())
                .unwrap_or("__fact");
            if let Some(identity) = row.fields.get(identity) {
                inputs.push(self.expression(&json!(facade))?.cell);
                values.push(integer(&syntax["value"])?);
                let key = values.len();
                values.push(*identity);
                inverses.push(json!({"name":syntax["internal"],"key":key,"value":values.len()}));
            }
        }
        Ok(inverses)
    }

    fn reverse_field_name(
        &self,
        record: &Value,
        target: &Expression,
        name: &str,
    ) -> Result<(String, bool, String)> {
        let mut scope = record.clone();
        scope["name"] = json!(name);
        let candidates = self.lexical_candidates(&scope, target)?;
        let mut request = self.semantics(target.project)?;
        request["method"] = json!("resolve");
        request["left"] = json!(target.dtype);
        request["name"] = json!(name);
        request["declarations"] = json!(candidates);
        request["selected_namespaces"] = json!(record["scope"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry.get("namespace_rank").is_some()));
        let resolved = crate::set_requests::evaluate(&request)?;
        let entries = resolved["value"]["candidates"].as_array();
        if let Some(entries) = entries.filter(|v| v.len() == 1) {
            let selected = candidates
                .iter()
                .find(|c| c["id"] == entries[0]["id"])
                .ok_or("missing reverse declaration")?;
            let syntax = read(integer(&selected["facade"])?)?["syntax"].clone();
            return Ok((
                syntax["internal"].as_str().unwrap_or(name).into(),
                syntax["identity"] == true || syntax["internal"] == "__fact",
                key(integer(&syntax["dtype"])?)?,
            ));
        }
        Ok((name.into(), false, String::new()))
    }

    pub(super) fn reverse_bind(&mut self, record: &Value) -> Result<()> {
        let target = self.expression(&record["target"])?;
        let target_plan = self.reverse_plan(&target)?;
        let sources = record["sources"]
            .as_array()
            .ok_or("from expects sources")?
            .iter()
            .map(|v| self.expression(&v["value"]))
            .collect::<Result<Vec<_>>>()?;
        let reads = record["reads"]
            .as_array()
            .ok_or("from expects reads")?
            .iter()
            .map(|v| self.expression(v))
            .collect::<Result<Vec<_>>>()?;
        let mut values = vec![target.raw];
        values.extend(sources.iter().map(|v| v.raw));
        let prepared = self.reverse_request("prepare",&values,json!({"builder_valid":record["manual"]==true || sources.len()==1 && record["named"]!=true}))?;
        let target_row = crate::catalog::metric_data(target.raw)?;
        let label = format!(
            "{} {} from {}",
            if record["manual"] == true {
                "reverse_from"
            } else {
                "auto_reverse_from"
            },
            target_row.name.as_deref().unwrap_or("<model>"),
            sources
                .iter()
                .map(|v| crate::catalog::metric_data(v.raw)
                    .map(|m| m.name.clone().unwrap_or_default()))
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        );
        let mut inputs = vec![target.cell.clone()];
        inputs.extend(reads.iter().map(|v| v.cell.clone()));
        let mut scope = record.clone();
        scope["name"] = Value::Null;
        let mut candidate_cells = self
            .lexical_candidates(&scope, &target)?
            .iter()
            .map(|candidate| {
                self.expression(&candidate["facade"])
                    .map(|value| value.cell)
            })
            .collect::<Result<Vec<_>>>()?;
        candidate_cells.sort_by(|a, b| a.0.cmp(&b.0));
        candidate_cells.dedup();
        inputs.extend(candidate_cells);
        let mut fields: Vec<RowField> = Vec::new();
        let mut actual = None;
        if record["manual"] == true {
            if let Some(reference) = record["result"].get("reference") {
                let expression = self.expression(reference)?;
                inputs.push(expression.cell.clone());
                let raw = self.result_plan(&expression)?;
                let row = crate::catalog::metric_data(raw)?;
                for id in &row.ordered_fields {
                    let field = crate::catalog::metric_data(*id)?;
                    let name = field.name.as_deref().ok_or("unnamed reverse field")?;
                    let (internal, identity, representation) =
                        self.reverse_field_name(record, &target, name)?;
                    let mut raw = *id;
                    if identity
                        && crate::context::with_sets(|s| {
                            s.subtype(&field.returns, &representation)
                        })?
                    {
                        raw = self.reverse_identity(raw, &target)?;
                    }
                    fields.push((
                        internal,
                        raw,
                        crate::catalog::metric_data(raw)?.returns.clone(),
                        json!(field.doc),
                    ));
                }
                actual = Some(Expression { raw, ..expression });
            } else {
                for field in record["result"]["entries"]
                    .as_array()
                    .ok_or("reverse formula must return a model or field map")?
                {
                    let (internal, identity, representation) =
                        if let Some(name) = field["name"].as_str() {
                            self.reverse_field_name(record, &target, name)?
                        } else {
                            let decl =
                                read(integer(&self.resolve(&field["target"])?)?)?["syntax"].clone();
                            (
                                text(&decl["internal"])?.into(),
                                decl["identity"] == true || decl["internal"] == "__fact",
                                String::new(),
                            )
                        };
                    let (mut raw, _, cell) =
                        if let Some(reference) = field["value"].get("reference") {
                            let value = self.expression(reference)?;
                            (value.raw, value.dtype, value.cell)
                        } else {
                            self.literal(&field["value"], &reads[0])?
                        };
                    inputs.push(cell);
                    let value = crate::catalog::metric_data(raw)?;
                    if identity
                        && (representation.is_empty()
                            || crate::context::with_sets(|s| {
                                s.subtype(&value.returns, &representation)
                            })?)
                    {
                        raw = self.reverse_identity(raw, &target)?;
                    }
                    fields.push((
                        internal,
                        raw,
                        crate::catalog::metric_data(raw)?.returns.clone(),
                        json!(value.doc),
                    ));
                }
            }
        } else if prepared["sources"][0]["finite"] == true {
            actual = Some(reads[0].clone());
            let row = crate::catalog::metric_data(reads[0].raw)?;
            for id in &row.ordered_fields {
                let value = crate::catalog::metric_data(*id)?;
                fields.push((
                    value.name.clone().ok_or("unnamed finite field")?,
                    *id,
                    value.returns.clone(),
                    json!(value.doc),
                ));
            }
        } else {
            let mut values = vec![target.raw, sources[0].raw, reads[0].raw];
            let inverses = self.inverse_roots(target.project, &mut values, &mut inputs)?;
            let recovered = self.reverse_request(
                "automatic",
                &values,
                json!({"label":label,"inverses":inverses}),
            )?;
            let read_row = crate::catalog::metric_data(reads[0].raw)?;
            for field in recovered["fields"]
                .as_array()
                .ok_or("missing recovered fields")?
            {
                let name = text(&field["name"])?;
                let template = crate::catalog::metric_data(target_row.fields[name])?;
                let raw = self.clone_formula(template.id,&template.returns,&json!({"source":read_row.source(),"expression":field["expression"],"formula":field["expression"]}))?;
                fields.push((
                    name.into(),
                    raw,
                    template.returns.clone(),
                    json!(template.doc),
                ));
            }
        }
        if actual.is_none() && record["manual"] == true {
            let descriptions=fields.iter().map(|(name,id,_,_)| {
                let value=crate::catalog::metric_data(*id)?;
                let source=crate::context::with(|c|c.catalog.borrow().sources.expand(value.source_id))?;
                Ok(json!({"name":name,"metric":true,"same_project":value.project_id==target_row.project_id,"source":source}))
            }).collect::<Result<Vec<_>>>()?;
            let analysis = crate::metrics::model_source(&label, &descriptions)?;
            if let Some(selected) = analysis["source"].as_u64() {
                let source = &descriptions[selected as usize - 1]["source"];
                let plan = integer(&source["id"])?;
                let definition = crate::context::with(|c| c.catalog.borrow().plans.get(&plan))?
                    .ok_or("missing reverse source plan")?;
                let schema = definition
                    .schema
                    .iter()
                    .map(|field| {
                        serde_json::to_value(field).map_err(|e| CoreError::Internal(e.to_string()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let raw = self.set_row(target.project, plan, &reads[0].dtype, &schema)?;
                actual = Some(Expression {
                    raw,
                    ..reads[0].clone()
                });
            }
        }
        let order = target_row
            .ordered_fields
            .iter()
            .enumerate()
            .map(|(index, id)| {
                Ok((
                    crate::catalog::metric_data(*id)?
                        .name
                        .clone()
                        .unwrap_or_default(),
                    index,
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        fields.sort_by(|left, right| {
            order
                .get(&left.0)
                .unwrap_or(&usize::MAX)
                .cmp(order.get(&right.0).unwrap_or(&usize::MAX))
                .then_with(|| left.0.cmp(&right.0))
        });
        let formula = CellFormula {
            operation: "reverse".into(),
            inputs,
            literals: json!({"manual":record["manual"],"names":fields.iter().map(|v|&v.0).collect::<Vec<_>>()}),
        };
        let type_hash = crate::context::with(|c| c.store.cell_result(&target.cell))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let cell = complete(formula, type_hash, json!({"type":target.cell}))?;
        let base = actual.unwrap_or_else(|| reads[0].clone());
        let plan = handle("cell-reverse-plan", &cell)?;
        let restored = self.plan_rows(&base, plan, &fields, &[])?;
        let mut validation = vec![target.raw, restored];
        validation.extend(reads.iter().map(|v| v.raw));
        let selected = self.reverse_request("validate", &validation, json!({"label":label}))?;
        fields.retain(|field| {
            selected["fields"]
                .as_array()
                .is_some_and(|v| v.iter().any(|name| name == &field.0))
        });
        let restored_row = crate::catalog::metric_data(restored)?;
        for field in &mut fields {
            field.1 = restored_row.fields[&field.0];
        }
        let final_plan = handle("cell-reverse-selected-plan", &cell)?;
        let final_raw = self.plan_rows(
            &Expression {
                raw: restored,
                ..base
            },
            final_plan,
            &fields,
            &[],
        )?;
        let facade = handle("cell-reverse-value", &cell)?;
        definition(
            facade,
            json!({"kind":"Metric","cell":cell.0,"native_id":final_raw,"project":target.project}),
            false,
        )?;
        crate::context::with(|c| {
            c.store.cell_bind(
                &target.cell.0,
                "@reverse",
                &CellName {
                    cell: cell.clone(),
                    metadata: json!({"model":facade,"plan":final_plan}),
                },
            )
        })?;
        let target_facade = read(target.facade)?["owner"]["value"].clone();
        let from = if record["named"] == true {
            let members = record["sources"]
                .as_array()
                .unwrap()
                .iter()
                .zip(&sources)
                .map(|(entry, source)| {
                    Ok((
                        format!("s:{}", text(&entry["name"])?),
                        read(source.facade)?["owner"]["value"].clone(),
                    ))
                })
                .collect::<Result<BTreeMap<_, _>>>()?;
            let group = handle("cell-reverse-sources", &cell)?;
            definition(group, json!({"kind":"Group","members":members}), true)?;
            json!(group)
        } else {
            read(sources[0].facade)?["owner"]["value"].clone()
        };
        let project = self.projects.get_mut("").ok_or("missing reverse project")?;
        project.reverse.insert(target_plan.to_string(),json!({"mode":if record["manual"]==true{"manual"}else{"auto"},"target":target_facade,"from":from,"model":facade}));
        self.pending_projects.insert(String::new());
        crate::catalog::evaluate(
            &json!({"method":"reverse","plan":target_plan,"reverse":final_plan}),
        )?;
        self.values
            .insert(text(&record["ref"])?.into(), json!(target.facade));
        Ok(())
    }
}

fn storage_kind(dtype: &str) -> Result<String> {
    Ok(storage(dtype)?["kind"].as_str().unwrap_or("any").to_owned())
}

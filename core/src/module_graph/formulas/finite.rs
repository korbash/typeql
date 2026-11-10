//! Finite declarations execute after their scalar inputs have been resolved.
use super::rows::RowOutput;
use super::*;

impl Graph {
    pub(super) fn dimension_sum(&mut self, record: &Value) -> Result<()> {
        let alternatives = record["alternatives"]
            .as_array()
            .ok_or("dimension sum expects alternatives")?;
        let values = alternatives
            .iter()
            .map(|reference| self.expression(reference))
            .collect::<Result<Vec<_>>>()?;
        let first = values.first().ok_or("dimension sum expects alternatives")?;
        let mut dtype = "0".to_owned();
        let mut origins: BTreeMap<String, std::collections::BTreeSet<u64>> = BTreeMap::new();
        let mut members = Vec::new();
        let mut all_names = std::collections::BTreeSet::new();
        for value in &values {
            if value.project != first.project {
                return Err("sum alternatives belong to another project".into());
            }
            dtype = crate::context::with_sets(|sets| sets.combine("union", &dtype, &value.dtype))?;
            let body = read(value.facade)?;
            let mut fields: BTreeMap<String, u64> = BTreeMap::new();
            for entry in body["owner"]["catalog"].as_array().into_iter().flatten() {
                let id = integer(entry)?;
                let member = read(id)?;
                if let Some(name) = member["syntax"]["name"]
                    .as_str()
                    .filter(|name| *name != "id")
                {
                    origins.entry(name.into()).or_default().insert(id);
                    fields.insert(name.into(), id);
                    all_names.insert(name.to_owned());
                }
            }
            members.push(fields);
        }
        let mut contracts = BTreeMap::new();
        for field in record["columns"].as_array().into_iter().flatten() {
            let name = text(&field["name"])?;
            all_names.insert(name.to_owned());
            contracts.insert(
                name.to_owned(),
                text(&self.resolve(&field["returns"])?)?.to_owned(),
            );
        }
        let mut references = Vec::new();
        for (index, value) in values.iter().enumerate() {
            let row = crate::catalog::metric_data(value.raw)?;
            let plan = row
                .plan
                .map(|plan| crate::context::with(|c| c.catalog.borrow().plans.get(&plan)))
                .transpose()?
                .flatten()
                .ok_or("sum alternative needs a source plan")?;
            let identity = plan.identity.as_deref().unwrap_or("__fact");
            let key = *row
                .fields
                .get(identity)
                .or_else(|| row.fields.get("id"))
                .ok_or("sum alternative needs an identity")?;
            let key = self.clone_formula(key, &dtype, &Value::Null)?;
            let mut fields = vec![("id".to_owned(), key, dtype.clone(), Value::Null)];
            let mut inputs = vec![value.cell.clone()];
            if let Some(composition) =
                crate::context::with(|c| c.store.cell_name(&value.cell.0, "*"))?
            {
                inputs.push(composition.cell);
            }
            for name in &all_names {
                let (raw, returns, doc) = if members[index].contains_key(name) {
                    let selected = self.selected_field(record, value, name)?;
                    inputs.push(selected.cell);
                    let raw = crate::catalog::metric_data(selected.raw)?;
                    (selected.raw, selected.dtype, json!(raw.doc))
                } else {
                    let returns = contracts
                        .get(name)
                        .cloned()
                        .unwrap_or(text(&self.semantics(first.project)?["null"])?.into());
                    let (raw, returns, cell) =
                        self.literal(&json!({"kind":"nil","value":null,"dtype":returns}), value)?;
                    inputs.push(cell);
                    (raw, returns, Value::Null)
                };
                fields.push((name.clone(), raw, returns, doc));
            }
            let formula = CellFormula {
                operation: "sum-alternative".into(),
                inputs,
                literals: json!({"columns":fields.iter().map(|field|&field.0).collect::<Vec<_>>(),"identity":type_cell(&dtype,&self.named_types)?}),
            };
            let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
            let branch = handle("cell-sum-branch-plan", &cell)?;
            let schema=fields.iter().map(|(name,id,dtype,doc)| {
                let metric=crate::catalog::metric_data(*id)?;
                Ok(json!({"name":name,"type_key":dtype,"kind":storage(&metric.dtype)?["kind"],"nullable":metric.nullable,"unique":metric.unique,
                    "description":doc,"expression":metric.expression,"formula":metric.formula}))
            }).collect::<Result<Vec<_>>>()?;
            crate::catalog::evaluate(
                &json!({"method":"register","plans":[{"id":branch,"tag":"project","name":record["label"],"input":plan.id,"schema":schema}]}),
            )?;
            let raw = self.set_row(first.project, branch, &row.returns, &schema)?;
            let facade = handle("cell-sum-branch-facade", &cell)?;
            definition(
                facade,
                json!({"kind":"Metric","native_id":raw,"project":value.project}),
                false,
            )?;
            self.expressions.insert(
                facade,
                Expression {
                    cell,
                    facade,
                    raw,
                    ..value.clone()
                },
            );
            references.push(json!(facade));
        }
        let reuse = origins
            .into_iter()
            .filter(|(name, ids)| ids.len() == 1 && !contracts.contains_key(name))
            .map(|(name, ids)| (name, *ids.first().unwrap()))
            .collect::<BTreeMap<_, _>>();
        let mut union = record.clone();
        union["reuse"] = json!(reuse);
        union["type_alternatives"] = record["alternatives"].clone();
        union["alternatives"] = json!(references);
        union["named_sum"] = json!(true);
        self.sdk_union(&union)?;
        let result = self.expression(&record["ref"])?;
        self.sum_variants(record, &result)?;
        self.type_facades.insert(dtype, result.facade);
        Ok(())
    }

    fn sum_variants(&mut self, record: &Value, result: &Expression) -> Result<()> {
        if record["variants"].is_null() {
            return Ok(());
        }
        let alternatives = record["variants"]
            .as_array()
            .ok_or("dimension variants must be non-empty")?;
        if alternatives.is_empty() {
            return Err("dimension variants must be non-empty".into());
        }
        let semantics = self.semantics(result.project)?;
        let mut variants = Vec::new();
        let mut inputs = Vec::new();
        for alternative in alternatives {
            let mut fields = BTreeMap::new();
            for (name, value) in alternative.as_object().ok_or("invalid dimension variant")? {
                let field = self.selected_field(record, result, name)?;
                let dtype = if value.get("dimension").is_some() {
                    text(&self.resolve(&value["dimension"])?)?.to_owned()
                } else {
                    let base = match value["kind"].as_str() {
                        Some("number") => "Number",
                        Some("boolean") => "Bool",
                        Some("string") => "String",
                        Some("nil") => "Null",
                        _ => return Err("variant expects a dimension or scalar literal".into()),
                    };
                    crate::context::with_sets(|sets| {
                        crate::membership::literal(
                            sets,
                            &value["value"],
                            text(&semantics["builtins"][base])?,
                        )
                    })?
                };
                if !crate::context::with_sets(|sets| sets.subtype(&dtype, &field.dtype))? {
                    return Err(format!("variant is outside metric contract {name}").into());
                }
                inputs.push(field.cell);
                inputs.push(type_cell(&dtype, &self.named_types)?);
                fields.insert(name.clone(), dtype);
            }
            variants.push(fields);
        }
        let row = crate::catalog::metric_data(result.raw)?;
        crate::catalog::evaluate(
            &json!({"method":"variants","plan":row.plan,"variants":variants}),
        )?;
        let variant_cells = variants
            .iter()
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, dtype)| Ok((name.clone(), type_cell(dtype, &self.named_types)?)))
                    .collect::<Result<BTreeMap<_, _>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        let variant_types = variants
            .iter()
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, dtype)| {
                        Ok((name.clone(), inferred_type_hash(dtype, &self.named_types)?))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        let type_hash = hash(&variant_types)?;
        let constraint = complete(
            CellFormula {
                operation: "sum-variants".into(),
                inputs,
                literals: json!(variant_cells),
            },
            type_hash.clone(),
            json!(variant_types),
        )?;
        let previous = crate::context::with(|c| c.store.cell_name(&result.cell.0, "*"))?
            .ok_or("sum has no composition")?;
        let composition = complete(
            CellFormula {
                operation: "composition".into(),
                inputs: vec![previous.cell, constraint],
                literals: Value::Null,
            },
            type_hash,
            json!({"variants":variant_types}),
        )?;
        crate::context::with(|c| {
            c.store.cell_bind(
                &result.cell.0,
                "*",
                &CellName {
                    cell: composition,
                    metadata: json!({}),
                },
            )
        })
    }
    pub(super) fn enumeration(&mut self, record: &Value) -> Result<()> {
        let enumeration = crate::finite::enumeration(&json!({"entries":record["entries"]}))?;
        let semantics = self.semantics(0)?;
        let primitive = match text(&enumeration["kind"])? {
            "string" => "String",
            "number" => "Number",
            "boolean" => "Bool",
            _ => return Err("unsupported enumeration kind".into()),
        };
        let primitive = text(&semantics["builtins"][primitive])?.to_owned();
        let identity = text(&enumeration["identity"])?;
        self.sdk_values(&json!({"ref":record["ref"],"label":record["label"],"element_type":primitive,"identity":identity,
            "values":enumeration["values"],"location":record["location"]}))?;
        let receiver = self.expression(&record["ref"])?;
        let row = crate::catalog::metric_data(receiver.raw)?;
        let key = *row
            .fields
            .get(identity)
            .ok_or("finite declaration has no identity")?;
        let input = crate::catalog::metric_data(key)?;
        let mut fields = Vec::new();
        let mut semantic = BTreeMap::new();
        let mut inputs = vec![receiver.cell.clone()];
        if identity == "id" {
            fields.push(("id".into(), key, primitive.clone(), Value::Null));
        }
        let values = enumeration["values"]
            .as_array()
            .ok_or("missing enumeration values")?;
        for attribute in enumeration["attributes"].as_array().into_iter().flatten() {
            let name = text(&attribute["name"])?;
            let base = match text(&attribute["kind"])? {
                "string" => "String",
                "number" => "Number",
                "boolean" => "Bool",
                _ => return Err("unsupported attribute kind".into()),
            };
            let base = text(&semantics["builtins"][base])?;
            let entries = attribute["entries"]
                .as_array()
                .ok_or("missing attribute values")?;
            let mut dtype = "0".to_owned();
            for entry in entries {
                dtype = crate::context::with_sets(|sets| {
                    let literal = crate::membership::literal(sets, &entry["value"], base)?;
                    sets.combine("union", &dtype, &literal)
                })?;
            }
            if attribute["complete"] != true {
                dtype = crate::context::with_sets(|sets| {
                    sets.combine("union", &dtype, text(&semantics["null"])?)
                })?;
            }
            let literal = |value: &Value| {
                crate::arena::put(if value.is_null() {
                    json!({"tag":"null"})
                } else {
                    json!({"tag":"literal","value":value})
                })
            };
            let at = |value: &Value| {
                entries
                    .iter()
                    .find(|entry| entry["input"] == *value)
                    .map(|entry| &entry["value"])
                    .unwrap_or(&Value::Null)
            };
            let mut expression = literal(at(values.last().ok_or("empty enumeration")?))?;
            for value in values.iter().rev().skip(1) {
                let condition = crate::arena::put(
                    json!({"tag":"compare","operator":"=","left":input.expression,"right":literal(value)?}),
                )?;
                expression = crate::arena::put(
                    json!({"tag":"case","branches":[{"when":condition,"then_value":literal(at(value))?}],"default":expression}),
                )?;
            }
            let result = crate::metric_create::create(
                &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":expression,"formula":expression}),
                crate::metric_create::Draft {
                    project_id: row.project_id,
                    source: row.source(),
                    source_id: Some(row.source_id),
                    explicit_returns: true,
                    name: Some(name.into()),
                    parents: vec![key],
                    ..Default::default()
                },
            )?;
            let raw = metric_id(&result)?;
            inputs.push(self.formula_input(raw, &dtype)?);
            semantic.insert(name.to_owned(), raw);
            fields.push((name.into(), raw, dtype, Value::Null));
        }
        let formula = CellFormula {
            operation: "enumeration".into(),
            inputs,
            literals: Value::Null,
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let raw = self.clone_formula(
            receiver.raw,
            &row.returns,
            &json!({"semantic_fields":semantic}),
        )?;
        self.row_output(record,&receiver,RowOutput{raw,fields,formula,cell,owner:Value::Null,
            info:json!({"type":receiver.dtype,"name":record["label"],"identity":if identity=="id"{Some(identity)}else{None},
                "action":"infer","row_fields":false,"result_local":false,"literal_variants":enumeration["variants"],"masked":{},"imported":null})})?;
        let result = self.expression(&record["ref"])?;
        self.type_facades.insert(receiver.dtype, result.facade);
        Ok(())
    }
}

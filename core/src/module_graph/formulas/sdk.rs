//! SDK combinators resolve their symbolic inputs in the same executor as calls.
use super::rows::RowOutput;
use super::*;

impl Graph {
    pub(super) fn keys_call(
        &mut self,
        record: &Value,
        receiver: &Expression,
        arguments: &[Value],
        inputs: Vec<CellId>,
        syntax: Value,
    ) -> Result<()> {
        let parent = crate::catalog::metric_data(receiver.raw)?;
        let mut source =
            crate::context::with(|c| c.catalog.borrow().sources.expand(parent.source_id))?;
        let names = arguments
            .first()
            .and_then(|v| v["entries"].as_object())
            .ok_or("keys expects a map of names to 1-based group key positions")?
            .iter()
            .map(|(name, value)| {
                Ok(crate::metrics::GroupKeyName {
                    name: name
                        .strip_prefix("s:")
                        .ok_or("invalid group key name")?
                        .into(),
                    index: value["value"].as_f64().unwrap_or(f64::NAN),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let fields = parent
            .fields
            .iter()
            .map(|(name, id)| {
                Ok((
                    name.clone(),
                    json!(crate::catalog::metric_data(*id)?.expression),
                ))
            })
            .collect::<Result<serde_json::Map<_, _>>>()?;
        let key_names = crate::metrics::group_keys(
            &source,
            source["dimensions"]
                .as_array()
                .ok_or("missing group dimensions")?,
            &names,
            &fields,
            source["key_names"].as_object().cloned().unwrap_or_default(),
        )?;
        source["key_names"] = json!(key_names);
        let source_id = crate::context::with(|c| c.catalog.borrow_mut().sources.register(&source))?;
        let mut changes = json!({"source":{"source_id":source_id}});
        let mut fields = Vec::new();
        let mut values = BTreeMap::new();
        let mut ordered = Vec::new();
        let mut semantic = BTreeMap::new();
        for id in &parent.ordered_fields {
            let child = crate::catalog::metric_data(*id)?;
            let raw = self.clone_formula(*id, &child.returns, &changes)?;
            let name = child.name.clone().ok_or("unnamed group field")?;
            fields.push((name.clone(), raw, child.returns.clone(), json!(child.doc)));
            values.insert(name, raw);
            ordered.push(raw);
        }
        for (name, id) in &parent.semantic_fields {
            let child = crate::catalog::metric_data(*id)?;
            semantic.insert(
                name.clone(),
                self.clone_formula(*id, &child.returns, &changes)?,
            );
        }
        changes["fields"] = json!(values);
        changes["ordered_fields"] = json!(ordered);
        changes["semantic_fields"] = json!(semantic);
        let raw = self.clone_formula(receiver.raw, &parent.returns, &changes)?;
        if parent.shape == crate::catalog::MetricShape::Row && receiver.dimension {
            let formula = CellFormula {
                operation: "keys".into(),
                inputs: (inputs)
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals: syntax,
            };
            let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
            let owner = read(receiver.facade)?["owner"].clone();
            self.row_output(record,receiver,RowOutput{raw,fields,formula,cell,
                info:json!({"type":receiver.dtype,"action":"inherit","group_result":owner["group_result"],"masked":owner["masked_fields"],"imported":owner["imported_fields"]}),owner})
        } else {
            self.expression_result(
                record,
                receiver,
                raw,
                &receiver.dtype,
                "keys",
                inputs,
                syntax,
                None,
            )
        }
    }
    pub(super) fn sdk(&mut self, record: &Value) -> Result<()> {
        match text(&record["name"])? {
            "duration" => {
                let anchor = self.value_anchor([])?;
                let semantics = self.semantics()?;
                let dtype = text(&semantics["builtins"][text(&record["value"]["duration_unit"])?])?;
                let value = crate::context::with_sets(|engine| {
                    crate::temporal::duration_value(engine, &dtype, &record["value"]["value"])
                })?;
                let (raw, dtype, _) = self.literal(
                    &json!({"kind":"number","dtype":dtype,"value":value}),
                    &anchor,
                )?;
                self.expression_result(record, &anchor, raw, &dtype, "literal",
                    vec![type_cell(&dtype, &self.named_types)?], json!(value), None)
            }
            "literal" => {
                let carrier=match record["value"]["kind"].as_str() {Some("string")=>"String",Some("number")=>"Number",Some("boolean")=>"Bool",_=>"Null"};
                let literal_type=type_cell(text(&self.semantics()?["builtins"][carrier])?,&self.named_types)?;
                let literal = complete(CellFormula {
                    operation: "literal".into(),
                    inputs: vec![crate::storage::CellInput::Cell(literal_type)],
                    literals: record["value"]["value"].clone(),
                })?;
                let cell = complete(CellFormula {
                    operation: "formula".into(),
                    inputs: vec![type_cell("1", &self.named_types)?, literal].into_iter()
                        .map(crate::storage::CellInput::Cell).collect(),
                    literals: Value::Null,
                })?;
                let facade = self.cell_view(&cell, None)?;
                self.cells.insert(facade, cell);
                self.values.insert(text(&record["ref"])?.into(), json!(facade));
                self.projections.insert(facade, text(&record["ref"])?.into());
                Ok(())
            }
            "model" | "physical" => self.model(record),
            "reverse_read" => self.reverse_read(record),
            "reverse" => self.reverse_bind(record),
            "one_of" | "dimension_sum" => self.logical_union(record),
            "catalog" => self
                .sdk_catalog(record)
                .map_err(|error| format!("catalog {}: {error}", record["label"]).into()),
            "values" => self.sdk_values(record),
            "enumeration" => self.enumeration(record),
            "membership_check" => self.sdk_check(record),
            "pair" | "tuple" => self.product_value(record),
            "fact" | "defined" | "witness" | "membership" => self.support(record),
            name => Err(format!("unknown SDK combinator {name}").into()),
        }
    }

    pub(super) fn sdk_check(&mut self, record: &Value) -> Result<()> {
        self.product_value(record)
    }

    pub(super) fn sdk_values(&mut self, record: &Value) -> Result<()> {
        let expected = text(&self.resolve(&record["element_type"])?)?.to_owned();
        let carrier = crate::context::with_sets(|sets| sets.carrier(&expected))?;
        if crate::context::with_sets(|sets| Ok(sets.node(&carrier)?.tag != "atom"))? {
            return Err("values expects one scalar carrier; construct tuples with *".into());
        }
        let semantics = self.semantics()?;
        let instant = crate::set_requests::evaluate(
            &json!({"method":"temporal_info","left":expected,"builtins":semantics["builtins"],"null":semantics["null"]}),
        )?["value"]["kind"]
            == "instant";
        let mut dtype = "0".to_owned();
        for entry in record["values"]
            .as_array()
            .ok_or("values expects an array")?
        {
            let raw_value = entry
                .get("fact")
                .map(|fact| &fact["value"])
                .unwrap_or(entry);
            let normalized = if instant && !raw_value.is_null() {
                crate::temporal::evaluate(&json!({"method":"normalize","value":raw_value}))?
            } else {
                raw_value.clone()
            };
            let value = &normalized;
            if value.is_null() {
                continue;
            }
            if value["nonfinite"] == true {
                return Err("set values must be finite".into());
            }
            let literal = if let Some(fact) = entry.get("fact") {
                json!({"$typeql_fact":{"type":self.resolve(&fact["type"])?,"value":value}})
            } else {
                value.clone()
            };
            let accepted = crate::context::with_sets(|sets| {
                crate::membership::analyze(
                    sets,
                    &json!({"method":"accepts_literal","left":expected,"value":literal,"builtins":semantics["builtins"],"null":semantics["null"]}),
                )
            })?;
            if accepted != true {
                return Err(format!("value does not belong to {expected}: {value}").into());
            }
            dtype = crate::context::with_sets(|sets| {
                let literal = crate::membership::literal(sets, value, &carrier)?;
                sets.combine("union", &dtype, &literal)
            })?;
        }
        self.set_source(&json!({"kind":"set_source","ref":record["ref"],"dtype":dtype,"name":record["label"],"operation":"union",
            "scalar_type":dtype,"element_type":expected,"identity":record["identity"],"location":record["location"],
            "sets":{"names":{(dtype.clone()):{"name":record["label"],"named":true,"alias":true,"definition":record["location"]}}}}))
    }

    fn sdk_catalog(&mut self, record: &Value) -> Result<()> {
        let project = self
            .projects
            .get("")
            .ok_or("missing catalog project")?
            .facade;
        let name = text(&record["label"])?;
        let mut semantics = self.semantics()?;
        let mut schema = Vec::new();
        let mut inputs = Vec::new();
        for field in record["columns"]
            .as_array()
            .ok_or("catalog expects metrics")?
        {
            let dtype = text(&self.resolve(&field["returns"])?)?.to_owned();
            inputs.push(type_cell(&dtype, &self.named_types)?);
            let scalar = crate::set_requests::evaluate(
                &json!({"method":"scalar_result","left":dtype,"null":semantics["null"]}),
            )?;
            schema.push(json!({"name":field["name"],"kind":storage(&dtype)?["kind"],"type_key":dtype,
                "nullable":scalar["value"]["nullable"],"unique":field["unique"]==true,"description":field["doc"]}));
        }
        semantics["method"] = json!("catalog_validate");
        semantics["rows"] = record["rows"].clone();
        semantics["fields"] = json!(schema
            .iter()
            .map(|field| json!({"name":field["name"],"type":field["type_key"]}))
            .collect::<Vec<_>>());
        crate::set_requests::evaluate(&semantics)?;
        let domain = complete_record(record,
            CellFormula {
                operation: "catalog-domain".into(),
                inputs: vec![],
                literals: json!(name),
            })?;
        let dtype = format!("r{}", handle("cell-catalog-type", &domain)?);
        let mut node = crate::sets::Node::syntax(dtype.clone(), "atom");
        node.name = name.into();
        node.base_union = true;
        crate::context::with_sets(|sets| sets.insert(node))?;
        self.named_types.insert(dtype.clone(), domain);
        let formula = CellFormula {
            operation: "catalog".into(),
            inputs: (inputs)
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
            literals: json!({"name":name,"columns":schema.iter().map(|f|&f["name"]).collect::<Vec<_>>(),"rows":record["rows"]}),
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let plan = handle("cell-catalog-plan", &cell)?;
        crate::catalog::register_plans(decode_plans(
            json!([{"id":plan,"tag":"values","name":name,"identity":"value",
            "fact_domain":dtype,"schema":schema,"rows":record["rows"]}]),
        )?)?;
        let raw = self.set_row(
            project,
            plan,
            text(&semantics["builtins"]["Record"])?,
            &schema,
        )?;
        let row = crate::catalog::metric_data(raw)?;
        let fields = schema
            .iter()
            .map(|field| {
                Ok((
                    text(&field["name"])?.into(),
                    *row.fields
                        .get(text(&field["name"])?)
                        .ok_or("missing catalogue field")?,
                    text(&field["type_key"])?.into(),
                    field["description"].clone(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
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
        self.row_output(record,&receiver,RowOutput{raw,fields,formula,cell,owner:Value::Null,
            info:json!({"type":dtype,"name":name,"action":"infer","masked":{},"imported":null})})
    }

    pub(super) fn result_plan(&self, value: &Expression) -> Result<u64> {
        let row = crate::catalog::metric_data(value.raw)?;
        if row.plan.is_some() {
            return Ok(value.raw);
        }
        if row.shape != crate::catalog::MetricShape::Row {
            return Err("one_of expects dimensions".into());
        }
        let source = crate::context::with(|c| c.catalog.borrow().sources.expand(row.source_id))?;
        let mut input = &source;
        while input["tag"] == "group" {
            input = &input["input"];
        }
        let input = integer(&input["id"])?;
        let schema=row.ordered_fields.iter().map(|id| {
            let field=crate::catalog::metric_data(*id)?;
            Ok(json!({"name":field.name,"kind":storage(&field.dtype)?["kind"],"type_key":field.returns,
                "nullable":field.nullable,"unique":field.unique,"description":field.doc,"expression":field.expression,"formula":field.formula}))
        }).collect::<Result<Vec<_>>>()?;
        let plan = handle("cell-result-plan", &value.cell)?;
        crate::catalog::register_plans(decode_plans(
            json!([{"id":plan,"tag":"result","name":row.name,
            "schema":schema,"input":input,"result_source":source,"fact_domain":value.dtype}]),
        )?)?;
        self.set_row(value.project, plan, &row.returns, &schema)
    }

}

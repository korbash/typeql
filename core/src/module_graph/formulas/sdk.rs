//! SDK combinators resolve their symbolic inputs in the same executor as calls.
use super::rows::{RowField, RowOutput};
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
                self.expression_result(
                    record,
                    &anchor,
                    raw,
                    &dtype,
                    "literal",
                    vec![type_cell(&dtype, &self.named_types)?],
                    json!(value),
                    None,
                )
            }
            "result" => self
                .sdk_result(record)
                .map_err(|error| format!("result {}: {error}", record["description"]).into()),
            "model" | "physical" => self.model(record),
            "reverse_read" => self.reverse_read(record),
            "reverse" => self.reverse_bind(record),
            "one_of" => self.sdk_union(record),
            "catalog" => self
                .sdk_catalog(record)
                .map_err(|error| format!("catalog {}: {error}", record["label"]).into()),
            "import" => self.sdk_import(record),
            "values" => self.sdk_values(record),
            "enumeration" => self.enumeration(record),
            "dimension_sum" => self.dimension_sum(record),
            "contains" => self.sdk_contains(record),
            "case" => self.case_value(record),
            "pair" | "tuple" => self.product_value(record),
            "fact" | "defined" | "witness" | "membership" => self.support(record),
            name => Err(format!("unknown SDK combinator {name}").into()),
        }
    }

    fn case_value(&mut self, record: &Value) -> Result<()> {
        let arguments = record["arguments"]
            .as_array()
            .ok_or("case expects branches")?;
        if arguments.len() < 3 || arguments.len() % 2 == 0 {
            return Err("case expects conditions, results and a default".into());
        }
        let anchor = self.value_anchor(arguments)?;
        let mut inputs = Vec::new();
        let mut operands = Vec::new();
        for argument in arguments {
            let (raw, cell) = if let Some(reference) = argument.get("reference") {
                let value = self.expression(reference)?;
                if value.project != 0 && anchor.project != 0 && value.project != anchor.project {
                    return Err("case branches belong to another project".into());
                }
                (value.raw, value.cell)
            } else {
                let (raw, _, cell) = self.literal(argument, &anchor)?;
                (raw, cell)
            };
            inputs.push(cell);
            operands.push(json!({"handle":raw}));
        }
        let raw = metric_id(&crate::metric_operation::apply(
            crate::metric_operation::Operation::Case,
            anchor.raw,
            &operands,
            &json!({}),
            &self.semantics()?,
            None,
        )?)?;
        let dtype = crate::catalog::metric_data(raw)?.returns.clone();
        self.expression_result(
            record,
            &anchor,
            raw,
            &dtype,
            "case",
            inputs,
            Value::Null,
            None,
        )
    }

    pub(super) fn sdk_contains(&mut self, record: &Value) -> Result<()> {
        let value = self.expression(&record["value"])?;
        let target = text(&self.resolve(&record["target"]["dimension"])?)?.to_owned();
        let parent = crate::catalog::metric_data(value.raw)?;
        let mut raw = parent.clone();
        if value.dimension {
            let plan = parent
                .plan
                .map(|plan| crate::context::with(|c| c.catalog.borrow().plans.get(&plan)))
                .transpose()?
                .flatten();
            let identity = plan
                .as_ref()
                .and_then(|plan| plan.identity.as_deref())
                .unwrap_or("__fact");
            raw = crate::catalog::metric_data(
                *parent
                    .fields
                    .get(identity)
                    .or_else(|| parent.fields.get("id"))
                    .ok_or("dimension needs an identity")?,
            )?;
        }
        let mut semantics = self.semantics()?;
        semantics["left"] = json!(target);
        semantics["right"] = json!(value.dtype);
        semantics["project"] = read(value.project)?["native_id"].clone();
        let mut inputs = vec![value.cell.clone(), type_cell(&target, &self.named_types)?];
        if !record["target"]["reference"].is_null() {
            let source = self.expression(&record["target"]["reference"])?;
            if !source.dimension {
                return Err("contains expects a dimension".into());
            }
            if source.project != value.project {
                return Err("membership target belongs to another project".into());
            }
            inputs.push(source.cell.clone());
            let row = crate::catalog::metric_data(source.raw)?;
            let plan = row
                .plan
                .map(|plan| crate::context::with(|c| c.catalog.borrow().plans.get(&plan)))
                .transpose()?
                .flatten();
            let identity = plan
                .as_ref()
                .and_then(|plan| plan.identity.as_deref())
                .unwrap_or("__fact");
            if let Some(key) = row.fields.get(identity).or_else(|| row.fields.get("id")) {
                let key = crate::catalog::metric_data(*key)?;
                semantics["sources"] = json!({(source.dtype.clone()):{"expression":key.expression,"source":row.source()}});
            }
            if read(source.facade)?["owner"]["view"] == true {
                semantics["view_keys"] = json!([source.dtype]);
            }
        }
        let result = crate::metric_create::create(
            &json!({"scalar":{"method":"scalar_result","left":semantics["builtins"]["Bool"],"null":semantics["null"]},
            "builder":{"tag":"membership","semantics":semantics,"expression":raw.expression,"formula":raw.formula.or(raw.expression)}}),
            crate::metric_create::Draft {
                project_id: raw.project_id,
                source: raw.source(),
                source_id: Some(raw.source_id),
                explicit_returns: true,
                parents: vec![raw.id],
                ..Default::default()
            },
        )?;
        self.expression_result(
            record,
            &value,
            metric_id(&result)?,
            text(&semantics["builtins"]["Bool"])?,
            "membership",
            inputs,
            Value::Null,
            None,
        )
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

    fn sdk_import(&mut self, record: &Value) -> Result<()> {
        let mut receiver = self.expression(&record["receiver"])?;
        let names = record["names"]
            .as_array()
            .ok_or("import expects an array")?;
        let mut fields = serde_json::Map::new();
        let mut original = BTreeMap::new();
        let mut reuse = BTreeMap::new();
        for (index, name) in names.iter().enumerate() {
            let name = text(name)?;
            let field = self.selected_field(record, &receiver, name)?;
            if let Some(old) = field.declaration {
                let spec = read(old)?;
                let domain = self.expression(&spec["syntax"]["domain"])?;
                if crate::context::with_sets(|sets| {
                    Ok(sets.subtype(&receiver.dtype, &domain.dtype)?
                        && sets.subtype(&domain.dtype, &receiver.dtype)?)
                })? {
                    reuse.insert(name.to_owned(), old);
                }
            }
            original.insert(name.to_owned(), field);
            fields.insert(
                format!("n:{}", index + 1),
                json!({"kind":"string","value":name}),
            );
        }
        let entries = json!({"kind":"table","entries":fields});
        receiver.method = Some("select".into());
        let mut projection = record.clone();
        projection["reuse"] = json!(reuse);
        self.row_call(
            &projection,
            &receiver,
            &[entries],
            vec![receiver.cell.clone()],
            json!({"import":names}),
        )?;
        let result = self.expression(&record["ref"])?;
        let mut body = read(result.facade)?;
        let mut catalog = vec![json!(result.facade)];
        for item in body["owner"]["catalog"].as_array().into_iter().flatten() {
            let id = integer(item)?;
            let mut declaration = read(id)?;
            let Some(name) = declaration["syntax"]["name"].as_str() else {
                continue;
            };
            if let Some(value) = original.get(name) {
                if let Some(old) = value.declaration {
                    let spec = read(old)?;
                    let domain = self.expression(&spec["syntax"]["domain"])?;
                    let same = crate::context::with_sets(|sets| {
                        Ok(sets.subtype(&receiver.dtype, &domain.dtype)?
                            && sets.subtype(&domain.dtype, &receiver.dtype)?)
                    })?;
                    if same {
                        catalog.push(json!(old));
                        continue;
                    }
                    if spec["syntax"]["result_local"] != true
                        && crate::context::with_sets(|sets| {
                            sets.subtype(&receiver.dtype, &domain.dtype)
                        })?
                    {
                        declaration["syntax"]["result_local"] = json!(false);
                        if spec["syntax"]["formula"] == true {
                            declaration["syntax"]["formula"] = json!(true);
                            declaration["syntax"]["value"] = json!(value.raw);
                            declaration["syntax"]["source"] = json!(receiver.facade);
                            declaration["syntax"]["domain"] = json!(receiver.facade);
                        }
                        let native = integer(&declaration["syntax"]["native_id"])?;
                        definition(id, declaration, false)?;
                        let expression = self.expression(&json!(id))?;
                        crate::context::with(|c| {
                            c.store.cell_bind(crate::storage::PROJECT_DECLARATIONS,&native.to_string(),
                            &CellName{cell:expression.cell,metadata:json!({"facade":id,"declaration":native,"project_rank":0})})
                        })?;
                    }
                }
                catalog.push(item.clone());
            }
        }
        body["owner"]["catalog"] = json!(catalog);
        body["owner"]["imported_fields"] = json!(names
            .iter()
            .filter_map(Value::as_str)
            .map(|name| (name.to_owned(), true))
            .collect::<BTreeMap<_, _>>());
        body["name"] = read(receiver.facade)?["name"].clone();
        body["owner"]["declared_parent"] =
            read(receiver.facade)?["owner"]["declared_parent"].clone();
        definition(result.facade, body, false)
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

    pub(super) fn sdk_union(&mut self, record: &Value) -> Result<()> {
        let references = record["alternatives"]
            .as_array()
            .ok_or("one_of expects dimensions")?;
        if references.len() < 2 {
            return Err("tq.one_of expects an array of at least two metrics".into());
        }
        let values = references
            .iter()
            .map(|reference| self.expression(reference))
            .collect::<Result<Vec<_>>>()?;
        let first = &values[0];
        let mut inputs = Vec::new();
        let mut rows = Vec::new();
        let mut dtype = "0".to_owned();
        for value in &values {
            if value.project != first.project {
                return Err("one_of alternatives must belong to one project".into());
            }
            inputs.push(value.cell.clone());
            if let Some(composition) =
                crate::context::with(|c| c.store.cell_name(&value.cell.0, "*"))?
            {
                inputs.push(composition.cell);
            }
            dtype = crate::context::with_sets(|e| e.combine("union", &dtype, &value.dtype))?;
            rows.push(self.result_plan(value)?);
        }
        let formula = CellFormula {
            operation: "one-of".into(),
            inputs: (inputs)
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
            literals: Value::Null,
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let mut semantics = self.semantics()?;
        semantics["method"] = json!("row_union_schema");
        let response = crate::rows::union_schema(&json!({"metrics":rows,"semantics":semantics}))?;
        let mut schema = Vec::new();
        let mut fields = Vec::new();
        for field in response["value"]["fields"]
            .as_array()
            .ok_or("missing union fields")?
        {
            let name = text(&field["name"])?;
            let mut public = "0".to_owned();
            for (value, raw) in values.iter().zip(&rows) {
                let row = crate::catalog::metric_data(*raw)?;
                let branch = if row.fields.contains_key(name) {
                    self.selected_field(record, value, name)?.dtype
                } else {
                    text(&semantics["null"])?.into()
                };
                public = crate::context::with_sets(|e| e.combine("union", &public, &branch))?;
            }
            schema.push(
                json!({"name":name,"kind":storage(text(&field["type"])?)?["kind"],"type_key":public,
                "nullable":field["nullable"],"unique":field["unique"],"description":field["doc"]}),
            );
            fields.push((name.to_owned(), 0, public, field["doc"].clone()));
        }
        let branches = response["value"]["inputs"]
            .as_array()
            .ok_or("missing union inputs")?
            .iter()
            .map(|id| Ok(crate::catalog::metric_data(integer(id)?)?.plan))
            .collect::<Result<Vec<_>>>()?;
        let plan = handle("cell-union-plan", &cell)?;
        let name = record["label"].as_str().unwrap_or("Union");
        crate::catalog::register_plans(decode_plans(
            json!([{"id":plan,"tag":"union","name":name,"branches":branches,"schema":schema,
            "identity":if record["named_sum"]==true{Some("id")}else{None}}]),
        )?)?;
        let raw = self.set_row(
            first.project,
            plan,
            text(&semantics["builtins"]["Record"])?,
            &schema,
        )?;
        let row = crate::catalog::metric_data(raw)?;
        for field in &mut fields {
            field.1 = *row.fields.get(&field.0).ok_or("missing union field")?;
        }
        let mut masked = BTreeMap::new();
        for value in &values {
            for (name, flag) in read(value.facade)?["owner"]["masked_fields"]
                .as_object()
                .into_iter()
                .flatten()
            {
                if !row.fields.contains_key(name) {
                    masked.insert(name.clone(), flag.clone());
                }
            }
        }
        let parts = if let Some(parts) = record["type_alternatives"].as_array() {
            parts
                .iter()
                .map(|value| self.expression(value).map(|value| value.facade))
                .collect::<Result<Vec<_>>>()?
        } else {
            values.iter().map(|value| value.facade).collect()
        };
        self.row_output(record,first,RowOutput{raw,fields,formula,cell,owner:Value::Null,
            info:json!({"type":dtype,"name":name,"action":"local","masked":masked,"imported":null,
                "identity":if record["named_sum"]==true{Some("id")}else{None},"result_local":record["named_sum"]!=true,
                "reuse":record["reuse"],
                "shape":{"parts":parts}})})
    }

    fn align_result_field(
        &self,
        raw: u64,
        target: &crate::catalog::Metric,
        source: &Value,
        dimensions: &[Value],
        aligned: &mut BTreeMap<u64, u64>,
    ) -> Result<u64> {
        if let Some(value) = aligned.get(&raw) {
            return Ok(*value);
        }
        let metric = crate::catalog::metric_data(raw)?;
        let from = crate::context::with(|c| c.catalog.borrow().sources.expand(metric.source_id))?;
        let expression = metric
            .expression
            .map(crate::arena::node)
            .transpose()?
            .unwrap_or(Value::Null);
        let grouped = if metric.shape == crate::catalog::MetricShape::Scalar {
            crate::metrics::group_dimension(
                source,
                dimensions,
                &json!(crate::arena::keys(&[json!(metric.expression)])?[0]),
            )
        } else {
            false
        };
        let action = crate::metrics::align(
            &from,
            source,
            metric.shape,
            expression["tag"].as_str(),
            grouped,
        )?;
        let mut changes = json!({"source":target.source()});
        if action == crate::metrics::Alignment::Children {
            let mut fields = BTreeMap::new();
            let mut semantic = BTreeMap::new();
            let mut ordered = Vec::new();
            for (name, id) in &metric.fields {
                fields.insert(
                    name.clone(),
                    self.align_result_field(*id, target, source, dimensions, aligned)?,
                );
            }
            for id in &metric.ordered_fields {
                ordered.push(self.align_result_field(*id, target, source, dimensions, aligned)?);
            }
            for (name, id) in &metric.semantic_fields {
                semantic.insert(
                    name.clone(),
                    self.align_result_field(*id, target, source, dimensions, aligned)?,
                );
            }
            changes["fields"] = json!(fields);
            changes["ordered_fields"] = json!(ordered);
            changes["semantic_fields"] = json!(semantic);
        } else if metric.source_id == target.source_id {
            aligned.insert(raw, raw);
            return Ok(raw);
        }
        let value = self.clone_formula(raw, &metric.returns, &changes)?;
        aligned.insert(raw, value);
        Ok(value)
    }

    fn sdk_result(&mut self, record: &Value) -> Result<()> {
        let entries = record["fields"]["entries"]
            .as_array()
            .ok_or("result expects fields")?;
        if entries.is_empty() {
            return Err("result expects at least one metric".into());
        }
        let mut anchor = None;
        for entry in entries {
            if let Some(reference) = entry["value"].get("reference") {
                let value = self.expression(reference)?;
                let metric = crate::catalog::metric_data(value.raw)?;
                let source =
                    crate::context::with(|c| c.catalog.borrow().sources.expand(metric.source_id))?;
                if source["tag"] != "unit" && (anchor.is_none() || source["tag"] == "group") {
                    anchor = Some(value);
                }
            }
        }
        let anchor = anchor.ok_or("a result needs at least one metric to determine its project")?;
        let parent = crate::catalog::metric_data(anchor.raw)?;
        let source = crate::context::with(|c| c.catalog.borrow().sources.expand(parent.source_id))?;
        let semantics = self.semantics()?;
        let project = integer(&read(anchor.project)?["native_id"])?;
        let mut inputs = Vec::new();
        let mut fields: Vec<RowField> = Vec::new();
        let mut members = BTreeMap::new();
        let mut public_types = BTreeMap::new();
        let dimensions=source["dimensions"].as_array().into_iter().flatten().map(|value| {
            let node=crate::arena::node(integer(value)? as usize)?;
            Ok(json!({"key":crate::arena::keys(std::slice::from_ref(value))?[0],
                "inner_key":if matches!(node["tag"].as_str(),Some("cube"|"top")){Some(crate::arena::keys(&[node["value"].clone()])?[0].clone())}else{None}}))
        }).collect::<Result<Vec<_>>>()?;
        let mut aligned = BTreeMap::new();
        for entry in entries {
            let name = text(&entry["name"])?;
            let (native, dtype) = if let Some(reference) = entry["value"].get("reference") {
                let value = self.expression(reference)?;
                if value.project != 0 && value.project != anchor.project {
                    return Err("result fields belong to another project".into());
                }
                inputs.push(value.cell.clone());
                if let Some(dtype) = read(value.facade)?["syntax"]["dtype"].as_u64() {
                    public_types.insert(name.to_owned(), dtype);
                }
                if crate::catalog::metric_data(value.raw)?.shape == crate::catalog::MetricShape::Row
                {
                    if let Some(composition) =
                        crate::context::with(|c| c.store.cell_name(&value.cell.0, "*"))?
                    {
                        inputs.push(composition.cell);
                    }
                }
                (value.raw, value.dtype)
            } else {
                let (raw, dtype, cell) = self.literal(&entry["value"], &anchor)?;
                inputs.push(cell);
                (raw, dtype)
            };
            let native =
                self.align_result_field(native, &parent, &source, &dimensions, &mut aligned)?;
            let metric = crate::catalog::metric_data(native)?;
            let doc = entry
                .get("doc")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!(metric.doc));
            let native = self.clone_formula(
                native,
                &metric.returns,
                &json!({"name":name,"doc":doc,"project_id":project}),
            )?;
            let origins = crate::dependencies::evaluate(&json!({"method":"origins","id":native}))?;
            if let Some(origins) = origins.as_array().filter(|v| !v.is_empty()) {
                return Err(format!(
                    "result field {name} depends on unused metric {}",
                    origins
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into());
            }
            members.insert(name.to_owned(), native);
            fields.push((name.into(), native, dtype, doc));
        }
        let formula = CellFormula {
            operation: "result".into(),
            inputs: (inputs)
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
            literals: json!(fields.iter().map(|f| &f.0).collect::<Vec<_>>()),
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let grouping = crate::rows::grouping(&json!({"source":source,"semantics":semantics}))?;
        let grouped = grouping["branches"]["value"].is_array();
        let dtype = if grouped {
            text(&grouping["domain"]["value"]["type"])?.to_owned()
        } else {
            let mut types = Vec::new();
            if let Some(source) = anchor.source {
                types.push(type_cell(
                    &self.expression(&json!(source))?.dtype,
                    &self.named_types,
                )?);
            }
            for field in &fields {
                types.push(type_cell(&field.2, &self.named_types)?);
            }
            let shape = CellFormula {
                operation: "result-domain".into(),
                inputs: (types)
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals: json!(fields.iter().map(|f| &f.0).collect::<Vec<_>>()),
            };
            let domain = complete_record(record,shape)?;
            let key = format!("r{}", handle("cell-result-type", &domain)?);
            let mut node = crate::sets::Node::syntax(key.clone(), "atom");
            node.name = "Result".into();
            node.base_union = true;
            crate::context::with_sets(|sets| sets.insert(node))?;
            self.named_types.insert(key.clone(), domain);
            key
        };
        let record_type = text(&semantics["builtins"]["Record"])?;
        let result = crate::metric_create::create(
            &json!({"scalar":{"method":"scalar_result","left":record_type,"null":semantics["null"]},
            "expression":{"tag":"result","description":record["description"]},"formula":{"tag":"result","description":record["description"]}}),
            crate::metric_create::Draft {
                project_id: Some(project),
                shape: crate::catalog::MetricShape::Row,
                source: parent.source(),
                source_id: Some(parent.source_id),
                fields: members,
                ordered_fields: fields.iter().map(|f| f.1).collect(),
                parents: fields.iter().map(|f| f.1).collect(),
                name: Some("Result".into()),
                doc: record["description"].as_str().map(str::to_owned),
                annotations: crate::catalog::Annotations {
                    is_result: true,
                    ..Default::default()
                },
                explicit_returns: true,
                ..Default::default()
            },
        )?;
        self.row_output(record,&anchor,RowOutput{raw:metric_id(&result)?,fields,formula,cell,owner:Value::Null,
            info:json!({"type":dtype,"action":"infer","group_result":grouped,"masked":{},"imported":null,"public_types":public_types})})
    }
}

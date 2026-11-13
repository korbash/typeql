//! Member application uses the same native catalogue as editor inspection.
use super::*;
impl Graph {
    pub(super) fn observe_lookup(&mut self, record: &Value, receiver: &Expression, interface: bool) -> Result<()> {
        // Flush mutations before recording this read, not after adding its user.
        if crate::context::with(|c|c.store.cell_names_active()) {self.saved_cell_wave()?;}
        let (candidates,mut checked)=self.lexical_candidates_with_names(record,receiver)?;
        if interface {checked.insert(crate::storage::CellNameKey{namespace:receiver.cell.0.clone(),name:"*".into()});}
        let mut facts=checked.iter().map(|key|(key.clone(),json!({"key":key,"catalog":interface && key.name=="*","rank":10.0,"namespace":"","export_path":"","result_local":false,"namespace_rank":0}))).collect::<BTreeMap<_,_>>();
        for candidate in candidates {
            if candidate["name_key"].is_null() {continue;}
            let key:crate::storage::CellNameKey=serde_json::from_value(candidate["name_key"].clone()).map_err(|e|CoreError::Internal(e.to_string()))?;
            facts.insert(key.clone(),json!({"key":key,"rank":candidate["rank"],"namespace":candidate["namespace"],"export_path":candidate["export_path"],"result_local":candidate["result_local"],"namespace_rank":candidate["namespace_rank"]}));
        }
        let formula=CellFormula {operation:"lookup-read".into(),
            inputs:std::iter::once(crate::storage::CellInput::Cell(receiver.cell.clone())).chain(checked.into_iter().map(crate::storage::CellInput::Name)).collect(),
            literals:json!({"lookup":{"method":if interface {"interface"}else{"resolve"},"name":record["name"],"selected_namespaces":record["scope"]["values"].as_array().into_iter().flatten().any(|entry|entry.get("namespace_rank").is_some()),"candidates":facts.into_values().collect::<Vec<_>>()}})};
        let mut evaluator=cell_evaluator()?;
        let formula=evaluator.select(&formula,
            |key|crate::context::with(|c|Ok(c.store.cell_candidates(&key.namespace,&key.name)?.into_iter().map(|name|name.cell).collect::<std::collections::BTreeSet<_>>().into_iter().collect())),
            |id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing selection formula")?,c.store.cell_result_required(id)?))))?;
        let cell=complete_record(record,formula)?;
        // Checked keys belong to this ordinary selection cell. Only its result
        // is read by Lua; an unchanged selection keeps the same CellId.
        crate::context::with(|c|c.store.cell_observe_module_read(crate::storage::CellInput::Cell(cell)))
    }

    pub(super) fn member(&mut self, record: &Value) -> Result<()> {
        let receiver = self.expression(&record["receiver"])?;
        if let Some(namespace) = &receiver.namespace {
            let mut record = record.clone();
            record["receiver"] = json!(receiver.facade);
            if matches!(namespace.as_str(), "fields" | "ops") {
                record["access"] = json!(namespace);
            } else {
                record["name"] = json!(format!("{namespace}.{}", text(&record["name"])?));
            }
            return self.member(&record);
        }
        let name = text(&record["name"])?;
        if name == "inverse" && receiver.declaration.is_some() {
            return self.method(record, receiver, name, false);
        }
        if record["access"].is_null() && matches!(name, "fields" | "ops") {
            return self.member_namespace(record, receiver, name);
        }
        let selected = self.member_choice(record, &receiver)?;
        self.apply_member_choice(record, &receiver, selected)
    }
    fn member_namespace(&mut self, record: &Value, receiver: Expression, name: &str) -> Result<()> {
        let cell = complete_record(record,
            CellFormula {
                operation: "member-namespace".into(),
                inputs: (vec![receiver.cell.clone()])
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals: json!(name),
            })?;
        let facade = handle("member-namespace", &cell)?;
        let dtype = type_facade(
            &receiver.dtype,
            &self.type_facades,
            &self.named_types,
            None,
            &Value::Null,
        )?;
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":receiver.raw,"dtype":dtype,"project":receiver.project,"source":receiver.source,"components":[],
            "member_namespace":name,"namespace_receiver":receiver.facade}}),
            false,
        )?;
        let mut value = receiver;
        value.namespace = Some(name.into());
        value.cell = cell;
        self.expressions.insert(facade, value);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        Ok(())
    }
    pub(super) fn member_choice(
        &self,
        record: &Value,
        receiver: &Expression,
    ) -> Result<crate::lookup::Member> {
        if record["name"] == "inverse" && receiver.declaration.is_some() {
            return Ok(crate::lookup::Member::Operation { hidden: false });
        }
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let body = read(receiver.facade).unwrap_or(Value::Null);
        let semantics = self.semantics()?;
        let namespaces = record["scope"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry.get("namespace_rank").is_some())
            .map(|entry| {
                let namespace = read(integer(&self.resolve(&entry["reference"])?)?)?;
                Ok(text(&namespace["name"])?.to_owned())
            })
            .collect::<Result<Vec<_>>>()?;
        crate::lookup::member(
            crate::lookup::MemberQuery {
                name: text(&record["name"])?,
                access: record["access"].as_str(),
                receiver: &raw,
                dtype: &receiver.dtype,
                body: &body,
                semantics: &semantics,
                namespaces: &namespaces,
            },
            || self.lookup_record(record, receiver, "resolve"),
        )
    }
    pub(super) fn apply_member_choice(
        &mut self,
        record: &Value,
        receiver: &Expression,
        selected: crate::lookup::Member,
    ) -> Result<()> {
        use crate::lookup::Member;
        let name = text(&record["name"])?;
        match selected {
            Member::GroupKey { index, metric } => {
                let key = crate::catalog::metric_data(metric)?;
                let parent = crate::catalog::metric_data(receiver.raw)?;
                let mut semantics = self.semantics()?;
                semantics["method"] = json!("group_key_type");
                semantics["left"] = json!(key.returns);
                semantics["expression"] = json!(key.expression);
                let dtype = text(&crate::set_requests::evaluate(&semantics)?["value"])?.to_owned();
                let value =
                    self.clone_formula(key.id, &dtype, &json!({"source":parent.source()}))?;
                self.expression_result(
                    record,
                    receiver,
                    value,
                    &dtype,
                    "group-key",
                    vec![
                        receiver.cell.clone(),
                        self.formula_input(key.id, &key.returns)?,
                    ],
                    json!(index),
                    None,
                )
            }
            Member::Field {
                metric,
                direct,
                identity,
            } => {
                let dtype = if identity {
                    receiver.dtype.clone()
                } else {
                    crate::catalog::metric_data(metric)?.returns.clone()
                };
                let metric = if identity {
                    self.clone_formula(metric, &dtype, &json!({}))?
                } else {
                    metric
                };
                let mut inputs = vec![receiver.cell.clone()];
                let mut declaration = None;
                if direct {
                    let binding =
                        crate::context::with(|c| c.store.cell_name(&receiver.cell.0, name))?;
                    declaration = binding
                        .as_ref()
                        .and_then(|binding| binding.metadata["facade"].as_u64());
                    inputs.push(match binding {
                        Some(binding) => binding.cell,
                        None => self.formula_input(metric, &dtype)?,
                    });
                }
                self.expression_result(
                    record,
                    receiver,
                    metric,
                    &dtype,
                    "member",
                    inputs,
                    if declaration.is_some() {
                        json!([])
                    } else {
                        json!(name)
                    },
                    declaration,
                )
            }
            Member::Projection(path) => {
                let mut input = receiver.clone();
                for side in path {
                    input = self.project_component(&input, &side, true)?;
                }
                let parent = crate::catalog::metric_data(receiver.raw)?;
                let projected = crate::catalog::metric_data(input.raw)?;
                let mut formula =
                    crate::arena::node(projected.formula.ok_or("missing projected formula")?)?;
                formula["field_name"] = json!(name);
                formula["field_parent"] = json!(parent.formula);
                input.raw =
                    self.clone_formula(input.raw, &input.dtype, &json!({"formula":formula}))?;
                self.expression_result(
                    record,
                    &input,
                    input.raw,
                    &input.dtype,
                    "member",
                    vec![receiver.cell.clone()],
                    json!(name),
                    None,
                )
            }
            Member::Declaration {
                descriptor,
                selected,
            } => {
                let mut input = receiver.clone();
                for side in selected["path"]
                    .as_array()
                    .ok_or("missing member projection")?
                {
                    input = self.project_component(&input, text(side)?, true)?;
                }
                let applied = self.apply_member_declaration(&input, &descriptor)?;
                let native = metric_id(&applied)?;
                let dtype = applied["public"]["value"]["returns"]
                    .as_str()
                    .unwrap_or_else(|| descriptor["result"].as_str().unwrap());
                let facade = integer(&descriptor["facade"])?;
                let cell = self.expression(&json!(facade))?.cell;
                let mut record = record.clone();
                record["decl_reference"] = descriptor["reference"].clone();
                self.expression_result(
                    &record,
                    receiver,
                    native,
                    dtype,
                    "member",
                    vec![receiver.cell.clone(), cell],
                    selected["path"].clone(),
                    Some(facade),
                )
            }
            Member::Component => {
                let input = self.project_component(receiver, name, false)?;
                self.expression_result(
                    record,
                    &input,
                    input.raw,
                    &input.dtype,
                    "member",
                    vec![receiver.cell.clone()],
                    json!(name),
                    None,
                )
            }
            Member::Namespace => self.member_namespace(record, receiver.clone(), name),
            Member::Operation { hidden } => self.method(record, receiver.clone(), name, hidden),
        }
    }
    fn apply_member_declaration(&self, receiver: &Expression, descriptor: &Value) -> Result<Value> {
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let mut request = self.semantics()?;
        request["left"] = json!(self.member_receiver_type(receiver)?);
        request["receiver_metric"] = json!(receiver.raw);
        let fact = if receiver.dimension {
            raw.fields
                .get("__fact")
                .or_else(|| raw.fields.get("id"))
                .copied()
        } else {
            Some(receiver.raw)
        };
        request["application"] = json!({"dimension":receiver.dimension,"domain_chain":[receiver.dtype],"builtins":request["builtins"],"fact":fact,
            "projection":receiver.projection.is_some(),"projection_fields":receiver.projection});
        crate::lookup::apply_member(&request, descriptor)?
            .ok_or_else(|| "metric declaration has no application".into())
    }
    fn method(
        &mut self,
        record: &Value,
        receiver: Expression,
        name: &str,
        hidden: bool,
    ) -> Result<()> {
        let available = self.operation_interface(&receiver)?;
        let inverse = name == "inverse" && receiver.declaration.is_some();
        if inverse && read(receiver.declaration.unwrap())?["syntax"]["inverse"] != true {
            return Err("metric is not invertible".into());
        }
        if !inverse
            && !["functions", "common_functions"]
                .iter()
                .flat_map(|key| available[key].as_array().into_iter().flatten())
                .any(|v| v["kind"] != "operator" && v["name"] == name)
        {
            return Err(if hidden {
                format!("metric {name} is not imported")
            } else {
                format!("no metric or operation {name} in scope")
            }
            .into());
        }
        let facade = handle("cell-method-reference", &(receiver.cell.clone(), name))?;
        let cell=receiver.cell.clone();
        let dtype = type_facade(
            &receiver.dtype,
            &self.type_facades,
            &self.named_types,
            None,
            &Value::Null,
        )?;
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":receiver.raw,"dtype":dtype,"project":if receiver.project==0{None}else{Some(receiver.project)},
            "source":receiver.source,"method_name":name,"method_receiver":receiver.facade,
            "raw_call":read(receiver.facade)?["kind"]=="Metric","components":[]}}),
            false,
        )?;
        let mut method = receiver;
        method.method = Some(name.into());
        method.cell = cell;
        self.expressions.insert(facade, method);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        Ok(())
    }
    pub(super) fn operation_interface(&self, receiver: &Expression) -> Result<Value> {
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let mut storage = storage(&raw.dtype)?;
        if raw.shape == crate::catalog::MetricShape::Row {
            let groups = storage["capabilities"]
                .as_array_mut()
                .ok_or("missing row operation groups")?;
            for group in ["typeql.record", "typeql.row_transform"] {
                if !groups.iter().any(|value| value == group) {
                    groups.push(json!(group));
                }
            }
        }
        let mut temporal = self.semantics()?;
        temporal["method"] = json!("temporal_info");
        temporal["left"] = json!(receiver.dtype);
        let temporal = crate::set_requests::evaluate(&temporal)?["value"].clone();
        crate::operations::evaluate(
            &json!({"method":"interface","groups":storage["capabilities"],"kind":storage["kind"],"shape":raw.shape,
            "dimension_kind":if receiver.dimension{"dimension"}else{"expression"},"temporal_kind":if receiver.dimension{Value::Null}else{temporal["kind"].clone()}}),
        )
    }
    fn member_receiver_type(&self, receiver: &Expression) -> Result<String> {
        Ok(if let Some(declaration) = receiver.declaration {
            let syntax = read(declaration)?["syntax"].clone();
            if syntax["identity"] == true || syntax["inverse"] == true && syntax["name"] == "id" {
                key(integer(&syntax["domain"])?)?
            } else {
                receiver.dtype.clone()
            }
        } else {
            receiver.dtype.clone()
        })
    }
    pub(super) fn lookup_record(
        &self,
        record: &Value,
        receiver: &Expression,
        method: &str,
    ) -> Result<(Value, Vec<Value>)> {
        let mut semantics = self.semantics()?;
        let candidates = self.lexical_candidates(record, receiver)?;
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let lookup_type = self.member_receiver_type(receiver)?;
        semantics["method"] = json!(method);
        semantics["left"] = json!(lookup_type);
        semantics["name"] = record["name"].clone();
        semantics["receiver_metric"] = json!(receiver.raw);
        semantics["declarations"] = json!(candidates);
        semantics["selected_namespaces"] = json!(record["scope"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry.get("namespace_rank").is_some()));
        if method == "interface" {
            let fields = raw
                .fields
                .iter()
                .chain(raw.semantic_fields.iter())
                .map(|(name, id)| {
                    Ok((
                        name.clone(),
                        json!({"returns":crate::catalog::metric_data(*id)?.returns}),
                    ))
                })
                .collect::<Result<serde_json::Map<_, _>>>()?;
            semantics["receiver_fields"] = Value::Object(fields);
        }
        Ok((crate::lookup::evaluate(&semantics)?, candidates))
    }
}

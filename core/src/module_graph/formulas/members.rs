//! Member application uses the same native catalogue as editor inspection.
use super::*;
impl Graph {
    pub(super) fn observe_lookup(&mut self, record: &Value, receiver: &Expression, interface: bool) -> Result<()> {
        // Flush mutations before recording this read, not after adding its user.
        if crate::context::with(|c|c.store.cell_names_active()) {self.saved_cell_wave()?;}
        let formula=self.lookup_formula(record,receiver,Some(if interface {"interface"}else{"resolve"}))?;
        let cell=complete_record(record,formula)?;
        // Checked keys belong to this ordinary selection cell. Only its result
        // is read by Lua; an unchanged selection keeps the same CellId.
        self.observe_read(crate::storage::CellInput::Cell(cell))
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
        if name == "inverse" && self.invertible(&receiver)? {
            return self.method(record, receiver, name, false);
        }
        if record["access"].is_null() && matches!(name, "fields" | "ops") {
            return self.member_namespace(record, receiver, name);
        }
        if record["access"] != "ops" {
            let selection = self.lookup_decision(record, &receiver, None)?;
            let formula = selection.formula;
            let owned_member = receiver.raw == 0 && (formula.literals["path"].is_array()
                || formula.literals["lookup"]["condition"].is_object() || {
                let available = self.operation_interface(&receiver)?;
                !["functions", "common_functions"].iter().flat_map(|key|available[key].as_array().into_iter().flatten())
                    .any(|operation| operation["kind"] != "operator" && operation["name"] == name)
            });
            if receiver.raw == 0 && !owned_member && formula.literals["projection"] != true {
                return self.method(record, receiver, name, false);
            }
            if formula.literals["projection"] == true || owned_member {
                let cell = complete_record(record, formula)?;
                let facade = self.cell_view(&cell, None)?;
                if selection.names.len()==1 {
                    let (key,selected)=&selection.names[0];
                    if let Some(binding)=crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))?.into_iter().find(|binding|binding.cell==*selected) {
                        let mut body=read(facade)?;
                        body["syntax"]["name"]=json!(key.name);
                        body["syntax"]["definition"]=binding.metadata["definition"].clone();
                        body["syntax"]["documentation"]=json!({"description":binding.metadata["doc"]});
                        crate::context::with(|c|{c.views.borrow_mut().insert(facade,body);});
                    }
                }
                self.cells.insert(facade, cell);
                self.values.insert(text(&record["ref"])?.into(), json!(facade));
                self.projections.insert(facade, text(&record["ref"])?.into());
                return Ok(());
            }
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
            "member_namespace":name,"namespace_receiver":receiver.facade}}))?;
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
        if record["name"] == "inverse" && self.invertible(receiver)? {
            return Ok(crate::lookup::Member::Operation { hidden: false });
        }
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let body = read(receiver.facade).unwrap_or(Value::Null);
        crate::lookup::member(
            crate::lookup::MemberQuery {
                name: text(&record["name"])?,
                access: record["access"].as_str(),
                receiver: &raw,
                body: &body,
            },
            || self.lookup_record_with_formula(record, receiver, "resolve"),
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
            Member::Declaration {formula} => {
                let cell=complete_record(record,formula)?;
                let facade=self.cell_view(&cell,None)?;
                self.cells.insert(facade,cell);
                self.values.insert(text(&record["ref"])?.into(),json!(facade));
                self.projections.insert(facade,text(&record["ref"])?.into());
                Ok(())
            }
            Member::Operation { hidden } => self.method(record, receiver.clone(), name, hidden),
        }
    }
    fn method(
        &mut self,
        record: &Value,
        receiver: Expression,
        name: &str,
        hidden: bool,
    ) -> Result<()> {
        let available = self.operation_interface(&receiver)?;
        if !["functions", "common_functions"]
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
            "raw_call":read(receiver.facade)?["kind"]=="Metric","components":[]}}))?;
        let mut method = receiver;
        method.method = Some(name.into());
        method.cell = cell;
        self.expressions.insert(facade, method);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        Ok(())
    }
    pub(super) fn operation_interface(&self, receiver: &Expression) -> Result<Value> {
        let (dtype, shape, invertible) = if receiver.raw == 0 {
            let completed=crate::context::with(|c|c.store.cell_result_required(&receiver.cell))?;
            let (shape, invertible)=match completed.value {
                crate::semantic_plan::values::Value::Metric(plan)=>(plan.shape,plan.unique),
                _=>(crate::model::MetricShape::Row,false),
            };
            (receiver.dtype.clone(),shape,invertible)
        } else {let raw=crate::catalog::metric_data(receiver.raw)?;(raw.dtype.clone(),raw.shape,raw.unique)};
        let mut storage = storage(&dtype)?;
        if invertible {
            storage["capabilities"].as_array_mut().ok_or("missing operation groups")?.push(json!("typeql.invertible"));
        }
        if shape == crate::catalog::MetricShape::Row {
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
            &json!({"method":"interface","groups":storage["capabilities"],"kind":storage["kind"],"shape":shape,
            "dimension_kind":if receiver.dimension{"dimension"}else{"expression"},"temporal_kind":if receiver.dimension{Value::Null}else{temporal["kind"].clone()}}),
        )
    }
    fn invertible(&self, receiver: &Expression) -> Result<bool> {
        use crate::semantic_plan::values::Value as OwnedValue;
        if receiver.dimension {
            return Ok(false);
        }
        let value = crate::context::with(|c| c.store.cell_result_required(&receiver.cell))?;
        Ok(matches!(value.value, OwnedValue::Metric(plan) if plan.unique))
    }
    pub(super) fn lookup_record(
        &self,
        record: &Value,
        receiver: &Expression,
        method: &str,
    ) -> Result<(Value, Vec<Value>)> {
        let (response,candidates,_)=self.lookup_record_with_formula(record,receiver,method)?;Ok((response,candidates))
    }
    fn lookup_record_with_formula(&self,record:&Value,receiver:&Expression,method:&str)->Result<(Value,Vec<Value>,CellFormula)> {
        let decision=self.lookup_decision(record,receiver,if method=="resolve" {None}else{Some(method)})?;
        if let Some(condition)=decision.formula.literals["lookup"].get("condition") {
            let condition:crate::semantic_plan::saved::SelectionCondition=serde_json::from_value(condition.clone()).map_err(|error|CoreError::Internal(error.to_string()))?;
            return Err(condition.message().into());
        }
        let candidates=self.selection_descriptors(&decision)?;
        Ok((decision.response,candidates,decision.formula))
    }
}

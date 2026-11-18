//! Member application uses the same native catalogue as editor inspection.
use super::*;
use crate::lua_boundary::{DimensionInput, MemberConstruction};

impl Graph {
    pub(in crate::module_graph) fn member(&mut self, mut record: MemberConstruction, foreign: bool) -> Result<()> {
        let result = if foreign {
            Err("value belongs to another project".into())
        } else {
            self.member_at(&mut record)
        };
        match result {
            Err(CoreError::Invalid(cause)) => {
                let formula = if foreign {
                    CellFormula { operation: "error".into(), inputs: vec![], literals: json!(cause) }
                } else {
                    self.member_recipe(&record)?
                };
                self.complete_expression(&record.site, &record.name, formula)
            }
            result => {
                result?;
                if record.site.raw_result { self.raw_projection(&record.site.reference)?; }
                Ok(())
            }
        }
    }

    pub(super) fn member_at(&mut self, record: &mut MemberConstruction) -> Result<()> {
        let mut receiver = self.expression_for(record.receiver.clone())?;
        if let Some(namespace) = receiver.namespace.take() {
            record.receiver = DimensionInput::Handle(receiver.facade);
            receiver = self.expression_for(record.receiver.clone())?;
            if matches!(namespace.as_str(), "fields" | "ops") {
                record.access = Some(namespace);
            } else {
                record.name = format!("{namespace}.{}", record.name);
            }
        }
        let name = record.name.as_str();
        if name == "inverse" && self.invertible(&receiver)? {
            return self.method(record, receiver, name, false);
        }
        if name == "contains" && self.range_parameter(&receiver)? {
            return self.method(record, receiver, name, false);
        }
        if record.access.is_none() && matches!(name, "fields" | "ops") {
            return self.member_namespace(record, receiver, name);
        }
        if record.access.as_deref() != Some("ops") {
            let selection = self.member_selection(record, &receiver, None)?;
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
                let cell = complete_at(formula, &json!(record.site.location), &Value::Null, None, name)?;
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
                self.values.insert(record.site.reference.clone(), AddressValue::Handle(facade));
                self.projections.insert(facade, record.site.reference.clone());
                return Ok(());
            }
        }
        let selected = self.member_choice(record, &receiver)?;
        self.apply_member_choice(record, &receiver, selected)
    }
    fn member_namespace(&mut self, record: &MemberConstruction, receiver: Expression, name: &str) -> Result<()> {
        let facade = crate::context::with(|c| c.view_id());
        let mut value = receiver;
        value.namespace = Some(name.into());
        self.cells.insert(facade, value.cell.clone());
        self.expressions.insert(facade, value);
        self.values
            .insert(record.site.reference.clone(), AddressValue::Handle(facade));
        Ok(())
    }
    pub(super) fn member_choice(
        &self,
        record: &MemberConstruction,
        receiver: &Expression,
    ) -> Result<crate::lookup::Member> {
        if record.name == "inverse" && self.invertible(receiver)? {
            return Ok(crate::lookup::Member::Operation { hidden: false });
        }
        let raw = crate::catalog::metric_data(receiver.raw)?;
        let body = read(receiver.facade).unwrap_or(Value::Null);
        crate::lookup::member(
            crate::lookup::MemberQuery {
                name: &record.name,
                access: record.access.as_deref(),
                receiver: &raw,
                body: &body,
            },
            || self.present_selection(self.member_selection(record, receiver, None)?),
        )
    }
    pub(super) fn apply_member_choice(
        &mut self,
        record: &MemberConstruction,
        receiver: &Expression,
        selected: crate::lookup::Member,
    ) -> Result<()> {
        use crate::lookup::Member;
        let name = record.name.as_str();
        match selected {
            Member::GroupKey { index, metric } => {
                let key = crate::catalog::metric_data(metric)?;
                let parent = crate::catalog::metric_data(receiver.raw)?;
                let dtype = key.returns.clone();
                let value =
                    self.clone_formula(key.id, &dtype, &json!({"source":parent.source()}))?;
                let formula = CellFormula {
                    operation: "group-key".into(),
                    inputs: vec![
                        crate::storage::CellInput::Cell(receiver.cell.clone()),
                        crate::storage::CellInput::Cell(self.formula_input(key.id, &key.returns)?),
                    ],
                    literals: json!(index),
                };
                self.expression_result_at(&record.site, name, receiver, value, &dtype, "group-key", formula, None)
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
                let declaration = if direct {
                    crate::context::with(|c| c.store.cell_name(&receiver.cell.0, name))?
                        .and_then(|binding| binding.metadata["facade"].as_u64())
                } else {
                    None
                };
                let formula = self.member_selection(record, receiver, None)?.formula;
                self.expression_result_at(&record.site, name, receiver, metric, &dtype, "member", formula, declaration)
            }
            Member::Declaration {formula} => {
                self.complete_expression(&record.site, name, formula)
            }
            Member::Operation { hidden } => self.method(record, receiver.clone(), name, hidden),
        }
    }
    fn method(
        &mut self,
        record: &MemberConstruction,
        receiver: Expression,
        name: &str,
        hidden: bool,
    ) -> Result<()> {
        let available = self.operation_interface(&receiver)?;
        if !(name == "contains" && self.range_parameter(&receiver)?) && !["functions", "common_functions"]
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
        let facade = crate::context::with(|c| c.view_id());
        let mut method = receiver;
        method.method = Some(name.into());
        self.cells.insert(facade, method.cell.clone());
        self.expressions.insert(facade, method);
        self.values
            .insert(record.site.reference.clone(), AddressValue::Handle(facade));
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
    pub(super) fn range_parameter(&self, receiver: &Expression) -> Result<bool> {
        crate::context::with(|c| {
            if !crate::semantic_plan::values::is_parameter(&receiver.cell, |id| {
                Ok((c.store.cell_formula(id)?.ok_or("missing parameter formula")?, c.store.cell_result_required(id)?))
            })? {
                return Ok(false);
            }
            crate::context::with_sets(|sets| {
                let kind = crate::semantics::storage_kind(sets, &receiver.dtype)?;
                Ok(matches!(kind.as_str(), "date" | "datetime" | "time"))
            })
        })
    }
    pub(super) fn lookup_record(
        &self,
        record: &Value,
        receiver: &Expression,
        method: &str,
    ) -> Result<(Value, Vec<Value>)> {
        let decision = self.lookup_decision(record, receiver, (method != "resolve").then_some(method))?;
        let (response, candidates, _) = self.present_selection(decision)?;
        Ok((response, candidates))
    }
    fn member_selection(&self, record: &MemberConstruction, receiver: &Expression, method: Option<&str>) -> Result<crate::semantic_plan::saved::Selection> {
        self.lookup_decision_for(Some(&record.name), &record.scope, record.site.location.as_ref().map(|location| location.path.as_str()), receiver, method)
    }
    pub(super) fn member_recipe(&self, record: &MemberConstruction) -> Result<CellFormula> {
        let cell = self.formula_operand(record.receiver.clone())?;
        if matches!(crate::context::with(|c| c.store.cell_result_required(&cell))?.value, crate::semantic_plan::values::Value::Error(_)) {
            return Ok(CellFormula {
                operation: "member".into(), inputs: vec![crate::storage::CellInput::Cell(cell)],
                literals: json!({"lookup":{"name":record.name,"candidates":[]}}),
            });
        }
        Ok(self.member_selection(record, &self.expression_for(record.receiver.clone())?, None)?.formula)
    }
    fn present_selection(&self, decision: crate::semantic_plan::saved::Selection) -> Result<(Value, Vec<Value>, CellFormula)> {
        if let Some(condition)=decision.formula.literals["lookup"].get("condition") {
            let condition:crate::semantic_plan::saved::SelectionCondition=serde_json::from_value(condition.clone()).map_err(|error|CoreError::Internal(error.to_string()))?;
            return Err(condition.message().into());
        }
        let candidates=self.selection_descriptors(&decision)?;
        Ok((json!(decision.response),candidates,decision.formula))
    }
}

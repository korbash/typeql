//! Import a result of an untranslated SDK operation as ordinary formula inputs.
//! Native handles are followed, never hashed. No reverse realization is part
//! of a source definition's identity.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
struct Inputs<'a> {
    graph: &'a Graph,
    saved: BTreeMap<(char, u64), CellId>,
    active: BTreeSet<(char, u64)>,
}
impl Inputs<'_> {
    fn put(&self, operation: &str, inputs: Vec<CellId>, literals: Value) -> Result<CellId> {
        crate::context::with(|c| {
            c.store.cell_put(&CellFormula {
                operation: operation.into(),
                inputs: (inputs)
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals,
            })
        })
    }
    fn expression(&mut self, id: usize) -> Result<CellId> {
        let key = ('e', id as u64);
        if let Some(cell) = self.saved.get(&key) {
            return Ok(cell.clone());
        }
        let mut node = crate::arena::typed(id)?;
        if let crate::formula::Expression::Field { plan, name, .. } = &node {
            if let Some(cell) = self
                .graph
                .projects
                .values()
                .flat_map(|p| p.dimensions.values())
                .filter(|dimension| dimension.plan == *plan as u64)
                .flat_map(|dimension| dimension.fields.values())
                .find(|field| field.internal == *name)
                .map(|field| field.cell.clone())
            {
                self.saved.insert(key, cell.clone());
                return Ok(cell);
            }
        }
        if !self.active.insert(key) {
            return Err("recursive definition".into());
        }
        let mut inputs = Vec::new();
        node.map_links(false, &mut |child, _| {
            inputs.push(self.expression(child)?);
            Ok(inputs.len() - 1)
        })?;
        let mut body =
            serde_json::to_value(node).map_err(|e| CoreError::Internal(e.to_string()))?;
        for field in ["plan", "target_plan"] {
            if let Some(plan) = body[field].as_u64() {
                inputs.push(self.plan(plan)?);
                body[field] = json!(inputs.len() - 1);
            }
        }
        for field in crate::formula::SOURCES {
            if !body[field].is_null() {
                body[field] = self.source(&body[field], &mut inputs)?;
            }
        }
        for field in [
            "origin",
            "field_name",
            "field_parent",
            "description",
            "value_type",
            "value_kind",
            "metric_type",
            "named_fields",
        ] {
            body.as_object_mut().unwrap().remove(field);
        }
        let cell = self.put("syntax", inputs, body)?;
        self.active.remove(&key);
        self.saved.insert(key, cell.clone());
        Ok(cell)
    }
    fn source(&mut self, value: &Value, inputs: &mut Vec<CellId>) -> Result<Value> {
        let mut value = if value["_runtime"].is_u64() || value["source_id"].is_u64() {
            crate::context::with(|c| {
                let registry = &c.catalog.borrow().sources;
                let id = if let Some(id) = value["source_id"].as_u64() {
                    id
                } else {
                    registry.runtime_id(integer(&value["_runtime"])?)?
                };
                registry.expand(id)
            })?
        } else {
            value.clone()
        };
        for field in ["id", "plan"] {
            if let Some(id) = value[field].as_u64() {
                inputs.push(self.plan(id)?);
                value[field] = json!(inputs.len() - 1);
            }
        }
        for field in ["dimension_filter"] {
            if let Some(id) = value[field].as_u64() {
                inputs.push(self.expression(id as usize)?);
                value[field] = json!(inputs.len() - 1);
            }
        }
        for field in ["dimensions", "conditions"] {
            if let Some(values) = value[field].as_array() {
                let mut out = Vec::new();
                for item in values {
                    let id = if field == "conditions" {
                        crate::catalog::metric_data(integer(item)?)?
                            .expression
                            .ok_or("filter condition has no formula")?
                    } else {
                        integer(item)? as usize
                    };
                    inputs.push(self.expression(id)?);
                    out.push(json!(inputs.len() - 1));
                }
                value[field] = json!(out);
            }
        }
        if value["input"].is_object() {
            value["input"] = self.source(&value["input"], inputs)?;
        }
        for field in ["alternatives", "branches"] {
            if let Some(values) = value[field].as_array() {
                value[field] = Value::Array(
                    values
                        .iter()
                        .map(|v| self.source(v, inputs))
                        .collect::<Result<Vec<_>>>()?,
                );
            }
        }
        if let Some(object) = value.as_object_mut() {
            for field in [
                "key",
                "_runtime",
                "_revision",
                "source_id",
                "dimension_metrics",
            ] {
                object.remove(field);
            }
        }
        Ok(value)
    }
    fn plan(&mut self, id: u64) -> Result<CellId> {
        for project in self.graph.projects.values() {
            for dimension in project.dimensions.values() {
                if dimension.plan == id {
                    return Ok(dimension.cell.clone());
                }
            }
        }
        let key = ('p', id);
        if let Some(cell) = self.saved.get(&key) {
            return Ok(cell.clone());
        }
        if !self.active.insert(key) {
            return Err("recursive definition".into());
        }
        let plan = crate::context::with(|c| c.catalog.borrow().plans.get(&id))?
            .ok_or("missing source plan")?;
        let mut body =
            serde_json::to_value(plan).map_err(|e| CoreError::Internal(e.to_string()))?;
        let mut inputs = Vec::new();
        for field in ["input", "left", "right"] {
            if let Some(id) = body[field].as_u64() {
                inputs.push(self.plan(id)?);
                body[field] = json!(inputs.len() - 1);
            }
        }
        let branches = body["branches"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| integer(v).and_then(|id| self.plan(id)))
            .collect::<Result<Vec<_>>>()?;
        body["branches"] = json!((inputs.len()..inputs.len() + branches.len()).collect::<Vec<_>>());
        inputs.extend(branches);
        for item in body["conditions"].as_array_mut().into_iter().flatten() {
            inputs.push(self.expression(integer(item)? as usize)?);
            *item = json!(inputs.len() - 1);
        }
        for column in body["schema"].as_array_mut().into_iter().flatten() {
            if let Some(dtype) = column["type_key"].as_str() {
                inputs.push(type_cell(dtype, &self.graph.named_types)?);
                column["type_key"] = json!({"input":inputs.len() - 1});
            }
            for field in ["expression", "formula"] {
                if let Some(id) = column[field].as_u64() {
                    inputs.push(self.expression(id as usize)?);
                    column[field] = json!(inputs.len() - 1);
                }
            }
            column.as_object_mut().unwrap().remove("description");
        }
        if let Some(dtype) = body["fact_domain"].as_str() {
            inputs.push(type_cell(dtype, &self.graph.named_types)?);
            body["fact_domain"] = json!({"input":inputs.len() - 1});
        }
        if body["result_source"].is_object() {
            body["result_source"] = self.source(&body["result_source"], &mut inputs)?;
        }
        for field in ["id", "name", "reverse"] {
            body.as_object_mut().unwrap().remove(field);
        }
        let cell = self.put("source", inputs, body)?;
        self.active.remove(&key);
        self.saved.insert(key, cell.clone());
        Ok(cell)
    }
}
impl Graph {
    pub(super) fn formula_input(&self, raw: u64, dtype: &str) -> Result<CellId> {
        let metric = crate::catalog::metric_data(raw)?;
        let mut importer = Inputs {
            graph: self,
            saved: BTreeMap::new(),
            active: BTreeSet::new(),
        };
        let formula = importer.expression(
            metric
                .formula
                .or(metric.expression)
                .ok_or("missing formula")?,
        )?;
        if crate::context::with(|c|c.store.cell_result(&formula))?.is_some_and(|result|matches!(result.r#type,crate::semantic_plan::values::StaticType::Metric(_))) {
            return Ok(formula);
        }
        let dtype = type_cell(dtype, &self.named_types)?;
        complete(
            CellFormula {
                operation: "expression".into(),
                inputs: (vec![formula, dtype.clone()])
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals: Value::Null,
            })
    }
}

//! Support, population views and fact references are graph operations too.
use super::rows::RowOutput;
use super::*;
impl Graph {
    fn fact_operand(&self, value: &Expression) -> Result<u64> {
        if !value.dimension {
            return Err("fact expects a dimension".into());
        }
        let row = crate::catalog::metric_data(value.raw)?;
        let plan = row
            .plan
            .map(|id| crate::context::with(|c| c.catalog.borrow().plans.get(&id)))
            .transpose()?
            .flatten();
        let key = plan
            .as_ref()
            .and_then(|plan| plan.identity.as_ref())
            .and_then(|name| row.fields.get(name))
            .or_else(|| row.fields.get("__fact"));
        if let Some(key) = key {
            return Ok(*key);
        }
        let body = read(value.facade)?;
        if plan.as_ref().is_some_and(|plan| plan.tag == "model") && body["owner"]["view"] != true {
            if let Some(key) = row.fields.get("id") {
                return Ok(*key);
            }
        }
        for entry in body["owner"]["catalog"].as_array().into_iter().flatten() {
            let field = read(integer(entry)?)?;
            if field["syntax"]["identity"] == true {
                if let Some(key) = field["syntax"]["name"]
                    .as_str()
                    .and_then(|name| row.fields.get(name))
                {
                    return Ok(*key);
                }
            }
        }
        Err("dimension has no scalar identity".into())
    }

    pub(super) fn support(&mut self, record: &Value) -> Result<()> {
        let value = self.expression(&record["value"])?;
        let name = text(&record["name"])?;
        if name == "fact" {
            let raw = self.fact_operand(&value)?;
            let raw = self.clone_formula(raw, &value.dtype, &Value::Null)?;
            return self.expression_result(
                record,
                &value,
                raw,
                &value.dtype,
                "fact",
                vec![value.cell.clone()],
                Value::Null,
                None,
            );
        }
        let operand = if value.dimension {
            self.fact_operand(&value)?
        } else {
            value.raw
        };
        let metric = crate::catalog::metric_data(operand)?;
        if metric.shape != crate::catalog::MetricShape::Scalar {
            return Err("membership witness expects a scalar metric".into());
        }
        let semantics = self.semantics()?;
        let condition = metric_id(&crate::metric_operation::apply(
            crate::metric_operation::Operation::NullCheck,
            operand,
            &[],
            &json!({"negated":true}),
            &semantics,
            None,
        )?)?;
        let mut condition = condition;
        let mut inputs = vec![value.cell.clone()];
        if name == "membership" {
            let mut contains = record.clone();
            contains["ref"] = json!(format!("{}:condition", text(&record["ref"])?));
            contains["name"] = json!("contains");
            self.sdk_contains(&contains)?;
            let member = self.expression(&contains["ref"])?;
            inputs.push(member.cell);
            condition = metric_id(&crate::metric_operation::apply(
                crate::metric_operation::Operation::Boolean,
                member.raw,
                &[json!({"handle":condition})],
                &json!({"operator":"AND"}),
                &semantics,
                None,
            )?)?;
        }
        let unit = self
            .literal(
                &json!({"kind":"string","value":"unit","dtype":semantics["builtins"]["Unit"]}),
                &value,
            )?
            .0;
        let result = metric_id(&crate::metric_operation::apply(
            crate::metric_operation::Operation::Choose,
            condition,
            &[json!({"handle":unit}), json!({"kind":"nil"})],
            &json!({}),
            &semantics,
            None,
        )?)?;
        if name == "defined" {
            let condition = metric_id(&crate::metric_operation::apply(
                crate::metric_operation::Operation::NullCheck,
                result,
                &[],
                &json!({"negated":true}),
                &semantics,
                None,
            )?)?;
            return self.defined_view(record, &value, condition);
        }
        let dtype = if name == "membership" {
            crate::context::with_sets(|sets| {
                sets.combine(
                    "union",
                    text(&semantics["builtins"]["Unit"])?,
                    text(&semantics["null"])?,
                )
            })?
        } else {
            text(&crate::set_requests::evaluate(&json!({"method":"defined_type","left":value.dtype,"unit":semantics["builtins"]["Unit"],"null":semantics["null"]}))?["value"])?.to_owned()
        };
        self.expression_result(
            record,
            &value,
            result,
            &dtype,
            name,
            inputs,
            Value::Null,
            None,
        )
    }

    fn defined_view(&mut self, record: &Value, value: &Expression, condition: u64) -> Result<()> {
        let mut source = self.expression(&json!(value.source.ok_or("metric has no source")?))?;
        source.method = Some("filter".into());
        let conditions=crate::catalog::metric_data(condition)?.true_refinements.iter().map(|refinement|json!({"target":refinement.target,"type":refinement.subtype,"preserve_null":refinement.preserve_null})).collect::<Vec<_>>();
        let mut narrowed = source.clone();
        if !conditions.is_empty() {
            let mut semantics = self.semantics()?;
            semantics["method"] = json!("refine_metrics");
            narrowed.raw = integer(
                &crate::rows::refine(
                    &json!({"metric":source.raw,"semantics":semantics,"refinements":conditions}),
                )?["root"],
            )?;
        }
        let mut inputs = vec![source.cell.clone(), value.cell.clone()];
        if let Some(composition) = crate::context::with(|c| c.store.cell_name(&source.cell.0, "*"))?
        {
            inputs.push(composition.cell);
        }
        let fields = self.row_fields(record, &narrowed, &[], &mut inputs)?;
        let formula = CellFormula {
            operation: "defined".into(),
            inputs: (inputs)
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
            literals: Value::Null,
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let plan = handle("cell-defined-plan", &cell)?;
        let raw = self.plan_rows(&source, plan, &fields, &[condition])?;
        let owner = read(source.facade)?["owner"].clone();
        self.row_output(record,&source,RowOutput{raw,fields,formula,cell,owner:owner.clone(),
            info:json!({"type":source.dtype,"action":"view","masked":owner["masked_fields"],"imported":owner["imported_fields"]})})?;
        let result = self.expression(&record["ref"])?;
        let mut body = read(result.facade)?;
        for key in [
            "catalog",
            "lifted_fields",
            "row_fields",
            "group_result",
            "physical",
            "declared_parent",
            "declared_fields",
        ] {
            body["owner"][key] = owner[key].clone();
        }
        body["owner"]["view"] = json!(true);
        body["owner"]["dtype"] = owner["dtype"].clone();
        definition(result.facade, body, false)
    }
}

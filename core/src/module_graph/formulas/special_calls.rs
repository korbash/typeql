//! Membership, parameter and semantic subtype calls.
use super::*;
impl Graph {
    pub(super) fn isin_call(
        &mut self,
        record: &Value,
        callee: Expression,
        arguments: Vec<Value>,
        inputs: Vec<CellId>,
        formula_arguments: Value,
    ) -> Result<()> {
        let method = callee.method.clone().ok_or("missing method name")?;
        let name = method.as_str();

        let argument = arguments.first().ok_or("isin expects a candidate set")?;
        let parent = crate::catalog::metric_data(callee.raw)?;
        let mut semantics = self.semantics()?;
        semantics["left"] = json!(callee.dtype);
        semantics["project"] = read(callee.project)?["native_id"].clone();
        let mut parents = vec![callee.raw];
        let mut refined = None;
        let expression = if let Some(dimension) = argument
            .get("dimension")
            .filter(|_| argument["reference"].is_null())
        {
            let target = self.resolve(dimension)?;
            semantics["right"] = target.clone();
            refined = Some(crate::context::with_sets(|e| {
                e.combine("intersection", &callee.dtype, text(&target)?)
            })?);
            crate::lowering::membership(&semantics, json!(parent.expression))?
        } else if let Some(reference) = argument.get("reference") {
            let candidate = self.expression(reference)?;
            let mut raw = crate::catalog::metric_data(candidate.raw)?;
            if raw.shape == crate::catalog::MetricShape::Row {
                let fields = raw
                    .ordered_fields
                    .iter()
                    .map(|id| {
                        let field = crate::catalog::metric_data(*id)?;
                        Ok(crate::metrics::IdentityField {
                            unique: field.unique
                                || field
                                    .annotations
                                    .physical
                                    .as_ref()
                                    .is_some_and(|p| p.unique == Some(true)),
                            key: json!(crate::arena::keys(&[json!(field.formula)])?[0]),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let index = crate::metrics::unique_identity("isin", raw.shape, &fields)?;
                raw = crate::catalog::metric_data(raw.ordered_fields[index - 1])?;
            }
            parents.push(raw.id);
            refined = Some(crate::context::with_sets(|e| {
                e.combine("intersection", &callee.dtype, &candidate.dtype)
            })?);
            if raw.source_id != parent.source_id
                && crate::context::with(|c| c.catalog.borrow().sources.key(raw.source_id))?
                    != "unit"
            {
                json!({"tag":"in_query","value":parent.expression,"candidate":raw.expression,"candidate_source":raw.source()})
            } else {
                json!({"tag":"in","value":parent.expression,"candidates":[raw.expression],"value_kind":storage(&parent.dtype)?["kind"]})
            }
        } else {
            let entries = argument["entries"]
                .as_object()
                .ok_or("isin expects an array, tq.keys(mapping), or parameter metric")?;
            let mut values = Vec::new();
            for index in 1..=entries.len() {
                let value = entries
                    .get(&format!("n:{index}"))
                    .ok_or("isin candidates must be an array")?;
                let raw = if let Some(reference) = value.get("reference") {
                    self.expression(reference)?.raw
                } else {
                    self.literal(value, &callee)?.0
                };
                parents.push(raw);
                values.push(crate::catalog::metric_data(raw)?.expression);
            }
            json!({"tag":"in","value":parent.expression,"candidates":values,"value_kind":storage(&parent.dtype)?["kind"]})
        };
        let dtype = text(&semantics["builtins"]["Bool"])?.to_owned();
        let refinements = if let Some(subtype) = refined {
            json!([{"target":crate::arena::keys(&[json!(parent.formula)])?[0],"subtype":subtype,"preserve_null":false}])
        } else {
            json!([])
        };
        let response = crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":expression,"formula":expression,
                    "metric":{"project_id":parent.project_id,"shape":"scalar","source":parent.source(),"explicit_returns":true,"nullable":false,"parents":parents,"true_refinements":refinements}}),
        )?;
        return self.expression_result(
            record,
            &callee,
            metric_id(&response)?,
            &dtype,
            "call",
            inputs,
            json!({"method":name,"arguments":formula_arguments}),
            None,
        );
    }
    pub(super) fn parameter_call(
        &mut self,
        record: &Value,
        callee: Expression,
        arguments: Vec<Value>,
        inputs: Vec<CellId>,
        _formula_arguments: Value,
    ) -> Result<()> {
        let name = text(&arguments.first().ok_or("parameter needs a name")?["value"])?;
        if name.is_empty()
            || !name
                .chars()
                .enumerate()
                .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit())
        {
            return Err("parameter name must be a SQL identifier".into());
        }
        let description = text(
            &arguments
                .get(1)
                .ok_or("parameter description must be a non-empty string")?["value"],
        )?;
        if description.is_empty() {
            return Err("parameter description must be a non-empty string".into());
        }
        let expression = json!({"tag":"parameter","name":name,"description":description,"value_type":read(type_facade(&callee.dtype,&self.type_facades,&self.named_types,None,&Value::Null)?)?["name"]});
        let raw = self.clone_formula(
            callee.raw,
            &callee.dtype,
            &json!({"expression":expression,"formula":expression,"name":name,"doc":description}),
        )?;
        return self.expression_result(
            record,
            &callee,
            raw,
            &callee.dtype,
            "call",
            inputs,
            json!({"method":"parameter","name":name}),
            None,
        );
    }
    pub(super) fn semantic_subtype_call(
        &mut self,
        record: &Value,
        callee: Expression,
        arguments: Vec<Value>,
        inputs: Vec<CellId>,
        formula_arguments: Value,
    ) -> Result<()> {
        let method = callee.method.clone().ok_or("missing method name")?;
        let name = method.as_str();

        let target = self.expression(
            &arguments
                .first()
                .ok_or("semantic_subtype target is missing")?["reference"],
        )?;
        let subtype = arguments
            .get(1)
            .ok_or("semantic_subtype expects a TypeQL type or base model")?;
        let subtype = if let Some(value) = subtype.get("dimension") {
            self.resolve(value)?
        } else {
            json!(self.expression(&subtype["reference"])?.dtype)
        };
        let subtype = crate::context::with_sets(|e| {
            e.combine("intersection", &target.dtype, text(&subtype)?)
        })?;
        if crate::context::with_sets(|e| e.is_empty(&subtype))? {
            return Err("not a semantic subtype of target".into());
        }
        let original = crate::catalog::metric_data(callee.raw)?;
        let mut refinements = serde_json::to_value(&original.true_refinements)
            .map_err(|e| CoreError::Invalid(e.to_string()))?;
        refinements.as_array_mut().unwrap().push(json!({"target":crate::arena::keys(&[json!(crate::catalog::metric_data(target.raw)?.formula)])?[0],"subtype":subtype,
                    "preserve_null":arguments.get(2).map(|v|v["entries"]["s:preserve_null"]["value"]!=false).unwrap_or(true)}));
        let raw = self.clone_formula(
            callee.raw,
            &callee.dtype,
            &json!({"true_refinements":refinements}),
        )?;
        return self.expression_result(
            record,
            &callee,
            raw,
            &callee.dtype,
            "call",
            inputs,
            json!({"method":name,"arguments":formula_arguments}),
            None,
        );
    }
}

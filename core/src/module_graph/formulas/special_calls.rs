//! Membership, parameter and semantic subtype calls.
use super::*;
impl Graph {
    pub(super) fn parameter_call(
        &mut self,
        record: &Value,
        _callee: Expression,
        _arguments: Vec<Value>,
        _inputs: Vec<CellId>,
        _formula_arguments: Value,
    ) -> Result<()> {
        self.product_value(record)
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

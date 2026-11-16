//! Temporal, row and explicit type methods.
use super::*;
impl Graph {
    pub(super) fn type_call(
        &mut self,
        record: &Value,
        callee: Expression,
        arguments: Vec<Value>,
        inputs: Vec<CellId>,
        formula_arguments: Value,
    ) -> Result<()> {
        let method = callee.method.clone().ok_or("missing method name")?;
        let name = method.as_str();
        if matches!(
            name,
            "filter" | "assign" | "select" | "drop" | "rename" | "alias" | "nest"
        ) {
            return self.row_call(record, &callee, &arguments, inputs, formula_arguments);
        }
        if name == "literal" {
            let mut literal = arguments
                .first()
                .cloned()
                .unwrap_or(json!({"kind":"nil","value":null}));
            if let Some(dimension) = arguments.get(1).and_then(|v| v.get("dimension")) {
                literal["dtype"] = self.resolve(dimension)?;
            }
            let (raw, dtype, _) = self.literal(&literal, &callee)?;
            return self.expression_result(
                record,
                &callee,
                raw,
                &dtype,
                "call",
                inputs,
                json!({"method":name,"arguments":formula_arguments}),
                None,
            );
        }
        if name == "as_type" {
            let argument = arguments.first().ok_or("as_type expects a dimension")?;
            let target = if let Some(dimension) = argument.get("dimension") {
                self.resolve(dimension)?
            } else if let Some(reference) = argument.get("reference") {
                json!(self.expression(reference)?.dtype)
            } else {
                return Err("as_type expects a dimension".into());
            };
            let mut semantics = self.semantics()?;
            semantics["method"] = json!("cast_type");
            semantics["left"] = json!(callee.dtype);
            semantics["right"] = target.clone();
            if let Some(reference) = argument.get("reference") {
                let spec = read(integer(&self.resolve(reference)?)?)?;
                semantics["declared_parent"] = json!(spec["owner"]["declared_parent"].is_u64());
                semantics["target_name"] = spec["name"].clone();
            }
            let dtype = crate::set_requests::evaluate(&semantics)?["value"]
                .as_str()
                .ok_or("missing cast result")?
                .to_owned();
            let raw = self.clone_formula(callee.raw, &dtype, &Value::Null)?;
            return self.expression_result(
                record,
                &callee,
                raw,
                &dtype,
                "call",
                inputs,
                json!({"method":name,"arguments":formula_arguments}),
                None,
            );
        }
        self.operation_call(record, callee, arguments, inputs, formula_arguments)
    }
}

//! Function and method call dispatch; ordinary metric application.
use super::*;
impl Graph {
    /// A method receiver may have several transport facades for one Cell.
    /// Native invocation and original saved-formula construction normalize it once.
    pub(super) fn call_arguments(&self,record:&Value,callee:&Expression)->Result<Vec<Value>> {
        let mut arguments=record["arguments"].as_array().ok_or("missing call arguments")?.clone();
        if record["builtin"].is_null() && callee.method.is_some() {
            if let Some(reference)=arguments.first().and_then(|argument|argument.get("reference")) {
                let id=integer(&self.resolve(reference)?)?;
                let same_receiver=id==callee.facade || self.reference_cell(reference)?==callee.cell;
                if same_receiver {arguments.remove(0);}
            }
        }
        Ok(arguments)
    }
    pub(super) fn call(&mut self, record: &Value) -> Result<()> {
        let callee = self.expression(&record["callee"])?;
        let arguments=self.call_arguments(record,&callee)?;
        let mut inputs = vec![callee.cell.clone()];
        if let Some(builtin) = record["builtin"].as_str() {
            let formula = self.argument_formula(&Value::Array(arguments.clone()), &mut inputs)?;
            let mut args = Vec::new();
            for argument in &arguments {
                args.push(if let Some(reference) = argument.get("reference") {
                    json!({"handle":self.expression(reference)?.raw})
                } else if argument.get("dtype").is_some() {
                    json!({"handle":self.literal(argument, &callee)?.0})
                } else {
                    argument.clone()
                });
            }
            let options = self.resolve(&record["options"])?;
            let mut semantics = self.semantics()?;
            semantics["left"] = json!(callee.dtype);
            let response = crate::metric_operation::apply(
                crate::metric_operation::Operation::parse(builtin)?,
                callee.raw,
                &args,
                &options,
                &semantics,
                None,
            )?;
            let raw = metric_id(&response)?;
            let dtype = crate::catalog::metric_data(raw)?.returns.clone();
            return self.expression_result(
                record,
                &callee,
                raw,
                &dtype,
                "call",
                inputs,
                json!({"builtin":builtin,"arguments":formula,"options":options}),
                None,
            );
        }
        if let Some(method) = callee.method.clone() {
            let name = method.as_str();
            if callee.raw == 0 {return self.product_value(record);}
            if matches!(name,"at"|"coalesce"|"where"|"choose") || crate::semantic_plan::aggregate::is_method(name) || crate::semantic_plan::dates::is_method(name) { return self.product_value(record); }
            let formula_arguments =
                self.argument_formula(&Value::Array(arguments.clone()), &mut inputs)?;
            if name == "inverse" {
                return self.inverse_call(record, &callee, &arguments, inputs, formula_arguments);
            }
            if name == "keys" {
                return self.keys_call(record, &callee, &arguments, inputs, formula_arguments);
            }
            if name=="contains" && storage(&callee.dtype)?["kind"]!="string" {return self.product_value(record);}
            match name {
                "isin" => self.isin_call(record, callee, arguments, inputs, formula_arguments),
                "parameter" => {
                    self.parameter_call(record, callee, arguments, inputs, formula_arguments)
                }
                "semantic_subtype" => {
                    self.semantic_subtype_call(record, callee, arguments, inputs, formula_arguments)
                }
                "named" | "doc" | "materialized_as" => {
                    self.presentation_call(record, &callee, &arguments, inputs, formula_arguments)
                }
                "at" | "asof" => {
                    self.relation_call(record, &callee, &arguments, inputs, formula_arguments)
                }
                _ => self.type_call(record, callee, arguments, inputs, formula_arguments),
            }
        } else {
            Err("metric application uses receiver.name; metric(receiver) has been removed".into())
        }
    }
}

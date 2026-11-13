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
            let formula_arguments =
                self.argument_formula(&Value::Array(arguments.clone()), &mut inputs)?;
            if name == "inverse" {
                return self.inverse_call(record, &callee, &arguments, inputs, formula_arguments);
            }
            if name == "keys" {
                return self.keys_call(record, &callee, &arguments, inputs, formula_arguments);
            }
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
            self.apply_call(record, callee, arguments, inputs)
        }
    }
    pub(super) fn apply_call(
        &mut self,
        record: &Value,
        callee: Expression,
        arguments: Vec<Value>,
        mut inputs: Vec<CellId>,
    ) -> Result<()> {
        let declaration = callee.declaration.ok_or("expression is not callable")?;
        let spec = read(declaration)?;
        let syntax = &spec["syntax"];
        let domain = self.expression(&syntax["domain"])?;
        if arguments.len() != 1 {
            return Err("metric application expects one argument".into());
        }
        if arguments[0]["kind"] == "nil" {
            let (raw, dtype, cell) = self.literal(&arguments[0], &domain)?;
            inputs.push(cell);
            return self.expression_result(
                record,
                &domain,
                raw,
                &dtype,
                "apply",
                inputs,
                Value::Null,
                Some(declaration),
            );
        }
        let receiver = if let Some(reference) = arguments[0].get("reference") {
            self.expression(reference)?
        } else {
            return Err("metric application expects a symbolic receiver".into());
        };
        let mut semantics = self.semantics()?;
        semantics["method"] = json!("application");
        semantics["left"] = json!(receiver.dtype);
        semantics["domain"] = json!(domain.dtype);
        semantics["result"] = json!(callee.dtype);
        semantics["domain_chain"] = json!([receiver.dtype]);
        semantics["dimension"] = json!(receiver.dimension);
        semantics["identity"] = syntax["identity"].clone();
        semantics["formula"] = syntax["formula"].clone();
        let raw_receiver = crate::catalog::metric_data(receiver.raw)?;
        let raw_domain = crate::catalog::metric_data(domain.raw)?;
        let fact = if receiver.dimension {
            raw_receiver
                .fields
                .get("__fact")
                .or_else(|| raw_receiver.fields.get("id"))
                .copied()
        } else {
            Some(receiver.raw)
        };
        let response = crate::lowering::apply(
            &json!({"semantics":semantics,"project":read(callee.project)?["native_id"],"receiver":receiver.raw,"value":callee.raw,
            "domain":domain.raw,"fact":fact,"internal":syntax["internal"],"name":syntax["name"],"source_type":raw_domain.source(),"graph":{"version":1,"arena":true,"plans":[],"source":{"tag":"unit"}}}),
        )?;
        let raw = metric_id(&response)?;
        inputs.push(receiver.cell.clone());
        self.expression_result(
            record,
            &receiver,
            raw,
            &callee.dtype,
            "apply",
            inputs,
            Value::Null,
            Some(declaration),
        )
    }
}

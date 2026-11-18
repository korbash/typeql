//! Expression constructors, literals and formula declarations.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn formula(&mut self, record: &Value) -> Result<()> {
        self.flush()?;
        match text(&record["kind"])? {
            "sdk" => self.sdk(record),
            "binary" => {
                let operands = [&record["left"], &record["right"]];
                if operands.iter().filter_map(|argument| argument.get("reference")).map(|reference|self.expression(reference)).collect::<Result<Vec<_>>>()?.iter().any(|value|value.raw==0) {
                    return self.product_value(record);
                }
                let anchor = self.value_anchor(operands)?;
                let mut inputs = Vec::new();
                let mut arguments = Vec::new();
                let mut literals = Vec::new();
                let mut types = Vec::new();
                for argument in operands {
                    if let Some(reference) = argument.get("reference") {
                        let value = self.expression(reference)?;
                        inputs.push(value.cell);
                        arguments.push(json!({"handle":value.raw}));
                        types.push(json!(value.dtype));
                        literals.push(Value::Null);
                    } else if argument.get("duration_unit").is_some() {
                        let (raw, dtype, cell) = self.literal(argument, &anchor)?;
                        inputs.push(cell);
                        arguments.push(json!({"handle":raw}));
                        types.push(json!(dtype));
                        literals.push(Value::Null);
                    } else {
                        arguments
                            .push(json!({"kind":argument["kind"],"literal":argument["value"]}));
                        literals.push(argument.clone());
                        let carrier = match argument["kind"].as_str() {
                            Some("number") => "Number",
                            Some("string") => "String",
                            Some("boolean") => "Bool",
                            _ => "Null",
                        };
                        let builtin = self.semantics()?["builtins"][carrier].clone();
                        types.push(if let Some(dtype)=argument.get("dtype"){self.resolve(dtype)?}else if carrier=="Null"{builtin}else{
                            crate::set_requests::evaluate(&json!({"method":"literal","left":builtin,"value":argument["value"]}))?["value"]["type"].clone()
                        });
                    }
                }
                let mut semantics = self.semantics()?;
                semantics["left"] = types[0].clone();
                semantics["right"] = types[1].clone();
                semantics["integer"] = semantics["builtins"]["Integer"].clone();
                semantics["operator"] = record["operator"].clone();
                let result = crate::lowering::binary(
                    &json!({"semantics":semantics,"operator":record["operator"],"left":arguments[0],"right":arguments[1]}),
                )?;
                let raw = integer(&result["id"])?;
                let dtype = crate::catalog::metric_data(raw)?.returns.clone();
                self.expression_result(
                    record,
                    &anchor,
                    raw,
                    &dtype,
                    "binary",
                    inputs,
                    json!({"operator":record["operator"],"literals":literals}),
                    None,
                )
            }
            "unary" => {
                let input = self.expression(&record["value"])?;
                if input.raw == 0 {return self.product_value(record);}
                let mut semantics = self.semantics()?;
                semantics["left"] = json!(input.dtype);
                let result = crate::metric_operation::apply(
                    crate::metric_operation::Operation::Unary,
                    input.raw,
                    &[],
                    &json!({"operator":record["operator"]}),
                    &semantics,
                    None,
                )?;
                let raw = integer(&result["id"])?;
                let dtype=crate::catalog::metric_data(raw)?.returns.clone();
                self.expression_result(
                    record,
                    &input,
                    raw,
                    &dtype,
                    "unary",
                    vec![input.cell.clone()],
                    record["operator"].clone(),
                    None,
                )
            }
            "member" => self.member(record),
            "call" => self.call(record),
            "formula" => self.formula_declaration(record),
            _ => unreachable!(),
        }?;
        if record["raw_result"] == true {
            let value = self.expression(&record["ref"])?;
            if value.method.is_some() || value.namespace.is_some() {
                return Ok(());
            }
            let facade = handle("cell-metric-facade", &value.cell)?;
            definition(
                facade,
                json!({"kind":"Metric","cell":value.cell.0,"native_id":value.raw,
                "project":if value.project==0{None}else{Some(value.project)}}))?;
            self.cells.insert(facade, value.cell.clone());
            self.expressions.insert(
                facade,
                Expression {
                    facade,
                    dimension: false,
                    ..value
                },
            );
            self.values
                .insert(text(&record["ref"])?.into(), json!(facade));
        }
        Ok(())
    }
    pub(super) fn literal(
        &self,
        argument: &Value,
        receiver: &Expression,
    ) -> Result<(u64, String, CellId)> {
        let semantics = self.semantics()?;
        let normalized;
        let argument = if let Some(unit) = argument.get("duration_unit") {
            let dtype = text(&semantics["builtins"][text(unit)?])?;
            let value = crate::context::with_sets(|engine| {
                crate::temporal::duration_value(engine, dtype, &argument["value"])
            })?;
            normalized = json!({"kind":"number","dtype":dtype,"value":value});
            &normalized
        } else {
            argument
        };
        let carrier = match argument["kind"].as_str().unwrap_or("") {
            "nil" => "Null",
            "boolean" => "Bool",
            "number" => "Number",
            "string" => "String",
            _ => return Err("expected scalar literal".into()),
        };
        let mut dtype = text(&semantics["builtins"][carrier])?.to_owned();
        if let Some(explicit) = argument.get("dtype") {
            dtype = text(&self.resolve(explicit)?)?.into();
        } else if carrier != "Null" {
            dtype=text(&crate::set_requests::evaluate(&json!({"method":"literal","left":dtype,"value":argument["value"],"null":semantics["null"]}))?["value"]["type"])?.into();
        }
        if carrier == "Null" {
            dtype = crate::context::with_sets(|e| {
                e.combine("union", &dtype, text(&semantics["null"])?)
            })?;
        }
        if carrier != "Null"
            && crate::set_requests::evaluate(
                &json!({"method":"accepts_literal","left":dtype,"value":argument["value"],"builtins":semantics["builtins"],"null":semantics["null"]}),
            )?["value"]
                != true
        {
            return Err("literal does not belong to the declared dimension".into());
        }
        let parent = crate::catalog::metric_data(receiver.raw)?;
        let project = if receiver.project == 0 {
            None
        } else {
            Some(integer(&read(receiver.project)?["native_id"])?)
        };
        let mut node = if carrier == "Null" {
            json!({"tag":"null"})
        } else {
            json!({"tag":"literal","value":argument["value"]})
        };
        let temporal = crate::set_requests::evaluate(
            &json!({"method":"temporal_info","left":dtype,"null":semantics["null"],"builtins":semantics["builtins"]}),
        )?;
        if temporal["value"]["kind"] == "instant" && carrier == "String" {
            node = json!({"tag":"call","name":"to_timestamp","arguments":[node]});
        }
        let response = crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":node,"formula":node,
            "metric":{"project_id":project,"shape":"scalar","source":parent.source(),"explicit_returns":true}}),
        )?;
        let input = if let Some(explicit)=argument.get("dtype") {let input=self.type_reference_cell(explicit)?;if carrier=="Null"{self.nullable_type_input(input)?}else{input}}else{type_cell(&dtype,&self.named_types)?};
        let cell = complete(
            CellFormula {
                operation: "literal".into(),
                inputs: (vec![input.clone()])
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals: argument["value"].clone(),
            })?;
        Ok((integer(&response["id"])?, dtype, cell))
    }
    pub(super) fn formula_declaration(&mut self,record:&Value)->Result<()> {
        let domain=self.construction_input(&record["domain"])?;
        let key=metric_declaration_key(record,&domain)?;
        crate::context::with(|c|c.store.cell_check_metric_declaration(&key,&domain))?;
        let formula=self.construction_formula(record)?;
        let cell=complete_record(record,formula)?;
        crate::context::with(|c|c.store.cell_bind(&key.namespace,&key.storage_name(),&CellName{source:None,cell:cell.clone(),metadata:json!({"kind":"metric-declaration","declaration_ref":record["ref"],"definition":record["location"],"doc":c.store.name_documentation(&record["location"],&record["doc"])?})}))?;
        self.validate_metric_family(record,&key.namespace,&key.name)?;
        let facade=self.cell_view(&cell,Some(&key.name_key()))?;
        self.cells.insert(facade,cell);self.values.insert(text(&record["ref"])?.into(),json!(facade));self.projections.insert(facade,text(&record["ref"])?.into());Ok(())
    }
}

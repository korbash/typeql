//! Expression constructors, literals and formula declarations.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn formula(&mut self, record: &Value) -> Result<()> {
        self.flush()?;
        match text(&record["kind"])? {
            "sdk" => self.sdk(record),
            "binary" => {
                let operands = [&record["left"], &record["right"]];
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
                let mut type_inputs = types
                    .iter()
                    .map(|dtype| inferred_type_hash(text(dtype)?, &self.named_types))
                    .collect::<Result<Vec<_>>>()?;
                for builtin in ["Integer", "Null"] {
                    type_inputs.push(inferred_type_hash(
                        text(&semantics["builtins"][builtin])?,
                        &self.named_types,
                    )?);
                }
                let inference = crate::storage::CellInference {
                    operation: "binary".into(),
                    inputs: type_inputs,
                    parameters: json!({"operator":record["operator"],"left_literal":semantics["left_literal"],"right_literal":semantics["right_literal"]}),
                };
                let result = crate::lowering::binary_inferred(
                    &json!({"semantics":semantics,"operator":record["operator"],"left":arguments[0],"right":arguments[1]}),
                    Some(inference),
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
                let temporal = crate::set_requests::evaluate(
                    &json!({"method":"temporal_info","left":input.dtype,"null":semantics["null"],"builtins":semantics["builtins"]}),
                )?;
                let dtype = if temporal["value"].is_object() {
                    input.dtype.clone()
                } else {
                    crate::catalog::metric_data(raw)?.returns.clone()
                };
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
                "project":if value.project==0{None}else{Some(value.project)}}),
                false,
            )?;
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
        let input = type_cell(&dtype, &self.named_types)?;
        let cell = complete(
            CellFormula {
                operation: "literal".into(),
                inputs: vec![input.clone()],
                literals: argument["value"].clone(),
            },
            cell_type_hash(&input)?,
            json!({"type":input}),
        )?;
        Ok((integer(&response["id"])?, dtype, cell))
    }
    pub(super) fn formula_declaration(&mut self, record: &Value) -> Result<()> {
        let domain = self.expression(&record["domain"])?;
        let body = if let Some(reference) = record["formula"].get("reference") {
            self.expression(reference)?
        } else {
            let (raw, dtype, cell) = self.literal(&record["formula"], &domain)?;
            Expression {
                raw,
                dtype,
                cell,
                ..domain.clone()
            }
        };
        let returns = record.get("returns").map(|v| self.resolve(v)).transpose()?;
        let dtype = returns
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or(&body.dtype);
        if !crate::context::with_sets(|e| e.subtype(&body.dtype, dtype))? {
            return Err("metric formula has incompatible result type".into());
        }
        let null = self.semantics()?["null"].clone();
        if record["unique"] == true
            && !crate::context::with_sets(|e| e.disjoint(dtype, text(&null)?))?
        {
            return Err("invertible metric cannot return null on its domain".into());
        }
        let result = type_cell(dtype, &self.named_types)?;
        let type_hash = crate::context::with(|c| c.store.cell_result(&result))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let cell = complete(
            CellFormula {
                operation: "formula".into(),
                inputs: vec![domain.cell.clone(), body.cell, result.clone()],
                literals: json!({"unique":record["unique"]==true}),
            },
            type_hash,
            json!({"type":result}),
        )?;
        let name = text(&record["name"])?;
        let facade = handle("cell-formula-facade", &(&cell, name))?;
        let native = handle("cell-formula-declaration", &(&cell, name))?;
        let project = integer(&read(domain.project)?["native_id"])?;
        let proposed = self.legacy_symbol(&format!("m0_{name}"), &json!(project));
        let internal = source_symbol(&cell, &proposed)?;
        let dtype_facade = type_facade(
            dtype,
            &self.type_facades,
            &self.named_types,
            None,
            &Value::Null,
        )?;
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":body.raw,"dtype":dtype_facade,"project":domain.project,"source":domain.facade,"domain":domain.facade,"native_id":native,
            "name":name,"internal":internal,"doc":record["doc"],"definition":record["location"],"declaration":true,"identity":false,"inverse":record["unique"]==true,"formula":true,"components":[]}}),
            false,
        )?;
        let raw_domain = crate::catalog::metric_data(domain.raw)?;
        crate::catalog::register_declarations(json!([{"id":native,"cell":cell.0,"project":project,"name":name,"domain":domain.dtype,"result":dtype,
            "definition":record["location"],"doc":record["doc"],"identity":false,"application":{"value":body.raw,"domain":domain.raw,"internal":internal,"formula":true,"identity":false,
            "source_type":raw_domain.source(),"graph":{"version":1,"arena":true,"plans":[],"source":{"tag":"unit"}}}}]).as_array().unwrap())?;
        bind_declaration(
            &mut self.declaration_bindings,
            &domain.cell.0,
            name,
            &cell,
            facade,
            native,
            record,
            dtype,
        )?;
        self.cells.insert(facade, cell.clone());
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.values
            .insert(format!("{}:native", text(&record["ref"])?), json!(native));
        self.expressions.insert(
            facade,
            Expression {
                facade,
                cell,
                raw: body.raw,
                dtype: dtype.into(),
                project: domain.project,
                source: Some(domain.facade),
                declaration: Some(facade),
                dimension: false,
                method: None,
                namespace: None,
                projection: None,
            },
        );
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        Ok(())
    }
}

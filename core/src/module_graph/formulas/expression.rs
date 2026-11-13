//! Expression restoration, formula results and symbolic arguments.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn expression(&self, reference: &Value) -> Result<Expression> {
        let id = integer(&self.resolve(reference)?)?;
        // Method and namespace wrappers use their stored receiver on hot and cold reads.
        if let Some(value) = self
            .expressions
            .get(&id)
            .filter(|value| value.method.is_none() && value.namespace.is_none())
        {
            return Ok(value.clone());
        }
        let spec = read(id)?;
        if spec["kind"] == "Error" {
            return Err(text(&spec["message"])?.into());
        }
        if let Some(method) = spec["syntax"]["method_name"].as_str() {
            let mut receiver = self.expression(&spec["syntax"]["method_receiver"])?;
            receiver.method = Some(method.into());
            receiver.cell = CellId(text(&spec["cell"])?.into());
            return Ok(receiver);
        }
        if let Some(namespace) = spec["syntax"]["member_namespace"].as_str() {
            let mut receiver = self.expression(&spec["syntax"]["namespace_receiver"])?;
            receiver.namespace = Some(namespace.into());
            receiver.cell = CellId(text(&spec["cell"])?.into());
            return Ok(receiver);
        }
        let (raw, dtype, project, source, declaration, dimension) = match spec["kind"].as_str() {
            Some("Metric") => {
                let raw = integer(&spec["native_id"])?;
                let metric = crate::catalog::metric_data(raw)?;
                (
                    raw,
                    metric.returns.clone(),
                    spec["project"].as_u64().unwrap_or(0),
                    None,
                    None,
                    false,
                )
            }
            Some("Dimension") => {
                let owner = &spec["owner"];
                (
                    integer(&read(integer(&owner["value"])?)?["native_id"])?,
                    text(&spec["key"])?.into(),
                    integer(&owner["project"])?,
                    Some(id),
                    None,
                    true,
                )
            }
            Some("Expression") => {
                let syntax = &spec["syntax"];
                (
                    integer(&syntax["value"])?,
                    key(integer(&syntax["dtype"])?)?,
                    syntax["project"]
                        .as_u64()
                        .or_else(|| self.projects.get("").map(|p| p.facade))
                        .unwrap_or(0),
                    syntax["source"].as_u64(),
                    Some(id)
                        .filter(|_| syntax["declaration"] == true)
                        .or_else(|| syntax["decl"].as_u64()),
                    false,
                )
            }
            _ => return Err("expected a dimension or expression reference".into()),
        };
        let cell = self
            .cells
            .get(&id)
            .cloned()
            .or_else(|| spec["cell"].as_str().map(|s| CellId(s.into())))
            .map(Ok)
            .unwrap_or_else(|| self.formula_input(raw, &dtype))?;
        let projection = spec["syntax"]["projection"]
            .as_object()
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, facade)| {
                        let field = read(integer(facade)?)?;
                        let raw = field["native_id"]
                            .as_u64()
                            .or_else(|| field["syntax"]["value"].as_u64())
                            .ok_or("invalid projection metric")?;
                        Ok((name.clone(), raw))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()
            })
            .transpose()?;
        Ok(Expression {
            cell,
            facade: id,
            raw,
            dtype,
            project,
            source,
            declaration,
            dimension,
            method: None,
            namespace: None,
            projection,
        })
    }
    pub(super) fn expression_result(
        &mut self,
        record: &Value,
        input: &Expression,
        raw: u64,
        dtype: &str,
        operation: &str,
        inputs: Vec<CellId>,
        literals: Value,
        declaration: Option<u64>,
    ) -> Result<()> {
        let type_cell = type_cell(dtype, &self.named_types)?;
        let type_hash = crate::context::with(|c| c.store.cell_result(&type_cell))?
            .ok_or(CoreError::Preparing)?
            .type_hash;
        let cell = complete(
            CellFormula {
                operation: operation.into(),
                inputs,
                literals,
            },
            type_hash,
            json!({"type":type_cell}),
        )?;
        let facade = handle("cell-expression-facade", &(&cell, declaration))?;
        let projection = if operation == "member" {
            input.projection.clone()
        } else {
            None
        };
        let mut projected = BTreeMap::new();
        for (name, native) in projection.as_ref().into_iter().flatten() {
            let metric = handle("cell-projection-metric", &(&cell, name))?;
            definition(
                metric,
                json!({"kind":"Metric","native_id":native,"project":input.project}),
                false,
            )?;
            projected.insert(name.clone(), metric);
        }
        let preferred = read(declaration.unwrap_or(input.facade))
            .ok()
            .and_then(|v| {
                v["syntax"]["dtype"]
                    .as_u64()
                    .or_else(|| v["owner"]["dtype"].as_u64())
            })
            .filter(|id| key(*id).is_ok_and(|key| key == dtype));
        let dtype_facade = match preferred {
            Some(id) => id,
            None => type_facade(
                dtype,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?,
        };
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":raw,"dtype":dtype_facade,"project":if input.project==0{None}else{Some(input.project)},"source":input.source,
            "decl":declaration,"projection":if projection.is_some(){json!(projected)}else{Value::Null},"declaration":false,"components":[]}}),
            false,
        )?;
        let value = Expression {
            cell: cell.clone(),
            facade,
            raw,
            dtype: dtype.into(),
            project: input.project,
            source: input.source,
            declaration,
            dimension: false,
            method: None,
            namespace: None,
            projection,
        };
        self.expressions.insert(facade, value);
        self.cells.insert(facade, cell);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        if let Some(reference) = record["decl_reference"].as_str() {
            self.projection_declarations
                .insert(text(&record["ref"])?.into(), reference.into());
        }
        Ok(())
    }
    pub(in crate::module_graph) fn rejected_syntax(
        &self,
        record: &Value,
        inputs: &mut Vec<CellId>,
    ) -> Result<Value> {
        let syntax = match record["kind"].as_str() {
            Some("member") => {
                json!({"receiver":{"reference":record["receiver"]},"name":record["name"]})
            }
            Some("call") => {
                json!({"callee":{"reference":record["callee"]},"arguments":record["arguments"]})
            }
            Some("binary") => {
                json!({"left":record["left"],"right":record["right"],"operator":record["operator"]})
            }
            Some("unary") => {
                json!({"value":{"reference":record["value"]},"operator":record["operator"]})
            }
            Some("formula") => record["formula"].clone(),
            Some("sdk") => record["fields"].clone(),
            _ => Value::Null,
        };
        self.argument_formula(&syntax, inputs)
    }
    pub(super) fn argument_formula(
        &self,
        argument: &Value,
        inputs: &mut Vec<CellId>,
    ) -> Result<Value> {
        if let Some(dtype) = argument.get("dtype") {
            let key = self.resolve(dtype)?;
            inputs.push(type_cell(text(&key)?, &self.named_types)?);
            let mut value = argument
                .as_object()
                .cloned()
                .ok_or("invalid typed argument")?;
            value.insert("dtype".into(), json!({"input":inputs.len()-1}));
            value.remove("sets");
            value.remove("doc");
            return Ok(Value::Object(value));
        }
        if let Some(dimension) = argument.get("dimension") {
            let key = self.resolve(dimension)?;
            inputs.push(type_cell(text(&key)?, &self.named_types)?);
            return Ok(json!({"dimension":inputs.len()-1}));
        }
        if let Some(reference) = argument.get("reference") {
            let id = integer(&self.resolve(reference)?)?;
            inputs.push(
                self.cells
                    .get(&id)
                    .cloned()
                    .map(Ok)
                    .unwrap_or_else(|| self.expression(reference).map(|value| value.cell))?,
            );
            return Ok(json!({"input":inputs.len()-1}));
        }
        Ok(match argument {
            Value::Array(values) => Value::Array(
                values
                    .iter()
                    .map(|v| self.argument_formula(v, inputs))
                    .collect::<Result<Vec<_>>>()?,
            ),
            Value::Object(values) => Value::Object(
                values
                    .iter()
                    .filter(|(k, _)| k.as_str() != "sets" && k.as_str() != "doc")
                    .map(|(k, v)| Ok((k.clone(), self.argument_formula(v, inputs)?)))
                    .collect::<Result<serde_json::Map<_, _>>>()?,
            ),
            _ => argument.clone(),
        })
    }
}

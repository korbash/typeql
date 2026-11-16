//! Finite declarations execute after their scalar inputs have been resolved.
use super::rows::RowOutput;
use super::*;

impl Graph {
    pub(super) fn enumeration(&mut self, record: &Value) -> Result<()> {
        let enumeration = crate::finite::enumeration(&json!({"entries":record["entries"]}))?;
        let semantics = self.semantics()?;
        let primitive = match text(&enumeration["kind"])? {
            "string" => "String",
            "number" => "Number",
            "boolean" => "Bool",
            _ => return Err("unsupported enumeration kind".into()),
        };
        let primitive = text(&semantics["builtins"][primitive])?.to_owned();
        let identity = text(&enumeration["identity"])?;
        self.sdk_values(&json!({"ref":record["ref"],"label":record["label"],"element_type":primitive,"identity":identity,
            "values":enumeration["values"],"location":record["location"]}))?;
        let receiver = self.expression(&record["ref"])?;
        let row = crate::catalog::metric_data(receiver.raw)?;
        let key = *row
            .fields
            .get(identity)
            .ok_or("finite declaration has no identity")?;
        let input = crate::catalog::metric_data(key)?;
        let mut fields = Vec::new();
        let mut semantic = BTreeMap::new();
        let mut inputs = vec![receiver.cell.clone()];
        if identity == "id" {
            fields.push(("id".into(), key, primitive.clone(), Value::Null));
        }
        let values = enumeration["values"]
            .as_array()
            .ok_or("missing enumeration values")?;
        for attribute in enumeration["attributes"].as_array().into_iter().flatten() {
            let name = text(&attribute["name"])?;
            let base = match text(&attribute["kind"])? {
                "string" => "String",
                "number" => "Number",
                "boolean" => "Bool",
                _ => return Err("unsupported attribute kind".into()),
            };
            let base = text(&semantics["builtins"][base])?;
            let entries = attribute["entries"]
                .as_array()
                .ok_or("missing attribute values")?;
            let mut dtype = "0".to_owned();
            for entry in entries {
                dtype = crate::context::with_sets(|sets| {
                    let literal = crate::membership::literal(sets, &entry["value"], base)?;
                    sets.combine("union", &dtype, &literal)
                })?;
            }
            if attribute["complete"] != true {
                dtype = crate::context::with_sets(|sets| {
                    sets.combine("union", &dtype, text(&semantics["null"])?)
                })?;
            }
            let literal = |value: &Value| {
                crate::arena::put(if value.is_null() {
                    json!({"tag":"null"})
                } else {
                    json!({"tag":"literal","value":value})
                })
            };
            let at = |value: &Value| {
                entries
                    .iter()
                    .find(|entry| entry["input"] == *value)
                    .map(|entry| &entry["value"])
                    .unwrap_or(&Value::Null)
            };
            let mut expression = literal(at(values.last().ok_or("empty enumeration")?))?;
            for value in values.iter().rev().skip(1) {
                let condition = crate::arena::put(
                    json!({"tag":"compare","operator":"=","left":input.expression,"right":literal(value)?}),
                )?;
                expression = crate::arena::put(
                    json!({"tag":"case","branches":[{"when":condition,"then_value":literal(at(value))?}],"default":expression}),
                )?;
            }
            let result = crate::metric_create::create(
                &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":expression,"formula":expression}),
                crate::metric_create::Draft {
                    project_id: row.project_id,
                    source: row.source(),
                    source_id: Some(row.source_id),
                    explicit_returns: true,
                    name: Some(name.into()),
                    parents: vec![key],
                    ..Default::default()
                },
            )?;
            let raw = metric_id(&result)?;
            inputs.push(self.formula_input(raw, &dtype)?);
            semantic.insert(name.to_owned(), raw);
            fields.push((name.into(), raw, dtype, Value::Null));
        }
        let formula = CellFormula {
            operation: "enumeration".into(),
            inputs: (inputs)
                .into_iter()
                .map(crate::storage::CellInput::Cell)
                .collect(),
            literals: Value::Null,
        };
        let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
        let raw = self.clone_formula(
            receiver.raw,
            &row.returns,
            &json!({"semantic_fields":semantic}),
        )?;
        self.row_output(record,&receiver,RowOutput{raw,fields,formula,cell,owner:Value::Null,
            info:json!({"type":receiver.dtype,"name":record["label"],"identity":if identity=="id"{Some(identity)}else{None},
                "action":"infer","row_fields":false,"result_local":false,"literal_variants":enumeration["variants"],"masked":{},"imported":null})})?;
        let result = self.expression(&record["ref"])?;
        self.type_facades.insert(receiver.dtype, result.facade);
        Ok(())
    }
}

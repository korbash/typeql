//! Finite declarations execute after their scalar inputs have been resolved.
use super::rows::RowOutput;
use super::*;

use crate::lua_boundary::{DimensionInput, DisplayScope, ExpressionSite, LuaDatum};

impl Graph {
    pub(super) fn enumeration(&mut self, site: &ExpressionSite, scope: &DisplayScope, label: Option<String>, description: Option<String>, entries: Vec<LuaDatum>) -> Result<()> {
        let enumeration = crate::finite::enumeration(entries)?;
        let semantics = self.semantics()?;
        let primitive = text(&semantics["builtins"][enumeration.kind.builtin()])?.to_owned();
        let identity = enumeration.identity;
        self.enumerable_source(site, label.clone(), primitive.clone(), identity, &enumeration.values)?;
        let receiver = self.expression_for(DimensionInput::Address(site.reference.clone()))?;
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
        let values = &enumeration.values;
        for (name, attribute) in enumeration.attributes {
            let base = text(&semantics["builtins"][attribute.kind.builtin()])?;
            let entries = &attribute.entries;
            let mut dtype = "0".to_owned();
            for entry in entries {
                dtype = crate::context::with_sets(|sets| {
                    let literal = crate::membership::literal(sets, &json!(entry.1), base)?;
                    sets.combine("union", &dtype, &literal)
                })?;
            }
            if !attribute.complete {
                dtype = crate::context::with_sets(|sets| {
                    sets.combine("union", &dtype, text(&semantics["null"])?)
                })?;
            }
            let literal = |value: &LuaDatum| {
                crate::arena::put(if matches!(value, LuaDatum::Null) {
                    json!({"tag":"null"})
                } else {
                    json!({"tag":"literal","value":value})
                })
            };
            let at = |value: &LuaDatum| {
                entries
                    .iter()
                    .find(|entry| entry.0 == *value)
                    .map(|entry| &entry.1)
                    .unwrap_or(&LuaDatum::Null)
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
                    name: Some(name.clone()),
                    parents: vec![key],
                    ..Default::default()
                },
            )?;
            let raw = metric_id(&result)?;
            inputs.push(self.formula_input(raw, &dtype)?);
            semantic.insert(name.clone(), raw);
            fields.push((name, raw, dtype, Value::Null));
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
        self.row_output_at(site, "enumeration", description.as_deref(), scope, &receiver,RowOutput{raw,fields,formula,cell,owner:Value::Null,
            info:json!({"type":receiver.dtype,"name":label,"identity":if identity=="id"{Some(identity)}else{None},
                "action":"infer","row_fields":false,"result_local":false,"literal_variants":enumeration.variants,"masked":{},"imported":null})})?;
        let result = self.expression_for(DimensionInput::Address(site.reference.clone()))?;
        self.type_facades.insert(receiver.dtype, result.facade);
        Ok(())
    }
}

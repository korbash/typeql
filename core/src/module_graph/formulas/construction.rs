//! Expression constructors, literals and formula declarations.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn raw_projection(&mut self, reference: &str) -> Result<()> {
        let value = self.expression_for(crate::lua_boundary::DimensionInput::Address(reference.into()))?;
        if value.method.is_some() || value.namespace.is_some() { return Ok(()); }
        let facade = crate::context::with(|c| c.view_id());
        self.cells.insert(facade, value.cell.clone());
        self.expressions.insert(facade, Expression { facade, dimension: false, ..value });
        self.values.insert(reference.into(), AddressValue::RawMetric(facade));
        self.expose_operand_view(facade, true)?;
        Ok(())
    }

    pub(super) fn literal(
        &self,
        argument: &crate::lua_boundary::ScalarSyntax,
        receiver: &Expression,
    ) -> Result<(u64, String, CellId)> {
        use crate::lua_boundary::{DimensionInput, LuaDatum, LuaScalar, ScalarKind, ScalarSyntax};
        let semantics = self.semantics()?;
        let normalized;
        let argument = if let Some(unit) = &argument.duration_unit {
            let dtype = text(&semantics["builtins"][unit])?;
            let value = crate::context::with_sets(|engine| {
                crate::temporal::duration_value(engine, dtype, &argument.datum())
            })?;
            normalized = ScalarSyntax {
                kind: ScalarKind::Number, dtype: Some(DimensionInput::Address(dtype.into())),
                value: Some(LuaDatum::Scalar(LuaScalar::Number(value))),
                duration_unit: None,
            };
            &normalized
        } else {
            argument
        };
        let carrier = argument.kind.builtin();
        let value = argument.datum();
        let mut dtype = text(&semantics["builtins"][carrier])?.to_owned();
        if let Some(explicit) = &argument.dtype {
            dtype = self.project_type(explicit.clone())?;
        } else if carrier != "Null" {
            dtype = crate::context::with_sets(|sets| crate::membership::literal(sets, &value, &dtype))?;
        }
        if carrier == "Null" {
            dtype = crate::context::with_sets(|e| {
                e.combine("union", &dtype, text(&semantics["null"])?)
            })?;
        }
        if carrier != "Null"
            && crate::set_requests::evaluate(
                &json!({"method":"accepts_literal","left":dtype,"value":value,"builtins":semantics["builtins"],"null":semantics["null"]}),
            )?["value"]
                != true
        {
            return Err("literal does not belong to the declared dimension".into());
        }
        let parent = crate::catalog::metric_data(receiver.raw)?;
        let project = if receiver.project == 0 {
            None
        } else {
            Some(project_native_id(receiver.project)?)
        };
        let mut node = if carrier == "Null" {
            json!({"tag":"null"})
        } else {
            json!({"tag":"literal","value":value})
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
        let input = if let Some(explicit) = &argument.dtype {
            let input = self.declaration_operand(explicit.clone(), true)?;
            if carrier == "Null" { self.nullable_type_input(input)? } else { input }
        } else {
            self.type_cell(&dtype)?
        };
        let cell = complete(
            CellFormula {
                operation: "literal".into(),
                inputs: (vec![input.clone()])
                    .into_iter()
                    .map(crate::storage::CellInput::Cell)
                    .collect(),
                literals: value.clone(),
            })?;
        Ok((integer(&response["id"])?, dtype, cell))
    }
}

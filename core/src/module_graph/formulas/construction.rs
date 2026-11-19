//! Expression constructors, literals and formula declarations.
use super::*;
use crate::storage::CellInput;
impl Graph {
    pub(in crate::module_graph) fn literal_cell(&self, syntax: &crate::lua_boundary::ScalarSyntax, singleton: bool) -> Result<CellId> {
        if let Some(dtype) = &syntax.dtype {
            let dtype = self.declaration_operand(dtype.clone(), true)?;
            return complete(CellFormula {
                operation: "typed-literal".into(),
                inputs: vec![CellInput::Cell(dtype)],
                literals: json!({"value":syntax.value, "singleton":singleton}),
            });
        }
        let semantics = self.semantics()?;
        let carrier = syntax.kind.builtin();
        let builtin = syntax.duration_unit.as_deref().unwrap_or(carrier);
        let key = text(&semantics["builtins"][builtin])?;
        let value = syntax.datum();
        if syntax.duration_unit.is_some() {
            return complete(CellFormula {
                operation: "typed-literal".into(),
                inputs: vec![CellInput::Cell(self.type_cell(key)?)],
                literals: json!({"value":value, "duration":true}),
            });
        }
        let dtype = if singleton && carrier != "Null" {
            crate::sets::with_wire(|sets| crate::membership::literal(sets, &value, key))?
        } else {
            key.to_owned()
        };
        complete(CellFormula {
            operation: "literal".into(),
            inputs: vec![CellInput::Cell(self.type_cell(&dtype)?)],
            literals: value,
        })
    }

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
    ) -> Result<(u64, String)> {
        use crate::lua_boundary::ScalarKind;
        use crate::semantic_plan::values::{StaticType, Value as OwnedValue};
        let semantics = self.semantics()?;
        let mut syntax = argument.clone();
        let nullable_target = if syntax.kind == ScalarKind::Nil { syntax.dtype.take() } else { None };
        let cell = self.literal_cell(&syntax, argument.dtype.is_none())?;
        let completed = crate::context::with(|c| c.store.cell_result_required(&cell))?;
        if let OwnedValue::Error(cause) = completed.value { return Err(cause.into()); }
        let StaticType::Literal(dtype) = completed.r#type else { return Err("expected a scalar literal".into()); };
        let mut dtype = dtype.wire_key()?;
        if let Some(target) = nullable_target {
            let target = self.project_type(target)?;
            dtype = crate::sets::with_wire(|wire| wire.combine("union", &target, &dtype))?;
        }
        let view = crate::semantic_plan::presentation::native(
            &cell,
            |id| crate::context::with(|c| Ok((
                c.store.cell_formula(id)?.ok_or("missing literal cell")?,
                c.store.cell_result_required(id)?,
            ))),
            |_, _| Err("a scalar literal needs no binding".into()),
            &mut |node| crate::context::with(|c| c.arena.borrow_mut().intern_typed(node)),
        )?.ok_or("missing scalar literal expression")?;
        let parent = crate::catalog::metric_data(receiver.raw)?;
        let project = if receiver.project == 0 {
            None
        } else {
            Some(project_native_id(receiver.project)?)
        };
        let response = crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":view.expression,"formula":view.formula,
            "metric":{"project_id":project,"shape":"scalar","source":parent.source(),"explicit_returns":true}}),
        )?;
        Ok((integer(&response["id"])?, dtype))
    }
}

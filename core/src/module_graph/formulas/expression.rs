//! Expression restoration, formula results and symbolic arguments.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn complete_expression(
        &mut self,
        site: &crate::lua_boundary::ExpressionSite,
        name: &str,
        formula: CellFormula,
    ) -> Result<()> {
        let cell = match &site.location {
            Some(location) => complete_at(formula, location, Vec::new(), name)?,
            None => complete(formula)?,
        };
        self.values
            .insert(site.reference.clone(), AddressValue::Cell(cell));
        Ok(())
    }
    pub(in crate::module_graph) fn constructor_error(
        &mut self,
        site: &crate::lua_boundary::ExpressionSite,
        name: &str,
        cause: String,
    ) -> Result<()> {
        self.complete_expression(
            site,
            name,
            CellFormula {
                operation: Operation::Error(cause),
                inputs: vec![],
            },
        )
    }
    pub(in crate::module_graph) fn named_input(
        &self,
        key: crate::storage::CellNameKey,
    ) -> Result<CellId> {
        let formula = CellFormula {
            operation: Operation::NamedValue {
                key: key.clone(),
                condition: None,
            },
            inputs: vec![crate::storage::CellInput::Name(key)],
        };
        let formula = cell_evaluator()?.select(
            &formula,
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            crate::storage::CURRENT_CELLS,
        )?;
        complete(formula)
    }
    pub(in crate::module_graph) fn nullable_type_input(&self, input: CellId) -> Result<CellId> {
        let null = type_cell_for(&self.builtin_type("Null")?, &mut complete)?;
        let node = crate::sets::Node::Union { parts: vec![0, 1] };
        complete(CellFormula {
            operation: Operation::Set(cell_operation::SetRecipe::Node(node)),
            inputs: vec![
                crate::storage::CellInput::Cell(input),
                crate::storage::CellInput::Cell(null),
            ],
        })
    }
}

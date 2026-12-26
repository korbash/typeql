//! Expression restoration, formula results and symbolic arguments.
use super::*;
use crate::storage::{CellNameKey, DiagnosticSubject};
impl Graph {
    /// Keep a check without a downstream expression live through ordinary
    /// Names. A later wave can invalidate it without rerunning the owner.
    pub(in crate::module_graph) fn keep_local_check(
        &self,
        cell: CellId,
        location: &DeclarationLocation,
    ) -> Result<()> {
        let store = &crate::context::current().store;
        let origin = store.name_owner(Some(location))?;
        let key = CellNameKey::LocalValidation {
            module: origin.declared_by.clone(),
            site: location.clone(),
            check: cell,
        };
        let check = CellName {
            source: None,
            cell,
            metadata: NameMetadata::new(origin, NameProvenance::LocalValidation(location.clone())),
        };
        store.cell_put_name(&key, &check)?;
        store.cell_publish_error(&cell, &check.metadata, DiagnosticSubject::Name(key))?;
        Ok(())
    }

    pub(in crate::module_graph) fn complete_expression(
        &mut self,
        site: &crate::lua_boundary::ExpressionSite,
        name: &str,
        formula: CellFormula,
    ) -> Result<()> {
        let formula = self.lift_totals(formula)?;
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
        complete(select_declaration(&formula)?.formula)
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

//! Product declarations publish the same owned result as saved reevaluation.
use super::*;
impl Graph {
    /// Decode the Lua call once at the boundary. Saved case formulas contain
    /// only ordered receiver/condition/value/default Cell inputs.
    pub(in crate::module_graph) fn scalar_argument(
        &self,
        argument: &crate::lua_boundary::LuaArgument,
    ) -> Result<CellId> {
        if let Some(reference) = argument.reference() {
            return self.syntax_cell(reference.clone());
        }
        if let Some(dimension) = argument.dimension() {
            return self.syntax_cell(dimension.clone());
        }
        let scalar = argument
            .scalar()
            .ok_or("expected a scalar value or metric expression")?;
        self.literal_cell(scalar, true)
    }
    pub(super) fn case_formula(
        &self,
        receiver: CellId,
        arguments: &[&crate::lua_boundary::LuaArgument],
    ) -> Result<CellFormula> {
        use crate::storage::CellInput::Cell;
        use cell_operation::TableKey::{Index, Name};
        if arguments.len() != 1 {
            return Err("case expects one ordered branch table".into());
        }
        let entries = arguments[0]
            .entries()
            .ok_or("case expects one ordered branch table")?;
        let count = entries.keys().filter(|key| matches!(key, Index(_))).count();
        crate::semantics::option_names(
            entries.keys().filter(|key| !matches!(key, Index(_))),
            &["default"],
            "case",
        )?;
        let null =
            crate::lua_boundary::LuaArgument::Scalar(crate::lua_boundary::ScalarSyntax::null());
        let mut inputs = vec![Cell(receiver)];
        for index in 1..=count {
            let branch = entries
                .get(&Index(index))
                .ok_or("case expects a dense branch array")?;
            let pair = branch
                .entries()
                .ok_or("case branches must be {condition, value} tables")?;
            if pair.keys().any(|key| !matches!(key, Index(1 | 2))) {
                return Err("case branches must be {condition, value} tables".into());
            }
            let condition = pair.get(&Index(1)).ok_or("case branch needs a condition")?;
            inputs.push(Cell(self.scalar_argument(condition)?));
            inputs.push(Cell(
                self.scalar_argument(pair.get(&Index(2)).unwrap_or(&null))?,
            ));
        }
        inputs.push(Cell(self.scalar_argument(
            entries.get(&Name("default".into())).unwrap_or(&null),
        )?));
        Ok(CellFormula {
            operation: Operation::Case,
            inputs,
        })
    }
}

impl Graph {
    pub(super) fn logical_union(
        &mut self,
        site: &crate::lua_boundary::ExpressionSite,
        name: &str,
        alternatives: Vec<crate::lua_boundary::DimensionInput>,
    ) -> Result<()> {
        // A single alternative is that dimension's population.
        if alternatives.is_empty() {
            return Err("tq.one_of expects a non-empty array of dimensions".into());
        }
        let mut inputs = alternatives
            .into_iter()
            .map(|input| self.syntax_cell(input).map(crate::storage::CellInput::Cell))
            .collect::<Result<Vec<_>>>()?;
        inputs.sort_by(|a, b| match (a, b) {
            (crate::storage::CellInput::Cell(a), crate::storage::CellInput::Cell(b)) => a.cmp(b),
            _ => std::cmp::Ordering::Equal,
        });
        inputs.dedup();
        self.complete_expression(
            site,
            name,
            CellFormula {
                operation: Operation::OneOf,
                inputs,
            },
        )
    }
}

//! One completion path for saved cells, wave replacements and temporary
//! overlays. Logical proofs can also re-evaluate a branch on their own.
use crate::{
    semantic_plan::{
        evaluation::{evaluate_cell, Evaluator},
        values::Completed,
    },
    storage::{cell_operation::Operation, CellFormula, CellNameKey, ProjectName, ReadCells},
    CoreError,
};

mod contracts;

pub(crate) fn evaluate(
    logic: &mut Evaluator,
    formula: &CellFormula,
    mut fetch: impl ReadCells,
) -> Result<Completed, CoreError> {
    evaluate_cell(formula, &mut fetch, |cells| match &formula.operation {
        Operation::RowColumn(name) => {
            contracts::row_column(formula, name, logic.evidence().builtins(), cells)
        }
        Operation::NamedValue {
            key: key @ CellNameKey::Project(ProjectName::Writer(_)),
            ..
        } => contracts::writer_name(formula, key, cells),
        Operation::ImplementationWriter(_) => contracts::writer(formula, cells),
        Operation::ImplementationRepresentation { .. } => {
            contracts::representation(formula, logic.evidence(), cells)
        }
        Operation::ImplementationColumn(_)
        | Operation::ImplementationRole { .. }
        | Operation::ImplementationSlot(_)
        | Operation::ImplementationRead(_) => contracts::read(formula, cells),
        Operation::ImplementationChoice => contracts::choice(formula, cells),
        Operation::ImplementationRecovery { .. } => contracts::recovery(formula),
        _ => logic.evaluate_operation(formula, cells),
    })
}

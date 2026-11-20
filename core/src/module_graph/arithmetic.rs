//! Symbolic arithmetic reaches the saved evaluator through the same immutable recipes.
use super::*;
use crate::lua_boundary::{
    ArithmeticOperand, BinaryConstruction, ExpressionSite, UnaryConstruction,
};
use crate::storage::CellInput;

impl Graph {
    pub(super) fn binary(&mut self, syntax: BinaryConstruction) -> Result<()> {
        self.arithmetic(syntax.site, |graph| {
            let mut inputs = Vec::new();
            let mut literals = Vec::new();
            for operand in [syntax.left, syntax.right] {
                match operand {
                    ArithmeticOperand::Reference { reference } => {
                        inputs.push(CellInput::Cell(graph.syntax_cell(reference)?));
                        literals.push(None);
                    }
                    ArithmeticOperand::Scalar(value)
                        if value.dtype.is_some() || value.duration_unit.is_some() =>
                    {
                        let cell = graph.literal_cell(&value, false)?;
                        inputs.push(CellInput::Cell(cell));
                        literals.push(None);
                    }
                    ArithmeticOperand::Scalar(value) => {
                        literals.push(Some(cell_operation::Scalar::from(&value)))
                    }
                    ArithmeticOperand::Dimension { .. } => {
                        return Err("binary operation requires a metric".into())
                    }
                }
            }
            Ok(CellFormula {
                operation: Operation::Binary {
                    operator: syntax.operator,
                    operands: literals.try_into().expect("two binary operands"),
                },
                inputs,
            })
        })
    }

    pub(super) fn unary(&mut self, syntax: UnaryConstruction) -> Result<()> {
        self.arithmetic(syntax.site, |graph| {
            Ok(CellFormula {
                operation: Operation::Unary(syntax.operator),
                inputs: vec![CellInput::Cell(graph.syntax_cell(syntax.value)?)],
            })
        })
    }

    fn arithmetic(
        &mut self,
        site: ExpressionSite,
        build: impl FnOnce(&Self) -> Result<CellFormula>,
    ) -> Result<()> {
        let formula = match build(self) {
            Ok(formula) => formula,
            Err(error) if !error.invalidates_command() => CellFormula {
                operation: Operation::Error(error.to_string()),
                inputs: vec![],
            },
            Err(error) => return Err(error),
        };
        self.complete_expression(&site, "", formula)
    }
}

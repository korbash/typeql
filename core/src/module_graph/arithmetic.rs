//! Symbolic arithmetic reaches the saved evaluator through the same immutable recipes.
use super::*;
use crate::lua_boundary::{BinaryConstruction, ExpressionSite, UnaryConstruction};
use crate::storage::CellInput;

impl Graph {
    pub(super) fn binary(&mut self, syntax: BinaryConstruction) -> Result<()> {
        self.arithmetic(syntax.site, |graph| {
            let mut inputs = Vec::new();
            let mut literals = Vec::new();
            for operand in [syntax.left, syntax.right] {
                match (operand.reference(), operand.dimension(), operand.scalar()) {
                    (_, Some(_), _) => return Err("binary operation requires a metric".into()),
                    (Some(reference), None, _) => {
                        inputs.push(CellInput::Cell(graph.syntax_cell(reference.clone())?));
                        literals.push(None);
                    }
                    (_, _, Some(value)) if value.requires_cell() => {
                        let cell = graph.literal_cell(value, false)?;
                        inputs.push(CellInput::Cell(cell));
                        literals.push(None);
                    }
                    (_, _, Some(value)) => literals.push(Some(value.datum())),
                    _ => return Err("binary operation requires a metric".into()),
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
            let cell = match (
                syntax.value.reference(),
                syntax.value.dimension(),
                syntax.value.scalar(),
            ) {
                (Some(reference), None, _) => graph.syntax_cell(reference.clone())?,
                (_, None, Some(value)) => graph.literal_cell(value, false)?,
                _ => return Err("unary operation requires a metric".into()),
            };
            Ok(CellFormula {
                operation: Operation::Unary(syntax.operator),
                inputs: vec![CellInput::Cell(cell)],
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

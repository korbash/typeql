//! Symbolic arithmetic reaches the saved evaluator through the same immutable recipes.
use super::*;
use crate::lua_boundary::{ArithmeticOperand, BinaryConstruction, ExpressionSite, UnaryConstruction};
use crate::storage::CellInput;

impl Graph {
    pub(super) fn binary(&mut self, syntax: BinaryConstruction, foreign: bool) -> Result<()> {
        self.arithmetic(syntax.site, foreign, |graph| {
            let mut inputs = Vec::new();
            let mut literals = Vec::new();
            for operand in [syntax.left, syntax.right] {
                match operand {
                    ArithmeticOperand::Reference { reference } => {
                        inputs.push(CellInput::Cell(graph.formula_operand(reference)?));
                        literals.push(Value::Null);
                    }
                    ArithmeticOperand::Scalar(value) if value.duration_unit.is_some() => {
                        let semantics = graph.semantics()?;
                        let dtype = text(&semantics["builtins"][value.duration_unit.unwrap()])?;
                        let literal = crate::sets::with_wire(|engine| crate::temporal::duration_value(&engine.dtype(dtype)?, &json!(value.value)))?;
                        let cell = complete(CellFormula { operation:"literal".into(),
                            inputs:vec![CellInput::Cell(graph.type_cell(dtype)?)], literals: json!(literal) })?;
                        inputs.push(CellInput::Cell(cell));
                        literals.push(Value::Null);
                    }
                    ArithmeticOperand::Scalar(value) => literals.push(json!(value)),
                    ArithmeticOperand::Dimension { .. } => return Err("binary operation requires a metric".into()),
                }
            }
            Ok(CellFormula { operation: "binary".into(), inputs, literals: json!({"operator":syntax.operator,"literals":literals}) })
        })
    }

    pub(super) fn unary(&mut self, syntax: UnaryConstruction, foreign: bool) -> Result<()> {
        self.arithmetic(syntax.site, foreign, |graph| Ok(CellFormula {
            operation: "unary".into(),
            inputs: vec![CellInput::Cell(graph.formula_operand(syntax.value)?)],
            literals: json!(syntax.operator),
        }))
    }

    fn arithmetic(&mut self, site: ExpressionSite, foreign: bool, build: impl FnOnce(&Self) -> Result<CellFormula>) -> Result<()> {
        let outcome = if foreign { Err("value belongs to another project".into()) } else { build(self) };
        let formula = match outcome {
            Ok(formula) => formula,
            Err(CoreError::Invalid(cause)) => CellFormula { operation:"error".into(),inputs:vec![],literals:json!(cause) },
            Err(error) => return Err(error),
        };
        let cell = complete_at(formula, &json!(site.location), &Value::Null, None, "")?;
        let view = self.cell_view(&cell, None)?;
        self.cells.insert(view,cell.clone());
        self.values.insert(site.reference.clone(),AddressValue::Handle(view));
        self.projections.insert(view,site.reference.clone());
        if site.raw_result && !matches!(crate::context::with(|c| c.store.cell_result_required(&cell))?.value, crate::semantic_plan::values::Value::Error(_)) {
            self.raw_projection(&site.reference)?;
        }
        Ok(())
    }
}

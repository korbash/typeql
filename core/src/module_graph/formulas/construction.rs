//! Expression constructors, literals and formula declarations.
use super::*;
use crate::storage::CellInput;
impl Graph {
    pub(in crate::module_graph) fn literal_cell(
        &self,
        syntax: &crate::lua_boundary::ScalarSyntax,
        singleton: bool,
    ) -> Result<CellId> {
        use cell_operation::Datum;
        let value = syntax.value.clone().map(Datum::from).unwrap_or_default();
        if let Some(dtype) = &syntax.dtype {
            let dtype = self.syntax_cell(dtype.clone())?;
            return complete(CellFormula {
                operation: Operation::TypedLiteral {
                    value,
                    singleton,
                    duration: false,
                },
                inputs: vec![CellInput::Cell(dtype)],
            });
        }
        let carrier = syntax.kind.builtin();
        let builtin = syntax.duration_unit.as_deref().unwrap_or(carrier);
        let dtype = self.builtin_type(builtin)?;
        if syntax.duration_unit.is_some() {
            return complete(CellFormula {
                operation: Operation::TypedLiteral {
                    value,
                    singleton: false,
                    duration: true,
                },
                inputs: vec![CellInput::Cell(type_cell_for(&dtype, &mut complete)?)],
            });
        }
        let dtype = if singleton && carrier != "Null" {
            dtype.datum_literal(&value)?
        } else {
            dtype
        };
        complete(CellFormula {
            operation: Operation::Literal(value),
            inputs: vec![CellInput::Cell(type_cell_for(&dtype, &mut complete)?)],
        })
    }
}

//! Expression constructors, literals and formula declarations.
use super::*;
use crate::storage::CellInput;
impl Graph {
    pub(in crate::module_graph) fn literal_cell(&self, syntax: &crate::lua_boundary::ScalarSyntax, singleton: bool) -> Result<CellId> {
        if let Some(dtype) = &syntax.dtype {
            let dtype = self.syntax_cell(dtype.clone())?;
            return complete(CellFormula {
                operation: "typed-literal".into(),
                inputs: vec![CellInput::Cell(dtype)],
                literals: json!({"value":syntax.value, "singleton":singleton}),
            });
        }
        let carrier = syntax.kind.builtin();
        let builtin = syntax.duration_unit.as_deref().unwrap_or(carrier);
        let dtype = self.builtin_type(builtin)?;
        let value = syntax.datum();
        if syntax.duration_unit.is_some() {
            return complete(CellFormula {
                operation: "typed-literal".into(),
                inputs: vec![CellInput::Cell(type_cell_for(&dtype, &mut complete)?)],
                literals: json!({"value":value, "duration":true}),
            });
        }
        let dtype = if singleton && carrier != "Null" {
            dtype.literal(&value)?
        } else {
            dtype
        };
        complete(CellFormula {
            operation: "literal".into(),
            inputs: vec![CellInput::Cell(type_cell_for(&dtype, &mut complete)?)],
            literals: value,
        })
    }

}

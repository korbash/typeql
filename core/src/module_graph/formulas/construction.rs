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

}

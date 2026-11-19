//! Expression restoration, formula results and symbolic arguments.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn complete_expression(&mut self, site: &crate::lua_boundary::ExpressionSite, name: &str, formula: CellFormula) -> Result<()> {
        let cell = complete_at(formula, &json!(site.location), &Value::Null, None, name)?;
        self.values.insert(site.reference.clone(), AddressValue::Cell(cell));
        Ok(())
    }
    pub(in crate::module_graph) fn constructor_error(&mut self, site: &crate::lua_boundary::ExpressionSite, name: &str, cause: String) -> Result<()> {
        self.complete_expression(site, name, CellFormula { operation: "error".into(), inputs: vec![], literals: json!(cause) })
    }
    pub(in crate::module_graph) fn named_input(&self,key:crate::storage::CellNameKey)->Result<CellId> {
        let formula=CellFormula{operation:"lookup-read".into(),inputs:vec![crate::storage::CellInput::Name(key.clone())],literals:json!({"lookup":{"binding":key,"method":"value"}})};
        let formula=cell_evaluator()?.select(&formula,|key|crate::context::with(|c|c.store.cell_selector_bindings(key)),|id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing namespace type formula")?,c.store.cell_result_required(id)?))))?;
        complete(formula)
    }
    pub(in crate::module_graph) fn nullable_type_input(&self,input:CellId)->Result<CellId> {
        let null=self.semantics()?["null"].clone();
        let null=type_cell(text(&null)?,&self.named_types)?;
        complete(CellFormula{operation:"set".into(),inputs:vec![crate::storage::CellInput::Cell(input),crate::storage::CellInput::Cell(null)],literals:json!({"key":"","tag":"union","parts":[0,1],"base_union":true})})
    }
}

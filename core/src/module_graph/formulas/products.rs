//! Product declarations publish the same owned result as saved reevaluation.
use super::*;
impl Graph {
    /// Decode the Lua call once at the boundary. Saved case formulas contain
    /// only ordered receiver/condition/value/default Cell inputs.
    pub(super) fn scalar_argument(&self, argument: &crate::lua_boundary::LuaArgument) -> Result<CellId> {
        if let Some(reference) = argument.reference() { return self.formula_operand(reference.clone()); }
        if let Some(dimension) = argument.dimension() { return self.declaration_operand(dimension.clone(), true); }
        let scalar = argument.scalar().ok_or("expected a scalar value or metric expression")?;
        let carrier = scalar.kind.builtin();
        let semantics = self.semantics()?;
        let value = scalar.datum();
        let dtype = if let Some(explicit) = &scalar.dtype {
            self.declaration_operand(explicit.clone(), true)?
        } else {
            let key = text(&semantics["builtins"][carrier])?;
            let key = if carrier == "Null" { key.into() } else {
                crate::context::with_sets(|sets| crate::membership::literal(sets, &value, key))?
            };
            self.type_cell(&key)?
        };
        complete(CellFormula { operation: "literal".into(), inputs: vec![crate::storage::CellInput::Cell(dtype)], literals: value })
    }
    pub(super) fn case_formula(&self, receiver:CellId, arguments:&[&crate::lua_boundary::LuaArgument])->Result<CellFormula> {
        use crate::storage::CellInput::Cell;
        if arguments.len()!=1 {return Err("case expects one ordered branch table".into());}
        let entries=arguments[0].entries().ok_or("case expects one ordered branch table")?;
        let count=entries.keys().filter(|key|key.starts_with("n:")).count();
        if entries.keys().any(|key|key!="s:default" && !key.starts_with("n:")) {return Err("case accepts ordered branches and default only".into());}
        let null=crate::lua_boundary::LuaArgument::Scalar(crate::lua_boundary::ScalarSyntax::null());
        let mut inputs=vec![Cell(receiver)];
        for index in 1..=count {
            let branch=entries.get(&format!("n:{index}")).ok_or("case expects a dense branch array")?;
            let pair=branch.entries().ok_or("case branches must be {condition, value} tables")?;
            if pair.keys().any(|key|!matches!(key.as_str(),"n:1"|"n:2")) {return Err("case branches must be {condition, value} tables".into());}
            let condition=pair.get("n:1").ok_or("case branch needs a condition")?;
            inputs.push(Cell(self.scalar_argument(condition)?));
            inputs.push(Cell(self.scalar_argument(pair.get("n:2").unwrap_or(&null))?));
        }
        inputs.push(Cell(self.scalar_argument(entries.get("s:default").unwrap_or(&null))?));
        Ok(CellFormula {operation:"case".into(),inputs,literals:Value::Null})
    }
}

impl Graph {
    pub(super) fn logical_union(
        &mut self, site: &crate::lua_boundary::ExpressionSite, name: &str, alternatives: Vec<crate::lua_boundary::DimensionInput>,
    ) -> Result<()> {
        if alternatives.len() < 2 { return Err("tq.one_of expects an array of at least two dimensions".into()); }
        let mut inputs = alternatives.into_iter().map(|input| self.formula_operand(input).map(crate::storage::CellInput::Cell)).collect::<Result<Vec<_>>>()?;
        inputs.sort_by(|a,b|match (a,b) {(crate::storage::CellInput::Cell(a),crate::storage::CellInput::Cell(b))=>a.cmp(b),_=>std::cmp::Ordering::Equal});inputs.dedup();
        let cell=complete_at(CellFormula{operation:"one-of".into(),inputs,literals:Value::Null}, &json!(site.location), &Value::Null, None, name)?;
        if let crate::semantic_plan::values::StaticType::Set(dtype)=crate::context::with(|c|c.store.cell_result_required(&cell))?.r#type {
            let key=crate::context::with_sets(|sets|dtype.restore(sets))?;
            self.values.insert(format!("{}:type",site.reference.as_str()),AddressValue::Type(key));
        }
        let facade=self.cell_view(&cell,None)?;
        self.cells.insert(facade,cell);self.values.insert(site.reference.as_str().into(),AddressValue::Handle(facade));
        self.projections.insert(facade,site.reference.as_str().into());Ok(())
    }
}

//! A temporary typed view over immutable formula inputs for the shared analysis.
//! Local indices never escape this call; no Arena or native catalog is entered.
use super::*;
use crate::semantic_plan::inference as kernel;
use std::collections::HashMap;
#[derive(Default)]
struct Provider {
    nodes: Vec<Option<kernel::Node>>,
    aliases: HashMap<usize, usize>,
    types: HashMap<usize, Type>,
    cells: BTreeMap<CellId, usize>,
}
impl kernel::Provider for Provider {
    fn node(&self, id: usize) -> Result<Option<kernel::Node>> {
        Ok(self.nodes.get(id).cloned().flatten())
    }
    fn alias(&self, id: usize) -> Option<usize> {
        self.aliases.get(&id).copied()
    }
    fn dtype(&self, id: usize) -> Option<&Type> {
        self.types.get(&id)
    }
    fn guards(&self, _id: usize) -> kernel::GuardBranches {
        Default::default()
    }
    fn plan(&self, _id: usize) -> Result<Option<kernel::Plan>> {
        Ok(None)
    }
}
impl Provider {
    fn reserve(&mut self) -> usize {
        let id = self.nodes.len();
        self.nodes.push(None);
        id
    }
    fn cell(
        &mut self,
        id: CellId,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<usize> {
        if let Some(id) = self.cells.get(&id) {
            return Ok(*id);
        }
        let index = self.reserve();
        self.cells.insert(id.clone(), index);
        let (formula, value) = fetch(&id)?;
        value.validate_inputs(&formula)?;
        let (expression, dtype) = match (value.value, value.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) => (plan.formula, dtype.result),
            (Value::Literal { expression }, StaticType::Literal(dtype)) => (expression, dtype),
            (Value::Set { .. }, StaticType::Set(dtype)) => {
                // A partial metric application can test the current fact of
                // its receiver dimension in the generated membership guard.
                self.types.insert(index, dtype);
                return Ok(index);
            }
            _ => {
                return Err(crate::CoreError::Internal(
                    "inference input has no scalar result".into(),
                ))
            }
        };
        self.types.insert(index, dtype);
        self.populate(index, expression, fetch)?;
        Ok(index)
    }
    fn expression(
        &mut self,
        expr: ExpressionPlan,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<usize> {
        if let Expr::Input(id) = expr {
            return self.cell(id, fetch);
        }
        let index = self.reserve();
        self.populate(index, expr, fetch)?;
        Ok(index)
    }
    fn populate(
        &mut self,
        index: usize,
        expr: ExpressionPlan,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<()> {
        match expr {
            Expr::Input(id) => {
                let target = self.cell(id, fetch)?;
                self.aliases.insert(index, target);
            }
            // An application already carries its domain-checked declared type.
            // Expanding its function here would erase the receiver restriction.
            Expr::Apply { .. } | Expr::Lookup { .. } | Expr::PairElement { .. } => {}
            Expr::Node(node) => {
                self.nodes[index] = Some(node.try_map_refs(
                    &mut |child| self.expression(child, fetch),
                    &mut |_| Ok(usize::MAX),
                    &mut |_| Ok(()),
                )?);
            }
        }
        Ok(())
    }
}
impl Evaluator {
    pub(super) fn infer_formula(
        &mut self,
        formula: &ExpressionPlan,
        fallback: &Type,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Type> {
        let mut provider = Provider::default();
        let root = provider.expression(formula.clone(), fetch)?;
        provider.types.insert(root, fallback.clone());
        kernel::result(root, &provider, None, &self.owned_builtins)
    }
}

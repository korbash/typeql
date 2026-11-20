//! A temporary typed view over immutable formula inputs for the shared analysis.
//! Local indices never escape this call; the graph uses only these temporary inputs.
use super::*;
use crate::semantic_plan::inference as kernel;
#[derive(Default)]
struct InputGraph {
    inputs: kernel::Inputs,
    cells: BTreeMap<CellId, usize>,
    next: usize,
}
impl InputGraph {
    fn reserve(&mut self) -> usize {
        let id = self.next;
        self.next += 1;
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
            (Value::Metric(plan), StaticType::Metric(dtype)) => (plan.expression, dtype.result),
            (Value::Literal { expression }, StaticType::Literal(dtype)) => (expression, dtype),
            (Value::Set { .. }, StaticType::Set(dtype)) => {
                // A partial metric application can test the current fact of
                // its receiver dimension in the generated membership guard.
                self.inputs.types.insert(index, dtype);
                return Ok(index);
            }
            _ => {
                return Err(crate::CoreError::Internal(
                    "inference input has no scalar result".into(),
                ))
            }
        };
        self.inputs.types.insert(index, dtype);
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
                self.inputs.aliases.insert(index, target);
            }
            // An application already carries its domain-checked declared type.
            // Expanding its function here would erase the receiver restriction.
            Expr::Apply { .. } | Expr::Lookup { .. } | Expr::PairElement { .. } => {}
            Expr::Node(node) => {
                let node = node.try_map_refs(
                    &mut |child| self.expression(child, fetch),
                    &mut |_| Ok(usize::MAX),
                    &mut |_| Ok(()),
                )?;
                self.inputs.nodes.insert(index, node);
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
        let mut graph = InputGraph::default();
        let root = graph.expression(formula.clone(), fetch)?;
        graph.inputs.types.insert(root, fallback.clone());
        kernel::result(root, &graph.inputs, &self.builtins)
    }
}

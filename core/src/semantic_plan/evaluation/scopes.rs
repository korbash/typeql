//! Scope collision checking uses the same Name subscriptions as member reads.
use super::selection::Selection;
use super::*;
use crate::storage::CellNameKey;
impl Evaluator {
    pub(crate) fn scope_context(formula: &CellFormula) -> Option<crate::scope::FileScope> {
        match &formula.operation {
            Operation::Scope(scope) => Some(scope.clone()),
            _ => None,
        }
    }
    pub(crate) fn select_changed(
        &mut self,
        formula: &CellFormula,
        _changed: &std::collections::BTreeSet<CellNameKey>,
        name: impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<CellFormula> {
        if let Operation::Scope(scope) = &formula.operation {
            Ok(self.select_scope(formula, scope, name, fetch)?.formula)
        } else {
            self.select(formula, name, fetch)
        }
    }
    pub(super) fn select_scope(
        &mut self,
        formula: &CellFormula,
        scope: &crate::scope::FileScope,
        mut name: impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Selection> {
        let mut includes = std::collections::BTreeSet::new();
        let (_, mut checked) = crate::scope::visible_names(scope, None, |namespace| {
            let mut views = Vec::new();
            for NameBinding { key, cell, .. } in name(&CellNameKey::NamespaceMembers {
                namespace: namespace.clone(),
            })? {
                if matches!(key, CellNameKey::Include { .. }) {
                    includes.insert(key);
                    if let Some(scope) = Self::scope_context(&fetch(&cell)?.0) {
                        views.extend(scope.imports);
                    }
                }
            }
            Ok((vec![], views))
        })?;
        checked.extend(includes);
        let mut result = formula.clone();
        result.inputs = checked.into_iter().map(CellInput::Name).collect();
        Ok(Selection::empty(result))
    }
}

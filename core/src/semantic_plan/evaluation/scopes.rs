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
    pub(super) fn select_scope(
        &mut self,
        formula: &CellFormula,
        scope: &crate::scope::FileScope,
        mut name: impl ReadNames,
        mut fetch: impl crate::storage::ReadCells,
    ) -> Result<Selection> {
        let mut includes = std::collections::BTreeSet::new();
        let (_, checked) = crate::scope::visible_names(scope, None, |namespace, _| {
            let mut views = Vec::new();
            // Only includes are read here; metrics need not be loaded.
            for NameBinding { key, cell, .. } in name.bindings(&CellNameKey::NamespaceIncludes {
                namespace: namespace.clone(),
            })? {
                if matches!(key, CellNameKey::Include { .. }) {
                    includes.insert(key);
                    if let Some(scope) = Self::scope_context(&fetch.read(&cell)?.0) {
                        views.extend(scope.imports);
                    }
                }
            }
            Ok((vec![], views))
        })?;
        let checked = checked.into_iter()
            .map(|key| match key {
                CellNameKey::NamespaceMembers { namespace } => {
                    CellNameKey::NamespaceIncludes { namespace }
                }
                _ => key,
            })
            .chain(includes);
        let mut result = formula.clone();
        result.inputs = checked.into_iter().map(CellInput::Name).collect();
        Ok(Selection::empty(result))
    }
}

impl Evaluator {
    /// Subscribe one view to its namespace and record the names its options
    /// list that name no metric there. §7.3: options act only on metrics, so
    /// an object-only name is unknown too.
    pub(super) fn select_import_options(
        &self,
        formula: &CellFormula,
        import: &crate::scope::Import,
        mut name: impl ReadNames,
        mut fetch: impl crate::storage::ReadCells,
    ) -> Result<Selection> {
        let scope = crate::scope::FileScope {
            imports: vec![crate::scope::Import {
                namespace: import.namespace.clone(),
                views: vec![],
            }],
        };
        let (visible, checked, _) =
            self.visible_metrics(&scope, None, None, &mut name, &mut fetch)?;
        let mut available = visible
            .into_iter()
            .filter(|(key, _)| {
                matches!(
                    key,
                    CellNameKey::Metric { .. } | CellNameKey::MetricFamily { .. }
                )
            })
            .map(|(_, name)| name)
            .collect::<std::collections::BTreeSet<_>>();
        let mut unknown = Vec::new();
        // Earlier steps were checked at their own creating calls.
        let (newest, earlier) = import.views.split_last().ok_or("empty namespace view")?;
        for view in earlier {
            available = available
                .iter()
                .filter_map(|name| view.name(name))
                .collect();
        }
        if available.iter().any(|metric| newest.name(metric).as_deref() == Some("id")) {
            unknown.push(("reserved".into(), "id".into()));
        }
        let listed = [
            ("only", newest.only.iter().flatten().collect::<Vec<_>>()),
            ("hide", newest.hide.iter().collect()),
            ("rename", newest.rename.keys().collect()),
        ];
        for (option, names) in listed {
            for name in names.into_iter().filter(|name| !available.contains(*name)) {
                unknown.push((option.to_owned(), name.clone()));
            }
        }
        let mut result = formula.clone();
        if let Operation::ImportOptions { unknown: slot, .. } = &mut result.operation {
            *slot = unknown;
        }
        result.inputs = checked.into_iter().map(CellInput::Name).collect();
        Ok(Selection::empty(result))
    }

    pub(super) fn import_options(
        consumer: &str,
        import: &crate::scope::Import,
        unknown: &[(String, String)],
    ) -> Result<Completed> {
        if unknown.iter().any(|(option, _)| option == "reserved") {
            return Err("id is reserved for system identity".into());
        }
        if unknown.is_empty() {
            return Completed::new(
                Value::Scope(crate::scope::FileScope::default()),
                StaticType::Scope,
            );
        }
        Err(unknown
            .iter()
            .map(|(option, name)| {
                format!(
                    "{consumer} option {option}: no metric {name} in namespace {}",
                    import.namespace
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
            .into())
    }
}

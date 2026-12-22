//! Registration is an immutable cell subscribed to a Name family or a view.
use super::*;
use crate::{
    history,
    scope::{FileScope, Import},
    semantic_plan::domains::{Compatibility, Domain},
    storage::CellNameKey,
};

// Publishing a history also exposes its existing branch fields. Carriers of
// one family property are that one function, not additional user
// definitions, however their populations lie relative to one another.
fn same_family_function(
    left: CellId,
    right: CellId,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<bool> {
    let mut functions = history::FamilyFunctions::default();
    let Some(function) = functions.of(left, fetch)? else {
        return Ok(false);
    };
    Ok(functions.of(right, fetch)? == Some(function))
}

impl Evaluator {
    pub(super) fn select_metric_family(
        &mut self,
        formula: &CellFormula,
        key: &CellNameKey,
        mut name: impl ReadNames,
        mut fetch: impl crate::storage::ReadCells,
    ) -> Result<Selection> {
        let mut selected = formula.clone();
        if let CellNameKey::NamespaceMembers { namespace } = key {
            let scope = FileScope {
                imports: vec![Import {
                    namespace: namespace.clone(),
                    views: vec![],
                }],
            };
            let (visible, checked, _) =
                self.visible_metrics(&scope, None, None, &mut name, &mut fetch)?;
            let mut by_name = BTreeMap::<String, Vec<(CellNameKey, CellId)>>::new();
            for (origin, visible_name) in visible {
                if origin.domain().is_none() {
                    continue;
                }
                for binding in name.bindings(&origin)? {
                    by_name
                        .entry(visible_name.clone())
                        .or_default()
                        .push((origin.clone(), binding.cell));
                }
            }
            let mut groups = BTreeMap::new();
            let mut cells = Vec::new();
            for (visible, bindings) in by_name {
                if bindings.len() < 2
                    || !bindings.iter().any(|(origin, _)| {
                        origin.member().is_some_and(|(scope, _)| scope != namespace)
                    })
                {
                    continue;
                }
                let (origins, inputs): (Vec<_>, Vec<_>) = bindings.into_iter().unzip();
                groups.insert(visible, origins);
                cells.extend(inputs.into_iter().map(CellInput::Cell));
            }
            selected.operation = Operation::MetricFamily {
                key: key.clone(),
                groups: Some(groups),
            };
            selected.inputs = cells
                .into_iter()
                .chain(checked.into_iter().map(CellInput::Name))
                .collect();
        } else {
            let bindings = name.validation(key)?;
            let mut cells = bindings
                .into_iter()
                .map(|binding| CellInput::Cell(binding.cell))
                .collect::<Vec<_>>();
            // Two declaration keys can point to the same structural formula
            // after an edit. Both participate in the family check.
            cells.sort();
            selected.inputs = cells
                .into_iter()
                .chain([CellInput::Name(key.clone())])
                .collect();
        }
        Ok(Selection::empty(selected))
    }

    pub(super) fn metric_family(
        &mut self,
        formula: &CellFormula,
        key: &CellNameKey,
        groups: Option<&BTreeMap<String, Vec<CellNameKey>>>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let (namespace, name) = match key {
            CellNameKey::NamespaceMembers { namespace } => (namespace, None),
            CellNameKey::MetricFamily { namespace, name } => (namespace, Some(name.as_str())),
            _ => return Err("expected a metric family subscription".into()),
        };
        let mut cells = formula.inputs.iter().filter_map(|input| {
            if let CellInput::Cell(cell) = input {
                Some(cell)
            } else {
                None
            }
        });
        if let Some(groups) = groups {
            for (name, origins) in groups {
                let count = origins.len();
                self.check_metric_domains(namespace, name, cells.by_ref().take(count), fetch)?;
            }
        } else {
            self.check_metric_domains(
                namespace,
                name.ok_or("missing metric family name")?,
                cells,
                fetch,
            )?;
        }
        Completed::new(Value::Scope(FileScope::default()), StaticType::Scope)
    }

    pub(crate) fn check_metric_domains<'a>(
        &mut self,
        namespace: &crate::storage::NameNamespace,
        name: &str,
        cells: impl Iterator<Item = &'a CellId>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<()> {
        let incompatible = |reason| {
            crate::error::SemanticError::new(
                crate::error::SemanticErrorKind::MetricFamily(name.into()),
                format!("incompatible metric domains {namespace}.{name}: {reason}"),
            )
        };
        let mut domains = Vec::new();
        for cell in cells {
            let vertex = fetch.cell(cell)?;
            let domain =
                Domain::metric_cell(cell, fetch)?.ok_or_else(|| match &vertex.result.value {
                    Value::Error(cause) => cause.clone(),
                    _ => incompatible("compatibility is not proved"),
                })?;
            domains.push((*cell, domain));
        }
        if domains.len() < 2 {
            return Ok(());
        }
        let roots = domains
            .iter()
            .map(|(_, domain)| domain.comparison_root())
            .collect::<Result<Vec<_>>>()?;
        // Keep declaration order so the first error is stable.
        let mut by_root = BTreeMap::<_, Vec<_>>::new();
        let mut unknown = Vec::new();
        for (index, root) in roots.iter().enumerate() {
            if let Some(root) = root {
                by_root.entry(root).or_default().push(index);
            } else {
                unknown.push(index);
            }
        }
        for (index, (left, a)) in domains.iter().enumerate() {
            let mut compatible = Vec::new();
            let indices = if let Some(root) = &roots[index] {
                let same = &by_root[root];
                compatible.extend(
                    same[same.partition_point(|other| *other <= index)..]
                        .iter()
                        .copied(),
                );
                compatible.extend(
                    unknown[unknown.partition_point(|other| *other <= index)..]
                        .iter()
                        .copied(),
                );
                compatible.sort_unstable();
                compatible
            } else {
                (index + 1..domains.len()).collect()
            };
            for other in indices {
                let (right, b) = &domains[other];
                let reason = match a.compatibility(b)? {
                    Compatibility::Compatible => continue,
                    Compatibility::Equal => {
                        return Err(crate::error::SemanticError::new(
                            crate::error::SemanticErrorKind::MetricFamily(name.into()),
                            format!("duplicate export {}.{name}", namespace.diagnostic()),
                        )
                        .into())
                    }
                    _ if same_family_function(*left, *right, fetch)? => continue,
                    Compatibility::Nested => "nested domains are not proved disjoint",
                    Compatibility::Overlap => "overlap without nesting",
                    Compatibility::Unknown => "compatibility is not proved",
                };
                return Err(incompatible(reason).into());
            }
        }
        Ok(())
    }
}

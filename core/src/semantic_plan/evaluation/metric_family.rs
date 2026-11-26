//! Registration is an immutable cell subscribed to a Name family or a view.
use super::*;
use crate::{
    scope::{FileScope, Import},
    semantic_plan::domains::{Compatibility, Domain},
    storage::CellNameKey,
};

impl Evaluator {
    pub(super) fn select_metric_family(
        &mut self,
        formula: &CellFormula,
        key: &CellNameKey,
        mut name: impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Selection> {
        let mut selected = formula.clone();
        if let CellNameKey::NamespaceMembers { namespace } = key {
            let scope = FileScope {
                imports: vec![Import {
                    namespace: namespace.clone(),
                    views: vec![],
                }],
            };
            let (visible, checked) = Self::visible_metrics(&scope, None, &mut name, &mut fetch)?;
            let mut by_name = BTreeMap::<String, Vec<(CellNameKey, CellId)>>::new();
            for (origin, visible_name) in visible {
                if origin.domain().is_none() {
                    continue;
                }
                for binding in name(&origin)? {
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
            let mut cells = name(key)?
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
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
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
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<()> {
        let incompatible = |reason| {
            crate::error::SemanticError::new(
                crate::error::SemanticErrorKind::MetricFamily(name.into()),
                format!("incompatible metric domains {namespace}.{name}: {reason}"),
            )
        };
        let mut domains = Vec::new();
        for cell in cells {
            let (formula, value) = fetch(cell)?;
            let domain =
                Domain::metric(&formula, &value, fetch)?.ok_or_else(|| match value.value {
                    Value::Error(cause) => cause,
                    _ => incompatible("compatibility is not proved"),
                })?;

            domains.push((domain, Domain::declaration_cell(&formula)));
        }
        if domains.len() < 2 {
            return Ok(());
        }
        let mut tested = Vec::with_capacity(domains.len());
        for (mut domain, receiver) in domains {
            if let Some(receiver) = receiver {
                if let Some((_, predicate)) = Self::filter_inputs(receiver, fetch)? {
                    if let Some((subject, _, bound)) = self.static_test(predicate, fetch)? {
                        domain = domain
                            .with_filter_test(crate::recoverability::term(&subject, fetch)?, bound);
                    }
                }
            }
            tested.push(domain);
        }
        for (index, a) in tested.iter().enumerate() {
            for b in &tested[index + 1..] {
                let reason = match a.compatibility(b)? {
                    Compatibility::Compatible => continue,
                    Compatibility::Equal => {
                        return Err(crate::error::SemanticError::new(
                            crate::error::SemanticErrorKind::MetricFamily(name.into()),
                            format!("duplicate export {namespace}.{name}"),
                        )
                        .into())
                    }
                    Compatibility::Overlap => "overlap without nesting",
                    Compatibility::Unknown => "compatibility is not proved",
                };
                return Err(incompatible(reason).into());
            }
        }
        Ok(())
    }
}

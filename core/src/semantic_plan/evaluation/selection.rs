//! Name changes select a new immutable formula before its value is evaluated.
//! Old CellResults never consult the current names table during source walks.
use super::*;
use crate::{
    dimensions::{Declaration, RankMode, Ranking},
    semantic_plan::{domains::Domain, identity::NominalDeclKey},
    storage::CellNameKey,
};
use std::collections::BTreeSet;
/// A rejected selection is part of the exact operation recipe, not an error
/// wrapper or a proof graph. Canonical semantic keys distinguish Missing from
/// Cyclic without a closing Cell edge or mutation of an earlier CellResult.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(crate) struct MetricKey {
    pub namespace: crate::storage::NameNamespace,
    pub name: String,
    pub domain: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
// The record encoder uses this wire name to put the internal tag first.
#[serde(rename = "SelectionCondition", tag = "kind")]
pub(crate) enum SelectionCondition {
    RejectedNameCycle { cycles: Vec<Vec<MetricKey>> },
    RejectedNameConflict { conflicts: Vec<NameConflict> },
    RejectedNameDomain { name: String },
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct NameConflict {
    pub name: String,
    pub bindings: Vec<CellNameKey>,
}
impl SelectionCondition {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::RejectedNameDomain { name } => {
                format!("metric {name} is not applicable to receiver domain")
            }
            Self::RejectedNameConflict { conflicts } => format!(
                "ambiguous metric {}",
                conflicts
                    .iter()
                    .map(|conflict| conflict.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::RejectedNameCycle { cycles } => format!(
                "cyclic metric names: {}",
                cycles
                    .iter()
                    .map(|cycle| cycle
                        .iter()
                        .map(|key| format!("{}.{}", key.namespace, key.name))
                        .collect::<Vec<_>>()
                        .join(" -> "))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        }
    }
    pub(crate) fn metrics(&self) -> std::collections::BTreeSet<MetricKey> {
        match self {
            Self::RejectedNameCycle { cycles } => cycles.iter().flatten().cloned().collect(),
            Self::RejectedNameConflict { .. } | Self::RejectedNameDomain { .. } => {
                Default::default()
            }
        }
    }
}
/// Transient selector output shared by execution, presentation and LSP.
/// The response/descriptor rows are not persisted or used as an origin index.
pub(crate) struct Selection {
    pub formula: CellFormula,
    pub names: Vec<(CellNameKey, CellId)>,
    pub response: Ranking,
    pub candidates: Vec<(Option<CellNameKey>, CellId)>,
}
impl Selection {
    pub(super) fn empty(formula: CellFormula) -> Self {
        Self {
            formula,
            names: vec![],
            response: Ranking::Lookup(Default::default()),
            candidates: vec![],
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct NameBinding {
    pub key: CellNameKey,
    pub cell: CellId,
    pub source: Option<CellNameKey>,
}
#[cfg(test)]
impl From<(CellNameKey, CellId)> for NameBinding {
    fn from((key, cell): (CellNameKey, CellId)) -> Self {
        Self {
            key,
            cell,
            source: None,
        }
    }
}
/// Exact lookups and their indexed ranges must refer to the same revision.
/// Epochs allow one evaluator to reuse cycle checks as a draft changes.
pub(crate) trait ReadNames {
    fn bindings(&mut self, key: &CellNameKey) -> Result<Vec<NameBinding>>;
    fn nominal(
        &mut self,
        key: &CellNameKey,
        roots: &[NominalDeclKey],
    ) -> Result<(Vec<NameBinding>, bool)>;
    fn validation(&mut self, key: &CellNameKey) -> Result<Vec<NameBinding>>;
    fn cycle_epoch(&self) -> Option<u64>;
    fn watch_cycle_name(&self, key: &CellNameKey) -> u64;
}

#[cfg(test)]
impl<F: FnMut(&CellNameKey) -> Result<Vec<NameBinding>>> ReadNames for F {
    fn bindings(&mut self, key: &CellNameKey) -> Result<Vec<NameBinding>> {
        self(key)
    }

    fn nominal(
        &mut self,
        key: &CellNameKey,
        _: &[NominalDeclKey],
    ) -> Result<(Vec<NameBinding>, bool)> {
        Ok((self(key)?, false))
    }

    fn validation(&mut self, key: &CellNameKey) -> Result<Vec<NameBinding>> {
        self(key)
    }

    fn cycle_epoch(&self) -> Option<u64> {
        None
    }

    fn watch_cycle_name(&self, _: &CellNameKey) -> u64 {
        unreachable!("fixture names have no revision")
    }
}

impl Evaluator {
    /// During construction a provider may not have supplied the receiver yet.
    /// A declaration on that receiver is already published under its symbolic
    /// address. Resolve the spelling through the same views as an ordinary
    /// member, without ranking domains or accepting an inherited declaration.
    pub(crate) fn pending_metric_declaration(
        &self,
        member: &CellFormula,
        names: &mut dyn ReadNames,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<CellNameKey>> {
        let Operation::Member(access) = &member.operation else {
            return Ok(None);
        };
        let (Some(wanted), [CellInput::Cell(receiver), CellInput::Cell(scope), ..]) =
            (access.name.as_deref(), member.inputs.as_slice())
        else {
            return Ok(None);
        };
        let Some(scope) = Self::scope_context(&fetch.read(scope)?.0) else {
            return Ok(None);
        };
        let (visible, _, _) = self.visible_metrics(&scope, Some(wanted), None, names, fetch)?;
        let mut exact = visible.into_iter().filter_map(|(key, name)| {
            (name == wanted && key.domain() == Some(receiver)).then_some(key)
        });
        Ok(match (exact.next(), exact.next()) {
            (one, None) => one,
            _ => None,
        })
    }

    pub(super) fn visible_metrics(
        &self,
        scope: &crate::scope::FileScope,
        wanted: Option<&str>,
        root: Option<&[NominalDeclKey]>,
        name: &mut dyn ReadNames,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<(BTreeSet<(CellNameKey, String)>, BTreeSet<CellNameKey>, bool)> {
        let mut other_domain = false;
        let mut read = |key: &CellNameKey| match root {
            Some(root) => {
                let (bindings, omitted) = name.nominal(key, root)?;
                other_domain |= omitted;
                Ok(bindings)
            }
            None => name.bindings(key),
        };
        let (visible, checked) =
            crate::scope::visible_names(scope, wanted, |namespace, originals| {
                let mut members = Vec::new();
                let mut includes = Vec::new();
                // Exact object bindings are fetched by key after applying the
                // view. Only includes and the requested metric families need ranges.
                let mut bindings = match originals {
                    None => read(&CellNameKey::NamespaceMembers {
                        namespace: namespace.clone(),
                    })?,
                    Some(_) => read(&CellNameKey::NamespaceIncludes {
                        namespace: namespace.clone(),
                    })?,
                };
                for original in originals.into_iter().flatten() {
                    bindings.extend(read(&CellNameKey::MetricFamily {
                        namespace: namespace.clone(),
                        name: original.clone(),
                    })?);
                }
                for NameBinding { key, cell, .. } in bindings {
                    if matches!(key, CellNameKey::Include { .. }) {
                        if let Value::Scope(scope) = fetch.read(&cell)?.1.value {
                            includes.extend(scope.imports);
                        }
                    } else if key.member().is_some() {
                        members.push(key);
                    }
                }
                Ok((members, includes))
            })?;
        Ok((visible, checked, other_domain))
    }

    #[cfg(test)]
    pub(crate) fn select<N: Into<NameBinding>>(
        &mut self,
        formula: &CellFormula,
        mut name: impl FnMut(&CellNameKey) -> Result<Vec<N>>,
        fetch: impl crate::storage::ReadCells,
    ) -> Result<CellFormula> {
        Ok(self
            .select_with_names(
                formula,
                |key| name(key).map(|bindings| bindings.into_iter().map(Into::into).collect()),
                fetch,
            )?
            .0)
    }
    /// The selected binding keys are transient execution context, not identity
    /// or a persisted provenance index. Distinct Names can share a CSE CellId.
    #[cfg(test)]
    pub(crate) fn select_with_names(
        &mut self,
        formula: &CellFormula,
        name: impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        fetch: impl crate::storage::ReadCells,
    ) -> Result<(CellFormula, Vec<(CellNameKey, CellId)>)> {
        let decision = self.select_decision(formula, name, fetch)?;
        Ok((decision.formula, decision.names))
    }
    pub(crate) fn select_decision(
        &mut self,
        formula: &CellFormula,
        name: impl ReadNames,
        fetch: impl crate::storage::ReadCells,
    ) -> Result<Selection> {
        self.select_in_scope(formula, None, name, fetch)
    }

    /// A qualified display supplies its literal view for this lookup only.
    /// Saved declarations still carry a scope input and name subscriptions.
    pub(crate) fn select_in_scope(
        &mut self,
        formula: &CellFormula,
        display: Option<&crate::scope::FileScope>,
        mut name: impl ReadNames,
        mut fetch: impl crate::storage::ReadCells,
    ) -> Result<Selection> {
        if let Operation::MetricFamily { key, .. } = &formula.operation {
            return self.select_metric_family(formula, key, name, fetch);
        }
        if let Operation::Scope(scope) = &formula.operation {
            return self.select_scope(formula, scope, name, fetch);
        }
        if let Operation::ImportOptions { import, .. } = &formula.operation {
            return self.select_import_options(formula, import, name, fetch);
        }
        let mut base = formula.clone();
        if let (Operation::Current, Some(CellInput::Cell(receiver))) =
            (&base.operation, base.inputs.first())
        {
            base = crate::history::current(*receiver, &mut fetch)?;
        }
        if let Operation::SourceField { key, .. } = &mut base.operation {
            if let Some(CellInput::Cell(domain)) = base.inputs.first() {
                if let Some(domain) = Domain::dimension_cell(domain, &mut fetch)? {
                    key.domain = domain.key()?;
                }
            }
        }
        if let Operation::Member(member) = &mut base.operation {
            if member.projection && member.scope.is_none() {
                return Ok(Selection::empty(base));
            }
            member.projection = false;
            member.path = None;
        }
        if base.operation.is_lookup() {
            base.operation.set_condition(None);
        }
        let mut decision = self.select_candidates(
            &base,
            display,
            &mut name,
            &mut fetch as &mut dyn crate::storage::ReadCells,
        )?;
        if decision.formula.operation.condition().is_some() {
            return Ok(decision);
        }
        let selected = &mut decision.formula;
        if let Some(condition) =
            self.name_cycle_condition(&decision.names, &mut name, &mut fetch)?
        {
            let mut proven_keys = BTreeSet::new();
            for (key, cell) in &decision.names {
                if key.domain().is_some() && Domain::metric_cell(cell, &mut fetch)?.is_some() {
                    proven_keys.insert(key.clone());
                }
            }
            let receiver = (!matches!(selected.operation, Operation::NamedValue { .. }))
                .then(|| {
                    selected.inputs.iter().find_map(|input| {
                        if let CellInput::Cell(cell) = input {
                            Some(cell.clone())
                        } else {
                            None
                        }
                    })
                })
                .flatten();
            let mut inputs = Vec::new();
            for input in &selected.inputs {
                match input {
                    CellInput::Name(key @ CellNameKey::Metric { namespace, name, .. })
                        if !proven_keys.contains(key)
                            && selected.inputs.contains(&CellInput::Name(CellNameKey::MetricFamily {
                                namespace: namespace.clone(),
                                name: name.clone(),
                            })) =>
                    {
                        // The family wakes this rejected read on every rekey.
                        // The exact provisional address can change while its
                        // domain is still failing with this same cycle.
                    }
                    CellInput::Name(_) => inputs.push(input.clone()),
                    CellInput::Cell(cell) => {
                        if Some(cell) == receiver.as_ref()
                            || Self::scope_context(&fetch.read(cell)?.0).is_some()
                        {
                            inputs.push(input.clone());
                        }
                    }
                }
            }
            selected.inputs = inputs;
            selected.operation.set_condition(Some(condition));
            decision.names.clear();
        }
        Ok(decision)
    }
    /// A failed expression retains its declared function domain. This shared
    /// typed-input rule is also used for candidate diagnostics; it grants no
    /// origin to aliases or to arbitrary structural literals.
    pub(super) fn metric_shape(
        &mut self,
        cell: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<MetricType>> {
        Self::recover_metric_shape(cell, fetch, &mut self.failed_metric_shapes)
    }

    pub(crate) fn recover_metric_shape(
        cell: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
        cache: &mut BTreeMap<CellId, Option<MetricType>>,
    ) -> Result<Option<MetricType>> {
        fn walk(
            cell: &CellId,
            fetch: &mut dyn crate::storage::ReadCells,
            cache: &mut BTreeMap<CellId, Option<MetricType>>,
        ) -> Result<Option<MetricType>> {
            if let Some(shape) = cache.get(cell) {
                return Ok(shape.clone());
            }
            let stored = fetch.cell(cell)?;
            match &stored.result.r#type {
                StaticType::Metric(dtype) => return Ok(Some(dtype.clone())),
                StaticType::Error => {}
                _ => return Ok(None),
            }
            // Failed formulas form an immutable DAG too. Lookup and cycle
            // checking can both encounter the same failed branch many times.
            crate::interrupt::check()?;
            let inputs = stored.formula
                .inputs
                .iter()
                .filter_map(|input| {
                    if let CellInput::Cell(cell) = input {
                        Some(cell)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let domain = match stored.formula.operation {
                Operation::Formula { .. }
                | Operation::LiftLiteral
                | Operation::SourceField { .. } => match inputs.first() {
                    Some(cell) => match fetch.read(cell)?.1.r#type {
                        StaticType::Set(dtype) => Some(dtype),
                        _ => None,
                    },
                    None => None,
                },
                Operation::Member(_)
                | Operation::PiecewiseMember(_)
                | Operation::Interface(_)
                | Operation::NamedValue { .. } => match inputs.first() {
                    Some(cell) => match fetch.read(cell)?.1.r#type {
                        StaticType::Set(dtype) => Some(dtype),
                        StaticType::Metric(dtype) => Some(dtype.domain),
                        _ => walk(cell, fetch, cache)?.map(|dtype| dtype.domain),
                    },
                    None => None,
                },
                Operation::Binary { .. } | Operation::Unary(_) | Operation::Call { .. } => {
                    let mut domain = None;
                    for cell in inputs {
                        if let Some(dtype) = walk(cell, fetch, cache)? {
                            domain = Some(dtype.domain);
                            break;
                        }
                        if let StaticType::Set(dtype) = fetch.read(cell)?.1.r#type {
                            domain = Some(dtype);
                            break;
                        }
                    }
                    domain
                }
                _ => None,
            };
            let shape = domain.map(|domain| MetricType {
                domain,
                result: Type::Absent,
            });
            cache.insert(*cell, shape.clone());
            Ok(shape)
        }
        walk(cell, fetch, cache)
    }
    // Publication of an identity application is an alias of that function.
    // Keep its own Cell dependency for reselection; only candidate dedup uses
    // the original object's immutable identity.
    fn metric_identity(
        &mut self,
        cell: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<CellId> {
        let mut current = cell.clone();
        let mut seen = std::collections::BTreeSet::new();
        while seen.insert(current.clone()) {
            let (formula, _) = fetch.read(&current)?;
            if !matches!(formula.operation, Operation::Formula { .. }) {
                break;
            }
            let cells = formula
                .inputs
                .iter()
                .filter_map(|input| {
                    if let CellInput::Cell(cell) = input {
                        Some(cell)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            let [domain, body, ..] = cells.as_slice() else {
                break;
            };
            let (body, _) = fetch.read(body)?;
            if !matches!(body.operation, Operation::Member(ref member) if member.direct_application())
                || body.inputs.first() != Some(&CellInput::Cell((*domain).clone()))
            {
                break;
            }
            let Some(CellInput::Cell(selected)) = body.inputs.get(1) else {
                break;
            };
            let (Some(alias_domain), Some(selected_domain)) = (
                Domain::metric_cell(&current, fetch)?,
                Domain::metric_cell(selected, fetch)?,
            ) else {
                break;
            };
            if !alias_domain.equivalent(&selected_domain)? {
                break;
            }
            current = selected.clone();
        }
        Ok(current)
    }

    /// The address a prepared field has on its local dimension. Publishing a
    /// union or a history checks the destination of its fields, and the
    /// published field is declared on that check: still the same function.
    fn unpublished(cell: CellId, fetch: &mut dyn crate::storage::ReadCells) -> Result<CellId> {
        let cell = fetch.cell(&cell)?.resolved.get().copied().unwrap_or(cell);
        let mut formula = fetch.read(&cell)?.0;
        if !matches!(formula.operation, Operation::Formula { .. }) {
            return Ok(cell);
        }
        let Some(CellInput::Cell(domain)) = formula.inputs.first() else {
            return Ok(cell);
        };
        let check = fetch.read(domain)?.0;
        let (Operation::CheckFieldDestination { .. }, Some(local)) =
            (&check.operation, check.inputs.first())
        else {
            return Ok(cell);
        };
        formula.inputs[0] = local.clone();
        formula.id()
    }

    /// The definitions a union field was selected from, directly or through
    /// nested unions. The field is the name read on its own domain, so on the
    /// facts they share it is the same function as each of them.
    fn restated(
        cell: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<BTreeSet<CellId>> {
        let mut restated = BTreeSet::new();
        let mut pending = vec![*cell];
        while let Some(cell) = pending.pop() {
            crate::interrupt::check()?;
            let formula = fetch.read(&cell)?.0;
            if !matches!(formula.operation, Operation::Formula { .. }) {
                continue;
            }
            let [CellInput::Cell(domain), CellInput::Cell(body)] = formula.inputs.as_slice() else {
                continue;
            };
            let union = crate::history::unwrapped(*domain, fetch)?;
            if !matches!(
                fetch.read(&union)?.0.operation,
                Operation::OneOf | Operation::History
            ) {
                continue;
            }
            let body = fetch.read(body)?.0;
            let (Operation::Member(read) | Operation::PiecewiseMember(read)) = &body.operation
            else {
                continue;
            };
            if read.path.as_ref().is_some_and(|path| !path.is_empty())
                || read.condition.is_some()
                || !matches!(body.inputs.first(), Some(CellInput::Cell(read))
                    if fetch.current(read) == fetch.current(&union))
            {
                continue;
            }
            for input in &body.inputs[1..] {
                let CellInput::Cell(selected) = input else {
                    continue;
                };
                let selected = fetch.current(selected);
                if Self::scope_context(&fetch.read(&selected)?.0).is_none()
                    && restated.insert(selected)
                {
                    pending.push(selected);
                }
            }
        }
        Ok(restated)
    }

    /// The branches a `one_of` declares pairwise disjoint, nested unions
    /// flattened. The claim is about facts, so it holds on every subset of the
    /// union and on every value declared to belong to it, whatever its name.
    fn declared_branches(
        receiver: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Vec<Domain>> {
        let Some(union) = Self::claimed_union(*receiver, fetch)? else {
            return Ok(Vec::new());
        };
        let mut branches = Vec::new();
        let mut pending = union.inputs;
        while let Some(input) = pending.pop() {
            crate::interrupt::check()?;
            let CellInput::Cell(branch) = input else {
                continue;
            };
            let dimension = crate::history::unwrapped(branch, fetch)?;
            let (formula, _) = fetch.read(&dimension)?;
            if matches!(formula.operation, Operation::OneOf) {
                pending.extend(formula.inputs);
                continue;
            }
            // Without a domain of some branch there is no claim.
            match Domain::dimension_cell(&dimension, fetch)? {
                Some(domain) => branches.push(domain),
                None => return Ok(Vec::new()),
            }
        }
        Ok(branches)
    }

    /// The `one_of` that holds every fact of a dimension or every non-null
    /// value of a metric.
    fn claimed_union(
        receiver: CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<CellFormula>> {
        use crate::lua_boundary::SetOperator;
        let mut pending = vec![receiver];
        let mut seen = BTreeSet::new();
        while let Some(cell) = pending.pop() {
            crate::interrupt::check()?;
            let cell = crate::history::unwrapped(cell, fetch)?;
            if !seen.insert(cell) {
                continue;
            }
            let (formula, _) = fetch.read(&cell)?;
            let cells = formula
                .inputs
                .iter()
                .filter_map(|input| match input {
                    CellInput::Cell(cell) => Some(*cell),
                    CellInput::Name(_) => None,
                })
                .collect::<Vec<_>>();
            match &formula.operation {
                Operation::OneOf => return Ok(Some(formula)),
                // The value of the selected function, of a formula body, of a
                // declared field and of a function applied elsewhere.
                Operation::Member(member) if !member.projection => {
                    pending.extend(cells.get(1).copied());
                }
                Operation::Formula { .. } | Operation::SourceField { .. } => {
                    pending.extend(cells.get(1).copied());
                }
                Operation::Refine(_)
                | Operation::Call {
                    method: Method::Filter | Method::At | Method::First,
                    ..
                } => pending.extend(cells.first().copied()),
                Operation::SetExpression {
                    operator: SetOperator::Intersection,
                    ..
                } => pending.extend(cells),
                // `T | nil` has the non-null values of `T`.
                Operation::SetExpression {
                    operator: SetOperator::PublicUnion,
                    ..
                } => {
                    let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
                    let mut values = Vec::new();
                    for part in cells {
                        if !matches!(&fetch.read(&part)?.1.r#type, StaticType::Set(dtype) if *dtype == null)
                        {
                            values.push(part);
                        }
                    }
                    if values.len() == 1 {
                        pending.append(&mut values);
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }

    fn projection_uses_prepared_fields(
        mut formula: CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<bool> {
        while matches!(
            formula.operation,
            Operation::NamedValue { .. } | Operation::PreparedFields(_)
        ) {
            let Some(CellInput::Cell(parent)) = formula.inputs.first() else {
                return Ok(false);
            };
            formula = fetch.read(parent)?.0;
        }
        Ok(matches!(
            formula.operation,
            Operation::SetExpression {
                operator: crate::lua_boundary::SetOperator::NamedProduct,
                ..
            }
        ))
    }

    /// The key of a fact of one of `roots`, read by branches. A declared root
    /// publishes its key under a Name. A history family has none: `history`
    /// gives the stable key projection of each family among the roots.
    pub(crate) fn base_key_selection(
        receiver: CellId,
        roots: &[NominalDeclKey],
        history: &BTreeMap<NominalDeclKey, CellId>,
        names: &mut dyn ReadNames,
    ) -> Result<Selection> {
        let mut inputs = vec![CellInput::Cell(receiver)];
        let mut addresses = Vec::new();
        let mut selected = Vec::new();
        for root in roots {
            if let Some(field) = history.get(root) {
                inputs.push(CellInput::Cell(*field));
                continue;
            }
            if crate::history::key_family(root).is_some() {
                continue;
            }
            let key = CellNameKey::base_key(root)?;
            let bindings = names.bindings(&key)?;
            if let [field] = bindings.as_slice() {
                inputs.push(CellInput::Cell(field.cell));
                selected.push((key.clone(), field.cell));
            }
            addresses.push(CellInput::Name(key));
        }
        let complete = inputs.len() == roots.len() + 1;
        if !complete {
            inputs.truncate(1);
        }
        inputs.extend(addresses);
        let member = cell_operation::Member {
            name: Some(crate::semantic_plan::identity::BASE_KEY_FIELD.into()),
            path: Some(Vec::new()),
            ..Default::default()
        };
        let operation = if roots.len() == 1 || !complete {
            Operation::Member(member)
        } else {
            Operation::PiecewiseMember(member)
        };
        let mut selection = Selection::empty(CellFormula { operation, inputs });
        selection.names = selected;
        Ok(selection)
    }

    /// Whether the cell is computed from the read of `member` on `receiver`.
    fn computed_from_read(
        cell: &CellId,
        receiver: &CellId,
        member: &cell_operation::Member,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<bool> {
        let mut pending = vec![*cell];
        let mut seen = BTreeSet::new();
        while let Some(cell) = pending.pop() {
            if !seen.insert(cell) {
                continue;
            }
            crate::interrupt::check()?;
            let formula = fetch.read(&cell)?.0;
            if let Operation::Member(read) | Operation::PiecewiseMember(read) = &formula.operation {
                if read.name == member.name
                    && read.scope == member.scope
                    && crate::semantic_plan::subject::member_receiver(&formula)
                        .is_some_and(|read| fetch.current(read) == fetch.current(receiver))
                {
                    return Ok(true);
                }
            }
            pending.extend(formula.inputs.into_iter().filter_map(|input| match input {
                CellInput::Cell(cell) => Some(cell),
                CellInput::Name(_) => None,
            }));
        }
        Ok(false)
    }
    pub(super) fn select_candidates(
        &mut self,
        formula: &CellFormula,
        display: Option<&crate::scope::FileScope>,
        name: &mut dyn ReadNames,
        mut fetch: impl crate::storage::ReadCells,
    ) -> Result<Selection> {
        // Root keys are addressed separately from the visible metric namespace.
        // Re-select their exact Names on a changed receiver or key declaration.
        if matches!(&formula.operation, Operation::Member(member) | Operation::PiecewiseMember(member)
            if member.scope.is_none() && matches!(member.name.as_deref(), Some("@key" | "@key[1]" | "@key.whole")))
        {
            if let Some(CellInput::Cell(receiver)) = formula.inputs.first() {
                let (_, fact) = fetch.read(receiver)?;
                if let Ok(dtype) = super::declarations::set_type(&fact) {
                    let clean = dtype.without_null(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))?;
                    if let Some(roots) = clean.nominal_roots() {
                        // The projection of a family exists once its key was
                        // read. A missing one is rebuilt with the read itself.
                        let mut history = BTreeMap::new();
                        for (root, field) in
                            crate::history::family_keys(*receiver, &clean, &roots, &mut fetch)?
                        {
                            let field = field.id()?;
                            if fetch.cell(&field).is_ok() {
                                history.insert(root, field);
                            }
                        }
                        let mut selection =
                            Self::base_key_selection(*receiver, &roots, &history, name)?;
                        if let (Operation::Member(old) | Operation::PiecewiseMember(old),
                                Operation::Member(next) | Operation::PiecewiseMember(next)) =
                            (&formula.operation, &mut selection.formula.operation) {
                            next.name.clone_from(&old.name);
                        }
                        return Ok(selection);
                    }
                }
            }
        }
        // A save can add or withdraw a branch. Re-run the ordinary lookup,
        // including its name subscriptions, regardless of the previous arity.
        let mut lookup;
        let formula = if let Operation::PiecewiseMember(member) = &formula.operation {
            if member.scope.is_none() {
                return Ok(Selection::empty(formula.clone()));
            }
            lookup = formula.clone();
            lookup.operation = Operation::Member(member.clone());
            &lookup
        } else {
            formula
        };
        if let Operation::NamedValue { key, .. } = &formula.operation {
            let unique = name.bindings(key)?
                .into_iter()
                .map(|binding| binding.cell)
                .collect::<BTreeSet<_>>();
            let mut result = formula.clone();
            result.inputs = unique
                .iter()
                .cloned()
                .map(CellInput::Cell)
                .chain(std::iter::once(CellInput::Name(key.clone())))
                .chain(key.registration_group().map(CellInput::Name))
                .collect();
            if unique.len() > 1 {
                result
                    .operation
                    .set_condition(Some(SelectionCondition::RejectedNameConflict {
                        conflicts: vec![NameConflict {
                            name: key
                                .member()
                                .map_or_else(|| key.to_string(), |(_, name)| name.into()),
                            bindings: vec![key.clone()],
                        }],
                    }));
            }
            let mut decision = Selection::empty(result);
            decision.names = unique.into_iter().map(|cell| (key.clone(), cell)).collect();
            return Ok(decision);
        }
        let (mode, wanted, access) = match &formula.operation {
            Operation::Member(member) => (
                RankMode::Resolve,
                member.name.as_deref(),
                member.scope.as_ref(),
            ),
            Operation::Interface(interface) => (
                if interface.name.is_some() {
                    RankMode::Resolve
                } else {
                    RankMode::Interface
                },
                interface.name.as_deref(),
                Some(&interface.scope),
            ),
            _ => return Ok(Selection::empty(formula.clone())),
        };
        let receiver = crate::semantic_plan::subject::member_receiver(formula)
            .ok_or("member has no receiver")?;
        // A system identity never participates in namespace ranking. Retain
        // the operand alone, so scope changes cannot redirect this operation.
        if wanted == Some("id") && matches!(&formula.operation, Operation::Member(member) if member.scope.is_some()) {
            return Ok(Selection::empty(CellFormula {
                operation: Operation::Call { method: Method::Id, arguments: vec![] },
                inputs: vec![CellInput::Cell(*receiver)],
            }));
        }
        let (receiver_formula, value) = fetch.read(receiver)?;
        if matches!(value.value, Value::Error(_)) {
            let Some(access) = access else {
                return Ok(Selection::empty(formula.clone()));
            };
            // A failed receiver selects no metrics. Keep only the receiver
            // and its scope so warm invalidation gives the cold-build recipe.
            let mut failed = formula.clone();
            if let Operation::Interface(interface) = &mut failed.operation {
                interface.members.clear();
                interface.paths.clear();
            }
            failed.inputs = vec![CellInput::Cell(*receiver)];
            let mut scope = None;
            if !access.qualified {
                scope = name.bindings(&access.key)?
                    .into_iter()
                    .next()
                    .map(|binding| binding.cell);
            }
            if scope.is_none() {
                for input in formula.inputs.iter().skip(1) {
                    if let CellInput::Cell(cell) = input {
                        if Self::scope_context(&fetch.read(cell)?.0).is_some() {
                            scope = Some(*cell);
                            break;
                        }
                    }
                }
            }
            failed.inputs.extend(scope.into_iter().map(CellInput::Cell));
            if !access.qualified {
                failed.inputs.push(CellInput::Name(access.key.clone()));
            }
            return Ok(Selection::empty(failed));
        }
        let dtype = match &value.r#type {
            StaticType::Set(dtype) => dtype,
            StaticType::Metric(dtype) => &dtype.result,
            _ => return Err("member has no receiver type".into()),
        };
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let nonnull = dtype.without_null(&null)?;
        let exact_receiver = match Domain::receiver_cell(receiver, &mut fetch)? {
            Some(domain) => domain.nonnull(nonnull),
            None => Domain::typed(nonnull),
        };
        // Named product and image dimensions expose their role declarations
        // through normal selection. Tuple values remain structural.
        let prepared_roles = matches!(&value.r#type, StaticType::Set(Type::Set(node))
            if matches!(node.as_ref(), crate::sets::Node::Product { fields, .. } if !fields.is_empty()))
            && Self::projection_uses_prepared_fields(receiver_formula.clone(), &mut fetch)?;
        let structural = if matches!(formula.operation, Operation::Member(_))
            // A reference to an image is a tuple. Only the image itself, as a
            // set of facts, declares its roles as fields.
            && !(matches!(value.r#type, StaticType::Set(_)) && exact_receiver.is_image())
            && !prepared_roles
        {
            wanted
                .map(|name| dtype.role_projection(name, &null))
                .transpose()?
                .flatten()
        } else {
            None
        };
        let named_component = structural.as_ref().is_some_and(|projection| {
            projection
                .alternatives
                .iter()
                .any(|alternative| !alternative.roles.is_empty())
        });
        if structural.is_some() && named_component {
            let mut result = formula.clone();
            result.inputs = vec![CellInput::Cell(receiver.clone())];
            if let Operation::Member(member) = &mut result.operation {
                member.projection = true;
            }
            return Ok(Selection::empty(result));
        }
        // A member without a file scope is an implementation read of a fixed
        // stored column (recovery derivation): there is nothing to select.
        let Some(access) = access else {
            return Ok(Selection::empty(formula.clone()));
        };
        let scope_key = &access.key;
        let mut scope = crate::scope::FileScope::default();
        let mut scope_cell = None;
        for NameBinding { cell, .. } in if access.qualified {
            vec![]
        } else {
            name.bindings(scope_key)?
        } {
            if let Some(context) = Self::scope_context(&fetch.read(&cell)?.0) {
                scope = context;
                scope_cell = Some(cell);
                break;
            }
        }
        if scope_cell.is_none() && display.is_none() {
            for input in &formula.inputs {
                if let CellInput::Cell(cell) = input {
                    if let Some(context) = Self::scope_context(&fetch.read(cell)?.0) {
                        scope = context;
                        scope_cell = Some(cell.clone());
                        break;
                    }
                }
            }
        }
        let roots = exact_receiver.nominal_roots();
        let (visible, mut checked, other_domain) =
            self.visible_metrics(display.unwrap_or(&scope), wanted, roots.as_deref(), name, &mut fetch)?;
        if !access.qualified {
            checked.insert(scope_key.clone());
        }
        let mut expanded = BTreeSet::new();
        for (key, visible) in visible {
            if wanted.is_some_and(|wanted| visible != wanted) {
                continue;
            }
            let Some((namespace, name)) = key.member() else {
                continue;
            };
            checked.insert(CellNameKey::MetricFamily {
                namespace: namespace.clone(),
                name: name.into(),
            });
            checked.insert(key.clone());
            expanded.insert((key, visible));
        }
        let mut declarations = Vec::new();
        let mut families = crate::history::FamilyFunctions::default();
        let mut untyped_errors = Vec::new();
        let mut cells = Vec::new();
        let mut exact_domains = Vec::new();
        let mut keys = Vec::new();
        for (key, name_visible) in expanded {
            for NameBinding { cell, .. } in name.bindings(&key)? {
                let (candidate_formula, value) = fetch.read(&cell)?;
                // Even a rejected declaration has its original domain and
                // declared result inputs. Selection must keep that candidate
                // so consumers inherit its first cause through the unique binding.
                let dtype = match &value.r#type {
                    StaticType::Metric(dtype) => dtype.clone(),
                    StaticType::Error => match self.metric_shape(&cell, &mut fetch)? {
                        Some(dtype) => dtype,
                        None => {
                            // Without a domain, publication uses the input cell
                            // as a temporary address. A failed image can project
                            // the very name it reads. Feeding its address back
                            // into the read would rekey both cells indefinitely.
                            // Keep the family subscription and the original cause.
                            if let Some(CellInput::Cell(input)) = candidate_formula.inputs.first() {
                                if key.domain() == Some(input) {
                                    checked.remove(&key);
                                }
                            }
                            untyped_errors.push((key.clone(), cell.clone()));
                            continue;
                        }
                    },
                    _ => continue,
                };
                let id = cells.len() + 1;
                let semantic_id =
                    if matches!(candidate_formula.operation, Operation::Formula { .. }) {
                        self.metric_identity(&cell, &mut fetch)?
                    } else {
                        cell
                    };
                declarations.push(Declaration {
                    id,
                    name: name_visible.clone(),
                    canonical: semantic_id == cell,
                    family: families.of(semantic_id, &mut fetch)?,
                    semantic_id: Self::unpublished(semantic_id, &mut fetch)?.to_string(),
                });
                cells.push(cell);
                keys.push(Some(key.clone()));
                exact_domains.push(
                    Domain::metric_cell(&cell, &mut fetch)?.unwrap_or(Domain::typed(dtype.domain)),
                );
            }
        }
        let branches = Self::declared_branches(receiver, &mut fetch)?;
        if !access.qualified {
            let mut fields = cell_operation::local_fields(receiver_formula, |id| {
                fetch.read(id).map(|(formula, _)| formula)
            })?;
            // A direct link carries the nominal target, not a prepared
            // descriptor. Follow the family publication for nested reads
            // (buyer.version, buyer.latest.amount) without inserting any
            // target history or object population into the source decoder.
            if matches!(value.r#type, StaticType::Metric(_)) && fields.is_empty() {
                use crate::storage::ProjectName;
                for root in roots.as_deref().unwrap_or_default() {
                    let Some(project) = (if let Some(family) = crate::history::key_family(root) {
                        crate::history::family_label(&family)
                            .map(|name| ProjectName::FamilyObjects(name.into()))
                    } else {
                        crate::history::family_label(root).map(|name| ProjectName::Family(name.into()))
                    }) else { continue };
                    let key = CellNameKey::Project(project);
                    checked.insert(key.clone());
                    for binding in name.bindings(&key)? {
                        let (descriptor, _) = fetch.read(&binding.cell)?;
                        let local = cell_operation::local_fields(descriptor, |id| {
                            fetch.read(id).map(|(formula, _)| formula)
                        })?;
                        fields.extend(local.into_iter().filter(|field| !cells.contains(&field.cell)));
                    }
                }
            }
            for cell_operation::LocalField { name, cell, .. } in fields
                .into_iter()
                .filter(|field| wanted.is_none_or(|wanted| field.name == wanted))
            {
                let Some(dtype) = self.metric_shape(&cell, &mut fetch)? else {
                    continue;
                };
                let id = cells.len() + 1;
                let semantic_id = self.metric_identity(&cell, &mut fetch)?;
                declarations.push(Declaration {
                    id,
                    name,
                    canonical: true,
                    family: families.of(semantic_id, &mut fetch)?,
                    semantic_id: Self::unpublished(semantic_id, &mut fetch)?.to_string(),
                });
                cells.push(cell);
                keys.push(None);
                exact_domains.push(
                    Domain::metric_cell(&cell, &mut fetch)?.unwrap_or(Domain::typed(dtype.domain)),
                );
            }
        }
        // A field of a union and the definitions it was selected from are one
        // function. Where such a definition covers the receiver it is the more
        // exact one, otherwise the field stands for it.
        let mut same = BTreeSet::new();
        for (field, own) in declarations.iter().zip(&cells) {
            let restated = Self::restated(own, &mut fetch)?;
            if restated.is_empty() {
                continue;
            }
            if let Operation::Member(member) = &formula.operation {
                // The read a field is computed from selects its definitions.
                if Self::computed_from_read(own, receiver, member, &mut fetch)? {
                    continue;
                }
            }
            let whole = &exact_domains[field.id - 1];
            for (part, cell) in declarations.iter().zip(&cells) {
                if part.name != field.name || !restated.contains(&fetch.current(cell)) {
                    continue;
                }
                let part_domain = &exact_domains[part.id - 1];
                if part_domain.covers(&exact_receiver)? {
                    same.insert(field.id);
                } else if whole.covers(&exact_receiver)? || whole.covers(part_domain)? {
                    same.insert(part.id);
                }
            }
        }
        declarations.retain(|declaration| !same.contains(&declaration.id));
        let receiver_domain = crate::dimensions::Receiver {
            domain: &exact_receiver,
            branches: &branches,
        };
        let rank = |declarations: &[Declaration]| {
            let domains = declarations
                .iter()
                .map(|declaration| exact_domains[declaration.id - 1].clone())
                .collect::<Vec<_>>();
            crate::dimensions::resolve_exact(mode, wanted, declarations, &receiver_domain, &domains)
        };
        let mut response = rank(&declarations)?;
        // A cell is never its own input. A competing definition computed
        // from this very read is therefore no candidate of the read. The
        // rule is the break of that self-reference alone: it gives the
        // definition no rank on any other read.
        if let (Ranking::Lookup(entry), Operation::Member(member)) = (&response, &formula.operation) {
            let rivals = entry.best.iter().map(|candidate| candidate.id).collect::<Vec<_>>();
            let mut own = BTreeSet::new();
            for id in rivals.iter().filter(|_| rivals.len() > 1) {
                if Self::computed_from_read(&cells[id - 1], receiver, member, &mut fetch)? {
                    own.insert(*id);
                }
            }
            if !own.is_empty() && own.len() < rivals.len() {
                declarations.retain(|declaration| !own.contains(&declaration.id));
                response = rank(&declarations)?;
            }
        }
        let mut selections = Vec::new();
        match &response {
            Ranking::Entries(entries) => {
                for (name, entry) in entries {
                    for candidate in &entry.best {
                        selections.push((name.as_str(), candidate));
                    }
                }
            }
            Ranking::Lookup(entry) => {
                for candidate in &entry.best {
                    selections.push((wanted.unwrap_or(""), candidate));
                }
            }
        }
        selections.sort_by(|(an, a), (bn, b)| {
            an.cmp(bn)
                .then_with(|| cells.get(a.id - 1).cmp(&cells.get(b.id - 1)))
        });
        let selected = selections
            .iter()
            .map(|(_, candidate)| *candidate)
            .collect::<Vec<_>>();
        // An errored binding without a computable domain cannot displace an
        // applicable declaration. Keep the error as the cause of an otherwise
        // missing selection. The subscriptions also cover later domain repair.
        if matches!(formula.operation, Operation::Member(_))
            && wanted.is_some()
            && selected.is_empty()
            && !untyped_errors.is_empty()
        {
            let mut decision = Selection::empty(formula.clone());
            decision.formula.inputs = std::iter::once(CellInput::Cell(*receiver))
                .chain(untyped_errors.iter().map(|(_, cell)| CellInput::Cell(*cell)))
                .chain(scope_cell.into_iter().map(CellInput::Cell))
                .chain(checked.into_iter().map(CellInput::Name))
                .collect();
            decision.names = untyped_errors;
            return Ok(decision);
        }
        if matches!(formula.operation, Operation::Member(_))
            && selected.is_empty()
            && structural.is_some()
        {
            let mut result = formula.clone();
            result.inputs = std::iter::once(CellInput::Cell(receiver.clone()))
                .chain(scope_cell.into_iter().map(CellInput::Cell))
                .chain(checked.into_iter().map(CellInput::Name))
                .collect();
            if let Operation::Member(member) = &mut result.operation {
                member.projection = true;
            }
            return Ok(Selection::empty(result));
        }
        let mut condition = if mode == RankMode::Resolve && selected.len() > 1 {
            Some(SelectionCondition::RejectedNameConflict {
                conflicts: vec![NameConflict {
                    name: wanted.unwrap_or("").into(),
                    bindings: selected
                        .iter()
                        .flat_map(|candidate| candidate.ids())
                        .filter_map(|id| keys.get(id - 1).cloned().flatten())
                        .collect(),
                }],
            })
        } else {
            None
        };
        if mode == RankMode::Resolve
            && wanted.is_some()
            && selected.is_empty()
            && (!cells.is_empty() || other_domain)
        {
            condition = Some(SelectionCondition::RejectedNameDomain {
                name: wanted.unwrap().into(),
            });
        }
        // An exact declaration with a provably disjoint domain cannot affect
        // a resolved read. Its family subscription still handles future changes.
        if mode == RankMode::Resolve && selected.len() == 1 {
            for (id, (key, domain)) in keys.iter().zip(&exact_domains).enumerate() {
                if let Some(key) = key.as_ref().filter(|key| key.domain().is_some()) {
                    if selected[0].id != id + 1 && domain.disjoint(&exact_receiver)? {
                        checked.remove(key);
                    }
                }
            }
        }
        let mut result = formula.clone();
        result.inputs = std::iter::once(CellInput::Cell(receiver.clone()))
            .chain(
                selected
                    .iter()
                    .flat_map(|candidate| candidate.ids())
                    .map(|id| {
                        id.checked_sub(1)
                            .and_then(|id| cells.get(id))
                            .cloned()
                            .map(CellInput::Cell)
                            .ok_or_else(|| {
                                crate::CoreError::Internal("selection lost a candidate".into())
                            })
                    })
                    .collect::<Result<Vec<_>>>()?,
            )
            .chain(scope_cell.into_iter().map(CellInput::Cell))
            .chain(checked.into_iter().map(CellInput::Name))
            .collect();
        match &mut result.operation {
            Operation::Interface(interface) => {
                interface.members = selections
                    .iter()
                    .flat_map(|(name, candidate)| candidate.ids().map(move |_| (*name).to_owned()))
                    .collect();
                interface.paths = selected
                    .iter()
                    .flat_map(|candidate| candidate.ids().map(move |_| candidate.path.clone()))
                    .collect();
            }
            Operation::Member(member) if matches!(selected.as_slice(), [candidate] if !candidate.parts.is_empty()) =>
            {
                result.operation = Operation::PiecewiseMember(member.clone());
            }
            Operation::Member(member) => {
                member.path = if let [candidate] = selected.as_slice() {
                    // The checked Name inputs and the selected cell together
                    // identify the declaration in a published revision. Equal
                    // cells have equal canonicality and semantic identity;
                    // stable alias elimination keeps the least visible key in
                    // the ordered expansion above. Check this on reselection too.
                    let index = candidate.id - 1;
                    if let Some(chosen) = &keys[index] {
                        let alias = keys
                            .iter()
                            .zip(&cells)
                            .filter(|(_, cell)| **cell == cells[index])
                            .filter_map(|(key, _)| key.as_ref())
                            .min();
                        let recorded = result.inputs.iter().any(|input| {
                            matches!(input, CellInput::Name(key) if key == chosen)
                        });
                        if alias != Some(chosen) || !recorded {
                            return Err(crate::CoreError::Internal(
                                "selected member is missing its exact name input".into(),
                            ));
                        }
                    }
                    Some(candidate.path.clone())
                } else {
                    None
                };
            }
            _ => unreachable!(),
        }
        result.operation.set_condition(condition);
        let bindings = selected
            .iter()
            .flat_map(|candidate| candidate.ids())
            .filter_map(|id| {
                let index = id - 1;
                Some((keys[index].clone()?, cells[index].clone()))
            })
            .collect();
        Ok(Selection {
            formula: result,
            names: bindings,
            response,
            candidates: keys.into_iter().zip(cells).collect(),
        })
    }
}

//! A saved graph wave over the two users indexes. Name candidates are users,
//! so retarget and candidate reselection never scan the Names table.
use super::*;
use std::collections::{BTreeMap, VecDeque};
#[derive(Default)]
pub(crate) struct Wave {
    pub replacements: BTreeMap<CellId, CellId>,
}
#[derive(Default)]
struct Work {
    pending: BTreeSet<CellId>,
    ready: BTreeSet<CellId>,
    waiting: BTreeMap<CellId, BTreeSet<CellId>>,
    wake: BTreeMap<CellId, BTreeSet<CellId>>,
}

#[derive(Default)]
struct DiagnosticUpdates {
    retarget: BTreeMap<NameKey, (String, CellId)>,
    refresh: BTreeSet<(NameKey, String)>,
}

#[derive(Default)]
struct NameUpdates {
    roots: BTreeSet<NameKey>,
    readers: BTreeSet<NameKey>,
    rejected: BTreeSet<NameKey>,
}

impl DiagnosticUpdates {
    fn publish(self, store: &Store, wave: &Wave) -> Result<()> {
        for (key, (module, old)) in self.retarget {
            let current = wave.current(&old);
            if old == *current {
                continue;
            }
            if let Some(mut name) = store
                .cell_get_name(&key)?
                .filter(|name| name.cell == old && name.metadata.owner() == module)
            {
                let subject = name.metadata.diagnostic_subject().cloned().unwrap_or_default();
                if store.cell_error(&old)? != store.cell_error(current)? {
                    if let Some(mut site) = name.metadata.diagnostic().cloned() {
                        // The site survives; the previous cause's labels and
                        // related declarations do not describe the new error.
                        site.metric = None;
                        site.related.clear();
                        name.metadata = NameMetadata::diagnostic_name(
                            name.metadata.owner_origin(), site, subject.clone(),
                        );
                    }
                }
                store.cell_remove_candidate(&key, &module, &old)?;
                store.cell_publish_error(
                    current,
                    &name.metadata,
                    subject,
                )
                .map_err(|error| store.cell_wave_error(error, current))?;
            }
        }
        for (key, module) in self.refresh {
            if let Some(name) = store
                .cell_get_name(&key)?
                .filter(|name| name.metadata.owner() == module)
            {
                store.cell_publish_error(
                    &name.cell,
                    &name.metadata,
                    DiagnosticSubject::Name(key),
                )
                .map_err(|error| store.cell_wave_error(error, &name.cell))?;
            }
        }
        Ok(())
    }
}

impl Work {
    fn add(
        &mut self,
        store: &Store,
        mut frontier: BTreeSet<CellId>,
        wave: &Wave,
        include_readers: bool,
    ) -> Result<()> {
        let mut added = Vec::new();
        let mut seen_names = BTreeSet::new();
        while let Some(cell) = frontier.pop_first() {
            let cell = wave.current(&cell).clone();
            if self.pending.insert(cell.clone()) {
                crate::interrupt::count_work(crate::interrupt::WorkKind::CellWaveVisits);
                crate::interrupt::observe_cells(|trace| trace.touch(cell));
                for user in store.cell_users(&cell)? {
                    match user {
                        User::Cell(child) => {
                            let current = wave.current(&child);
                            if current == &child
                                || store.cell(current).is_some_and(|stored| {
                                    stored.formula.inputs.iter().any(|input| {
                                        matches!(input, Input::Cell(input) if wave.current(input) == &cell)
                                    })
                                })
                            {
                                frontier.insert(*current);
                            }
                        }
                        User::Name { key, .. }
                            if include_readers && !matches!(key, NameKey::Diagnostic { .. }) =>
                        {
                            store.cell_collect_name_readers(key, &mut seen_names, &mut frontier)?;
                        }
                        _ => {}
                    }
                }
                added.push(cell);
            }
        }
        for cell in added {
            let formula = store.formula(&cell)?.ok_or("user without a formula cell")?;
            if matches!(formula.operation, operation::Operation::NamedValue { .. }) {
                self.wait(cell, BTreeSet::new());
                continue;
            }
            let lookup = formula.operation.is_lookup();
            let operands = formula.inputs.iter().filter_map(|input| match input {
                Input::Cell(input) => Some(input),
                Input::Name(_) => None,
            });
            let mut dependencies = BTreeSet::new();
            for (position, input) in operands.enumerate() {
                if lookup
                    && position != 0
                    && !store.formula(input)?.is_some_and(|formula| {
                        matches!(formula.operation, operation::Operation::Scope(_))
                    })
                {
                    continue;
                }
                let input = wave.current(input);
                if self.pending.contains(input) {
                    dependencies.insert(*input);
                }
            }
            self.wait(cell, dependencies);
        }
        Ok(())
    }

    fn dependencies(&self, formula: &Formula) -> BTreeSet<CellId> {
        formula
            .inputs
            .iter()
            .filter_map(|input| match input {
                Input::Cell(cell) if self.pending.contains(cell) => Some(cell.clone()),
                _ => None,
            })
            .collect()
    }

    fn wake_for_selection(&mut self, cell: CellId) {
        if let Some(inputs) = self.waiting.remove(&cell) {
            for input in inputs {
                if let Some(users) = self.wake.get_mut(&input) {
                    users.remove(&cell);
                }
            }
            self.ready.insert(cell);
        }
    }

    fn wait(&mut self, cell: CellId, dependencies: BTreeSet<CellId>) {
        if dependencies.is_empty() {
            self.ready.insert(cell);
        } else {
            for dependency in &dependencies {
                self.wake
                    .entry(dependency.clone())
                    .or_default()
                    .insert(cell.clone());
            }
            self.waiting.insert(cell, dependencies);
        }
    }

    fn finish(&mut self, cell: &CellId) {
        self.pending.remove(cell);
        for child in self.wake.remove(cell).unwrap_or_default() {
            if let Some(dependencies) = self.waiting.get_mut(&child) {
                dependencies.remove(cell);
                if dependencies.is_empty() {
                    self.waiting.remove(&child);
                    self.ready.insert(child);
                }
            }
        }
    }
}

impl Wave {
    pub(crate) fn current<'a>(&'a self, mut cell: &'a CellId) -> &'a CellId {
        while let Some(next) = self.replacements.get(cell).filter(|next| *next != cell) {
            cell = next;
        }
        cell
    }

    fn substitute_inputs(&self, formula: &mut Formula) -> bool {
        let mut substituted = false;
        for input in &mut formula.inputs {
            if let Input::Cell(cell) = input {
                let current = self.current(cell);
                if cell != current {
                    *cell = *current;
                    substituted = true;
                }
            }
        }
        substituted
    }

    pub(crate) fn view<'a>(&'a self, store: &'a Store) -> impl ReadCells + 'a {
        struct View<'a> {
            store: &'a Store,
            wave: &'a Wave,
        }

        impl ReadCells for View<'_> {
            fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<Cell>> {
                self.store.require_cell(self.wave.current(id))
            }

            fn builtin_types(&self) -> Option<crate::temporal::Types> {
                self.store.fetch().builtin_types()
            }
        }

        View { store, wave: self }
    }

    fn replace(&mut self, old: CellId, new: CellId) {
        // A transient conflict can repair to an earlier immutable recipe
        // in this wave. The recipe that just completed is current again.
        self.replacements.remove(&new);
        self.replacements.insert(old, new);
    }
}

fn extend_subscriptions(names: &mut BTreeSet<NameKey>) {
    let subscriptions = names
        .iter()
        .flat_map(NameKey::subscriptions)
        .collect::<Vec<_>>();
    names.extend(subscriptions);
}

impl Store {
    fn cell_wave_error(&self, error: crate::CoreError, cell: &CellId) -> crate::CoreError {
        if !matches!(&error, crate::CoreError::Limit(_)) || !crate::interrupt::exhausted(&error) {
            return error;
        }
        let mut pending = VecDeque::from([*cell]);
        let mut seen = BTreeSet::from([*cell]);
        while let Some(cell) = pending.pop_front() {
            for user in self.cell_users(&cell).unwrap_or_default() {
                match user {
                    User::Name { key, .. } => {
                        if let Ok(Some(name)) = self.cell_get_name(&key) {
                            if let Some(site) = name.metadata.definition() {
                                return error.at_work_budget_location(|| {
                                    format!("{}:{}", site.path, site.line)
                                });
                            }
                        }
                    }
                    User::Cell(child) if seen.insert(child) => pending.push_back(child),
                    _ => {}
                }
            }
        }
        let scope = self.cell(cell).and_then(|stored| {
            let access = match &stored.formula.operation {
                operation::Operation::Member(member) => member.scope.as_ref()?,
                operation::Operation::Interface(interface) => &interface.scope,
                _ => return None,
            };
            match &access.key {
                NameKey::FileScope(path) => Some(path.clone()),
                _ => None,
            }
        });
        match scope {
            Some(path) => error.at_work_budget_location(|| path),
            None => error,
        }
    }

    fn cell_root_users(&self, id: &CellId) -> Result<Vec<(NameKey, String)>> {
        Ok(self
            .cell_users(id)?
            .into_iter()
            .filter_map(|user| match user {
                User::Name { key, declared_by } => Some((key, declared_by)),
                _ => None,
            })
            .collect())
    }
    fn cell_retarget_roots(
        &self,
        old: &CellId,
        new: &CellId,
        diagnostics: &mut DiagnosticUpdates,
    ) -> Result<NameUpdates> {
        let mut changed = NameUpdates::default();
        let roots = self.cell_root_users(old)?;
        let shared_metric = roots
            .iter()
            .filter(|(key, _)| matches!(key, NameKey::Metric { .. }))
            .nth(1)
            .is_some();
        for (key, module) in roots {
            if matches!(&key, NameKey::Diagnostic { .. }) {
                // Diagnostic keys contain the erroneous CellId. Retarget
                // once the formula wave has found the definitive recipe.
                diagnostics.retarget.insert(key, (module, *old));
                continue;
            }
            if self.cell_retarget_candidate(&key, &module, old, new)? {
                let destination = self.cell_current_domain_key(&key, new)?;
                let target = if self.cell_stored_name(&destination)?.is_some_and(|candidate| {
                    candidate.cell == *new && candidate.metadata.owner() == module
                }) {
                    destination.clone()
                } else {
                    key.clone()
                };
                // Parking at an occupied destination still withdraws the
                // previous exact declaration from the selectable family.
                let rekeyed = key != destination;
                if rekeyed || !self.cell_keeps_missing_metric(&key, old, new)? {
                    if rekeyed || self.cell_changes_name_range(&key, old, new, shared_metric)? {
                        changed.readers.extend(key.subscriptions());
                        changed.readers.extend(destination.subscriptions());
                        changed.readers.insert(key.clone());
                        changed.readers.insert(destination);
                    } else if matches!(key, NameKey::Metric { .. }) {
                        // Direct Cell edges update successful selections.
                        // A rejection can have lost those edges. Recheck it
                        // against the changed body's current dependency graph.
                        changed.rejected.insert(key.clone());
                        changed.rejected.extend(key.subscriptions());
                    } else {
                        changed.readers.insert(key.clone());
                    }
                }
                changed.roots.insert(target.clone());
                diagnostics.refresh.insert((target, module));
                changed.roots.insert(key);
            }
        }
        Ok(changed)
    }

    fn cell_rejected_readers(&self, names: BTreeSet<NameKey>, wave: &Wave) -> Result<BTreeSet<CellId>> {
        let mut readers = BTreeSet::new();
        for key in names {
            for user in self.name_users(&key)? {
                if let User::Cell(cell) = user {
                    let cell = wave.current(&cell);
                    if self.cell(cell).is_some_and(|cell| {
                        cell.formula.operation.condition().is_some()
                            && cell.formula.inputs.contains(&Input::Name(key.clone()))
                    }) {
                        readers.insert(*cell);
                    }
                }
            }
        }
        Ok(readers)
    }

    fn cell_keeps_missing_metric(&self, key: &NameKey, old: &CellId, new: &CellId) -> Result<bool> {
        use crate::error::SemanticErrorKind;
        use crate::semantic_plan::domains::Domain;
        if !matches!(key, NameKey::Metric { .. }) {
            return Ok(false);
        }
        let Some(cause) = self.cell_error(old)? else {
            return Ok(false);
        };
        if cause.kind != SemanticErrorKind::MissingMetric
            || self.cell_error(new)?.as_ref() != Some(&cause)
        {
            return Ok(false);
        }
        let old_formula = self.require_cell(old)?;
        let new_formula = self.require_cell(new)?;
        let receiver = Domain::declaration_cell(&old_formula.formula);
        // A declaration on the same receiver, or a proved domain at the same
        // exact key, has unchanged selection with the same missing-input
        // error. Its direct Cell users still receive the new recipe.
        Ok(receiver.is_some() && receiver == Domain::declaration_cell(&new_formula.formula)
            || Domain::metric_cell(old, &mut self.fetch())?.is_some()
                && Domain::metric_cell(new, &mut self.fetch())?.is_some())
    }

    fn cell_changes_name_range(
        &self,
        key: &NameKey,
        old: &CellId,
        new: &CellId,
        shared_metric: bool,
    ) -> Result<bool> {
        use crate::semantic_plan::values::StaticType;
        let old_cell = self.require_cell(old)?;
        let new_cell = self.require_cell(new)?;
        let affects_metrics = |dtype: &StaticType| {
            matches!(dtype, StaticType::Metric(_) | StaticType::Error)
        };
        if matches!(key, NameKey::Object { .. }) {
            // A non-metric object has exact readers and is absent from the
            // metric inventory of a namespace.
            return Ok(affects_metrics(&old_cell.result.r#type)
                || affects_metrics(&new_cell.result.r#type));
        }
        let could_forward_metric = |formula: &Formula| {
            matches!(formula.operation, operation::Operation::Formula { .. })
                && matches!(formula.inputs.get(1), Some(Input::Cell(body))
                    if self.cell(body).is_some_and(|body| matches!(
                        &body.formula.operation,
                        operation::Operation::Member(member)
                            if member.path.as_ref().is_some_and(Vec::is_empty)
                    )))
        };
        if matches!(key, NameKey::Metric { .. })
            && matches!(old_cell.result.r#type, StaticType::Metric(_))
            && old_cell.result.type_hash == new_cell.result.type_hash
            && !shared_metric
            && !could_forward_metric(&old_cell.formula)
            && !could_forward_metric(&new_cell.formula)
        {
            // Direct Cell edges update selections at the same domain and
            // type. Structural sharing can still change selection rank.
            return Ok(self
                .cell_root_users(new)?
                .iter()
                .filter(|(key, _)| matches!(key, NameKey::Metric { .. }))
                .nth(1)
                .is_some());
        }
        Ok(true)
    }
    fn cell_name_dependents(
        &self,
        seeds: impl IntoIterator<Item = NameKey>,
    ) -> Result<BTreeSet<NameKey>> {
        let mut pending = seeds.into_iter().collect::<BTreeSet<_>>();
        let mut names = BTreeSet::new();
        while let Some(key) = pending.pop_first() {
            if names.insert(key.clone()) {
                for user in self.name_users(&key)? {
                    if let User::Name { key, .. } = user {
                        pending.insert(key);
                    }
                }
            }
        }
        Ok(names)
    }
    pub(crate) fn cell_reselect_aliases(
        &self,
        keys: &BTreeSet<NameKey>,
        select: &mut impl FnMut(&Formula) -> Result<Formula>,
        evaluate: &mut impl FnMut(&Formula) -> Result<(Formula, CellResult)>,
    ) -> Result<BTreeSet<NameKey>> {
        let mut keys = self.cell_name_dependents(keys.iter().cloned())?;
        let mut changed = BTreeSet::new();
        // Name users cover both direct aliases and an exact metric slot that
        // was occupied when its existing declaration changed domain.
        let mut pending = 'bindings: loop {
            let mut aliases = BTreeMap::new();
            for key in &keys {
                let Some(candidate) = self.cell_get_name(key)? else {
                    continue;
                };
                if let Some(moved) = self.cell_promote_parked(key, &candidate)? {
                    if !moved.is_empty() {
                        self.cell_sync_wave_roots(&moved)?;
                        keys.extend(self.cell_name_dependents(moved.iter().cloned())?);
                        changed.extend(moved);
                        continue 'bindings;
                    }
                    continue;
                }
                if let Some(target) = &candidate.metadata.blocked_metric_key {
                    if self.cell_get_name(target)?.is_none()
                        && !self.cell_declaration_retiring(candidate.metadata.owner(), key)
                        && self.cell_retarget_candidate(
                            key,
                            candidate.metadata.owner(),
                            &candidate.cell,
                            &candidate.cell,
                        )?
                    {
                        let moved = BTreeSet::from([key.clone(), target.clone()]);
                        self.cell_sync_wave_roots(&moved)?;
                        keys.extend(self.cell_name_dependents(moved.iter().cloned())?);
                        changed.extend(moved);
                        continue 'bindings;
                    }
                }
                if let Some(source) = &candidate.source {
                    let seed = Formula {
                        operation: operation::Operation::NamedValue {
                            key: source.clone(),
                            condition: None,
                        },
                        inputs: vec![Input::Name(source.clone())],
                    };
                    let formula = select(&seed)?;
                    aliases.insert(key.clone(), (candidate, formula));
                }
            }
            break aliases;
        };
        // The normal selector diagnoses alias cycles before topological repair.
        while !pending.is_empty() {
            let ready = pending
                .iter()
                .filter(|(_, (candidate, formula))| {
                    formula.operation.condition().is_some()
                        || candidate
                            .source
                            .as_ref()
                            .is_none_or(|source| !pending.contains_key(source))
                })
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            if ready.is_empty() {
                return Err("alias selection failed to reject cyclic Names".into());
            }
            for key in ready {
                let (candidate, seed) = pending.remove(&key).unwrap();
                let formula = select(&seed)?;
                let new = if formula.operation.condition().is_none() {
                    formula.inputs.iter().find_map(|input| {
                        if let Input::Cell(cell) = input {
                            Some(cell.clone())
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                let new = match new {
                    Some(cell) => cell,
                    None => {
                        let (formula, result) = evaluate(&formula)?;
                        self.save_cell(formula, result)?
                    }
                };
                if candidate.cell != new
                    && self.cell_retarget_candidate(
                        &key,
                        candidate.metadata.owner(),
                        &candidate.cell,
                        &new,
                    )?
                {
                    for (error_key, module) in self.cell_root_users(&candidate.cell)? {
                        if matches!(error_key, NameKey::Diagnostic { .. }) {
                            if let Some(error) = self.cell_get_name(&error_key)? {
                                if error
                                    .metadata
                                    .diagnostic_subject()
                                    .is_some_and(|subject| subject.matches(&key))
                                {
                                    self.cell_remove_candidate(
                                        &error_key,
                                        &module,
                                        &candidate.cell,
                                    )?;
                                }
                            }
                        }
                    }
                    changed.extend(self.cell_publish_error(
                        &new,
                        &candidate.metadata,
                        DiagnosticSubject::Name(key.clone()),
                    )?);
                    changed.insert(key);
                }
            }
        }
        Ok(changed)
    }
    fn cell_formula_users(&self, id: &CellId) -> Result<impl Iterator<Item = CellId>> {
        Ok(self.cell_users(id)?.into_iter().filter_map(|user| match user {
            User::Cell(child) => Some(child),
            _ => None,
        }))
    }

    fn cell_collect_name_readers(
        &self,
        key: NameKey,
        seen: &mut BTreeSet<NameKey>,
        readers: &mut BTreeSet<CellId>,
    ) -> Result<()> {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            if seen.insert(key.clone()) {
                pending.extend(key.subscriptions());
                for user in self.name_users(&key)? {
                    match user {
                        User::Cell(cell) => {
                            readers.insert(cell);
                        }
                        User::Name { key, .. } => pending.push(key),
                        User::Module(_) => {}
                    }
                }
            }
        }
        Ok(())
    }

    fn cell_stalled_name_cycle(
        &self,
        work: &Work,
        wave: &Wave,
        select: &mut impl FnMut(&Formula, Option<&Wave>) -> Result<Formula>,
    ) -> Result<(CellId, Formula)> {
        // A selected candidate can depend on a lookup whose receiver or scope
        // was repaired earlier in this wave. Retry against those settled cells
        // before treating the wait as a cycle in immutable inputs.
        for cell in &work.pending {
            let mut formula = self.formula(cell)?.ok_or("missing affected cell")?;
            if !formula.operation.is_lookup() {
                continue;
            }
            wave.substitute_inputs(&mut formula);
            let selected = select(&formula, Some(wave))
                .map_err(|error| self.cell_wave_error(error, cell))?;
            if matches!(
                selected.operation.condition(),
                Some(crate::semantic_plan::evaluation::SelectionCondition::RejectedNameCycle { .. })
            ) && work.dependencies(&selected).is_empty()
            {
                return Ok((*cell, selected));
            }
        }
        Err("cycle in immutable cell users".into())
    }

    pub(crate) fn cell_substitute(
        &self,
        replacements: BTreeMap<CellId, CellId>,
        changed_names: &BTreeSet<NameKey>,
        mut select: impl FnMut(&Formula, Option<&Wave>) -> Result<Formula>,
        mut evaluate: impl FnMut(&Formula, Option<&CellId>) -> Result<(Formula, CellResult)>,
    ) -> Result<Wave> {
        let mut updated_names = changed_names.clone();
        // Namespace range readers subscribe in the same names.users index.
        // No bound wildcard Cell or materialized export catalogue is needed.
        extend_subscriptions(&mut updated_names);
        let aliases = self.cell_reselect_aliases(
            changed_names,
            &mut |formula| select(formula, None),
            &mut |formula| evaluate(formula, None),
        )?;
        updated_names.extend(aliases);
        extend_subscriptions(&mut updated_names);
        let mut frontier = BTreeSet::new();
        // Explicit replacements are already evaluated formulas, never inferred
        // from rebinding one alias. A direct A rebind only seeds names.users[A].
        let mut retargeted = NameUpdates::default();
        let mut diagnostics = DiagnosticUpdates::default();
        for (old, new) in &replacements {
            frontier.extend(self.cell_formula_users(old)?);
            if old != new {
                let roots = self.cell_retarget_roots(old, new, &mut diagnostics)?;
                retargeted.roots.extend(roots.roots);
                retargeted.readers.extend(roots.readers);
                retargeted.rejected.extend(roots.rejected);
            }
        }
        if !retargeted.roots.is_empty() {
            self.cell_sync_wave_roots(&retargeted.roots)?;
            let mut aliases = self.cell_reselect_aliases(
                &retargeted.roots,
                &mut |formula| select(formula, None),
                &mut |formula| evaluate(formula, None),
            )?;
            extend_subscriptions(&mut aliases);
            self.cell_sync_wave_roots(&aliases)?;
            updated_names.extend(retargeted.readers);
            updated_names.extend(aliases);
        }
        for key in &updated_names {
            for user in self.name_users(key)? {
                if let User::Cell(id) = user {
                    frontier.insert(id);
                }
            }
        }
        let mut wave = Wave { replacements };
        let mut recheck = self.cell_rejected_readers(retargeted.rejected, &wave)?;
        frontier.extend(recheck.iter().copied());
        let mut work = Work::default();
        // Discover the affected publishers before selection starts. Readers
        // can then wait for the actual inputs returned by the selector.
        work.add(self, frontier, &wave, true)?;
        let mut dirty_names = BTreeSet::new();
        let mut changed_rejections = BTreeSet::new();
        let mut revision = 1;
        let mut name_revisions = updated_names
            .iter()
            .cloned()
            .map(|key| (key, revision))
            .collect::<BTreeMap<_, _>>();
        let mut selected_at = BTreeMap::new();
        let mut proofs = BTreeSet::new();
        let mut due_proofs = BTreeSet::new();
        let mut validations = BTreeSet::new();
        let mut validating = false;
        loop {
            let (old, cycle) = if let Some(old) = work.ready.pop_first() {
                (old, None)
            } else if dirty_names.is_empty() && changed_rejections.is_empty() {
                if !proofs.is_empty() {
                    due_proofs = std::mem::take(&mut proofs);
                    work.ready.extend(due_proofs.iter().copied());
                    continue;
                }
                if !validations.is_empty() {
                    // Validation reports diagnostics against the settled selections.
                    work.ready.append(&mut validations);
                    validating = true;
                    continue;
                }
                if work.pending.is_empty() {
                    break;
                }
                let (old, cycle) = self.cell_stalled_name_cycle(&work, &wave, &mut select)?;
                work.wake_for_selection(old);
                work.ready.remove(&old);
                (old, Some(cycle))
            } else {
                // Follow actual name changes after the current Cell frontier.
                // Several publications can change the same family. A reader
                // repaired after its last change already has current inputs.
                let mut users = BTreeSet::new();
                for key in std::mem::take(&mut dirty_names) {
                    for user in self.name_users(&key)? {
                        if let User::Cell(cell) = user {
                            let cell = wave.current(&cell);
                            let stale = selected_at.get(cell).copied().unwrap_or_default()
                                < name_revisions[&key];
                            if stale && self.cell(cell).is_some_and(|current| {
                                current.formula.inputs.iter().any(
                                    |input| matches!(input, Input::Name(name) if name == &key),
                                )
                            }) {
                                work.wake_for_selection(*cell);
                                users.insert(*cell);
                            }
                        }
                    }
                }
                for cell in self.cell_rejected_readers(std::mem::take(&mut changed_rejections), &wave)? {
                    work.wake_for_selection(cell);
                    recheck.insert(cell);
                    users.insert(cell);
                }
                work.add(self, users, &wave, false)?;
                continue;
            };
            let mut formula = self.formula(&old)?.ok_or("missing affected cell")?;
            let branch = matches!(
                formula.operation,
                operation::Operation::Case | operation::Operation::Refine(_)
            );
            if branch && !due_proofs.remove(&old) {
                // Let ordinary inputs and their Name rekeys settle before
                // refining branches against the resulting types.
                proofs.insert(old);
                continue;
            }
            if !validating && matches!(
                formula.operation,
                operation::Operation::MetricFamily { .. } | operation::Operation::ImportOptions { .. }
            ) {
                validations.insert(old);
                continue;
            }
            crate::interrupt::check().map_err(|error| self.cell_wave_error(error, &old))?;
            let substituted = wave.substitute_inputs(&mut formula);
            let checked_at = selected_at.get(&old).copied().unwrap_or_default();
            let name_changed = recheck.contains(&old) || formula.inputs.iter().any(|input| {
                matches!(input, Input::Name(key)
                    if name_revisions.get(key).copied().unwrap_or_default() > checked_at)
            });
            let selected = if cycle.is_some() {
                cycle
            } else if substituted || name_changed {
                Some(select(&formula, None).map_err(|error| self.cell_wave_error(error, &old))?)
            } else {
                None
            };
            // Lookups enter the queue before their old selected value so a
            // changed Name can choose a different input. With unchanged
            // selection the old value is still a dependency of this wave.
            let dependencies = work.dependencies(selected.as_ref().unwrap_or(&formula));
            if !dependencies.is_empty() {
                work.wait(old, dependencies);
                continue;
            }
            recheck.remove(&old);
            let mut late_names = NameUpdates::default();
            if let Some(selected) = selected {
                let fixed_member = matches!(&formula.operation, operation::Operation::Member(member)
                    if member.projection || member.scope.is_none());
                let reselect = formula.operation.is_lookup() && !fixed_member;
                let new = if reselect && !substituted && selected == formula {
                    old
                } else {
                    let (formula, result) = evaluate(&selected, Some(&old))
                        .map_err(|error| self.cell_wave_error(error, &old))?;
                    self.save_cell(formula, result)?
                };
                selected_at.insert(new, revision);
                if old != new {
                    late_names = self.cell_retarget_roots(&old, &new, &mut diagnostics)?;
                    wave.replace(old.clone(), new);
                }
            }

            work.finish(&old);
            if !late_names.roots.is_empty() {
                self.cell_sync_wave_roots(&late_names.roots)?;
                let mut aliases = self.cell_reselect_aliases(
                    &late_names.roots,
                    &mut |formula| select(formula, None),
                    &mut |formula| evaluate(formula, None),
                )?;
                // Retarget the existing users edges in the same transaction
                // before a late subscriber can revisit a newly produced Cell.
                extend_subscriptions(&mut aliases);
                self.cell_sync_wave_roots(&aliases)?;
                late_names.readers.extend(aliases);
                changed_rejections.extend(late_names.rejected);
                if !late_names.readers.is_empty() {
                    revision += 1;
                }
                for key in &late_names.readers {
                    name_revisions.insert(key.clone(), revision);
                    dirty_names.insert(key.clone());
                }
            }
        }
        diagnostics.publish(self, &wave)?;
        Ok(wave)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use operation::{Datum, Operation};
    use serde_json::json;
    fn put(db: &Store, operation: &str, inputs: Vec<Input>, value: i64) -> CellId {
        let operation = if operation == "literal" {
            Operation::Literal(Datum::Integer(value))
        } else {
            Operation::fixture(operation.into(), Datum::Null)
        };
        let formula = Formula { operation, inputs };
        let id = db.cell_put(&formula).unwrap();
        db.cell_complete(&id, &super::test_result(json!(value)))
            .unwrap();
        id
    }
    #[test]
    fn graph_error_roots_retarget_without_duplicate_references_and_repair_collects_them() {
        use crate::semantic_plan::values::{Completed, StaticType, Value as OwnedValue};
        let db = Store::memory().unwrap();
        let first = put(&db, "literal", vec![], 1);
        let root = put(&db, "derived", vec![Input::Cell(first.clone())], 1);
        db.cell_bind(
            "consumer",
            "total",
            &Name {
                source: None,
                cell: root.clone(),
                metadata: NameMetadata::fixture(
                    "consumer",
                    Some(DeclarationLocation {
                        path: "consumer.lua".into(),
                        line: 4,
                    }),
                    None,
                ),
            },
        )
        .unwrap();
        let unrelated = db
            .cell_put(&Formula {
                operation: crate::storage::cell_operation::Operation::Error("other cause".into()),
                inputs: vec![],
            })
            .unwrap();
        db.cell_complete(
            &unrelated,
            &Completed::new(OwnedValue::Error("other cause".into()), StaticType::Error).unwrap(),
        )
        .unwrap();
        db.cell_publish_error(
            &unrelated,
            &NameMetadata::fixture(
                "other",
                Some(DeclarationLocation {
                    path: "other.lua".into(),
                    line: 2,
                }),
                None,
            ),
            DiagnosticSubject::Site {
                scope: String::new(),
                name: "other".into(),
            },
        )
        .unwrap();
        let untouched = db.cell_diagnostic_names(Some("other")).unwrap()[0]
            .1
            .cell
            .clone();
        let mut input = first;
        let mut previous = root;
        for value in [-1, -2, 1, -1, 1] {
            let next = put(&db, "literal", vec![], value);
            let wave = db
                .cell_substitute(
                    BTreeMap::from([(input, next.clone())]),
                    &BTreeSet::new(),
                    |formula, _| Ok(formula.clone()),
                    |formula, _| {
                        let Input::Cell(input) = &formula.inputs[0] else {
                            panic!("cell input")
                        };
                        let value = super::test_value(&db.require_result(input)?.value)
                            .as_i64()
                            .unwrap();
                        let result = if value < 0 {
                            Completed::new(
                                OwnedValue::Error(format!("cause {value}").into()),
                                StaticType::Error,
                            )?
                        } else {
                            super::test_result(json!(value))
                        };
                        Ok((formula.clone(), result))
                    },
                )
                .unwrap();
            let current = wave.replacements[&previous].clone();
            let errors = db.cell_diagnostic_names(Some("consumer")).unwrap();
            assert_eq!(
                errors.len(),
                usize::from(value < 0),
                "an error-to-error wave must retarget the existing diagnostic"
            );
            assert_eq!(
                db.cell_refcount(&current).unwrap(),
                if value < 0 { 2 } else { 1 },
                "one public candidate plus at most one diagnostic candidate"
            );
            assert_eq!(
                db.cell_diagnostic_names(Some("other")).unwrap()[0].1.cell,
                untouched
            );
            db.cell_collect_garbage().unwrap();
            if previous != current {
                assert!(db.formula(&previous).unwrap().is_none());
            }
            assert_eq!(
                db.formula(&current).unwrap().unwrap().operation,
                Operation::fixture("derived".into(), Datum::Null)
            );
            input = next;
            previous = current;
        }
    }

    #[test]
    fn diamond_substitution_evaluates_each_affected_cell_once() {
        let db = Store::memory().unwrap();
        let a = put(&db, "literal", vec![], 1);
        let left = put(
            &db,
            "left",
            vec![Input::Cell(a.clone()), Input::Cell(a.clone())],
            2,
        );
        let right = put(&db, "right", vec![Input::Cell(a.clone())], 1);
        let diamond = put(
            &db,
            "add",
            vec![Input::Cell(left.clone()), Input::Cell(right.clone())],
            3,
        );
        db.cell_bind(
            "test",
            "root",
            &Name {
                source: None,
                cell: diamond.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        let new_a = put(&db, "literal", vec![], 2);
        let mut calls = BTreeMap::<String, usize>::new();
        let wave = db
            .cell_substitute(
                BTreeMap::from([(a.clone(), new_a)]),
                &BTreeSet::new(),
                |formula, _| Ok(formula.clone()),
                |formula, _| {
                    let Operation::Fixture(crate::storage::test_support::FixtureOperation(name, _)) = &formula.operation else {
                        panic!("dependent formula")
                    };
                    *calls.entry(name.clone()).or_default() += 1;
                    let mut sum = 0;
                    for input in &formula.inputs {
                        if let Input::Cell(id) = input {
                            sum += super::test_value(&db.require_result(id)?.value)
                                .as_i64()
                                .unwrap();
                        }
                    }
                    Ok((formula.clone(), super::test_result(json!(sum))))
                },
            )
            .unwrap();
        assert_eq!(
            calls,
            BTreeMap::from([("left".into(), 1), ("right".into(), 1), ("add".into(), 1)])
        );
        let new_diamond = &wave.replacements[&diamond];
        assert_eq!(
            super::test_value(&db.require_result(new_diamond).unwrap().value),
            json!(6)
        );
        // Old results remain immutable until root replacement and collection.
        assert_eq!(
            super::test_value(&db.require_result(&diamond).unwrap().value),
            json!(3)
        );
    }
    #[test]
    fn a_checked_miss_can_reselect_without_a_changed_selected_input() {
        let db = Store::memory().unwrap();
        let key = NameKey::object("scope", "x");
        let old = put(&db, "lookup", vec![Input::Name(key.clone())], 0);
        db.cell_bind(
            "output",
            "selected",
            &Name {
                source: None,
                cell: old.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        let candidate = put(&db, "literal", vec![], 9);
        let wave = db
            .cell_substitute(
                BTreeMap::new(),
                &BTreeSet::from([key]),
                |formula, _| Ok(formula.clone()),
                |formula, _| {
                    let mut formula = formula.clone();
                    formula.inputs.push(Input::Cell(candidate.clone()));
                    Ok((formula, super::test_result(json!(9))))
                },
            )
            .unwrap();
        assert_eq!(
            super::test_value(&db.require_result(&wave.replacements[&old]).unwrap().value),
            json!(9)
        );
    }
    #[test]
    fn rebinding_a_does_not_substitute_through_an_unchanged_b_alias() {
        let db = Store::memory().unwrap();
        let old = put(&db, "literal", vec![], 1);
        let new = put(&db, "literal", vec![], 2);
        let key_a = NameKey::object("scope", "A");
        let key_b = NameKey::object("scope", "B");
        for name in ["A", "B"] {
            db.cell_bind(
                "scope",
                name,
                &Name {
                    source: None,
                    cell: old.clone(),
                    metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                },
            )
            .unwrap();
        }
        let a_user = put(
            &db,
            "select",
            vec![Input::Name(key_a.clone()), Input::Cell(old.clone())],
            1,
        );
        let b_user = put(
            &db,
            "select",
            vec![Input::Name(key_b), Input::Cell(old.clone())],
            1,
        );
        for (name, cell) in [("a-result", &a_user), ("b-result", &b_user)] {
            db.cell_bind(
                "output",
                name,
                &Name {
                    source: None,
                    cell: cell.clone(),
                    metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                },
            )
            .unwrap();
        }
        assert!(db
            .cell_retarget_candidate(&key_a, "fixture", &old, &new)
            .unwrap());
        let mut calls = 0;
        let wave = db
            .cell_substitute(
                BTreeMap::new(),
                &BTreeSet::from([key_a]),
                |formula, _| Ok(formula.clone()),
                |formula, _| {
                    calls += 1;
                    let mut formula = formula.clone();
                    for input in &mut formula.inputs {
                        if let Input::Cell(id) = input {
                            *id = new.clone();
                        }
                    }
                    Ok((formula, super::test_result(json!(2))))
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert!(wave.replacements.contains_key(&a_user));
        assert!(!wave.replacements.contains_key(&b_user));
        assert_eq!(db.cell_name("scope", "A").unwrap().unwrap().cell, new);
        assert_eq!(db.cell_name("scope", "B").unwrap().unwrap().cell, old);
        assert_eq!(
            super::test_value(&db.require_result(&b_user).unwrap().value),
            json!(1)
        );
    }
}

#[cfg(test)]
mod metric_retarget_tests {
    use super::*;
    use crate::semantic_plan::{
        identity::BuiltinKind,
        values::{Completed, MetricPlan, MetricType, Source, StaticType, Value},
        Expr, Type,
    };

    #[test]
    /// A domain change moving a publication onto a key another module holds
    /// orders the two by module name, like a cold build of both; the other
    /// waits at its parked address and takes the key once it is free.
    fn occupied_metric_key_is_ordered_like_a_cold_build() {
        let store = Store::memory().unwrap();
        let domain_cell = |dtype: &Type| {
            let formula = Formula {
                operation: operation::Operation::Set(operation::SetRecipe::Structural(
                    dtype.clone(),
                )),
                inputs: vec![],
            };
            let cell = store.cell_put(&formula).unwrap();
            let completed = Completed::new(
                Value::Set {
                    plan: crate::semantic_plan::values::SetPlan::Static(dtype.clone()),
                    source: None,
                },
                StaticType::Set(dtype.clone()),
            )
            .unwrap();
            store.cell_complete(&cell, &completed).unwrap();
            cell
        };
        let domain_key = |dtype: &Type| {
            crate::semantic_plan::domains::Domain::typed(dtype.clone())
                .key()
                .unwrap()
        };
        let metric = |domain: Type, value: i64| {
            let declaration = domain_cell(&domain);
            let formula = Formula {
                operation: operation::Operation::SourceField {
                    key: crate::semantic_plan::identity::MetricDeclKey {
                        namespace: "demo".into(),
                        name: format!("fixture{value}"),
                        domain: domain_key(&domain),
                    },
                    fixture_identity: false,
                    unique: false,
                },
                inputs: vec![Input::Cell(declaration)],
            };
            let cell = store.cell_put(&formula).unwrap();
            let expression = Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: crate::formula::ExpressionKind::Literal {
                    value: value.into(),
                },
            }));
            let completed = Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Nominal {
                        domain: domain.clone(),
                    },
                    expression,
                    properties: crate::metric_properties::Properties { nullable: false },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain,
                    result: Type::builtin(BuiltinKind::Number),
                }),
            )
            .unwrap();
            store.cell_complete(&cell, &completed).unwrap();
            cell
        };
        let broad = Type::builtin(BuiltinKind::Number);
        let narrow = Type::refined(broad.clone(), crate::sets::Predicate::Integer);
        let original = metric(narrow.clone(), 1);
        let occupied = metric(broad.clone(), 2);
        let replacement = metric(broad.clone(), 3);
        let previous = NameKey::metric("demo", "score", domain_key(&narrow));
        let target = NameKey::metric("demo", "score", domain_key(&broad));
        for (key, cell, owner) in [
            (&previous, original, "consumer"),
            (&target, occupied, "provider"),
        ] {
            store
                .cell_put_name(
                    key,
                    &Name {
                        cell,
                        source: None,
                        metadata: NameMetadata::fixture(owner, None, None),
                    },
                )
                .unwrap();
        }
        assert!(store
            .cell_retarget_candidate(&previous, "consumer", &original, &replacement)
            .unwrap());
        let parked = NameKey::Project(ProjectName::Parked {
            module: "provider".into(),
            key: Box::new(target.clone()),
        });
        assert_eq!(
            store.cell_get_name(&target).unwrap().unwrap().cell,
            replacement
        );
        assert!(store.cell_get_name(&previous).unwrap().is_none());
        assert_eq!(
            store.cell_get_name(&parked).unwrap().unwrap().cell,
            occupied
        );
        assert_eq!(
            store.name_users(&target).unwrap(),
            vec![User::Name {
                key: parked.clone(),
                declared_by: "provider".into()
            }]
        );

        store.commit().unwrap();
        store.begin().unwrap();
        store.cell_delete_name(&target).unwrap();
        store
            .cell_substitute(
                BTreeMap::new(),
                &BTreeSet::from([target.clone()]),
                |_, _| panic!("a vacancy does not execute a formula"),
                |_, _| panic!("a vacancy does not require Lua or a new Cell"),
            )
            .unwrap();

        assert_eq!(
            store.cell_get_name(&target).unwrap().unwrap().cell,
            occupied
        );
        assert!(store.cell_get_name(&parked).unwrap().is_none());
        assert!(store.name_users(&target).unwrap().is_empty());
        assert_eq!(store.cell_refcount(&occupied).unwrap(), 1);
    }
}

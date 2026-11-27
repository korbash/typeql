//! A saved graph wave over the two users indexes. Name candidates are users,
//! so retarget and candidate reselection never scan the Names table.
use super::*;
use std::collections::BTreeMap;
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

impl Work {
    fn add(&mut self, store: &Store, mut frontier: BTreeSet<CellId>, wave: &Wave) -> Result<()> {
        let mut added = Vec::new();
        while let Some(cell) = frontier.pop_first() {
            let cell = wave.current(&cell).clone();
            if self.pending.insert(cell.clone()) {
                frontier.extend(store.cell_formula_users(&cell)?);
                added.push(cell);
            }
        }
        for cell in added {
            let formula = store
                .cell_formula(&cell)?
                .ok_or("user without a formula cell")?;
            let lookup = formula.operation.is_lookup();
            let operands = formula.inputs.iter().filter_map(|input| match input {
                Input::Cell(input) => Some(input),
                Input::Name(_) => None,
            });
            let mut dependencies = BTreeSet::new();
            for (position, input) in operands.enumerate() {
                if lookup
                    && position != 0
                    && !store.cell_formula(input)?.is_some_and(|formula| {
                        matches!(formula.operation, operation::Operation::Scope(_))
                    })
                {
                    continue;
                }
                if self.pending.contains(input) {
                    dependencies.insert(input.clone());
                }
            }
            self.wait(cell, dependencies);
        }
        Ok(())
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
    fn current<'a>(&'a self, mut cell: &'a CellId) -> &'a CellId {
        while let Some(next) = self.replacements.get(cell).filter(|next| *next != cell) {
            cell = next;
        }
        cell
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
    fn cell_retarget_roots(&self, old: &CellId, new: &CellId) -> Result<BTreeSet<NameKey>> {
        let mut changed = BTreeSet::new();
        let roots = self.cell_root_users(old)?;
        for (key, module) in &roots {
            if matches!(key, NameKey::Diagnostic { .. }) {
                // Diagnostic keys contain the current erroneous CellId. Retarget
                // by ordinary remove+publish, so a public root and its existing
                // diagnostic converge on one canonical Name/refcount.
                let diagnostics = self
                    .cell_get_name(&key)?
                    .into_iter()
                    .filter(|value| value.cell == *old && value.metadata.owner() == module)
                    .collect::<Vec<_>>();
                self.cell_remove_candidate(key, module, old)?;
                if matches!(
                    self.cell_result_required(new)?.value,
                    crate::semantic_plan::values::Value::Error(_)
                ) {
                    for value in diagnostics {
                        changed.extend(
                            self.cell_publish_error(
                                new,
                                &value.metadata,
                                value
                                    .metadata
                                    .diagnostic_subject()
                                    .cloned()
                                    .unwrap_or_default(),
                            )?,
                        );
                    }
                }
                changed.insert(key.clone());
                continue;
            }
            if self.cell_retarget_candidate(key, module, old, new)? {
                let target = self.cell_current_domain_key(key, new)?;
                let target = if self.cell_get_name(&target)?.is_some_and(|candidate| {
                    candidate.cell == *new && candidate.metadata.owner() == module
                }) {
                    target
                } else {
                    key.clone()
                };
                changed.insert(target.clone());
                if !matches!(key, NameKey::Diagnostic { .. }) {
                    for candidate in self
                        .cell_get_name(&target)?
                        .into_iter()
                        .filter(|candidate| {
                            candidate.cell == *new && candidate.metadata.owner() == module
                        })
                    {
                        changed.extend(self.cell_publish_error(
                            new,
                            &candidate.metadata,
                            DiagnosticSubject::Name(target.clone()),
                        )?);
                    }
                }
                changed.insert(key.clone());
            }
        }
        extend_subscriptions(&mut changed);
        Ok(changed)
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
    fn cell_reselect_aliases(
        &self,
        keys: &BTreeSet<NameKey>,
        select: &mut impl FnMut(&Formula, &BTreeSet<NameKey>) -> Result<Formula>,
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
                    let formula = select(&seed, &keys)?;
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
                let formula = select(&seed, &keys)?;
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
                        let cell = self.cell_put(&formula)?;
                        self.cell_complete(&cell, &result)?;
                        cell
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
    fn cell_formula_users(&self, id: &CellId) -> Result<BTreeSet<CellId>> {
        let mut users = BTreeSet::new();
        for user in self.cell_users(id)? {
            match user {
                User::Cell(child) => {
                    users.insert(child);
                }
                User::Name { key, .. } => {
                    let mut names = self.cell_name_dependents([key])?;
                    extend_subscriptions(&mut names);
                    for key in names {
                        for user in self.name_users(&key)? {
                            if let User::Cell(child) = user {
                                users.insert(child);
                            }
                        }
                    }
                }
            }
        }
        Ok(users)
    }
    pub(crate) fn cell_substitute(
        &self,
        replacements: BTreeMap<CellId, CellId>,
        changed_names: &BTreeSet<NameKey>,
        mut select: impl FnMut(&Formula, &BTreeSet<NameKey>) -> Result<Formula>,
        mut evaluate: impl FnMut(&Formula) -> Result<(Formula, CellResult)>,
    ) -> Result<Wave> {
        let mut updated_names = changed_names.clone();
        // Namespace range readers subscribe in the same names.users index.
        // No bound wildcard Cell or materialized export catalogue is needed.
        extend_subscriptions(&mut updated_names);
        updated_names.extend(self.cell_reselect_aliases(
            changed_names,
            &mut select,
            &mut evaluate,
        )?);
        extend_subscriptions(&mut updated_names);
        let mut frontier = BTreeSet::new();
        // Explicit replacements are already evaluated formulas, never inferred
        // from rebinding one alias. A direct A rebind only seeds names.users[A].
        let mut retargeted = BTreeSet::new();
        for (old, new) in &replacements {
            frontier.extend(self.cell_formula_users(old)?);
            if old != new {
                retargeted.extend(self.cell_retarget_roots(old, new)?);
            }
        }
        if !retargeted.is_empty() {
            self.cell_sync_wave_roots(&retargeted)?;
            let aliases = self.cell_reselect_aliases(&retargeted, &mut select, &mut evaluate)?;
            updated_names.extend(retargeted);
            updated_names.extend(aliases);
            extend_subscriptions(&mut updated_names);
        }
        for key in &updated_names {
            for user in self.name_users(key)? {
                if let User::Cell(id) = user {
                    frontier.insert(id);
                }
            }
        }
        let mut wave = Wave { replacements };
        let mut work = Work::default();
        work.add(self, frontier, &wave)?;
        while let Some(old) = work.ready.pop_first() {
            let mut formula = self.cell_formula(&old)?.ok_or("missing affected cell")?;
            let mut substituted = false;
            for input in &mut formula.inputs {
                if let Input::Cell(cell) = input {
                    let current = wave.current(cell);
                    if cell != current {
                        *cell = current.clone();
                        substituted = true;
                    }
                }
            }
            let name_changed = formula
                .inputs
                .iter()
                .any(|input| matches!(input, Input::Name(key) if updated_names.contains(key)));
            let mut late_names = BTreeSet::new();
            let fixed_member = matches!(&formula.operation, operation::Operation::Member(member)
                if member.projection || member.scope.is_none());
            let reselect = formula.operation.is_lookup() && !fixed_member;
            if substituted || name_changed || reselect {
                let selected = select(&formula, &updated_names)?;
                let dependencies = selected
                    .inputs
                    .iter()
                    .filter_map(|input| match input {
                        Input::Cell(cell) if work.pending.contains(cell) => Some(cell.clone()),
                        _ => None,
                    })
                    .collect::<BTreeSet<_>>();
                if !dependencies.is_empty() {
                    work.wait(old, dependencies);
                    continue;
                }
                let (formula, result) = evaluate(&selected)?;
                let new = self.cell_put(&formula)?;
                self.cell_complete(&new, &result)?;
                if old != new {
                    late_names = self.cell_retarget_roots(&old, &new)?;
                    wave.replace(old.clone(), new);
                }
            }

            work.finish(&old);
            if !late_names.is_empty() {
                self.cell_sync_wave_roots(&late_names)?;
                late_names.extend(self.cell_reselect_aliases(
                    &late_names,
                    &mut select,
                    &mut evaluate,
                )?);
                // Retarget the existing users edges in the same transaction
                // before a late subscriber can revisit a newly produced Cell.
                extend_subscriptions(&mut late_names);
                self.cell_sync_wave_roots(&late_names)?;
                // A rekey can turn an earlier rejected lookup into a viable
                // candidate. Such a lookup has no selected Cell edge yet.
                // Add the checked Name's users to this same work set.
                let mut users = BTreeSet::new();
                for key in &late_names {
                    if matches!(key, NameKey::Diagnostic { .. }) {
                        continue;
                    }
                    for user in self.name_users(key)? {
                        if let User::Cell(cell) = user {
                            users.insert(cell);
                        }
                    }
                }
                updated_names.extend(late_names);
                work.add(self, users, &wave)?;
            }
        }
        if !work.pending.is_empty() {
            return Err("cycle in immutable cell users".into());
        }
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
                    |formula| {
                        let Input::Cell(input) = &formula.inputs[0] else {
                            panic!("cell input")
                        };
                        let value = super::test_value(&db.cell_result_required(input)?.value)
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
                assert!(db.cell_formula(&previous).unwrap().is_none());
            }
            assert_eq!(
                db.cell_formula(&current).unwrap().unwrap().operation,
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
                |formula| {
                    let Operation::Fixture(crate::storage::test_support::FixtureOperation(name, _)) = &formula.operation else {
                        panic!("dependent formula")
                    };
                    *calls.entry(name.clone()).or_default() += 1;
                    let mut sum = 0;
                    for input in &formula.inputs {
                        if let Input::Cell(id) = input {
                            sum += super::test_value(&db.cell_result_required(id)?.value)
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
            super::test_value(&db.cell_result_required(new_diamond).unwrap().value),
            json!(6)
        );
        // Old results remain immutable until root replacement and collection.
        assert_eq!(
            super::test_value(&db.cell_result_required(&diamond).unwrap().value),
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
                |formula| {
                    let mut formula = formula.clone();
                    formula.inputs.push(Input::Cell(candidate.clone()));
                    Ok((formula, super::test_result(json!(9))))
                },
            )
            .unwrap();
        assert_eq!(
            super::test_value(
                &db.cell_result_required(&wave.replacements[&old])
                    .unwrap()
                    .value
            ),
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
                |formula| {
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
            super::test_value(&db.cell_result_required(&b_user).unwrap().value),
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
                |_| panic!("a vacancy does not require Lua or a new Cell"),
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

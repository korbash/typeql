//! One record owns a value choice. Row context affects how a selected
//! read is reached, never the identity of the supplier in costed search.
use super::{
    suppliers, Attempt, ChoiceKey, Core, Decision, Decisions, Planner, Record, Recovery,
    RecoveryGoal, Result, Want,
};
use crate::sql::planner::{
    context::Alternatives,
    scope::{RowsId, StageInput},
    Failure, Value,
};
use crate::storage::{bindings::RecoveryOption, CellId};
use std::sync::Arc;

impl Want {
    pub(in crate::sql::planner) fn options<'a>(
        &'a self,
        recovery: &'a Recovery,
    ) -> impl Iterator<Item = RecoveryOption<'a>> {
        recovery.options(match self {
            Self::Cell(key) => RecoveryGoal::Formula(key),
            Self::Field(name) => RecoveryGoal::Field(name),
        })
    }

    pub(super) fn reads(&self, recovery: &Recovery) -> Vec<usize> {
        // Options are in read order. The cover pays for each read once,
        // regardless of the number of ways to decode a value on that row.
        let mut reads = self
            .options(recovery)
            .map(|option| option.index)
            .collect::<Vec<_>>();
        reads.dedup();
        reads
    }
}

pub(in crate::sql::planner) enum FormulaPath {
    Classify,
    Expand,
    Read,
}

impl Attempt<'_> {
    pub(in crate::sql::planner) fn recipe(
        &self,
        binding: &str,
        recovery: &Recovery,
        want: &Want,
        read: usize,
    ) -> Core<Option<CellId>> {
        self.choose_recipe(
            || ChoiceKey::Recipe(binding.into(), want.clone(), read),
            want.options(recovery)
                .filter(|option| option.index == read)
                .map(|option| option.cell.cell(self.store())),
        )
    }

    pub(super) fn choose_component_recipe(&self, choice: CellId) -> Core<Option<CellId>> {
        let options = self.store().recipe_alternatives(&choice)?;
        self.choose_recipe(|| ChoiceKey::Component(choice), options.into_iter().map(Ok))
    }

    // Demand (including the inverse keys), held fields and late reads all
    // use this same choice. A trial owns the digit by exact recipe identity.
    // Outside cost search, decode can exclude a failed cell and replan.
    pub(in crate::sql::planner) fn choose_recipe(
        &self,
        key: impl FnOnce() -> ChoiceKey,
        mut candidates: impl Iterator<Item = Core<CellId>>,
    ) -> Core<Option<CellId>> {
        if !self.compare_suppliers() {
            let query = self.recoveries.borrow();
            for candidate in candidates {
                let cell = candidate?;
                if !query.excluded(&cell) {
                    return Ok(Some(cell));
                }
            }
            return Ok(None);
        }
        let Some(first) = candidates.next().transpose()? else {
            return Ok(None);
        };
        let mut cells = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for candidate in candidates {
            crate::interrupt::planning_charge(1)?;
            let cell = candidate?;
            if cell != first && seen.insert(cell) {
                if cells.is_empty() {
                    cells.push(first);
                }
                cells.push(cell);
            }
        }
        if cells.is_empty() {
            return Ok(Some(first));
        }
        let selected = self.choose(key(), Alternatives::Recipes(cells.clone()))?;
        Ok(Some(cells[selected]))
    }

    /// Stage measures share a choice for the complete group. Other
    /// formulas open their dependencies only on the computing path.
    pub(in crate::sql::planner) fn formula_path(
        &self,
        binding: &str,
        key: CellId,
        stage: impl FnOnce() -> Core<bool>,
    ) -> Core<FormulaPath> {
        Ok(if !self.compare_suppliers() {
            FormulaPath::Classify
        } else if stage()? || self.compute_formula(binding, key)? {
            FormulaPath::Expand
        } else {
            FormulaPath::Read
        })
    }
}

impl Decision {
    pub(super) fn planned(&self, recovery: &Recovery, want: &Want) -> Option<usize> {
        match want {
            Want::Field(name) => self.source(recovery, name),
            Want::Cell(key) => self.cells.get(key).copied().flatten(),
        }
    }

    // Some(None) explicitly computes the formula, even when held by the rows.
    fn known(
        &self,
        want: &Want,
        reads: &[usize],
        held: usize,
        costed: bool,
    ) -> Option<Option<usize>> {
        let local = !costed && reads.contains(&held);
        match want {
            Want::Field(name) => {
                if let Some(&read) = self.fields.get(name) {
                    return Some(Some(read));
                }
                if local {
                    return Some(Some(held));
                }
                if !costed && self.demand.contains(want) {
                    return self.preferred(reads).map(Some);
                }
                None
            }
            Want::Cell(key) => self
                .cells
                .get(key)
                .map(|read| read.map(|source| if local { held } else { source })),
        }
    }
}

pub(in crate::sql::planner) enum ValueRead {
    Unavailable,
    Compute,
    Read {
        index: usize,
        implementation: CellId,
    },
}

impl Planner<'_> {
    /// Keep a failed component local to its alternatives. Decoding the
    /// chosen cell registers that exact implementation for a possible retry.
    pub(in crate::sql::planner) fn decode_component(
        &mut self,
        choice: CellId,
        rows: RowsId,
    ) -> Result<Value> {
        let Some(cell) = self.attempt.choose_component_recipe(choice)? else {
            return Err(Failure::NoStorage {
                message: super::super::recoveries::storage_message(
                    self.attempt.request.max_lag,
                    "a component of the physical recipe",
                ),
                population: String::new(),
                definition: None,
            });
        };
        self.decode(&cell, rows)
    }

    fn missing_recipe(&self, record: &Record, want: &Want) -> Failure {
        Failure::NoStorage {
            message: super::super::recoveries::storage_message(
                self.attempt.request.max_lag,
                &format!("{want:?}"),
            ),
            population: record.binding.clone(),
            definition: None,
        }
    }

    /// Identities are pinned to each side of the join. They still share
    /// the recipe choice of a normal field read on that same source.
    pub(in crate::sql::planner) fn identity_recipe(
        &mut self,
        record: &Record,
        read: usize,
        name: &str,
    ) -> Result<CellId> {
        self.fixed_field(record, read, name)?
            .ok_or_else(|| self.missing_recipe(record, &Want::Field(name.into())))
    }

    /// A joined prototype has no authority to open another read. A field
    /// absent here may be supplied by another binding of these rows, but
    /// an exhausted recipe of this read still signals NoStorage for retry.
    pub(in crate::sql::planner) fn fixed_field(
        &mut self,
        record: &Record,
        read: usize,
        name: &str,
    ) -> Result<Option<CellId>> {
        let want = Want::Field(name.to_owned());
        let recipes = self.value_recipes(record, &want)?;
        if !recipes.iter().any(|(index, _)| *index == read) {
            return Ok(None);
        }
        self.implementation(record, read, &want, &recipes).map(Some)
    }

    fn implementation(
        &self,
        record: &Record,
        index: usize,
        want: &Want,
        recipes: &[(usize, CellId)],
    ) -> Result<CellId> {
        let selected = self.attempt.choose_recipe(
            || ChoiceKey::Recipe(record.binding.clone(), want.clone(), index),
            recipes
                .iter()
                .filter(|(read, _)| *read == index)
                .map(|(_, cell)| Ok(*cell)),
        )?;
        selected.ok_or_else(|| self.missing_recipe(record, want))
    }

    /// The read of `record` whose table population is `key`, read on rows
    /// that hold read `held` (a column of another table of the record): a
    /// read outside the decision is a miss.
    pub(in crate::sql::planner) fn population_read(
        &mut self,
        record: &Record,
        held: usize,
        key: &str,
    ) -> Result<Option<usize>> {
        let mut matches = Vec::new();
        for (index, read) in record.recovery.reads.iter().enumerate() {
            if self.read_key(&read.population)?.as_deref() == Some(key) {
                matches.push(index);
                if !self.attempt.compare_suppliers() {
                    break;
                }
            }
        }
        let index = match matches.as_slice() {
            [] => return Ok(None),
            [only] if !self.attempt.compare_suppliers() => *only,
            _ => {
                matches[self.attempt.choose_read(
                    ChoiceKey::Population(record.binding.clone(), key.into()),
                    &matches,
                )?]
            }
        };
        if index != held && !record.decision.reads.contains(&index) {
            self.materialization_misses += 1;
        }
        Ok(Some(index))
    }

    /// Resolve recipes once on the selected, freshness-filtered record.
    fn value_recipes(&mut self, record: &Record, want: &Want) -> Result<Arc<[(usize, CellId)]>> {
        let address = (record.binding.clone(), want.clone());
        if let Some(known) = self.value_recipes.get(&address) {
            return Ok(known.clone());
        }
        let mut recipes = Vec::new();
        for option in want.options(&record.recovery) {
            recipes.push((option.index, option.cell.cell(self.store)?));
        }
        let recipes: Arc<[(usize, CellId)]> = recipes.into();
        self.value_recipes.insert(address, recipes.clone());
        Ok(recipes)
    }

    pub(in crate::sql::planner) fn value_read(
        &mut self,
        rows: RowsId,
        record: &Record,
        held: Option<usize>,
        want: &Want,
    ) -> Result<ValueRead> {
        let recipes = self.value_recipes(record, want)?;
        if recipes.is_empty() {
            return Ok(ValueRead::Unavailable);
        }
        let Some(held) = held else {
            // A joined read alone carries no record to join by identity.
            self.materialization_misses += 1;
            return Ok(ValueRead::Compute);
        };
        let mut reads = recipes.iter().map(|(index, _)| *index).collect::<Vec<_>>();
        reads.dedup();
        let decision = &record.decision;
        let costed = self.attempt.compare_suppliers();
        let source = match decision.known(want, &reads, held, costed) {
            Some(source) => source,
            None => {
                self.materialization_misses += 1;
                self.late_source(rows, record, held, want, &reads)?
            }
        };
        let Some(index) = source else {
            return Ok(ValueRead::Compute);
        };
        let implementation = self.implementation(record, index, want, &recipes)?;
        Ok(ValueRead::Read {
            index,
            implementation,
        })
    }

    fn late_source(
        &self,
        rows: RowsId,
        record: &Record,
        held: usize,
        want: &Want,
        reads: &[usize],
    ) -> Result<Option<usize>> {
        let decision = &record.decision;
        if self.attempt.compare_suppliers() {
            if let Want::Cell(key) = want {
                if matches!(
                    self.attempt
                        .formula_path(&record.binding, *key, || Ok(false))?,
                    FormulaPath::Expand
                ) {
                    return Ok(None);
                }
            }
            return Ok(Some(suppliers::supplier(
                &record.binding,
                decision.enumerator,
                want,
                reads,
                &mut |key, options| self.attempt.choose_read(key, options),
            )?));
        }
        let joined = |index: &usize| {
            self.joined_reads
                .get(&rows)
                .is_some_and(|set| set.contains(&record.recovery.reads[*index].binding))
        };
        Ok(match want {
            Want::Field(_) => decision
                .preferred(reads)
                .or_else(|| reads.iter().copied().find(joined))
                .or_else(|| reads.first().copied()),
            Want::Cell(_) if reads.contains(&held) => Some(held),
            Want::Cell(_) => reads
                .iter()
                .copied()
                .find(|index| decision.reads.contains(index) || joined(index)),
        })
    }
}

impl Decisions {
    /// A newly observed reader reopens the entire group in demand.
    pub(in crate::sql::planner) fn served_measure(
        &self,
        stage: &StageInput,
        function: &CellId,
    ) -> Result<Option<(String, Want)>> {
        let population = stage.population();
        let Some(binding) = self.stages.get(population) else {
            return Ok(None);
        };
        let served = &self.records[binding].stages[population];
        let want = served
            .measures
            .get(function)
            .ok_or(Failure::LateMeasure(*function))?;
        Ok(Some((served.image.clone(), want.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::planner::materializations::StageDemand;
    use std::collections::BTreeMap;

    fn decision() -> Decision {
        Decision {
            enumerator: 0,
            reads: vec![0, 1],
            fields: Default::default(),
            cells: Default::default(),
            demand: Default::default(),
            stages: Default::default(),
        }
    }

    #[test]
    fn held_recipe_never_overrides_explicit_computation_or_costed_supplier() {
        let key = CellId::fixture("Deal.buyer.country");
        let want = Want::Cell(key);
        let mut d = decision();
        assert_eq!(d.known(&want, &[0, 1], 1, true), None);
        d.cells.insert(key, None);
        for costed in [true, false] {
            assert_eq!(d.known(&want, &[0, 1], 1, costed), Some(None));
        }
        d.cells.insert(key, Some(0));
        assert_eq!(d.known(&want, &[0, 1], 1, false), Some(Some(1)));
        assert_eq!(d.known(&want, &[0, 1], 1, true), Some(Some(0)));
        d.fields.insert("country".into(), 0);
        assert_eq!(
            d.known(&Want::Field("country".into()), &[0, 1], 1, true),
            Some(Some(0))
        );
    }

    #[test]
    fn late_measure_reopens_the_group_instead_of_mixing_stored_and_computed_columns() {
        let stage = StageInput::Group("by buyer".into());
        let group = stage.population().to_owned();
        let sum = CellId::fixture("sum");
        let count = CellId::fixture("count");
        let mut d = decision();
        let want = Want::Field("amount".into());
        d.stages.insert(
            group.clone(),
            StageDemand {
                image: "buyers".into(),
                measures: BTreeMap::from([(sum, want.clone())]),
            },
        );
        let store = crate::storage::Store::memory().unwrap();
        let attempt = Attempt::new(
            crate::sql::planner::QueryContext::direct(&store),
            Some(Default::default()),
        );
        let mut passes = 0;
        let result = attempt.with_readers(|_, late| {
            passes += 1;
            // Each pass decides from all requested measures. Only the
            // original single-measure demand fits this stored group.
            let mut decisions = Decisions::default();
            if late.iter().all(|cell| d.stages[&group].measures.contains_key(cell))
                && attempt.stage_stored(&group, "totals", "buyers")?
            {
                decisions.stages.insert(group.clone(), "totals".into());
                decisions.records.insert("totals".into(), d.clone());
                assert!(matches!(decisions.served_measure(&stage,&sum),Ok(Some((_,field))) if field==want));
            } else {
                assert_eq!(late.iter().copied().collect::<Vec<_>>(), [count]);
            }
            Ok([decisions.served_measure(&stage, &sum)?, decisions.served_measure(&stage, &count)?])
        });
        assert!(matches!(result, Ok([None, None])));
        assert_eq!(passes, 2);
    }
}

//! A chain on a fact can be read from a table of an intermediate fact.
//! Demand and translation must take the same split, with the same stored
//! cell as a direct request on that population.
use super::super::{materializations::FormulaPath, Attempt, Failure, Planner};
use crate::{
    recoverability::application_paths,
    semantic_plan::{values::Value, Expr},
    storage::{cell_operation::Operation, CellFormula, CellId, CellOverlay, ReadCells},
    CoreError,
};

#[derive(Clone, Copy)]
pub(in crate::sql::planner) struct Continuation {
    pub receiver: CellId,
    pub function: CellId,
}

/// Both normal demand and late translation resolve through the index
/// of the selected, freshness-filtered record.
pub(in crate::sql::planner) trait PathRecords {
    type Error: From<CoreError>;
    fn overlay(&self) -> CellOverlay<'_>;
    fn stored_path(
        &mut self,
        population: &str,
        path: &[CellId],
    ) -> Result<Option<(String, CellId)>, Self::Error>;
}

impl PathRecords for Planner<'_> {
    type Error = Failure;

    fn overlay(&self) -> CellOverlay<'_> {
        CellOverlay {
            store: self.store,
            local: self.fetch.local,
        }
    }

    fn stored_path(
        &mut self,
        population: &str,
        path: &[CellId],
    ) -> Result<Option<(String, CellId)>, Failure> {
        let Some(record) = self.record(population)? else {
            return Ok(None);
        };
        // A late probe cannot extend the already frozen reader overlay.
        // Ordinary declarations and their dependencies are in the store.
        let mut cells = if path.iter().any(|key| self.fetch.local.contains_key(key)) {
            self.fetch.local.clone()
        } else {
            Default::default()
        };
        let found = record
            .index
            .stored_path(path, self.store, &mut cells, &mut self.evaluator)?;
        Ok(found.map(|key| (record.binding.clone(), key)))
    }
}

impl Attempt<'_> {
    pub(in crate::sql::planner) fn stored_continuation<R: PathRecords>(
        &self,
        id: CellId,
        formula: &CellFormula,
        expr: &Expr,
        records: &mut R,
    ) -> Result<Option<Continuation>, R::Error> {
        if !matches!(formula.operation, Operation::Member(_)) {
            return Ok(None);
        }
        if let Some(&known) = self.recoveries.borrow().continuations.get(&id) {
            return Ok(known);
        }
        // Direct applications on a set delegate to the metric's own
        // cell. Avoid expanding the declaration here a second time.
        if let Expr::Apply { receiver, .. } = expr {
            if !matches!(
                records.overlay().cell(receiver)?.result.value,
                Value::Metric(_)
            ) {
                return Ok(None);
            }
        }
        let choice = self.choose_continuation(id, records)?;
        self.recoveries
            .borrow_mut()
            .continuations
            .insert(id, choice);
        Ok(choice)
    }

    fn choose_continuation<R: PathRecords>(
        &self,
        id: CellId,
        records: &mut R,
    ) -> Result<Option<Continuation>, R::Error> {
        // Try the longest stored suffix first. The last, one-step
        // application is already handled by ordinary metric translation.
        for path in application_paths(id, &mut records.overlay())?.rev() {
            if path.path().len() < 2 {
                continue;
            }
            let Some(proof) = path.applicability(&mut records.overlay())? else {
                continue;
            };
            // The suffix proof is for present references only. If the
            // first declaration can observe a null argument, keep the
            // original application and its exact domain test on that path.
            let null = crate::semantic_plan::Type::builtin(
                crate::semantic_plan::identity::BuiltinKind::Null,
            );
            if !proof.declaration.upper().disjoint(&null)? {
                if let crate::semantic_plan::values::StaticType::Metric(receiver) =
                    &records.overlay().cell(&path.receiver)?.result.r#type
                {
                    if !receiver.result.disjoint(&null)? {
                        continue;
                    }
                }
            }
            // Search on the declaration population, but keep the exact receiver.
            // Its recovery still checks membership before applying the suffix.
            let Some((binding, key)) =
                records.stored_path(proof.declaration.population().address(), path.path())?
            else {
                continue;
            };
            // Computing this suffix leaves the next split and ordinary
            // application available, including their original guards.
            let expand = match self.formula_path(&binding, key, || Ok(false))? {
                FormulaPath::Classify => self.recoveries.borrow_mut().expand_continuation(id, key),
                FormulaPath::Expand => true,
                FormulaPath::Read => false,
            };
            if !expand {
                return Ok(Some(Continuation {
                    receiver: path.receiver,
                    function: key,
                }));
            }
        }
        Ok(None)
    }
}

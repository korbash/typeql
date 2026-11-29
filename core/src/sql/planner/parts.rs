//! Decisions of the narrowing engine on the facts of a part of a recovered
//! union: which branches of a `case` they take, and whether they belong to
//! a population.
use super::{Planner, Result};
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::{Source, Value as Plan};
use crate::semantic_plan::Expr;
use crate::storage::CellFormula;

impl Planner<'_> {
    /// The branches of a `case` that the facts of `part` can take, and the
    /// default: a branch whose condition does not meet `true` on them is left
    /// out; one whose condition is always `true` is the default.
    pub(super) fn part_branches<'e>(
        &mut self,
        formula: &CellFormula,
        branches: &'e [crate::formula::Branch<Expr>],
        default: &'e Expr,
        part: &super::scope::Part,
        rows: super::scope::RowsId,
    ) -> Result<(Vec<&'e crate::formula::Branch<Expr>>, &'e Expr)> {
        let conditions = branches
            .iter()
            .map(|branch| &branch.when)
            .collect::<Vec<_>>();
        let types = self.evaluator.expression_types_assuming(
            &conditions,
            &part.assumption(),
            &mut self.fetch,
        )?;
        let truth =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool)
                .literal(&true.into())?;
        let mut kept = Vec::new();
        for (branch, dtype) in branches.iter().zip(types) {
            let decided = match dtype {
                Some(dtype) if dtype.disjoint(&truth)? => Some(false),
                Some(dtype) if dtype.subtype(&truth)? => Some(true),
                _ => self.part_membership(formula, &branch.when, part, rows)?,
            };
            match decided {
                Some(false) => {}
                Some(true) => return Ok((kept, &branch.then_value)),
                None => kept.push(branch),
            }
        }
        Ok((kept, default))
    }

    /// Whether the facts of `part` are in the population a membership
    /// condition `x:is(P)` on the current fact tests, when the part decides
    /// it.
    fn part_membership(
        &mut self,
        formula: &CellFormula,
        when: &Expr,
        part: &super::scope::Part,
        rows: super::scope::RowsId,
    ) -> Result<Option<bool>> {
        let Expr::Node(node) = when else {
            return Ok(None);
        };
        // A decided membership is not null: `COALESCE(m, …)` is `m`.
        if let ExpressionKind::Coalesce { arguments } = &node.kind {
            return match arguments.first() {
                Some(first) => self.part_membership(formula, first, part, rows),
                None => Ok(None),
            };
        }
        let ExpressionKind::InQuery {
            value,
            candidate_source,
            ..
        } = &node.kind
        else {
            return Ok(None);
        };
        self.part_member(formula, value, candidate_source, part, rows)
    }

    /// Whether the current fact (`value` naming its set) of `part` belongs to
    /// the population of `candidate`, when the part decides it.
    pub(super) fn part_member(
        &mut self,
        formula: &CellFormula,
        value: &Expr,
        candidate: &Source,
        part: &super::scope::Part,
        rows: super::scope::RowsId,
    ) -> Result<Option<bool>> {
        let set_fact = match value {
            Expr::Input(subject) => matches!(self.fetch().read(subject)?.1.value, Plan::Set { .. }),
            _ => false,
        };
        if !set_fact {
            let (value_formula, value) = self.resolved(formula, value)?;
            let Expr::Node(node) = value else {
                return Ok(None);
            };
            let ExpressionKind::Field { plan, name } = &node.kind else {
                return Ok(None);
            };
            let key = self.population_key(plan, &value_formula)?;
            // A population's inclusion does not identify the value's fact.
            // Its field must read the current rows directly, rather than a
            // symbolic tuple or a fact reached through another binding.
            if self.rows(rows).optional
                || name != crate::model::FACT_IDENTITY
                || !matches!(
                    self.rows(rows).binding(&key),
                    Some(
                        super::scope::Binding::Read { .. }
                            | super::scope::Binding::Recovered { .. }
                            | super::scope::Binding::Value { .. }
                    )
                )
                || self.evaluator.population_membership(
                    &value_formula,
                    plan,
                    &part.assumption(),
                    &mut self.fetch,
                )? != Some(true)
            {
                return Ok(None);
            }
        }
        // The population of a set named by its cell, keyed by that set's own
        // source as the parts are.
        let (formula, candidate) = match candidate {
            Source::Input(cell) => {
                let (set_formula, set) = self.fetch().read(cell)?;
                match crate::semantic_plan::values::population_of(set.value) {
                    Some(source) => (set_formula, source),
                    None => (formula.clone(), candidate.clone()),
                }
            }
            _ => (formula.clone(), candidate.clone()),
        };
        let key = self.population_key(&candidate, &formula)?;
        if let Some(inside) = part.population.contains(&key) {
            return Ok(Some(inside));
        }
        let assumption = part.assumption();
        if let Some(decided) = self.evaluator.population_membership(
            &formula,
            &candidate,
            &assumption,
            &mut self.fetch,
        )? {
            return Ok(Some(decided));
        }
        // Recovery records describe the member populations without building
        // any selects. The engine decides membership in each of them.
        let Some((_, recovery)) = self.store.selected_recovery(&key)? else {
            return Ok(None);
        };
        if recovery.parts.is_empty() {
            return Ok(None);
        }
        let mut all_outside = true;
        for member in &recovery.parts {
            let cell = member.population.cell(self.store)?;
            let (formula, value) = self.fetch().read(&cell)?;
            let Some(source) = crate::semantic_plan::values::population_of(value.value) else {
                return Ok(None);
            };
            match self.evaluator.population_membership(
                &formula,
                &source,
                &assumption,
                &mut self.fetch,
            )? {
                Some(true) => return Ok(Some(true)),
                Some(false) => {}
                None => all_outside = false,
            }
        }
        Ok(all_outside.then_some(false))
    }
}

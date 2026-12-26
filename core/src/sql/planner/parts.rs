//! Decisions of the narrowing engine on the facts of a part of a recovered
//! union: which branches of a `case` they take, and whether they belong to
//! a population.
use std::sync::Arc;
use super::{scope::RowsId, Planner, Result};
use crate::formula::ExpressionKind;
use crate::semantic_plan::domains::Decision;
use crate::semantic_plan::evaluation::Refinement;
use crate::semantic_plan::values::{reads_conditional, Source, Value as Plan};
use crate::semantic_plan::{Expr, Type};
use crate::storage::{CellFormula, CellId};

/// A fixed scalar carrier can represent an open range after literal exclusions.
/// A variant or a value proof still needs the exact logical range.
fn fixed_carrier(clean: &Type) -> bool {
    use crate::sql::scalar::PhysicalType;
    // Null has already been removed. The choice between two scalar
    // carriers (e.g. integer and decimal) cannot make a variant.
    clean.storage_kind().and_then(|kind| PhysicalType::logical(kind))
        .is_ok_and(|carrier| carrier != PhysicalType::Variant)
}

impl Planner<'_> {
    /// Keep a type-changing filter on its reading rows.
    pub(super) fn premise(&mut self, rows: RowsId, condition: &Expr, accepted: bool) -> Result<RowsId> {
        let Some(predicate) = self.predicate_on_rows(rows, condition)? else {
            return Ok(rows);
        };
        if self.rows(rows).premises.contains(predicate, accepted) {
            return Ok(rows);
        }
        let mut premises = self.rows(rows).premises.clone();
        let implication = self.evaluator.assume_predicate(
            predicate, accepted, premises.facts_mut(), &mut self.fetch, |_| false,
        )?;
        if implication == Refinement::Same { return Ok(rows); }
        premises.record(predicate, accepted);
        Ok(self.derive(rows, super::RowChange::Assume { predicate, accepted, premises }))
    }

    pub(super) fn branch_premise(
        &mut self,
        rows: RowsId,
        condition: &Expr,
        accepted: bool,
    ) -> Result<RowsId> {
        let Some(predicate) = self.predicate_on_rows(rows, condition)? else {
            return Ok(rows);
        };
        if self.rows(rows).premises.contains(predicate, accepted) {
            return Ok(rows);
        }
        let key = (rows, predicate, accepted);
        if let Some(&known) = self.branch_rows.get(&key) { return Ok(known); }
        let mut context = self.rows(rows).clone();
        let implication = self.evaluator.assume_predicate(
            predicate, accepted, Arc::make_mut(&mut context.branch_types), &mut self.fetch, fixed_carrier,
        )?;
        if implication == Refinement::Same { return Ok(rows); }
        // A missing LEFT JOIN row can reject the condition even when
        // every present fact satisfies it.
        context.impossible |= implication == Refinement::Unreachable && (accepted || !context.optional);
        context.branch_start = Some(context.branch_start.unwrap_or(rows));
        let next = self.add_rows(context);
        self.branch_rows.insert(key, next);
        Ok(next)
    }

    fn predicate_on_rows(&mut self, rows: RowsId, condition: &Expr) -> Result<Option<CellId>> {
        match condition {
            Expr::Input(predicate) => Ok(Some(*predicate)),
            Expr::Apply { function, receiver } => {
                let (formula, value) = self.fetch().read(receiver)?;
                let Some(source) = crate::semantic_plan::values::population_of(value.value) else {
                    return Ok(None);
                };
                let key = self.population_key(&source, &formula)?;
                Ok(matches!(self.rows(rows).binding(&key),
                    Some(super::scope::Binding::Read { .. } | super::scope::Binding::Recovered(_)))
                    .then_some(*function))
            }
            _ => Ok(None),
        }
    }

    /// CASE decisions specialize a translation only through the types of its
    /// immediate reads. A reader of an input whose type did not narrow uses
    /// the ordinary translation of that input.
    pub(super) fn reading_rows(
        &mut self,
        cell: CellId,
        rows: super::scope::RowsId,
    ) -> Result<(super::scope::RowsId, std::sync::Arc<[(CellId, super::scope::NarrowedRead)]>)> {
        let Some(start) = self.rows(rows).branch_start else {
            return Ok((rows, std::sync::Arc::from([])));
        };
        let inputs = if let Some(known) = self.direct_inputs.get(&cell) {
            known.clone()
        } else {
            let (_, completed) = self.fetch().read(&cell)?;
            let mut cells = Vec::new();
            if let Plan::Metric(metric) = &completed.value {
                metric.expression.visit_inputs(&mut |input| {
                    if *input != cell { cells.push(*input); }
                    Ok(())
                })?;
            }
            cells.sort_unstable();
            cells.dedup();
            let inputs: std::sync::Arc<[CellId]> = cells.into();
            self.direct_inputs.insert(cell, inputs.clone());
            inputs
        };
        let mut narrowed = Vec::new();
        for input in std::iter::once(cell).chain(inputs.iter().copied()) {
            if let Some(dtype) = self.branch_input_type(input, rows)? {
                narrowed.push((input, dtype));
            }
        }
        Ok((start, narrowed.into()))
    }

    pub(super) fn input_rows(
        &mut self,
        cell: CellId,
        rows: super::scope::RowsId,
    ) -> Result<super::scope::RowsId> {
        let Some(base) = self.rows(rows).branch_start else { return Ok(rows); };
        if self.rows(rows).impossible || self.branch_input_type(cell, rows)?.is_some() {
            Ok(rows)
        } else {
            Ok(base)
        }
    }

    fn branch_input_type(&mut self, cell: CellId, rows: super::scope::RowsId) -> Result<Option<super::scope::NarrowedRead>> {
        if let Some(known) = self.narrowed_inputs.get(&(cell, rows)) {
            return Ok(known.clone());
        }
        let Some(base) = self.rows(rows).branch_start else { return Ok(None); };
        let narrowed = if let Some(declared) = self.declared_value_type(&cell)? {
            if self.branch_can_change_type(cell, base, rows)? {
                let on_base = self.type_on_rows(&cell, declared.clone(), base)?;
                let on_branch = self.type_on_rows(&cell, declared, rows)?;
                (on_base != on_branch).then_some(on_branch)
            } else {
                None
            }
        } else {
            None
        };
        let identity = self.narrowed_identity_type(cell, base, rows)?;
        let narrowed = (narrowed.is_some() || identity.is_some()).then_some(super::scope::NarrowedRead {
            value: narrowed,
            identity,
        });
        self.narrowed_inputs.insert((cell, rows), narrowed.clone());
        Ok(narrowed)
    }

    /// Alongside the tested subject and projections, the test can decide
    /// the applicability of another property read on the same fact.
    fn branch_can_change_type(
        &mut self,
        cell: CellId,
        base: super::scope::RowsId,
        rows: super::scope::RowsId,
    ) -> Result<bool> {
        use std::sync::Arc;
        let branch = self.rows(rows);
        let base = self.rows(base);
        let same_filters = branch.same_premises(base);
        if !same_filters || branch.optional != base.optional
            || branch.part.as_ref().map(Arc::as_ptr) != base.part.as_ref().map(Arc::as_ptr)
        {
            return Ok(true);
        }
        if branch.branch_types.is_empty() {
            return Ok(false);
        }
        if reads_conditional(&cell, &mut self.fetch)? {
            return Ok(true);
        }
        if !self.rows(rows).branch_types.has_type_bounds() {
            return Ok(false);
        }
        let term = crate::semantic_plan::subject::term(&cell, &mut self.fetch)?;
        Ok(self.rows(rows).branch_types.affects(&term))
    }

    pub(super) fn declared_value_type(&mut self, cell: &CellId) -> Result<Option<Type>> {
        use crate::semantic_plan::values::StaticType;
        if let Some(known) = self.cell_types.get(cell) { return Ok(known.clone()); }
        let dtype = match self.fetch().read(cell)?.1.r#type {
            StaticType::Metric(metric) => Some(metric.result),
            StaticType::Literal(dtype) | StaticType::Set(dtype) => Some(dtype),
            _ => None,
        };
        self.cell_types.insert(*cell, dtype.clone());
        Ok(dtype)
    }

    /// The value type that a scalar operation can rely on here.
    pub(super) fn operand_type(&mut self, operand: &Expr, rows: Option<super::scope::RowsId>) -> Result<Option<Type>> {
        let (cell, actual_rows) = match operand {
            Expr::Input(cell) => (cell, true),
            Expr::Apply { function, .. } => (function, false),
            _ => return Ok(None),
        };
        let Some(dtype) = self.declared_value_type(cell)? else { return Ok(None); };
        match rows.filter(|_| actual_rows) {
            Some(rows) => {
                let dtype = self.type_on_rows(cell, dtype, rows)?;
                if !self.rows(rows).optional && self.rows(rows).branch_types.has_exclusions() {
                    let term = crate::semantic_plan::subject::term(cell, &mut self.fetch)?;
                    Ok(Some(self.rows(rows).branch_types.narrow(&term, dtype, |_| false)?))
                } else {
                    Ok(Some(dtype))
                }
            }
            None => Ok(Some(dtype)),
        }
    }

    /// Whether the type of `operand` proves `proves` where it is read: its
    /// declared type (of a stored property or of the formula's domain) or
    /// its type narrowed on `rows`. A type promises something of facts, not
    /// of the rows of a table or of a filter's input, and SQL fixes no order
    /// between the condition that makes a row a fact and the operation (one
    /// `WHERE`, a pair select, `ON`, a CTE boundary). So a proven operation
    /// keeps a form that is total or classified as failing, which placement
    /// guards; only a literal permits a form without a test.
    pub(super) fn operand_proof(
        &mut self,
        operand: &Expr,
        rows: super::scope::RowsId,
        proves: impl Fn(&Type) -> std::result::Result<bool, crate::CoreError>,
    ) -> Result<bool> {
        let Some(declared) = self.operand_type(operand, None)? else {
            return Ok(false);
        };
        if proves(&declared)? {
            return Ok(true);
        }
        match self.operand_type(operand, Some(rows))? {
            Some(narrowed) => Ok(proves(&narrowed)?),
            None => Ok(false),
        }
    }

    pub(super) fn type_on_rows(&mut self, cell: &crate::storage::CellId,
        declared: Type, rows: super::scope::RowsId,
    ) -> Result<Type> {
        let context = self.rows(rows);
        if context.part.is_none() && context.premises.is_empty()
            && context.branch_start.is_none() && !context.optional {
            return Ok(declared);
        }
        let key = (*cell, rows);
        if let Some(known) = self.types_on_rows.get(&key) { return Ok(known.clone()); }
        let shared = context.branch_start.filter(|&start| {
            let base = self.rows(start);
            context.same_premises(base)
                && context.part.as_ref().map(Arc::as_ptr) == base.part.as_ref().map(Arc::as_ptr)
                && context.optional == base.optional
        });
        let (part, optional) = (context.part.clone(), context.optional);
        let premises = context.premises.clone();
        let branch_types = context.branch_types.clone();
        let (base, filtered) = if !branch_types.is_empty() && reads_conditional(cell, &mut self.fetch)? {
            // A branch and its base can each prove only part of a when.
            // The base result type alone would discard those premises.
            (declared, Some((premises.facts(), part.as_ref().map(|p| p.assumption()))))
        } else if let Some(start) = shared {
            (self.type_on_rows(cell, declared, start)?, None)
        } else if !premises.is_empty() {
            (declared, Some((premises.facts(), part.as_ref().map(|p| p.assumption()))))
        } else if let Some(part) = &part {
            (self.assuming(&[*cell], part)?.pop().flatten().unwrap_or(declared), None)
        } else {
            (declared, None)
        };
        let mut dtype = self.evaluator.type_at_read(
            *cell, base, filtered, &branch_types, &mut self.fetch, fixed_carrier,
        )?;
        if optional {
            dtype = dtype.union(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))?;
        }
        self.types_on_rows.insert(key, dtype.clone());
        Ok(dtype)
    }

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
            let decided = match Decision::selected(dtype.as_ref(), &truth)? {
                Decision::Unknown => self.part_membership(formula, &branch.when, part, rows)?,
                decision => decision.known(),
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
                            | super::scope::Binding::Recovered(_)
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
        if let Some(inside) = part.population.as_ref().and_then(|population| population.contains(&key)) {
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
        let Some((_, recovery)) = self.attempt.recovery(&key)? else {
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

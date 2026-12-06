//! Decisions of the narrowing engine on the facts of a part of a recovered
//! union: which branches of a `case` they take, and whether they belong to
//! a population.
use super::{Planner, Result};
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::{Source, Value as Plan};
use crate::semantic_plan::{Expr, Type};
use crate::storage::{CellFormula, CellId};

#[derive(Clone)]
pub(super) struct PredicateBound {
    term: crate::recoverability::Term,
    bound: Type,
    ancestors: Vec<(crate::recoverability::Term, Type)>,
}

impl Planner<'_> {
    /// Keep a type-changing predicate on its reading rows. The semantic
    /// engine supplies the predicate range, including the null case.
    pub(super) fn premise(&mut self, rows: super::scope::RowsId, condition: &Expr, accepted: bool)
        -> Result<super::scope::RowsId>
    {
        self.add_premise(rows, condition, accepted, false)
    }

    pub(super) fn branch_premise(
        &mut self,
        rows: super::scope::RowsId,
        condition: &Expr,
        accepted: bool,
    ) -> Result<super::scope::RowsId> {
        self.add_premise(rows, condition, accepted, true)
    }

    fn add_premise(
        &mut self,
        rows: super::scope::RowsId,
        condition: &Expr,
        accepted: bool,
        branch: bool,
    ) -> Result<super::scope::RowsId>
    {
        let predicate = match condition {
            Expr::Input(predicate) => *predicate,
            Expr::Apply { function, receiver } => {
                let (formula, value) = self.fetch().read(receiver)?;
                let Some(source) = crate::semantic_plan::values::population_of(value.value) else {
                    return Ok(rows);
                };
                let key = self.population_key(&source, &formula)?;
                if !matches!(self.rows(rows).binding(&key),
                    Some(super::scope::Binding::Read { .. } | super::scope::Binding::Recovered { .. })) {
                    return Ok(rows);
                }
                *function
            }
            _ => return Ok(rows),
        };
        if self.rows(rows).premises.iter().any(|premise| {
            premise.predicate == predicate && premise.accepted == accepted
        }) {
            return Ok(rows);
        }
        if !branch {
            let Some(PredicateBound { term, bound, .. }) =
                self.predicate_bound(predicate, accepted, false)?
            else {
                return Ok(rows);
            };
            let part = self.rows(rows).part.as_ref().map(|part| part.population.clone());
            let premise = std::sync::Arc::new(super::scope::Premise {
                predicate,
                accepted,
                branch,
                about: crate::semantic_plan::evaluation::Assumption {
                    facts: Some((term, bound)),
                    part,
                },
            });
            let address = format!("filter predicate:{predicate:?}:{accepted}");
            return Ok(self.derive(rows, address, |context| context.premises.push(premise)));
        }
        let base = self.rows(rows).branch_start.unwrap_or(rows);
        let first = self.rows(base).premises.len();
        let previous = &self.rows(rows).premises[first..];
        let decision = (predicate, accepted);
        let mut decisions: Vec<_> = previous.iter().map(|p| (p.predicate, p.accepted)).collect();
        decisions.push(decision);
        decisions.sort_unstable();
        let key = (base, decisions);
        if let Some(known) = self.branch_rows.get(&key) { return Ok(*known); }

        let proof = if let Some(known) = self.branch_bounds.get(&decision) {
            known.clone()
        } else {
            let proof = self.predicate_bound(predicate, accepted, true)?;
            self.branch_bounds.insert(decision, proof.clone());
            proof
        };
        let Some(PredicateBound { term, bound, mut ancestors }) = proof else {
            return Ok(rows);
        };
        let mut premises = self.rows(rows).premises[first..].to_vec();
        let part = self.rows(rows).part.as_ref().map(|part| part.population.clone());
        premises.push(std::sync::Arc::new(super::scope::Premise {
            predicate,
            accepted,
            branch,
            about: crate::semantic_plan::evaluation::Assumption {
                facts: Some((term.clone(), bound.clone())),
                part,
            },
        }));
        premises.sort_unstable_by_key(|premise| (premise.predicate, premise.accepted));
        let mut impossible = self.rows(rows).impossible;
        let mut types = self.rows(rows).branch_types.to_vec();
        ancestors.push((term, bound));
        for (subject, bound) in ancestors {
            if let Some((_, current)) = types.iter_mut().find(|(term, _)| term == &subject) {
                *current = current.restrict(&bound)?;
                impossible |= current.is_empty()?;
            } else {
                impossible |= bound.is_empty()?;
                types.push((subject, bound));
            }
        }
        let mut context = self.rows(base).clone();
        context.premises.extend(premises);
        context.branch_start = Some(base);
        context.branch_types = types.into();
        context.impossible = impossible;
        let rows = self.add_rows(context);
        self.branch_rows.insert(key, rows);
        Ok(rows)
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

    /// A branch restriction changes the type only of its subject or a
    /// projection of that subject. Shared base assumptions need no proof
    /// just to establish that they agree with themselves.
    fn branch_can_change_type(
        &mut self,
        cell: CellId,
        base: super::scope::RowsId,
        rows: super::scope::RowsId,
    ) -> Result<bool> {
        use crate::semantic_plan::evaluation::projection_relative_to;
        use std::sync::Arc;
        let branch = self.rows(rows);
        let base = self.rows(base);
        let same_filters = branch.premises.iter().filter(|premise| !premise.branch).map(Arc::as_ptr)
            .eq(base.premises.iter().filter(|premise| !premise.branch).map(Arc::as_ptr));
        if !same_filters || branch.optional != base.optional
            || branch.part.as_ref().map(Arc::as_ptr) != base.part.as_ref().map(Arc::as_ptr)
        {
            return Ok(true);
        }
        if branch.branch_types.is_empty() {
            return Ok(false);
        }
        let term = crate::recoverability::term(&cell, &mut self.fetch)?;
        Ok(self.rows(rows).branch_types.iter().any(|(subject, _)| {
            projection_relative_to(&term, subject, &mut Vec::new())
        }))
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

    fn predicate_bound(
        &mut self,
        predicate: CellId,
        accepted: bool,
        branch: bool,
    ) -> Result<Option<PredicateBound>> {
        let Some(test) = self.evaluator.static_test(predicate, &mut self.fetch)? else {
            return Ok(None);
        };
        let bound = if accepted {
            test.bound
        } else {
            test.entire.restrict(&test.bound.negate())?
        };
        let term = crate::recoverability::term(&test.subject, &mut self.fetch)?;
        if bound == test.entire { return Ok(None); }
        let mut ancestors = Vec::new();
        if branch {
            let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
            for (parent, dtype, roles) in test.ancestors {
                ancestors.push((
                    crate::recoverability::term(&parent, &mut self.fetch)?,
                    dtype.restrict_projection(&roles, &bound, &null)?,
                ));
            }
        }
        Ok(Some(PredicateBound { term, bound, ancestors }))
    }

    /// The value type that a scalar operation can rely on here.
    fn operand_type(&mut self, operand: &Expr, rows: Option<super::scope::RowsId>) -> Result<Option<Type>> {
        let (cell, actual_rows) = match operand {
            Expr::Input(cell) => (cell, true),
            Expr::Apply { function, .. } => (function, false),
            _ => return Ok(None),
        };
        let Some(dtype) = self.declared_value_type(cell)? else { return Ok(None); };
        match rows.filter(|_| actual_rows) {
            Some(rows) => Ok(Some(self.type_on_rows(cell, dtype, rows)?)),
            None => Ok(Some(dtype)),
        }
    }

    pub(super) fn operand_proof(
        &mut self,
        operand: &Expr,
        rows: super::scope::RowsId,
        proves: impl Fn(&Type) -> std::result::Result<bool, crate::CoreError>,
    ) -> Result<OperandProof> {
        let Some(declared) = self.operand_type(operand, None)? else {
            return Ok(OperandProof::Unknown);
        };
        if proves(&declared)? {
            if !self.rows(rows).pending_population_guard {
                return Ok(OperandProof::Declared);
            }
            if let Some(property) = self.source_property_type(operand)? {
                if proves(&property)? {
                    return Ok(OperandProof::Declared);
                }
            }
            return Ok(OperandProof::OnRows);
        }
        if let Some(narrowed) = self.operand_type(operand, Some(rows))? {
            if proves(&narrowed)? {
                return Ok(OperandProof::OnRows);
            }
        }
        Ok(OperandProof::Unknown)
    }

    fn source_property_type(&mut self, operand: &Expr) -> Result<Option<Type>> {
        use crate::storage::cell_operation::Operation;
        let mut cell = match operand {
            Expr::Input(input) => *input,
            Expr::Apply { function, .. } => *function,
            _ => return Ok(None),
        };
        loop {
            let (formula, completed) = self.fetch().read(&cell)?;
            if matches!(formula.operation, Operation::SourceField { .. }) {
                return self.declared_value_type(&cell);
            }
            let Plan::Metric(metric) = &completed.value else { return Ok(None); };
            cell = match &metric.expression {
                Expr::Input(input) => *input,
                Expr::Apply { function, .. } => *function,
                _ => return Ok(None),
            };
        }
    }

    pub(super) fn type_on_rows(&mut self, cell: &crate::storage::CellId,
        declared: Type, rows: super::scope::RowsId,
    ) -> Result<Type> {
        let context = self.rows(rows);
        if context.part.is_none() && context.premises.is_empty() && !context.optional {
            return Ok(declared);
        }
        let key = (*cell, rows);
        if let Some(known) = self.types_on_rows.get(&key) { return Ok(known.clone()); }
        let (part, optional) = (context.part.clone(), context.optional);
        let premises = context.premises.iter().filter(|premise| !premise.branch).cloned().collect::<Vec<_>>();
        let branch_types = context.branch_types.clone();
        let part_id = part.as_ref().map(std::sync::Arc::as_ptr);
        let mut dtype = match part {
            Some(part) => self.assuming(&[*cell], &part)?.pop().flatten().unwrap_or(declared),
            None => declared,
        };
        for premise in premises {
            let key = (*cell, premise.predicate, premise.accepted, part_id);
            let inferred = match self.premise_types.get(&key) {
                Some(known) => known.clone(),
                None => {
                    let inferred = self.evaluator.types_assuming(&[*cell], &premise.about, &mut self.fetch)?
                        .pop().flatten();
                    self.premise_types.insert(key, inferred.clone());
                    inferred
                }
            };
            if let Some(inferred) = inferred {
                dtype = dtype.restrict(&inferred)?;
            }
        }
        if !branch_types.is_empty() {
            let term = crate::recoverability::term(cell, &mut self.fetch)?;
            dtype = self.type_in_branch(&term, dtype, rows)?;
        }
        if optional {
            dtype = dtype.union(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))?;
        }
        self.types_on_rows.insert(key, dtype.clone());
        Ok(dtype)
    }
    pub(super) fn type_in_branch(
        &self,
        term: &crate::recoverability::Term,
        mut dtype: Type,
        rows: super::scope::RowsId,
    ) -> Result<Type> {
        use crate::semantic_plan::evaluation::projection_relative_to;
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        for (subject, bound) in self.rows(rows).branch_types.iter() {
            let mut path = Vec::new();
            if !projection_relative_to(term, subject, &mut path) { continue; }
            let mut bound = Some(bound.clone());
            for role in path {
                bound = match bound {
                    Some(bound) => bound.role_projection(&role, &null)?.map(|field| field.dtype),
                    None => break,
                };
            }
            if let Some(bound) = bound { dtype = dtype.restrict(&bound)?; }
        }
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

/// A proof used to choose the SQL operation and its placement properties.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OperandProof {
    Declared,
    OnRows,
    Unknown,
}


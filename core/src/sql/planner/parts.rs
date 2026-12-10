//! Decisions of the narrowing engine on the facts of a part of a recovered
//! union: which branches of a `case` they take, and whether they belong to
//! a population.
use std::sync::Arc;
use super::{scope::RowsId, Planner, Result};
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::{Source, Value as Plan};
use crate::semantic_plan::{Expr, Type};
use crate::storage::{CellFormula, CellId};
use crate::{recoverability::Term, sets::Node};

#[derive(Clone)]
pub(super) struct PredicateBound {
    term: Term,
    bound: Type,
    ancestors: Vec<(Term, Type)>,
    excluded: Vec<Type>,
}

/// Restrictions of one subject. Finite exclusions share their prefix
/// between sibling decisions and never enlarge the accumulated bound.
#[derive(Clone)]
pub(super) struct BranchType {
    subject: Term,
    bound: Option<Type>,
    excluded: im::HashSet<Type>,
}

impl BranchType {
    fn restrict(&self, dtype: Type, exact: bool) -> Result<Type> {
        if self.excluded.is_empty() {
            return Ok(dtype);
        }
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        if let Some(literals) = clean.finite_literals() {
            let removed = literals.into_iter()
                .map(|(primitive, value)| primitive.literal(&value))
                .collect::<std::result::Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|literal| self.excluded.contains(literal))
                .collect::<Vec<_>>();
            return match removed.as_slice() {
                [] => Ok(dtype),
                [literal] => Ok(dtype.restrict(&literal.negate())?),
                _ => Ok(dtype.restrict(&Type::from(Node::Union { parts: removed }).negate())?),
            };
        }
        // Open ranges keep their carrier under finite exclusions. Only
        // readers proving a value constraint need the exact remaining range.
        if !exact
            && crate::sql::scalar::PhysicalType::logical(&clean)
                .is_ok_and(|carrier| carrier != crate::sql::scalar::PhysicalType::Variant)
        {
            return Ok(dtype);
        }
        let mut removed = self.excluded.iter().cloned();
        let bound = match (removed.next(), removed.next()) {
            (Some(literal), None) => literal,
            (Some(first), Some(second)) => Type::from(Node::Union {
                parts: [first, second].into_iter().chain(removed).collect(),
            }),
            _ => unreachable!("nonempty exclusions"),
        };
        Ok(dtype.restrict(&bound.negate())?)
    }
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
        let Some(PredicateBound { term, bound, .. }) =
            self.predicate_bound(predicate, accepted, false)?
        else {
            return Ok(rows);
        };
        let mut premises = self.rows(rows).premises.clone();
        premises.insert(predicate, accepted, term, bound)?;
        let address = format!("filter predicate:{predicate:?}:{accepted}");
        Ok(self.derive(rows, address, |context| context.premises = premises))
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
        let decision = (predicate, accepted);
        let proof = if let Some(&known) = self.branch_bounds.get(&decision) {
            known
        } else {
            let proof = self.predicate_bound(predicate, accepted, true)?.map(|proof| {
                let index = self.branch_proofs.len();
                self.branch_proofs.push(proof);
                index
            });
            self.branch_bounds.insert(decision, proof);
            proof
        };
        let Some(proof) = proof else { return Ok(rows); };
        let key = (rows, proof);
        if let Some(&known) = self.branch_rows.get(&key) { return Ok(known); }

        let PredicateBound { term, bound, mut ancestors, excluded } = self.branch_proofs[proof].clone();
        let mut context = self.rows(rows).clone();
        let mut types = context.branch_types.to_vec();
        ancestors.push((term, bound));
        let last = ancestors.len() - 1;
        for (index, (subject, bound)) in ancestors.into_iter().enumerate() {
            let entry = match types.iter().position(|entry| entry.subject == subject) {
                Some(index) => &mut types[index],
                None => {
                    types.push(BranchType { subject, bound: None, excluded: im::HashSet::new() });
                    types.last_mut().expect("new branch subject")
                }
            };
            if index == last && !excluded.is_empty() {
                entry.excluded.extend(excluded.iter().cloned());
            } else {
                entry.bound = Some(match &entry.bound {
                    Some(current) => current.restrict(&bound)?,
                    None => bound,
                });
            }
            if let Some(bound) = &entry.bound {
                context.impossible |= entry.restrict(bound.clone(), false)?.is_empty()?;
            }
        }
        context.branch_start = Some(context.branch_start.unwrap_or(rows));
        context.branch_types = types.into();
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
                    Some(super::scope::Binding::Read { .. } | super::scope::Binding::Recovered { .. }))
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
        let same_filters = branch.same_premises(base);
        if !same_filters || branch.optional != base.optional
            || branch.part.as_ref().map(Arc::as_ptr) != base.part.as_ref().map(Arc::as_ptr)
        {
            return Ok(true);
        }
        if branch.branch_types.is_empty() {
            return Ok(false);
        }
        let term = crate::recoverability::term(&cell, &mut self.fetch)?;
        Ok(self.rows(rows).branch_types.iter().any(|entry| {
            projection_relative_to(&term, &entry.subject, &mut Vec::new())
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
        let term = crate::recoverability::term(&test.subject, &mut self.fetch)?;
        if branch && !accepted && test.ancestors.is_empty() {
            if let Some(literals) = test.bound.finite_literals() {
                let excluded = literals.into_iter()
                    .map(|(primitive, value)| primitive.literal(&value))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                return Ok(Some(PredicateBound {
                    term, bound: test.entire, ancestors: Vec::new(), excluded,
                }));
            }
        }
        let bound = if accepted {
            test.bound
        } else {
            test.entire.restrict(&test.bound.negate())?
        };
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
        Ok(Some(PredicateBound { term, bound, ancestors, excluded: Vec::new() }))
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
            Some(rows) => {
                let dtype = self.type_on_rows(cell, dtype, rows)?;
                if self.rows(rows).branch_types.iter().any(|entry| !entry.excluded.is_empty()) {
                    let term = crate::recoverability::term(cell, &mut self.fetch)?;
                    Ok(Some(self.type_in_branch(&term, dtype, rows, true)?))
                } else {
                    Ok(Some(dtype))
                }
            }
            None => Ok(Some(dtype)),
        }
    }

    /// Which form an operation on `operand` takes. A promise that holds on
    /// every stored row (the declared type of the stored property; user
    /// constraints are trusted facts) permits the total form without a test
    /// (`Declared`). A proof from a filter, a branch or the domain of the
    /// formula holds only on the rows it selects, and SQL fixes no order
    /// between conditions (one `WHERE`, a pair select, `ON`, a CTE
    /// boundary): the operation keeps a form that is either total or
    /// classified as failing, so placement guards it (`OnRows`).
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
        let mut dtype = if let Some(start) = shared {
            self.type_on_rows(cell, declared, start)?
        } else {
            let mut dtype = match &part {
                Some(part) => self.assuming(&[*cell], part)?.pop().flatten().unwrap_or(declared),
                None => declared,
            };
            if !premises.is_empty() {
                let part = part.as_ref().and_then(|part| part.population.clone());
                let inferred = self.evaluator
                    .types_on_filter(&[*cell], premises.facts(), part, &mut self.fetch)?
                    .pop().flatten();
                if let Some(inferred) = inferred {
                    dtype = dtype.restrict(&inferred)?;
                }
            }
            dtype
        };
        if !branch_types.is_empty() {
            let term = crate::recoverability::term(cell, &mut self.fetch)?;
            dtype = self.type_in_branch(&term, dtype, rows, false)?;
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
        exact: bool,
    ) -> Result<Type> {
        use crate::semantic_plan::evaluation::projection_relative_to;
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        for entry in self.rows(rows).branch_types.iter() {
            let mut path = Vec::new();
            if !projection_relative_to(term, &entry.subject, &mut path) { continue; }
            if path.is_empty() {
                if let Some(bound) = &entry.bound { dtype = dtype.restrict(bound)?; }
                dtype = entry.restrict(dtype, exact)?;
                continue;
            }
            let mut bound = entry.bound.clone();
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


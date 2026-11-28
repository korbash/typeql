//! Ordered choice on the receiver's fact. Branch proofs refine immutable cell
//! inputs for analysis without changing their identities or published results.
use super::*;
use crate::formula::{Branch, ExpressionKind, Metadata};
use crate::recoverability::{term, Term};

pub(super) type Fetch<'a> = dyn crate::storage::ReadCells + 'a;
const CONDITION: &str =
    "case condition must be a Bool expression; use x:is(...) to test membership";

fn null_value() -> Expr {
    Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Null {},
    }))
}

fn value_type(value: &Completed) -> Result<&Type> {
    match &value.r#type {
        StaticType::Metric(dtype) => Ok(&dtype.result),
        StaticType::Set(dtype) | StaticType::Literal(dtype) => Ok(dtype),
        StaticType::Error => match &value.value {
            Value::Error(cause) => Err(cause.clone().into()),
            _ => unreachable!(),
        },
        _ => Err("case needs a scalar expression".into()),
    }
}

fn either(left: &Type, right: &Type) -> Result<Type> {
    left.join(right)
}

/// Each operand is reached only if every earlier one can be Null.
pub(super) fn coalesce_type<'a>(
    inputs: impl IntoIterator<Item = &'a Type>,
    null: &Type,
) -> Result<Type> {
    let mut result = Type::empty();
    for input in inputs {
        result = either(&result, &input.without_null(null)?)?;
        if input.disjoint(null)? {
            return Ok(result);
        }
    }
    either(&result, null)
}

fn alternatives(source: Source) -> Vec<Source> {
    match source {
        Source::Union(parts) => parts,
        source => vec![source],
    }
}

fn projection_relative_to(subject: &Term, parent: &Term, path: &mut Vec<String>) -> bool {
    if subject == parent {
        return true;
    }
    if let Term::Project {
        parent: inner,
        role,
    } = subject
    {
        if projection_relative_to(inner, parent, path) {
            path.push(role.clone());
            return true;
        }
    }
    false
}

/// A predicate's exact true range on one of its inputs.
#[derive(Clone)]
pub(crate) struct StaticTest {
    pub(crate) subject: CellId,
    pub(crate) entire: Type,
    pub(crate) bound: Type,
    presence: Option<bool>,
}

/// The value range and the Boolean proposition tested by one filter.
#[derive(Clone, Debug)]
pub(crate) struct FilterBound {
    value: Option<(Term, Type)>,
    proposition: (Proposition, Type),
}

impl FilterBound {
    pub(crate) fn covers(&self, other: &Self) -> Result<bool> {
        if self.proposition.0 == other.proposition.0
            && other.proposition.1.subtype(&self.proposition.1)?
        {
            return Ok(true);
        }
        match (&self.value, &other.value) {
            (Some((a, bound)), Some((b, candidate))) if a == b => candidate.subtype(bound),
            _ => Ok(false),
        }
    }

    pub(crate) fn disjoint(
        &self,
        other: &Self,
        same_grain: impl FnOnce() -> Result<bool>,
    ) -> Result<bool> {
        if self.proposition.0 == other.proposition.0
            && self.proposition.1.disjoint(&other.proposition.1)?
        {
            return Ok(true);
        }
        match (&self.value, &other.value) {
            (Some((a, left)), Some((b, right))) if a == b && same_grain()? => left.disjoint(right),
            _ => Ok(false),
        }
    }

    pub(crate) fn is_empty(&self) -> Result<bool> {
        if let Some((_, range)) = &self.value {
            if range.is_empty()? {
                return Ok(true);
            }
        }
        self.proposition.1.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Proposition {
    Predicate(Term),
    Presence(Term),
    Comparison(Operator, Compared, Compared),
}

#[derive(Clone, Debug, PartialEq)]
enum Compared {
    Literal(Type),
    Expression(Term),
}

#[derive(Clone)]
pub(crate) struct PredicateProof {
    value: Option<StaticTest>,
    filter: std::sync::Arc<FilterBound>,
}

struct Membership {
    subject: CellId,
    subject_type: Type,
    negated: bool,
    comparison: bool,
    ancestors: Vec<(CellId, Type, Vec<String>)>,
    target: Type,
    static_target: Type,
    population: Source,
    dynamic: Vec<Source>,
}

impl Membership {
    fn bound(&self, matched: bool) -> Result<Type> {
        let bound = if matched != self.negated {
            self.target.clone()
        } else {
            self.static_target.negate()
        };
        if self.comparison {
            bound.without_null(&Type::builtin(
                crate::semantic_plan::identity::BuiltinKind::Null,
            ))
        } else {
            Ok(bound)
        }
    }
}

#[derive(Clone, serde::Serialize)]
struct BranchBounds {
    receiver: CellId,
    types: BTreeMap<CellId, Type>,
    populations: BTreeMap<CellId, PopulationBounds>,
    reachable: bool,
    /// Key of the enclosing assumptions when this case reads another
    /// receiver: they hold on a different fact and are not merged.
    enclosing: Option<String>,
}

/// Branch narrowing of one evaluation. A result under a set of assumptions
/// depends only on the cell and those assumptions, so a DAG of shared inputs
/// is walked once per assumption set rather than once per path (review 8, 4.1).
#[derive(Default)]
pub(super) struct BranchMemo {
    narrowed: std::collections::HashMap<(String, CellId), (CellFormula, Completed, bool)>,
    /// Assumptions under which a case cell is re-evaluated: its own branches
    /// add to them instead of starting from none.
    ambient: Option<(Vec<CellInput>, BranchBounds)>,
    /// Case cells being re-evaluated under branch assumptions, outermost first.
    nested: usize,
}

/// Case cells a branch narrowing re-types inside one another. A case cell
/// deeper than this keeps its stored, wider type (sound: it holds on every
/// fact). Re-typing every nested case under every branch assumption made a
/// chain of N cases cost N² (review 8, 4.1).
const NESTED_CASES: usize = 1;

#[derive(Clone, Default, serde::Serialize)]
struct PopulationBounds {
    // Each bound is a union that contains this expression's possible facts.
    included: Vec<Vec<Source>>,
    excluded: Vec<Source>,
}

impl BranchBounds {
    fn new(receiver: CellId, source: Source, reachable: bool) -> Self {
        Self {
            receiver,
            types: BTreeMap::new(),
            populations: BTreeMap::from([(
                receiver,
                PopulationBounds {
                    included: vec![alternatives(source)],
                    excluded: Vec::new(),
                },
            )]),
            reachable,
            enclosing: None,
        }
    }

    /// The assumptions of a case on `receiver` evaluated inside `ambient`.
    fn inside(ambient: &Self, receiver: CellId, source: Source, reachable: bool) -> Result<Self> {
        if ambient.receiver != receiver {
            let mut bounds = Self::new(receiver, source, reachable);
            bounds.enclosing = Some(ambient.key()?);
            return Ok(bounds);
        }
        let mut bounds = ambient.clone();
        bounds.reachable &= reachable;
        Ok(bounds)
    }

    fn key(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        Ok(format!(
            "{:x}",
            Sha256::digest(crate::storage::canonical_key(self)?)
        ))
    }

    fn assume(&mut self, test: &Membership, matched: bool) -> Result<()> {
        if !self.reachable {
            return Ok(());
        }
        let member = matched != test.negated;
        let current = self.types.get(&test.subject).unwrap_or(&test.subject_type);
        let bound = test.bound(matched)?;
        let refined = current.restrict(&bound)?;
        self.reachable = !refined.is_empty()?;
        if &refined != current {
            self.types.insert(test.subject, refined);
        }

        for (cell, dtype, path) in &test.ancestors {
            let current = self.types.get(cell).unwrap_or(dtype);
            let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
            let refined = current.restrict_projection(path, &bound, &null)?;
            self.reachable &= !refined.is_empty()?;
            if &refined != current {
                self.types.insert(*cell, refined);
            }
        }

        // A failed static test also rules out the population alternatives
        // that lie inside its target, so `x:is(Adults)` then `x:is(Bot)`
        // exhausts `one_of{Adults, Bot}` (§3.2).
        if !member && self.reachable && !test.static_target.is_empty()? {
            if let Some(population) = self.populations.get_mut(&test.subject) {
                for bound in &mut population.included {
                    let mut kept = Vec::new();
                    for part in std::mem::take(bound) {
                        if !within(&part, &test.static_target)? {
                            kept.push(part);
                        }
                    }
                    self.reachable &= !kept.is_empty();
                    *bound = kept;
                }
            }
        }
        if !test.dynamic.is_empty() && self.reachable {
            let population = self.populations.entry(test.subject).or_default();
            if member {
                population
                    .included
                    .push(alternatives(test.population.clone()));
            } else {
                population.excluded.extend(test.dynamic.iter().cloned());
            }
            for bound in &mut population.included {
                let mut kept = Vec::new();
                for part in std::mem::take(bound) {
                    if !covers_any(&population.excluded, &part)? {
                        kept.push(part);
                    }
                }
                self.reachable &= !kept.is_empty();
                *bound = kept;
            }
        }
        Ok(())
    }

    fn covered_by(&self, subject: &CellId, domain: &Source) -> Result<bool> {
        let Some(population) = self.populations.get(subject) else {
            return Ok(false);
        };
        for bound in &population.included {
            if domain.covers(&Source::Union(bound.clone()))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn unconstrained(&self) -> bool {
        self.types.is_empty()
            && self.populations.len() == 1
            && !self.has_population_fact(&self.receiver)
    }

    fn has_population_fact(&self, subject: &CellId) -> bool {
        self.populations.get(subject).is_some_and(|population| {
            *subject != self.receiver
                || population.included.len() > 1
                || !population.excluded.is_empty()
        })
    }
}

/// Whether every fact of this population alternative belongs to the type.
fn within(source: &Source, target: &Type) -> Result<bool> {
    Ok(match source {
        Source::Nominal { domain } => domain.subtype(target)?,
        Source::Filter { input, .. } => within(input, target)?,
        Source::Union(parts) => {
            for part in parts {
                if !within(part, target)? {
                    return Ok(false);
                }
            }
            true
        }
        _ => false,
    })
}

fn covers_any(domains: &[Source], source: &Source) -> Result<bool> {
    for domain in domains {
        if domain.covers(source)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether an operation reads this input on the same fact as its own value.
/// Only such inputs inherit a branch's narrowing. Windows, aggregates, images,
/// top, lookup tables, filters and every operation not listed here read other
/// facts or change the source, so their inputs keep their unnarrowed types.
/// Only the argument of `inverse` is read on the current fact.
pub(crate) fn current_fact_input(formula: &CellFormula, input: &CellId) -> bool {
    let first = matches!(formula.inputs.first(), Some(CellInput::Cell(cell)) if cell == input);
    let receiver = application_inputs(formula).is_some_and(|(receiver, _)| receiver == input);
    match &formula.operation {
        // The first input is the declaration domain, not a value on the fact.
        Operation::Formula { .. } | Operation::DisplayFormula | Operation::LiftLiteral => !first,
        // The selected function is evaluated on the receiver's value.
        Operation::Member(member) if !member.projection => first,
        Operation::Member(_)
        | Operation::Binary { .. }
        | Operation::Unary(_)
        | Operation::Product { .. }
        | Operation::Case => true,
        Operation::Call { method, .. } => match method {
            Method::At => receiver,
            // The lookup argument is evaluated on the current fact; the
            // inverted metric and its domain range over other facts.
            Method::Inverse => {
                !first
                    && matches!(formula.inputs.get(1), Some(CellInput::Cell(cell)) if cell == input)
            }
            // Membership targets are populations, not values on the fact.
            Method::Is | Method::IsNot => first,
            Method::Literal
            | Method::AsType
            | Method::Contains
            | Method::Coalesce
            | Method::Choose
            | Method::Eq
            | Method::Ne
            | Method::Lt
            | Method::Lte
            | Method::Gt
            | Method::Gte
            | Method::And
            | Method::Or
            | Method::Not
            | Method::Round
            | Method::Lower
            | Method::Upper
            | Method::Floor
            | Method::Ceil
            | Method::Abs
            | Method::Substring
            | Method::RegexpLike
            | Method::SplitPart
            | Method::Strip
            | Method::ToString
            | Method::ToNumber
            | Method::ToBoolean
            | Method::ToDatetime
            | Method::ToDate
            | Method::ToTime
            | Method::ToSecond
            | Method::ToMinute
            | Method::ToHour
            | Method::ToDay
            | Method::ToWeek
            | Method::ToMonth
            | Method::ToQuarter
            | Method::ToYear
            | Method::ToTimezone
            | Method::Diff
            | Method::InSeconds
            | Method::InMonths => true,
            _ => false,
        },
        _ => false,
    }
}

fn application_inputs(formula: &CellFormula) -> Option<(&CellId, &CellId)> {
    let [CellInput::Cell(first), CellInput::Cell(second), ..] = formula.inputs.as_slice() else {
        return None;
    };
    match &formula.operation {
        Operation::Member(member) if !member.projection => Some((first, second)),
        Operation::Call {
            method: Method::At, ..
        } => Some((second, first)),
        _ => None,
    }
}

/// The metric that an application `x.name` evaluates on the current fact:
/// `x` is the dimension itself, not another fact reached through a value.
/// Applying a metric is its formula on that fact, so assumptions about the
/// fact hold inside the formula.
fn same_fact_metric(formula: &CellFormula, fetch: &mut Fetch<'_>) -> Result<Option<CellId>> {
    let (Operation::Member(member), Some((receiver, selected))) =
        (&formula.operation, application_inputs(formula))
    else {
        return Ok(None);
    };
    if member.projection {
        return Ok(None);
    }
    let (_, value) = fetch.read(receiver)?;
    Ok(matches!(value.value, Value::Set { .. }).then_some(*selected))
}

impl Evaluator {
    /// The type of `cell` on the facts whose `subject` has a value in
    /// `assumed`. Every current-fact input of `cell` that reads `subject` or
    /// a role of it takes the restricted type, and the types that depend on
    /// it are evaluated again, as on the facts of a `case` branch.
    pub(crate) fn type_assuming(
        &mut self,
        cell: &CellId,
        subject: &Term,
        assumed: &Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let types = self.types_assuming(cell, &[*cell], subject, assumed, fetch)?;
        types[0]
            .clone()
            .ok_or_else(|| "cell has no type under the assumptions".into())
    }

    /// The types of the `inputs` of `cell` on the facts whose `subject` has a
    /// value in `assumed`. The inputs share one set of assumptions, so a cell
    /// that several of them read is narrowed once. `None` for an input that
    /// the narrowing did not reach.
    pub(crate) fn types_assuming(
        &mut self,
        cell: &CellId,
        inputs: &[CellId],
        subject: &Term,
        assumed: &Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Vec<Option<Type>>> {
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let mut types = BTreeMap::new();
        let mut pending = inputs.to_vec();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let mut path = Vec::new();
            if projection_relative_to(&term(&id, fetch)?, subject, &mut path) {
                let mut dtype = Some(assumed.clone());
                for role in &path {
                    dtype = match dtype {
                        Some(dtype) => dtype.role_projection(role, &null)?.map(|role| role.dtype),
                        None => None,
                    };
                }
                if let Some(dtype) = dtype {
                    types.insert(id, dtype);
                    continue;
                }
            }
            let (formula, value) = fetch.read(&id)?;
            if let Value::Metric(plan) = &value.value {
                plan.expression.visit_inputs(&mut |input| {
                    if current_fact_input(&formula, input) {
                        pending.push(*input);
                    }
                    Ok(())
                })?;
            }
            pending.extend(same_fact_metric(&formula, fetch)?);
        }
        let bounds = BranchBounds {
            receiver: *cell,
            types,
            populations: BTreeMap::new(),
            reachable: true,
            enclosing: None,
        };
        let key = bounds.key()?;
        let mut narrowed = Vec::with_capacity(inputs.len());
        for input in inputs {
            // An input that these assumptions make ill-typed stays undecided.
            narrowed.push(match self.branch_cell(input, &bounds, &key, fetch) {
                Ok(_) => match self.branches.narrowed.get(&(key.clone(), *input)) {
                    Some((_, value, _)) => Some(value_type(value)?.clone()),
                    None => None,
                },
                Err(error) if inputs.len() > 1 && !error.invalidates_command() => None,
                Err(error) => return Err(error),
            });
        }
        Ok(narrowed)
    }

    /// Re-evaluate types that depend on the tested fact, preserving every
    /// declaration and the original execution domain of each expression.
    fn branch_cell(
        &mut self,
        id: &CellId,
        bounds: &BranchBounds,
        key: &str,
        fetch: &mut Fetch<'_>,
    ) -> Result<bool> {
        if let Some((_, _, changed)) = self.branches.narrowed.get(&(key.to_owned(), *id)) {
            return Ok(*changed);
        }
        let (formula, mut value) = fetch.read(id)?;
        let unnarrowed = value.type_hash.clone();
        let mut changed = false;
        let case = matches!(
            formula.operation,
            Operation::Case
                | Operation::Call {
                    method: Method::Choose,
                    ..
                }
        );
        let opaque = case && self.branches.nested >= NESTED_CASES;
        if let (Value::Metric(plan), false) = (&value.value, opaque) {
            // Inputs of a case cell are one nesting level deeper.
            self.branches.nested += usize::from(case);
            let walked = plan.expression.visit_inputs(&mut |input| {
                if current_fact_input(&formula, input) {
                    match self.branch_cell(input, bounds, key, fetch) {
                        Ok(narrowed) => changed |= narrowed,
                        // A condition or value of a case that these assumptions
                        // make ill-typed is decided by the case itself: it
                        // narrows a reachable branch again, where the error is
                        // reported, and skips an unreachable one.
                        Err(error) if case && !error.invalidates_command() => {}
                        Err(error) => return Err(error),
                    }
                }
                Ok(())
            });
            self.branches.nested -= usize::from(case);
            walked?;
        }
        // An application on the current fact has the type of the metric's
        // formula on that fact.
        let mut metric_type = None;
        if let Some(metric) = same_fact_metric(&formula, fetch)? {
            // The metric is valid on its own domain; a formula that these
            // assumptions make ill-typed narrows nothing.
            match self.branch_cell(&metric, bounds, key, fetch) {
                Ok(true) => {
                    let narrowed = &self.branches.narrowed[&(key.to_owned(), metric)].1;
                    metric_type = Some(value_type(narrowed)?.clone());
                }
                Ok(false) => {}
                Err(error) if !error.invalidates_command() => {}
                Err(error) => return Err(error),
            }
        }
        if changed {
            let narrowed = formula
                .inputs
                .iter()
                .filter_map(|input| match input {
                    CellInput::Cell(input) if current_fact_input(&formula, input) => self
                        .branches
                        .narrowed
                        .get(&(key.to_owned(), *input))
                        .map(|(formula, value, _)| (*input, (formula.clone(), value.clone()))),
                    _ => None,
                })
                .collect::<BTreeMap<_, _>>();
            let mut scoped = |input: &CellId| match narrowed.get(input) {
                Some(found) => Ok(found.clone()),
                None => fetch.read(input),
            };
            let inferred = match self.covered_branch_application(&formula, bounds, &mut scoped)? {
                Some(value) => value,
                None => {
                    // A case cell evaluated here adds its branches to these
                    // assumptions.
                    let previous = self
                        .branches
                        .ambient
                        .replace((formula.inputs.clone(), bounds.clone()));
                    self.branches.nested += usize::from(case);
                    let inferred = self.evaluate(&formula, scoped);
                    self.branches.nested -= usize::from(case);
                    self.branches.ambient = previous;
                    inferred?
                }
            };
            self.restrict_cell_result(&mut value, value_type(&inferred)?.clone())?;
        }
        for bound in bounds.types.get(id).into_iter().chain(&metric_type) {
            let narrowed = value_type(&value)?.restrict(bound)?;
            self.restrict_cell_result(&mut value, narrowed)?;
            changed = true;
        }
        if changed {
            value = Completed::new(value.value, value.r#type)?;
            // A narrowing that proves nothing new is no change: readers of this
            // cell keep their results instead of being evaluated again.
            changed = value.type_hash != unnarrowed;
        }
        changed |= bounds.has_population_fact(id);
        self.branches
            .narrowed
            .insert((key.to_owned(), *id), (formula, value, changed));
        Ok(changed)
    }

    fn restrict_cell_result(&self, value: &mut Completed, narrowed: Type) -> Result<()> {
        match (&mut value.r#type, &mut value.value) {
            (StaticType::Metric(dtype), Value::Metric(plan)) => {
                plan.properties.nullable = !narrowed.disjoint(self.builtins.require("Null")?)?;
                dtype.result = narrowed;
            }
            (StaticType::Set(dtype) | StaticType::Literal(dtype), _) => *dtype = narrowed,
            _ => unreachable!(),
        }
        Ok(())
    }

    fn covered_branch_application(
        &mut self,
        formula: &CellFormula,
        bounds: &BranchBounds,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Completed>> {
        let Some((receiver, selected)) = application_inputs(formula) else {
            return Ok(None);
        };
        if !bounds.populations.contains_key(receiver) {
            return Ok(None);
        }
        let (selected_formula, metric) = fetch.read(selected)?;
        let Value::Metric(plan) = &metric.value else {
            return Ok(None);
        };
        let source =
            super::super::values::resolve_source(&plan.source, &selected_formula, &mut *fetch)?;
        if !bounds.covered_by(receiver, &source)? {
            return Ok(None);
        }
        let (_, fact) = fetch.read(receiver)?;
        self.application_narrowed(receiver, &fact, selected, &metric, None, true, fetch)
            .map(Some)
    }

    fn case_membership(
        &mut self,
        condition: &Input,
        expand_ancestors: bool,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Membership>> {
        let Operation::Call {
            method: method @ (Method::Is | Method::IsNot | Method::Eq | Method::Ne),
            arguments,
        } = &condition.formula.operation
        else {
            return Ok(None);
        };
        let fetch = fetch;
        let inputs = self.check_inputs(&condition.formula, &mut *fetch)?;
        let subject = inputs.first().ok_or("case membership has no subject")?;
        let mut ancestors = Vec::new();
        let mut path = Vec::new();
        let mut projection = subject.formula.clone();
        while let (true, Operation::Member(member)) = (expand_ancestors, &projection.operation) {
            let (true, Some(role), Some(CellInput::Cell(parent))) =
                (member.projection, &member.name, projection.inputs.first())
            else {
                break;
            };
            let (formula, value) = fetch.read(parent)?;
            path.insert(0, role.clone());
            ancestors.push((*parent, value_type(&value)?.clone(), path.clone()));
            projection = formula;
        }
        if matches!(method, Method::Eq | Method::Ne) {
            let [argument] = arguments.as_slice() else {
                return Ok(None);
            };
            let Some(target) = self.comparison_literal_type(argument, &inputs, fetch)? else {
                return Ok(None);
            };
            return Ok(Some(Membership {
                subject: subject.cell,
                subject_type: value_type(&subject.value)?.clone(),
                negated: *method == Method::Ne,
                comparison: true,
                ancestors,
                static_target: target.clone(),
                target,
                population: Source::Union(Vec::new()),
                dynamic: Vec::new(),
            }));
        }
        let mut target = Type::empty();
        let mut static_target = Type::empty();
        let mut population = Vec::new();
        let mut dynamic = Vec::new();
        for (dtype, part) in self.membership_targets(arguments, &inputs, &mut *fetch)? {
            target = either(&target, &dtype)?;
            if let Some(part) = part.filter(|part| part.dynamic) {
                if part.parameter {
                    // A parameter's value has a type bound, without an exact
                    // population that a later branch could rule out.
                    population.push(Source::Nominal { domain: dtype });
                    continue;
                }
                let source = super::super::values::resolve_source(
                    &part.source,
                    &condition.formula,
                    &mut *fetch,
                )?;
                for part in alternatives(source.clone()) {
                    if let Source::Nominal { domain } = part {
                        static_target = either(&static_target, &domain)?;
                    } else {
                        dynamic.push(part);
                    }
                }
                population.push(source);
            } else {
                static_target = either(&static_target, &dtype)?;
                population.push(Source::Nominal { domain: dtype });
            }
        }
        Ok(Some(Membership {
            subject: subject.cell,
            subject_type: value_type(&subject.value)?.clone(),
            negated: *method == Method::IsNot,
            comparison: false,
            ancestors,
            target,
            static_target,
            population: Source::Union(population.into_iter().flat_map(alternatives).collect()),
            dynamic,
        }))
    }

    /// A typed literal keeps its carrier and normalized value in a comparison.
    fn comparison_literal_type(
        &mut self,
        argument: &cell_operation::Argument,
        inputs: &[Input],
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Type>> {
        let datum = match argument {
            cell_operation::Argument::Scalar(value) => value.clone(),
            cell_operation::Argument::Input(index) => {
                let Some(input) = inputs.get(*index) else {
                    return Ok(None);
                };
                let mut formula = input.formula.clone();
                let mut value = input.value.clone();
                if let (Operation::LiftLiteral, Some(CellInput::Cell(literal))) =
                    (&formula.operation, formula.inputs.get(1))
                {
                    (formula, value) = fetch.read(literal)?;
                }
                match &mut formula.operation {
                    Operation::Unit => return Ok(Some(value_type(&value)?.clone())),
                    Operation::TypedLiteral { singleton, .. } => {
                        *singleton = true;
                        let exact = self.declaration(&formula, &mut *fetch)?;
                        return Ok(Some(value_type(&exact)?.clone()));
                    }
                    Operation::Literal(literal) => literal.clone(),
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(
            self.basic_literal(&cell_operation::Argument::Scalar(datum), None)?
                .value
                .value_type,
        ))
    }

    fn matching_tests(
        &mut self,
        condition: &Input,
        matched: bool,
        expand_ancestors: bool,
        fetch: &mut Fetch<'_>,
    ) -> Result<Vec<Membership>> {
        if matched
            && matches!(
                &condition.formula.operation,
                Operation::Call {
                    method: Method::And,
                    ..
                }
            )
        {
            let mut tests = Vec::new();
            for input in self.check_inputs(&condition.formula, &mut &mut *fetch)? {
                tests.extend(self.matching_tests(&input, true, expand_ancestors, fetch)?);
            }
            return Ok(tests);
        }
        Ok(self
            .case_membership(condition, expand_ancestors, fetch)?
            .into_iter()
            .collect())
    }

    /// A saved value with the assumptions at one use site. The runtime
    /// expression is the original value; its parent case selects the branch.
    pub(super) fn refine(
        &mut self,
        formula: &CellFormula,
        matched: &[bool],
        fetch: &mut Fetch<'_>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, &mut &mut *fetch)?;
        let Some((value, conditions)) = inputs.split_first() else {
            return Err("refinement needs a value".into());
        };
        let Value::Metric(plan) = &value.value.value else {
            return Ok(value.value.clone());
        };
        let mut refined = value.value.clone();
        let null = self.builtins.require("Null")?.clone();
        // Restriction is intersection, so the order of the assumptions does
        // not change the result. Apply the matched conditions first: they
        // select alternatives, and every exclusion then runs on that
        // narrowed type instead of on the whole union. Replaying i exclusions
        // on the full type made a case of K branches cost K^3.
        let assumptions = conditions.iter().zip(matched);
        let ordered = assumptions
            .clone()
            .filter(|(_, matched)| **matched)
            .chain(assumptions.filter(|(_, matched)| !**matched));
        for (condition, matched) in ordered {
            if !matched && !value_type(&condition.value)?.disjoint(&null)? {
                continue;
            }
            for test in self.matching_tests(condition, *matched, true, fetch)? {
                let bound = test.bound(*matched)?;
                let dtype = value_type(&refined)?;
                let narrower = if test.subject == value.cell {
                    dtype.restrict(&bound)?
                } else if let Some((_, _, path)) = test
                    .ancestors
                    .iter()
                    .find(|(parent, _, _)| *parent == value.cell)
                {
                    dtype.restrict_projection(path, &bound, &null)?
                } else {
                    continue;
                };
                self.restrict_cell_result(&mut refined, narrower)?;
            }
        }
        let Value::Metric(refined_plan) = &mut refined.value else {
            unreachable!()
        };
        refined_plan.source = if matches!(plan.source, Source::Unit) {
            Source::Unit
        } else {
            Source::Input(value.cell)
        };
        refined_plan.expression = Expr::Input(value.cell);
        Completed::new(refined.value, refined.r#type)
    }

    pub(super) fn filtered_domain(
        &mut self,
        receiver: &Input,
        predicate: &Input,
        domain: &Type,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Type> {
        // x ∉ A ⇒ p(x) = null, and a filter keeps only true facts (§2). A
        // predicate on a disjoint domain is not applicable to the receiver;
        // a partial one keeps facts inside its domain only.
        let applies = &metric(predicate)?.1.domain;
        if applies.disjoint(domain)? {
            return Err(format!(
                "filter predicate on {} is not applicable to receiver domain {}",
                applies.qualified()?,
                domain.qualified()?
            )
            .into());
        }
        let domain = domain.meet(applies)?;
        // A direct membership can describe the public upper type. Other
        // conditions still constrain formulas evaluated on the filter's facts.
        let Operation::Call {
            method: Method::Is,
            arguments,
        } = &predicate.formula.operation
        else {
            return Ok(domain);
        };
        let [cell_operation::Argument::Dimension(index) | cell_operation::Argument::Input(index)] =
            arguments.as_slice()
        else {
            return Ok(domain);
        };
        let Some(CellInput::Cell(target)) = predicate.formula.inputs.get(*index) else {
            return Ok(domain);
        };
        if !matches!(fetch.cell(target)?.result.r#type, StaticType::Set(_)) {
            return Ok(domain);
        }
        if let Some(test) = self.case_membership(predicate, false, fetch)? {
            if test.subject == receiver.cell {
                return domain.restrict(&test.bound(true)?);
            }
        }
        Ok(domain)
    }

    /// Outermost filter of a saved dimension, following object aliases.
    pub(crate) fn filter_inputs(
        mut formula: CellFormula,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<(CellId, CellId)>> {
        loop {
            let mut inputs = formula.inputs.into_iter().filter_map(|input| match input {
                CellInput::Cell(cell) => Some(cell),
                CellInput::Name(_) => None,
            });
            match (
                &formula.operation,
                inputs.next(),
                inputs.next(),
                inputs.next(),
            ) {
                (
                    Operation::NamedValue { .. } | Operation::PreparedFields(_),
                    Some(selected),
                    _,
                    _,
                ) => formula = fetch.read(&selected)?.0,
                (
                    Operation::Call {
                        method: Method::Filter,
                        arguments,
                    },
                    Some(receiver),
                    Some(predicate),
                    None,
                ) if arguments.as_slice() == [cell_operation::Argument::Input(1)] => {
                    return Ok(Some((receiver, predicate)));
                }
                _ => return Ok(None),
            }
        }
    }

    /// The exact static range tested by a part's filter, if known.
    pub(crate) fn static_test(
        &mut self,
        cell: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<StaticTest>> {
        Ok(self.predicate_proof(cell, fetch)?.value)
    }

    fn predicate_proof(&mut self, cell: CellId, fetch: &mut Fetch<'_>) -> Result<PredicateProof> {
        let vertex = fetch.cell(&cell)?;
        if let Some(proof) = vertex.static_test.get() {
            return Ok(proof.clone());
        }
        let value = self.compute_static_test(cell, &vertex, fetch)?;
        let typed_value = value
            .as_ref()
            .map(|test| {
                Ok::<_, crate::CoreError>((term(&test.subject, fetch)?, test.bound.clone()))
            })
            .transpose()?;
        let presence = value
            .as_ref()
            .and_then(|test| test.presence)
            .zip(typed_value.as_ref().map(|(term, _)| term.clone()))
            .map(|(truth, term)| (Proposition::Presence(term), truth));
        let boolean = self.builtins.require("Bool")?.clone();
        let proposition = match presence {
            Some(presence) => Some(presence),
            None => self.comparison_proposition(&vertex.formula, fetch)?,
        };
        let proposition = if let Some((key, truth)) = proposition {
            (key, boolean.literal(&truth.into())?)
        } else {
            (
                Proposition::Predicate(term(&cell, fetch)?),
                value_type(&vertex.result)?.restrict(&boolean.literal(&true.into())?)?,
            )
        };
        let filter = FilterBound {
            value: typed_value,
            proposition,
        };
        let proof = PredicateProof {
            value,
            filter: std::sync::Arc::new(filter),
        };
        let _ = vertex.static_test.set(proof.clone());
        Ok(proof)
    }

    /// Comparison complements constrain the same Boolean proposition. Null
    /// comparison inputs yield Null and select neither polarity of the filter.
    fn comparison_proposition(
        &mut self,
        formula: &CellFormula,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<(Proposition, bool)>> {
        let Operation::Call { method, arguments } = &formula.operation else {
            return Ok(None);
        };
        let (operator, truth) = match method {
            Method::Eq => (Operator::Equal, true),
            Method::Ne => (Operator::Equal, false),
            Method::Lt => (Operator::Less, true),
            Method::Gte => (Operator::Less, false),
            Method::Lte => (Operator::LessEqual, true),
            Method::Gt => (Operator::LessEqual, false),
            _ => return Ok(None),
        };
        let [argument] = arguments.as_slice() else {
            return Ok(None);
        };
        let inputs = self.check_inputs(formula, fetch)?;
        let Some(left) = inputs.first() else {
            return Ok(None);
        };
        let left = Compared::Expression(term(&left.cell, fetch)?);
        let right = if let Some(literal) = self.comparison_literal_type(argument, &inputs, fetch)? {
            Compared::Literal(literal)
        } else if let Some(right) = argument.input().and_then(|index| inputs.get(index)) {
            Compared::Expression(term(&right.cell, fetch)?)
        } else {
            return Ok(None);
        };
        Ok(Some((
            Proposition::Comparison(operator, left, right),
            truth,
        )))
    }

    /// Implicit Defined(f) uses the same range as the public f:is_not().
    pub(super) fn presence_filter_bound(
        subject: CellId,
        present: bool,
        fetch: &mut Fetch<'_>,
    ) -> Result<std::sync::Arc<FilterBound>> {
        let vertex = fetch.cell(&subject)?;
        let dtype = value_type(&vertex.result)?;
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let range = if present {
            dtype.without_null(&null)?
        } else {
            dtype.restrict(&null)?
        };
        let subject = term(&subject, fetch)?;
        let boolean = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool);
        Ok(std::sync::Arc::new(FilterBound {
            value: Some((subject.clone(), range)),
            proposition: (
                Proposition::Presence(subject),
                boolean.literal(&present.into())?,
            ),
        }))
    }

    pub(crate) fn filter_bound(
        predicate: &Expr,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<std::sync::Arc<FilterBound>>> {
        match predicate {
            Expr::Input(predicate) => {
                Ok(Self::saved_predicate_proof(*predicate, fetch)?.map(|proof| proof.filter))
            }
            Expr::Node(node) => match &node.kind {
                // Recover graph-owned evidence after reopening a persisted
                // source. The implicit Null check has a subject cell but
                // no predicate cell.
                ExpressionKind::NullCheck {
                    value: Expr::Input(subject),
                } => Self::presence_filter_bound(*subject, node.meta.negated, fetch).map(Some),
                _ => Ok(None),
            },
            _ => Ok(None),
        }
    }

    fn saved_predicate_proof(
        predicate: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<PredicateProof>> {
        if let Some(proof) = fetch.cell(&predicate)?.static_test.get() {
            return Ok(Some(proof.clone()));
        }
        let Some(builtins) = fetch.builtin_types() else {
            return Ok(None);
        };
        Self::new(&builtins)?
            .predicate_proof(predicate, fetch)
            .map(Some)
    }

    fn compute_static_test(
        &mut self,
        cell: CellId,
        vertex: &crate::storage::GraphCell,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<StaticTest>> {
        let Some(test) = self.case_membership(
            &Input {
                cell,
                formula: vertex.formula.clone(),
                value: vertex.result.clone(),
            },
            false,
            fetch,
        )?
        else {
            return Ok(None);
        };
        if !test.dynamic.is_empty() || !test.target.subtype(&test.static_target)? {
            return Ok(None);
        }
        let bound = test.subject_type.restrict(&test.bound(true)?)?;
        Ok(Some(StaticTest {
            subject: test.subject,
            entire: test.subject_type,
            bound,
            presence: (!test.comparison
                && test.target == Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))
            .then_some(test.negated),
        }))
    }

    /// The graph-derived bound shared by domain proofs and row-key recovery.
    pub(crate) fn filter_test(
        domain: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<(CellId, StaticTest)>> {
        let formula = fetch.cell(&domain)?.formula.clone();
        let Some((parent, predicate)) = Self::filter_inputs(formula, fetch)? else {
            return Ok(None);
        };
        Ok(Self::saved_predicate_proof(predicate, fetch)?
            .and_then(|proof| proof.value)
            .map(|test| (parent, test)))
    }

    /// Type of a formula on a filtered set, including inherited aliases
    /// reading the same declaration as the test on the parent population.
    pub(crate) fn filtered_value_type(
        &mut self,
        domain: &CellId,
        value: &CellId,
        dtype: Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let constraints = self.filter_constraints(domain, fetch)?;
        if constraints.is_empty() {
            return Ok(dtype);
        }
        self.apply_filter_constraints(&term(value, fetch)?, dtype, &constraints)
    }

    pub(crate) fn filter_constraints(
        &mut self,
        domain: &CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<Vec<(Term, Type)>> {
        let mut current = *domain;
        let mut constraints = Vec::new();
        loop {
            let (formula, _) = fetch.read(&current)?;
            match (&formula.operation, formula.inputs.as_slice()) {
                (
                    Operation::Call {
                        method: Method::Filter,
                        ..
                    },
                    [CellInput::Cell(parent), CellInput::Cell(condition)],
                ) => {
                    current = *parent;
                    if let Some(test) = self.static_test(*condition, fetch)? {
                        constraints.push((term(&test.subject, fetch)?, test.bound));
                        continue;
                    }
                    let (formula, value) = fetch.read(condition)?;
                    let condition = Input {
                        cell: *condition,
                        formula,
                        value,
                    };
                    for test in self.matching_tests(&condition, true, false, fetch)? {
                        constraints.push((term(&test.subject, fetch)?, test.bound(true)?));
                    }
                }
                (
                    Operation::NamedValue { .. } | Operation::PreparedFields(_),
                    [CellInput::Cell(parent), ..],
                ) => current = *parent,
                _ => return Ok(constraints),
            }
        }
    }

    pub(crate) fn apply_filter_constraints(
        &self,
        wanted: &Term,
        mut dtype: Type,
        constraints: &[(Term, Type)],
    ) -> Result<Type> {
        for (tested, bound) in constraints {
            let mut path = Vec::new();
            if projection_relative_to(tested, wanted, &mut path) {
                dtype = dtype.restrict_projection(&path, bound, self.builtins.require("Null")?)?;
            }
        }
        Ok(dtype)
    }

    fn case_value(
        &mut self,
        receiver: &Input,
        value: &Input,
        bounds: &BranchBounds,
        fetch: &mut Fetch<'_>,
    ) -> Result<(Expr, Type)> {
        if matches!(value.value.r#type, StaticType::Literal(_)) {
            return Ok((Expr::Input(value.cell), value_type(&value.value)?.clone()));
        }
        let narrowed;
        let refined = if bounds.unconstrained() {
            &value.value
        } else {
            let key = bounds.key()?;
            self.branch_cell(&value.cell, bounds, &key, fetch)?;
            narrowed = self.branches.narrowed[&(key, value.cell)].1.clone();
            &narrowed
        };
        let (Value::Metric(plan), StaticType::Metric(dtype)) = (&refined.value, &refined.r#type)
        else {
            return Err("case branch expects a scalar value or metric".into());
        };
        crate::metrics::require_scalar(plan.shape, "case branch")?;
        let fetch = fetch;
        let resolved =
            super::super::values::resolve_source(&plan.source, &value.formula, &mut *fetch)?;
        if matches!(resolved, Source::Unit) {
            return Ok((Expr::Input(value.cell), dtype.result.clone()));
        }
        let applied = self.application_narrowed(
            &receiver.cell,
            &receiver.value,
            &value.cell,
            refined,
            bounds.types.get(&receiver.cell),
            bounds.covered_by(&receiver.cell, &resolved)?,
            &mut *fetch,
        )?;
        let (Value::Metric(plan), StaticType::Metric(dtype)) = (applied.value, applied.r#type)
        else {
            return Err("case branch application did not produce a metric".into());
        };
        Ok((plan.expression, dtype.result))
    }

    pub(super) fn choose_result(
        &mut self,
        formula: &CellFormula,
        condition: &Input,
        ty: &Type,
        branches: &[Type],
        arguments: &[cell_operation::Argument],
        inputs: &[Input],
        expression: &mut Expr,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let null = self.builtins.require("Null")?.clone();
        let boolean = self.builtins.require("Bool")?.clone();
        let mut result = ty.restrict(&null)?;
        let base = match self.branches.ambient.take() {
            Some((inputs, bounds)) if inputs == formula.inputs => bounds,
            _ => {
                let source = match &condition.value.value {
                    Value::Metric(plan) => super::super::values::resolve_source(
                        &plan.source,
                        &condition.formula,
                        &mut *fetch,
                    )?,
                    _ => Source::Unit,
                };
                BranchBounds::new(condition.cell, source, true)
            }
        };
        let mut live = [false; 2];
        for ((truth, live), (fallback, argument)) in [true, false]
            .into_iter()
            .zip(&mut live)
            .zip(branches.iter().zip(arguments))
        {
            if ty.disjoint(&boolean.literal(&truth.into())?)? {
                continue;
            }
            let mut bounds = base.clone();
            for test in self.matching_tests(condition, truth, true, fetch)? {
                bounds.assume(&test, truth)?;
            }
            if !bounds.reachable {
                continue;
            }
            let dtype = if let Some(value) = argument
                .input()
                .and_then(|i| inputs.get(i))
                .filter(|_| !bounds.unconstrained())
            {
                let key = bounds.key()?;
                self.branch_cell(&value.cell, &bounds, &key, fetch)?;
                let narrowed = &self.branches.narrowed[&(key, value.cell)].1;
                fallback.restrict(value_type(narrowed)?)?
            } else {
                fallback.clone()
            };
            *live = true;
            result = either(&result, &dtype)?;
        }
        let Expr::Node(plan) = expression else {
            unreachable!("choose builds a case expression")
        };
        let ExpressionKind::Case { branches, default } = &mut plan.kind else {
            unreachable!("choose builds a case expression")
        };
        if !live[0] {
            branches
                .last_mut()
                .expect("choose has a true arm")
                .then_value = null_value();
        }
        if !live[1] {
            *default = null_value();
        }
        Ok(result)
    }

    pub(super) fn case(
        &mut self,
        formula: &CellFormula,
        fetch: &mut Fetch<'_>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, &mut *fetch)?;
        if inputs.len() < 2 || inputs.len() % 2 != 0 {
            return Err("case needs a receiver, condition/value pairs and default".into());
        }
        let receiver = &inputs[0];
        let (Value::Set { source, .. }, StaticType::Set(domain)) =
            (&receiver.value.value, &receiver.value.r#type)
        else {
            return Err(
                "case requires a dimension receiver; use Domain:case{{metric:is(S), ...}}".into(),
            );
        };
        let source = match source {
            Some(source) => {
                super::super::values::resolve_source(source, &receiver.formula, &mut *fetch)?
            }
            None => Source::Nominal {
                domain: domain.clone(),
            },
        };
        let boolean = self.builtins.require("Bool")?.clone();
        let null = self.builtins.require("Null")?.clone();
        let boolean_or_null = boolean.union(&null)?;
        let truth = boolean.literal(&true.into())?;
        // Unreachable values are still checked on the whole receiver, but
        // contribute neither a type nor an expression to the result.
        let unrestricted = BranchBounds::new(receiver.cell, source.clone(), true);
        // Re-evaluated inside a branch, the case starts from that branch's
        // assumptions, so equal assumption sets share narrowed results.
        let ambient = match self.branches.ambient.take() {
            Some((inputs, bounds)) if inputs == formula.inputs => Some(bounds),
            _ => None,
        };
        let reachable = !domain.is_empty()?;
        let mut remaining = match &ambient {
            Some(ambient) => BranchBounds::inside(ambient, receiver.cell, source, reachable)?,
            None => BranchBounds::new(receiver.cell, source, reachable),
        };
        let mut returns = Type::empty();
        let mut branches = Vec::new();
        for pair in inputs[1..inputs.len() - 1].chunks_exact(2) {
            let condition = &pair[0];
            let valid = match &condition.value.r#type {
                StaticType::Metric(dtype) => dtype.result.subtype(&boolean_or_null)?,
                StaticType::Literal(dtype) => dtype.subtype(&boolean)?,
                _ => false,
            };
            if !valid {
                return Err(CONDITION.into());
            }
            let (when, key) = if remaining.reachable
                || matches!(condition.value.r#type, StaticType::Literal(_))
            {
                self.case_value(receiver, condition, &remaining, fetch)?
            } else {
                self.case_value(receiver, condition, &unrestricted, fetch)?;
                (null_value(), null.clone())
            };
            let mut branch = remaining.clone();
            branch.reachable &= !key.disjoint(&truth)?;
            remaining.reachable &= !key.subtype(&truth)?;
            let compound = matches!(
                condition.formula.operation,
                Operation::Call {
                    method: Method::And,
                    ..
                }
            );
            let total = key.disjoint(&null)?;
            for test in self.matching_tests(condition, true, true, fetch)? {
                branch.assume(&test, true)?;
                if !compound && total {
                    remaining.assume(&test, false)?;
                }
            }
            let then_value = if branch.reachable {
                let (value, dtype) = self.case_value(receiver, &pair[1], &branch, fetch)?;
                returns = either(&returns, &dtype)?;
                value
            } else {
                self.case_value(receiver, &pair[1], &unrestricted, fetch)?;
                null_value()
            };
            branches.push(Branch { when, then_value });
        }
        let default = if remaining.reachable {
            let (value, dtype) =
                self.case_value(receiver, inputs.last().unwrap(), &remaining, fetch)?;
            returns = either(&returns, &dtype)?;
            value
        } else {
            self.case_value(receiver, inputs.last().unwrap(), &unrestricted, fetch)?;
            null_value()
        };
        let nullable = !returns.disjoint(&null)?;
        let expression = if branches.is_empty() {
            default
        } else {
            Expr::Node(Box::new(Expression {
                meta: Metadata {
                    ordered_case: true,
                    ..Metadata::default()
                },
                kind: ExpressionKind::Case { branches, default },
            }))
        };
        let properties = crate::metric_properties::Properties { nullable };
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(receiver.cell),
                expression,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result: returns,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{datum::Datum, semantic_plan::identity::BuiltinKind};

    #[test]
    fn ordered_fallback_keeps_false_zero_empty_string_and_only_reachable_types() -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let alternative =
            Type::builtin(BuiltinKind::String).literal(&Datum::String("unreachable".into()))?;
        for (carrier, value) in [
            (BuiltinKind::Bool, Datum::Boolean(false)),
            (BuiltinKind::Number, Datum::Integer(0)),
            (BuiltinKind::String, Datum::String(String::new())),
        ] {
            let literal = Type::builtin(carrier).literal(&value)?;
            let actual = coalesce_type([&null, &literal, &alternative], &null)?;
            assert!(actual.subtype(&literal)? && literal.subtype(&actual)?);
        }
        let actual = coalesce_type([&null, &null], &null)?;
        assert!(actual.subtype(&null)? && null.subtype(&actual)?);
        Ok(())
    }
}

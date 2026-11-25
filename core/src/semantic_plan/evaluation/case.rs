//! Ordered choice on the receiver's fact. Branch proofs refine immutable cell
//! inputs for analysis without changing their identities or published results.
use super::*;
use crate::formula::{Branch, ExpressionKind, Metadata};
use crate::recoverability::{term, Term};
use crate::sets::Node;

pub(super) type Fetch<'a> = dyn FnMut(&CellId) -> Result<(CellFormula, Completed)> + 'a;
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

fn restrict(dtype: &Type, bound: &Type) -> Result<Type> {
    if dtype.subtype(bound)? {
        return Ok(dtype.clone());
    }
    if bound.subtype(dtype)? {
        return Ok(bound.clone());
    }
    if dtype.disjoint(bound)? {
        return Ok(Type::empty());
    }
    // Distribute over the alternatives of either side, so a finite bound or
    // value reduces to its possible alternatives instead of an intersection.
    for (alternatives, other) in [(dtype, bound), (bound, dtype)] {
        if let Some(Node::Union { parts }) = alternatives.set_node() {
            return parts.iter().try_fold(Type::empty(), |acc, part| {
                either(&acc, &restrict(part, other)?)
            });
        }
    }
    dtype.intersection(bound)
}

fn alternatives(source: Source) -> Vec<Source> {
    match source {
        Source::Union(parts) => parts,
        source => vec![source],
    }
}

/// Retain the product alternatives whose selected role can satisfy the bound.
fn restrict_projection(dtype: &Type, path: &[String], bound: &Type) -> Result<Type> {
    if path.is_empty() {
        return restrict(dtype, bound);
    }
    if let Some(Node::Union { parts }) = dtype.set_node() {
        return parts.iter().try_fold(Type::empty(), |kept, part| {
            kept.join(&restrict_projection(part, path, bound)?)
        });
    }
    let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
    if dtype.subtype(&null)? {
        return restrict(dtype, bound);
    }
    let Some(role_path) = super::super::product::projection_path(dtype, &path[0], &null)? else {
        return Ok(dtype.clone());
    };
    restrict_component(dtype, &role_path, &path[1..], bound, &null)
}

/// Rebuild a product alternative with the tested component's type. Named
/// role metadata follows the updated layout, including flattened products.
fn restrict_component(
    dtype: &Type,
    path: &[String],
    roles: &[String],
    bound: &Type,
    null: &Type,
) -> Result<Type> {
    let Some((side, rest)) = path.split_first() else {
        return restrict_projection(dtype, roles, bound);
    };
    let Some(Node::Product {
        left,
        right,
        fields,
    }) = dtype.set_node()
    else {
        return Ok(dtype.clone());
    };
    let (left, right) = if side == "left" {
        (
            restrict_component(left, rest, roles, bound, null)?,
            right.clone(),
        )
    } else {
        (
            left.clone(),
            restrict_component(right, rest, roles, bound, null)?,
        )
    };
    if left.is_empty()? || right.is_empty()? {
        return Ok(Type::empty());
    }
    let product = left.product(&right);
    let mut fields = fields.clone();
    for field in &mut fields {
        let mut component = product.clone();
        for side in &field.path {
            component = component
                .component(side, true, null)?
                .ok_or("invalid product field path")?;
        }
        field.dtype = component;
    }
    Ok(Node::Product {
        left,
        right,
        fields,
    }
    .into())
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
        if matched && self.comparison {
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
        let refined = restrict(current, &bound)?;
        self.reachable = !refined.is_empty()?;
        if &refined != current {
            self.types.insert(test.subject, refined);
        }

        for (cell, dtype, path) in &test.ancestors {
            let current = self.types.get(cell).unwrap_or(dtype);
            let refined = restrict_projection(current, path, &bound)?;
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

impl Evaluator {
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
        let (formula, mut value) = fetch(id)?;
        let unnarrowed = value.type_hash.clone();
        let mut changed = false;
        let case = matches!(formula.operation, Operation::Case);
        let opaque = case && self.branches.nested >= NESTED_CASES;
        if let (Value::Metric(plan), false) = (&value.value, opaque) {
            // Inputs of a case cell are one nesting level deeper.
            self.branches.nested += usize::from(case);
            let walked = plan.expression.visit_inputs(&mut |input| {
                if current_fact_input(&formula, input) {
                    changed |= self.branch_cell(input, bounds, key, fetch)?;
                }
                Ok(())
            });
            self.branches.nested -= usize::from(case);
            walked?;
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
                None => fetch(input),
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
        if let Some(bound) = bounds.types.get(id) {
            let narrowed = restrict(value_type(&value)?, bound)?;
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
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Option<Completed>> {
        let Some((receiver, selected)) = application_inputs(formula) else {
            return Ok(None);
        };
        if !bounds.populations.contains_key(receiver) {
            return Ok(None);
        }
        let (selected_formula, metric) = fetch(selected)?;
        let Value::Metric(plan) = &metric.value else {
            return Ok(None);
        };
        let source =
            super::super::values::resolve_source(&plan.source, &selected_formula, &mut *fetch)?;
        if !bounds.covered_by(receiver, &source)? {
            return Ok(None);
        }
        let (_, fact) = fetch(receiver)?;
        self.application_narrowed(receiver, &fact, selected, &metric, None, true, fetch)
            .map(Some)
    }

    fn case_membership(
        &mut self,
        condition: &Input,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Membership>> {
        let Operation::Call {
            method: method @ (Method::Is | Method::IsNot | Method::Eq | Method::Ne),
            arguments,
        } = &condition.formula.operation
        else {
            return Ok(None);
        };
        let mut fetch = fetch;
        let inputs = self.check_inputs(&condition.formula, &mut fetch)?;
        let subject = inputs.first().ok_or("case membership has no subject")?;
        let mut ancestors = Vec::new();
        let mut path = Vec::new();
        let mut projection = subject.formula.clone();
        while let Operation::Member(member) = &projection.operation {
            let (true, Some(role), Some(CellInput::Cell(parent))) =
                (member.projection, &member.name, projection.inputs.first())
            else {
                break;
            };
            let (formula, value) = fetch(parent)?;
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
        for (dtype, part) in self.membership_targets(arguments, &inputs, &mut fetch)? {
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
                    &mut fetch,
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
        mut fetch: &mut Fetch<'_>,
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
                    (formula, value) = fetch(literal)?;
                }
                match &mut formula.operation {
                    Operation::Unit => return Ok(Some(value_type(&value)?.clone())),
                    Operation::TypedLiteral { singleton, .. } => {
                        *singleton = true;
                        let exact = self.declaration(&formula, &mut fetch)?;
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
                tests.extend(self.matching_tests(&input, true, fetch)?);
            }
            return Ok(tests);
        }
        Ok(self
            .case_membership(condition, fetch)?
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
        for (condition, matched) in conditions.iter().zip(matched) {
            if !matched && !value_type(&condition.value)?.disjoint(&null)? {
                continue;
            }
            for test in self.matching_tests(condition, *matched, fetch)? {
                let bound = test.bound(*matched)?;
                let dtype = value_type(&refined)?;
                let narrower = if test.subject == value.cell {
                    restrict(dtype, &bound)?
                } else if let Some((_, _, path)) = test
                    .ancestors
                    .iter()
                    .find(|(parent, _, _)| *parent == value.cell)
                {
                    restrict_projection(dtype, path, &bound)?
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

    /// The exact static range tested by a part's filter, if known.
    pub(crate) fn static_test(
        &mut self,
        cell: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<(CellId, Type, Type)>> {
        let (formula, value) = fetch(&cell)?;
        let Some(test) = self.case_membership(
            &Input {
                cell,
                formula,
                value,
            },
            fetch,
        )?
        else {
            return Ok(None);
        };
        if !test.dynamic.is_empty() || !test.target.subtype(&test.static_target)? {
            return Ok(None);
        }
        let bound = restrict(&test.subject_type, &test.bound(true)?)?;
        Ok(Some((test.subject, test.subject_type, bound)))
    }

    /// Type of a formula on a filtered set, including inherited aliases
    /// reading the same declaration as the test on the parent population.
    pub(crate) fn filtered_value_type(
        &mut self,
        domain: &CellId,
        value: &CellId,
        mut dtype: Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let mut current = *domain;
        let mut wanted = None;
        loop {
            let (formula, _) = fetch(&current)?;
            match (&formula.operation, formula.inputs.as_slice()) {
                (
                    Operation::Call {
                        method: Method::Filter,
                        ..
                    },
                    [CellInput::Cell(parent), CellInput::Cell(condition)],
                ) => {
                    current = *parent;
                    let (formula, condition_value) = fetch(condition)?;
                    let condition = Input {
                        cell: *condition,
                        formula,
                        value: condition_value,
                    };
                    for test in self.matching_tests(&condition, true, fetch)? {
                        if wanted.is_none() {
                            wanted = Some(term(value, fetch)?);
                        }
                        let mut path = Vec::new();
                        if projection_relative_to(
                            &term(&test.subject, fetch)?,
                            wanted.as_ref().expect("requested term"),
                            &mut path,
                        ) {
                            dtype = restrict_projection(&dtype, &path, &test.bound(true)?)?;
                        }
                    }
                }
                (
                    Operation::NamedValue { .. } | Operation::PreparedFields(_),
                    [CellInput::Cell(parent), ..],
                ) => current = *parent,
                _ => return Ok(dtype),
            }
        }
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
        let unconstrained = bounds.types.is_empty()
            && bounds.populations.len() == 1
            && !bounds.has_population_fact(&receiver.cell);
        let narrowed;
        let refined = if unconstrained {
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
        let mut fetch = fetch;
        let resolved =
            super::super::values::resolve_source(&plan.source, &value.formula, &mut fetch)?;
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
            &mut fetch,
        )?;
        let (Value::Metric(plan), StaticType::Metric(dtype)) = (applied.value, applied.r#type)
        else {
            return Err("case branch application did not produce a metric".into());
        };
        Ok((plan.expression, dtype.result))
    }

    pub(super) fn case(
        &mut self,
        formula: &CellFormula,
        mut fetch: &mut Fetch<'_>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, &mut fetch)?;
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
                super::super::values::resolve_source(source, &receiver.formula, &mut fetch)?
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
            for test in self.matching_tests(condition, true, fetch)? {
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

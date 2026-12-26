//! Query-local inference over immutable cells. A row is a conjunction of
//! bounds on *bound* terms. Rows are alternatives, never a Cartesian
//! product of independently projected ranges. Conditions retain their
//! exact meaning even when a row supplies no useful static restriction.
use super::*;
use crate::{
    interrupt::{count_work, WorkKind},
    semantic_plan::identity::BuiltinKind,
    CoreError,
};

const MAX_STEPS: usize = 262_144;
const MAX_ROWS: usize = 4_096;
const MAX_PREIMAGE_DEPTH: usize = 128;

#[derive(Default)]
pub(super) struct Budget {
    steps: usize,
    #[cfg(test)]
    test_limit: Option<usize>,
    /// Only the root question starts a new allowance. A live guard
    /// survives recursive calls and is dropped on every return path.
    scope: Arc<()>,
}

impl Budget {
    pub(super) fn enter(&mut self) -> Arc<()> {
        if Arc::strong_count(&self.scope) == 1 {
            self.steps = 0;
        }
        self.scope.clone()
    }

    pub(super) fn step(&mut self) -> Result<()> {
        crate::interrupt::check()?;
        self.steps += 1;
        let limit = MAX_STEPS;
        #[cfg(test)]
        let limit = self.test_limit.unwrap_or(limit);
        if self.steps > limit {
            return Err(CoreError::Limit(format!("inference exceeds {limit} steps")));
        }
        Ok(())
    }
}

/// The argument belongs to the caller. A tuple carries several roles.
/// Applications inside `body` retain the selected declaration and argument
/// path in the immutable operation (including distinct buyer and seller).
#[derive(Clone, Copy, PartialEq, Eq)]
struct BoundTerm {
    body: CellId,
    argument: CellId,
}

#[derive(Clone)]
struct In {
    term: BoundTerm,
    target: Type,
}

pub(super) struct Context {
    rows: Vec<BranchBounds>,
    assumptions: im::Vector<In>,
    /// Positive evidence of an assignment. A satisfiable-looking
    /// conjunction of upper bounds is insufficient for disproof.
    inhabited: bool,
}

pub(super) struct Binding<'a> {
    pub(super) argument: &'a Input,
    pub(super) body: &'a Input,
    pub(super) constraints: &'a FilterConstraints,
}

/// The full image on this context is represented by the application
/// expression, evaluated on exactly these rows. Its static bound must
/// include null. SQL only drops it for the public image operation.
pub(super) struct Image {
    term: BoundTerm,
    pub(super) expression: Expr,
    pub(super) bound: Type,
    parts: Vec<ApplicationPart>,
    inhabited: bool,
}

struct ApplicationPart {
    bound: Type,
    covered: bool,
}

impl Image {
    pub(super) fn true_inputs(self) -> Source {
        // A direct input retains the predicate cell for other consumers
        // of a set premise. When partial, preserve the guard as well.
        let predicate = if self.parts.iter().all(|part| part.covered)
            || matches!(&self.expression, Expr::Apply { function, receiver }
                if *function == self.term.body && *receiver == self.term.argument)
        {
            Expr::Input(self.term.body)
        } else {
            self.expression
        };
        Source::Filter {
            proof: None,
            input: Box::new(Source::Input(self.term.argument)),
            predicate,
        }
    }

    pub(super) fn fits(&self, target: &Type) -> Result<Decision> {
        fits(&self.bound, target, self.inhabited)
    }
}

fn fits(bound: &Type, target: &Type, inhabited: bool) -> Result<Decision> {
    count_work(WorkKind::FitQuestions);
    Ok(if bound.subtype(target)? {
        Decision::Proved
    } else if inhabited && bound.disjoint(target)? {
        Decision::Disproved
    } else {
        Decision::Unknown
    })
}

impl TypeEvidence<'_> {
    /// Physical equations require positive evidence on both required
    /// directions. A declared column supplies no witness to a violation.
    pub(crate) fn fits(&self, bound: &Type, target: &Type) -> Result<Decision> {
        fits(bound, target, false)
    }
}

impl Context {
    pub(super) fn new(bounds: BranchBounds) -> Self {
        count_work(WorkKind::InferenceContexts);
        Self {
            rows: bounds.reachable.then_some(bounds).into_iter().collect(),
            assumptions: Default::default(),
            inhabited: false,
        }
    }

    pub(super) fn on(
        evaluator: &mut Evaluator,
        receiver: CellId,
        source: &ResolvedSource,
        ambient: Option<&BranchBounds>,
        reachable: bool,
        fetch: &mut Fetch<'_>,
    ) -> Result<Self> {
        let bounds = match ambient {
            Some(outer) => BranchBounds::inside(outer, receiver, source.clone(), reachable),
            None => BranchBounds::new(receiver, source.clone(), reachable),
        };
        let mut context = Self::new(bounds);
        context.inhabited = reachable
            && ambient.is_none()
            && match source.kind() {
                Kind::Unit => true,
                Kind::Nominal(t) => {
                    t.single_literal().is_some()
                        || matches!(
                            t,
                            Type::Base(super::super::super::identity::BaseIdentity::Builtin(_))
                        )
                }
                _ => false,
            };
        let mut filters = Vec::new();
        let mut current = source;
        while let Some((parent, predicate)) = current.filter() {
            if let Some(id) = true_predicate(predicate, fetch)? {
                filters.push((id, boolean(true)?));
            } else if let Expr::Node(node) = predicate {
                if let ExpressionKind::NullCheck {
                    value: Expr::Input(id),
                } = &node.kind
                {
                    let null = Type::builtin(BuiltinKind::Null);
                    filters.push((
                        *id,
                        if node.meta.negated {
                            null.negate()
                        } else {
                            null
                        },
                    ));
                } else if matches!(&node.kind, ExpressionKind::Literal { value } if value.as_bool() != Some(true))
                    || matches!(node.kind, ExpressionKind::Null {})
                {
                    context.rows.clear();
                    break;
                }
            }
            current = parent;
        }
        for (body, target) in filters.into_iter().rev() {
            // Here we already know membership in the exact filter.
            let term = BoundTerm {
                body,
                argument: receiver,
            };
            context = context.refine(evaluator, In { term, target }, None, fetch)?;
        }
        Ok(context)
    }

    pub(super) fn reachable(&self) -> bool {
        !self.rows.is_empty()
    }

    /// On the declaring population both inputs of an image are the
    /// same immutable metric cell: one selects its domain, the other
    /// its body. A consumer of the public image may then drop null.
    fn declared_image(
        evaluator: &mut Evaluator,
        key: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<(Image, bool)> {
        count_work(WorkKind::TypeQuestions);
        evaluator.branches.budget.step()?;
        let metric = fetch.cell(&key)?;
        let (bound, nullable) = match (&metric.result.r#type, &metric.result.value) {
            (StaticType::Metric(dtype), Value::Metric(plan))
                if plan.shape == crate::model::MetricShape::Scalar =>
            {
                (dtype.result.clone(), plan.properties.nullable)
            }
            (_, Value::Error(cause)) => return Err(cause.clone().into()),
            _ => return Err("image requires a scalar metric".into()),
        };
        let term = BoundTerm {
            argument: key,
            body: key,
        };
        Ok((
            Image {
                term,
                expression: Expr::Input(term.body),
                parts: vec![ApplicationPart {
                    bound: bound.clone(),
                    covered: true,
                }],
                bound,
                inhabited: false,
            },
            nullable,
        ))
    }

    /// The one TypeOf walk. Retype every reachable alternative, then
    /// unite the bounds. A mixed proof of coverage cannot remove a guard
    /// from the shared expression used by the execution plan.
    pub(super) fn type_of(
        &self,
        evaluator: &mut Evaluator,
        binding: Binding<'_>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Image> {
        count_work(WorkKind::TypeQuestions);
        let Binding {
            argument,
            body,
            constraints,
        } = binding;
        let term = BoundTerm {
            argument: argument.cell,
            body: body.cell,
        };
        let mut expression = None;
        let mut parts = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            evaluator.branches.budget.step()?;
            let (value, mut dtype, applies) =
                evaluator.case_value(argument, body, row, &row.key()?, constraints, fetch)?;
            if applies
                && matches!(
                    body.formula.operation,
                    Operation::Call {
                        method: Method::And | Method::Or | Method::Not,
                        ..
                    }
                )
            {
                // A joint Boolean expression can be constant although
                // neither projected operand is (for example p OR NOT p).
                let mut reachable = Vec::new();
                for v in [
                    boolean(true)?,
                    boolean(false)?,
                    Type::builtin(BuiltinKind::Null),
                ] {
                    if !dtype.disjoint(&v)?
                        && !evaluator
                            .preimage(row.clone(), body.cell, &v, fetch, 0)?
                            .is_empty()
                    {
                        reachable.push(v);
                    }
                }
                dtype = Type::join_parts(reachable)?;
            }
            if self.rows.len() == 1 {
                expression = Some(value);
            }
            parts.push(ApplicationPart {
                bound: dtype,
                covered: applies,
            });
        }
        // A plan built on just one alternative can contain an elided
        // guard or a literal NULL. Build the common executable expression
        // on the whole receiver before dropping any of these guards.
        if self.rows.len() > 1 {
            let source = source::for_cell(&argument.cell, fetch)?;
            let all = BranchBounds::new(argument.cell, source, true);
            expression = Some(
                evaluator
                    .case_value(argument, body, &all, &all.key()?, constraints, fetch)?
                    .0,
            );
        }
        let mut bound = Type::join_parts(parts.iter().map(|p| p.bound.clone()).collect())?;
        for test in &self.assumptions {
            if test.term == term {
                bound = bound.restrict(&test.target)?;
            }
        }
        Ok(Image {
            term,
            expression: expression.unwrap_or_else(null_value),
            bound,
            parts,
            inhabited: self.inhabited,
        })
    }

    /// Decide inclusion by the very same set of violating assignments
    /// that becomes the next case remainder. Unknown assignments must
    /// survive and are not by themselves a counterexample.
    pub(super) fn fits(
        &self,
        evaluator: &mut Evaluator,
        image: &Image,
        target: &Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<(Decision, Self)> {
        let evidence = image.fits(target)?;
        let outside = self.inputs_in(evaluator, image, &target.negate(), fetch)?;
        let answer = if !outside.reachable() {
            Decision::Proved
        } else if outside.inhabited {
            Decision::Disproved
        } else {
            evidence
        };
        Ok((answer, outside))
    }

    /// Γ ∩ Pre(e,T). The symbolic condition uses the original body and
    /// argument. In particular no inverse function or injectivity is needed.
    pub(super) fn inputs_in(
        &self,
        evaluator: &mut Evaluator,
        image: &Image,
        target: &Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Self> {
        count_work(WorkKind::InputQuestions);
        if image.bound.disjoint(target)? {
            return Ok(Self::new(BranchBounds {
                reachable: false,
                ..BranchBounds::of_fact()
            }));
        }
        let condition = In {
            term: image.term,
            target: target.clone(),
        };
        let mut context = self.refine(evaluator, condition, Some(&image.parts), fetch)?;
        context.inhabited = self.inhabited && context.reachable() && image.bound.subtype(target)?;
        Ok(context)
    }

    fn refine(
        &self,
        evaluator: &mut Evaluator,
        condition: In,
        parts: Option<&[ApplicationPart]>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Self> {
        let mut rows = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            evaluator.branches.budget.step()?;
            if let Some(parts) = parts {
                let part = &parts[index];
                if part.bound.disjoint(&condition.target)? {
                    continue;
                }
                if !part.covered {
                    append(
                        &mut rows,
                        evaluator.guarded_preimage(
                            row.clone(),
                            condition.term,
                            &condition.target,
                            fetch,
                            0,
                        )?,
                    )?;
                    continue;
                }
            }
            append(
                &mut rows,
                evaluator.preimage(
                    row.clone(),
                    condition.term.body,
                    &condition.target,
                    fetch,
                    0,
                )?,
            )?;
        }
        let mut assumptions = self.assumptions.clone();
        assumptions.push_back(condition);
        count_work(WorkKind::InferenceContexts);
        Ok(Self {
            rows,
            assumptions,
            inhabited: false,
        })
    }

    pub(super) fn bound_for(&self, cell: CellId, dtype: &Type) -> Result<Type> {
        let mut parts = Vec::new();
        for row in &self.rows {
            parts.push(match row.types.get(&cell) {
                Some(bound) => dtype.restrict(bound)?,
                None => dtype.clone(),
            });
        }
        Type::join_parts(parts)
    }

    pub(super) fn projected(
        &self,
        evaluator: &mut Evaluator,
        value: CellId,
        dtype: &Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        count_work(WorkKind::TypeQuestions);
        let mut results = Vec::new();
        for row in &self.rows {
            results.push(
                match evaluator.projected_branch(&value, row, &row.key()?, fetch)? {
                    Some(narrowed) => dtype.restrict(value_type(&narrowed)?)?,
                    None => dtype.clone(),
                },
            );
        }
        let split = results.len() > 1;
        let result = Type::join_parts(results)?;
        // Projecting both Boolean outcomes of Defined(p), for example,
        // recovers Bool. Keep that existing signature when the projection
        // is the full original type.
        if split && dtype.subtype(&result)? {
            return Ok(dtype.clone());
        }
        Ok(result)
    }

    pub(super) fn assume(
        &self,
        evaluator: &mut Evaluator,
        condition: CellId,
        target: Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Self> {
        count_work(WorkKind::InputQuestions);
        let term = BoundTerm {
            body: condition,
            argument: self
                .rows
                .first()
                .and_then(|row| row.receiver)
                .unwrap_or(condition),
        };
        self.refine(evaluator, In { term, target }, None, fetch)
    }
}

fn append(rows: &mut Vec<BranchBounds>, mut more: Vec<BranchBounds>) -> Result<()> {
    if rows.len() + more.len() > MAX_ROWS {
        return Err(CoreError::Limit(format!(
            "inference exceeds {MAX_ROWS} joint alternatives"
        )));
    }
    rows.append(&mut more);
    Ok(())
}

fn boolean(value: bool) -> Result<Type> {
    Type::builtin(BuiltinKind::Bool).literal(&value.into())
}

impl Evaluator {
    /// Exact input and key for the planner, together with the static
    /// bound before the public image operation removes null.
    pub(in crate::semantic_plan::evaluation) fn declared_image(
        &mut self,
        key: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<(Type, bool, Source, Expr)> {
        let _scope = self.branches.budget.enter();
        let (image, nullable) = Context::declared_image(self, key, fetch)?;
        Ok((
            image.bound,
            nullable,
            Source::Input(image.term.argument),
            image.expression,
        ))
    }

    #[cfg(test)]
    pub(in crate::semantic_plan::evaluation) fn limit_inference_for_test(&mut self, steps: usize) {
        self.branches.budget.test_limit = Some(steps);
    }

    /// Exercise all three questions for exactly the same saved definition.
    #[cfg(test)]
    pub(in crate::semantic_plan::evaluation) fn check_inference(
        &mut self,
        argument: CellId,
        body: CellId,
        target: &Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<(Type, Decision, bool)> {
        let _scope = self.branches.budget.enter();
        let source = source::for_cell(&argument, fetch)?;
        let constraints = self.filter_constraints(&argument, fetch)?;
        let input = |cell, reader: &mut Fetch<'_>| -> Result<Input> {
            let (formula, value) = reader.read(&cell)?;
            Ok(Input {
                cell,
                formula,
                value,
            })
        };
        let argument = input(argument, fetch)?;
        let body = input(body, fetch)?;
        let reachable = !value_type(&argument.value)?.is_empty()?;
        let context = Context::on(self, argument.cell, &source, None, reachable, fetch)?;
        let image = context.type_of(
            self,
            Binding {
                body: &body,
                argument: &argument,
                constraints: &constraints,
            },
            fetch,
        )?;
        let (fits, outside) = context.fits(self, &image, target, fetch)?;
        Ok((image.bound, fits, !outside.reachable()))
    }

    /// Split the current assignment only where a test distinguishes
    /// values. The same order serves filters, case, choose and refinements.
    fn preimage(
        &mut self,
        mut row: BranchBounds,
        id: CellId,
        target: &Type,
        fetch: &mut Fetch<'_>,
        depth: usize,
    ) -> Result<Vec<BranchBounds>> {
        count_work(WorkKind::InputQuestions);
        self.branches.budget.step()?;
        if depth >= MAX_PREIMAGE_DEPTH {
            return Err(CoreError::Limit(format!(
                "preimage exceeds {MAX_PREIMAGE_DEPTH} nested operations"
            )));
        }
        let vertex = fetch.cell(&id)?;
        let entire = value_type(&vertex.result)?;
        if entire.disjoint(target)? {
            return Ok(Vec::new());
        }
        if matches!(vertex.result.r#type, StaticType::Literal(_)) {
            if let Some(exact) = self.exact_literal(id, fetch)? {
                if exact.disjoint(target)? {
                    return Ok(Vec::new());
                }
            }
            return Ok(vec![row]);
        }
        let subject = metric_behind(id, fetch)?;
        if let Some(known) = row.assumed_type(subject, fetch)? {
            if known.disjoint(target)? {
                return Ok(Vec::new());
            }
            if known.subtype(target)? {
                return Ok(vec![row]);
            }
        }
        if let Some(body) = published_body(&vertex, fetch)? {
            return self.preimage(row, body, target, fetch, depth + 1);
        }
        let desired = entire.restrict(target)?;
        if matches!(vertex.formula.operation, Operation::Case) {
            row.restrict(subject, entire, &desired)?;
            return self.case_preimage(row, &vertex.formula, target, None, fetch, depth + 1);
        }
        if let Operation::Call {
            method: Method::Choose | Method::Coalesce,
            arguments,
        } = &vertex.formula.operation
        {
            row.restrict(subject, entire, &desired)?;
            return self.choice_preimage(
                row,
                &vertex.formula,
                arguments,
                &desired,
                fetch,
                depth + 1,
            );
        }
        let boolean_type = Type::builtin(BuiltinKind::Bool);
        let null = Type::builtin(BuiltinKind::Null);
        if !entire.subtype(&boolean_type.union(&null)?)? || entire == &null {
            row.restrict(subject, entire, &desired)?;
            return Ok(row.reachable.then_some(row).into_iter().collect());
        }
        let truth = boolean(true)?;
        let falsity = boolean(false)?;
        let outcomes = [
            !desired.disjoint(&truth)?,
            !desired.disjoint(&falsity)?,
            !desired.disjoint(&null)?,
        ];
        if let Operation::Call { method, arguments } = &vertex.formula.operation {
            let inputs = &vertex.formula.inputs;
            match (method, inputs.as_slice()) {
                (Method::Not, [CellInput::Cell(value)]) => {
                    let [yes, no, missing] = outcomes;
                    row.restrict(subject, entire, &desired)?;
                    return self.preimage(
                        row,
                        *value,
                        &truth_set([no, yes, missing])?,
                        fetch,
                        depth + 1,
                    );
                }
                (Method::And | Method::Or, [CellInput::Cell(left), rest @ ..]) => {
                    row.restrict(subject, entire, &desired)?;
                    let right = match rest {
                        [CellInput::Cell(id)] => Some(*id),
                        _ => None,
                    };
                    let constant = arguments.first().and_then(cell_operation::Argument::scalar);
                    let mut results = Vec::new();
                    for (left_index, value) in [&truth, &falsity, &null].into_iter().enumerate() {
                        // Rows and columns follow TRUE, FALSE, NULL.
                        let table = if *method == Method::And {
                            [[0, 1, 2], [1, 1, 1], [2, 1, 2]]
                        } else {
                            [[0, 0, 0], [0, 1, 2], [0, 2, 2]]
                        };
                        let keep = table[left_index].map(|index| outcomes[index]);
                        if !keep.contains(&true) {
                            continue;
                        }
                        if let Some(constant) = constant {
                            let index = match constant.as_bool() {
                                Some(true) => 0,
                                Some(false) => 1,
                                None => 2,
                            };
                            if !keep[index] {
                                continue;
                            }
                        }
                        let rows = self.preimage(row.clone(), *left, value, fetch, depth + 1)?;
                        if let Some(right) = right.filter(|_| keep.contains(&false)) {
                            let requirement = truth_set(keep)?;
                            for part in rows {
                                append(
                                    &mut results,
                                    self.preimage(part, right, &requirement, fetch, depth + 1)?,
                                )?;
                            }
                        } else {
                            append(&mut results, rows)?;
                        }
                    }
                    return Ok(results);
                }
                _ => {}
            }
        }

        let mut results = Vec::new();
        let proof = self.proof_for_vertex(id, &vertex, fetch)?;
        for (outcome, possible) in [(Outcome::True, outcomes[0]), (Outcome::False, outcomes[1])] {
            if !possible {
                continue;
            }
            let mut part = row.clone();
            self.assume_condition(&mut part, id, outcome, fetch)?;
            let (own, entire, outcome_bound) = proof.own(outcome)?;
            if part.types.get(&own) != Some(&outcome_bound.bound) {
                part.restrict(own, entire, &outcome_bound.bound)?;
            }
            if !part.reachable {
                continue;
            }
            let constrained = match proof.implication(outcome)? {
                Some(Implication::Restrict { subject, bound, .. }) => {
                    Some((subject, bound.bound.clone(), None))
                }
                Some(Implication::Range {
                    subject,
                    entire,
                    interval,
                    ..
                }) => Some((subject, interval.narrow(entire.clone())?, Some(interval))),
                None => None,
            };
            if let Some((cell, requirement, range)) = constrained {
                let body = property_at_read(cell, fetch)?;
                if matches!(body.formula.operation, Operation::Case) {
                    append(
                        &mut results,
                        self.case_preimage(
                            part,
                            &body.formula,
                            &requirement,
                            range,
                            fetch,
                            depth + 1,
                        )?,
                    )?;
                    continue;
                }
                if matches!(
                    body.formula.operation,
                    Operation::Call {
                        method: Method::Choose
                            | Method::Coalesce
                            | Method::And
                            | Method::Or
                            | Method::Not,
                        ..
                    }
                ) {
                    // The newly recorded conclusion belongs to the result.
                    // Decompose it once before it can answer its own query.
                    let bound = part.types.remove(&cell).unwrap_or(requirement);
                    append(
                        &mut results,
                        self.preimage(part, cell, &bound, fetch, depth + 1)?,
                    )?;
                    continue;
                }
            }
            append(
                &mut results,
                self.comparison_parts(part, &vertex.formula, outcome, fetch)?,
            )?;
        }
        if outcomes[2] {
            row.restrict(subject, entire, &null)?;
            // A strict comparison is null precisely at a missing operand.
            // Stop each path at its first missing value to avoid overlaps.
            if proof.operands.is_empty() && row.reachable {
                results.push(row);
            } else {
                for operand in &proof.operands {
                    if !row.reachable {
                        break;
                    }
                    let mut missing = row.clone();
                    missing.restrict(operand.cell, &operand.entire, &null)?;
                    if missing.reachable {
                        results.push(missing);
                    }
                    row.restrict(operand.cell, &operand.entire, &operand.present.bound)?;
                }
            }
        }
        Ok(results)
    }

    /// choose evaluates one arm at true or false and yields null at
    /// null. coalesce advances only through a prefix of missing values.
    fn choice_preimage(
        &mut self,
        row: BranchBounds,
        formula: &CellFormula,
        arguments: &[cell_operation::Argument],
        target: &Type,
        fetch: &mut Fetch<'_>,
        depth: usize,
    ) -> Result<Vec<BranchBounds>> {
        let null = Type::builtin(BuiltinKind::Null);
        let mut selected = Vec::new();
        let allows_null = !target.disjoint(&null)?;
        let choose = matches!(
            formula.operation,
            Operation::Call {
                method: Method::Choose,
                ..
            }
        );
        let Some(CellInput::Cell(head)) = formula.inputs.first() else {
            return Err(broken("choice lost its first input")());
        };
        let head = *head;
        if choose && arguments.len() != 2 {
            return Err(broken("choose needs two arms")());
        }
        let cases = [boolean(true)?, boolean(false)?];
        let first = cell_operation::Argument::Input(0);
        let mut remaining = vec![row];
        let prefix = (!choose).then_some(&first).into_iter().chain(arguments);
        let wanted = if choose {
            target.clone()
        } else {
            target.without_null(&null)?
        };
        for (index, operand) in prefix.enumerate() {
            let mut next = Vec::new();
            for before in remaining {
                let paths = if choose {
                    next.push(before.clone());
                    self.preimage(before, head, &cases[index], fetch, depth)?
                } else {
                    vec![before]
                };
                for part in paths {
                    if let Some(index) = operand.input() {
                        let Some(CellInput::Cell(value)) = formula.inputs.get(index) else {
                            return Err(broken("choice lost an input")());
                        };
                        if !choose {
                            append(
                                &mut next,
                                self.preimage(part.clone(), *value, &null, fetch, depth)?,
                            )?;
                        }
                        append(
                            &mut selected,
                            self.preimage(part, *value, &wanted, fetch, depth)?,
                        )?;
                    } else {
                        let constant = self.basic_literal(operand, None)?.value.value_type;
                        if constant == null && !choose {
                            next.push(part);
                        } else if !constant.disjoint(&wanted)? {
                            append(&mut selected, vec![part])?;
                        }
                    }
                }
            }
            remaining = next;
            if remaining.is_empty() {
                break;
            }
        }
        if allows_null {
            if choose {
                for part in remaining {
                    append(
                        &mut selected,
                        self.preimage(part, head, &null, fetch, depth)?,
                    )?;
                }
            } else {
                append(&mut selected, remaining)?;
            }
        }
        Ok(selected)
    }

    /// The preimage of an ordered case uses the very same split of
    /// assignments as forward inference. Subtract the selected arm
    /// before asking whether its value belongs to the target.
    pub(super) fn case_preimage(
        &mut self,
        row: BranchBounds,
        formula: &CellFormula,
        target: &Type,
        range: Option<&Interval>,
        fetch: &mut Fetch<'_>,
        depth: usize,
    ) -> Result<Vec<BranchBounds>> {
        let [CellInput::Cell(receiver), pairs @ .., CellInput::Cell(default)] =
            formula.inputs.as_slice()
        else {
            return Err(broken("case lost its receiver or default")());
        };
        let source = source::for_cell(receiver, fetch)?;
        let truth = boolean(true)?;
        let mut remaining = vec![row];
        let mut selected = Vec::new();
        for pair in pairs.chunks_exact(2) {
            let [CellInput::Cell(condition), CellInput::Cell(value)] = pair else {
                return Err(broken("case lost a condition or value")());
            };
            let mut next = Vec::new();
            for row in remaining {
                append(
                    &mut next,
                    self.arm_preimage(
                        row.clone(),
                        *condition,
                        &truth.negate(),
                        None,
                        *receiver,
                        &source,
                        fetch,
                        depth,
                    )?,
                )?;
                for part in self.arm_preimage(
                    row, *condition, &truth, None, *receiver, &source, fetch, depth,
                )? {
                    append(
                        &mut selected,
                        self.arm_preimage(
                            part, *value, target, range, *receiver, &source, fetch, depth,
                        )?,
                    )?;
                }
            }
            remaining = next;
            if remaining.is_empty() {
                break;
            }
        }
        for row in remaining {
            append(
                &mut selected,
                self.arm_preimage(
                    row, *default, target, range, *receiver, &source, fetch, depth,
                )?,
            )?;
        }
        Ok(selected)
    }

    fn arm_preimage(
        &mut self,
        mut row: BranchBounds,
        id: CellId,
        target: &Type,
        range: Option<&Interval>,
        receiver: CellId,
        source: &ResolvedSource,
        fetch: &mut Fetch<'_>,
        depth: usize,
    ) -> Result<Vec<BranchBounds>> {
        if let Some(range) = range {
            let result = fetch.cell(&id)?;
            let exact = self.exact_literal(id, fetch)?;
            let entire = exact.as_ref().unwrap_or(value_type(&result.result)?);
            row.intersect_range(metric_behind(id, fetch)?, entire, range)?;
            if !row.reachable {
                return Ok(Vec::new());
            }
        }
        if matches!(fetch.cell(&id)?.result.r#type, StaticType::Metric(_)) {
            let domain = source::for_cell(&id, fetch)?;
            if !domain.is_unit() && !domain.covers(source)? {
                let term = BoundTerm {
                    body: id,
                    argument: receiver,
                };
                return self.guarded_preimage(row, term, target, fetch, depth);
            }
        }
        self.preimage(row, id, target, fetch, depth)
    }

    /// The preimage of an extended function is the ordinary preimage
    /// on the domain plus, only when null is wanted, its complement.
    /// Keep a dynamic population by identity. Its static bound cannot
    /// be used for subtracting it from the caller.
    fn guarded_preimage(
        &mut self,
        mut inside: BranchBounds,
        term: BoundTerm,
        target: &Type,
        fetch: &mut Fetch<'_>,
        depth: usize,
    ) -> Result<Vec<BranchBounds>> {
        let input = fetch.cell(&term.argument)?;
        let entire = value_type(&input.result)?;
        let metric = fetch.cell(&term.body)?;
        let StaticType::Metric(dtype) = &metric.result.r#type else {
            return self.preimage(inside, term.body, target, fetch, depth);
        };
        let domain = source::for_cell(&term.body, fetch)?;
        let mut rows = Vec::new();
        if !target.disjoint(&Type::builtin(BuiltinKind::Null))?
            && !inside.covered_by(&term.argument, &domain)?
        {
            let mut outside = inside.clone();
            if let Kind::Nominal(exact) = domain.kind() {
                outside.restrict(term.argument, entire, &exact.negate())?;
            }
            let facts = outside.populations.entry(term.argument).or_default();
            facts.excluded.push(domain.clone());
            if outside.reachable {
                rows.push(outside);
            }
        }
        inside.restrict(term.argument, entire, &dtype.domain)?;
        let facts = inside.populations.entry(term.argument).or_default();
        if inside.reachable && !covers_any(&facts.excluded, &domain)? {
            facts
                .included
                .push(domain.alternatives().cloned().collect());
            append(
                &mut rows,
                self.preimage(inside, term.body, target, fetch, depth)?,
            )?;
        }
        Ok(rows)
    }

    /// A finite side provides the partition. Ordering the other operand
    /// against each point is the same interval operation used for a
    /// literal comparison, including the strict complement on FALSE.
    fn comparison_parts(
        &mut self,
        row: BranchBounds,
        formula: &CellFormula,
        outcome: Outcome,
        fetch: &mut Fetch<'_>,
    ) -> Result<Vec<BranchBounds>> {
        use super::super::premises::{literal_order, End};
        use Method::{Eq, Gt, Gte, Lt, Lte, Ne};
        let (
            Operation::Call {
                method: method @ (Eq | Ne | Lt | Lte | Gt | Gte),
                ..
            },
            [CellInput::Cell(a), CellInput::Cell(b)],
        ) = (&formula.operation, formula.inputs.as_slice())
        else {
            return Ok(vec![row]);
        };
        let accepted = outcome == Outcome::True;
        let (a, b) = (metric_behind(*a, fetch)?, metric_behind(*b, fetch)?);
        if a == b
            || row
                .equal
                .iter()
                .any(|class| class.contains(&a) && class.contains(&b))
        {
            let reflexive = matches!(method, Eq | Lte | Gte);
            return Ok((accepted == reflexive).then_some(row).into_iter().collect());
        }
        let lhs = fetch.cell(&a)?;
        let rhs = fetch.cell(&b)?;
        let left = row.types.get(&a).unwrap_or(value_type(&lhs.result)?);
        let right = row.types.get(&b).unwrap_or(value_type(&rhs.result)?);
        let points = |dtype: &Type| -> Result<Option<Vec<Type>>> {
            if dtype == &Type::builtin(BuiltinKind::Bool) {
                return Ok(Some(vec![boolean(true)?, boolean(false)?]));
            }
            dtype
                .finite_literals()
                .map(|literals| {
                    literals
                        .into_iter()
                        .map(|(primitive, v)| primitive.literal(&v))
                        .collect()
                })
                .transpose()
        };
        let (fixed, other, own, peer, values) = if let Some(values) = points(left)? {
            (a, b, left, right, values)
        } else if let Some(values) = points(right)? {
            (b, a, right, left, values)
        } else {
            if matches!(method, Eq | Ne) && ((*method == Eq) == accepted) {
                let mut equal = row.clone();
                equal.equate(a, b, left, right)?;
                // Bindings of the same selected metric at now equal
                // arguments may already have acquired different bounds.
                let mut applications = BTreeMap::new();
                for id in equal.types.keys().copied().collect::<Vec<_>>() {
                    if let Some(key) = equal.equal_application(id, fetch)? {
                        if let Some(peer) = applications.insert(key, id) {
                            let derived = equal.types[&id].clone();
                            let known = equal.types[&peer].clone();
                            equal.equate(id, peer, &derived, &known)?;
                        }
                    }
                }
                return Ok(equal.reachable.then_some(equal).into_iter().collect());
            }
            return Ok(vec![row]);
        };
        let mut rows = Vec::new();
        for literal in values {
            self.branches.budget.step()?;
            let mut next = row.clone();
            next.restrict(fixed, own, &literal)?;
            if matches!(method, Eq | Ne) {
                let bound = if (*method == Eq) == accepted {
                    literal
                } else {
                    literal.negate()
                };
                next.restrict(other, peer, &bound)?;
            } else if literal_order(&literal, &literal).is_some() {
                let inclusive = matches!(method, Lte | Gte) == accepted;
                let lower = (matches!(method, Lt | Lte) == (fixed == a)) == accepted;
                let end = Some(End { literal, inclusive });
                let interval = if lower {
                    Interval {
                        lower: end,
                        upper: None,
                    }
                } else {
                    Interval {
                        lower: None,
                        upper: end,
                    }
                };
                next.intersect_range(other, peer, &interval)?;
            }
            if next.reachable {
                append(&mut rows, vec![next])?;
            }
        }
        Ok(rows)
    }
}

fn truth_set(include: [bool; 3]) -> Result<Type> {
    let values = [
        boolean(true)?,
        boolean(false)?,
        Type::builtin(BuiltinKind::Null),
    ];
    Type::join_parts(
        values
            .into_iter()
            .zip(include)
            .filter_map(|(v, keep)| keep.then_some(v))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_needs_a_witness_and_is_vacuous_on_the_empty_image() -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let mut image = Image {
            term: BoundTerm {
                argument: CellId::digest(b"D"),
                body: CellId::digest(b"f"),
            },
            expression: null_value(),
            bound: null.clone(),
            parts: Vec::new(),
            inhabited: false,
        };
        let empty = Type::empty();
        assert_eq!(image.fits(&empty)?, Decision::Unknown);
        image.inhabited = true;
        assert_eq!(image.fits(&empty)?, Decision::Disproved);
        assert_eq!(image.fits(&null)?, Decision::Proved);
        image.bound = null.join(&boolean(true)?)?;
        assert_eq!(image.fits(&null)?, Decision::Unknown);
        image.bound = empty.clone();
        image.inhabited = false;
        assert_eq!(image.fits(&empty)?, Decision::Proved);
        Ok(())
    }

    #[test]
    fn a_failed_question_cannot_consume_the_next_questions_budget() -> Result<()> {
        let mut budget = Budget::default();
        {
            let _outer = budget.enter();
            budget.steps = MAX_STEPS;
            let _nested = budget.enter();
            assert!(matches!(budget.step(), Err(CoreError::Limit(_))));
        }
        let _independent = budget.enter();
        budget.step()?;
        assert_eq!(budget.steps, 1);
        Ok(())
    }
}

//! Ordered choice on the receiver's fact. Branch proofs refine immutable cell
//! inputs for analysis without changing their identities or published results.
use super::*;
use crate::semantic_plan::domains::Decision;
#[cfg(test)]
use super::premises::SubjectBounds;
use std::sync::{Arc, OnceLock};
use crate::formula::{Branch, ExpressionKind, Metadata};
use crate::semantic_plan::subject::{push_conjuncts, term, Term};
use crate::semantic_plan::values::{metric_behind, ValueProperty};

mod conditional_fields;
mod inference;
use inference::{Binding, Context};
mod outcomes;
pub(super) use outcomes::CaseResult;
mod history;
pub(super) use conditional_fields::property_at_read;

pub(super) type Fetch<'a> = dyn crate::storage::ReadCells + 'a;
const CONDITION: &str =
    "case condition must be a Bool expression; use x:is(...) to test membership";

/// The metric that a publication or an unguarded read on a set returns on
/// the same fact. A guarded read can be Null where its metric is not, and a
/// relation reads another fact.
fn published_body(vertex: &crate::storage::GraphCell, fetch: &mut Fetch<'_>) -> Result<Option<CellId>> {
    if !matches!(vertex.formula.operation, Operation::Member(_) | Operation::Formula { .. }) {
        return Ok(None);
    }
    super::super::application::direct_set_metric(&vertex.result.value, fetch)
}

/// In a filter, a successful guarded application proves the body on
/// the current fact. This implication is one-way: the naked predicate
/// alone cannot replace its guarded filter for domain comparisons.
pub(super) fn true_predicate(expr: &Expr, fetch: &mut Fetch<'_>) -> Result<Option<CellId>> {
    if let Expr::Input(id) = expr {
        return Ok(Some(*id));
    }
    let mut current = expr;
    while let Expr::Node(node) = current {
        let ExpressionKind::Case { branches, default } = &node.kind else { return Ok(None) };
        let [branch] = branches.as_slice() else { return Ok(None) };
        if node.meta.negated || !matches!(default, Expr::Node(null) if matches!(null.kind, ExpressionKind::Null {})) {
            return Ok(None);
        }
        current = &branch.then_value;
        if let Expr::Apply { function, receiver } = current {
            if matches!(fetch.cell(receiver)?.result.value, Value::Set { .. }) {
                return Ok(Some(*function));
            }
        }
    }
    Ok(None)
}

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

/// A predicate's exact true range on one of its inputs.
#[derive(Clone)]
pub(crate) struct StaticTest {
    pub(crate) subject: CellId,
    pub(crate) entire: Type,
    pub(crate) bound: Type,
    pub(crate) ancestors: Vec<(CellId, Type, Vec<String>)>,
    presence: Option<bool>,
}

/// The value range and the Boolean proposition tested by one filter.
#[derive(Clone, Debug)]
pub(crate) struct FilterBound {
    value: Option<(Term, Type)>,
    proposition: (Proposition, Type),
    /// The nullable values a TRUE test proves present: the test itself and
    /// the operands of its comparison (§3.2, rules 2 and 3).
    present: Vec<Term>,
}

impl FilterBound {
    /// A test that is true exactly where `subject` lies in `bound`.
    #[cfg(test)]
    pub(crate) fn value_test(subject: Term, bound: Type) -> Self {
        Self {
            value: Some((subject.clone(), bound)),
            proposition: (
                Proposition::Predicate(subject),
                Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool),
            ),
            present: Vec::new(),
        }
    }

    fn shared_subject<'a>(&'a self, other: &'a Self) -> Option<(&'a Type, &'a Type)> {
        let (subject, left) = self.value.as_ref()?;
        let (candidate, right) = other.value.as_ref()?;
        (subject == candidate).then_some((left, right))
    }

    pub(crate) fn covers(&self, other: &Self) -> Result<bool> {
        if self.proposition.0 == other.proposition.0
            && other.proposition.1.subtype(&self.proposition.1)?
        {
            return Ok(true);
        }
        match self.shared_subject(other) {
            Some((bound, candidate)) => candidate.subtype(bound),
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
        // Strict comparisons never select NULL. Compare their true sets
        // only for the same term and population. Use the same literal order
        // as case refinements (in particular, no database text collation).
        if let (Some((a, left)), Some((b, right))) =
            (self.comparison_interval(), other.comparison_interval())
        {
            if a == b && left.intersect(&right).is_empty() {
                return same_grain();
            }
        }
        // `x:is()` selects no fact on which the other test needs `x`.
        if self.only_absent(&other.present)? || other.only_absent(&self.present)? {
            return same_grain();
        }
        match self.shared_subject(other) {
            // Range intersection can require DNF of accumulated exclusions.
            // Reject different population recipes before doing that work;
            // the grain comparison rejects unequal operation arguments first.
            Some((left, right)) if same_grain()? => left.disjoint(right),
            _ => Ok(false),
        }
    }

    /// Whether this filter keeps only facts on which one of `terms` is NULL.
    fn only_absent(&self, terms: &[Term]) -> Result<bool> {
        let Some((subject, range)) = &self.value else { return Ok(false) };
        Ok(terms.contains(subject)
            && range.subtype(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))?)
    }

    fn comparison_interval(&self) -> Option<(&Term, Interval)> {
        use super::premises::End;
        if let Some((subject, literal, below, inclusive)) = self.literal_comparison() {
            let end = Some(End { literal: literal.clone(), inclusive });
            let interval = if below {
                Interval { lower: None, upper: end }
            } else {
                Interval { lower: end, upper: None }
            };
            return Some((subject, interval));
        }
        let (
            Proposition::Comparison(
                Operator::Equal,
                Compared::Expression(subject),
                Compared::Literal(literal),
            ),
            truth,
        ) = &self.proposition else { return None };
        if !truth.single_literal()?.1.as_bool()? {
            return None;
        }
        let end = Some(End { literal: literal.clone(), inclusive: true });
        Some((subject, Interval { lower: end.clone(), upper: end }))
    }

    /// `subject < literal` and its relatives: the subject, the literal and
    /// which side of it the subject lies on (`below`, `inclusive`).
    pub(crate) fn literal_comparison(&self) -> Option<(&Term, &Type, bool, bool)> {
        let (Proposition::Comparison(operator, Compared::Expression(subject), Compared::Literal(literal)), truth) =
            &self.proposition
        else {
            return None;
        };
        let truth = truth.single_literal()?.1.as_bool()?;
        // `x < v` (true), `x >= v` (false), `x <= v` (true), `x > v` (false).
        match (operator, truth) {
            (Operator::Less, true) => Some((subject, literal, true, false)),
            (Operator::Less, false) => Some((subject, literal, false, true)),
            (Operator::LessEqual, true) => Some((subject, literal, true, true)),
            (Operator::LessEqual, false) => Some((subject, literal, false, false)),
            _ => None,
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

/// Only context-independent implications live on the predicate. A reader
/// that overrides inputs owns its own vertices and hence its own proofs.
pub(crate) type PredicateProof = Arc<PredicateEvidence>;

pub(crate) struct PredicateEvidence {
    /// The tested metric behind its publications. Every reading path of one
    /// metric is the same subject on a fact (§3.2), so all the cells of an
    /// implication are named by that metric.
    subject: Option<CellId>,
    value: Option<StaticTest>,
    membership: Option<Membership>,
    subject_term: Option<Term>,
    parent_terms: Vec<Term>,
    pub(super) filter: Arc<FilterBound>,
    total: bool,
    range: Option<OrderedTest>,
    /// The nullable operands of a comparison.
    operands: Vec<Operand>,
    decisions: [OnceLock<Option<PredicateBound>>; 2],
    /// The test itself takes the value of its outcome: TRUE, FALSE, or
    /// anything but TRUE, including NULL (§3.2).
    own: OwnTest,
}

struct OwnTest {
    cell: CellId,
    term: Term,
    entire: Type,
    bounds: [OnceLock<PredicateBound>; 3],
}

impl OwnTest {
    fn bound(&self, outcome: Outcome) -> Result<&PredicateBound> {
        let index = match outcome {
            Outcome::True => 0,
            Outcome::False => 1,
            Outcome::NotTrue => 2,
        };
        if let Some(bound) = self.bounds[index].get() {
            return Ok(bound);
        }
        let truth = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool);
        let range = match outcome {
            Outcome::True => truth.literal(&true.into())?,
            Outcome::False => truth.literal(&false.into())?,
            Outcome::NotTrue => truth.literal(&true.into())?.negate(),
        };
        let bound = PredicateBound {
            term: self.term.clone(),
            bound: self.entire.restrict(&range)?,
            ancestors: Vec::new(),
            excluded: Vec::new(),
        };
        let _ = self.bounds[index].set(bound);
        Ok(self.bounds[index].get().expect("own bound just set"))
    }
}

/// An expression a comparison reads. A TRUE or FALSE comparison has no NULL
/// operand (§3.2, rule 3), whatever stands on its other side.
pub(super) struct Operand {
    pub(super) cell: CellId,
    pub(super) entire: Type,
    parents: Vec<(CellId, Type, Vec<String>)>,
    pub(super) present: PredicateBound,
}

struct OrderedTest {
    subject: CellId,
    term: Term,
    entire: Type,
    intervals: [Interval; 2],
}

/// The same restriction indexed by logical term for readers and by cell
/// for local retyping. Each ancestor is restricted before projecting back
/// down to any sibling, preserving correlations within a tuple union.
pub(super) struct PredicateBound {
    pub(super) term: Term,
    pub(super) bound: Type,
    pub(super) ancestors: Vec<(Term, Type)>,
    pub(super) excluded: Vec<Type>,
}

/// FALSE is the second arm of choose. A CASE continuation also admits NULL.
#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub(super) enum Outcome {
    True,
    False,
    NotTrue,
}

impl Outcome {
    pub(super) fn branch(selected: bool) -> Self {
        if selected { Self::True } else { Self::NotTrue }
    }
}

/// One interpretation of a test for both local retyping (by cell) and
/// premises at a reading position (by logical subject).
pub(super) enum Implication<'a> {
    Range { subject: CellId, term: &'a Term, entire: &'a Type, interval: &'a Interval },
    Restrict {
        subject: CellId,
        entire: &'a Type,
        parents: &'a [(CellId, Type, Vec<String>)],
        bound: &'a PredicateBound,
    },
}

impl PredicateEvidence {
    /// The restriction of the test's own value under an outcome.
    pub(super) fn own(&self, outcome: Outcome) -> Result<(CellId, &Type, &PredicateBound)> {
        Ok((self.own.cell, &self.own.entire, self.own.bound(outcome)?))
    }

    pub(super) fn implication(&self, outcome: Outcome) -> Result<Option<Implication<'_>>> {
        let accepted = outcome == Outcome::True;
        if let Some(test) = &self.range {
            crate::interrupt::check()?;
            return Ok((self.total || outcome != Outcome::NotTrue).then(|| Implication::Range {
                subject: test.subject,
                term: &test.term,
                entire: &test.entire,
                interval: &test.intervals[usize::from(accepted)],
            }));
        }
        let Some(bound) = self.decision(accepted)? else { return Ok(None) };
        let (subject, entire, parents) = self.subject().expect("decision subject");
        Ok(Some(Implication::Restrict { subject, entire, parents, bound }))
    }

    /// The operands this outcome proves present. A comparison that is not
    /// TRUE may be NULL, so it proves none.
    pub(super) fn present_operands(&self, outcome: Outcome) -> &[Operand] {
        if outcome == Outcome::NotTrue { &[] } else { &self.operands }
    }

    pub(super) fn subject(&self) -> Option<(CellId, &Type, &[(CellId, Type, Vec<String>)])> {
        let subject = self.subject?;
        if let Some(test) = &self.value {
            return Some((subject, &test.entire, &test.ancestors));
        }
        let test = self.membership.as_ref()?;
        Some((subject, &test.subject_type, &test.ancestors))
    }

    pub(super) fn decision(&self, accepted: bool) -> Result<Option<&PredicateBound>> {
        crate::interrupt::check()?;
        let slot = &self.decisions[usize::from(accepted)];
        if let Some(proof) = slot.get() {
            return Ok(proof.as_ref());
        }
        let proof = self.compute_decision(accepted)?;
        // A cancelled proof or failed read must leave the slot empty.
        let _ = slot.set(proof);
        Ok(slot.get().expect("completed implication").as_ref())
    }

    /// The values that do not pass a static test. For a negated one these
    /// are its own target, not a double complement: a rejected `e:ne(v)`
    /// leaves the literal `v`.
    fn rejected(&self, accepted: &Type) -> Result<Type> {
        match &self.membership {
            Some(test) if test.negated && test.comparison => {
                test.target.union(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))
            }
            Some(test) if test.negated => Ok(test.target.clone()),
            _ => Ok(accepted.negate()),
        }
    }

    fn compute_decision(&self, accepted: bool) -> Result<Option<PredicateBound>> {
        let Some((_, entire, parents)) = self.subject() else { return Ok(None) };
        let mut excluded = Vec::new();
        let bound = if let Some(test) = &self.value {
            let positive = &test.bound;
            // A rejected CASE arm includes a NULL condition. Complement
            // only the exact true set, never a dynamic upper bound.
            if accepted {
                positive.clone()
            } else {
                if parents.is_empty() {
                    if let Some(literals) = test.bound.finite_literals() {
                        excluded = literals.into_iter().map(|(primitive, value)| primitive.literal(&value))
                            .collect::<Result<Vec<_>>>()?;
                    }
                }
                // The caller already has a subset of the subject's type.
                // Apply a finite exclusion directly to that subset. Building
                // the whole nullable complement first would force a second
                // intersection of two unions with distinct exclusions.
                if excluded.is_empty() {
                    entire.restrict(&self.rejected(positive)?)?
                } else {
                    positive.negate()
                }
            }
        } else {
            let test = self.membership.as_ref().expect("membership subject");
            entire.restrict(&test.bound(accepted)?)?
        };
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let mut ancestors = Vec::with_capacity(parents.len());
        for ((_, dtype, roles), parent) in parents.iter().zip(&self.parent_terms) {
            ancestors.push((parent.clone(), dtype.restrict_projection(roles, &bound, &null)?));
        }
        let term = self.subject_term.clone().expect("decision subject");
        Ok(Some(PredicateBound { term, bound, ancestors, excluded }))
    }
}

/// The values a projection `e.f.g` reads through, nearest first, with the
/// path from each of them to the projected field.
fn projection_parents(
    subject: &Input,
    fetch: &mut Fetch<'_>,
) -> Result<Vec<(CellId, Type, Vec<String>)>> {
    let mut parents = Vec::new();
    let mut path = Vec::new();
    let mut projection = subject.formula.clone();
    while let Operation::Member(member) = &projection.operation {
        let (true, Some(role), Some(CellInput::Cell(parent))) =
            (member.projection, &member.name, projection.inputs.first())
        else {
            break;
        };
        let (formula, value) = fetch.read(parent)?;
        path.insert(0, role.clone());
        parents.push((metric_behind(*parent, fetch)?, value_type(&value)?.clone(), path.clone()));
        projection = formula;
    }
    Ok(parents)
}

struct Membership {
    subject: CellId,
    subject_type: Type,
    negated: bool,
    comparison: bool,
    ancestors: Vec<(CellId, Type, Vec<String>)>,
    target: Type,
    static_target: Type,
    population: Vec<ResolvedSource>,
    dynamic: Vec<ResolvedSource>,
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
    /// The set whose fact is assumed about; none outside any case.
    receiver: Option<CellId>,
    types: BTreeMap<CellId, Type>,
    ranges: BTreeMap<CellId, Interval>,
    /// Strict equality is only recorded in rows where both operands are
    /// present. Each class contains complete bound expressions.
    equal: Vec<std::collections::BTreeSet<CellId>>,
    populations: BTreeMap<CellId, PopulationBounds>,
    reachable: bool,
    /// The part of a recovered union the facts belong to.
    part: Option<PartPopulation>,
    /// Cells whose type the assumption itself fixes (projections of the
    /// assumed term): their narrowed type is the bound, not re-derived from
    /// their inputs.
    assumed: std::collections::BTreeSet<CellId>,
}

/// What `types_assuming` knows about the facts it types its inputs on: the
/// values of terms on them, and the part of a recovered union they belong
/// to.
pub(crate) struct Assumption {
    pub facts: Vec<(Term, Type)>,
    pub part: Option<PartPopulation>,
}

impl Assumption {
    fn bound(&self, subject: &Term, null: &Type) -> Result<Option<Type>> {
        super::premises::bound_from_facts(subject, null, self.facts.iter())
    }
}

/// The facts belong to `included` and every enclosing union. Each partition
/// stores all sibling exclusions once and identifies the selected member.
#[derive(Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub(crate) struct PartPopulation {
    pub included: String,
    pub parents: Vec<String>,
    pub domain: Option<Type>,
    pub excluded: Vec<(source::Partition, usize)>,
}

impl PartPopulation {
    /// Explicit inclusion and exclusion decide membership first. Only the
    /// part's fact type can prove membership of a nominal set. Bounds of
    /// metrics (including a partition discriminator) describe their results.
    pub(crate) fn membership(&self, key: &str, nominal: Option<&Type>) -> Result<Option<bool>> {
        if let Some(known) = self.contains(key) {
            return Ok(Some(known));
        }
        let (Some(inside), Some(domain)) = (&self.domain, nominal) else { return Ok(None) };
        if inside.subtype(domain)? {
            Ok(Some(true))
        } else if inside.disjoint(domain)? {
            Ok(Some(false))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn excludes(&self, key: &str) -> bool {
        self.excluded.iter().any(|(partition, selected)| partition.excludes(*selected, key))
    }

    /// Whether this part decides membership in the population `key`.
    pub(crate) fn contains(&self, key: &str) -> Option<bool> {
        if key == self.included || self.parents.iter().any(|parent| parent == key)
            || self.excluded.iter().any(|(partition, selected)| partition.included_parent(*selected, key))
        {
            Some(true)
        } else if self.excludes(key) {
            Some(false)
        } else {
            None
        }
    }
}

/// Branch narrowing of one evaluation. A result under a set of assumptions
/// depends on the cell, assumptions and remaining case depth, so shared inputs
/// are walked once per such context rather than once per path (review 8, 4.1).
#[derive(Default)]
pub(super) struct BranchMemo {
    narrowed: std::collections::HashMap<(String, CellId, Nesting), (CellFormula, Completed, bool)>,
    budget: inference::Budget,
    /// Assumptions under which a case cell is re-evaluated: its own branches
    /// add to them instead of starting from none.
    ambient: Option<(Vec<CellInput>, BranchBounds)>,
    nesting: Nesting,
    /// Take none of the shortcuts, to compare the results: every branch is
    /// keyed by its whole context and every nested case within the limit is
    /// typed again.
    #[cfg(test)]
    pub(super) exhaustive: bool,
}

/// The base metrics an expression reads, directly or through any input,
/// `when` and declaration domain included. Two expressions read a common
/// metric exactly when they share a base one: whatever a shared metric is
/// computed from is read by both. Most cells read none or one of their own,
/// and a cell that adds nothing shares the set of its input.
#[derive(Clone, Default)]
pub(crate) enum Support {
    #[default]
    Nothing,
    One(CellId),
    Many(Arc<im::HashSet<CellId>>),
}

impl Support {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Nothing)
    }

    fn len(&self) -> usize {
        match self {
            Self::Nothing => 0,
            Self::One(_) => 1,
            Self::Many(metrics) => metrics.len(),
        }
    }

    fn contains(&self, metric: &CellId) -> bool {
        match self {
            Self::Nothing => false,
            Self::One(own) => own == metric,
            Self::Many(metrics) => metrics.contains(metric),
        }
    }

    fn is_disjoint(&self, other: &Self) -> bool {
        let (small, large) = if self.len() <= other.len() { (self, other) } else { (other, self) };
        match small {
            Self::Nothing => true,
            Self::One(metric) => !large.contains(metric),
            Self::Many(metrics) => !metrics.iter().any(|metric| large.contains(metric)),
        }
    }

    fn include(&mut self, metric: CellId) {
        if self.contains(&metric) {
            return;
        }
        match self {
            Self::Nothing => *self = Self::One(metric),
            Self::One(own) => *self = Self::Many(Arc::new(im::hashset![*own, metric])),
            Self::Many(metrics) => {
                Arc::make_mut(metrics).insert(metric);
            }
        }
    }

    fn union(&mut self, mut other: Self) {
        if matches!((&*self, &other), (Self::Many(a), Self::Many(b)) if Arc::ptr_eq(a, b)) {
            return;
        }
        if self.len() < other.len() {
            std::mem::swap(self, &mut other);
        }
        match other {
            Self::Nothing => {}
            Self::One(metric) => self.include(metric),
            Self::Many(metrics) => metrics.iter().for_each(|metric| self.include(*metric)),
        }
    }
}

/// What a cell reads and what the tests inside it decide on.
#[derive(Clone)]
pub(crate) struct CellSupport {
    base: Support,
    /// The short error-checking walk and the full walk. The last layer
    /// includes every nested case, regardless of the graph depth.
    open: Vec<Consulted>,
    /// The names of this very value: itself and what it reads by another
    /// name or as a projection.
    names: Support,
    own: Support,
    /// Until the inputs are known, how this cell uses them.
    role: Role,
    /// Its inputs are one nested case deeper.
    case: bool,
    /// Its type depends on a condition about the same fact.
    conditional: bool,
    flow: Flow,
    /// The type without Null, and whether it admits Null.
    present: Option<crate::semantic_plan::types::TypeId>,
    nullable: bool,
    /// Null stays possible whatever the tests decide.
    optional: bool,
}

/// How the type of a value follows from the types of its inputs.
#[derive(Clone, Copy, PartialEq)]
enum Flow {
    /// The declared type of a field, or one literal.
    Own,
    /// The arms of a case that can be taken.
    Arms,
    /// The first operand that is not null.
    First,
    /// The metric of an application or a publication.
    Metric,
    /// All operands, null when one of them is.
    Operands,
    Other,
}

impl Flow {
    fn of(formula: &CellFormula, dtype: &Type) -> Result<Self> {
        let flow = match &formula.operation {
            _ if dtype.single_literal().is_some() => return Ok(Self::Own),
            Operation::SourceField { .. } => return Ok(Self::Own),
            Operation::Case | Operation::Call { method: Method::Choose, .. } => Self::Arms,
            Operation::Call { method: Method::Coalesce, .. } => Self::First,
            Operation::Member(member) if !member.projection => Self::Metric,
            Operation::Formula { .. } => Self::Metric,
            Operation::Binary { .. } | Operation::Unary(_) => Self::Operands,
            Operation::Call {
                method: Method::Round | Method::Floor | Method::Ceil | Method::Abs | Method::Lower | Method::Upper
                    | Method::Strip | Method::Substring | Method::SplitPart | Method::ToString | Method::ToNumber,
                ..
            } => Self::Operands,
            _ => Self::Other,
        };
        // A test decides a Boolean itself.
        let boolean = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool);
        Ok(if dtype.disjoint(&boolean)? { flow } else { Self::Other })
    }
}

#[derive(Clone)]
struct Consulted {
    /// Every metric read, the value itself included.
    read: Support,
    /// Base metrics of the conditions that properties depend on. Those are
    /// compared by term, so another reading path of a subject counts.
    conditions: Support,
    /// The tests a value depends on, with their direct operands: conditions
    /// of cases, `when`, filters of a domain and Boolean values.
    tested: Support,
    /// The metrics its type follows from, when no decision of a test changes
    /// that type, Null aside: every arm of a case has it.
    settled: Option<Support>,
}

impl Default for Consulted {
    fn default() -> Self {
        Self {
            read: Support::Nothing,
            conditions: Support::Nothing,
            tested: Support::Nothing,
            settled: Some(Support::Nothing),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Value,
    /// An application, a publication or a projection.
    Name,
    /// A Boolean of its operands.
    Test,
    /// A stored Boolean, or another name of one.
    Flag,
}

impl CellSupport {
    /// What narrowing consults with `cases` nested cases left to open.
    fn within(&self, cases: usize) -> &Consulted {
        &self.open[cases.min(self.open.len() - 1)]
    }
}

impl ValueProperty for CellSupport {
    fn slot(cell: &crate::storage::GraphCell) -> &OnceLock<Self> {
        &cell.queries().support
    }

    fn inputs(cell: &crate::storage::GraphCell, pending: &mut Vec<CellId>) -> Result<Self> {
        let inputs = crate::semantic_plan::subject::cells(&cell.formula);
        #[cfg(test)]
        super::work::note(|work| work.support_edges += inputs.len());
        pending.extend(inputs);
        let (mut names, mut role) = (Support::Nothing, Role::Value);
        let (mut flow, mut present, mut nullable) = (Flow::Other, None, false);
        if let StaticType::Metric(MetricType { result: dtype, .. }) | StaticType::Literal(dtype) = &cell.result.r#type {
            let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
            let value = dtype.without_null(&null)?;
            nullable = !dtype.disjoint(&null)?;
            flow = Flow::of(&cell.formula, &value)?;
            present = Some(value.identity());
        }
        if let StaticType::Metric(dtype) = &cell.result.r#type {
            names = Support::One(cell.formula.id()?);
            let boolean = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool);
            let named = matches!(cell.formula.operation, Operation::Member(_) | Operation::Formula { .. });
            role = match (named, !dtype.result.disjoint(&boolean)?) {
                (true, true) => Role::Flag,
                (true, false) => Role::Name,
                (false, true) => Role::Test,
                (false, false) => Role::Value,
            };
        }
        Ok(Self {
            base: Support::Nothing,
            open: vec![Consulted::default()],
            own: names.clone(),
            names,
            role,
            case: narrows_branches(&cell.formula),
            conditional: cell.formula.conditional_result(),
            flow,
            present,
            nullable,
            optional: flow == Flow::Own && nullable && !cell.formula.conditional_result(),
        })
    }

    fn combine(&mut self, mut input: Self) {
        self.base.union(std::mem::take(&mut input.base));
        if self.role == Role::Test {
            for layer in &mut input.open {
                layer.tested.union(input.names.clone());
            }
        }
        self.follow(&mut input);
        if self.case {
            input.open.insert(0, Consulted::default());
            // Only the diagnostic fallback has a bounded view. Preserve
            // the complete transitive support in the last slot.
            if input.open.len() > CHECKED_CASES + 2 {
                input.open.remove(CHECKED_CASES + 1);
            }
        }
        while self.open.len() < input.open.len() {
            self.open.extend(self.open.last().cloned());
        }
        let last = input.open.len() - 1;
        for (cases, own) in self.open.iter_mut().enumerate() {
            let from = &input.open[cases.min(last)];
            own.read.union(from.read.clone());
            own.conditions.union(from.conditions.clone());
            own.tested.union(from.tested.clone());
            own.settled = match (own.settled.take(), &from.settled) {
                (Some(mut own), Some(from)) => {
                    own.union(from.clone());
                    Some(own)
                }
                _ => None,
            };
        }
        if matches!(self.role, Role::Name | Role::Flag) {
            self.names.union(input.names);
        }
    }

    fn finish(mut self, value: &Completed) -> Result<Self> {
        // A metric that reads no other metric is a base one.
        if matches!(value.r#type, StaticType::Metric(_)) && self.base.is_empty() {
            self.base = self.names.clone();
        }
        for layer in &mut self.open {
            layer.read.union(self.names.clone());
            if self.conditional {
                layer.conditions.union(self.base.clone());
            }
            if matches!(self.role, Role::Test | Role::Flag) {
                layer.tested.union(self.names.clone());
            }
            match &mut layer.settled {
                Some(metrics) if self.flow != Flow::Other => metrics.union(self.own.clone()),
                settled => *settled = None,
            }
        }
        Ok(self)
    }
}

impl CellSupport {
    /// Leave in `input` what the type of this cell follows from.
    fn follow(&mut self, input: &mut Self) {
        let same = input.present == self.present;
        let followed = match self.flow {
            Flow::Own | Flow::Other => None,
            _ if input.present.is_none() => None,
            // The type of this case has no Boolean: this is a condition.
            Flow::Arms if matches!(input.role, Role::Test | Role::Flag) => None,
            Flow::Arms => Some(same),
            // An operand that may always be null never ends the choice.
            Flow::First => Some(same || input.optional && !self.nullable),
            Flow::Metric => same.then(|| {
                self.optional |= input.optional;
                true
            }),
            Flow::Operands => {
                self.optional |= input.optional;
                Some(true)
            }
        };
        for layer in &mut input.open {
            match followed {
                Some(true) => {}
                Some(false) => layer.settled = None,
                None => layer.settled = Some(Support::Nothing),
            }
        }
    }
}

/// Whether the cell types its inputs again under its own branches.
fn narrows_branches(formula: &CellFormula) -> bool {
    matches!(formula.operation, Operation::Case | Operation::Call { method: Method::Choose, .. })
}

/// Case cells being re-evaluated under branch assumptions inside one another,
/// and how many of them may be.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Nesting {
    level: usize,
    limit: usize,
}

impl Default for Nesting {
    fn default() -> Self {
        Self { level: 0, limit: super::super::depth::MAX_FORMULA_DEPTH }
    }
}

impl Nesting {
    fn inside(self, case: bool) -> Self {
        Self { level: (self.level + usize::from(case)).min(self.limit), ..self }
    }

    fn left(self) -> usize {
        // Even the short diagnostic walk takes preimages through deeper
        // cases. Only opening a case is subject to its smaller limit.
        super::super::depth::MAX_FORMULA_DEPTH.saturating_sub(self.level)
    }
}

/// Historical fixture size. Inference has no cutoff at this depth.
#[cfg(test)]
pub(super) const NESTED_CASES: usize = 8;
/// A value that is ill-typed under the condition of its own case is an error,
/// also when it reads a nested case that this condition narrows. Refinements
/// further inside add no error, nor does an ill-typed part of a nested case:
/// that case keeps its type as a whole (§3.2).
const CHECKED_CASES: usize = 1;

impl BranchMemo {
    /// Branch contexts under which expressions were typed again.
    #[cfg(test)]
    pub(super) fn contexts(&self) -> usize {
        self.narrowed.len()
    }
}

#[derive(Clone, Default, serde::Serialize)]
struct PopulationBounds {
    // Each bound is a union that contains this expression's possible facts.
    included: Vec<Vec<ResolvedSource>>,
    excluded: Vec<ResolvedSource>,
}

impl BranchBounds {
    fn new(receiver: CellId, source: ResolvedSource, reachable: bool) -> Self {
        Self {
            receiver: Some(receiver),
            types: BTreeMap::new(),
            ranges: BTreeMap::new(),
            equal: Vec::new(),
            populations: BTreeMap::from([(
                receiver,
                PopulationBounds {
                    included: vec![source.alternatives().cloned().collect()],
                    excluded: Vec::new(),
                },
            )]),
            reachable,
            part: None,
            assumed: std::collections::BTreeSet::new(),
        }
    }

    /// Assumptions about values of the current fact before any case gives
    /// that fact a population.
    fn of_fact() -> Self {
        Self {
            receiver: None,
            types: BTreeMap::new(),
            ranges: BTreeMap::new(),
            equal: Vec::new(),
            populations: BTreeMap::new(),
            reachable: true,
            part: None,
            assumed: Default::default(),
        }
    }

    /// The assumptions of a case on `receiver` evaluated inside `ambient`.
    /// Narrowing only enters inputs read on the current fact, so both
    /// receivers are sets that contain this one fact and all that is known
    /// about it still holds. The populations of a reference stay with the
    /// value that refers: they describe another fact, even of the same set.
    fn inside(ambient: &Self, receiver: CellId, source: ResolvedSource, reachable: bool) -> Self {
        let mut bounds = ambient.clone();
        bounds.receiver = Some(receiver);
        let mut known = PopulationBounds::default();
        if let Some(outer) = ambient.receiver.filter(|outer| *outer != receiver) {
            if ambient.has_population_fact(&outer) {
                known = ambient.populations[&outer].clone();
            } else {
                bounds.populations.remove(&outer);
            }
        }
        bounds.populations.entry(receiver).or_insert_with(|| {
            known.included.push(source.alternatives().cloned().collect());
            known
        });
        bounds.reachable &= reachable;
        bounds
    }

    /// The type assumed for a cell: its own one, or that of the metric it
    /// publishes. A guarded read has no metric behind it, and a publication
    /// on a subset equals the original wherever it is defined.
    fn assumed_type(&self, cell: CellId, fetch: &mut Fetch<'_>) -> Result<Option<&Type>> {
        if let Some(dtype) = self.types.get(&cell) {
            return Ok(Some(dtype));
        }
        let subject = metric_behind(cell, fetch)?;
        if let Some(dtype) = self.types.get(&subject) {
            return Ok(Some(dtype));
        }
        // Congruence is conditional on a proved equality *in this row*.
        // Match the exact selected declaration. A metric published on
        // a subset may otherwise give NULL for the same argument.
        if let Some(key) = self.equal_application(subject, fetch)? {
            for (known, dtype) in &self.types {
                if self.equal_application(*known, fetch)? == Some(key) {
                    return Ok(Some(dtype));
                }
            }
        }
        Ok(None)
    }

    fn equal_application(
        &self, id: CellId, fetch: &mut Fetch<'_>,
    ) -> Result<Option<(CellId, CellId)>> {
        if self.equal.is_empty() {
            return Ok(None);
        }
        let vertex = fetch.cell(&id)?;
        let Some((argument, selected)) = application_inputs(&vertex.formula) else {
            return Ok(None);
        };
        let argument = metric_behind(*argument, fetch)?;
        Ok(self.equal.iter().find(|class| class.contains(&argument))
            .and_then(|class| class.first()).map(|first| (*selected, *first)))
    }

    fn key(&self) -> Result<String> {
        #[cfg(test)]
        super::work::note(|work| {
            let subjects = self.types.keys().chain(self.ranges.keys()).chain(self.populations.keys());
            let subjects = subjects.collect::<std::collections::BTreeSet<_>>().len();
            work.largest_context = work.largest_context.max(subjects);
        });
        use sha2::{Digest, Sha256};
        Ok(format!(
            "{:x}",
            Sha256::digest(crate::canonical::key(&(
                self.receiver,
                self.types.iter().map(|(cell, dtype)| (cell, dtype.identity())).collect::<Vec<_>>(),
                &self.ranges,
                &self.equal,
                &self.populations,
                self.reachable,
                &self.part,
                &self.assumed,
            ))?)
        ))
    }

    fn restrict(&mut self, cell: CellId, dtype: &Type, restriction: &Type) -> Result<()> {
        #[cfg(test)]
        super::work::note(|work| work.condition_operations += 1);
        let current = self.types.get(&cell).unwrap_or(dtype);
        let mut refined = current.restrict(restriction)?;
        if let Some(range) = self.ranges.get(&cell) {
            refined = range.narrow(refined)?;
        }
        self.reachable &= !refined.is_empty()?;
        if &refined != current {
            self.types.insert(cell, refined.clone());
            if let Some(class) = self.equal.iter().find(|class| class.contains(&cell)) {
                for other in class {
                    self.types.insert(*other, refined.clone());
                }
            }
        }
        Ok(())
    }

    fn intersect_range(&mut self, cell: CellId, entire: &Type, interval: &Interval) -> Result<()> {
        let current = self.ranges.entry(cell).or_default();
        *current = current.intersect(interval);
        self.reachable &= !current.is_empty();
        if let Some(class) = self.equal.iter().find(|class| class.contains(&cell)) {
            let range = current.clone();
            for other in class {
                self.ranges.insert(*other, range.clone());
            }
        }
        self.restrict(cell, entire, entire)
    }

    fn equate(&mut self, a: CellId, b: CellId, left: &Type, right: &Type) -> Result<()> {
        let mut class = std::collections::BTreeSet::from([a, b]);
        self.equal.retain(|known| {
            if !known.contains(&a) && !known.contains(&b) {
                return true;
            }
            class.extend(known.iter().copied());
            false
        });
        let common = left.meet(right)?;
        let mut range = Interval::default();
        for id in &class {
            self.types.insert(*id, common.clone());
            if let Some(interval) = self.ranges.get(id) {
                range = range.intersect(interval);
            }
        }
        self.equal.push(class);
        self.reachable &= !common.is_empty()?;
        if !range.unbounded() {
            self.intersect_range(a, &common, &range)?;
        }
        Ok(())
    }

    fn assume(&mut self, proof: &PredicateEvidence, outcome: Outcome) -> Result<()> {
        if !self.reachable {
            return Ok(());
        }
        let (cell, entire, own) = proof.own(outcome)?;
        self.restrict(cell, entire, &own.bound)?;
        for operand in proof.present_operands(outcome) {
            self.restrict(operand.cell, &operand.entire, &operand.present.bound)?;
            for ((cell, dtype, _), (_, parent)) in operand.parents.iter().zip(&operand.present.ancestors) {
                self.restrict(*cell, dtype, parent)?;
            }
        }
        let (subject, entire, parents, bound) = match proof.implication(outcome)? {
            None => return Ok(()),
            Some(Implication::Range { subject, entire, interval, .. }) => {
                #[cfg(test)]
                super::work::note(|work| work.condition_operations += 1);
                return self.intersect_range(subject, entire, interval);
            }
            Some(Implication::Restrict { subject, entire, parents, bound }) =>
                (subject, entire, parents, bound),
        };
        let mut include = |cell, dtype: &Type, restriction: &Type| self.restrict(cell, dtype, restriction);
        include(subject, entire, &bound.bound)?;
        for ((cell, dtype, _), (_, parent)) in parents.iter().zip(&bound.ancestors) {
            include(*cell, dtype, parent)?;
        }
        let Some(test) = &proof.membership else { return Ok(()) };
        let member = (outcome == Outcome::True) != test.negated;
        #[cfg(test)]
        super::work::note(|work| work.condition_operations += 1);
        // A failed static test also rules out the population alternatives
        // that lie inside its target, so `x:is(Adults)` then `x:is(Bot)`
        // exhausts `one_of{Adults, Bot}` (§3.2).
        if let Some(population) = self.populations.get_mut(&subject) {
            if !member && self.reachable && !population.included.is_empty() && !test.static_target.is_empty()? {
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
            let population = self.populations.entry(subject).or_default();
            if member {
                population
                    .included
                    .push(test.population.clone());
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

    /// The assumptions that can change what `value` evaluates to when `cases`
    /// nested cases may still be opened: facts about a subject it reads there.
    /// Implications between subjects were already applied by `assume`, so a
    /// fact about any other subject cannot narrow anything. Branches that
    /// differ only in such facts then share one key and one narrowed result.
    ///
    /// Reading is transitive over every input, including a `when` and a
    /// declaration domain. The condition of a property is compared by term,
    /// so there a shared base metric counts. What else a rule may consult is
    /// kept as well: the receiver, and a subject that reads no metric (a set
    /// or a history).
    fn project(&self, value: &CellId, cases: usize, fetch: &mut Fetch<'_>) -> Result<Option<Self>> {
        if self.unconstrained() || !self.equal.is_empty() {
            return Ok(None);
        }
        let support = CellSupport::derive(value, fetch)?;
        let consulted = support.within(cases);
        let mut independent = std::collections::BTreeSet::new();
        for subject in self.types.keys().chain(self.ranges.keys()).chain(self.populations.keys()) {
            if Some(*subject) == self.receiver || consulted.read.contains(subject) || independent.contains(subject) {
                continue;
            }
            let base = CellSupport::derive(subject, fetch)?.base;
            if !base.is_empty() && base.is_disjoint(&consulted.conditions) {
                independent.insert(*subject);
            }
        }
        if independent.is_empty() {
            return Ok(None);
        }
        let mut kept = self.clone();
        kept.types.retain(|subject, _| !independent.contains(subject));
        kept.ranges.retain(|subject, _| !independent.contains(subject));
        kept.populations.retain(|subject, _| !independent.contains(subject));
        kept.assumed.retain(|subject| !independent.contains(subject));
        Ok(Some(kept))
    }

    fn covered_by(&self, subject: &CellId, domain: &ResolvedSource) -> Result<bool> {
        let Some(population) = self.populations.get(subject) else {
            return Ok(false);
        };
        for bound in &population.included {
            let mut covered = true;
            for alternative in bound {
                if !domain.covers(alternative)? {
                    covered = false;
                    break;
                }
            }
            if covered {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether these facts can decide a test inside `value`, alone or with
    /// an outcome rejected there, or narrow a base metric it reads, when
    /// `cases` nested cases may still be opened. What else they do shows in
    /// the types of its inputs.
    fn reach(&self, value: &CellId, cases: usize, fetch: &mut Fetch<'_>) -> Result<bool> {
        if !self.equal.is_empty() || self.part.is_some() || self.receiver.is_some_and(|receiver| self.has_population_fact(&receiver)) {
            return Ok(true);
        }
        let support = CellSupport::derive(value, fetch)?;
        let consulted = support.within(cases);
        if self.ranges.keys().any(|subject| consulted.tested.contains(subject)) {
            return Ok(true);
        }
        let populations = self.populations.keys().filter(|subject| self.has_population_fact(subject));
        for subject in self.types.keys().chain(populations) {
            if consulted.tested.contains(subject)
                || consulted.read.contains(subject) && CellSupport::derive(subject, fetch)?.base.contains(subject)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether these facts leave the type of `value` as it is, whichever
    /// tests they decide.
    fn leaves(&self, value: &CellId, dtype: &Type, cases: usize, fetch: &mut Fetch<'_>) -> Result<bool> {
        if !self.equal.is_empty() || !dtype.disjoint(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))? {
            return Ok(false);
        }
        let support = CellSupport::derive(value, fetch)?;
        Ok(support.within(cases).settled.as_ref().is_some_and(|metrics| {
            !self.types.keys().chain(self.ranges.keys()).any(|subject| metrics.contains(subject))
        }))
    }

    fn unconstrained(&self) -> bool {
        self.types.is_empty()
            && self.ranges.is_empty()
            && self.part.is_none()
            && !self.populations.keys().any(|subject| self.has_population_fact(subject))
    }

    fn has_population_fact(&self, subject: &CellId) -> bool {
        self.populations.get(subject).is_some_and(|population| {
            Some(*subject) != self.receiver
                || population.included.len() > 1
                || !population.excluded.is_empty()
        })
    }
}

impl Interval {
    /// The values of `dtype` that can lie in this range: a comparison that
    /// gave the range has no NULL operand. An open carrier keeps its type,
    /// except where the range leaves one point or no integer.
    fn narrow(&self, dtype: Type) -> Result<Type> {
        let dtype = dtype.without_null(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))?;
        if let Some(point) = self.point() {
            return dtype.restrict(point);
        }
        if let Some(literals) = dtype.finite_literals() {
            let mut kept = Type::empty();
            for (primitive, value) in literals {
                let literal = primitive.literal(&value)?;
                if self.contains(&literal) != Some(false) {
                    kept = kept.union(&literal)?;
                }
            }
            return Ok(kept);
        }
        if self.contains_no_integer() {
            let number = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Number);
            if dtype.subtype(&Type::refined(number, crate::sets::Predicate::Integer))? {
                return Ok(Type::empty());
            }
        }
        Ok(dtype)
    }
}

/// Whether every fact of this population alternative belongs to the type.
fn within(source: &ResolvedSource, target: &Type) -> Result<bool> {
    Ok(match source.unfiltered().kind() {
        Kind::Nominal(domain) => domain.subtype(target)?,
        Kind::Union(parts) => {
            for part in parts.iter() {
                if !within(part, target)? {
                    return Ok(false);
                }
            }
            true
        }
        _ => false,
    })
}

fn covers_any(domains: &[ResolvedSource], source: &ResolvedSource) -> Result<bool> {
    for domain in domains {
        if domain.covers(source)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) type FilterConstraints = Arc<FilterAssumptions>;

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
        Operation::Formula { .. } | Operation::LiftLiteral => !first,
        // The selected function is evaluated on the receiver's value.
        Operation::Member(member) if !member.projection => first,
        Operation::PiecewiseMember(_) => first,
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
            Method::Id | Method::IdType | Method::KeyTuple | Method::KeyPick | Method::KeyOrEmpty
            | Method::Literal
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

/// Membership of the current fact in a filtered population of its own
/// dimension, `x:is(R:filter(p))`: on that fact it is `p` (and `x ∈ R`).
struct SameFactFilter {
    predicates: Vec<CellId>,
    /// The filtered base contains every fact of the subject's type, so the
    /// predicates holding proves membership.
    whole: bool,
    negated: bool,
}

fn same_fact_filter(
    formula: &CellFormula,
    fetch: &mut Fetch<'_>,
) -> Result<Option<SameFactFilter>> {
    let Operation::Call {
        method: method @ (Method::Is | Method::IsNot),
        arguments,
    } = &formula.operation
    else {
        return Ok(None);
    };
    let ([CellInput::Cell(subject), CellInput::Cell(target)], [_]) =
        (formula.inputs.as_slice(), arguments.as_slice())
    else {
        return Ok(None);
    };
    if !matches!(fetch.read(subject)?.1.value, Value::Set { .. }) {
        return Ok(None);
    }
    let (_, target_value) = fetch.read(target)?;
    let Value::Set {
        source: Some(_),
        ..
    } = &target_value.value
    else {
        return Ok(None);
    };
    let source = source::for_cell(target, fetch)?;
    filter_of(subject, &source, *method == Method::IsNot, fetch)
}

/// The filters of `source` as tests of the current fact, a member of the
/// set `subject`.
fn filter_of(
    subject: &CellId,
    source: &ResolvedSource,
    negated: bool,
    fetch: &mut Fetch<'_>,
) -> Result<Option<SameFactFilter>> {
    let (_, subject) = fetch.read(subject)?;
    let StaticType::Set(subject) = &subject.r#type else { return Ok(None) };
    let mut source = source;
    let mut predicates = Vec::new();
    while let Kind::Filter {
        input,
        predicate: Expr::Input(predicate),
        ..
    } = source.kind()
    {
        predicates.push(*predicate);
        source = input;
    }
    if predicates.is_empty() {
        return Ok(None);
    }
    Ok(Some(SameFactFilter {
        predicates,
        whole: matches!(source.kind(), Kind::Nominal(domain) if subject.subtype(domain)?),
        negated,
    }))
}

/// Membership of the current fact in a population, `x:is(P)`: the
/// population key of `P` and whether the check is negated.
pub(crate) fn same_fact_population(
    formula: &CellFormula,
    fetch: &mut Fetch<'_>,
) -> Result<Option<(String, bool)>> {
    let Operation::Call {
        method: method @ (Method::Is | Method::IsNot),
        arguments,
    } = &formula.operation
    else {
        return Ok(None);
    };
    let ([CellInput::Cell(subject), CellInput::Cell(target)], [_]) =
        (formula.inputs.as_slice(), arguments.as_slice())
    else {
        return Ok(None);
    };
    if !matches!(fetch.read(subject)?.1.value, Value::Set { .. }) {
        return Ok(None);
    }
    let vertex = fetch.cell(target)?;
    if !matches!(vertex.result.value, Value::Set { source: Some(_), .. }) {
        return Ok(None);
    }
    let source = super::super::source::for_cell(target, fetch)?;
    Ok(Some((source.address().into(), *method == Method::IsNot)))
}

/// The result of a cell under its narrowed type. A type beyond the limit on
/// the size is the failure of the narrowing, never a value kept for readers
/// (§3.2).
fn narrowed_result(value: Completed) -> Result<Completed> {
    let value = Completed::new(value.value, value.r#type)?;
    match value.value {
        Value::Error(cause) => Err(cause.into()),
        _ => Ok(value),
    }
}

/// A narrowing that a type error leaves undecided: under these assumptions
/// the formula is ill-typed (a branch that is never taken), so the cell
/// keeps its stored type (§3.2). Any other error stops the inference.
fn decided<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_ill_typed() => {
            #[cfg(test)]
            super::work::note(|work| work.undecided.push(error.to_string()));
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

impl Evaluator {
    /// The types of `inputs` on the facts whose `subject` has a value in
    /// `assumed`. Every current-fact input that reads `subject` or a role of
    /// it takes the restricted type, and the types that depend on it are
    /// evaluated again, as on the facts of a `case` branch. The inputs share
    /// one set of assumptions, so a cell that several of them read is
    /// narrowed once. `None` for an input that stays undecided.
    pub(crate) fn types_assuming(
        &mut self,
        inputs: &[CellId],
        assumption: &Assumption,
        fetch: &mut Fetch<'_>,
    ) -> Result<Vec<Option<Type>>> {
        self.types_assuming_bounds(
            inputs, assumption.part.clone(), !assumption.facts.is_empty(), fetch,
            |subject, null| assumption.bound(subject, null), None,
        )
    }

    /// Retype the shared input graph once under the full population filter.
    pub(crate) fn types_on_filter(
        &mut self,
        inputs: &[CellId],
        facts: &FilterAssumptions,
        part: Option<PartPopulation>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Vec<Option<Type>>> {
        self.types_assuming_bounds(inputs, part, true, fetch, |subject, null| facts.bound(subject, null), Some(facts))
    }

    fn types_assuming_bounds(
        &mut self,
        inputs: &[CellId],
        part: Option<PartPopulation>,
        has_facts: bool,
        fetch: &mut Fetch<'_>,
        bound: impl Fn(&Term, &Type) -> Result<Option<Type>>,
        filters: Option<&FilterAssumptions>,
    ) -> Result<Vec<Option<Type>>> {
        let _scope = self.branches.budget.enter();
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let mut types = BTreeMap::new();
        let mut fixed = std::collections::BTreeSet::new();
        let mut pending = inputs.to_vec();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if has_facts {
                if let Some(dtype) = bound(&term(&id, fetch)?, &null)? {
                    types.insert(id, dtype);
                    fixed.insert(id);
                    continue;
                }
            }
            let (formula, value) = fetch.read(&id)?;
            // A history field depends on the version and may depend on
            // a different applicability predicate in each version.
            if has_facts && formula.conditional_result() {
                let known = |subject: &Term| {
                    Ok((bound(subject, &null)?, filters.and_then(|facts| facts.range(subject))))
                };
                if let Some(dtype) = self.conditional_bound(&formula, known, fetch)? {
                    types.insert(id, dtype);
                    fixed.insert(id);
                    continue;
                }
            }
            if let Value::Metric(plan) = &value.value {
                plan.expression.visit_inputs(&mut |input| {
                    if current_fact_input(&formula, input) {
                        pending.push(*input);
                    }
                    Ok(())
                })?;
            }
            pending.extend(same_fact_metric(&formula, fetch)?);
            if let Some(filter) = same_fact_filter(&formula, fetch)? {
                pending.extend(filter.predicates);
            }
        }
        let bounds = BranchBounds { types, part, assumed: fixed, ..BranchBounds::of_fact() };
        let key = bounds.key()?;
        let mut narrowed = Vec::with_capacity(inputs.len());
        for input in inputs {
            narrowed.push(
                decided(self.branch_value(input, &bounds, &key, fetch))?
                    .map(|value| value_type(&value).cloned())
                    .transpose()?,
            );
        }
        Ok(narrowed)
    }

    /// Type branch conditions together. Applications sharing a set receiver
    /// prove that receiver's presence once; all requests then share one
    /// assumption context, including applications that need their full cell.
    pub(crate) fn expression_types_assuming(
        &mut self,
        expressions: &[&Expr],
        assumption: &Assumption,
        fetch: &mut Fetch<'_>,
    ) -> Result<Vec<Option<Type>>> {
        use crate::storage::{GraphCell, ReadCells};
        let null = self.builtins.require("Null")?.clone();
        let mut result = vec![None; expressions.len()];
        let mut groups = BTreeMap::<CellId, Vec<(usize, CellId)>>::new();
        let mut requests = Vec::new();
        for (index, expression) in expressions.iter().enumerate() {
            match expression {
                Expr::Input(cell) => requests.push((index, *cell, Some(true))),
                Expr::Apply { function, receiver } => {
                    groups
                        .entry(*receiver)
                        .or_default()
                        .push((index, *function));
                }
                _ => {}
            }
        }
        let mut applications = BTreeMap::new();
        for (receiver, functions) in groups {
            let (receiver_formula, receiver_value) = fetch.read(&receiver)?;
            let set = match &receiver_value.r#type {
                StaticType::Set(dtype) if dtype.disjoint(&null)? => {
                    match (
                        super::super::domains::Domain::dimension_cell(&receiver, fetch)?,
                        super::super::values::population_of(receiver_value.value.clone()),
                    ) {
                        (Some(domain), Some(source)) => Some((
                            domain.key()?,
                            domain,
                            self.population_membership(
                                &receiver_formula,
                                &source,
                                assumption,
                                fetch,
                            )?,
                        )),
                        _ => None,
                    }
                }
                _ => None,
            };
            if set
                .as_ref()
                .is_some_and(|(_, _, inside)| *inside == Some(false))
            {
                for (index, _) in functions {
                    result[index] = Some(null.clone());
                }
                continue;
            }
            // Resolve one representative per equal domain recipe. Source
            // inputs are global cell identities; equal recipes and upper
            // bounds resolve identically. A type hash alone is insufficient.
            let function_groups = if set.is_some() {
                let mut domains = BTreeMap::<_, Vec<(usize, CellId)>>::new();
                for (index, function) in functions {
                    let (formula, value) = fetch.read(&function)?;
                    let key = if let Some(domain) =
                        super::super::domains::Domain::declaration_cell(&formula)
                    {
                        (0, None, domain)
                    } else if let (StaticType::Metric(dtype), Value::Metric(_)) =
                        (&value.r#type, &value.value)
                    {
                        (1, Some(dtype.domain.identity()), super::super::source::for_cell(&function, fetch)?.id())
                    } else {
                        (2, None, function)
                    };
                    domains.entry(key).or_default().push((index, function));
                }
                domains.into_values().collect::<Vec<_>>()
            } else {
                functions.into_iter().map(|one| vec![one]).collect()
            };
            for functions in function_groups {
                if let Some((receiver_key, receiver_domain, inside)) = &set {
                    let Some((_, function)) = functions.first() else {
                        continue;
                    };
                    if let Some(function_domain) =
                        super::super::domains::Domain::metric_cell(function, fetch)?
                    {
                        // Equality of canonical recipes proves both inclusions.
                        let equal = function_domain.key()? == *receiver_key;
                        if (equal || function_domain.covers(receiver_domain)?)
                            && (*inside == Some(true)
                                || equal
                                || receiver_domain.covers(&function_domain)?)
                        {
                            requests.extend(
                                functions
                                    .into_iter()
                                    .map(|(index, function)| (index, function, *inside)),
                            );
                            continue;
                        }
                    }
                }
                for (index, function) in functions {
                    let formula = CellFormula {
                        operation: Operation::Member(cell_operation::Member::default()),
                        inputs: vec![CellInput::Cell(receiver), CellInput::Cell(function)],
                    };
                    let id = formula.id()?;
                    let value = self.evaluate(&formula, &mut *fetch)?;
                    let inside = match &value.value {
                        Value::Metric(plan) => {
                            self.population_membership(&formula, &plan.source, assumption, fetch)?
                        }
                        _ => None,
                    };
                    applications.insert(id, GraphCell::new(formula, value));
                    requests.push((index, id, inside));
                }
            }
        }
        // Keep the expression order as the context's stable receiver order.
        requests.sort_by_key(|(index, _, _)| *index);
        struct Applications<'a> {
            base: &'a mut dyn ReadCells,
            cells: BTreeMap<CellId, std::sync::Arc<GraphCell>>,
        }
        impl ReadCells for Applications<'_> {
            fn builtin_types(&self) -> Option<crate::temporal::Types> {
                self.base.builtin_types()
            }
            fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
                match self.cells.get(id) {
                    Some(cell) => Ok(cell.clone()),
                    None => self.base.cell(id),
                }
            }

            fn source_cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
                match self.cells.get(id) {
                    Some(cell) => Ok(cell.clone()),
                    None => self.base.source_cell(id),
                }
            }
        }
        let cells = requests
            .iter()
            .map(|(_, cell, _)| *cell)
            .collect::<Vec<_>>();
        let types = self.types_assuming(
            &cells,
            assumption,
            &mut Applications {
                base: fetch,
                cells: applications,
            },
        )?;
        for ((index, _, inside), dtype) in requests.into_iter().zip(types) {
            result[index] = match (dtype, inside) {
                (Some(dtype), Some(true)) => Some(dtype),
                (Some(_), Some(false)) => Some(null.clone()),
                (Some(dtype), None) => Some(dtype.union(&null)?),
                (None, _) => None,
            };
        }
        Ok(result)
    }

    /// The full application's type includes receiver nullability and partial
    /// applicability before its result can serve as a population proof.
    pub(crate) fn application_type_assuming(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        assumption: &Assumption,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Type>> {
        let expression = Expr::Apply {
            function: *function,
            receiver: *receiver,
        };
        Ok(self
            .expression_types_assuming(&[&expression], assumption, fetch)?
            .pop()
            .flatten())
    }

    /// Membership on a known part is a semantic decision. It never lowers
    /// populations to SQL or registers physical reads.
    pub(crate) fn population_membership(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        assumption: &Assumption,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<bool>> {
        let key = super::super::values::population_key(source, formula, &mut *fetch)?;
        if let Some(part) = &assumption.part {
            let nominal = match source {
                Source::Nominal { domain } => Some(domain),
                _ => None,
            };
            if let Some(decided) = part.membership(&key, nominal)? {
                return Ok(Some(decided));
            }
        }
        match source {
            Source::Input(cell) => {
                let (formula, value) = fetch.read(cell)?;
                let source = match value.value {
                    Value::Metric(plan) => Some(plan.source),
                    value => super::super::values::population_of(value),
                };
                match source {
                    Some(source) => {
                        self.population_membership(&formula, &source, assumption, fetch)
                    }
                    None => Ok(None),
                }
            }
            Source::Union(members) => {
                let mut all_outside = true;
                for member in members {
                    match self.population_membership(formula, member, assumption, fetch)? {
                        Some(true) => return Ok(Some(true)),
                        Some(false) => {}
                        None => all_outside = false,
                    }
                }
                Ok(all_outside.then_some(false))
            }
            Source::Filter {
                input, predicate, ..
            } => {
                let inside = self.population_membership(formula, input, assumption, fetch)?;
                if inside == Some(false) {
                    return Ok(inside);
                }
                let dtype = match predicate {
                    Expr::Input(cell) => self
                        .types_assuming(&[*cell], assumption, fetch)?
                        .pop()
                        .flatten(),
                    Expr::Apply { function, receiver } => {
                        self.application_type_assuming(function, receiver, assumption, fetch)?
                    }
                    _ => return Ok(None),
                };
                let truth = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool)
                    .literal(&true.into())?;
                match Decision::selected(dtype.as_ref(), &truth)? {
                    Decision::Proved => Ok(inside),
                    decision => Ok(decision.known()),
                }
            }
            _ => Ok(None),
        }
    }

    fn narrowed_type(&self, key: &str, cell: &CellId) -> Result<Option<Type>> {
        Ok(
            match self.branches.narrowed.get(&(
                key.to_owned(),
                *cell,
                self.branches.nesting,
            )) {
                Some((_, value, _)) => Some(value_type(value)?.clone()),
                None => None,
            },
        )
    }

    /// Whether the facts of `bounds` pass the filters, by the narrowed
    /// predicates.
    fn filter_membership(
        &mut self,
        filter: &SameFactFilter,
        bounds: &BranchBounds,
        key: &str,
        fetch: &mut Fetch<'_>,
    ) -> Result<Decision> {
        let truth = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool).literal(&true.into())?;
        let mut holds = if filter.whole { Decision::Proved } else { Decision::Unknown };
        for predicate in &filter.predicates {
            let narrowed = match decided(self.branch_cell(predicate, bounds, key, fetch))? {
                Some(_) => self.narrowed_type(key, predicate)?,
                None => None,
            };
            holds = holds.and(Decision::selected(narrowed.as_ref(), &truth)?);
            if holds == Decision::Disproved {
                break;
            }
        }
        Ok(holds)
    }

    /// A value under branch assumptions. An error counts only when it does
    /// not need the deeper levels: they are dropped and the value is typed
    /// once more, which reports the error or gives the type without them.
    fn branch_value(
        &mut self,
        id: &CellId,
        bounds: &BranchBounds,
        key: &str,
        fetch: &mut Fetch<'_>,
    ) -> Result<Completed> {
        let nesting = self.branches.nesting;
        let mut narrowed = self.branch_cell(id, bounds, key, fetch);
        let mut used = nesting;
        if nesting.level == 0 && nesting.limit > CHECKED_CASES
            && narrowed.as_ref().is_err_and(crate::CoreError::is_ill_typed)
        {
            used.limit = CHECKED_CASES;
            self.branches.nesting = used;
            narrowed = self.branch_cell(id, bounds, key, fetch);
            self.branches.nesting = nesting;
        }
        narrowed?;
        Ok(self.branches.narrowed[&(key.to_owned(), *id, used)].1.clone())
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
        self.branches.budget.step()?;
        crate::interrupt::count_work(crate::interrupt::WorkKind::TypeQuestions);
        let known = self.branches.narrowed.get(&(key.to_owned(), *id, self.branches.nesting));
        let known = known.map(|(_, _, changed)| *changed);
        #[cfg(test)]
        super::work::note(|work| {
            work.calls += 1;
            if known.is_some() {
                work.hits += 1;
            } else {
                work.computed += 1;
                work.solved.insert((*id, Some(key.to_owned())));
            }
            work.inside += 1;
        });
        let changed = match known {
            Some(changed) => Ok(changed),
            None => self.solve_branch_cell(id, bounds, key, fetch),
        };
        #[cfg(test)]
        super::work::note(|work| work.inside -= 1);
        changed
    }

    fn solve_branch_cell(
        &mut self,
        id: &CellId,
        bounds: &BranchBounds,
        key: &str,
        fetch: &mut Fetch<'_>,
    ) -> Result<bool> {
        let nesting = self.branches.nesting;
        #[cfg(test)]
        super::work::note(|work| {
            work.keys.insert((*id, key.to_owned(), nesting.level, nesting.limit));
        });
        let (formula, mut value) = fetch.read(id)?;
        let unnarrowed = value.type_id();
        // A cell the assumption types directly has the assumed type: its
        // inputs are not narrowed again (a discriminated identity is not
        // re-derived from the case that decodes it, part by part).
        if let Some(bound) = bounds.types.get(id).filter(|_| bounds.assumed.contains(id)) {
            let narrowed = value_type(&value)?.restrict(bound)?;
            self.restrict_cell_result(&mut value, narrowed)?;
            value = narrowed_result(value)?;
            let changed = value.type_id() != unnarrowed || bounds.has_population_fact(&metric_behind(*id, fetch)?);
            self.branches
                .narrowed
                .insert((key.to_owned(), *id, nesting), (formula, value, changed));
            return Ok(changed);
        }
        let case = narrows_branches(&formula);
        // The short walk exists only to distinguish a type error at
        // the current use site from one introduced by outer assumptions.
        // Resource exhaustion must never select this fallback.
        if case && nesting.level >= nesting.limit && nesting.limit != CHECKED_CASES {
            return Err(crate::CoreError::Limit("case inference depth exceeded".into()));
        }
        let opaque = case && (nesting.level >= nesting.limit
            || !self.exhaustive() && bounds.leaves(id, value_type(&value)?, nesting.left(), fetch)?);
        // Facts can decide a condition together with an earlier rejection,
        // so a case they reach is inferred again. Otherwise it is only when
        // they turn out to narrow an input. An opaque nested case retains its
        // stored (wider) type.
        let mut changed = case && !opaque && (self.exhaustive() || bounds.reach(id, nesting.left(), fetch)?);
        // A case narrows its own conditions and values, each under what is
        // known where it is read.
        let deferred = matches!(formula.operation, Operation::Case);
        if let (Value::Metric(plan), false) = (&value.value, opaque || deferred && changed) {
            // Inputs of a case cell are one nesting level deeper.
            self.branches.nesting = nesting.inside(case);
            let walked = plan.expression.visit_inputs(&mut |input| {
                if current_fact_input(&formula, input) {
                    // A condition or value of a case that these assumptions
                    // make ill-typed is decided by the case itself: it narrows
                    // a reachable branch again and skips an unreachable one.
                    let narrowed = self.branch_cell(input, bounds, key, fetch);
                    let narrowed = if case {
                        decided(narrowed)?
                    } else {
                        Some(narrowed?)
                    };
                    changed |= narrowed.unwrap_or(false);
                }
                Ok(())
            });
            self.branches.nesting = nesting;
            walked?;
        }
        // An application on the current fact has the type of the metric's
        // formula on that fact.
        let mut same_fact = None;
        if formula.conditional_result() {
            let truth = self.builtins.require("Bool")?.literal(&true.into())?;
            let condition = match formula.source_when() {
                Some(id) => bounds.assumed_type(id, fetch)?,
                None => None,
            };
            if Decision::selected(condition, &truth)? == Decision::Disproved {
                // A failed nullable test (or a failed conjunction) rejects
                // this exact when without constraining its operands.
                same_fact = Some(self.builtins.require("Null")?.clone());
            } else {
                let mut facts = match bounds.receiver {
                    Some(receiver) => self.set_premises(receiver, fetch)?,
                    None => FilterConstraints::default(),
                };
                bounds.add_field_premises(self, Arc::make_mut(&mut facts), fetch)?;
                same_fact = self.conditional_bound(&formula, |subject| facts.known(subject), fetch)?;
            }
        }
        if let Some(metric) = same_fact_metric(&formula, fetch)? {
            // The metric is valid on its own domain; a formula that these
            // assumptions make ill-typed narrows nothing.
            let body = decided(self.branch_cell(&metric, bounds, key, fetch))?;
            let guarded = super::super::application::direct_set_metric(&value.value, fetch)? != Some(metric);
            // The body supplies a bound only on its own domain. A filter
            // that the assumptions decide decides the guard as well (§3.2,
            // rule 9). Otherwise its Null stays until evaluation of the
            // application itself proves coverage on this branch or part.
            let domain = if guarded { source::for_cell(&metric, fetch)?.into() } else { None };
            let filter = match (domain, application_inputs(&formula)) {
                (Some(domain), Some((receiver, _))) => filter_of(receiver, &domain, false, fetch)?,
                _ => None,
            };
            let inside = match filter {
                Some(filter) => self.filter_membership(&filter, bounds, key, fetch)?,
                None if guarded => Decision::Unknown,
                None => Decision::Proved,
            };
            same_fact = match (body, inside) {
                (_, Decision::Disproved) => Some(self.builtins.require("Null")?.clone()),
                (Some(_), Decision::Proved) if guarded => self.narrowed_type(key, &metric)?,
                (Some(true), Decision::Proved) => self.narrowed_type(key, &metric)?,
                (Some(true), _) => self
                    .narrowed_type(key, &metric)?
                    .map(|dtype| dtype.union(self.builtins.require("Null")?))
                    .transpose()?,
                _ => same_fact,
            };
        }
        // Membership in a filtered population of the fact's dimension is the
        // filter's predicate on the fact.
        if let Some(filter) = same_fact_filter(&formula, fetch)? {
            let boolean = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool);
            let member = self.filter_membership(&filter, bounds, key, fetch)?.known();
            same_fact = member.map(|member| boolean.literal(&(member != filter.negated).into())).transpose()?;
        }
        // A test whose operand these assumptions narrow to one side of it,
        // such as a conditional property where its `when` holds. A stored
        // Boolean type does not depend on the operand (§3.2, order 1).
        if same_fact.is_none() && changed && matches!(formula.operation, Operation::Call {
            method: Method::Is | Method::IsNot | Method::Eq | Method::Ne, ..
        }) {
            let proof = self.predicate_proof(*id, fetch)?;
            if let Some(test) = &proof.value {
                let operand = self.narrowed_type(key, &test.subject)?;
                let truth = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool).literal(&true.into())?;
                same_fact = match Decision::selected(operand.as_ref(), &test.bound)? {
                    Decision::Proved => Some(truth),
                    Decision::Disproved => Some(truth.negate()),
                    Decision::Unknown => None,
                };
            }
        }
        // Membership in a part of the recovered union the facts belong to.
        if let Some(part) = &bounds.part {
            if let Some((target, negated)) = same_fact_population(&formula, fetch)? {
                if let Some(member) = part.contains(&target) {
                    let boolean = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool);
                    same_fact = Some(boolean.literal(&(member != negated).into())?);
                }
            }
        }
        if changed {
            use crate::storage::{GraphCell, ReadCells};
            // With no overridden inputs, retain the immutable graph vertices
            // and their derived evidence. Otherwise analysis stays isolated
            // from the graph and from other branch assumptions.
            struct BranchReader<'a> {
                base: &'a mut dyn ReadCells,
                local: BTreeMap<CellId, std::sync::Arc<GraphCell>>,
            }
            impl ReadCells for BranchReader<'_> {
                fn source_cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
                    // This view narrows types without changing the saved
                    // value plans or their source input edges.
                    self.base.source_cell(id)
                }

                fn builtin_types(&self) -> Option<crate::temporal::Types> {
                    if self.local.is_empty() {
                        self.base.builtin_types()
                    } else {
                        None
                    }
                }

                fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
                    if self.local.is_empty() {
                        return self.base.cell(id);
                    }
                    match self.local.get(id) {
                        Some(cell) => Ok(std::sync::Arc::clone(cell)),
                        None => {
                            // Its dependencies may be overridden. Evidence
                            // under those assumptions belongs to this view.
                            // Every edge in the view still reaches the same
                            // cell, including edges to unmodified results.
                            let (formula, value) = self.base.read(id)?;
                            let cell = GraphCell::new(formula, value);
                            self.local.insert(*id, cell.clone());
                            Ok(cell)
                        }
                    }
                }
            }
            // A deferred case needs no input overrides, including ones an
            // earlier request happened to have narrowed under these same
            // assumptions.
            let mut local = BTreeMap::new();
            if !deferred {
                for input in &formula.inputs {
                    let CellInput::Cell(input) = input else {
                        continue;
                    };
                    if !current_fact_input(&formula, input) {
                        continue;
                    }
                    let Some((formula, value, changed)) = self.branches.narrowed.get(&(
                        key.to_owned(),
                        *input,
                        nesting.inside(case),
                    )) else {
                        continue;
                    };
                    if !changed {
                        let original = fetch.cell(input)?;
                        // Type equality alone does not identify a completed
                        // value. Omit only an exactly unchanged input.
                        if formula == &original.formula
                            && crate::canonical::key(value)?
                                == crate::canonical::key(&original.result)?
                        {
                            continue;
                        }
                    }
                    local.insert(*input, GraphCell::new(formula.clone(), value.clone()));
                }
            }
            // A nested query on overridden cells can have the same bounds
            // as its parent but read different operands. Keep its memo local
            // to this view and restore the parent even on failure.
            let outer = (!local.is_empty()).then(|| std::mem::take(&mut self.branches.narrowed));
            let mut scoped = BranchReader { base: fetch, local };
            let inferred = (|| -> Result<Completed> {
                Ok(match self.covered_branch_application(&formula, bounds, &mut scoped)? {
                    Some(value) => value,
                    None if !case => self.evaluate(&formula, scoped)?,
                    None => {
                        // A case cell evaluated here adds its branches to these
                        // assumptions.
                        let previous = self
                            .branches
                            .ambient
                            .replace((formula.inputs.clone(), bounds.clone()));
                        self.branches.nesting = nesting.inside(case);
                        let inferred = self.evaluate(&formula, scoped);
                        self.branches.nesting = nesting;
                        self.branches.ambient = previous;
                        // A nested case is one unit: when these assumptions
                        // make a part of it ill-typed, all of it keeps its
                        // stored type (§3.2). A type error
                        // is also a result here.
                        let typed = inferred.and_then(|case| {
                            value_type(&case)?;
                            Ok(case)
                        });
                        decided(typed)?.unwrap_or_else(|| value.clone())
                    }
                })
            })();
            if let Some(outer) = outer {
                self.branches.narrowed = outer;
            }
            let inferred = inferred?;
            // The type the cell already has holds on these facts too. Typed
            // again from cells left at their stored types, a case can come
            // out wider than that.
            let narrowed = value_type(&value)?.restrict(value_type(&inferred)?)?;
            self.restrict_cell_result(&mut value, narrowed)?;
        }
        for bound in bounds.assumed_type(*id, fetch)?.into_iter().chain(&same_fact) {
            let narrowed = value_type(&value)?.restrict(bound)?;
            self.restrict_cell_result(&mut value, narrowed)?;
            changed = true;
        }
        if changed {
            value = narrowed_result(value)?;
            // A narrowing that proves nothing new is no change: readers of this
            // cell keep their results instead of being evaluated again.
            changed = value.type_id() != unnarrowed;
        }
        changed |= bounds.has_population_fact(&metric_behind(*id, fetch)?);
        self.branches
            .narrowed
            .insert((key.to_owned(), *id, nesting), (formula, value, changed));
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
        let subject = metric_behind(*receiver, fetch)?;
        if !bounds.populations.contains_key(&subject) {
            return Ok(None);
        }
        let (_, metric) = fetch.read(selected)?;
        if !matches!(&metric.value, Value::Metric(_)) {
            return Ok(None);
        }
        let source = source::for_cell(selected, fetch)?;
        if !bounds.covered_by(&subject, &source)? {
            return Ok(None);
        }
        let (_, fact) = fetch.read(receiver)?;
        self.application_narrowed(receiver, &fact, selected, &metric, None, true, None, fetch)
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
        let fetch = fetch;
        let inputs = self.check_inputs(&condition.formula, &mut *fetch)?;
        let subject = inputs.first().ok_or_else(broken("case membership has no subject"))?;
        let ancestors = projection_parents(subject, fetch)?;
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
                population: Vec::new(),
                dynamic: Vec::new(),
            }));
        }
        let targets = self.membership_targets(arguments, &inputs, &mut *fetch)?;
        let mut target = Type::empty();
        let mut static_target = Type::empty();
        let mut population = Vec::new();
        let mut dynamic = Vec::new();
        // Only a dynamic target needs population witnesses and a separate
        // static bound. For a list of types or literals the two unions coincide.
        let mixed = targets.iter().any(|(_, part)| part.as_ref().is_some_and(|p| p.dynamic));
        for (dtype, part) in targets {
            target = either(&target, &dtype)?;
            if !mixed { continue; }
            if let Some(part) = part.filter(|part| part.dynamic) {
                if part.parameter {
                    // A parameter's value has a type bound, without an exact
                    // population that a later branch could rule out.
                    population.push(ResolvedSource::nominal(dtype));
                    continue;
                }
                // Metric membership constructs a presence filter around its
                // input. Dimension membership just reads the cell's recipe.
                let source = match &part.source {
                    Source::Input(cell) => source::for_cell(cell, fetch)?,
                    source => source::resolve(source, &condition.formula, &mut *fetch)?,
                };
                for part in source.alternatives() {
                    if let Kind::Nominal(domain) = part.kind() {
                        static_target = either(&static_target, domain)?;
                    } else {
                        dynamic.push(part.clone());
                    }
                    population.push(part.clone());
                }
            } else {
                static_target = either(&static_target, &dtype)?;
                population.push(ResolvedSource::nominal(dtype));
            }
        }
        Ok(Some(Membership {
            subject: subject.cell,
            subject_type: value_type(&subject.value)?.clone(),
            negated: *method == Method::IsNot,
            comparison: false,
            ancestors,
            static_target: if mixed { static_target } else { target.clone() },
            target,
            population,
            dynamic,
        }))
    }

    /// The exact literal a literal cell denotes (`x:literal(v, T)`, a typed
    /// or lifted literal), as a comparison with it reads it.
    pub(crate) fn exact_literal(&mut self, cell: CellId, fetch: &mut Fetch<'_>) -> Result<Option<Type>> {
        let (formula, value) = fetch.read(&cell)?;
        let input = Input { cell, formula, value };
        self.comparison_literal_type(&cell_operation::Argument::Input(0), &[input], fetch)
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
                // A lifted literal and `x:literal(v, T)` carry their literal
                // as the second input.
                if let (
                    Operation::LiftLiteral | Operation::Call { method: Method::Literal, .. },
                    Some(CellInput::Cell(literal)),
                ) = (&formula.operation, formula.inputs.get(1))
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

    /// Apply the facts of one elementary test. The caller retains the
    /// individual alternatives of any constrained case result.
    fn assume_condition(
        &mut self,
        bounds: &mut BranchBounds,
        condition: CellId,
        outcome: Outcome,
        fetch: &mut Fetch<'_>,
    ) -> Result<()> {
        let mut pending = vec![(condition, outcome)];
        let mut visited = std::collections::HashSet::new();
        while let Some((condition, outcome)) = pending.pop() {
            if !bounds.reachable || !visited.insert((condition, outcome)) {
                continue;
            }
            let mut restricted = Vec::new();
            self.for_each_test(condition, outcome, fetch, |proof, outcome| {
                bounds.assume(proof, outcome)?;
                restricted.push(proof.own(outcome)?.0);
                match proof.implication(outcome)? {
                    Some(Implication::Restrict { subject, .. } | Implication::Range { subject, .. }) => {
                        restricted.push(subject);
                    }
                    None => {}
                }
                restricted.extend(proof.present_operands(outcome).iter().map(|operand| operand.cell));
                Ok(())
            })?;
            restricted.sort_unstable();
            restricted.dedup();
            for subject in restricted {
                // A conditional property with a value proves its `when`.
                let present = bounds.ranges.contains_key(&subject)
                    || bounds.types.get(&subject)
                        .map(|dtype| dtype.disjoint(self.builtins.require("Null")?))
                        .transpose()?.unwrap_or(false);
                if present {
                    let when = property_at_read(subject, fetch)?.formula.source_when();
                    pending.extend(when.map(|when| (when, Outcome::True)));
                }
            }
        }
        Ok(())
    }

    /// One walk over the tests of a predicate with a known outcome. A true
    /// AND makes both operands true; any other outcome of an AND says
    /// nothing about either operand. `p:not_()` gives `p` the opposite
    /// outcome; when it is merely not true, `p` may be TRUE or NULL and
    /// nothing follows. Each visited test receives its own outcome. The
    /// return value accounts for true conjuncts without a test, including
    /// constant operands.
    pub(super) fn for_each_test(
        &mut self,
        condition: CellId,
        outcome: Outcome,
        fetch: &mut Fetch<'_>,
        mut visit: impl FnMut(&PredicateEvidence, Outcome) -> Result<()>,
    ) -> Result<Decision> {
        let mut pending = vec![(condition, outcome)];
        let mut seen = std::collections::HashSet::new();
        let mut residual = Decision::Proved;
        while let Some((cell, outcome)) = pending.pop() {
            crate::interrupt::check()?;
            if !seen.insert((cell, outcome)) {
                continue;
            }
            crate::interrupt::count_work(crate::interrupt::WorkKind::MatchingTests);
            let vertex = fetch.cell(&cell)?;
            // Both the read and its publication can wrap the predicate.
            // Follow only unguarded applications on the same fact. A lookup
            // or a rejected membership guard cannot supply this evidence.
            if let Some(body) = published_body(&vertex, fetch)? {
                pending.push((body, outcome));
                if matches!(vertex.formula.operation, Operation::Formula { .. }) {
                    continue;
                }
            }
            if outcome == Outcome::True {
                let mut conjuncts = Vec::new();
                if let Some(possible) = push_conjuncts(&vertex.formula, &mut conjuncts) {
                    if !possible {
                        residual = Decision::Disproved;
                    }
                    pending.extend(conjuncts.into_iter().map(|id| (id, Outcome::True)));
                    continue;
                }
            }
            if let (Operation::Call { method: Method::Not, .. }, [CellInput::Cell(input)]) =
                (&vertex.formula.operation, vertex.formula.inputs.as_slice())
            {
                match outcome {
                    Outcome::True => pending.push((*input, Outcome::False)),
                    Outcome::False => pending.push((*input, Outcome::True)),
                    Outcome::NotTrue => {}
                }
            }
            if matches!(vertex.formula.operation, Operation::Member(_) | Operation::SourceField { .. } | Operation::Call {
                method: Method::Is | Method::IsNot | Method::Eq | Method::Ne | Method::Or | Method::Not
                    | Method::Gt | Method::Gte | Method::Lt | Method::Lte, ..
            }) {
                let proof = self.proof_for_vertex(cell, &vertex, fetch)?;
                visit(&proof, outcome)?;
                // On its own fact `x:is(R:filter(p))` is `x ∈ R` and `p`.
                if let Some(filter) = same_fact_filter(&vertex.formula, fetch)? {
                    let member = match (outcome, filter.negated) {
                        (Outcome::True, negated) => Some(!negated),
                        (Outcome::False, negated) => Some(negated),
                        (Outcome::NotTrue, _) => None,
                    };
                    match member {
                        Some(true) => pending.extend(filter.predicates.iter().map(|p| (*p, Outcome::True))),
                        // Outside a filter of the whole subject type, one
                        // predicate is not TRUE (it may be NULL).
                        Some(false) if filter.whole && filter.predicates.len() == 1 => {
                            pending.push((filter.predicates[0], Outcome::NotTrue));
                        }
                        _ => {}
                    }
                }
            } else if outcome == Outcome::True {
                let truth = self.builtins.require("Bool")?.literal(&true.into())?;
                let literal = self.exact_literal(cell, fetch)?;
                let dtype = literal.as_ref().unwrap_or(value_type(&vertex.result)?);
                residual = residual.and(Decision::selected(Some(dtype), &truth)?);
            }
        }
        Ok(residual)
    }

    /// A saved value with the assumptions at one use site. The runtime
    /// expression is the original value; its parent case selects the branch.
    pub(super) fn refine(
        &mut self,
        formula: &CellFormula,
        matched: &[bool],
        fetch: &mut Fetch<'_>,
    ) -> Result<Completed> {
        let _scope = self.branches.budget.enter();
        let inputs = self.check_inputs(formula, &mut &mut *fetch)?;
        let Some((value, conditions)) = inputs.split_first() else {
            return Err("refinement needs a value".into());
        };
        let Value::Metric(plan) = &value.value.value else {
            return Ok(value.value.clone());
        };
        let mut refined = value.value.clone();
        let mut context = Context::new(BranchBounds::of_fact());
        let truth = self.builtins.require("Bool")?.literal(&true.into())?;
        for (condition, matched) in conditions.iter().zip(matched) {
            let target = if *matched { truth.clone() } else { truth.negate() };
            context = context.assume(self, condition.cell, target, fetch)?;
        }
        let dtype = context.projected(self, value.cell, value_type(&refined)?, fetch)?;
        self.restrict_cell_result(&mut refined, dtype)?;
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

    pub(super) fn filter_preimage(
        &mut self,
        receiver: &Input,
        predicate: &Input,
        domain: &Type,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<(Type, Source)> {
        let _scope = self.branches.budget.enter();
        // x ∉ A ⇒ p(x) = null, and a filter keeps only true facts (§2). A
        // predicate on a disjoint domain is not applicable to the receiver;
        // a partial one keeps facts inside its domain only.
        let applies = &metric(predicate)?.1.domain;
        if !domain.is_empty()? && applies.disjoint(domain)? {
            return Err(format!(
                "filter predicate on {} is not applicable to receiver domain {}",
                applies.qualified()?,
                domain.qualified()?
            )
            .into());
        }
        let domain = domain.meet(applies)?;
        let source = source::for_cell(&receiver.cell, fetch)?;
        let context = Context::on(self, receiver.cell, &source, None, !domain.is_empty()?, fetch)?;
        let truth = self.builtins.require("Bool")?.literal(&true.into())?;
        let constraints = self.filter_constraints(&receiver.cell, fetch)?;
        let test = context.type_of(self, Binding {
            argument: receiver, body: predicate, constraints: &constraints,
        }, fetch)?;
        let selected = context.inputs_in(self, &test, &truth, fetch)?;
        Ok((selected.bound_for(receiver.cell, &domain)?, test.true_inputs()))
    }

    /// The exact static range tested by a part's filter, if known.
    pub(crate) fn static_test(
        &mut self,
        cell: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<StaticTest>> {
        Ok(self.predicate_proof(cell, fetch)?.value.clone())
    }

    pub(crate) fn predicate_proof(&mut self, cell: CellId, fetch: &mut Fetch<'_>) -> Result<PredicateProof> {
        let vertex = fetch.cell(&cell)?;
        self.proof_for_vertex(cell, &vertex, fetch)
    }

    fn proof_for_vertex(
        &mut self, cell: CellId, vertex: &crate::storage::GraphCell, fetch: &mut Fetch<'_>,
    ) -> Result<PredicateProof> {
        crate::interrupt::check()?;
        if let Some(proof) = vertex.static_test.get() {
            return Ok(proof.clone());
        }
        // A strict comparison with a Null operand selects no rows. In
        // particular x:ne(x:literal(nil)) does not test x:is_not(nil).
        let null = value_type(&vertex.result)? == self.builtins.require("Null")?;
        let membership = if null {
            None
        } else {
            self.case_membership(
                &Input { cell, formula: vertex.formula.clone(), value: vertex.result.clone() },
                fetch,
            )?
        };
        let value = self.compute_static_test(vertex, membership.as_ref(), fetch)?;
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
        let proposition = match (presence, &membership, &typed_value) {
            _ if null => None,
            (Some(presence), _, _) => Some(presence),
            (None, Some(test), Some((subject, _))) if test.comparison => Some((
                Proposition::Comparison(
                    Operator::Equal,
                    Compared::Expression(subject.clone()),
                    Compared::Literal(test.target.clone()),
                ),
                !test.negated,
            )),
            _ => self.comparison_proposition(&vertex.formula, fetch)?,
        };
        // `p:not_()` is TRUE exactly where `p` is FALSE: the same
        // proposition with the opposite truth (§3.2, rule 4).
        let inner = match (&vertex.formula.operation, vertex.formula.inputs.as_slice()) {
            (Operation::Call { method: Method::Not, .. }, [CellInput::Cell(input)]) if !null => {
                Some(self.predicate_proof(*input, fetch)?)
            }
            _ => None,
        };
        let negated = inner.as_ref().and_then(|inner| {
            let (key, truth) = &inner.filter.proposition;
            truth.single_literal().and_then(|(_, value)| value.as_bool()).map(|truth| (key.clone(), !truth))
        });
        let proposition = if let Some((key, truth)) = negated {
            (key, boolean.literal(&truth.into())?)
        } else if let Some((key, truth)) = proposition {
            (key, boolean.literal(&truth.into())?)
        } else {
            (
                Proposition::Predicate(term(&cell, fetch)?),
                value_type(&vertex.result)?.restrict(&boolean.literal(&true.into())?)?,
            )
        };
        let operands = if null { Vec::new() } else { self.nullable_operands(&vertex.formula, fetch)? };
        let own = term(&cell, fetch)?;
        let total = value_type(&vertex.result)?.disjoint(self.builtins.require("Null")?)?;
        // A true `p:not_()` is a false `p`, which has the same present operands.
        let negated = inner.as_ref().map_or(&[][..], |inner| &inner.operands);
        let mut present: Vec<_> = operands.iter().chain(negated).map(|operand| operand.present.term.clone()).collect();
        if !total {
            present.push(own.clone());
        }
        let filter = FilterBound {
            value: typed_value,
            proposition,
            present,
        };
        let range = if let Some(inner) = &inner {
            // The range is on the operand of the negated comparison, never
            // on that comparison's own Boolean value.
            inner.range.as_ref().map(|test| {
                let [rejected, accepted] = test.intervals.clone();
                OrderedTest {
                    subject: test.subject,
                    term: test.term.clone(),
                    entire: test.entire.clone(),
                    intervals: [accepted, rejected],
                }
            })
        } else {
            filter.literal_comparison().and_then(|(subject, literal, below, inclusive)| {
                let CellInput::Cell(id) = vertex.formula.inputs.first()? else { return None };
                super::premises::literal_order(literal, literal)?;
                let ranges = [false, true].map(|accepted| {
                    let end = Some(super::premises::End { literal: literal.clone(), inclusive: inclusive == accepted });
                    if below == accepted {
                        Interval { lower: None, upper: end }
                    } else {
                        Interval { lower: end, upper: None }
                    }
                });
                Some((*id, subject.clone(), ranges))
            }).map(|(subject, term, intervals)| -> Result<_> {
                let entire = value_type(&fetch.cell(&subject)?.result)?.clone();
                Ok(OrderedTest { subject: metric_behind(subject, fetch)?, term, entire, intervals })
            }).transpose()?
        };
        // Normalize terms in the same graph view as the test. A later
        // reader can reuse either polarity without consulting its own view.
        let subject_term = match (&filter.value, &membership) {
            (Some((subject, _)), _) => Some(subject.clone()),
            (_, Some(test)) => Some(term(&test.subject, fetch)?),
            _ => None,
        };
        let parents = value.as_ref().map(|test| &test.ancestors)
            .or_else(|| membership.as_ref().map(|test| &test.ancestors));
        let subject = match (&value, &membership) {
            (Some(test), _) => Some(metric_behind(test.subject, fetch)?),
            (_, Some(test)) => Some(metric_behind(test.subject, fetch)?),
            _ => None,
        };
        let parent_terms = parents.into_iter().flatten()
            .map(|(id, _, _)| term(id, fetch))
            .collect::<Result<Vec<_>>>()?;
        let proof = Arc::new(PredicateEvidence {
            operands,
            range, subject, subject_term, parent_terms,
            value, membership, filter: Arc::new(filter),
            total,
            decisions: Default::default(),
            own: OwnTest {
                cell: metric_behind(cell, fetch)?,
                term: own,
                entire: value_type(&vertex.result)?.clone(),
                bounds: Default::default(),
            },
        });
        let _ = vertex.static_test.set(proof.clone());
        Ok(proof)
    }

    /// The operands of a comparison that can be NULL on its domain.
    fn nullable_operands(&mut self, formula: &CellFormula, fetch: &mut Fetch<'_>) -> Result<Vec<Operand>> {
        let Operation::Call {
            method: Method::Eq | Method::Ne | Method::Lt | Method::Lte | Method::Gt | Method::Gte,
            arguments,
        } = &formula.operation
        else {
            return Ok(Vec::new());
        };
        let null = self.builtins.require("Null")?.clone();
        let inputs = self.check_inputs(formula, fetch)?;
        let argument = arguments.first().and_then(|argument| argument.input()).filter(|index| *index != 0);
        let mut operands = Vec::new();
        for operand in std::iter::once(0).chain(argument).filter_map(|index| inputs.get(index)) {
            let entire = value_type(&operand.value)?.clone();
            if entire.disjoint(&null)? {
                continue;
            }
            let bound = entire.without_null(&null)?;
            let parents = projection_parents(operand, fetch)?;
            let mut ancestors = Vec::with_capacity(parents.len());
            for (parent, dtype, path) in &parents {
                ancestors.push((term(parent, fetch)?, dtype.restrict_projection(path, &bound, &null)?));
            }
            let present = PredicateBound {
                term: term(&operand.cell, fetch)?, bound, ancestors, excluded: Vec::new(),
            };
            operands.push(Operand { cell: metric_behind(operand.cell, fetch)?, entire, parents, present });
        }
        Ok(operands)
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
            present: Vec::new(),
        }))
    }

    pub(crate) fn filter_bound(
        predicate: &Expr,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<std::sync::Arc<FilterBound>>> {
        match predicate {
            Expr::Input(predicate) => {
                // A published flag selects the facts its test does: on each
                // of them the unguarded read is that test.
                let mut test = *predicate;
                loop {
                    crate::interrupt::check()?;
                    let vertex = fetch.cell(&test)?;
                    match published_body(&vertex, fetch)? {
                        Some(body) => test = body,
                        None => break,
                    }
                }
                Ok(Self::saved_predicate_proof(test, fetch)?.map(|proof| proof.filter.clone()))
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
        vertex: &crate::storage::GraphCell,
        membership: Option<&Membership>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<StaticTest>> {
        if matches!(vertex.formula.operation, Operation::Call { method: Method::Or, .. }) {
            if let [CellInput::Cell(left), CellInput::Cell(right)] = vertex.formula.inputs.as_slice() {
                let (Some(mut left), Some(right)) =
                    (self.static_test(*left, fetch)?, self.static_test(*right, fetch)?)
                else {
                    return Ok(None);
                };
                let same_subject = left.subject == right.subject
                    || term(&left.subject, fetch)? == term(&right.subject, fetch)?;
                // A disjunction is true on the union of the two true ranges.
                // Both ranges must refer to the same value on the parent fact.
                if same_subject && left.entire == right.entire
                    && left.bound.finite_literals().is_some() && right.bound.finite_literals().is_some()
                {
                    left.bound = left.bound.union(&right.bound)?;
                    left.presence = None;
                    return Ok(Some(left));
                }
            }
            return Ok(None);
        }
        let Some(test) = membership else { return Ok(None) };
        if !test.dynamic.is_empty() || !test.target.subtype(&test.static_target)? {
            return Ok(None);
        }
        let bound = test.subject_type.restrict(&test.bound(true)?)?;
        Ok(Some(StaticTest {
            subject: test.subject,
            entire: test.subject_type.clone(),
            bound,
            ancestors: test.ancestors.clone(),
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
        let Some((parent, predicate)) = crate::semantic_plan::subject::filter_inputs(formula, fetch)? else {
            return Ok(None);
        };
        Ok(Self::saved_predicate_proof(predicate, fetch)?
            .and_then(|proof| proof.value.clone())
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
        let _scope = self.branches.budget.enter();
        let constraints = self.filter_constraints(domain, fetch)?;
        let dtype = if constraints.is_empty() {
            self.unfiltered_field_type(*value, dtype, fetch)?
        } else {
            self.apply_filter_constraints(*value, &term(value, fetch)?, dtype, &constraints, fetch)?
        };
        let source = source::for_cell(domain, fetch)?;
        if source.filter().is_none() {
            return Ok(dtype);
        }
        let context = Context::on(self, *domain, &source, None, true, fetch)?;
        context.projected(self, *value, &dtype, fetch)
    }

    pub(crate) fn filter_constraints(
        &mut self,
        domain: &CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<FilterConstraints> {
        self.set_premises(*domain, fetch)
    }

    pub(crate) fn apply_filter_constraints(
        &mut self,
        value: CellId,
        wanted: &Term,
        dtype: Type,
        constraints: &FilterConstraints,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let dtype = constraints.narrow(wanted, dtype, |_| false)?;
        // Even a total projection (e.g. current().version) can lose
        // alternatives after a range filter on the tag.
        if matches!(wanted, Term::Leaf(_)) {
            return self.conditional_read(value, dtype, constraints, fetch);
        }
        if dtype.disjoint(self.builtins.require("Null")?)? {
            return Ok(dtype);
        }
        // A formula published on a filter may read properties through the
        // unfiltered base, e.g. Modern.net = Deal.amount - Deal.discount.
        // Retype its same-fact inputs without crossing lookups or stages.
        if !constraints.is_empty() && super::super::values::reads_conditional(&value, fetch)? {
            if let Some(inferred) = self.types_on_filter(&[value], constraints, None, fetch)?.pop().flatten() {
                return dtype.restrict(&inferred);
            }
        }
        Ok(dtype)
    }

    fn case_value(
        &mut self,
        receiver: &Input,
        value: &Input,
        bounds: &BranchBounds,
        key: &str,
        constraints: &FilterConstraints,
        fetch: &mut Fetch<'_>,
    ) -> Result<(Expr, Type, bool)> {
        if matches!(value.value.r#type, StaticType::Literal(_)) {
            return Ok((Expr::Input(value.cell), value_type(&value.value)?.clone(), true));
        }
        let narrowed = self.projected_branch(&value.cell, bounds, key, fetch)?;
        let refined = narrowed.as_ref().unwrap_or(&value.value);
        let (Value::Metric(plan), StaticType::Metric(dtype)) = (&refined.value, &refined.r#type)
        else {
            // A value that failed has its own error, not that of the case.
            if let Value::Error(cause) = &refined.value {
                return Err(cause.clone().into());
            }
            return Err("case branch expects a scalar value or metric".into());
        };
        crate::metrics::require_scalar(plan.shape, "case branch")?;
        if matches!(plan.source, Source::Unit) {
            return Ok((Expr::Input(value.cell), dtype.result.clone(), true));
        }
        let resolved = source::for_cell(&value.cell, fetch)?;
        if matches!(resolved.kind(), Kind::Unit) {
            return Ok((Expr::Input(value.cell), dtype.result.clone(), true));
        }
        let mut covered = bounds.covered_by(&receiver.cell, &resolved)?;
        // A known predicate puts the fact in a filtered domain as well.
        if !covered && !bounds.unconstrained() {
            if let Some(filter) = filter_of(&receiver.cell, &resolved, false, fetch)? {
                covered = self.filter_membership(&filter, bounds, key, fetch)?.known() == Some(true);
            }
        }
        let applied = self.application_narrowed(
            &receiver.cell,
            &receiver.value,
            &value.cell,
            refined,
            bounds.types.get(&receiver.cell),
            covered,
            Some(constraints),
            &mut *fetch,
        )?;
        let (plan, dtype) = match (applied.value, applied.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) => (plan, dtype),
            (Value::Error(cause), _) => return Err(cause.into()),
            _ => return Err(broken("case branch application did not produce a metric")()),
        };
        Ok((plan.expression, dtype.result, covered))
    }

    /// Whether shortcuts are off. Only tests turn them off.
    fn exhaustive(&self) -> bool {
        #[cfg(test)]
        return self.branches.exhaustive;
        #[cfg(not(test))]
        false
    }

    /// Narrow a branch value under the part of the assumptions it depends on.
    /// `None`: nothing assumed here reaches the value.
    fn projected_branch(
        &mut self,
        value: &CellId,
        bounds: &BranchBounds,
        key: &str,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Completed>> {
        if self.exhaustive() && !bounds.unconstrained() {
            return self.branch_value(value, bounds, key, fetch).map(Some);
        }
        match bounds.project(value, self.branches.nesting.left(), fetch)? {
            None if bounds.unconstrained() => Ok(None),
            None => self.branch_value(value, bounds, key, fetch).map(Some),
            Some(kept) if kept.unconstrained() => Ok(None),
            Some(kept) => {
                let key = kept.key()?;
                self.branch_value(value, &kept, &key, fetch).map(Some)
            }
        }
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
        let _scope = self.branches.budget.enter();
        let null = self.builtins.require("Null")?.clone();
        let boolean = self.builtins.require("Bool")?.clone();
        let base = match self.branches.ambient.take() {
            Some((inputs, bounds)) if inputs == formula.inputs => bounds,
            _ => BranchBounds::of_fact(),
        };
        let base = Context::new(base);
        // Null is a separate outcome, not the union of the independent
        // operands' nullable types. For example p AND NOT p is missing
        // only at p = null.
        let missing = !ty.disjoint(&null)?
            && base.assume(self, condition.cell, null.clone(), fetch)?.reachable();
        let mut result = if missing { null.clone() } else { Type::empty() };
        let mut live = [false; 2];
        for ((truth, live), (fallback, argument)) in [true, false]
            .into_iter()
            .zip(&mut live)
            .zip(branches.iter().zip(arguments))
        {
            if ty.disjoint(&boolean.literal(&truth.into())?)? {
                continue;
            }
            let branch = base.assume(self, condition.cell, boolean.literal(&truth.into())?, fetch)?;
            if !branch.reachable() {
                continue;
            }
            let dtype = if let Some(value) = argument.input().and_then(|i| inputs.get(i)) {
                branch.projected(self, value.cell, fallback, fetch)?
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
        // Only a reachable arm enters the expression. A Null condition takes
        // neither arm, so the true arm alone is the value only for a total
        // condition.
        let selected = &branches.last().expect("choose has a true arm").then_value;
        let value = match live {
            [true, true] => None,
            [true, false] if !missing => Some(selected.clone()),
            [true, false] => {
                *default = null_value();
                None
            }
            [false, true] if !missing => Some(default.clone()),
            [false, true] => {
                branches.pop();
                None
            }
            [false, false] => Some(null_value()),
        };
        if let Some(value) = value {
            *expression = value;
        }
        Ok(result)
    }

    pub(super) fn case(
        &mut self,
        formula: &CellFormula,
        fetch: &mut Fetch<'_>,
    ) -> Result<Completed> {
        let _scope = self.branches.budget.enter();
        let inputs = self.check_inputs(formula, &mut *fetch)?;
        if inputs.len() < 2 || inputs.len() % 2 != 0 {
            return Err("case needs a receiver, condition/value pairs and default".into());
        }
        let receiver = &inputs[0];
        let (Value::Set { .. }, StaticType::Set(domain)) =
            (&receiver.value.value, &receiver.value.r#type)
        else {
            return Err(
                "case requires a dimension receiver; use Domain:case{{metric:is(S), ...}}".into(),
            );
        };
        let source = source::for_cell(&receiver.cell, fetch)?;
        // Every arm applies to this receiver. Derive its filter bounds once,
        // rather than proving the same predicate again for every condition.
        let constraints = if matches!(
            &receiver.value.value,
            Value::Set {
                source: Some(Source::Input(_) | Source::Filter { .. }),
                ..
            }
        ) {
            self.filter_constraints(&receiver.cell, fetch)?
        } else {
            FilterConstraints::default()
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
        let mut remaining = Context::on(
            self, receiver.cell, &source, ambient.as_ref(), !domain.is_empty()?, fetch,
        )?;
        let binding = |body| Binding { argument: receiver, body, constraints: &constraints };
        // Only reachable branches enter the expression: a branch whose
        // condition never holds is left out, and one whose condition always
        // holds when reached becomes the default.
        let mut returns = Vec::new();
        let mut branches = Vec::new();
        let mut selected = None;
        let unrestricted_key = unrestricted.key()?;
        for pair in inputs[1..inputs.len() - 1].chunks_exact(2) {
            if !remaining.reachable() && ambient.is_some() {
                break;
            }
            let condition = &pair[0];
            let valid = match &condition.value.r#type {
                StaticType::Metric(dtype) => dtype.result.subtype(&boolean_or_null)?,
                StaticType::Literal(dtype) => dtype.subtype(&boolean)?,
                _ => false,
            };
            if !valid {
                return Err(CONDITION.into());
            }
            if !remaining.reachable() {
                for input in pair {
                    self.case_value(
                        receiver, input, &unrestricted, &unrestricted_key, &constraints, fetch,
                    )?;
                }
                continue;
            }
            let test = remaining.type_of(self, binding(condition), fetch)?;
            let branch = remaining.inputs_in(self, &test, &truth, fetch)?;
            // Remove all matching rows, including those whose result will
            // fail a later membership test of the case value.
            let (coverage, rest) = remaining.fits(self, &test, &truth, fetch)?;
            remaining = rest;
            if !branch.reachable() {
                if ambient.is_none() {
                    self.case_value(
                        receiver, &pair[1], &unrestricted, &unrestricted_key, &constraints, fetch,
                    )?;
                }
                continue;
            }
            let value = branch.type_of(self, binding(&pair[1]), fetch)?;
            returns.push(value.bound);
            if coverage == Decision::Proved {
                selected = Some(value.expression);
            } else {
                branches.push(Branch { when: test.expression, then_value: value.expression });
            }
        }
        let default = if let Some(value) = selected {
            if ambient.is_none() {
                self.case_value(
                    receiver,
                    inputs.last().unwrap(),
                    &unrestricted,
                    &unrestricted_key,
                    &constraints,
                    fetch,
                )?;
            }
            value
        } else if remaining.reachable() {
            let value = remaining.type_of(self, binding(inputs.last().unwrap()), fetch)?;
            returns.push(value.bound);
            value.expression
        } else {
            if ambient.is_none() {
                self.case_value(
                    receiver,
                    inputs.last().unwrap(),
                    &unrestricted,
                    &unrestricted_key,
                    &constraints,
                    fetch,
                )?;
            }
            null_value()
        };
        let returns = Type::join_parts(returns)?;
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
    fn projected_bounds_preserve_null_and_keep_exclusions_on_their_subject() -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let number = Type::builtin(BuiltinKind::Number);
        let one = number.literal(&Datum::Integer(1))?;
        let pair = Type::named_product(&[
            ("code".into(), one.clone()),
            ("day".into(), number.clone()),
        ])?.union(&null)?;
        let id = Term::Leaf(CellId::digest(b"id"));
        let code = Term::Project { parent: id.clone().into(), role: "code".into() };
        let unbounded = SubjectBounds {
            subject: id.clone(), bound: None, excluded: Default::default(),
        };
        let empty = std::slice::from_ref(&unbounded);
        assert_eq!(SubjectBounds::narrow(empty, &code, number.clone(), |_| false)?, number);
        assert_eq!(SubjectBounds::narrow(empty, &id, number.clone(), |_| false)?, number);
        let facts = [SubjectBounds {
            subject: id, bound: Some(pair), excluded: im::hashset![one.clone()],
        }];
        let dtype = SubjectBounds::narrow(&facts, &code, number.union(&null)?, |_| false)?;
        assert!(one.subtype(&dtype)? && null.subtype(&dtype)?);
        assert!(dtype.subtype(&one.union(&null)?)?);
        Ok(())
    }

    #[test]
    fn part_bounds_intersect_direct_and_applied_projections_in_either_order() -> Result<()> {
        let number = Type::builtin(BuiltinKind::Number);
        let null = Type::builtin(BuiltinKind::Null);
        let one = number.literal(&Datum::Integer(1))?;
        let two = number.literal(&Datum::Integer(2))?;
        let three = number.literal(&Datum::Integer(3))?;
        let id = Term::Leaf(CellId::digest(b"id"));
        let applied = |function: Term, name: &[u8], receiver: &[u8]| Term::Apply {
            function: function.into(), domain: Some(CellId::digest(b"User")),
            selected: CellId::digest(name),
            receiver: Term::Leaf(CellId::digest(receiver)).into(),
        };
        let part = applied(id.clone(), b"id", b"buyer");
        let role = Term::Project { parent: id.into(), role: "code".into() };
        let code = applied(role.clone(), b"code", b"buyer");
        let other = applied(role, b"code", b"seller");
        let pair = Type::named_product(&[
            ("code".into(), one.union(&two)?),
            ("day".into(), number.clone()),
        ])?;
        let mut assumption = Assumption {
            facts: vec![
                (part, pair),
                (other, three.clone()),
                (code.clone(), number),
                (code.clone(), two.union(&three)?),
            ],
            part: None,
        };
        for _ in 0..2 {
            assert_eq!(assumption.bound(&code, &null)?, Some(two.clone()));
            assumption.facts.reverse();
        }
        Ok(())
    }

    #[test]
    fn premises_follow_the_current_fact_only() {
        let function = CellId::digest(b"function");
        let receiver = CellId::digest(b"receiver");
        let call = |method| CellFormula {
            operation: Operation::Call { method, arguments: Vec::new() },
            inputs: vec![CellInput::Cell(function), CellInput::Cell(receiver)],
        };
        for method in [Method::Image, Method::Sum, Method::Lag, Method::RowNumber] {
            let formula = call(method);
            assert!(!current_fact_input(&formula, &function));
            assert!(!current_fact_input(&formula, &receiver));
        }
        for method in [Method::At, Method::Inverse] {
            let formula = call(method);
            assert!(!current_fact_input(&formula, &function));
            assert!(current_fact_input(&formula, &receiver));
        }
    }

    #[test]
    fn bounds_on_one_metric_keep_distinct_receivers() -> Result<()> {
        let selected = CellId::digest(b"User.id");
        let read = |role: &[u8]| Term::Apply {
            function: Term::Leaf(selected).into(), domain: None,
            selected,
            receiver: Term::Leaf(CellId::digest(role)).into(),
        };
        let buyer = read(b"Deal.buyer");
        let seller = read(b"Deal.seller");
        assert_eq!(buyer.bucket(), seller.bucket());
        let number = Type::builtin(BuiltinKind::Number);
        let one = number.literal(&Datum::Integer(1))?;
        let two = number.literal(&Datum::Integer(2))?;
        let mut facts = FilterAssumptions::default();
        facts.insert(buyer.clone(), one.clone())?;
        assert!(facts.bound_of(&seller)?.is_none());
        facts.insert(seller.clone(), two.clone())?;
        assert_eq!(facts.bound_of(&buyer)?, Some(one.clone()));
        assert_eq!(facts.bound_of(&seller)?, Some(two.clone()));

        let proof = |subject: Term, bound: Type| FilterBound {
            value: Some((subject.clone(), bound)),
            proposition: (Proposition::Predicate(subject), Type::builtin(BuiltinKind::Bool)),
            present: Vec::new(),
        };
        let left = proof(buyer, one.clone());
        assert!(!left.covers(&proof(seller.clone(), one))?);
        assert!(!left.disjoint(&proof(seller, two), || panic!("different subjects"))?);
        Ok(())
    }

    #[test]
    fn filter_ranges_require_the_same_population_grain() -> Result<()> {
        let subject = Term::Leaf(CellId::digest(b"filter range"));
        let proof = |n| -> Result<FilterBound> {
            Ok(FilterBound {
                value: Some((
                    subject.clone(),
                    Type::builtin(BuiltinKind::Number).literal(&Datum::Integer(n))?,
                )),
                proposition: (
                    Proposition::Predicate(subject.clone()),
                    Type::builtin(BuiltinKind::Bool).literal(&Datum::Boolean(true))?,
                ),
                present: Vec::new(),
            })
        };
        let one = proof(1)?;
        let mut grain_checks = 0;
        assert!(!one.disjoint(&one, || {
            grain_checks += 1;
            Ok(true)
        })?);
        assert_eq!(grain_checks, 1);
        let two = proof(2)?;
        assert!(!one.disjoint(&two, || Ok(false))?);
        assert!(one.disjoint(&two, || Ok(true))?);
        Ok(())
    }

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

#[cfg(test)]
#[test]
fn filter_and_part_agree_on_applied_nullable_role_after_exclusions() -> Result<()> {
    use crate::{datum::Datum, semantic_plan::identity::BuiltinKind};
    let null = Type::builtin(BuiltinKind::Null);
    let number = Type::builtin(BuiltinKind::Number);
    let one = number.literal(&Datum::Integer(1))?;
    let two = number.literal(&Datum::Integer(2))?;
    let three = number.literal(&Datum::Integer(3))?;
    let id = Term::Leaf(CellId::digest(b"id"));
    let applied = |function: Term, name: &[u8]| Term::Apply {
        function: function.into(), domain: Some(CellId::digest(b"User")),
        selected: CellId::digest(name),
        receiver: Term::Leaf(CellId::digest(b"buyer")).into(),
    };
    let parent = applied(id.clone(), b"id");
    let code = applied(Term::Project { parent: id.into(), role: "code".into() }, b"code");
    let pair = Type::named_product(&[
        ("code".into(), one.union(&two)?.union(&three)?),
        ("day".into(), number.clone()),
    ])?.union(&null)?;
    let domain = number.union(&null)?;
    let expected = two.union(&null)?;
    let mut facts = vec![
        (parent, pair),
        (code.clone(), domain.restrict(&one.negate())?),
        (code.clone(), domain.restrict(&three.negate())?),
    ];
    for i in 0..6 {
        let mut filter = FilterAssumptions::default();
        for (term, dtype) in &facts {
            filter.insert(term.clone(), dtype.clone())?;
        }
        let part = Assumption { facts: facts.clone(), part: None };
        let mut branch = FilterAssumptions::default();
        for (term, bound) in &facts {
            let excluded = if term == &code {
                if one.disjoint(bound)? { vec![one.clone()] } else { vec![three.clone()] }
            } else {
                Vec::new()
            };
            let proof = PredicateBound { term: term.clone(), bound: bound.clone(), ancestors: Vec::new(), excluded };
            assert!(!branch.add_bound(&proof, if term == &code { &domain } else { bound }, &|_| true)?);
        }
        let carrier = branch.narrow(&code, domain.clone(), |_| true)?;
        let exact = branch.narrow(&code, domain.clone(), |_| false)?;
        for actual in [part.bound(&code, &null)?, filter.bound_of(&code)?, Some(carrier), Some(exact)] {
            let actual = actual.unwrap();
            assert!(actual.subtype(&expected)? && expected.subtype(&actual)?, "{i}: {actual:?}");
        }
        facts.swap(i % 2, i % 2 + 1);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn parent_intersections_preserve_correlations_before_projecting() -> Result<()> {
    use crate::semantic_plan::identity::BuiltinKind;
    let null = Type::builtin(BuiltinKind::Null);
    let number = Type::builtin(BuiltinKind::Number);
    let one = number.literal(&1.into())?;
    let two = number.literal(&2.into())?;
    let pair = |code: &Type, day: &Type| Type::named_product(&[
        ("code".into(), code.clone()), ("day".into(), day.clone()),
    ]);
    let outer = Type::named_product(&[
        ("pair".into(), pair(&one, &one)?.union(&pair(&two, &two)?)?),
        ("id".into(), number.clone()),
    ])?;
    let root = Term::Leaf(CellId::digest(b"root"));
    let parent = Term::Project { parent: root.clone().into(), role: "pair".into() };
    let code = Term::Project { parent: parent.clone().into(), role: "code".into() };
    let mut facts = vec![(root, outer), (parent, pair(&number, &one)?)];
    for _ in 0..2 {
        let mut branch = Vec::new();
        let mut filter = FilterAssumptions::default();
        for (term, bound) in &facts {
            filter.insert(term.clone(), bound.clone())?;
            branch.push(SubjectBounds {
                subject: term.clone(), bound: Some(bound.clone()), excluded: Default::default(),
            });
        }
        let part = Assumption { facts: facts.clone(), part: None };
        assert_eq!(filter.bound_of(&code)?, Some(one.clone()));
        assert_eq!(part.bound(&code, &null)?, Some(one.clone()));
        assert_eq!(SubjectBounds::narrow(&branch, &code, number.clone(), |_| false)?, one);
        facts.reverse();
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn applied_projections_require_same_domain_and_receiver() {
    let user = Some(CellId::digest(b"User"));
    let bot = Some(CellId::digest(b"Bot"));
    let id = Term::Leaf(CellId::digest(b"id"));
    let code = Term::Project { parent: id.clone().into(), role: "code".into() };
    let apply = |function: &Term, domain, name: &[u8], role: &[u8]| Term::Apply {
        function: function.clone().into(), selected: CellId::digest(name), domain,
        receiver: Term::Leaf(CellId::digest(role)).into(),
    };
    let buyer = apply(&id, user, b"full", b"buyer");
    let matches = |term: Term| projection_relative_to(&term, &buyer, &mut Vec::new());
    assert!(matches(apply(&code, user, b"code", b"buyer")));
    assert!(!matches(apply(&code, user, b"code", b"seller")));
    assert!(!matches(apply(&code, bot, b"partial_code", b"buyer")));
    assert!(!matches(apply(&id, bot, b"partial", b"buyer")));
    let unknown = apply(&id, None, b"id", b"buyer");
    assert!(projection_relative_to(&unknown, &unknown, &mut Vec::new()));
    assert!(!projection_relative_to(
        &apply(&code, None, b"code", b"buyer"), &unknown, &mut Vec::new()
    ));
}

#[test]
fn part_membership_respects_explicit_keys_and_unknown_populations() -> Result<()> {
    use crate::semantic_plan::identity::BuiltinKind;
    let number = Type::builtin(BuiltinKind::Number);
    let string = Type::builtin(BuiltinKind::String);
    let populations = [
        ResolvedSource::nominal(number.clone()),
        ResolvedSource::nominal(string.clone()),
    ];
    let mut part = PartPopulation {
        included: "part".into(),
        parents: vec!["whole".into()],
        domain: Some(number.clone()),
        excluded: vec![(source::Partition::new(populations.iter(), false)?, 0)],
    };
    assert_eq!(part.membership(populations[1].address(), Some(&number))?, Some(false));
    assert_eq!(part.membership("whole", None)?, Some(true));
    assert_eq!(part.membership("filter", None)?, None);
    assert_eq!(part.membership("numbers", Some(&number))?, Some(true));
    assert_eq!(part.membership("strings", Some(&string))?, Some(false));
    part.domain = Some(number.union(&string)?);
    assert_eq!(part.membership("numbers", Some(&number))?, None);
    Ok(())
}

//! Premises of rows: what every fact passing a filter satisfies. A filter
//! conjunct gives an exact bound of its subject (a literal, a finite set of
//! literals, presence) or a range of an ordered scalar from a comparison with
//! a literal. Ranges are knowledge about rows, not types: the type algebra
//! does not see them. The premises of a set are a property of its cell,
//! computed once and kept beside it like the static test of a predicate.
use super::case::{Fetch, Implication, Outcome, PredicateBound};
use super::*;
use crate::datum::Datum;
use crate::sets::Node;
use crate::semantic_plan::subject::{projection_bucket, projection_relative_to, OtherKind, Term, TermBucket};
use std::cmp::Ordering;
use std::sync::Arc;

/// One end of a range: a literal of an ordered scalar.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct End {
    pub(crate) literal: Type,
    pub(crate) inclusive: bool,
}

/// The values of an ordered scalar between two optional ends.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize)]
pub(crate) struct Interval {
    pub(crate) lower: Option<End>,
    pub(crate) upper: Option<End>,
}

/// The order of two literals of one ordered carrier: numbers, and
/// instants or days written as text. Other values have no order here.
pub(crate) fn literal_order(left: &Type, right: &Type) -> Option<Ordering> {
    let (left_type, left) = left.single_literal()?;
    let (right_type, right) = right.single_literal()?;
    match (left, right) {
        (Datum::String(a), Datum::String(b)) => {
            // Plain text has a collation of its database; only typed
            // instants and days are ordered by the value they denote.
            let string = Type::builtin(crate::semantic_plan::identity::BuiltinKind::String);
            if left_type != right_type || left_type == &string {
                return None;
            }
            let (a, b) = (crate::temporal::utc_instant(a)?, crate::temporal::utc_instant(b)?);
            Some(a.cmp(&b))
        }
        (a, b) => a.numeric_order(b),
    }
}

impl End {
    /// First (or last) integer admitted by this end. Widen integer literals
    /// before stepping so adjacent values above 2^53 and at i64/u64 limits
    /// stay distinct. Out-of-range float conversions supply no evidence.
    fn integer_edge(&self, lower: bool) -> Option<i128> {
        let (_, value) = self.literal.single_literal()?;
        let exact = match value {
            Datum::Integer(value) => i128::from(*value),
            Datum::Unsigned(value) => i128::from(*value),
            Datum::Number(value) if value.abs() < i128::MAX as f64 => {
                let rounded = if lower { value.ceil() } else { value.floor() };
                if rounded != *value {
                    return Some(rounded as i128);
                }
                rounded as i128
            }
            _ => return None,
        };
        if self.inclusive {
            Some(exact)
        } else if lower {
            exact.checked_add(1)
        } else {
            exact.checked_sub(1)
        }
    }

    /// Whether `literal` lies on the inner side of this end.
    fn admits(&self, literal: &Type, lower: bool) -> Option<bool> {
        let order = literal_order(literal, &self.literal)?;
        Some(match (lower, order) {
            (_, Ordering::Equal) => self.inclusive,
            (true, order) => order == Ordering::Greater,
            (false, order) => order == Ordering::Less,
        })
    }

    /// The tighter of two ends of one side (`lower`): either one when they
    /// have no order, which is still a true premise.
    fn tighter(&self, other: &Self, lower: bool) -> Self {
        match literal_order(&self.literal, &other.literal) {
            Some(Ordering::Equal) => Self {
                literal: self.literal.clone(),
                inclusive: self.inclusive && other.inclusive,
            },
            Some(Ordering::Greater) if lower => self.clone(),
            Some(Ordering::Less) if !lower => self.clone(),
            Some(_) => other.clone(),
            None => self.clone(),
        }
    }

}

impl Interval {
    pub(super) fn contains_no_integer(&self) -> bool {
        let lower = self.lower.as_ref().and_then(|end| end.integer_edge(true));
        let upper = self.upper.as_ref().and_then(|end| end.integer_edge(false));
        matches!((lower, upper), (Some(lower), Some(upper)) if lower > upper)
    }

    pub(super) fn is_empty(&self) -> bool {
        let (Some(lower), Some(upper)) = (&self.lower, &self.upper) else { return false };
        match literal_order(&lower.literal, &upper.literal) {
            Some(Ordering::Greater) => true,
            Some(Ordering::Equal) => !(lower.inclusive && upper.inclusive),
            _ => false,
        }
    }

    pub(crate) fn intersect(&self, other: &Self) -> Self {
        let side = |a: &Option<End>, b: &Option<End>, lower| match (a, b) {
            (Some(a), Some(b)) => Some(a.tighter(b, lower)),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        Self {
            lower: side(&self.lower, &other.lower, true),
            upper: side(&self.upper, &other.upper, false),
        }
    }

    pub(crate) fn unbounded(&self) -> bool {
        self.lower.is_none() && self.upper.is_none()
    }

    /// Whether the literal lies in the range; `None` without an order.
    pub(crate) fn contains(&self, literal: &Type) -> Option<bool> {
        let lower = match &self.lower {
            Some(end) => end.admits(literal, true)?,
            None => true,
        };
        let upper = match &self.upper {
            Some(end) => end.admits(literal, false)?,
            None => true,
        };
        Some(lower && upper)
    }

    /// Whether every value of `inner` lies in this range; false without an
    /// order.
    pub(crate) fn encloses(&self, inner: &Self) -> bool {
        let side = |outer: &Option<End>, inner: &Option<End>, lower: bool| match (outer, inner) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(outer), Some(inner)) => match literal_order(&inner.literal, &outer.literal) {
                Some(Ordering::Equal) => outer.inclusive || !inner.inclusive,
                Some(Ordering::Greater) => lower,
                Some(Ordering::Less) => !lower,
                None => false,
            },
        };
        side(&self.lower, &inner.lower, true) && side(&self.upper, &inner.upper, false)
    }
}

/// A comparison of a truncated instant with a literal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TruncationTest {
    Equal,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
}

/// The raw instants whose UTC truncation to `unit` passes `test` against
/// `literal`: a half-open range `[lower, upper)` with optional ends. Exact
/// for any instant, since truncation is monotone and idempotent:
/// `trunc(t) <= t < next(trunc(t))`. A NULL instant fails both sides alike.
/// `None` where no range is exact: equality with an unaligned literal (never
/// TRUE), or an end beyond the calendar.
pub(crate) fn truncation_preimage(
    unit: crate::semantic_plan::dates::Unit,
    test: TruncationTest,
    literal: chrono::DateTime<chrono::Utc>,
) -> Option<(Option<chrono::DateTime<chrono::Utc>>, Option<chrono::DateTime<chrono::Utc>>)> {
    use crate::semantic_plan::dates::Unit;
    use chrono::{Datelike, Duration, Months, NaiveDate, TimeZone, Timelike, Utc};
    let truncate = |at: chrono::DateTime<Utc>| -> Option<chrono::DateTime<Utc>> {
        let day = |date: NaiveDate| Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?));
        let date = at.date_naive();
        match unit {
            Unit::Second => at.with_nanosecond(0),
            Unit::Minute => at.with_nanosecond(0)?.with_second(0),
            Unit::Hour => at.with_nanosecond(0)?.with_second(0)?.with_minute(0),
            Unit::Day => day(date),
            Unit::Week => day(date - Duration::days(date.weekday().num_days_from_monday().into())),
            Unit::Month => day(date.with_day(1)?),
            Unit::Quarter => day(NaiveDate::from_ymd_opt(date.year(), (date.month0() / 3) * 3 + 1, 1)?),
            Unit::Year => day(NaiveDate::from_ymd_opt(date.year(), 1, 1)?),
        }
    };
    let next = |start: chrono::DateTime<Utc>| -> Option<chrono::DateTime<Utc>> {
        let end = match unit {
            Unit::Second => start + Duration::seconds(1),
            Unit::Minute => start + Duration::minutes(1),
            Unit::Hour => start + Duration::hours(1),
            Unit::Day => start + Duration::days(1),
            Unit::Week => start + Duration::days(7),
            Unit::Month => start.checked_add_months(Months::new(1))?,
            Unit::Quarter => start.checked_add_months(Months::new(3))?,
            Unit::Year => start.checked_add_months(Months::new(12))?,
        };
        (end.year() <= 9999).then_some(end)
    };
    let start = truncate(literal)?;
    let aligned = start == literal;
    // The least aligned instant not below the literal.
    let ceil = || if aligned { Some(start) } else { next(start) };
    Some(match test {
        TruncationTest::Equal if aligned => (Some(start), Some(next(start)?)),
        TruncationTest::Equal => return None,
        TruncationTest::GreaterEqual => (Some(ceil()?), None),
        TruncationTest::Greater => (Some(next(start)?), None),
        TruncationTest::Less => (None, Some(ceil()?)),
        TruncationTest::LessEqual => (None, Some(next(start)?)),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refinement {
    Same,
    Narrower,
    Unreachable,
}

/// A restriction on the result of an ordered CASE, on the same fact.
enum CaseResult {
    Values(Type),
    Range(Interval),
}

impl CaseResult {
    fn possible(&self, arm: &CellInput, fetch: &mut Fetch<'_>) -> Result<bool> {
        crate::interrupt::check()?;
        let CellInput::Cell(id) = arm else { return Ok(true) };
        let value = fetch.cell(id)?;
        // A metric applied outside its domain can also return NULL.
        // Leave nonliteral arms possible without an applicability proof.
        let StaticType::Literal(dtype) = &value.result.r#type else { return Ok(true) };
        match self {
            Self::Values(allowed) => Ok(!dtype.disjoint(allowed)?),
            Self::Range(range) => {
                let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
                Ok(dtype != &null && range.contains(dtype) != Some(false))
            }
        }
    }

    /// The possible paths share a prefix of rejected conditions. Only
    /// a unique remaining arm also proves its own condition. The default
    /// (including an implicit NULL) is a path with no positive test.
    fn implications(
        &self,
        subject: CellId,
        fetch: &mut Fetch<'_>,
        pending: &mut Vec<(CellId, bool)>,
    ) -> Result<()> {
        let case = super::case::property_at_read(subject, fetch)?;
        if !matches!(case.formula.operation, Operation::Case) {
            return Ok(());
        }
        let [CellInput::Cell(receiver), pairs @ .., default] = case.formula.inputs.as_slice()
        else { return Ok(()) };
        let mut first = None;
        let mut unique = true;
        for (index, pair) in pairs.chunks_exact(2).enumerate() {
            if self.possible(&pair[1], fetch)? {
                if first.is_some() {
                    unique = false;
                    break;
                }
                first = Some(index);
            }
        }
        if unique && self.possible(default, fetch)? {
            if first.is_none() {
                first = Some(pairs.len() / 2);
            }
            unique = false;
        }
        let Some(index) = first else { return Ok(()) };
        let population = source::for_cell(receiver, fetch)?;
        for (i, pair) in pairs.chunks_exact(2).take(index + usize::from(unique)).enumerate() {
            crate::interrupt::check()?;
            let CellInput::Cell(condition) = &pair[0] else { continue };
            // A rejected guard may have been inapplicable to this fact.
            if matches!(fetch.cell(condition)?.result.value, Value::Metric(_))
                && source::for_cell(condition, fetch)?.covers(&population)?
            {
                pending.push((*condition, i == index));
            }
        }
        Ok(())
    }
}

impl Evaluator {
    /// Retype only the same-fact inputs. A CASE decision additionally
    /// constrains direct reads, never the input population of a window
    /// or aggregate. The caller determines where the premises hold.
    pub(crate) fn type_at_read(
        &mut self,
        cell: CellId,
        mut dtype: Type,
        filtered: Option<(&FilterAssumptions, Option<Assumption>)>,
        branch: &FilterAssumptions,
        fetch: &mut Fetch<'_>,
        may_keep_open: impl Fn(&Type) -> bool,
    ) -> Result<Type> {
        let conditional = (!branch.is_empty() || filtered.as_ref().is_some_and(|(facts, _)| !facts.is_empty()))
            && super::super::values::reads_conditional(&cell, fetch)?;
        if conditional || filtered.as_ref().is_some_and(|(facts, part)| facts.has_type_bounds() || part.is_some()) {
            let (mut context, part) = filtered.map(|(facts, part)| (facts.clone(), part)).unwrap_or_default();
            if conditional {
                // A filter and a CASE arm may establish different conjuncts
                // of a single property on these rows.
                context.extend(branch)?;
            }
            let population = if let Some(part) = part {
                for (term, bound) in part.facts {
                    context.insert(term, bound)?;
                }
                part.part
            } else {
                None
            };
            if let Some(inferred) = self.types_on_filter(&[cell], &context, population, fetch)?.pop().flatten() {
                dtype = dtype.restrict(&inferred)?;
            }
        }
        if !branch.has_type_bounds() {
            return Ok(dtype);
        }
        branch.narrow(&crate::semantic_plan::subject::term(&cell, fetch)?, dtype, may_keep_open)
    }

    pub(crate) fn add_predicate_premises(
        &mut self,
        predicate: CellId,
        facts: &mut FilterAssumptions,
        fetch: &mut Fetch<'_>,
    ) -> Result<()> {
        self.assume_predicate(predicate, true, facts, fetch, |_| false)?;
        Ok(())
    }

    /// Apply a decision at one reading position.
    pub(crate) fn assume_predicate(
        &mut self,
        predicate: CellId,
        accepted: bool,
        facts: &mut FilterAssumptions,
        fetch: &mut Fetch<'_>,
        may_keep_open: impl Fn(&Type) -> bool,
    ) -> Result<Refinement> {
        let mut changed = false;
        let mut impossible = false;
        let null = self.builtins.require("Null")?.clone();
        let mut present = Vec::new();
        let mut pending = vec![(predicate, accepted)];
        let mut visited = std::collections::HashSet::new();
        let mut restrictions = Vec::new();
        while let Some((predicate, accepted)) = pending.pop() {
            if !visited.insert((predicate, accepted)) {
                continue;
            }
            let residual = self.for_each_test(predicate, accepted, fetch, |proof| {
                match proof.implication(Outcome::branch(accepted))? {
                    Some(Implication::Restrict { subject, entire, bound, .. })
                        if bound.bound != *entire || !bound.excluded.is_empty() => {
                        impossible |= facts.add_bound(bound, entire, &may_keep_open)?;
                        if !entire.disjoint(&null)? && bound.bound.disjoint(&null)? {
                            present.push(subject);
                        }
                        restrictions.push((subject, CaseResult::Values(bound.bound.clone())));
                        changed = true;
                    }
                    Some(Implication::Range(id, subject, range)) => {
                        facts.insert_range(subject.clone(), range.clone());
                        let combined = facts.range(subject).expect("range just inserted");
                        impossible |= combined.is_empty();
                        restrictions.push((id, CaseResult::Range(combined)));
                        present.push(id);
                        changed = true;
                    }
                    _ => {}
                }
                Ok(())
            })?;
            impossible |= residual == crate::semantic_plan::domains::Decision::Disproved;
            for (subject, result) in restrictions.drain(..) {
                result.implications(subject, fetch, &mut pending)?;
            }
        }
        for id in present {
            self.add_presence_premises(id, facts, fetch)?;
        }
        Ok(if impossible { Refinement::Unreachable }
            else if changed { Refinement::Narrower }
            else { Refinement::Same })
    }

    /// What every fact of a set satisfies by the filters of its own chain
    /// (through the sets it filters), once per set cell. A union, a product,
    /// an image or a read contributes nothing.
    pub(crate) fn set_premises(&mut self, set: CellId, fetch: &mut Fetch<'_>) -> Result<Arc<FilterAssumptions>> {
        self.source_premises(&Source::Input(set), fetch)
    }

    /// A synthetic SQL branch has no defining cell. Follow just its own
    /// filter chain. An actual set must use source_premises, which also
    /// reads the applicability condition of Defined(f).
    pub(crate) fn resolved_premises(
        &mut self,
        mut source: &crate::semantic_plan::source::ResolvedSource,
        fetch: &mut Fetch<'_>,
    ) -> Result<Arc<FilterAssumptions>> {
        let mut pending = Vec::new();
        while let Some((parent, predicate)) = source.filter() {
            crate::interrupt::check()?;
            if let Expr::Input(id) = predicate {
                pending.push(*id);
            }
            source = parent;
        }
        let mut facts = FilterAssumptions::default();
        for condition in pending.into_iter().rev() {
            self.add_predicate_premises(condition, &mut facts, fetch)?;
        }
        Ok(Arc::new(facts))
    }

    /// Follow the source spine iteratively. Saved prefixes belong to the
    /// defining sets and never contain assumptions from an enclosing read.
    pub(crate) fn source_premises(&mut self, source: &Source, fetch: &mut Fetch<'_>) -> Result<Arc<FilterAssumptions>> {
        enum Step {
            Apply(CellId),
            Save(Arc<crate::storage::GraphCell>),
        }
        fn parent(mut source: &Source, pending: &mut Vec<Step>) -> Result<Option<CellId>> {
            while let Source::Filter { input, predicate, .. } = source {
                crate::interrupt::check()?;
                if let Expr::Input(id) = predicate {
                    pending.push(Step::Apply(*id));
                }
                source = input;
            }
            Ok(match source {
                Source::Input(id) => Some(*id),
                _ => None,
            })
        }
        let mut pending = Vec::new();
        let mut current = parent(source, &mut pending)?;
        let mut facts = Arc::<FilterAssumptions>::default();
        while let Some(set) = current {
            crate::interrupt::check()?;
            let vertex = fetch.cell(&set)?;
            if let Some(known) = vertex.set_premises.get() {
                facts = known.clone();
                break;
            }
            pending.push(Step::Save(vertex.clone()));
            if let Value::Set { plan: super::super::values::SetPlan::Defined(observed), .. } = &vertex.result.value {
                if let Some(condition) = super::case::property_at_read(*observed, fetch)?.formula.source_when() {
                    pending.push(Step::Apply(condition));
                }
            }
            current = match &vertex.result.value {
                Value::Set { source: Some(source), .. } => parent(source, &mut pending)?,
                _ => None,
            };
        }
        for step in pending.into_iter().rev() {
            match step {
                Step::Apply(id) => self.add_predicate_premises(id, Arc::make_mut(&mut facts), fetch)?,
                Step::Save(vertex) => {
                    let _ = vertex.set_premises.set(facts.clone());
                }
            }
        }
        Ok(facts)
    }

    /// A table filtered by `filter` covers the applicability of a field if
    /// every fact satisfying its `when` also passes the filter. Both tests
    /// must refer to the same fact, on the full population being recovered.
    pub(crate) fn condition_covers(
        &mut self,
        filter: CellId,
        when: CellId,
        fetch: &mut Fetch<'_>,
    ) -> Result<bool> {
        let required = self.predicate_proof(filter, fetch)?;
        let given = self.predicate_proof(when, fetch)?;
        if required.filter.covers(&given.filter)? {
            return Ok(true);
        }
        let mut facts = FilterAssumptions::default();
        self.add_predicate_premises(when, &mut facts, fetch)?;
        Ok(self.condition_decision(filter, |term| facts.known(term), fetch)?
            == crate::semantic_plan::domains::Decision::Proved)
    }
}

/// A persistent prefix of decisions on one fact. Literal exclusions are
/// kept separate so long CASE chains need not rebuild open type differences.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct FilterAssumptions {
    exact: im::HashMap<TermBucket, Vec<SubjectBounds>>,
    ranges: im::HashMap<TermBucket, im::Vector<(Term, Interval)>>,
}

/// Two unguarded field reads can have different spelling or lookup scopes.
/// A binary comparison between them has no other arguments. Keep the actual
/// expression cells in the premises, matching just the operation and both
/// selected properties when looking for an equivalent Boolean test.
fn field_comparison(term: &Term) -> Option<(Method, CellId, CellId)> {
    let Term::Other { kind: OtherKind::Call(name), parts, .. } = term else { return None };
    let [left, right] = parts.as_slice() else { return None };
    let (Term::Leaf(left), Term::Leaf(right)) = (left.as_ref(), right.as_ref()) else { return None };
    let method = Method::from_name(name)?;
    matches!(method, Method::Eq | Method::Ne | Method::Lt | Method::Lte | Method::Gt | Method::Gte)
        .then_some((method, *left, *right))
}

fn premise_bucket(term: &Term) -> TermBucket {
    if let Some((_, left, _)) = field_comparison(term) {
        (std::mem::discriminant(term), Some(left))
    } else {
        projection_bucket(term)
    }
}

impl FilterAssumptions {
    pub(crate) fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.ranges.is_empty()
    }

    pub(crate) fn has_type_bounds(&self) -> bool {
        !self.exact.is_empty()
    }

    pub(crate) fn has_exclusions(&self) -> bool {
        self.exact.values().flatten().any(|entry| !entry.excluded.is_empty())
    }

    pub(crate) fn affects(&self, subject: &Term) -> bool {
        self.candidates(subject).any(|entry| entry.applies_to(subject)
            || projection_relative_to(&entry.subject, subject, &mut Vec::new()))
    }

    fn candidates(&self, subject: &Term) -> impl Iterator<Item = &SubjectBounds> {
        self.exact.get(&premise_bucket(subject)).into_iter().flatten()
    }

    pub(crate) fn narrow(&self, subject: &Term, dtype: Type, may_keep_open: impl Fn(&Type) -> bool) -> Result<Type> {
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let mut dtype = dtype;
        // An applied metric may project a parent that is implicit in
        // the expression. Its restrictions also hold on the whole value.
        for fact in self.candidates(subject) {
            if let Some(bound) = &fact.bound {
                let mut path = Vec::new();
                if projection_relative_to(&fact.subject, subject, &mut path) && !path.is_empty() {
                    dtype = dtype.restrict_projection(&path, bound, &null)?;
                }
            }
        }
        SubjectBounds::narrow(self.candidates(subject), subject, dtype, may_keep_open)
    }

    pub(crate) fn insert_range(&mut self, subject: Term, range: Interval) {
        let terms = self.ranges.entry(subject.bucket()).or_default();
        if let Some((_, known)) = terms.iter_mut().find(|(term, _)| term == &subject) {
            *known = known.intersect(&range);
        } else {
            terms.push_back((subject, range));
        }
    }

    pub(crate) fn range(&self, subject: &Term) -> Option<Interval> {
        self.ranges.get(&subject.bucket())
            .and_then(|terms| terms.iter().find(|(term, _)| term == subject))
            .map(|(_, range)| range.clone())
    }

    pub(crate) fn subjects(&self) -> impl Iterator<Item = &Term> {
        self.exact.values().flatten().map(|fact| &fact.subject)
            .chain(self.ranges.values().flat_map(|terms| terms.iter().map(|(term, _)| term)))
    }

    pub(crate) fn extend(&mut self, other: &Self) -> Result<()> {
        for fact in other.exact.values().flatten() {
            let entry = self.entry(&fact.subject);
            entry.include(fact.bound.as_ref())?;
            entry.excluded.extend(fact.excluded.iter().cloned());
        }
        for (subject, range) in other.ranges.values().flatten() {
            self.insert_range(subject.clone(), range.clone());
        }
        Ok(())
    }

    fn entry(&mut self, subject: &Term) -> &mut SubjectBounds {
        let terms = self.exact.entry(premise_bucket(subject)).or_default();
        let index = terms.iter().position(|fact| &fact.subject == subject);
        let index = index.unwrap_or_else(|| {
            terms.push(SubjectBounds { subject: subject.clone(), bound: None, excluded: Default::default() });
            terms.len() - 1
        });
        &mut terms[index]
    }

    pub(crate) fn insert(&mut self, subject: Term, bound: Type) -> Result<()> {
        self.entry(&subject).include(Some(&bound))
    }

    pub(crate) fn bound_of(&self, subject: &Term) -> Result<Option<Type>> {
        self.bound(subject, &Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))
    }

    pub(super) fn bound(&self, subject: &Term, null: &Type) -> Result<Option<Type>> {
        if let Some(key) = field_comparison(subject) {
            if let Some(entry) = self.candidates(subject).find(|entry| field_comparison(&entry.subject) == Some(key)) {
                return SubjectBounds::intersection(
                    std::iter::once(entry), &entry.subject, null, None, |_| false,
                );
            }
        }
        SubjectBounds::intersection(self.candidates(subject), subject, null, None, |_| false)
    }
}

pub(super) fn bound_from_facts<'a>(
    subject: &Term,
    null: &Type,
    facts: impl Iterator<Item = &'a (Term, Type)>,
) -> Result<Option<Type>> {
    let bounds = facts.map(|(term, bound)| (term, Some(bound), None));
    intersect_bounds(subject, null, None, bounds, &mut Vec::new())
}

/// Apply all positive bounds before subtracting finite exclusions. A later
/// projection can make an open carrier finite. Excluding a pair does not
/// exclude either component on its own.
fn intersect_bounds<'a>(
    subject: &Term,
    null: &Type,
    mut current: Option<Type>,
    facts: impl Iterator<Item = (&'a Term, Option<&'a Type>, Option<&'a SubjectBounds>)>,
    direct: &mut Vec<&'a SubjectBounds>,
) -> Result<Option<Type>> {
    fn include(current: &mut Option<Type>, bound: &Type) -> Result<()> {
        *current = Some(match current.as_ref() {
            Some(dtype) => dtype.restrict(bound)?,
            None => bound.clone(),
        });
        Ok(())
    }

    let mut path = Vec::new();
    let mut roles = Vec::new();
    let mut parents = Vec::new();
    for (parent, bound, fact) in facts {
        crate::interrupt::check()?;
        path.clear();
        if !super::projection_relative_to(subject, parent, &mut path) {
            continue;
        }
        if path.is_empty() {
            if let Some(fact) = fact.filter(|fact| !fact.excluded.is_empty()) {
                direct.push(fact);
            }
            if let Some(bound) = bound {
                include(&mut current, bound)?;
            }
        } else if let Some(bound) = bound {
            // Every matching path is a suffix of the longest one.
            parents.push((path.len(), bound));
            if path.len() > roles.len() {
                std::mem::swap(&mut path, &mut roles);
            }
        }
    }

    // Intersect at each parent before projecting. Independent projections
    // would lose correlations between sibling fields of a union of tuples.
    parents.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
    let mut inherited: Option<Type> = None;
    let mut next = 0;
    for (depth, bound) in parents {
        let start = roles.len() - depth;
        if let Some(dtype) = inherited.take() {
            inherited = dtype.project_roles(&roles[next..start], null)?;
        }
        include(&mut inherited, bound)?;
        next = start;
    }
    if let Some(dtype) = inherited {
        if let Some(bound) = dtype.project_roles(&roles[next..], null)? {
            include(&mut current, &bound)?;
        }
    }
    Ok(current)
}

/// Restrictions of one subject. Finite exclusions share their prefix
/// between sibling decisions and never enlarge the accumulated bound.
#[derive(Clone, PartialEq)]
pub(super) struct SubjectBounds {
    pub(super) subject: Term,
    pub(super) bound: Option<Type>,
    pub(super) excluded: im::HashSet<Type>,
}

impl FilterAssumptions {
    /// A typed literal denotes one value even if its annotation is wider.
    /// The caller resolves the input at the same reading position.
    pub(crate) fn probe_range<E: From<crate::CoreError>>(
        &self,
        term: &Term,
        value: &Value,
        dtype: Type,
        mut input: impl FnMut(&CellId) -> std::result::Result<Type, E>,
    ) -> std::result::Result<Type, E> {
        fn expression_range<E: From<crate::CoreError>>(
            expr: &Expr,
            mut dtype: Type,
            input: &mut impl FnMut(&CellId) -> std::result::Result<Type, E>,
        ) -> std::result::Result<Type, E> {
            use crate::formula::ExpressionKind;
            let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
            match expr {
                Expr::Input(id) => Ok(dtype.restrict(&input(id)?)?),
                Expr::Node(node) => match &node.kind {
                    ExpressionKind::Literal { value } => Ok(dtype.literal(value)?),
                    ExpressionKind::Null {} => Ok(null),
                    _ => {
                        if let Some(fields) = &node.meta.named_fields {
                            for field in fields {
                                let Some(projected) = dtype.role_projection(&field.name, &null)? else { continue; };
                                let range = expression_range(&field.value, projected.dtype, input)?;
                                dtype = dtype.restrict_projection(std::slice::from_ref(&field.name), &range, &null)?;
                            }
                        }
                        Ok(dtype)
                    }
                },
                _ => Ok(dtype),
            }
        }
        let range = match value {
            Value::Metric(metric) => expression_range(&metric.expression, dtype, &mut input)?,
            Value::Literal { expression } => expression_range(expression, dtype, &mut input)?,
            _ => dtype,
        };
        Ok(self.key_range(term, range)?)
    }

    /// A probe reads every field at the same fact. An exclusion on
    /// the whole tuple never excludes either individual component.
    pub(crate) fn key_range(&self, term: &Term, dtype: Type) -> Result<Type> {
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let mut dtype = self.narrow(term, dtype, |_| false)?;
        if let Term::Tuple(fields) = term {
            for (name, field) in fields {
                let Some(projected) = dtype.role_projection(name, &null)? else { continue; };
                let range = self.key_range(field, projected.dtype)?;
                dtype = dtype.restrict_projection(std::slice::from_ref(name), &range, &null)?;
            }
        }
        Ok(dtype)
    }

    pub(super) fn add_bound(
        &mut self,
        proof: &PredicateBound,
        entire: &Type,
        may_keep_open: &impl Fn(&Type) -> bool,
    ) -> Result<bool> {
        for (subject, bound) in &proof.ancestors {
            self.insert(subject.clone(), bound.clone())?;
        }
        let entry = self.entry(&proof.term);
        // A decision supplies a subset of the entire type, or a finite
        // exclusion kept separately. A preceding exclusion alone has not
        // changed the positive bound.
        let positive = if proof.excluded.is_empty() { &proof.bound } else { entire };
        if entry.bound.as_ref() == Some(entire) {
            entry.bound = Some(positive.clone());
        } else {
            entry.include(Some(positive))?;
        }
        entry.excluded.extend(proof.excluded.iter().cloned());

        // With only this subject in its bucket there can be no other
        // projection or ancestor to intersect. Test the accumulated bound
        // directly, retaining all exclusions for later, narrower reads.
        let mut candidates = self.candidates(&proof.term);
        if let (Some(only), None) = (candidates.next(), candidates.next()) {
            let bound = only.bound.as_ref().expect("decision sets a positive bound");
            if bound.contains_infinite_scalar() {
                return Ok(false);
            }
            return only.remove_excluded(bound.clone(), may_keep_open)?.is_empty();
        }
        self.narrow(&proof.term, entire.clone(), may_keep_open)?.is_empty()
    }
}

impl SubjectBounds {
    fn applies_to(&self, term: &Term) -> bool {
        super::projection_relative_to(term, &self.subject, &mut Vec::new())
    }

    fn include(&mut self, bound: Option<&Type>) -> Result<()> {
        if let Some(bound) = bound {
            self.bound = Some(match &self.bound {
                Some(current) => current.restrict(bound)?,
                None => bound.clone(),
            });
        }
        Ok(())
    }

    pub(super) fn narrow<'a>(
        facts: impl IntoIterator<Item = &'a Self>,
        subject: &Term,
        dtype: Type,
        may_keep_open: impl Fn(&Type) -> bool,
    ) -> Result<Type> {
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        Ok(Self::intersection(facts, subject, &null, Some(dtype), may_keep_open)?
            .expect("declared type supplied"))
    }

    fn intersection<'a>(
        facts: impl IntoIterator<Item = &'a Self>,
        subject: &Term,
        null: &Type,
        dtype: Option<Type>,
        may_keep_open: impl Fn(&Type) -> bool,
    ) -> Result<Option<Type>> {
        let mut direct = Vec::new();
        let bounds = facts.into_iter().map(|fact| (&fact.subject, fact.bound.as_ref(), Some(fact)));
        let Some(mut result) = intersect_bounds(subject, null, dtype, bounds, &mut direct)? else {
            return Ok(None);
        };
        for fact in direct {
            result = fact.remove_excluded(result, &may_keep_open)?;
        }
        Ok(Some(result))
    }

    fn remove_excluded(&self, dtype: Type, may_keep_open: &impl Fn(&Type) -> bool) -> Result<Type> {
        if self.excluded.is_empty() {
            return Ok(dtype);
        }
        if matches!(dtype.logical_node(), Some(Node::Literal { .. })) {
            return Ok(if self.excluded.contains(&dtype) { Type::empty() } else { dtype });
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
        if may_keep_open(&clean) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn integer(value: i64) -> Type {
        Type::builtin(crate::semantic_plan::identity::BuiltinKind::Number)
            .literal(&Datum::Integer(value))
            .unwrap()
    }

    fn end(value: i64, inclusive: bool) -> Option<End> {
        Some(End { literal: integer(value), inclusive })
    }

    #[test]
    fn long_rejection_prefix_stays_open_until_a_finite_read() -> Result<()> {
        let subject = Term::Leaf(CellId::digest(b"amount"));
        let number = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Number);
        let mut facts = FilterAssumptions::default();
        let mut prefix = None;
        for i in 0..512 {
            let literal = integer(i);
            let decision = PredicateBound {
                term: subject.clone(),
                bound: number.restrict(&literal.negate())?,
                ancestors: Vec::new(),
                excluded: vec![literal],
            };
            assert!(!facts.add_bound(&decision, &number, &|_| true)?);
            if i == 255 { prefix = Some(facts.clone()); }
        }
        assert_eq!(facts.narrow(&subject, number.clone(), |_| true)?, number);
        let finite = integer(0).union(&integer(511))?.union(&integer(512))?;
        let early = prefix.unwrap().narrow(&subject, finite.clone(), |_| true)?;
        assert!(integer(511).subtype(&early)? && early.disjoint(&integer(0))?);
        assert_eq!(facts.narrow(&subject, finite, |_| true)?, integer(512));
        Ok(())
    }

    #[test]
    fn adjacent_large_integer_bounds_keep_the_open_endpoint() {
        let a = 1_i64 << 53;
        let interval = Interval { lower: end(a, false), upper: end(a + 1, true) };
        assert!(!interval.is_empty());
        assert_eq!(interval.contains(&integer(a)), Some(false));
        assert_eq!(interval.contains(&integer(a + 1)), Some(true));
        assert_eq!(interval.contains(&integer(a + 2)), Some(false));
    }

    #[test]
    fn discrete_intervals_do_not_round_or_wrap_their_endpoints() {
        for first in [i64::MIN, -2, 1_i64 << 53, i64::MAX - 1] {
            let gap = Interval { lower: end(first, false), upper: end(first + 1, false) };
            assert!(!gap.is_empty());
            assert!(gap.contains_no_integer());
            assert!(!Interval { upper: end(first + 1, true), ..gap }.contains_no_integer());
        }
        let number = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Number);
        let unsigned = |value| Some(End {
            literal: number.literal(&Datum::Unsigned(value)).unwrap(),
            inclusive: false,
        });
        let across = Interval { lower: end(i64::MAX, false), upper: unsigned(1_u64 << 63) };
        assert!(across.contains_no_integer());
        let limit = Interval { lower: unsigned(u64::MAX), upper: None };
        assert!(!limit.contains_no_integer());
    }

    #[test]
    fn ranges_intersect_and_join_by_literal_order() {
        let from_two = Interval { lower: end(2, true), upper: None };
        let below_four = Interval { lower: None, upper: end(4, false) };
        let both = from_two.intersect(&below_four);
        assert_eq!(both, Interval { lower: end(2, true), upper: end(4, false) });
        assert_eq!(both.contains(&integer(2)), Some(true));
        assert_eq!(both.contains(&integer(4)), Some(false));
        assert_eq!(both.contains(&integer(1)), Some(false));
        let wide = Interval { lower: end(1, false), upper: end(4, false) };
        assert!(wide.encloses(&both));
        assert!(!both.encloses(&wide));
        assert!(!both.encloses(&from_two));
        assert!(from_two.encloses(&both));
    }

    #[test]
    fn typed_instants_are_ordered_by_the_instant_and_text_is_not() {
        let time = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Time);
        let at = |value: &str| time.literal(&Datum::String(value.into())).unwrap();
        assert_eq!(
            literal_order(&at("2026-01-01T10:00:05.5Z"), &at("2026-01-01T10:00:05Z")),
            Some(Ordering::Greater)
        );
        let text = Type::builtin(crate::semantic_plan::identity::BuiltinKind::String);
        let word = |value: &str| text.literal(&Datum::String(value.into())).unwrap();
        assert_eq!(literal_order(&word("a"), &word("b")), None);
    }
}

#[cfg(test)]
mod truncation_tests {
    use super::{truncation_preimage, TruncationTest as T};
    use crate::semantic_plan::dates::Unit;

    fn at(text: &str) -> chrono::DateTime<chrono::Utc> {
        crate::temporal::utc_instant(text).unwrap()
    }

    fn range(unit: Unit, test: T, literal: &str) -> Option<(Option<String>, Option<String>)> {
        let show = |end: Option<chrono::DateTime<chrono::Utc>>| end.map(|end| end.to_rfc3339());
        truncation_preimage(unit, test, at(literal)).map(|(lower, upper)| (show(lower), show(upper)))
    }

    fn end(text: &str) -> Option<String> {
        Some(at(text).to_rfc3339())
    }

    #[test]
    fn a_truncated_instant_compared_with_a_literal_is_a_range_of_raw_instants() {
        assert_eq!(range(Unit::Day, T::Equal, "2024-02-29"), Some((end("2024-02-29"), end("2024-03-01"))));
        assert_eq!(range(Unit::Month, T::Equal, "2024-02-01"), Some((end("2024-02-01"), end("2024-03-01"))));
        assert_eq!(range(Unit::Year, T::Equal, "2023-01-01"), Some((end("2023-01-01"), end("2024-01-01"))));
        assert_eq!(range(Unit::Quarter, T::Equal, "2024-10-01"), Some((end("2024-10-01"), end("2025-01-01"))));
        // 2024-02-26 is a Monday.
        assert_eq!(range(Unit::Week, T::Equal, "2024-02-26"), Some((end("2024-02-26"), end("2024-03-04"))));
        assert_eq!(range(Unit::Week, T::Equal, "2024-02-27"), None);
        assert_eq!(range(Unit::Day, T::Equal, "2024-02-29T00:30:00Z"), None);
        assert_eq!(range(Unit::Day, T::GreaterEqual, "2024-02-29"), Some((end("2024-02-29"), None)));
        assert_eq!(range(Unit::Day, T::Greater, "2024-02-28"), Some((end("2024-02-29"), None)));
        assert_eq!(range(Unit::Day, T::Less, "2024-03-01"), Some((None, end("2024-03-01"))));
        assert_eq!(range(Unit::Day, T::LessEqual, "2024-02-28"), Some((None, end("2024-02-29"))));
        // An unaligned literal: the least aligned instant above it.
        assert_eq!(range(Unit::Hour, T::Less, "2024-02-29T00:30:00Z"), Some((None, end("2024-02-29T01:00:00Z"))));
        assert_eq!(range(Unit::Hour, T::GreaterEqual, "2024-02-29T00:30:00Z"), Some((end("2024-02-29T01:00:00Z"), None)));
        assert_eq!(range(Unit::Hour, T::Greater, "2024-02-29T00:30:00Z"), Some((end("2024-02-29T01:00:00Z"), None)));
        assert_eq!(range(Unit::Hour, T::LessEqual, "2024-02-29T00:30:00Z"), Some((None, end("2024-02-29T01:00:00Z"))));
        assert_eq!(range(Unit::Month, T::LessEqual, "2024-01-31"), Some((None, end("2024-02-01"))));
        // No end beyond the calendar.
        assert_eq!(range(Unit::Year, T::Equal, "9999-01-01"), None);
    }
}

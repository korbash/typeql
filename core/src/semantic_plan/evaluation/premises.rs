//! Premises of rows: what every fact passing a filter satisfies. A filter
//! conjunct gives an exact bound of its subject (a literal, a finite set of
//! literals, presence) or a range of an ordered scalar from a comparison with
//! a literal. Ranges are knowledge about rows, not types: the type algebra
//! does not see them. The premises of a set are a property of its cell,
//! computed once and kept beside it like the static test of a predicate.
use super::case::{FilterAssumptions, Fetch};
use super::*;
use crate::datum::Datum;
use crate::recoverability::{term, Term};
use std::cmp::Ordering;
use std::sync::Arc;

/// One end of a range: a literal of an ordered scalar.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct End {
    pub(crate) literal: Type,
    pub(crate) inclusive: bool,
}

/// The values of an ordered scalar between two optional ends.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Interval {
    pub(crate) lower: Option<End>,
    pub(crate) upper: Option<End>,
}

/// The order of two literals of one ordered carrier: numbers, and
/// instants or days written as text. Other values have no order here.
pub(crate) fn literal_order(left: &Type, right: &Type) -> Option<Ordering> {
    let (left, right) = match (left.finite_literals()?.as_slice(), right.finite_literals()?.as_slice()) {
        ([left], [right]) => (left.clone(), right.clone()),
        _ => return None,
    };
    let string = Type::builtin(crate::semantic_plan::identity::BuiltinKind::String);
    let number = |value: &Datum| match value {
        Datum::Integer(value) => Some(*value as f64),
        Datum::Unsigned(value) => Some(*value as f64),
        Datum::Number(value) => Some(*value),
        _ => None,
    };
    match (&left.1, &right.1) {
        (Datum::Integer(a), Datum::Integer(b)) => Some(a.cmp(b)),
        (Datum::String(a), Datum::String(b)) => {
            // Plain text has a collation of its database; only typed
            // instants and days are ordered by the value they denote.
            if left.0 != right.0 || left.0 == string {
                return None;
            }
            let (a, b) = (crate::temporal::utc_instant(a)?, crate::temporal::utc_instant(b)?);
            Some(a.cmp(&b))
        }
        (a, b) => number(a)?.partial_cmp(&number(b)?),
    }
}

impl End {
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

/// What a filter predicate proves about every fact that passes it.
#[derive(Default)]
pub(crate) struct Premise {
    pub(crate) exact: Option<(Term, Type)>,
    pub(crate) range: Option<(Term, Interval)>,
}

impl Evaluator {
    /// The premise of one accepted filter conjunct: the exact bound of its
    /// static test, or the range of a comparison of a value with a literal.
    pub(crate) fn filter_premise(&mut self, predicate: CellId, fetch: &mut Fetch<'_>) -> Result<Premise> {
        let mut premise = Premise::default();
        if let Some(test) = self.static_test(predicate, fetch)? {
            if test.bound != test.entire {
                premise.exact = Some((term(&test.subject, fetch)?, test.bound));
            }
        }
        if premise.exact.is_none() {
            if let Some(bound) = Self::filter_bound(&Expr::Input(predicate), fetch)? {
                if let Some((subject, literal, below, inclusive)) = bound.literal_comparison() {
                    if literal_order(literal, literal).is_some() {
                        let end = Some(End { literal: literal.clone(), inclusive });
                        let range = match below {
                            true => Interval { lower: None, upper: end },
                            false => Interval { lower: end, upper: None },
                        };
                        premise.range = Some((subject.clone(), range));
                    }
                }
            }
        }
        Ok(premise)
    }

    /// The premises of every conjunct of an accepted predicate.
    pub(crate) fn add_predicate_premises(
        &mut self,
        predicate: CellId,
        facts: &mut FilterAssumptions,
        fetch: &mut Fetch<'_>,
    ) -> Result<()> {
        let mut pending = vec![predicate];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(cell) = pending.pop() {
            if !seen.insert(cell) {
                continue;
            }
            let vertex = fetch.cell(&cell)?;
            if let (Operation::Call { method: Method::And, .. }, [CellInput::Cell(left), CellInput::Cell(right)]) =
                (&vertex.formula.operation, vertex.formula.inputs.as_slice())
            {
                pending.extend([*left, *right]);
                continue;
            }
            let premise = self.filter_premise(cell, fetch)?;
            if let Some((subject, bound)) = premise.exact {
                facts.insert(subject, bound)?;
            }
            if let Some((subject, range)) = premise.range {
                facts.insert_range(subject, range);
            }
        }
        Ok(())
    }

    /// What every fact of a set satisfies by the filters of its own chain
    /// (through the sets it filters), once per set cell. A union, a product,
    /// an image or a read contributes nothing.
    pub(crate) fn set_premises(&mut self, set: CellId, fetch: &mut Fetch<'_>) -> Result<Arc<FilterAssumptions>> {
        let vertex = fetch.cell(&set)?;
        if let Some(known) = vertex.set_premises.get() {
            return Ok(known.clone());
        }
        let facts = match &vertex.result.value {
            Value::Set { source: Some(source), .. } => self.source_premises(source, fetch)?,
            _ => Arc::default(),
        };
        let _ = vertex.set_premises.set(facts.clone());
        Ok(facts)
    }

    /// The premises of a population written as a source: a set read is its
    /// set's premises, a filter adds its predicate's. The assumptions are
    /// persistent, so a chain of filters shares its prefix.
    pub(crate) fn source_premises(&mut self, source: &Source, fetch: &mut Fetch<'_>) -> Result<Arc<FilterAssumptions>> {
        match source {
            Source::Input(cell) => self.set_premises(*cell, fetch),
            Source::Filter { input, predicate: Expr::Input(cell), .. } => {
                let mut facts = (*self.source_premises(input, fetch)?).clone();
                self.add_predicate_premises(*cell, &mut facts, fetch)?;
                Ok(Arc::new(facts))
            }
            Source::Filter { input, .. } => self.source_premises(input, fetch),
            _ => Ok(Arc::default()),
        }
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

//! The one rule for presence guards of found rows (sql-generation.md §7.2):
//! `CASE WHEN w IS NOT NULL [AND …] THEN e ELSE c END` is `e` when every
//! guard term tests a witness of a row that may be missing (NULL exactly
//! where that row is missing) and `e` evaluates to `c` wherever any of those
//! rows is missing. The planner applies it to the expressions it lowers,
//! before keys decide the stages; the facts pass applies it to the final
//! relations. Each gives its own knowledge of rows through [`Rows`].
use super::*;

/// What one level knows about rows that a lookup or a left join may miss.
pub(in crate::sql) trait Rows {
    type Row: PartialEq;
    /// The row whose absence alone makes `tested` NULL.
    fn witness(&self, tested: &Sql) -> Option<Self::Row>;
    /// Whether `value` is NULL wherever `row` is missing.
    fn null_without(&self, value: &Sql, row: &Self::Row) -> bool;
}

/// A value that is known where a row is missing.
#[derive(PartialEq)]
enum Known {
    Null,
    Bool(bool),
}

/// The value of `value` on every row where `row` is missing, if known.
fn when_missing<R: Rows>(value: &Sql, row: &R::Row, rows: &R) -> Option<Known> {
    if rows.null_without(value, row) {
        return Some(Known::Null);
    }
    match value.0.as_ref() {
        Expression::Value(ValueOp::IsNull(negated), parts)
        | Expression::Native(NativeOp::IsNull { negated, .. }, parts) => {
            rows.null_without(&parts[0], row).then_some(Known::Bool(!*negated))
        }
        Expression::Native(NativeOp::Predicates { and, .. }, terms) => {
            // `x OR TRUE` is TRUE and `x AND FALSE` is FALSE, NULL or not.
            let decisive = Known::Bool(!*and);
            terms
                .iter()
                .any(|term| when_missing(term, row, rows).as_ref() == Some(&decisive))
                .then_some(decisive)
        }
        _ => None,
    }
}

/// The constant a CASE gives when its guard fails.
fn known(fallback: Option<&Sql>) -> Option<Known> {
    match fallback {
        None => Some(Known::Null),
        Some(value) if value.is_literal_null() => Some(Known::Null),
        Some(value) => value.constant_bool().map(Known::Bool),
    }
}

/// Remove guards that only restate where the given rows are missing.
/// All expressions of the select have the same witnesses.
pub(in crate::sql) fn without_presence_guards<R: Rows>(rows: &R) -> impl FnMut(&mut Sql) + '_ {
    Sql::rewriter(move |_, node| {
        let (test, then, fallback) = match node.0.as_ref() {
            Expression::Value(ValueOp::Case, parts) => match parts.as_slice() {
                [test, then, fallback] => (test, then, Some(fallback)),
                _ => return None,
            },
            Expression::Native(NativeOp::Case { simple: false, fallback }, parts) => {
                match (parts.as_slice(), fallback) {
                    ([test, then], false) => (test, then, None),
                    ([test, then, otherwise], true) => (test, then, Some(otherwise)),
                    _ => return None,
                }
            }
            _ => return None,
        };
        let otherwise = known(fallback)?;
        let terms = match test.0.as_ref() {
            Expression::Native(NativeOp::Predicates { and: true, .. }, terms) => terms.clone(),
            _ => vec![test.clone()],
        };
        let mut witnessed = Vec::new();
        for term in &terms {
            let tested = match term.0.as_ref() {
                Expression::Value(ValueOp::IsNull(true), parts)
                | Expression::Native(NativeOp::IsNull { negated: true, .. }, parts) => &parts[0],
                _ => return None,
            };
            witnessed.push(rows.witness(tested)?);
        }
        let redundant = !then.may_raise()
            && then.physical() == node.physical()
            && witnessed
                .iter()
                .all(|row| when_missing(then, row, rows).as_ref() == Some(&otherwise));
        redundant.then(|| then.clone())
    })
}

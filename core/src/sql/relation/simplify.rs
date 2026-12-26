//! Remove scalar work that the physical types and literals already decide
//! (sql-generation.md §7, «Упрощение»). Every rule keeps the SQL value of
//! the expression, or only its truth where the reader is a predicate, and
//! never evaluates a fallible operand where the original did not.
use super::*;

/// Where a value is read. A predicate reader (WHERE, a CASE test, an
/// operand of AND/OR under such a reader) does not distinguish NULL from
/// FALSE, so `COALESCE(p, FALSE)` and `p` are the same test there.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Reader {
    Value,
    Truth,
}

pub(super) struct Simplifier {
    memo: HashMap<(SqlId, Reader), Sql>,
    literal_cases: HashMap<SqlId, CaseIndex>,
}

impl Default for Simplifier {
    fn default() -> Self {
        Self {
            memo: HashMap::new(),
            literal_cases: HashMap::new(),
        }
    }
}

/// A value that cannot be NULL. A column of a physical table read before
/// its row condition carries the nullable physical type.
fn nonnull(value: &Sql) -> bool {
    !value.nullable()
}

#[derive(Default)]
struct CaseIndex {
    inverse: std::cell::OnceCell<Option<LiteralCase>>,
    tail: std::cell::OnceCell<Option<CaseTail>>,
}

// A multi-arm comparison can collapse if all later outcomes coincide.
// Keep the first arm separate: it may be the only exception.
#[derive(Default)]
struct CaseTail {
    values: BTreeSet<Literal>,
    has_null: bool,
    nullable_test: bool,
    any_test: std::cell::OnceCell<Sql>,
}

impl CaseTail {
    fn index(parts: &[Sql]) -> Option<Self> {
        let mut tail = Self::default();
        for (i, pair) in parts.chunks_exact(2).enumerate() {
            tail.nullable_test |= pair[0].nullable();
            if i == 0 {
                continue;
            }
            if pair[1].is_literal_null() {
                tail.has_null = true;
            } else {
                tail.values.insert(pair[1].constant()?.clone());
            }
        }
        Some(tail)
    }

    fn uniform(&self, op: Operator, key: &Literal, reader: Reader, cmp: impl Fn(&Sql) -> Sql) -> Option<Sql> {
        let Some(lo) = self.values.first() else { return Some(cmp(&Sql::null())) };
        let hi = self.values.last()?;
        let yes = cmp(&Sql::literal(lo.clone())).constant_bool()?;
        if cmp(&Sql::literal(hi.clone())).constant_bool()? != yes
            || self.has_null && (reader == Reader::Value || yes)
            || matches!(op, Operator::Equal | Operator::NotEqual) && lo != hi && self.values.contains(key)
        {
            return None;
        }
        Some(Sql::bool(yes))
    }
}

enum LiteralCase {
    // All tests are mutually exclusive equalities on the same input.
    Direct(PhysicalType, HashMap<Literal, Vec<usize>>),
    // Each result stores its first arm, last arm and frequency.
    Ordered(PhysicalType, HashMap<Literal, (usize, usize, usize)>),
    // All selected arms evaluate one shared expression.
    Shared(Sql),
}

fn equality_key(test: &Sql) -> Option<(&Sql, &Sql)> {
    let Expression::Native(NativeOp::Binary {
        op: Binary::Operator(Operator::Equal), ..
    }, args) = test.0.as_ref() else { return None };
    let (value, key) = match (args[0].constant(), args[1].constant()) {
        (None, Some(_)) => (&args[0], &args[1]),
        (Some(_), None) => (&args[1], &args[0]),
        _ => return None,
    };
    let literal = key.constant()?;
    (literal.exact() && value.physical() == literal.physical()).then_some((value, key))
}

// Never flatten a child's OR into each new reader.
fn any_arm(parts: &[Sql], start: usize, end: usize) -> Sql {
    if end == start + 1 {
        return parts[2 * start].clone();
    }
    Sql::native(NativeOp::Predicates { and: false, wrapped: true },
        (start..end).map(|i| grouped(parts[2 * i].clone())))
}

impl LiteralCase {
    fn index(parts: &[Sql]) -> Option<Self> {
        let n = parts.len() / 2;
        let first = parts.get(1)?;
        if first.constant().is_none() {
            return parts.chunks_exact(2).all(|p| &p[1] == first)
                .then(|| Self::Shared(any_arm(parts, 0, n)));
        }
        let kind = first.constant()?.physical();
        let mut positions = HashMap::new();
        let mut subject = None;
        let mut keys = HashSet::new();
        let mut direct = true;
        for (i, pair) in parts.chunks_exact(2).enumerate() {
            if pair[1].is_literal_null() {
                direct = false;
                continue;
            }
            let result = pair[1].constant()?;
            if !result.exact() || result.physical() != kind { return None; }
            positions.entry(result.clone()).or_insert_with(Vec::new).push(i);
            if direct {
                if let Some((value, key)) = equality_key(&pair[0]) {
                    direct = *subject.get_or_insert(value.1) == value.1;
                    if direct && !keys.insert(key.constant()?) { return None; }
                } else {
                    direct = false;
                }
            }
        }
        if direct {
            Some(Self::Direct(kind, positions))
        } else {
            let runs = positions.into_iter().map(|(key, arms)| {
                (key, (arms[0], arms[arms.len() - 1], arms.len()))
            }).collect();
            Some(Self::Ordered(kind, runs))
        }
    }
}

impl Simplifier {
    fn literal_test(&mut self, value: &Sql, literal: &Sql) -> Result<Option<Sql>> {
        self.literal_membership(value, std::slice::from_ref(literal))
    }

    fn literal_membership(&mut self, value: &Sql, literals: &[Sql]) -> Result<Option<Sql>> {
        let Expression::Native(NativeOp::Case { simple: false, fallback }, parts) = value.0.as_ref()
            else { return Ok(None) };
        if value.may_raise() || literals.is_empty() { return Ok(None); }
        crate::interrupt::planning_charge(literals.len())?;
        let Some(keys) = literals.iter().map(Sql::constant).collect::<Option<Vec<_>>>() else {
            return Ok(None);
        };
        let kind = keys[0].physical();
        if keys.iter().any(|k| !k.exact() || k.physical() != kind) { return Ok(None); }
        if *fallback {
            let other = parts.last().expect("CASE fallback");
            if !other.is_literal_null() {
                let Some(literal) = other.constant() else { return Ok(None) };
                if keys.iter().any(|k| k.sql_equal(literal) != Some(false)) { return Ok(None); }
            }
        }
        let inverse = &self.literal_cases.entry(value.1).or_default().inverse;
        if inverse.get().is_none() {
            crate::interrupt::planning_charge(1 + parts.len())?;
        }
        let Some(index) = inverse.get_or_init(|| LiteralCase::index(parts)) else { return Ok(None) };
        let mut seen = HashSet::new();
        let wanted = keys.into_iter().filter(|k| seen.insert(*k));
        match index {
            LiteralCase::Direct(carrier, tests) if kind == *carrier => {
                let mut positions = Vec::new();
                for group in wanted.filter_map(|k| tests.get(k)) {
                    crate::interrupt::planning_charge(group.len())?;
                    positions.extend_from_slice(group);
                }
                let mut hits = positions.into_iter();
                let Some(first) = hits.next() else { return Ok(Some(Sql::bool(false))) };
                let test = &parts[2 * first];
                let Some(second) = hits.next() else { return Ok(Some(test.clone())) };
                let (subject, key) = equality_key(test).expect("indexed equality");
                let rest = std::iter::once(second).chain(hits)
                    .map(|i| equality_key(&parts[2 * i]).expect("indexed equality").1.clone());
                Ok(Some(Sql::in_list(grouped(subject.clone()), std::iter::once(key.clone()).chain(rest), true)))
            }
            LiteralCase::Ordered(carrier, positions) if kind == *carrier => {
                let (mut lo, mut hi, mut count) = (usize::MAX, 0, 0);
                for (first, last, n) in wanted.filter_map(|k| positions.get(k).copied()) {
                    lo = lo.min(first);
                    hi = hi.max(last);
                    count += n;
                }
                if count == 0 { return Ok(Some(Sql::bool(false))); }
                // A single contiguous run needs one prefix exclusion.
                // Disconnected runs can repeat the entire prefix.
                if count != hi + 1 - lo { return Ok(None); }
                crate::interrupt::planning_charge(hi + 1)?;
                let hit = any_arm(parts, lo, hi + 1);
                if lo == 0 { return Ok(Some(hit)); }
                let earlier = Sql::native(NativeOp::Coalesce, [any_arm(parts, 0, lo), Sql::bool(false)]);
                Ok(Some(Sql::native(NativeOp::Predicates { and: true, wrapped: true },
                    [negate(earlier, true), grouped(hit)])))
            }
            LiteralCase::Shared(test) if parts[1].physical() == kind => {
                let result = grouped(parts[1].clone());
                let member = match literals {
                    [literal] => compare(Operator::Equal, result, literal.clone(), true),
                    _ => Sql::in_list(result, literals.iter().cloned(), true),
                };
                Ok(Some(Sql::native(NativeOp::Predicates { and: true, wrapped: true },
                    [grouped(test.clone()), member])))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn query(&mut self, query: &Query) -> Result<Query> {
        query.try_rewrite_selects(&mut |mut select| {
            // Relations whose missing row a WHERE conjunct rejects.
            let mut rejected = HashSet::new();
            for item in &mut select.projection {
                *item = self.value(item)?;
            }
            // Constant columns no longer grouped are read as their literal.
            let mut dropped = Vec::new();
            for clause in &mut select.clauses {
                match clause {
                    Clause::Where(parts) => {
                        let terms = parts
                            .iter()
                            .map(|part| self.simplify(part, Reader::Truth))
                            .collect::<Result<Vec<_>>>()?;
                        *parts = junction_terms(true, terms)?;
                        rejected.extend(parts.iter().flat_map(null_rejected));
                        if parts.iter().all(|part| part.constant_bool() == Some(true)) {
                            parts.clear();
                        }
                    }
                    Clause::Group(parts) => {
                        for part in parts.iter_mut() {
                            *part = self.value(part)?;
                        }
                        // A literal key, or a column known to hold one
                        // literal on every row, splits no group while another
                        // key remains (alone it still makes an empty input
                        // give no row).
                        let constant = |part: &Sql| {
                            part.constant().is_some() || (part.known_literal().is_some() && !part.nullable())
                        };
                        if parts.iter().any(|part| !constant(part)) {
                            dropped.extend(parts.iter().filter(|part| constant(part) && part.constant().is_none()).cloned());
                            parts.retain(|part| !constant(part));
                        }
                    }
                    Clause::Order(parts) | Clause::GroupingSets { keys: parts, .. } => {
                        for part in parts {
                            *part = self.value(part)?;
                        }
                    }
                    Clause::Limit(_) => {}
                }
            }
            if !dropped.is_empty() {
                let literals = dropped.iter()
                    .filter_map(|part| Some((part.as_column()?.clone(), (**part.known_literal()?).clone())))
                    .collect::<Vec<_>>();
                select.projection.iter_mut().for_each(Sql::column_mapper(|column| {
                    literals.iter().find(|(known, _)| known == column).map(|(_, literal)| Sql::literal(literal.clone()))
                }));
            }
            select
                .clauses
                .retain(|clause| !matches!(clause, Clause::Where(parts) if parts.is_empty()));
            let mut failure = Ok(());
            for join in &mut select.joins {
                join.expressions_mut(&mut |probe| match self.value(probe) {
                    Ok(value) => *probe = value,
                    Err(error) => failure = Err(error),
                });
            }
            failure?;
            // A left join whose missing row WHERE rejects keeps only matched
            // rows: it is an inner join.
            for join in &mut select.joins {
                if let JoinClause::Equal { target, inner, .. } = join {
                    if target.alias.as_ref().is_some_and(|alias| rejected.contains(alias)) {
                        *inner = true;
                    }
                }
            }
            Ok(select.query())
        })
    }

    fn value(&mut self, value: &Sql) -> Result<Sql> {
        self.simplify(value, Reader::Value)
    }

    fn simplify(&mut self, value: &Sql, reader: Reader) -> Result<Sql> {
        if let Some(known) = self.memo.get(&(value.1, reader)) {
            return Ok(known.clone());
        }
        crate::interrupt::planning_charge(1)?;
        let result = match value.0.as_ref() {
            Expression::Alias { name, value } => self.simplify(value, reader)?.aliased(name),
            Expression::GroupAggregate(value) => self.value(value)?.group_aggregate(),
            Expression::Value(op, parts) => Sql::value(
                *op,
                parts
                    .iter()
                    .map(|part| self.value(part))
                    .collect::<Result<Vec<_>>>()?,
            ),
            Expression::Native(op, parts) => self.native(*op, parts, reader)?,
            _ => value.clone(),
        };
        // A rewrite never changes the physical carrier of a column. A
        // replacement may be an operator where its reader expects one
        // printed operand.
        let result = if result.physical() != value.physical() {
            value.clone()
        } else if result != *value {
            grouped(result)
        } else {
            result
        };
        self.memo
            .insert((value.1, reader), result.clone());
        Ok(result)
    }

    fn native(&mut self, op: NativeOp, parts: &[Sql], reader: Reader) -> Result<Sql> {
        match op {
            NativeOp::Predicates { and, wrapped } => {
                let terms = parts
                    .iter()
                    .map(|part| {
                        let term = self.simplify(part, reader)?;
                        // A test reads NULL as FALSE.
                        Ok(if reader == Reader::Truth && term.is_literal_null() {
                            Sql::bool(false)
                        } else {
                            term
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Sql::predicates(and, wrapped, junction_terms(and, terms)?))
            }
            NativeOp::Coalesce => {
                // A trailing FALSE turns NULL into FALSE: of the argument
                // before it only the truth is read, as the value too
                // (`COALESCE(p, FALSE)` is TRUE exactly where `p` is). In a
                // test the trailing FALSE itself is not needed.
                let truth = matches!(parts.split_last(), Some((last, rest))
                    if !rest.is_empty()
                        && last.constant_bool() == Some(false)
                        && rest.iter().all(|part| part.physical() == PhysicalType::Bool));
                let parts = match truth && reader == Reader::Truth {
                    true => &parts[..parts.len() - 1],
                    false => parts,
                };
                let tested = if truth { parts.len() - usize::from(reader == Reader::Value) } else { parts.len() };
                let mut values = Vec::new();
                for (index, part) in parts.iter().enumerate() {
                    let reader = if truth && index + 1 == tested { Reader::Truth } else { Reader::Value };
                    values.push(self.simplify(part, reader)?);
                }
                Ok(coalesce(values))
            }
            NativeOp::Case { simple, fallback } => {
                let start = usize::from(simple);
                let end = parts.len() - usize::from(fallback);
                let base = simple.then(|| self.value(&parts[0])).transpose()?;
                let test = if simple { Reader::Value } else { Reader::Truth };
                let mut arms = Vec::new();
                for pair in parts[start..end].chunks_exact(2) {
                    arms.push((
                        self.simplify(&pair[0], test)?,
                        self.simplify(&pair[1], reader)?,
                    ));
                }
                let otherwise = fallback
                    .then(|| self.simplify(&parts[end], reader))
                    .transpose()?;
                Ok(case(base, arms, otherwise, reader))
            }
            NativeOp::IsNull { negated, wrapped } => {
                let operand = self.value(&parts[0])?;
                null_test(self, operand, negated, wrapped, reader)
            }
            NativeOp::Unary {
                op: Unary::Not,
                wrapped,
            } => {
                let operand = self.value(&parts[0])?;
                Ok(negate(operand, wrapped))
            }
            NativeOp::Binary {
                op: Binary::Operator(operator),
                wrapped,
            } => {
                let left = self.value(&parts[0])?;
                let right = self.value(&parts[1])?;
                if reader == Reader::Truth && operator == Operator::Equal {
                    let (value, literal) = match (left.constant(), right.constant()) {
                        (None, Some(_)) => (&left, &right),
                        (Some(_), None) => (&right, &left),
                        _ => (&left, &left),
                    };
                    if value != literal {
                        if let Some(preimage) = self.literal_test(value, literal)? {
                            if preimage.constant_bool().is_some() {
                                return Ok(preimage);
                            }
                            if let Some(other) = distribute(self, operator, &left, &right, reader)? {
                                if other != preimage {
                                    return smaller(preimage, other);
                                }
                            }
                            return Ok(preimage);
                        }
                        if let Some(decided) = membership(value, std::slice::from_ref(literal))? {
                            return Ok(decided);
                        }
                    }
                }
                if let Some(distributed) = distribute(self, operator, &left, &right, reader)? {
                    return Ok(distributed);
                }
                Ok(compare(operator, left, right, wrapped))
            }
            NativeOp::Binary { op: Binary::NullSafe, wrapped } => {
                // Two values that are never NULL are not distinct exactly
                // when they are equal.
                let left = self.value(&parts[0])?;
                let right = self.value(&parts[1])?;
                if let (Some(a), Some(b)) = (decided_literal(&left), decided_literal(&right)) {
                    if let Some(equal) = a.sql_equal(b) {
                        return Ok(Sql::bool(equal));
                    }
                }
                // NULL is distinct from every value that is never NULL.
                if (left.is_literal_null() && !right.nullable() && !right.may_raise())
                    || (right.is_literal_null() && !left.nullable() && !left.may_raise())
                {
                    return Ok(Sql::bool(false));
                }
                Ok(Sql::compare(Binary::NullSafe, left, right, wrapped))
            }
            NativeOp::In { wrapped } if reader == Reader::Truth => {
                let parts = parts.iter().map(|part| self.value(part)).collect::<Result<Vec<_>>>()?;
                if let Some(test) = self.literal_membership(&parts[0], &parts[1..])? {
                    return Ok(test);
                }
                if let Some(decided) = membership(&parts[0], &parts[1..])? {
                    return Ok(decided);
                }
                Ok(Sql::native(NativeOp::In { wrapped }, parts))
            }
            NativeOp::Call(call @ (Call::Upper | Call::Lower | Call::Contains)) => {
                let args = parts
                    .iter()
                    .map(|part| self.value(part))
                    .collect::<Result<Vec<_>>>()?;
                Ok(text_call(call, &args).unwrap_or_else(|| Sql::native(op, args)))
            }
            _ => Ok(Sql::native(
                op,
                parts
                    .iter()
                    .map(|part| self.value(part))
                    .collect::<Result<Vec<_>>>()?,
            )),
        }
    }
}

/// The relations one top-level WHERE conjunct rejects a NULL row of: a
/// presence test, or a comparison of columns read directly (a comparison
/// is never true on NULL, so it rejects both sides).
fn null_rejected(term: &Sql) -> Vec<String> {
    let column = |value: &Sql| value.as_column().map(|column| column.relation.clone());
    match term.0.as_ref() {
        Expression::Native(NativeOp::IsNull { negated: true, .. }, parts) => column(&parts[0]).into_iter().collect(),
        Expression::Native(NativeOp::Binary { op: Binary::Operator(operator), .. }, parts)
            if matches!(
                operator,
                Operator::Equal
                    | Operator::NotEqual
                    | Operator::Less
                    | Operator::LessEqual
                    | Operator::Greater
                    | Operator::GreaterEqual
            ) =>
        {
            parts.iter().filter_map(column).collect()
        }
        _ => Vec::new(),
    }
}

/// The value printed in parentheses when it is an infix or postfix operator.
fn grouped(value: Sql) -> Sql {
    let Expression::Native(op, parts) = value.0.as_ref() else {
        return value;
    };
    let op = match *op {
        NativeOp::Unary { op, wrapped: false } => NativeOp::Unary { op, wrapped: true },
        NativeOp::Binary { op, wrapped: false } => NativeOp::Binary { op, wrapped: true },
        NativeOp::Predicates {
            and,
            wrapped: false,
        } => NativeOp::Predicates { and, wrapped: true },
        NativeOp::In { wrapped: false } => NativeOp::In { wrapped: true },
        NativeOp::IsNull {
            negated,
            wrapped: false,
        } => NativeOp::IsNull {
            negated,
            wrapped: true,
        },
        _ => return value,
    };
    Sql::new(Expression::Native(op, parts.clone()))
}

/// The node without its own parentheses, to compare operands.
fn plain(value: &Sql) -> SqlId {
    let Expression::Native(op, parts) = value.0.as_ref() else {
        return value.1;
    };
    let op = match *op {
        NativeOp::Unary { op, wrapped: true } => NativeOp::Unary { op, wrapped: false },
        NativeOp::Binary { op, wrapped: true } => NativeOp::Binary { op, wrapped: false },
        NativeOp::Predicates { and, wrapped: true } => NativeOp::Predicates {
            and,
            wrapped: false,
        },
        NativeOp::In { wrapped: true } => NativeOp::In { wrapped: false },
        NativeOp::IsNull {
            negated,
            wrapped: true,
        } => NativeOp::IsNull {
            negated,
            wrapped: false,
        },
        _ => return value.1,
    };
    Sql::new(Expression::Native(op, parts.clone())).1
}

/// `AND` (or `OR`) of simplified terms. A term of the other connective
/// that contains a term of this list is absorbed (`(A OR B) AND A` is `A`
/// in three-valued logic), unless dropping it would skip an error. In `OR`,
/// equalities of one value with literals of one kind are one `IN` list.
fn junction_terms(and: bool, terms: Vec<Sql>) -> Result<Vec<Sql>> {
    let terms = Sql::predicate_terms(and, terms);
    let present = terms.iter().map(plain).collect::<HashSet<_>>();
    let mut terms = terms
        .into_iter()
        .filter(|term| match term.0.as_ref() {
            Expression::Native(NativeOp::Predicates { and: inner, .. }, parts) if *inner != and => {
                term.may_raise() || !parts.iter().any(|part| present.contains(&plain(part)))
            }
            // `x IN (a, b)` is `x = a OR x = b`.
            Expression::Native(NativeOp::In { .. }, parts) if and => {
                term.may_raise()
                    || !parts[1..].iter().any(|literal| {
                        [
                            Sql::binary(Operator::Equal, parts[0].clone(), literal.clone(), false),
                            Sql::binary(Operator::Equal, literal.clone(), parts[0].clone(), false),
                        ]
                        .iter()
                        .any(|equality| present.contains(&plain(equality)))
                    })
            }
            _ => true,
        })
        .collect::<Vec<_>>();
    if and {
        terms = without_excluded_literals(terms);
    } else {
        terms = in_lists(terms)?;
    }
    Ok(Sql::predicate_terms(and, terms))
}

/// `x = 'a' AND NOT (x = 'b')` → `x = 'a'` (and `NOT (x IN (...))` without
/// `'a'`): where the equality holds the negation is TRUE, and where it does
/// not the conjunction is not TRUE either way (FALSE or NULL alike). Only for
/// exactly compared literals of one kind (`Literal::exact`).
fn without_excluded_literals(terms: Vec<Sql>) -> Vec<Sql> {
    let equal = |term: &Sql| {
        let (subject, key) = equality_key(term)?;
        Some((plain(subject), key.constant()?.clone()))
    };
    let known = terms.iter().filter(|term| !term.may_raise()).filter_map(equal).collect::<Vec<_>>();
    if known.is_empty() {
        return terms;
    }
    let excluded = |term: &Sql| {
        let Expression::Native(NativeOp::Unary { op: Unary::Not, .. }, parts) = term.0.as_ref() else { return false };
        let negated = &parts[0];
        if negated.may_raise() {
            return false;
        }
        let (value, literals) = match negated.0.as_ref() {
            Expression::Native(NativeOp::In { .. }, parts) => {
                (plain(&parts[0]), parts[1..].iter().map(|part| part.constant().cloned()).collect::<Option<Vec<_>>>())
            }
            _ => match equal(negated) {
                Some((value, literal)) => (value, Some(vec![literal])),
                None => return false,
            },
        };
        let Some(literals) = literals else { return false };
        known.iter().any(|(subject, literal)| {
            *subject == value
                && literal.exact()
                && literals.iter().all(|other| other.exact() && other.physical() == literal.physical() && other != literal)
        })
    };
    terms.into_iter().filter(|term| !excluded(term)).collect()
}

/// `x = 'a' OR x = 'b'` → `x IN ('a', 'b')`: the same value under SQL
/// three-valued logic. An existing `IN` list joins its group, and
/// `COALESCE(x = 'a', FALSE) OR COALESCE(x = 'b', FALSE)` (membership that
/// reads NULL as FALSE) is `COALESCE(x IN ('a', 'b'), FALSE)`. Literals of
/// one exact kind only.
fn in_lists(terms: Vec<Sql>) -> Result<Vec<Sql>> {
    use std::collections::hash_map::Entry;

    /// The value, its literals and whether NULL reads as FALSE.
    fn members(term: &Sql) -> Option<(&Sql, &[Sql], bool)> {
        match term.0.as_ref() {
            Expression::Native(NativeOp::Coalesce, parts)
                if parts.len() == 2 && parts[1].constant_bool() == Some(false) =>
            {
                let (value, literals, false) = members(&parts[0])? else { return None };
                Some((value, literals, true))
            }
            Expression::Native(NativeOp::Binary { op: Binary::Operator(Operator::Equal), .. }, parts) => {
                let (value, literal) = match (parts[0].constant(), parts[1].constant()) {
                    (None, Some(_)) => (&parts[0], &parts[1]),
                    (Some(_), None) => (&parts[1], &parts[0]),
                    _ => return None,
                };
                (!value.may_raise()).then_some((value, std::slice::from_ref(literal), false))
            }
            Expression::Native(NativeOp::In { .. }, parts) if !parts[0].may_raise() => {
                Some((&parts[0], &parts[1..], false))
            }
            _ => None,
        }
    }
    struct Group {
        value: Sql,
        literals: Vec<Sql>,
        seen: HashSet<SqlId>,
    }

    crate::interrupt::planning_charge(terms.len())?;
    let mut groups = HashMap::new();
    let mut keys = Vec::with_capacity(terms.len());
    for term in &terms {
        let Some((value, literals, coalesced)) = members(term) else {
            keys.push(None);
            continue;
        };
        crate::interrupt::planning_charge(literals.len())?;
        let Some(first) = literals.first().and_then(Sql::constant) else {
            keys.push(None);
            continue;
        };
        let kind = std::mem::discriminant(first);
        if literals.iter().any(|v| v.constant().map(std::mem::discriminant) != Some(kind)) {
            keys.push(None);
            continue;
        }
        let key = (plain(value), kind, coalesced);
        match groups.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(Group {
                    value: value.clone(),
                    literals: literals.to_vec(),
                    seen: HashSet::new(),
                });
            }
            Entry::Occupied(mut slot) => {
                let Group { literals: ordered, seen, .. } = slot.get_mut();
                // Preserve repeats in the original list. Only newly added
                // literals are deduplicated, in order of first appearance.
                if seen.is_empty() {
                    seen.extend(ordered.iter().map(|lit| lit.1));
                }
                ordered.extend(literals.iter().filter(|lit| seen.insert(lit.1)).cloned());
            }
        }
        keys.push(Some(key));
    }
    let mut result = Vec::new();
    for (term, key) in terms.into_iter().zip(keys) {
        let Some(key) = key else {
            result.push(term);
            continue;
        };
        let Some(group) = groups.remove(&key) else { continue };
        if group.seen.is_empty() {
            result.push(term);
        } else {
            let list = Sql::in_list(group.value, group.literals, true);
            result.push(if key.2 {
                Sql::native(NativeOp::Coalesce, [list, Sql::bool(false)])
            } else {
                list
            });
        }
    }
    Ok(result)
}

fn both(left: &Sql, right: &Sql) -> Sql {
    Sql::predicates(true, true, [grouped(left.clone()), grouped(right.clone())])
}

/// A text function of ASCII literals, where case mapping is unambiguous.
fn text_call(call: Call, args: &[Sql]) -> Option<Sql> {
    let text = |value: &Sql| match value.constant() {
        Some(Literal::Text(text)) if text.is_ascii() => Some(text.clone()),
        _ => None,
    };
    match (call, args) {
        (Call::Upper, [value]) => Some(Sql::text(text(value)?.to_ascii_uppercase())),
        (Call::Lower, [value]) => Some(Sql::text(text(value)?.to_ascii_lowercase())),
        (Call::Contains, [haystack, needle]) => {
            Some(Sql::bool(text(haystack)?.contains(&text(needle)?)))
        }
        _ => None,
    }
}

fn coalesce(mut values: Vec<Sql>) -> Sql {
    values.retain(|value| !value.is_literal_null());
    // Arguments after the first one that cannot be NULL are never read.
    if let Some(index) = values.iter().position(|value| nonnull(value)) {
        values.truncate(index + 1);
    }
    match values.len() {
        0 => Sql::null(),
        1 => values.pop().unwrap(),
        _ => Sql::native(NativeOp::Coalesce, values),
    }
}

fn negate(operand: Sql, wrapped: bool) -> Sql {
    match operand.0.as_ref() {
        Expression::Native(NativeOp::IsNull { negated, wrapped }, parts) => Sql::native(
            NativeOp::IsNull {
                negated: !negated,
                wrapped: *wrapped,
            },
            parts.clone(),
        ),
        Expression::Native(NativeOp::Unary { op: Unary::Not, .. }, parts)
            if parts[0].physical() == PhysicalType::Bool =>
        {
            parts[0].clone()
        }
        _ => Sql::unary(Unary::Not, grouped(operand), wrapped),
    }
}

fn null_test(pass: &mut Simplifier, operand: Sql, negated: bool, wrapped: bool, reader: Reader) -> Result<Sql> {
    if operand.is_literal_null() {
        return Ok(Sql::bool(!negated));
    }
    if nonnull(&operand) && !operand.may_raise() {
        return Ok(Sql::bool(negated));
    }
    // `CASE WHEN p THEN x END IS NOT NULL` tests presence inside each arm.
    // A comparison that reads `x` directly is not TRUE when `x` is NULL.
    if let Expression::Native(
        NativeOp::Case {
            simple: false,
            fallback,
        },
        parts,
    ) = operand.0.as_ref()
    {
        let end = parts.len() - usize::from(*fallback);
        crate::interrupt::planning_charge(parts.len())?;
        let mut present = |when: Option<&Sql>, value: &Sql| -> Result<Sql> {
            // `negated` is the test IS NOT NULL.
            if value.is_literal_null() {
                Ok(Sql::bool(!negated))
            } else if !value.may_raise()
                && (nonnull(value) || when.is_some_and(|when| compares(when, value)))
            {
                Ok(Sql::bool(negated))
            } else {
                // Only the comparison above depends on this arm. Share the
                // remaining value test across all readers of the same tail.
                let test = NativeOp::IsNull { negated, wrapped: true };
                pass.value(&Sql::native(test, [grouped(value.clone())]))
            }
        };
        let arms = parts[..end]
            .chunks_exact(2)
            .map(|pair| Ok((pair[0].clone(), present(Some(&pair[0]), &pair[1])?)))
            .collect::<Result<Vec<_>>>()?;
        let otherwise = match parts.get(end) {
            Some(value) => present(None, value)?,
            None => Sql::bool(!negated),
        };
        return Ok(case(None, arms, Some(otherwise), reader));
    }
    Ok(Sql::native(NativeOp::IsNull { negated, wrapped }, [operand]))
}

/// Whether the test is a comparison with `value` as an operand: it is
/// NULL, never TRUE, when `value` is NULL.
fn compares(test: &Sql, value: &Sql) -> bool {
    match test.0.as_ref() {
        Expression::Native(
            NativeOp::Binary {
                op: Binary::Operator(operator),
                ..
            },
            parts,
        ) => {
            matches!(
                operator,
                Operator::Equal
                    | Operator::NotEqual
                    | Operator::Less
                    | Operator::LessEqual
                    | Operator::Greater
                    | Operator::GreaterEqual
            ) && parts.iter().any(|part| part == value)
        }
        Expression::Native(NativeOp::Predicates { and: true, .. }, parts) => {
            parts.iter().any(|part| compares(part, value))
        }
        _ => false,
    }
}

/// The literal a value is on every row: a literal itself, or a value that
/// is never NULL and is known to hold one literal (a column that a filter
/// of its rows or its type fixes).
fn decided_literal(value: &Sql) -> Option<&Literal> {
    value.constant().or_else(|| {
        value.known_literal().filter(|_| !value.nullable()).map(|literal| literal.as_ref())
    })
}

fn compare(operator: Operator, left: Sql, right: Sql, wrapped: bool) -> Sql {
    if let (Some(a), Some(b)) = (decided_literal(&left), decided_literal(&right)) {
        use std::cmp::Ordering;
        let decided = match operator {
            Operator::Equal => a.sql_equal(b),
            Operator::NotEqual => a.sql_equal(b).map(|equal| !equal),
            _ => a.sql_order(b).and_then(|order| match operator {
                Operator::Less => Some(order == Ordering::Less),
                Operator::LessEqual => Some(order != Ordering::Greater),
                Operator::Greater => Some(order == Ordering::Greater),
                Operator::GreaterEqual => Some(order != Ordering::Less),
                _ => None,
            }),
        };
        if let Some(decided) = decided {
            return Sql::bool(decided);
        }
    }
    Sql::binary(operator, left, right, wrapped)
}

/// Where only truth is read, `v IN S` (`v = k` is `S = {k}`) for literals `S`
/// of exactly compared kinds, when it reduces: a literal `v` is decided, a
/// NULL `v` is FALSE, the text of an integer is no text that does not parse
/// as a number.
/// CASE inverses are handled once by the simplification pass.
fn membership(value: &Sql, literals: &[Sql]) -> Result<Option<Sql>> {
    let Some(set) = literals.iter().map(Sql::constant).collect::<Option<Vec<_>>>() else {
        return Ok(None);
    };
    if set.iter().any(|literal| !literal.exact()) {
        return Ok(None);
    }
    // The remaining rules decide scalar inputs only.
    crate::interrupt::planning_charge(1)?;
    if value.is_literal_null() {
        return Ok(Some(Sql::bool(false)));
    }
    if let Some(literal) = value.constant() {
        if !literal.exact() {
            return Ok(None);
        }
        crate::interrupt::planning_charge(set.len())?;
        if set.iter().any(|key| key.physical() != literal.physical()) {
            return Ok(None);
        }
        return Ok(Some(Sql::bool(set.contains(&literal))));
    }
    let result = match value.0.as_ref() {
        Expression::Native(NativeOp::Cast(cast), parts)
            if cast.target() == PhysicalType::Text && parts[0].physical() == PhysicalType::Int && !value.may_raise() =>
        {
            crate::interrupt::planning_charge(set.len())?;
            let numeric = |literal: &&Literal| match literal {
                Literal::Text(text) => crate::sets::accepts(
                    crate::sets::Predicate::Text(crate::sets::TextParser::Number), None, Some(text),
                ),
                _ => true,
            };
            (!set.iter().any(numeric)).then(|| Sql::bool(false))
        }
        _ => None,
    };
    Ok(result)
}

/// The reduction when it is no larger than what it replaces.
fn smaller(reduced: Sql, original: Sql) -> Result<Sql> {
    fn weight(value: &Sql, sizes: &mut HashMap<SqlId, usize>) -> Result<usize> {
        if let Some(&size) = sizes.get(&value.1) {
            return Ok(size);
        }
        let parts = share::inputs(value);
        crate::interrupt::planning_charge(1 + parts.len())?;
        let mut size = usize::from(!matches!(
            value.0.as_ref(),
            Expression::Alias { .. } | Expression::GroupAggregate(_)
        ));
        for part in parts {
            size = size.saturating_add(weight(part, sizes)?);
        }
        sizes.insert(value.1, size);
        Ok(size)
    }
    let mut sizes = HashMap::new();
    let cost = weight(&reduced, &mut sizes)?;
    if cost != usize::MAX && cost <= weight(&original, &mut sizes)? {
        Ok(reduced)
    } else {
        Ok(original)
    }
}

/// `CASE WHEN c1 THEN 'a' WHEN c2 THEN 'b' ELSE e END = k` compares in each
/// arm: `CASE WHEN c1 THEN 'a' = k WHEN c2 THEN 'b' = k ELSE e = k END`, the
/// same value in three-valued logic with the same tests in the same order.
/// Literal arms are then decided; at most one arm stays a comparison, so the
/// text does not grow.
fn distribute(pass: &mut Simplifier, operator: Operator, left: &Sql, right: &Sql, reader: Reader) -> Result<Option<Sql>> {
    if !matches!(
        operator,
        Operator::Equal | Operator::NotEqual | Operator::Less | Operator::LessEqual | Operator::Greater | Operator::GreaterEqual
    ) {
        return Ok(None);
    }
    let (value, literal, flipped) = match (left.constant(), right.constant()) {
        (None, Some(_)) => (left, right, false),
        (Some(_), None) => (right, left, true),
        _ => return Ok(None),
    };
    let Expression::Native(NativeOp::Case { simple: false, fallback }, parts) = value.0.as_ref() else {
        return Ok(None);
    };
    if value.may_raise() || value.physical() != literal.physical() {
        return Ok(None);
    }
    let end = parts.len() - usize::from(*fallback);
    let compared = |result: &Sql| {
        if result.is_literal_null() {
            return if reader == Reader::Truth { Sql::bool(false) } else { Sql::null() };
        }
        let result = grouped(result.clone());
        let (a, b) = if flipped { (literal.clone(), result) } else { (result, literal.clone()) };
        compare(operator, a, b, true)
    };
    let first = compared(&parts[1]);
    let otherwise = parts.get(end).map(compared);
    if end > 2 {
        let index = &pass.literal_cases.entry(value.1).or_default().tail;
        if index.get().is_none() {
            crate::interrupt::planning_charge(1 + parts.len())?;
        }
        let Some(tail) = index.get_or_init(|| CaseTail::index(parts)) else { return Ok(None) };
        let Some(later) = tail.uniform(operator, literal.constant().unwrap(), reader, compared) else {
            return Ok(None);
        };
        let default = otherwise.clone().unwrap_or_else(|| compared(&Sql::null()));
        if later != default {
            if first.constant_bool() != Some(true) || later.constant_bool() != Some(true)
                || default.constant_bool() != Some(false)
                || reader == Reader::Value && tail.nullable_test
            {
                return Ok(None);
            }
            if tail.any_test.get().is_none() {
                crate::interrupt::planning_charge(end / 2)?;
            }
            return Ok(Some(tail.any_test.get_or_init(|| {
                Sql::predicates(false, true, parts[..end].chunks_exact(2).map(|p| grouped(p[0].clone())))
            }).clone()));
        }
    } else if parts[1].constant().is_none() && !parts[1].is_literal_null()
        && parts.get(end).is_some_and(|v| v.constant().is_none() && !v.is_literal_null())
    {
        return Ok(None);
    }
    let result = case(None, vec![(parts[0].clone(), first)], otherwise, reader);
    Ok((!matches!(result.0.as_ref(), Expression::Native(NativeOp::Case { .. }, _))).then_some(result))
}

/// A boolean CASE that is an ordinary predicate. `a AND b` and `a OR b`
/// may evaluate `b` on every row, so `b` must not fail; `a` must not be
/// NULL unless only the truth of the result is read.
fn case(
    base: Option<Sql>,
    arms: Vec<(Sql, Sql)>,
    fallback: Option<Sql>,
    reader: Reader,
) -> Sql {
    let mut arms = arms;
    let mut fallback = fallback;
    // Only the truth of a boolean CASE is read: a NULL result reads as FALSE.
    if reader == Reader::Truth
        && base.is_none()
        && arms.iter().map(|(_, then)| then).chain(fallback.iter()).any(|value| value.physical() == PhysicalType::Bool)
    {
        let falsy = |value: Sql| if value.is_literal_null() { Sql::bool(false) } else { value };
        arms = arms.into_iter().map(|(when, then)| (when, falsy(then))).collect();
        fallback = Some(fallback.map_or_else(|| Sql::bool(false), falsy));
    }
    // A simple CASE over literals selects its arm now.
    if let Some(subject) = base.as_ref().and_then(Sql::constant) {
        let mut chosen = None;
        let mut decided = true;
        // SQL compares literals of different kinds (1 and 1.0) by value;
        // decide only between literals of one exact kind.
        let exact = |literal: &Literal| literal.exact();
        for (when, then) in &arms {
            match when.constant() {
                Some(candidate)
                    if exact(subject) && std::mem::discriminant(candidate) == std::mem::discriminant(subject) =>
                {
                    if candidate == subject {
                        chosen = Some(then.clone());
                        break;
                    }
                }
                _ => {
                    decided = false;
                    break;
                }
            }
        }
        if decided {
            return chosen.or(fallback).unwrap_or_else(Sql::null);
        }
    }
    if base.is_none() {
        // `CASE WHEN x IS NOT NULL THEN x END` is `x`.
        if let ([(when, then)], true) =
            (arms.as_slice(), fallback.as_ref().is_none_or(Sql::is_literal_null))
        {
            if let Expression::Native(NativeOp::IsNull { negated: true, .. }, tested) = when.0.as_ref() {
                if plain(&tested[0]) == plain(then) && !then.may_raise() {
                    return then.clone();
                }
            }
        }
        // `CASE WHEN a THEN CASE WHEN c THEN x ELSE f END ELSE f END`
        // tests `a AND c` once.
        if let ([(outer, inner)], Some(otherwise)) = (arms.as_slice(), fallback.as_ref()) {
            if let Expression::Native(
                NativeOp::Case {
                    simple: false,
                    fallback: true,
                },
                parts,
            ) = inner.0.as_ref()
            {
                if let [test, value, nested] = parts.as_slice() {
                    if nested == otherwise && !test.may_raise() {
                        arms = vec![(both(outer, test), value.clone())];
                    }
                }
            }
        }
        if let ([(when, then)], Some(otherwise)) = (arms.as_slice(), fallback.as_ref()) {
            let boolean =
                then.physical() == PhysicalType::Bool && otherwise.physical() == PhysicalType::Bool;
            let known = nonnull(when) || reader == Reader::Truth;
            if boolean && known {
                match (then.constant_bool(), otherwise.constant_bool()) {
                    (_, Some(false)) if !then.may_raise() => {
                        return both(when, then);
                    }
                    (Some(true), _) if !otherwise.may_raise() => {
                        return Sql::predicates(
                            false,
                            true,
                            [grouped(when.clone()), grouped(otherwise.clone())],
                        );
                    }
                    (Some(false), _) if !otherwise.may_raise() && nonnull(when) => {
                        return both(&negate(when.clone(), true), otherwise);
                    }
                    _ => {}
                }
            }
        }
        // `CASE WHEN a THEN TRUE WHEN b THEN TRUE ELSE FALSE END` is `a OR b`
        // when the later tests cannot fail.
        if arms.len() > 1
            && fallback.as_ref().and_then(Sql::constant_bool) == Some(false)
            && arms.iter().all(|(when, then)| {
                then.constant_bool() == Some(true)
                    && (reader == Reader::Truth || nonnull(when))
            })
            && arms[1..].iter().all(|(when, _)| !when.may_raise())
        {
            return Sql::predicates(
                false,
                true,
                arms.iter().map(|(when, _)| grouped(when.clone())),
            );
        }
        // `CASE WHEN a OR b THEN CASE WHEN a THEN x WHEN b THEN y END END`:
        // the inner CASE is already NULL wherever the guard does not hold.
        if let ([(guard, inner)], true) = (
            arms.as_slice(),
            fallback.as_ref().is_none_or(Sql::is_literal_null),
        ) {
            if let Expression::Native(
                NativeOp::Case {
                    simple: false,
                    fallback: inner_fallback,
                },
                parts,
            ) = inner.0.as_ref()
            {
                let end = parts.len() - usize::from(*inner_fallback);
                let tests = parts[..end]
                    .iter()
                    .step_by(2)
                    .map(plain)
                    .collect::<HashSet<_>>();
                let alternatives = match guard.0.as_ref() {
                    Expression::Native(NativeOp::Predicates { and: false, .. }, terms) => {
                        terms.iter().map(plain).collect()
                    }
                    _ => HashSet::from([plain(guard)]),
                };
                if parts[end..].iter().all(Sql::is_literal_null) && tests == alternatives {
                    return inner.clone();
                }
            }
        }
        // The last arm whose result equals the fallback can be dropped.
        while let (Some((when, then)), Some(otherwise)) = (arms.last(), fallback.as_ref()) {
            if then == otherwise && !when.may_raise() && arms.len() > 1 {
                arms.pop();
            } else {
                break;
            }
        }
    }
    // A typed NULL fallback is only a type, and an arm of the same carrier
    // already gives it: `CASE` without `ELSE` is NULL of that type. Only for
    // carriers whose every value prints with the one SQL type of the cast; a
    // decimal literal arm is a fixed-point number, not DECFLOAT, and an
    // integer or text arm gives its own precision or length.
    let one_sql_type = |physical| {
        matches!(
            physical,
            PhysicalType::Bool | PhysicalType::Date
        )
    };
    let fallback = match fallback {
        Some(otherwise)
            if matches!(otherwise.0.as_ref(), Expression::Value(ValueOp::TypedNull(_), _))
                && one_sql_type(otherwise.physical())
                && arms.iter().any(|(_, then)| {
                    then.physical() == otherwise.physical() && !then.is_literal_null()
                }) =>
        {
            None
        }
        other => other,
    };
    Sql::native_case(base, arms, fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simplified(value: Sql, filter: bool) -> Sql {
        let mut select = Select::new(vec![value.clone().aliased("out")]);
        select.from = Some(From::aliased(RelationRef::Table("input".into()), "t"));
        if filter {
            select.clauses.push(Clause::Where(vec![value]));
        }
        let query = Simplifier::default().query(&select.query()).unwrap();
        let Node::Select(select) = query.0.as_ref() else {
            unreachable!()
        };
        match (filter, select.clauses.first()) {
            (true, Some(Clause::Where(terms))) => Sql::predicates(true, false, terms.clone()),
            (true, _) => Sql::bool(true),
            (false, _) => match select.projection[0].0.as_ref() {
                Expression::Alias { value, .. } => value.clone(),
                _ => unreachable!(),
            },
        }
    }

    #[test]
    fn case_operands_keep_their_precedence_when_printed() {
        let flag = Sql::column("t", "flag", PhysicalType::Bool, true);
        let either = Sql::predicates(false, false,
            ["p", "q"].map(|name| Sql::column("t", name, PhysicalType::Bool, true)));
        let value = Sql::native_case(None, [(flag, either.clone())], None);
        let mut pass = Simplifier::default();
        let eq = Sql::binary(Operator::Equal, value.clone(), Sql::bool(false), false);
        let sql = pass.simplify(&eq, Reader::Truth).unwrap().to_string();
        assert!(sql.contains(r#"("t"."p" OR "t"."q") = FALSE"#), "{sql}");
        let sql = distribute(&mut pass, Operator::Equal, &Sql::bool(false), &value, Reader::Truth)
            .unwrap().unwrap().to_string();
        assert!(sql.contains(r#"FALSE = ("t"."p" OR "t"."q")"#), "{sql}");
        let keys = [Sql::bool(true), Sql::bool(false)];
        let sql = pass.literal_membership(&value, &keys).unwrap().unwrap().to_string();
        assert!(sql.contains(r#"("t"."p" OR "t"."q") IN ("#), "{sql}");
        let arms = keys.map(|key| (Sql::binary(Operator::Equal, either.clone(), key, false), Sql::int(1)));
        let direct = Sql::native_case(None, arms, None);
        let sql = pass.literal_test(&direct, &Sql::int(1)).unwrap().unwrap().to_string();
        assert!(sql.contains(r#"("t"."p" OR "t"."q") IN ("#), "{sql}");
    }

    fn report_work(sizes: &[i32], run: impl Fn(i32)) {
        for &size in sizes {
            let (_, work) = crate::interrupt::measured_plan(|| run(size));
            eprintln!("SQL simplification size={size}, steps={work}");
        }
    }

    #[test]
    fn wide_order_comparisons_share_the_tail_and_preserve_nulls() {
        report_work(&[100, 200], |width| {
            let arms = (0..width).map(|i| {
                (Sql::column("t", &format!("p{i}"), PhysicalType::Bool, true), Sql::int(i))
            });
            let value = Sql::native_case(None, arms, None);
            let mut pass = Simplifier::default();
            for i in width..2 * width {
                let folded = distribute(&mut pass, Operator::Less, &value, &Sql::int(i), Reader::Truth).unwrap();
                assert!(matches!(folded.as_ref().map(|s| s.0.as_ref()), Some(Expression::Native(NativeOp::Predicates { and: false, .. }, _))));
            }
            assert!(pass.literal_cases[&value.1].tail.get().is_some());
            assert!(distribute(&mut pass, Operator::Less, &value, &Sql::int(300), Reader::Value).unwrap().is_none());
            assert!(distribute(&mut pass, Operator::Equal, &value, &Sql::int(width / 2), Reader::Truth).unwrap().is_none());
            assert!(distribute(&mut pass, Operator::Greater, &Sql::int(width / 2), &value, Reader::Truth).unwrap().is_none());
        });
    }

    #[test]
    fn wide_literal_case_answers_all_equality_readers_in_one_pass() {
        let code = Sql::column("t", "code", PhysicalType::Int, true);
        let test = |i: i32| Sql::binary(Operator::Equal, code.clone(), Sql::int(i), false);
        let arms = (0..200).map(|i| (test(i), Sql::int(i + 10))).collect::<Vec<_>>();
        report_work(&[100, 200], |width| {
            let value = Sql::native_case(None, arms[..width as usize].to_vec(), None);
            let mut pass = Simplifier::default();
            for i in 0..width {
                let found = pass.literal_test(&value, &Sql::int(i + 10)).unwrap().unwrap();
                assert_eq!(found, arms[i as usize].0);
            }
            assert!(pass.literal_cases[&value.1].inverse.get().is_some());
            assert_eq!(pass.literal_test(&value, &Sql::int(0)).unwrap(), Some(Sql::bool(false)));
            assert!(pass.literal_test(&value, &Sql::text("10")).unwrap().is_none());
        });
        let mut pass = Simplifier::default();
        let default = Sql::native_case(None, arms.clone(), Some(Sql::int(99)));
        assert!(pass.literal_test(&default, &Sql::int(99)).unwrap().is_none());
        let mut repeated = arms;
        repeated[1].0 = repeated[0].0.clone();
        let repeated = Sql::native_case(None, repeated, None);
        assert!(pass.literal_test(&repeated, &Sql::int(11)).unwrap().is_none());
        assert!(membership(&repeated, &[Sql::int(11)]).unwrap().is_none());
    }

    #[test]
    fn repeated_outputs_keep_one_inverse_instead_of_distributed_equalities() {
        let code = Sql::column("t", "code", PhysicalType::Int, true);
        let arms = (0..100).map(|i| (
            Sql::binary(Operator::Equal, code.clone(), Sql::int(i), false),
            Sql::text("hit"),
        ));
        let value = Sql::native_case(None, arms, None);
        let probe = Sql::binary(Operator::Equal, value, Sql::text("hit"), false);
        let hit = Simplifier::default().simplify(&probe, Reader::Truth).unwrap();
        assert_eq!(hit, Sql::in_list(code, (0..100).map(Sql::int), true));
    }

    #[test]
    fn ordered_case_uses_one_nullable_prefix_for_a_matching_run() {
        let arms = (0..100).map(|i| (
            Sql::column("t", &format!("c{i}"), PhysicalType::Bool, true),
            Sql::int(i),
        )).collect::<Vec<_>>();
        let value = Sql::native_case(None, arms.clone(), None);
        let mut pass = Simplifier::default();
        let found = pass.literal_membership(&value, &[Sql::int(80), Sql::int(81), Sql::int(80)])
            .unwrap().unwrap();
        assert!(found.contains(|node| matches!(node, Expression::Native(NativeOp::Coalesce, _))));
        assert!(pass.literal_membership(&value, &[Sql::int(2), Sql::int(80)]).unwrap().is_none());
        assert_eq!(pass.literal_test(&value, &Sql::int(0)).unwrap(), Some(arms[0].0.clone()));
    }

    #[test]
    fn wide_case_inverse_is_only_a_truth_proof() {
        let code = Sql::column("t", "code", PhysicalType::Int, true);
        let mut arms = (0..=32i32)
            .map(|i| (Sql::binary(Operator::Equal, code.clone(), Sql::int(i), false), Sql::int(i)))
            .collect::<Vec<_>>();
        let value = Sql::native_case(None, arms.clone(), None);
        let miss = Sql::binary(Operator::Equal, value, Sql::int(-1), false);
        let mut pass = Simplifier::default();
        assert_eq!(pass.simplify(&miss, Reader::Truth).unwrap(), Sql::bool(false));
        assert_eq!(pass.value(&miss).unwrap(), miss);

        arms[1].1 = arms[0].1.clone();
        let ambiguous = Sql::native_case(None, arms, None);
        let probe = Sql::binary(Operator::Equal, Sql::int(0), ambiguous, false);
        let hit = pass.simplify(&probe, Reader::Truth).unwrap();
        assert_eq!(hit, Sql::in_list(code.clone(), [Sql::int(0), Sql::int(1)], true));
        assert_eq!(pass.value(&probe).unwrap(), probe);
    }

    #[test]
    fn a_case_comparison_proves_presence_only_in_its_own_arm() {
        let x = Sql::column("t", "x", PhysicalType::Int, true);
        let equal = Sql::binary(Operator::Equal, x.clone(), Sql::int(1), false);
        let other = Sql::column("t", "p", PhysicalType::Bool, true);
        let value = Sql::native_case(None, [(equal.clone(), x.clone()), (other.clone(), x.clone())], None);
        let mut pass = Simplifier::default();
        for negated in [true, false] {
            let test = |value, wrapped| Sql::native(NativeOp::IsNull { negated, wrapped }, [value]);
            let expected = Sql::native_case(
                None,
                [(equal.clone(), Sql::bool(negated)), (other.clone(), test(x.clone(), true))],
                Some(Sql::bool(!negated)),
            );
            assert_eq!(pass.value(&test(value.clone(), false)).unwrap(), expected);
        }
    }

    #[test]
    fn shared_case_null_checks_follow_the_graph() {
        use crate::interrupt::{WorkCounters, WorkKind};

        let requests = [4, 8, 12].map(|depth| {
            let mut value = Sql::column("t", "x", PhysicalType::Int, true);
            for i in 0..depth {
                let test = |prefix| Sql::column("t", &format!("{prefix}{i}"), PhysicalType::Bool, true);
                value = Sql::native_case(None, [(test("p"), value.clone()), (test("q"), value)], None);
            }
            let probe = present(&value);
            let counters = WorkCounters::default();
            let _guard = counters.enter();
            let mut pass = Simplifier::default();
            let result = pass.value(&probe).unwrap();
            assert!(is_case(&result));
            let cold = counters.count(WorkKind::SqlInternRequests);
            assert_eq!(pass.value(&probe).unwrap(), result);
            assert_eq!(counters.count(WorkKind::SqlInternRequests), cold);
            let mut select = Select::new(vec![result.aliased("out")]);
            select.from = Some(From::aliased(RelationRef::Table("input".into()), "t"));
            let (mut ctes, query) = share::share_physical_expressions(Vec::new(), select.query()).unwrap();
            ctes.reverse();
            let sql = printer::print_query(&ctes, &query).unwrap();
            (cold, counters.count(WorkKind::SqlPrintedNodes), sql.len())
        });
        eprintln!("depth 4/8/12 (intern requests, printed nodes, bytes) {requests:?}");
        // Check the emitted SQL size in nodes and bytes. Intern requests are
        // reported above, and repeating a simplification must hit the cache.
        assert!(requests[2].1 <= 4 * requests[0].1, "{requests:?}");
        assert!(requests[2].2 <= 4 * requests[0].2, "{requests:?}");
    }

    #[test]
    fn shared_case_membership_and_comparison_cost_follow_the_graph() {
        let a = Sql::column("t", "a", PhysicalType::Bool, true);
        let b = Sql::column("t", "b", PhysicalType::Bool, true);
        report_work(&[5, 10, 20, 40], |depth| {
            let mut shared = Sql::text("yes");
            for _ in 0..depth {
                shared = Sql::native_case(
                    None,
                    [(a.clone(), shared.clone()), (b.clone(), shared)],
                    Some(Sql::text("no")),
                );
            }
            let mut wide = Sql::column("t", "x", PhysicalType::Int, false);
            for _ in 0..2 * depth {
                wide = Sql::binary(Operator::Add, wide.clone(), wide, false);
            }
            assert!(Simplifier::default().literal_test(&shared, &Sql::text("yes")).unwrap().is_some());
            assert_eq!(smaller(wide, Sql::int(1)).unwrap(), Sql::int(1));
        });
    }

    fn is_case(value: &Sql) -> bool {
        matches!(
            value.0.as_ref(),
            Expression::Native(NativeOp::Case { .. }, _)
        )
    }

    #[test]
    fn an_equality_makes_the_negation_of_another_literal_redundant() {
        let kind = Sql::column("t", "kind", PhysicalType::Text, true);
        let is = |text: &str| Sql::binary(Operator::Equal, kind.clone(), Sql::text(text), false);
        let not = |value: Sql| Sql::unary(Unary::Not, value, false);
        let kept = simplified(Sql::predicates(true, false, [not(is("market")), is("fast")]), true);
        assert_eq!(Sql::predicate_terms(true, vec![kept]).len(), 1);
        // The same literal is a contradiction, not a redundancy: both stay.
        let same = simplified(Sql::predicates(true, false, [not(is("fast")), is("fast")]), true);
        assert_eq!(Sql::predicate_terms(true, vec![same]).len(), 2);
    }

    #[test]
    fn a_null_result_reads_as_false_only_where_truth_is_read() {
        let flag = Sql::column("t", "flag", PhysicalType::Bool, true);
        let present = Sql::native(NativeOp::IsNull { negated: true, wrapped: false }, [flag]);
        let value = Sql::native_case(None, [(present, Sql::bool(true))], None);
        assert!(!is_case(&simplified(value.clone(), true)));
        assert!(is_case(&simplified(value, false)));
    }

    #[test]
    fn a_comparison_rejects_a_missing_row_on_either_side() {
        let mut select = Select::new(vec![Sql::column("l", "v", PhysicalType::Int, true).aliased("out")]);
        select.from = Some(From::aliased(RelationRef::Cte("left".into()), "l"));
        select.joins.push(JoinClause::Equal {
            target: From::aliased(RelationRef::Cte("right".into()), "r"),
            keys: vec![JoinKey { probe: Sql::column("l", "k", PhysicalType::Int, true), column: "k".into(), null_safe: false }],
            inner: false,
        });
        let compared = Sql::binary(
            Operator::Equal,
            Sql::column("l", "v", PhysicalType::Int, true),
            Sql::column("r", "v", PhysicalType::Int, true),
            false,
        );
        select.clauses.push(Clause::Where(vec![compared]));
        let query = Simplifier::default().query(&select.query()).unwrap();
        let Node::Select(select) = query.0.as_ref() else { unreachable!() };
        assert!(matches!(select.joins[0], JoinClause::Equal { inner: true, .. }));
    }

    #[test]
    fn a_literal_grouping_key_goes_while_another_remains() {
        let grouped = |keys: Vec<Sql>| {
            let mut select = Select::new(vec![Sql::column("t", "v", PhysicalType::Int, true).group_aggregate().aliased("out")]);
            select.from = Some(From::aliased(RelationRef::Table("input".into()), "t"));
            select.clauses.push(Clause::Group(keys));
            let query = Simplifier::default().query(&select.query()).unwrap();
            let Node::Select(select) = query.0.as_ref() else { unreachable!() };
            match &select.clauses[0] {
                Clause::Group(keys) => keys.len(),
                _ => unreachable!(),
            }
        };
        let key = Sql::column("t", "k", PhysicalType::Int, true);
        assert_eq!(grouped(vec![Sql::bool(true), key]), 1);
        // Alone it keeps an empty input without rows.
        assert_eq!(grouped(vec![Sql::bool(true)]), 1);
    }

    #[test]
    fn a_missed_case_comparison_keeps_a_fallible_test() {
        let z = Sql::column("t", "z", PhysicalType::Int, false);
        let ratio = Sql::binary(Operator::Divide, Sql::int(1), z, true);
        let guard = Sql::binary(Operator::Greater, ratio, Sql::int(0), true);
        let value = Sql::native_case(None, [(guard, Sql::int(1))], Some(Sql::int(2)));
        let miss = Sql::binary(Operator::Equal, value, Sql::int(9), false);
        assert!(simplified(miss, true).may_raise());
    }

    #[test]
    fn mixed_carriers_do_not_prove_exclusion() {
        let x = Sql::column("t", "x", PhysicalType::Int, true);
        let eq = |v: &str| Sql::binary(Operator::Equal, x.clone(), Sql::text(v), true);
        let terms = vec![eq("1"), negate(eq("01"), true)];
        assert_eq!(without_excluded_literals(terms.clone()), terms);
        let p = Sql::column("t", "p", PhysicalType::Bool, true);
        let v = Sql::native_case(None, [(p, Sql::text("bad"))], Some(Sql::int(0)));
        assert!(distribute(&mut Simplifier::default(), Operator::Equal, &v, &Sql::int(9), Reader::Truth).unwrap().is_none());
    }

    #[test]
    fn a_guard_stays_around_a_fallible_operand() {
        let a = Sql::column("t", "a", PhysicalType::Int, false);
        let b = Sql::column("t", "b", PhysicalType::Int, false);
        let nonzero = Sql::binary(Operator::NotEqual, b.clone(), Sql::int(0), false);
        let ratio = Sql::binary(Operator::Divide, a, b, false);
        let large = Sql::binary(Operator::Greater, ratio, Sql::int(1), false);
        let guarded = Sql::native_case(None, [(nonzero, large)], Some(Sql::bool(false)));
        assert!(is_case(&guarded));
        assert!(is_case(&simplified(guarded.clone(), false)));
        assert!(is_case(&simplified(guarded, true)));
    }

    #[test]
    fn a_total_guarded_test_is_a_conjunction() {
        let status = Sql::column("t", "status", PhysicalType::Text, true);
        let paid = Sql::column("t", "paid", PhysicalType::Int, true);
        let present = Sql::native(
            NativeOp::IsNull {
                negated: true,
                wrapped: false,
            },
            [status.clone()],
        );
        let done = Sql::binary(Operator::Equal, status, Sql::text("done"), false);
        let inner = Sql::native_case(
            None,
            [(
                Sql::native(
                    NativeOp::IsNull {
                        negated: true,
                        wrapped: false,
                    },
                    [paid],
                ),
                done,
            )],
            Some(Sql::bool(false)),
        );
        let nested = Sql::native_case(None, [(present, inner)], Some(Sql::bool(false)));
        let result = simplified(nested, false);
        assert!(
            matches!(result.0.as_ref(), Expression::Native(NativeOp::Predicates { and: true, .. }, parts) if parts.len() == 3),
            "{result:?}"
        );
    }

    #[test]
    fn literals_decide_comparisons_and_case_arms() {
        let tag = |text: &str| Sql::text(text);
        let arms = ["a", "b"].map(|label| {
            (
                Sql::binary(Operator::Equal, tag("b"), tag(label), false),
                tag(label),
            )
        });
        let chosen = simplified(Sql::native_case(None, arms, None), false);
        assert_eq!(chosen.constant(), Some(&Literal::Text("b".into())));
        let coalesced = simplified(
            Sql::native(NativeOp::Coalesce, [Sql::bool(true), Sql::bool(false)]),
            false,
        );
        assert_eq!(coalesced.constant_bool(), Some(true));
    }

    #[test]
    fn a_negated_conjunction_keeps_its_parentheses() {
        let flag = |name: &str| Sql::column("t", name, PhysicalType::Bool, false);
        let either = Sql::predicates(false, false, [flag("a"), flag("b")]);
        let value = Sql::native_case(None, [(either, Sql::bool(false))], Some(flag("c")));
        let select = Select::new(vec![simplified(value, false).aliased("out")]);
        let text = printer::print_query(&[], &select.query()).unwrap();
        assert!(text.contains(r#"NOT ("t"."a" OR "t"."b")"#), "{text}");
    }

    #[test]
    fn a_simple_case_over_literals_of_different_kinds_stays() {
        let arms = [(Sql::decimal(1.0), Sql::text("one")), (Sql::int(2), Sql::text("two"))];
        let value = Sql::native_case(Some(Sql::int(1)), arms, Some(Sql::text("other")));
        assert!(is_case(&simplified(value, false)));
        let same = Sql::native_case(
            Some(Sql::int(2)),
            [(Sql::int(1), Sql::text("one")), (Sql::int(2), Sql::text("two"))],
            Some(Sql::text("other")),
        );
        assert_eq!(simplified(same, false).constant(), Some(&Literal::Text("two".into())));
    }

    #[test]
    fn a_test_of_a_present_case_value_is_its_condition() {
        let code = Sql::column("t", "code", PhysicalType::Text, true);
        let nonempty = Sql::binary(Operator::NotEqual, code.clone(), Sql::text(""), false);
        let kept = Sql::native_case(None, [(nonempty.clone(), code)], None);
        let test = Sql::native(
            NativeOp::IsNull {
                negated: true,
                wrapped: false,
            },
            [kept],
        );
        assert_eq!(simplified(test, true), grouped(nonempty));
    }

    fn present(value: &Sql) -> Sql {
        Sql::native(NativeOp::IsNull { negated: true, wrapped: false }, [value.clone()])
    }

    #[test]
    fn a_disjunction_containing_a_conjunct_is_absorbed() {
        let status = Sql::column("t", "status", PhysicalType::Text, true);
        let done = Sql::binary(Operator::Equal, status.clone(), Sql::text("done"), false);
        let paid = Sql::binary(Operator::Equal, status, Sql::text("paid"), false);
        let either = Sql::predicates(false, true, [done.clone(), paid]);
        let value = Sql::predicates(true, false, [either, done.clone()]);
        assert_eq!(plain(&simplified(value, true)), plain(&done));
    }

    #[test]
    fn in_lists_preserve_order_carriers_guards_and_first_list_duplicates() {
        let x = Sql::column("t", "x", PhysicalType::Int, true);
        let list = |keys: &[i32]| Sql::in_list(x.clone(), keys.iter().copied().map(Sql::int), true);
        let equal = |value, literal| Sql::binary(Operator::Equal, value, literal, true);
        let mixed = Sql::in_list(x.clone(), [Sql::int(2), Sql::text("2")], true);
        let nullable = Sql::in_list(x.clone(), [Sql::int(1), Sql::null()], true);
        let ratio = Sql::binary(Operator::Divide, Sql::int(1), x.clone(), true);
        let first = equal(ratio.clone(), Sql::int(1));
        let second = equal(ratio, Sql::int(2));
        let truth = |test| Sql::native(NativeOp::Coalesce, [test, Sql::bool(false)]);
        let text = equal(x.clone(), Sql::text("1"));
        let terms = vec![
            list(&[2, 2]), mixed.clone(), first.clone(), truth(list(&[3])), text.clone(),
            equal(Sql::int(1), x.clone()), nullable.clone(), truth(list(&[1])), second.clone(),
            list(&[1, 4, 4]),
        ];
        assert_eq!(in_lists(terms).unwrap(), [
            list(&[2, 2, 1, 4]), mixed, first, truth(list(&[3, 1])), text, nullable, second,
        ]);
        crate::interrupt::cancel_after(3, || {
            assert!(matches!(in_lists(vec![list(&[1, 2, 3])]), Err(crate::CoreError::Limit(m)) if m == crate::interrupt::CANCELLED));
        });
    }

    #[test]
    fn in_lists_across_repeated_and_distinct_subjects() {
        for width in [512, 1024, 2048] {
            for distinct in [false, true] {
                let terms = (0..width).map(|i| {
                    let name = if distinct { format!("x{i}") } else { "x".to_owned() };
                    let x = Sql::column("t", &name, PhysicalType::Int, true);
                    Sql::binary(Operator::Equal, x, Sql::int(i), false)
                }).collect::<Vec<_>>();
                let start = std::time::Instant::now();
                let result = in_lists(terms).unwrap();
                eprintln!("in_lists width={width}, distinct={distinct}, elapsed={:?}", start.elapsed());
                if distinct {
                    assert_eq!(result.len(), width as usize);
                } else {
                    let x = Sql::column("t", "x", PhysicalType::Int, true);
                    assert_eq!(result, [Sql::in_list(x, (0..width).map(Sql::int), true)]);
                }
            }
        }
    }

    #[test]
    fn equalities_of_one_value_are_an_in_list() {
        let status = Sql::column("t", "status", PhysicalType::Text, true);
        let equal = |text: &str| Sql::binary(Operator::Equal, status.clone(), Sql::text(text), false);
        let value = Sql::predicates(false, false, [equal("a"), equal("b"), equal("c")]);
        let result = simplified(value, true);
        assert!(
            matches!(result.0.as_ref(), Expression::Native(NativeOp::In { .. }, parts) if parts.len() == 4),
            "{result:?}"
        );
    }

    #[test]
    fn a_value_guarded_by_its_own_presence_is_the_value() {
        let code = Sql::column("t", "code", PhysicalType::Text, true);
        let guarded = Sql::native_case(None, [(present(&code), code.clone())], None);
        assert_eq!(simplified(guarded, false), code);
    }

    #[test]
    fn a_typed_null_fallback_given_by_an_arm_is_not_printed() {
        let day = Sql::column("t", "day", PhysicalType::Date, true);
        let flag = Sql::column("t", "flag", PhysicalType::Bool, true);
        let value = Sql::native_case(
            None,
            [(flag, day)],
            Some(crate::sql::scalar::typed_null(PhysicalType::Date)),
        );
        let result = simplified(value, false);
        assert!(
            matches!(result.0.as_ref(), Expression::Native(NativeOp::Case { fallback: false, .. }, _)),
            "{result:?}"
        );
    }

    #[test]
    fn a_typed_decimal_null_fallback_stays_beside_literal_arms() {
        let flag = Sql::column("t", "flag", PhysicalType::Bool, true);
        let value = Sql::native_case(
            None,
            [(flag, Sql::decimal(1.0))],
            Some(crate::sql::scalar::typed_null(PhysicalType::Decimal)),
        );
        let result = simplified(value, false);
        assert!(
            matches!(result.0.as_ref(), Expression::Native(NativeOp::Case { fallback: true, .. }, _)),
            "{result:?}"
        );
    }

    #[test]
    fn a_left_join_rejected_by_where_is_inner_and_an_alternative_keeps_it_left() {
        let joined = |condition: Sql| {
            let mut select = Select::new(vec![Sql::column("t", "a", PhysicalType::Int, false).aliased("a")]);
            select.from = Some(From::aliased(RelationRef::Cte("input".into()), "t"));
            select.joins.push(JoinClause::Equal {
                target: From::aliased(RelationRef::Cte("found".into()), "f"),
                keys: vec![JoinKey {
                    probe: Sql::column("t", "k", PhysicalType::Int, false),
                    column: "k".into(),
                    null_safe: false,
                }],
                inner: false,
            });
            select.clauses.push(Clause::Where(vec![condition]));
            let query = Simplifier::default().query(&select.query()).unwrap();
            let Node::Select(select) = query.0.as_ref() else { unreachable!() };
            matches!(select.joins[0], JoinClause::Equal { inner: true, .. })
        };
        let value = Sql::column("f", "v", PhysicalType::Int, true);
        assert!(joined(Sql::binary(Operator::Greater, value.clone(), Sql::int(1), false)));
        let missing = Sql::native(NativeOp::IsNull { negated: false, wrapped: false }, [value.clone()]);
        let alternative = Sql::predicates(
            false,
            true,
            [missing, Sql::binary(Operator::Greater, value, Sql::int(1), false)],
        );
        assert!(!joined(alternative));
    }

    #[test]
    fn a_comparison_with_a_case_of_literal_arms_is_decided_in_each_arm() {
        let code = Sql::column("t", "code", PhysicalType::Int, true);
        let label = Sql::native_case(
            None,
            [
                (Sql::binary(Operator::Equal, code.clone(), Sql::int(1), false), Sql::text("new")),
                (Sql::binary(Operator::Equal, code.clone(), Sql::int(2), false), Sql::text("done")),
            ],
            Some(Sql::text("other")),
        );
        let test = Sql::binary(Operator::Equal, label, Sql::text("done"), false);
        // Where truth is read, the comparison is its preimage: the arm whose
        // literal matches (`code = 2`, the earlier `code = 1` excluded by it).
        let reduced = simplified(test.clone(), true);
        assert!(!is_case(&reduced), "{reduced:?}");
        assert!(reduced.contains(|expression| matches!(expression, Expression::Literal(Literal::Integer(2)))));
        assert!(!reduced.contains(|expression| matches!(expression, Expression::Literal(Literal::Text(_)))));
        // As a value (NULL kept apart from FALSE) three differently decided
        // arms stay a comparison.
        let kept = simplified(test, false);
        assert!(kept.contains(|expression| matches!(expression, Expression::Literal(Literal::Text(text)) if text == "done")));
        let single = Sql::native_case(
            None,
            [(Sql::binary(Operator::Equal, code.clone(), Sql::int(2), false), Sql::text("done"))],
            Some(Sql::text("other")),
        );
        let test = Sql::binary(Operator::Equal, single, Sql::text("done"), false);
        let result = simplified(test, true);
        assert!(!is_case(&result), "{result:?}");
        assert!(result.contains(|expression| matches!(expression, Expression::Literal(Literal::Integer(2)))));
        assert!(!result.contains(|expression| matches!(expression, Expression::Literal(Literal::Text(_)))));
    }
}

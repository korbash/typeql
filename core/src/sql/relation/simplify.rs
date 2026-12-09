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
    memo: HashMap<(SqlId, Reader, bool), Sql>,
    /// Whether a column typed without NULL holds no NULL. A filter or join
    /// over a physical table is where that type is established, for
    /// example by dropping rows whose declared key is NULL.
    trust: bool,
}

impl Default for Simplifier {
    fn default() -> Self {
        Self {
            memo: HashMap::new(),
            trust: true,
        }
    }
}

/// A value that cannot be NULL where its type may be trusted.
fn nonnull(value: &Sql, trust: bool) -> bool {
    trust && !value.nullable()
}

impl Simplifier {
    pub(super) fn query(&mut self, query: &Query) -> Result<Query> {
        query.try_rewrite_selects(&mut |mut select| {
            // Relations whose missing row a WHERE conjunct rejects.
            let mut rejected = HashSet::new();
            let physical = select
                .from
                .iter()
                .chain(select.joins.iter().map(JoinClause::target))
                .any(|input| !matches!(input.relation, RelationRef::Cte(_)));
            for item in &mut select.projection {
                *item = self.value(item)?;
            }
            // Constant columns no longer grouped are read as their literal.
            let mut dropped = Vec::new();
            for clause in &mut select.clauses {
                match clause {
                    Clause::Where(parts) => {
                        self.trust = !physical;
                        let terms = parts
                            .iter()
                            .map(|part| self.simplify(part, Reader::Truth))
                            .collect::<Result<Vec<_>>>();
                        self.trust = true;
                        let terms = terms?;
                        *parts = junction_terms(true, terms);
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
                for item in &mut select.projection {
                    item.map_columns(&|column| {
                        literals.iter().find(|(known, _)| known == column).map(|(_, literal)| Sql::literal(literal.clone()))
                    });
                }
            }
            select
                .clauses
                .retain(|clause| !matches!(clause, Clause::Where(parts) if parts.is_empty()));
            let mut failure = Ok(());
            self.trust = !physical;
            for join in &mut select.joins {
                join.expressions_mut(&mut |probe| match self.value(probe) {
                    Ok(value) => *probe = value,
                    Err(error) => failure = Err(error),
                });
            }
            self.trust = true;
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
        if let Some(known) = self.memo.get(&(value.1, reader, self.trust)) {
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
            .insert((value.1, reader, self.trust), result.clone());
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
                Ok(junction(and, wrapped, terms))
            }
            NativeOp::Coalesce => {
                // In a test, a trailing FALSE only turns NULL into FALSE.
                let (parts, reader) = match parts.split_last() {
                    Some((last, rest))
                        if reader == Reader::Truth
                            && last.constant_bool() == Some(false)
                            && rest
                                .iter()
                                .all(|part| part.physical() == PhysicalType::Bool) =>
                    {
                        (rest, Reader::Truth)
                    }
                    _ => (parts, Reader::Value),
                };
                let mut values = Vec::new();
                for (index, part) in parts.iter().enumerate() {
                    // Only the first argument is read on every row.
                    let reader = if index + 1 == parts.len() {
                        reader
                    } else {
                        Reader::Value
                    };
                    values.push(self.simplify(part, reader)?);
                }
                Ok(coalesce(values, self.trust))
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
                Ok(case(base, arms, otherwise, reader, self.trust))
            }
            NativeOp::IsNull { negated, wrapped } => {
                let operand = self.value(&parts[0])?;
                Ok(null_test(operand, negated, wrapped, reader, self.trust))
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
                        let original = compare(operator, left.clone(), right.clone(), wrapped);
                        if let Some(preimage) = membership(value, std::slice::from_ref(literal)) {
                            return Ok(smaller(preimage, original));
                        }
                    }
                }
                if let Some(distributed) = distribute(operator, &left, &right, reader, self.trust) {
                    return Ok(distributed);
                }
                Ok(compare(operator, left, right, wrapped))
            }
            NativeOp::In { wrapped } if reader == Reader::Truth => {
                let parts = parts.iter().map(|part| self.value(part)).collect::<Result<Vec<_>>>()?;
                let original = Sql::native(NativeOp::In { wrapped }, parts.clone());
                if parts[1..].iter().all(|part| part.constant().is_some()) {
                    if let Some(preimage) = membership(&parts[0], &parts[1..]) {
                        return Ok(smaller(preimage, original));
                    }
                }
                Ok(original)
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
fn junction(and: bool, wrapped: bool, terms: Vec<Sql>) -> Sql {
    Sql::predicates(and, wrapped, junction_terms(and, terms))
}

fn junction_terms(and: bool, terms: Vec<Sql>) -> Vec<Sql> {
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
        terms = in_lists(terms);
    }
    Sql::predicate_terms(and, terms)
}

/// `x = 'a' AND NOT (x = 'b')` → `x = 'a'` (and `NOT (x IN (...))` without
/// `'a'`): where the equality holds the negation is TRUE, and where it does
/// not the conjunction is not TRUE either way (FALSE or NULL alike). Only for
/// exactly compared literals of one kind (`Literal::exact`).
fn without_excluded_literals(terms: Vec<Sql>) -> Vec<Sql> {
    let equal = |term: &Sql| match term.0.as_ref() {
        Expression::Native(NativeOp::Binary { op: Binary::Operator(Operator::Equal), .. }, parts) => {
            match (parts[0].constant(), parts[1].constant()) {
                (None, Some(literal)) => Some((plain(&parts[0]), literal.clone())),
                (Some(literal), None) => Some((plain(&parts[1]), literal.clone())),
                _ => None,
            }
        }
        _ => None,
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
fn in_lists(terms: Vec<Sql>) -> Vec<Sql> {
    /// The value, its literals and whether NULL reads as FALSE.
    fn members(term: &Sql) -> Option<(Sql, Vec<Sql>, bool)> {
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
                (!value.may_raise()).then(|| (value.clone(), vec![literal.clone()], false))
            }
            Expression::Native(NativeOp::In { .. }, parts)
                if !parts[0].may_raise() && parts[1..].iter().all(|literal| literal.constant().is_some()) =>
            {
                Some((parts[0].clone(), parts[1..].to_vec(), false))
            }
            _ => None,
        }
    }
    let kind = |literals: &[Sql]| {
        let kinds = literals
            .iter()
            .map(|literal| std::mem::discriminant(literal.constant().expect("literal")))
            .collect::<HashSet<_>>();
        (kinds.len() == 1).then(|| kinds.into_iter().next().expect("one kind"))
    };
    type Key = (SqlId, std::mem::Discriminant<Literal>, bool);
    let mut groups: Vec<(Key, Sql, Vec<Sql>, usize)> = Vec::new();
    let mut keys = Vec::new();
    for term in &terms {
        let key = members(term).and_then(|(value, literals, coalesced)| {
            let key = (plain(&value), kind(&literals)?, coalesced);
            match groups.iter_mut().find(|(known, ..)| *known == key) {
                Some((_, _, known, count)) => {
                    for literal in literals {
                        if !known.contains(&literal) {
                            known.push(literal);
                        }
                    }
                    *count += 1;
                }
                None => groups.push((key, value, literals, 1)),
            }
            Some(key)
        });
        keys.push(key);
    }
    let mut placed = HashSet::new();
    let mut result = Vec::new();
    for (term, key) in terms.into_iter().zip(keys) {
        let Some(key) = key else {
            result.push(term);
            continue;
        };
        let (_, value, literals, count) = groups.iter().find(|(known, ..)| *known == key).expect("grouped");
        if *count < 2 {
            result.push(term);
        } else if placed.insert(key) {
            let list = Sql::in_list(value.clone(), literals.clone(), true);
            result.push(if key.2 {
                Sql::native(NativeOp::Coalesce, [list, Sql::bool(false)])
            } else {
                list
            });
        }
    }
    result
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

fn coalesce(mut values: Vec<Sql>, trust: bool) -> Sql {
    values.retain(|value| !value.is_literal_null());
    // Arguments after the first one that cannot be NULL are never read.
    if let Some(index) = values.iter().position(|value| nonnull(value, trust)) {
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

fn null_test(operand: Sql, negated: bool, wrapped: bool, reader: Reader, trust: bool) -> Sql {
    if operand.is_literal_null() {
        return Sql::bool(!negated);
    }
    if nonnull(&operand, trust) && !operand.may_raise() {
        return Sql::bool(negated);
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
        let present = |when: Option<&Sql>, value: &Sql| {
            // `negated` is the test IS NOT NULL.
            if value.is_literal_null() {
                Sql::bool(!negated)
            } else if !value.may_raise()
                && (nonnull(value, trust) || when.is_some_and(|when| compares(when, value)))
            {
                Sql::bool(negated)
            } else {
                null_test(grouped(value.clone()), negated, true, Reader::Value, trust)
            }
        };
        let arms = parts[..end]
            .chunks_exact(2)
            .map(|pair| (pair[0].clone(), present(Some(&pair[0]), &pair[1])))
            .collect::<Vec<_>>();
        let otherwise = parts[end..]
            .first()
            .map_or_else(|| Sql::bool(!negated), |value| present(None, value));
        return case(None, arms, Some(otherwise), reader, trust);
    }
    Sql::native(NativeOp::IsNull { negated, wrapped }, [operand])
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

fn compare(operator: Operator, left: Sql, right: Sql, wrapped: bool) -> Sql {
    if let (Some(a), Some(b)) = (left.constant(), right.constant()) {
        use std::cmp::Ordering;
        let order = match (a, b) {
            (Literal::Integer(a), Literal::Integer(b)) => Some(a.cmp(b)),
            (Literal::Boolean(a), Literal::Boolean(b)) => Some(a.cmp(b)),
            // Text order depends on the collation; equality does not.
            (Literal::Text(a), Literal::Text(b)) => (a == b)
                .then_some(Ordering::Equal)
                .or(Some(Ordering::Less))
                .filter(|_| matches!(operator, Operator::Equal | Operator::NotEqual)),
            _ => None,
        };
        let decided = order.and_then(|order| match operator {
            Operator::Equal => Some(order == Ordering::Equal),
            Operator::NotEqual => Some(order != Ordering::Equal),
            Operator::Less => Some(order == Ordering::Less),
            Operator::LessEqual => Some(order != Ordering::Greater),
            Operator::Greater => Some(order == Ordering::Greater),
            Operator::GreaterEqual => Some(order != Ordering::Less),
            _ => None,
        });
        if let Some(decided) = decided {
            return Sql::bool(decided);
        }
    }
    Sql::binary(operator, left, right, wrapped)
}

/// Where only truth is read, `v IN S` (`v = k` is `S = {k}`) for literals `S`
/// of exactly compared kinds, when it reduces: a literal `v` is decided, a
/// NULL `v` is FALSE, the text of an integer is no text that does not parse
/// as a number, and a searched CASE is the `OR` over its arms of "this arm
/// is taken" and "its result is in `S`" (the preimage). An arm is taken when
/// its test is TRUE and no earlier test is (`NOT COALESCE(c, FALSE)`, left
/// out where this arm's test already excludes the earlier one: equalities
/// of one value to different literals). Every test is then evaluated on
/// every row, so no test or result may fail. `None`: no reduction.
fn membership(value: &Sql, literals: &[Sql]) -> Option<Sql> {
    let set = literals.iter().map(Sql::constant).collect::<Option<Vec<_>>>()?;
    if set.iter().any(|literal| !literal.exact()) {
        return None;
    }
    if value.is_literal_null() {
        return Some(Sql::bool(false));
    }
    if let Some(literal) = value.constant() {
        if !literal.exact() {
            return None;
        }
        return Some(Sql::bool(set.iter().any(|member| *member == literal)));
    }
    match value.0.as_ref() {
        Expression::Native(NativeOp::Cast(cast), parts)
            if cast.target() == PhysicalType::Text && parts[0].physical() == PhysicalType::Int =>
        {
            let numeric = |literal: &&Literal| match literal {
                Literal::Text(text) => crate::sets::accepts(
                    crate::sets::Predicate::Text(crate::sets::TextParser::Number), None, Some(text),
                ),
                _ => true,
            };
            (!set.iter().any(numeric)).then(|| Sql::bool(false))
        }
        Expression::Native(NativeOp::Case { simple: false, fallback }, parts) => {
            if value.may_raise() {
                return None;
            }
            let end = parts.len() - usize::from(*fallback);
            let mut arms = parts[..end].chunks_exact(2).map(|pair| (pair[0].clone(), pair[1].clone())).collect::<Vec<_>>();
            arms.push((Sql::bool(true), parts.get(end).cloned().unwrap_or_else(Sql::null)));
            let mut taken = Vec::new();
            let mut earlier: Vec<Sql> = Vec::new();
            for (test, result) in arms {
                let member = membership(&result, literals).unwrap_or_else(|| match literals {
                    [literal] => compare(Operator::Equal, result.clone(), literal.clone(), true),
                    _ => Sql::native(NativeOp::In { wrapped: true }, std::iter::once(result.clone()).chain(literals.iter().cloned())),
                });
                if member.constant_bool() != Some(false) && test.constant_bool() != Some(false) {
                    let mut conjuncts = earlier.iter()
                        .filter(|before| !excludes(&test, before))
                        .map(|before| negate(Sql::native(NativeOp::Coalesce, [(*before).clone(), Sql::bool(false)]), true))
                        .collect::<Vec<_>>();
                    if test.constant_bool() != Some(true) {
                        conjuncts.push(test.clone());
                    }
                    if member.constant_bool() != Some(true) {
                        conjuncts.push(member);
                    }
                    taken.push(match conjuncts.len() {
                        0 => Sql::bool(true),
                        _ => Sql::predicates(true, true, conjuncts),
                    });
                }
                if test.constant_bool() == Some(true) {
                    break;
                }
                earlier.push(test);
            }
            Some(match taken.len() {
                0 => Sql::bool(false),
                1 => taken.pop().expect("one arm"),
                _ => Sql::predicates(false, true, taken),
            })
        }
        _ => None,
    }
}

/// Whether `test` TRUE makes `before` not TRUE: a conjunct of each tests one
/// value against disjoint sets of exactly compared literals.
fn excludes(test: &Sql, before: &Sql) -> bool {
    let conjuncts = |value: &Sql| Sql::predicate_terms(true, vec![value.clone()]);
    conjuncts(test).iter().any(|test| conjuncts(before).iter().any(|before| excludes_one(test, before)))
}

fn excludes_one(test: &Sql, before: &Sql) -> bool {
    fn tested(value: &Sql) -> Option<(SqlId, Vec<Literal>)> {
        match value.0.as_ref() {
            Expression::Native(NativeOp::Binary { op: Binary::Operator(Operator::Equal), .. }, parts) => {
                match (parts[0].constant(), parts[1].constant()) {
                    (None, Some(literal)) => Some((plain(&parts[0]), vec![literal.clone()])),
                    (Some(literal), None) => Some((plain(&parts[1]), vec![literal.clone()])),
                    _ => None,
                }
            }
            Expression::Native(NativeOp::In { .. }, parts) => Some((
                plain(&parts[0]),
                parts[1..].iter().map(|part| part.constant().cloned()).collect::<Option<Vec<_>>>()?,
            )),
            _ => None,
        }
    }
    let (Some((a, left)), Some((b, right))) = (tested(test), tested(before)) else { return false };
    a == b
        && left.iter().chain(&right).all(Literal::exact)
        && left.iter().all(|x| right.iter().all(|y| x.physical() == y.physical() && x != y))
}

/// The reduction when it is no larger than what it replaces.
fn smaller(reduced: Sql, original: Sql) -> Sql {
    fn weight(value: &Sql) -> usize {
        match value.0.as_ref() {
            Expression::Native(_, parts) | Expression::Value(_, parts) => 1 + parts.iter().map(weight).sum::<usize>(),
            Expression::Alias { value, .. } | Expression::GroupAggregate(value) => weight(value),
            _ => 1,
        }
    }
    if weight(&reduced) <= weight(&original) { reduced } else { original }
}

/// `CASE WHEN c1 THEN 'a' WHEN c2 THEN 'b' ELSE e END = k` compares in each
/// arm: `CASE WHEN c1 THEN 'a' = k WHEN c2 THEN 'b' = k ELSE e = k END`, the
/// same value in three-valued logic with the same tests in the same order.
/// Literal arms are then decided; at most one arm stays a comparison, so the
/// text does not grow.
fn distribute(operator: Operator, left: &Sql, right: &Sql, reader: Reader, trust: bool) -> Option<Sql> {
    if !matches!(
        operator,
        Operator::Equal | Operator::NotEqual | Operator::Less | Operator::LessEqual | Operator::Greater | Operator::GreaterEqual
    ) {
        return None;
    }
    let (value, literal, flipped) = match (left.constant(), right.constant()) {
        (None, Some(_)) => (left, right, false),
        (Some(_), None) => (right, left, true),
        _ => return None,
    };
    let Expression::Native(NativeOp::Case { simple: false, fallback }, parts) = value.0.as_ref() else {
        return None;
    };
    let end = parts.len() - usize::from(*fallback);
    let results = parts[..end].iter().skip(1).step_by(2).chain(parts.get(end));
    if results.filter(|result| result.constant().is_none() && !result.is_literal_null()).count() > 1 {
        return None;
    }
    let compared = |result: &Sql| {
        if result.is_literal_null() {
            return Sql::null();
        }
        let (a, b) = if flipped { (literal.clone(), result.clone()) } else { (result.clone(), literal.clone()) };
        compare(operator, a, b, true)
    };
    let arms = parts[..end]
        .chunks_exact(2)
        .map(|pair| (pair[0].clone(), compared(&pair[1])))
        .collect();
    let otherwise = parts.get(end).map(compared);
    let result = case(None, arms, otherwise, reader, trust);
    // Keep the comparison unless the arms reduce it to a predicate: a CASE
    // of the decided arms would repeat the tests of a value that the
    // original computes once and may share.
    (!matches!(result.0.as_ref(), Expression::Native(NativeOp::Case { .. }, _))).then_some(result)
}

/// A boolean CASE that is an ordinary predicate. `a AND b` and `a OR b`
/// may evaluate `b` on every row, so `b` must not fail; `a` must not be
/// NULL unless only the truth of the result is read.
fn case(
    base: Option<Sql>,
    arms: Vec<(Sql, Sql)>,
    fallback: Option<Sql>,
    reader: Reader,
    trust: bool,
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
            let known = nonnull(when, trust) || reader == Reader::Truth;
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
                    (Some(false), _) if !otherwise.may_raise() && nonnull(when, trust) => {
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
                    && (reader == Reader::Truth || nonnull(when, trust))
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

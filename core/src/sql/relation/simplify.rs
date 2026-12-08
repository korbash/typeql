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
            let physical = select
                .from
                .iter()
                .chain(select.joins.iter().map(JoinClause::target))
                .any(|input| !matches!(input.relation, RelationRef::Cte(_)));
            for item in &mut select.projection {
                *item = self.value(item)?;
            }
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
                        *parts = Sql::predicate_terms(true, terms);
                        if parts.iter().all(|part| part.constant_bool() == Some(true)) {
                            parts.clear();
                        }
                    }
                    Clause::Group(parts)
                    | Clause::Order(parts)
                    | Clause::GroupingSets { keys: parts, .. } => {
                        for part in parts {
                            *part = self.value(part)?;
                        }
                    }
                    Clause::Limit(_) => {}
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
                Ok(Sql::predicates(and, wrapped, terms))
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
                Ok(compare(operator, left, right, wrapped))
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
    // A simple CASE over literals selects its arm now.
    if let Some(subject) = base.as_ref().and_then(Sql::constant) {
        let mut chosen = None;
        let mut decided = true;
        // SQL compares literals of different kinds (1 and 1.0) by value;
        // decide only between literals of one exact kind.
        let exact = |literal: &Literal| matches!(literal, Literal::Integer(_) | Literal::Boolean(_) | Literal::Text(_));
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
}

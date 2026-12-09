//! Facts about the output columns of every relation, computed once bottom-up
//! over the final relation tree (sql-generation.md §7.2, «Факты о столбцах»).
//! For each CTE, in dependency order: the facts of its inputs are written
//! onto the columns its select reads; WHERE and the projection are
//! simplified; a left join whose missing row WHERE rejects becomes inner and
//! its target's facts then hold too; the projection, grouping and order are
//! simplified again under the facts of WHERE; the output facts follow.
//! Simplification rules read these facts from the column nodes and derive
//! none of them on their own.
use super::simplify::Simplifier;
use super::*;

/// What holds for one output column on every row of its relation.
#[derive(Clone, Debug, Default)]
struct ColumnFacts {
    nonnull: bool,
    constant: Option<Arc<Literal>>,
    /// The column belongs to rows that left joins may not find: it is NULL
    /// wherever one of them is missing, and a witness is NULL only there.
    absent: Option<Absent>,
}

#[derive(Clone, Debug, PartialEq)]
struct Absent {
    /// The rows without any of which the column is NULL.
    rows: BTreeSet<usize>,
    /// The row whose absence alone makes the column NULL.
    witness: Option<usize>,
}

type Facts = HashMap<String, ColumnFacts>;

/// Simplify every CTE and the output with the facts of their inputs.
pub(super) fn simplify_with_facts(
    ctes: Vec<(String, Query)>,
    output: Query,
) -> Result<(Vec<(String, Query)>, Query)> {
    let mut simplifier = Simplifier::default();
    let mut rows = 0;
    let mut known = HashMap::<String, Facts>::new();
    let mut result = Vec::with_capacity(ctes.len());
    for (name, query) in ctes {
        let query = with_facts(&query, &known, &mut simplifier, &mut rows)?;
        known.insert(name.clone(), output_facts(&query, &known, &mut rows));
        result.push((name, query));
    }
    let output = with_facts(&output, &known, &mut simplifier, &mut rows)?;
    Ok((result, output))
}

fn with_facts(
    query: &Query,
    known: &HashMap<String, Facts>,
    simplifier: &mut Simplifier,
    rows: &mut usize,
) -> Result<Query> {
    query.try_rewrite_selects(&mut |select| {
        let query = select_with_facts(select, known, simplifier)?;
        Ok(match query.0.as_ref() {
            Node::Select(select) => without_presence_guards(select.clone(), known, rows).query(),
            _ => query,
        })
    })
}

/// The facts of the relation an input of a select reads.
fn input_facts<'a>(input: &From, known: &'a HashMap<String, Facts>) -> Option<(String, &'a Facts)> {
    let RelationRef::Cte(name) = &input.relation else {
        return None;
    };
    let alias = input.alias.clone().unwrap_or_else(|| name.clone());
    known.get(name).map(|facts| (alias, facts))
}

fn select_with_facts(
    mut select: Select,
    known: &HashMap<String, Facts>,
    simplifier: &mut Simplifier,
) -> Result<Query> {
    // Inputs whose every row is present on every output row: FROM, inner
    // joins, products. A left or as-of join target may be missing.
    let mut present = HashMap::<String, Facts>::new();
    let mut optional = HashMap::<String, Facts>::new();
    for (input, inner) in select
        .from
        .iter()
        .map(|from| (from, true))
        .chain(select.joins.iter().map(|join| {
            let inner = match join {
                JoinClause::Cross(_) | JoinClause::Role(_) => true,
                JoinClause::Equal { inner, .. } => *inner,
                JoinClause::Temporal { .. } => false,
            };
            (join.target(), inner)
        }))
    {
        if let Some((alias, facts)) = input_facts(input, known) {
            match inner {
                true => present.insert(alias, facts.clone()),
                false => optional.insert(alias, facts.clone()),
            };
        }
    }
    apply(&mut select, &present, Scope::All);
    let mut query = simplifier.query(&select.query())?;
    // Left joins that the simplifier made inner: their targets are present.
    let Node::Select(simplified) = query.0.as_ref() else {
        return Ok(query);
    };
    let joined = simplified
        .joins
        .iter()
        .filter_map(|join| match join {
            JoinClause::Equal { target, inner: true, .. } => target.alias.clone(),
            _ => None,
        })
        .filter_map(|alias| optional.remove(&alias).map(|facts| (alias, facts)))
        .collect::<HashMap<_, _>>();
    let mut select = simplified.clone();
    let assumed = where_facts(&select);
    if joined.is_empty() && assumed.is_empty() {
        return Ok(query);
    }
    apply(&mut select, &joined, Scope::All);
    // A WHERE fact holds on the rows that pass WHERE: for the projection,
    // its aggregates and windows, the grouping and the order, never for
    // WHERE itself or a join probe evaluated before it.
    let mut rows = HashMap::<String, Facts>::new();
    for (column, facts) in assumed {
        rows.entry(column.relation.clone()).or_default().insert(column.name.clone(), facts);
    }
    apply(&mut select, &rows, Scope::Rows);
    query = simplifier.query(&select.query())?;
    Ok(query)
}

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    All,
    Rows,
}

/// Write the facts of the inputs onto the columns the select reads from them.
fn apply(select: &mut Select, inputs: &HashMap<String, Facts>, scope: Scope) {
    if inputs.is_empty() {
        return;
    }
    let map = |column: &ColumnRef| {
        let facts = inputs.get(&column.relation)?.get(&column.name)?;
        let nullable = column.nullable && !facts.nonnull;
        let literal = column
            .literal
            .clone()
            .or_else(|| facts.constant.clone().filter(|_| facts.nonnull));
        (nullable != column.nullable || literal != column.literal).then(|| {
            Sql::column_in_range(&column.relation, &column.name, column.physical, nullable, literal)
        })
    };
    let mut rewrite = |value: &mut Sql| value.map_columns(&map);
    for item in &mut select.projection {
        rewrite(item);
    }
    for clause in &mut select.clauses {
        match clause {
            Clause::Where(parts) if scope == Scope::All => parts.iter_mut().for_each(&mut rewrite),
            Clause::Where(_) | Clause::Limit(_) => {}
            Clause::Group(parts) | Clause::Order(parts) | Clause::GroupingSets { keys: parts, .. } => {
                parts.iter_mut().for_each(&mut rewrite)
            }
        }
    }
    if scope == Scope::All {
        for join in &mut select.joins {
            join.expressions_mut(&mut rewrite);
        }
    }
}

/// Columns that every row passing the top-level WHERE conjuncts has non-null
/// (an `IS NOT NULL` test or a comparison reading them), or equal to an
/// exactly comparable literal.
fn where_facts(select: &Select) -> Vec<(ColumnRef, ColumnFacts)> {
    let mut facts = BTreeMap::<ColumnRef, ColumnFacts>::new();
    for clause in &select.clauses {
        let Clause::Where(parts) = clause else { continue };
        for part in parts {
            for (column, constant) in conjunct_facts(part) {
                let entry = facts.entry(column).or_default();
                entry.nonnull = true;
                if constant.is_some() {
                    entry.constant = constant;
                }
            }
        }
    }
    facts.into_iter().collect()
}

fn conjunct_facts(part: &Sql) -> Vec<(ColumnRef, Option<Arc<Literal>>)> {
    let column = |value: &Sql| match value.0.as_ref() {
        Expression::Column(column) if !column.relation.is_empty() => Some(column.clone()),
        _ => None,
    };
    match part.0.as_ref() {
        Expression::Value(ValueOp::IsNull(true), parts)
        | Expression::Native(NativeOp::IsNull { negated: true, .. }, parts) => {
            parts.first().and_then(column).map(|c| (c, None)).into_iter().collect()
        }
        Expression::Native(
            NativeOp::Binary {
                op: Binary::Operator(operator),
                ..
            },
            sides,
        ) if matches!(
            operator,
            Operator::Equal
                | Operator::NotEqual
                | Operator::Less
                | Operator::LessEqual
                | Operator::Greater
                | Operator::GreaterEqual
        ) =>
        {
            let [left, right] = sides.as_slice() else {
                return Vec::new();
            };
            let exact = |value: &Sql| -> Option<Arc<Literal>> {
                let literal = value.constant()?;
                (*operator == Operator::Equal
                    && matches!(literal, Literal::Integer(_) | Literal::Boolean(_) | Literal::Text(_)))
                .then(|| Arc::new(literal.clone()))
            };
            let mut found = Vec::new();
            if let Some(c) = column(left) {
                found.push((c, exact(right)));
            }
            if let Some(c) = column(right) {
                found.push((c, exact(left)));
            }
            found
        }
        _ => Vec::new(),
    }
}

/// The facts of a relation's output columns. A union holds the facts its
/// branches share by position; grouping sets null the keys a level omits.
fn output_facts(query: &Query, known: &HashMap<String, Facts>, rows: &mut usize) -> Facts {
    let ordered = ordered_facts(query, known, rows);
    ordered.into_iter().filter_map(|(name, facts)| Some((name?, facts))).collect()
}

fn ordered_facts(
    query: &Query,
    known: &HashMap<String, Facts>,
    rows: &mut usize,
) -> Vec<(Option<String>, ColumnFacts)> {
    let exact = |literal: &Arc<Literal>| {
        matches!(literal.as_ref(), Literal::Integer(_) | Literal::Boolean(_) | Literal::Text(_))
    };
    match query.0.as_ref() {
        Node::Select(select) => {
            let grouping_sets =
                select.clauses.iter().any(|clause| matches!(clause, Clause::GroupingSets { .. }));
            let assumed = where_facts(select).into_iter().collect::<HashMap<_, _>>();
            let groups = absent_columns(select, known, rows);
            select
                .projection
                .iter()
                .map(|item| {
                    let name = item.output_name().map(str::to_owned);
                    if grouping_sets {
                        return (name, ColumnFacts::default());
                    }
                    let value = match item.0.as_ref() {
                        Expression::Alias { value, .. } => value,
                        _ => item,
                    };
                    let from_where = match value.0.as_ref() {
                        Expression::Column(column) => assumed.get(column).cloned(),
                        _ => None,
                    };
                    let nonnull = !value.nullable() || from_where.as_ref().is_some_and(|facts| facts.nonnull);
                    let constant = value
                        .known_literal()
                        .filter(|literal| exact(literal))
                        .cloned()
                        .or_else(|| from_where.and_then(|facts| facts.constant))
                        .filter(|_| nonnull);
                    let absent = match value.0.as_ref() {
                        Expression::Column(column) => groups.get(&(column.relation.clone(), column.name.clone())).cloned(),
                        _ => None,
                    };
                    (name, ColumnFacts { nonnull, constant, absent })
                })
                .collect()
        }
        Node::Union { inputs, .. } => {
            let mut branches = inputs.iter().map(|input| ordered_facts(input, known, rows));
            let Some(mut facts) = branches.next() else {
                return Vec::new();
            };
            for branch in branches {
                for ((_, facts), (_, other)) in facts.iter_mut().zip(&branch) {
                    facts.nonnull &= other.nonnull;
                    if facts.constant != other.constant {
                        facts.constant = None;
                    }
                    facts.absent = None;
                }
                if branch.len() != facts.len() {
                    return Vec::new();
                }
            }
            facts
        }
    }
}

/// The columns of a select that belong to rows a left join may not find:
/// those of a left join target (a witness of it where the target has the
/// column non-null on every row; NULL also where a row its non-null-safe key
/// reads is missing), and those its present inputs carry from such rows.
/// Rows are numbered per call, so equal numbers mean the same missing row.
fn absent_columns(
    select: &Select,
    known: &HashMap<String, Facts>,
    rows: &mut usize,
) -> HashMap<(String, String), Absent> {
    let mut groups = HashMap::<(String, String), Absent>::new();
    // A row inherited from an input is that input's row: one CTE read
    // twice brings two different rows under one number.
    let mut inherited = HashMap::<(String, usize), usize>::new();
    let mut fresh = || {
        *rows += 1;
        *rows
    };
    let mut renumber = |alias: &str, row: usize, fresh: &mut dyn FnMut() -> usize| {
        *inherited.entry((alias.to_owned(), row)).or_insert_with(|| fresh())
    };
    let column_rows = |groups: &HashMap<(String, String), Absent>, value: &Sql| -> BTreeSet<usize> {
        match value.0.as_ref() {
            Expression::Column(column) => groups
                .get(&(column.relation.clone(), column.name.clone()))
                .map(|absent| absent.rows.clone())
                .unwrap_or_default(),
            _ => BTreeSet::new(),
        }
    };
    if let Some((alias, facts)) = select.from.as_ref().and_then(|from| input_facts(from, known)) {
        for (name, facts) in facts {
            if let Some(absent) = &facts.absent {
                let rows = absent.rows.iter().map(|row| renumber(&alias, *row, &mut fresh)).collect();
                let witness = absent.witness.map(|row| renumber(&alias, row, &mut fresh));
                groups.insert((alias.clone(), name.clone()), Absent { rows, witness });
            }
        }
    }
    for join in &select.joins {
        let Some((alias, facts)) = input_facts(join.target(), known) else { continue };
        match join {
            JoinClause::Cross(_) | JoinClause::Role(_) | JoinClause::Equal { inner: true, .. } => {
                for (name, facts) in facts {
                    if let Some(absent) = &facts.absent {
                        let rows = absent.rows.iter().map(|row| renumber(&alias, *row, &mut fresh)).collect();
                        let witness = absent.witness.map(|row| renumber(&alias, row, &mut fresh));
                        groups.insert((alias.clone(), name.clone()), Absent { rows, witness });
                    }
                }
            }
            JoinClause::Equal { keys, inner: false, .. } => {
                let row = fresh();
                let mut missing = BTreeSet::from([row]);
                for key in keys.iter().filter(|key| !key.null_safe) {
                    missing.extend(column_rows(&groups, &key.probe));
                }
                for (name, facts) in facts {
                    let witness = facts.nonnull.then_some(row);
                    groups.insert((alias.clone(), name.clone()), Absent { rows: missing.clone(), witness });
                }
            }
            JoinClause::Temporal { .. } => {}
        }
    }
    groups
}

/// `CASE WHEN w IS NOT NULL THEN e END` is `e` when `w` is a witness of a
/// row a left join may not find and `e` is NULL wherever that row is
/// missing: both are NULL there, and the test is TRUE everywhere else.
fn without_presence_guards(mut select: Select, known: &HashMap<String, Facts>, rows: &mut usize) -> Select {
    let groups = absent_columns(&select, known, rows);
    if groups.is_empty() {
        return select;
    }
    let row_of = |value: &Sql| -> Option<&Absent> {
        let mut value = value;
        loop {
            match value.0.as_ref() {
                Expression::Column(column) => return groups.get(&(column.relation.clone(), column.name.clone())),
                Expression::Value(ValueOp::Scalar { .. } | ValueOp::Cast(_), parts)
                | Expression::Native(NativeOp::Cast(_) | NativeOp::Parenthesized, parts) => value = &parts[0],
                _ => return None,
            }
        }
    };
    let rewrite = |value: &mut Sql| {
        *value = value.rewrite(&mut |node| {
            let Expression::Native(NativeOp::Case { simple: false, fallback }, parts) = node.0.as_ref() else {
                return None;
            };
            let (test, then) = match (parts.as_slice(), fallback) {
                ([test, then], false) => (test, then),
                ([test, then, otherwise], true) if otherwise.is_literal_null() => (test, then),
                _ => return None,
            };
            let tested = match test.0.as_ref() {
                Expression::Value(ValueOp::IsNull(true), parts)
                | Expression::Native(NativeOp::IsNull { negated: true, .. }, parts) => &parts[0],
                _ => return None,
            };
            let witness = row_of(tested)?.witness?;
            let value = row_of(then)?;
            (value.rows.contains(&witness) && then.physical() == node.physical()).then(|| then.clone())
        });
    };
    select.expressions_mut(rewrite);
    select
}

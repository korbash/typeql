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
    let mut empty = HashSet::<String>::new();
    let mut result = Vec::with_capacity(ctes.len());
    for (name, query) in ctes {
        let query = with_facts(&query, &known, &mut simplifier, &mut rows)?;
        let (query, none) = without_empty_branches(query, &empty);
        if none {
            empty.insert(name.clone());
        }
        known.insert(name.clone(), output_facts(&query, &known, &mut rows));
        result.push((name, query));
    }
    let output = with_facts(&output, &known, &mut simplifier, &mut rows)?;
    let (output, _) = without_empty_branches(output, &empty);
    Ok((result, output))
}

/// A select has no rows when WHERE is FALSE or a relation every output row
/// reads (FROM, an inner join or a product) has none, unless it aggregates
/// without grouping keys (one row even over no input). A `UNION ALL` keeps
/// its branches that may have rows, the first one when none may; the
/// survivor in first position takes the output names of the old first
/// branch, which name the union's columns. Returns whether no row remains.
fn without_empty_branches(query: Query, empty: &HashSet<String>) -> (Query, bool) {
    match query.0.as_ref() {
        Node::Select(select) => {
            let none = select_is_empty(select, empty);
            (query, none)
        }
        Node::Union { inputs } => {
            let mut kept = Vec::new();
            for input in inputs {
                let (input, none) = without_empty_branches(input.clone(), empty);
                if !none {
                    kept.push(input);
                }
            }
            if kept.is_empty() {
                return (inputs[0].clone(), true);
            }
            if kept.len() == inputs.len() {
                return (query, false);
            }
            let names = inputs[0].output_names().map(|names| names.into_iter().map(str::to_owned).collect::<Vec<_>>());
            if let (Some(names), Node::Select(first)) = (names, kept[0].0.as_ref()) {
                let mut first = first.clone();
                if first.projection.len() == names.len() {
                    for (item, name) in first.projection.iter_mut().zip(&names) {
                        if item.output_name() != Some(name.as_str()) {
                            *item = item.unaliased().clone().aliased(name);
                        }
                    }
                    kept[0] = first.query();
                }
            }
            (Query::union(kept), false)
        }
    }
}

fn select_is_empty(select: &Select, empty: &HashSet<String>) -> bool {
    let grouped = select.clauses.iter().any(|clause| matches!(clause, Clause::Group(keys) if !keys.is_empty()));
    let ungrouped = select.clauses.iter().any(|clause| matches!(clause, Clause::GroupingSets { .. }))
        || (!grouped && select.projection.iter().any(Sql::contains_group_aggregate));
    if ungrouped {
        return false;
    }
    let false_where = select.clauses.iter().any(|clause| match clause {
        Clause::Where(parts) => parts.iter().any(|part| *part == Sql::bool(false)),
        _ => false,
    });
    let reads_empty = |input: &From| matches!(&input.relation, RelationRef::Cte(name) if empty.contains(name));
    false_where
        || !select.from_may_be_absent() && (select.from.as_ref().is_some_and(reads_empty)
            || select.joins.iter().any(|join| match join {
            JoinClause::Cross(target) | JoinClause::Role(target) => reads_empty(target),
            JoinClause::Equal { target, inner: true, .. } => reads_empty(target),
            _ => false,
        }))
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
        .map(|from| (from, !select.from_may_be_absent()))
        .chain(select.joins.iter().map(|join| {
            let inner = match join {
                JoinClause::Cross(_) | JoinClause::Role(_) | JoinClause::On { .. } => true,
                JoinClause::Equal { inner, .. } => *inner,
                JoinClause::Temporal { .. } | JoinClause::Full { .. } => false,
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
    without_constant_keys(&mut select, &present, &optional);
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

/// A join probe that is a non-null column known constant is that literal, compared
/// in the join itself (the column then has no reader). A key whose probe and
/// target column are one known constant holds on every pair: it selects
/// nothing and is dropped while another key remains.
fn without_constant_keys(select: &mut Select, present: &HashMap<String, Facts>, optional: &HashMap<String, Facts>) {
    for join in &mut select.joins {
        let JoinClause::Equal { target, keys, .. } = join else { continue };
        // A column's literal is its value where it is not NULL: only a
        // non-null column is that literal on every row.
        for key in keys.iter_mut() {
            if key.probe.as_column().is_some() && !key.probe.nullable() {
                if let Some(literal) = key.probe.known_literal().cloned() {
                    key.probe = Sql::literal((*literal).clone());
                }
            }
        }
        let Some(alias) = target.alias.clone().or_else(|| match &target.relation {
            RelationRef::Cte(name) => Some(name.clone()),
            _ => None,
        }) else {
            continue;
        };
        let Some(facts) = present.get(&alias).or_else(|| optional.get(&alias)) else { continue };
        let constant = |key: &JoinKey| {
            let probe = key.probe.constant().cloned().or_else(|| {
                key.probe.known_literal().filter(|_| !key.probe.nullable()).map(|literal| (**literal).clone())
            });
            let target = facts.get(&key.column).and_then(|facts| facts.constant.as_deref().cloned());
            probe.is_some() && probe == target
        };
        if keys.iter().any(|key| !constant(key)) {
            keys.retain(|key| !constant(key));
        }
        // `IS NOT DISTINCT FROM` and `=` agree where one side is never NULL.
        for key in keys.iter_mut() {
            let target = facts.get(&key.column).is_some_and(|facts| facts.nonnull);
            if key.null_safe && (target || !key.probe.nullable()) {
                key.null_safe = false;
            }
        }
    }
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
    let mut rewrite = Sql::column_mapper(map);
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

/// Whether the top-level conjuncts `conditions` keep only rows where the
/// column `name` of `relation` is not NULL: an `IS NOT NULL` test of it, a
/// comparison reading it or its equality to a literal. A select filtered by
/// them may state that output column non-null: its own SQL proves it.
pub(in crate::sql) fn excludes_null(conditions: &[Sql], relation: &str, name: &str) -> bool {
    let reads = |value: &Sql| {
        value.as_column().is_some_and(|column| column.relation == relation && column.name == name)
    };
    conditions.iter().any(|part| match part.0.as_ref() {
        Expression::Native(NativeOp::Predicates { and: true, .. }, parts)
        | Expression::Value(ValueOp::Boolean { and: true }, parts) => excludes_null(parts, relation, name),
        Expression::Value(ValueOp::Equal(false), sides) => matches!(
            sides.as_slice(),
            [left, right] if (reads(left) && right.constant().is_some())
                || (reads(right) && left.constant().is_some())
        ),
        _ => conjunct_facts(part)
            .iter()
            .any(|(column, _)| column.relation == relation && column.name == name),
    })
}

fn conjunct_facts(part: &Sql) -> Vec<(ColumnRef, Option<Arc<Literal>>)> {
    // A typing annotation of a column reads that column.
    let column = |value: &Sql| value.as_column().filter(|column| !column.relation.is_empty()).cloned();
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
                (*operator == Operator::Equal && literal.exact()).then(|| Arc::new(literal.clone()))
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
    let exact = |literal: &Arc<Literal>| literal.exact();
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
    if select.from_may_be_absent() {
        // Either side can be the missing one, so no column witnesses a row.
        return groups;
    }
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
            JoinClause::Cross(_) | JoinClause::Role(_) | JoinClause::On { .. } | JoinClause::Equal { inner: true, .. } => {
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
            JoinClause::Temporal { .. } | JoinClause::Full { .. } => {}
        }
    }
    groups
}

/// The rows of this select that left joins may miss, for the one presence
/// guard rule (`presence.rs`).
struct JoinRows {
    groups: HashMap<(String, String), Absent>,
}

impl JoinRows {
    fn row_of(&self, value: &Sql) -> Option<&Absent> {
        let mut value = value;
        loop {
            match value.0.as_ref() {
                Expression::Column(column) => {
                    return self.groups.get(&(column.relation.clone(), column.name.clone()))
                }
                Expression::Value(ValueOp::Scalar { .. } | ValueOp::Cast(_), parts)
                | Expression::Native(NativeOp::Cast(_) | NativeOp::Parenthesized, parts) => value = &parts[0],
                _ => return None,
            }
        }
    }
}

impl super::presence::Rows for JoinRows {
    type Row = usize;

    fn witness(&self, tested: &Sql) -> Option<usize> {
        self.row_of(tested)?.witness
    }

    fn null_without(&self, value: &Sql, row: &usize) -> bool {
        self.row_of(value).is_some_and(|absent| absent.rows.contains(row))
    }
}

/// The select without presence guards of rows its left joins may miss.
fn without_presence_guards(mut select: Select, known: &HashMap<String, Facts>, rows: &mut usize) -> Select {
    let groups = absent_columns(&select, known, rows);
    if groups.is_empty() {
        return select;
    }
    let rows = JoinRows { groups };
    select.expressions_mut(super::presence::without_presence_guards(&rows));
    select
}

#[cfg(test)]
mod empty_tests {
    use super::*;

    #[test]
    fn a_union_drops_a_branch_that_reads_no_rows() {
        let mut none = Select::new(vec![Sql::column("t", "a", PhysicalType::Int, true).aliased("a")]);
        none.from = Some(From::aliased(RelationRef::Table("input".into()), "t"));
        none.clauses.push(Clause::Where(vec![Sql::bool(false)]));
        let reads = |relation: &str| {
            let mut select = Select::new(vec![Sql::column(relation, "a", PhysicalType::Int, true).aliased("a")]);
            select.from = Some(From::plain(RelationRef::Cte(relation.into())));
            select.query()
        };
        let mut some = Select::new(vec![Sql::column("t", "a", PhysicalType::Int, true).aliased("a")]);
        some.from = Some(From::aliased(RelationRef::Table("input".into()), "t"));
        let ctes = vec![
            ("none".to_owned(), none.query()),
            ("some".to_owned(), some.query()),
            ("both".to_owned(), Query::union(vec![reads("none"), reads("some")])),
        ];
        let output = reads("both");
        let (ctes, _) = simplify_with_facts(ctes, output).unwrap();
        assert!(matches!(ctes[2].1 .0.as_ref(), Node::Select(_)), "one branch remains");
        // An aggregate without keys has a row even over no input.
        let mut total = Select::new(vec![Sql::column("none", "a", PhysicalType::Int, true).group_aggregate().aliased("n")]);
        total.from = Some(From::plain(RelationRef::Cte("none".into())));
        assert!(!select_is_empty(&total, &HashSet::from(["none".to_owned()])));
    }
}

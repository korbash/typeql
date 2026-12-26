//! Place repeated expressions that can be read unconditionally on their
//! row population (architecture §3.10, «Нормализация»).
use super::super::numbered_name;
use super::*;

/// A heuristic bound on the width of one select, not a guarantee: a join
/// on a plain column of an earlier joined relation needs no stage of its
/// own, but a chain of such joins starts a new stage past this many joins in
/// the select. It keeps long chains readable and within the 64 tables per
/// select of the SQLite test adapter; independent joins are not limited.
const JOINS_PER_SELECT: usize = 32;

/// Names of the columns a stage adds to rows it keeps whole. The columns of
/// those rows are not known where the stage is formed, so the added names
/// are ones no relation column has.
const ADDED_KEY: &str = "__typeql_stage_key_";
const ADDED_CARRIED: &str = "__typeql_stage_column_";

/// Carry the columns needed above a lookup boundary alongside its computed
/// probes. The caller chooses the scope and predicates before projecting.
pub(super) struct LookupProjection {
    carried: BTreeMap<ColumnRef, String>,
    operands: BTreeMap<Sql, String>,
    /// The input rows the reader projects whole (`rows.*`): the stage keeps
    /// every column of theirs under its own name.
    whole: Option<String>,
}

impl LookupProjection {
    pub(super) fn new(read: Vec<ColumnRef>, operands: BTreeMap<Sql, String>) -> Self {
        let reserved = operands.values().cloned().collect();
        Self {
            carried: carried_names(read, &reserved),
            operands,
            whole: None,
        }
    }

    /// The projection of a stage whose reader projects the rows `whole`
    /// whole. The stage is those rows with columns added, so it keeps their
    /// alias: their columns are read as before, and only the columns of the
    /// other inputs are carried, under names no column of a relation has.
    fn extending(whole: &str, read: Vec<ColumnRef>, operands: BTreeMap<Sql, String>) -> Self {
        let carried = read
            .into_iter()
            .filter(|column| column.relation != whole)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .enumerate()
            .map(|(index, column)| (column, numbered_name(ADDED_CARRIED, index + 1)))
            .collect();
        Self {
            carried,
            operands,
            whole: Some(whole.to_owned()),
        }
    }

    pub(super) fn mapper<'a>(&'a self, alias: &'a str) -> impl FnMut(&mut Sql) + 'a {
        Sql::column_mapper(move |column| {
            self.carried.get(column).map(|name| column.at(alias, name))
        })
    }

    pub(super) fn stage(
        self,
        select: &mut Select,
        preceding: Vec<JoinClause>,
        conditions: Vec<Sql>,
    ) -> Select {
        let mut projection = self.whole.iter().map(|rows| Sql::all_columns(rows)).collect::<Vec<_>>();
        projection.extend(
            self.carried
                .into_iter()
                .map(|(column, name)| column.at(&column.relation, &column.name).aliased(&name)),
        );
        projection.extend(
            self.operands
                .into_iter()
                .map(|(value, name)| value.aliased(&name)),
        );
        let mut stage = Select::new(projection);
        stage.from = select.from.take();
        stage.joins = preceding;
        if !conditions.is_empty() {
            stage.clauses.push(Clause::Where(conditions));
        }
        stage
    }
}

/// Project lookup operands before joining. If an operand reads a prior
/// lookup, only the columns still used above that lookup cross the new
/// relation boundary.
pub(in crate::sql) fn finish_select(
    mut select: Select,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
    temporal_lookup: &mut dyn FnMut(
        RelationRef,
        RelationRef,
        &[String],
        crate::formula::AsofFallback,
        PhysicalType,
    ) -> Result<RelationRef>,
) -> Result<Query> {
    select.prune_lookups();
    if select.joins.is_empty() {
        return Ok(select.query());
    }
    // A key that its literals reduce to a column is that column: it needs
    // no projection before the join, and joining on it starts no stage.
    for join in &mut select.joins {
        for key in join.equality_keys() {
            let decided = key.probe.decided();
            if decided.as_column().is_some() {
                key.probe = decided;
            }
        }
    }

    if select
        .from
        .as_ref()
        .and_then(|from| from.alias.as_ref())
        .is_none()
    {
        return Err(crate::CoreError::Internal(
            "lookup query has no named input relation".into(),
        ));
    }

    split_roles(&mut select, cte, temporal_lookup)?;

    let mut stage_index = 0;
    while let Some(position) = {
        let mut joined = HashSet::new();
        let mut index = 0;
        select.joins.iter_mut().position(|join| {
            index += 1;
            let new_stage = matches!(join, JoinClause::Temporal { .. })
                || join.equality_keys().iter().any(|key| {
                    // A column of an earlier joined relation is already a
                    // column of these rows: `ON` reads it, up to a bound on
                    // the length of such a chain in one select (databases
                    // bound the tables of one join; SQLite: 64). A computed
                    // key gets its column on the rows before the join.
                    let mut dependent = false;
                    key.probe.visit_columns(&mut |column| {
                        dependent |= joined.contains(&column.relation);
                    });
                    match key.probe.as_column() {
                        Some(_) => dependent && index > JOINS_PER_SELECT,
                        None => dependent || key.probe.physical() != PhysicalType::Variant,
                    }
                });
            if let Some(alias) = join.alias() {
                joined.insert(alias.to_owned());
            }
            new_stage
        })
    } {
        stage_index += 1;
        let mut stage_alias = numbered_name("p", stage_index);
        let mut following = select.joins.split_off(position);
        // Rows projected whole (`rows.*`) cross the stage whole: their
        // columns are not known here, so the stage is those rows with the
        // keys added and the reader's `rows.*` reads the stage.
        let mut whole = select.projection.iter().filter_map(|item| match item.0.as_ref() {
            Expression::AllColumns(rows) => Some(rows.clone()),
            _ => None,
        });
        let whole = match (whole.next(), whole.next()) {
            (rows, None) => rows,
            _ => {
                return Err(crate::CoreError::Internal(
                    "a lookup stage below several whole rows".into(),
                ))
            }
        };
        let scope = select
            .from
            .iter()
            .filter_map(|from| from.alias.as_deref())
            .chain(select.joins.iter().filter_map(JoinClause::alias))
            .collect::<HashSet<_>>();
        let whole = whole.filter(|rows| scope.contains(rows.as_str()));
        match &whole {
            Some(rows) => stage_alias = rows.clone(),
            None => {
                while scope.contains(stage_alias.as_str())
                    || following
                        .iter()
                        .any(|join| join.alias() == Some(&stage_alias))
                {
                    stage_alias.push('_');
                }
            }
        }
        let key_names = if whole.is_some() { ADDED_KEY } else { "k" };

        let mut temporal = None;
        let mut operands = BTreeMap::new();
        for join in &mut following {
            for key in join.equality_keys() {
                let mut available = true;
                key.probe.visit_columns(&mut |column| {
                    available &= scope.contains(column.relation.as_str())
                });
                if available
                    && key.probe.as_column().is_none()
                    && key.probe.physical() != PhysicalType::Variant
                {
                    let next = operands.len() + 1;
                    let name = operands
                        .entry(key.probe.clone())
                        .or_insert_with(|| numbered_name(key_names, next));
                    key.probe = Sql::column_like(&stage_alias, name, &key.probe);
                }
            }
        }

        // The value of a metric at a probe depends only on its observations
        // and fallback: every temporal lookup of this stage with the same
        // ones, whose probe the stage rows already have, reads one timeline.
        if let JoinClause::Temporal {
            target,
            probe,
            fallback,
        } = &following[0]
        {
            let (relation, fallback, carrier) = (target.relation.clone(), *fallback, probe.physical());
            let mut probes = Vec::new();
            for (index, join) in following.iter().enumerate() {
                let JoinClause::Temporal { target, probe, fallback: other } = join else { continue };
                let mut available = true;
                probe.visit_columns(&mut |column| available &= scope.contains(column.relation.as_str()));
                if target.relation != relation || *other != fallback || probe.physical() != carrier
                    || !(available || index == 0)
                {
                    continue;
                }
                let alias = target.alias.clone().ok_or_else(|| {
                    crate::CoreError::Internal("temporal lookup needs a target alias".into())
                })?;
                let column = operands
                    .entry(probe.clone())
                    .or_insert_with(|| match probes.len() {
                        0 => "__typeql_temporal_probe".to_owned(),
                        n => format!("__typeql_temporal_probe_{}", n + 1),
                    })
                    .clone();
                probes.push((index, alias, column));
            }
            temporal = Some((relation, fallback, carrier, probes));
        }
        let scope = scope.into_iter().map(str::to_owned).collect::<HashSet<_>>();
        let preceding = std::mem::replace(&mut select.joins, following);
        let conditions =
            select.take_input_conditions(&|column| scope.contains(column.relation.as_str()));
        let mut read = Vec::new();
        select.expressions().for_each(Sql::column_visitor(|column| {
            if scope.contains(column.relation.as_str()) {
                read.push(column.clone());
            }
        }));
        let projection = match &whole {
            Some(rows) => LookupProjection::extending(rows, read, operands),
            None => LookupProjection::new(read, operands),
        };
        select.expressions_mut(projection.mapper(&stage_alias));
        let stage = projection.stage(&mut select, preceding, conditions).query();
        let input = cte(&stage, "lookup_keys");
        if let Some((target, fallback, carrier, probes)) = temporal {
            let mut keys = probes.iter().map(|(_, _, column)| column.clone()).collect::<Vec<_>>();
            keys.dedup();
            let values = temporal_lookup(input.clone(), target, &keys, fallback, carrier)?;
            for (index, target_alias, key) in probes {
                select.joins[index] = JoinClause::equal(
                    values.clone(),
                    &target_alias,
                    Sql::column(&stage_alias, &key, carrier, true),
                    "__key",
                );
            }
        }
        select.from = Some(From::aliased(input, &stage_alias));
    }

    Ok(select.query())
}

/// The rows of each role of a product are found before the sets are formed.
/// A lookup belongs to the role whose rows its key reads (directly or through
/// another lookup of that role); a condition reading only one role's rows
/// belongs to it as well. A role with lookups becomes a stage of its own,
/// finished like any select, and the product pairs the stages, so a
/// condition between roles reads values already placed on their rows.
/// Lookups and conditions reading several roles stay with the pairs.
fn split_roles(
    select: &mut Select,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
    temporal_lookup: &mut dyn FnMut(
        RelationRef,
        RelationRef,
        &[String],
        crate::formula::AsofFallback,
        PhysicalType,
    ) -> Result<RelationRef>,
) -> Result<()> {
    if !select.joins.iter().any(|join| matches!(join, JoinClause::Role(_))) {
        return Ok(());
    }
    // The role of each alias: `None` for rows reading several roles (or none).
    let mut owner = HashMap::<String, Option<usize>>::new();
    let mut inputs = Vec::new();
    if let Some(alias) = select.from.as_ref().and_then(|from| from.alias.clone()) {
        owner.insert(alias, Some(0));
        inputs.push(None);
    }
    let role_of = |value: &Sql, owner: &HashMap<String, Option<usize>>| {
        let mut role = None;
        let mut single = true;
        value.visit_columns(&mut |column| match owner.get(&column.relation) {
            Some(Some(found)) if role.is_none() || role == Some(*found) => role = Some(*found),
            _ => single = false,
        });
        role.filter(|_| single)
    };
    let mut members = vec![Vec::new()];
    for (index, join) in select.joins.iter_mut().enumerate() {
        let Some(alias) = join.alias().map(str::to_owned) else {
            continue;
        };
        if matches!(join, JoinClause::Role(_)) {
            owner.insert(alias, Some(members.len()));
            inputs.push(Some(index));
            members.push(Vec::new());
            continue;
        }
        let mut role = None;
        let mut single = matches!(join, JoinClause::Equal { .. } | JoinClause::Temporal { .. });
        join.expressions_mut(&mut |probe| {
            // A fallible key is computed only where its reader needs it.
            single &= !probe.row_may_raise() && !probe.contains_window();
            match role_of(probe, &owner) {
                Some(found) if role.is_none() || role == Some(found) => role = Some(found),
                _ => single = false,
            }
        });
        let role = role.filter(|_| single);
        if let Some(role) = role {
            members[role].push(index);
        }
        owner.insert(alias, role);
    }
    // A role read as a whole keeps its rows in the product.
    let mut whole = HashSet::new();
    for value in &select.projection {
        if let Expression::AllColumns(alias) = value.0.as_ref() {
            whole.insert(alias.clone());
        }
    }
    let staged = members
        .iter()
        .enumerate()
        .filter(|(role, joins)| {
            !joins.is_empty()
                && !owner
                    .iter()
                    .any(|(alias, owner)| *owner == Some(*role) && whole.contains(alias))
        })
        .map(|(role, _)| role)
        .collect::<Vec<_>>();
    if staged.is_empty() {
        return Ok(());
    }
    let mut names = owner.keys().cloned().collect::<HashSet<_>>();
    let mut moved = HashSet::new();
    let mut stages = Vec::new();
    for role in staged {
        // A fallible condition is evaluated only on the pairs its reader keeps.
        let mut conditions = Vec::new();
        for clause in &mut select.clauses {
            if let Clause::Where(predicates) = clause {
                predicates.retain(|predicate| {
                    let own = !predicate.row_may_raise()
                        && !predicate.contains_window()
                        && role_of(predicate, &owner) == Some(role);
                    if own {
                        conditions.push(predicate.clone());
                    }
                    !own
                });
            }
        }
        select
            .clauses
            .retain(|clause| !matches!(clause, Clause::Where(terms) if terms.is_empty()));
        let mut stage_alias = numbered_name("r", role + 1);
        while names.contains(&stage_alias) {
            stage_alias.push('_');
        }
        names.insert(stage_alias.clone());
        let input = match inputs[role] {
            None => select.from.clone(),
            Some(index) => Some(select.joins[index].target().clone()),
        };
        let joins = members[role]
            .iter()
            .map(|&index| select.joins[index].clone())
            .collect::<Vec<_>>();
        moved.extend(members[role].iter().copied());
        stages.push((role, stage_alias, input, joins, conditions));
    }
    select.joins = std::mem::take(&mut select.joins)
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !moved.contains(index))
        .map(|(_, join)| join)
        .collect();
    for (role, stage_alias, input, joins, conditions) in stages {
        let in_role = |column: &ColumnRef| owner.get(&column.relation) == Some(&Some(role));
        let mut read = Vec::new();
        select.expressions().for_each(Sql::column_visitor(|column| {
            if in_role(column) {
                read.push(column.clone());
            }
        }));
        let carried = carried_names(read, &HashSet::new());
        select.map_columns(|column| {
            carried.get(column).map(|name| column.at(&stage_alias, name))
        });
        let mut projection = carried
            .into_iter()
            .map(|(column, name)| column.at(&column.relation, &column.name).aliased(&name))
            .collect::<Vec<_>>();
        if projection.is_empty() {
            projection.push(Sql::int(1).aliased("c1"));
        }
        let mut stage = Select::new(projection);
        stage.from = input;
        stage.joins = joins;
        if !conditions.is_empty() {
            stage.clauses.push(Clause::Where(conditions));
        }
        let stage = finish_select(stage, cte, temporal_lookup)?;
        let rows = From::aliased(cte(&stage, "role_rows"), &stage_alias);
        match inputs[role] {
            None => select.from = Some(rows),
            Some(_) => {
                let position = select
                    .joins
                    .iter()
                    .position(|join| matches!(join, JoinClause::Role(target) if owner.get(target.alias.as_deref().unwrap_or_default()) == Some(&Some(role))))
                    .ok_or_else(|| crate::CoreError::Internal("product role without its rows".into()))?;
                select.joins[position] = JoinClause::Role(rows);
            }
        }
    }
    Ok(())
}

fn grouped(select: &Select) -> bool {
    select
        .clauses
        .iter()
        .any(|clause| matches!(clause, Clause::Group(_) | Clause::GroupingSets { .. }))
        || select.projection.iter().any(Sql::contains_group_aggregate)
}

#[cfg(test)]
pub(super) fn share_physical_expressions(
    ctes: Vec<(String, Query)>,
    output: Query,
) -> Result<(Vec<(String, Query)>, Query)> {
    share_for(ctes, output, Dialect::Snowflake)
}

/// Place common row expressions after physical layout, when a read of one
/// component is distinct from a read of its whole logical value.
pub(super) fn share_for(
    ctes: Vec<(String, Query)>,
    output: Query,
    dialect: Dialect,
) -> Result<(Vec<(String, Query)>, Query)> {
    let mut placed = Vec::new();
    let mut sequence = 0;
    let mut known = HashMap::<String, HashSet<String>>::new();
    let mut place = |query: Query,
                     exact: bool,
                     placed: &mut Vec<(String, Query)>,
                     known: &HashMap<String, HashSet<String>>| {
        // Branches of UNION ALL are read by position.
        let reading = match (exact, query.0.as_ref()) {
            (_, Node::Union { .. }) => Order::Branch,
            (true, _) => Order::Result,
            (false, _) => Order::Free,
        };
        query.try_rewrite_selects(&mut |select| {
            let mut cte = |query| {
                sequence += 1;
                let name = numbered_name("__typeql_value_", sequence);
                placed.push((name.clone(), query));
                RelationRef::Cte(name)
            };
            // SQLite cannot read an earlier output of the same SELECT.
            // Reuse the qualified stages already required for windows.
            match dialect {
                Dialect::Snowflake => place_select(select, reading, known, &mut cte),
                Dialect::Sqlite => place_by_depth(select, &mut cte),
            }
        })
    };
    for (name, query) in ctes {
        let query = place(query, false, &mut placed, &known)?;
        remember(&mut known, &name, &query);
        placed.push((name, query));
    }
    let output = place(output, true, &mut placed, &known)?;
    Ok((placed, output))
}

/// Whether repeating every shared value at each of its readers stays
/// within a small multiple of the expression graph.
fn expansion_is_small(roots: &[Sql], order: &[&Sql]) -> bool {
    // Reuse the charged postorder. A fixed cap below this threshold can
    // misclassify an exponentially expanding branch of a wide graph.
    let limit = order.len().saturating_mul(3).saturating_add(64);
    let mut sizes = HashMap::with_capacity(order.len());
    for value in order {
        let size = inputs(value).iter().fold(1usize, |total, child| {
            total.saturating_add(sizes[&child.1])
        });
        if size > limit {
            return false;
        }
        sizes.insert(value.1, size);
    }
    roots.iter().fold(0usize, |total, root| {
        total.saturating_add(sizes[&root.1])
    }) <= limit
}

#[test]
fn a_wide_graph_does_not_hide_an_exponential_branch() {
    let mut value = Sql::column("input", "x", PhysicalType::Int, true);
    for _ in 0..40 {
        value = Sql::binary(Operator::Add, value.clone(), value, false);
    }
    let root = Sql::native(
        NativeOp::Coalesce,
        std::iter::once(value).chain((0..1400).map(Sql::int)),
    );
    let mut order = Vec::new();
    postorder(&root, &mut HashSet::new(), &mut order).unwrap();
    assert!(!expansion_is_small(std::slice::from_ref(&root), &order));
}

fn remember(known: &mut HashMap<String, HashSet<String>>, name: &str, query: &Query) {
    if let Some(names) = query.output_names() {
        known.insert(
            name.to_owned(),
            names.into_iter().map(str::to_owned).collect(),
        );
    }
}

pub(super) fn inputs(value: &Sql) -> &[Sql] {
    match value.0.as_ref() {
        Expression::Alias { value, .. } | Expression::GroupAggregate(value) => {
            std::slice::from_ref(value)
        }
        Expression::Native(_, parts) | Expression::Value(_, parts) => parts,
        _ => &[],
    }
}

fn postorder<'a>(
    value: &'a Sql,
    seen: &mut HashSet<SqlId>,
    order: &mut Vec<&'a Sql>,
) -> Result<()> {
    if seen.insert(value.1) {
        crate::interrupt::planning_charge(1 + inputs(value).len())?;
        for child in inputs(value) {
            postorder(child, seen, order)?;
        }
        order.push(value);
    }
    Ok(())
}

fn simple_read(value: &Sql) -> bool {
    let literal = |part: &Sql| part.constant().is_some() || part.is_literal_null();
    let field = |part: &Sql| {
        matches!(
            part.0.as_ref(),
            Expression::Native(NativeOp::Call(Call::Get), parts)
                if matches!(parts.as_slice(), [source, field]
                    if source.as_column().is_some() && literal(field))
        )
    };
    let leaf = |part: &Sql| {
        part.as_column().is_some()
            || literal(part)
            || matches!(
                part.0.as_ref(),
                Expression::Native(NativeOp::Cast(_), parts)
                    if parts.len() == 1 && literal(&parts[0])
            )
    };
    if field(value) {
        return true;
    }
    match value.0.as_ref() {
        Expression::Value(ValueOp::IsNull(_), parts)
        | Expression::Native(
            NativeOp::IsNull { .. } | NativeOp::Unary { op: Unary::Not, .. },
            parts,
        ) => parts[0].as_column().is_some(),
        Expression::Value(ValueOp::Equal(_), parts)
        | Expression::Native(
            NativeOp::Binary {
                op:
                    Binary::NullSafe
                    | Binary::Operator(
                        Operator::Equal
                        | Operator::NotEqual
                        | Operator::Less
                        | Operator::LessEqual
                        | Operator::Greater
                        | Operator::GreaterEqual,
                    ),
                ..
            },
            parts,
        ) => parts.iter().all(leaf),
        _ => false,
    }
}

/// Children eligible for evaluation whenever the SQL expression is evaluated.
/// Native predicates permit eager evaluation of every operand.
fn strict_inputs(value: &Sql) -> &[Sql] {
    match value.0.as_ref() {
        Expression::Native(NativeOp::Case { .. } | NativeOp::Coalesce, parts) => {
            &parts[..parts.len().min(1)]
        }
        _ => inputs(value),
    }
}

fn aggregate(value: &Sql) -> bool {
    matches!(
        value.0.as_ref(),
        Expression::GroupAggregate(_)
            | Expression::Native(
                NativeOp::DistinctCount
                    | NativeOp::OrderedAggregate(_)
                    | NativeOp::Call(
                        Call::Count
                            | Call::Sum
                            | Call::Avg
                            | Call::Min
                            | Call::Max
                            | Call::Grouping
                    ),
                _,
            )
    )
}

fn window(value: &Sql) -> bool {
    matches!(
        value.0.as_ref(),
        Expression::Native(NativeOp::Window { .. }, _)
    )
}

/// A filter and a projection read different populations. A guarded filter
/// use cannot make a fallible projection value available before that filter.
fn common(order: &[&Sql], roots: &[Sql], filter: &[Sql], grouped: bool) -> HashSet<SqlId> {
    let mut counts = HashMap::<SqlId, u8>::new();
    for root in roots.iter().chain(filter) {
        let count = counts.entry(root.1).or_default();
        *count = (*count + 1).min(2);
    }

    let mut late = HashSet::new();
    for value in order {
        if aggregate(value)
            || (grouped && window(value))
            || inputs(value).iter().any(|child| late.contains(&child.1))
        {
            late.insert(value.1);
        }
    }

    let mut filter_uses = filter.iter().map(|value| value.1).collect::<HashSet<_>>();
    let mut filter_strict = filter_uses.clone();
    let mut strict = roots.iter().map(|value| value.1).collect::<HashSet<_>>();
    let mut selected = HashSet::new();
    for &value in order.iter().rev() {
        let id = value.1;
        if filter_uses.contains(&id) {
            filter_uses.extend(inputs(value).iter().map(|part| part.1));
        }
        if filter_strict.contains(&id) {
            filter_strict.extend(strict_inputs(value).iter().map(|part| part.1));
        }
        // SQL evaluates these operands on the input rows of the stage even
        // when a consumer of the resulting aggregate or window is guarded.
        if !grouped && window(value) {
            strict.insert(id);
        }
        if aggregate(value) || (!grouped && window(value)) {
            strict.extend(inputs(value).iter().map(|part| part.1));
        } else if strict.contains(&id) && !late.contains(&id) {
            strict.extend(strict_inputs(value).iter().map(|part| part.1));
        }

        let count = counts[&id];
        let count = if count > 1
            && value.row_dependent()
            && !late.contains(&id)
            && !simple_read(value)
            && (!value.may_raise()
                || filter_strict.contains(&id)
                || (!filter_uses.contains(&id) && strict.contains(&id)))
            && matches!(value.0.as_ref(), Expression::Native(op, _)
                if !matches!(op, NativeOp::Order { .. } | NativeOp::Parenthesized))
        {
            selected.insert(id);
            1
        } else {
            count
        };
        for child in inputs(value) {
            let reads = counts.entry(child.1).or_default();
            *reads = (*reads + count).min(2);
        }
    }
    selected
}

fn dependencies(
    value: &Sql,
    selected: &HashSet<SqlId>,
    seen: &mut HashSet<SqlId>,
    reads: &mut impl FnMut(&Sql),
) {
    if !seen.insert(value.1) {
        return;
    }
    if selected.contains(&value.1)
        || matches!(
            value.0.as_ref(),
            Expression::Column(_) | Expression::FlattenValue
        )
    {
        reads(value);
    } else {
        for input in inputs(value) {
            dependencies(input, selected, seen, reads);
        }
    }
}

fn replace_inputs(
    value: &Sql,
    named: &HashMap<SqlId, Sql>,
    renames: &BTreeMap<SqlId, (Sql, String, usize)>,
    alias: Option<&str>,
    memo: &mut HashMap<SqlId, Sql>,
) -> Sql {
    if let Some(column) = named.get(&value.1).or_else(|| memo.get(&value.1)) {
        return column.clone();
    }
    let result = match value.0.as_ref() {
        Expression::Column(_) | Expression::FlattenValue => alias
            .and_then(|alias| Some(Sql::column_like(alias, &renames.get(&value.1)?.1, value)))
            .unwrap_or_else(|| value.clone()),
        _ => value.map_inputs(|part| replace_inputs(part, named, renames, alias, memo)),
    };
    memo.insert(value.1, result.clone());
    result
}

/// Columns of the relations a select reads, as far as they are known.
/// A physical table may have columns that no binding mentions.
struct Inputs {
    columns: HashSet<String>,
    opaque: bool,
}

impl Inputs {
    fn of(select: &Select, known: &HashMap<String, HashSet<String>>) -> Self {
        let mut inputs = Self {
            columns: HashSet::new(),
            opaque: false,
        };
        for input in select
            .from
            .iter()
            .chain(select.joins.iter().map(JoinClause::target))
        {
            match &input.relation {
                RelationRef::Cte(name) => match known.get(name) {
                    Some(columns) => inputs.columns.extend(columns.iter().cloned()),
                    None => inputs.opaque = true,
                },
                _ => inputs.opaque = true,
            }
        }
        inputs
    }

    /// A lateral alias is read by its bare name. Snowflake resolves a bare
    /// name to an input column first, so the alias must not repeat one.
    fn fresh(&self, taken: &mut HashSet<String>) -> String {
        let prefix = if self.opaque { "__v" } else { "v" };
        let name = (1..)
            .map(|index| format!("{prefix}{index}"))
            .find(|name| !self.columns.contains(name) && !taken.contains(name))
            .unwrap();
        taken.insert(name.clone());
        name
    }
}

/// A reference to an earlier item of the same select list.
fn lateral(name: &str, value: &Sql) -> Sql {
    Sql::column_like("", name, value)
}

/// How the select list is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    /// By name: the list can carry extra columns in any order.
    Free,
    /// By position, as the query result.
    Result,
    /// By position, as a branch of UNION ALL. A lateral alias is not used
    /// there, so each branch stays a plain select list.
    Branch,
}

fn place_select(
    mut select: Select,
    reading: Order,
    known: &HashMap<String, HashSet<String>>,
    cte: &mut dyn FnMut(Query) -> RelationRef,
) -> Result<Query> {
    let mut filter = Vec::new();
    select.clauses.retain(|clause| {
        if let Clause::Where(terms) = clause {
            filter.extend(terms.iter().cloned());
            false
        } else {
            true
        }
    });
    let roots = select
        .projection
        .iter()
        .chain(select.clauses.iter().flat_map(Clause::expressions))
        .cloned()
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    for root in roots.iter().chain(&filter) {
        postorder(root, &mut seen, &mut order)?;
    }
    let grouped = grouped(&select);
    let selected = common(&order, &roots, &filter, grouped);
    if selected.is_empty() {
        if !filter.is_empty() {
            select.clauses.insert(0, Clause::Where(filter));
        }
        return Ok(select.query());
    }
    // Postorder: every value follows the values it reads.
    let definitions = order
        .iter()
        .copied()
        .filter(|value| selected.contains(&value.1))
        .cloned()
        .collect::<Vec<_>>();
    // No lateral alias is printed for a window or read by one. A shared
    // window keeps qualified reads by depth; a window that reads a shared
    // value reads it as a qualified column of the input layer.
    if definitions.iter().any(|value| value.any_node(window)) {
        if !filter.is_empty() {
            select.clauses.insert(0, Clause::Where(filter));
        }
        return place_by_depth(select, cte);
    }
    let window_reads_shared = roots.iter().chain(&filter).any(|root| {
        root.any_node(|node| {
            window(node)
                && self::inputs(node)
                    .iter()
                    .any(|part| part.any_node(|inner| selected.contains(&inner.1)))
        })
    });
    let inputs = Inputs::of(&select, known);
    let mut taken = select
        .projection
        .iter()
        .filter_map(|value| value.output_name().map(str::to_owned))
        .collect::<HashSet<_>>();

    // An output whose value is shared keeps its own name for it.
    let mut absorbed = HashMap::<SqlId, (usize, String)>::new();
    if !inputs.opaque {
        for (index, item) in select.projection.iter().enumerate() {
            if let Expression::Alias { name, value } = item.0.as_ref() {
                if selected.contains(&value.1) && !inputs.columns.contains(name) {
                    absorbed
                        .entry(value.1)
                        .or_insert_with(|| (index, name.clone()));
                }
            }
        }
    }
    // A select list read by position keeps its order: it can define the
    // shared values only if they are its own outputs, each after those it reads.
    let in_order = || {
        definitions
            .iter()
            .all(|value| absorbed.contains_key(&value.1))
            && select.projection.iter().enumerate().all(|(index, item)| {
                let mut ordered = true;
                let mut seen = HashSet::new();
                let own = match item.0.as_ref() {
                    Expression::Alias { value, .. } => value,
                    _ => item,
                };
                let mut check = |used: &Sql| {
                    ordered &= absorbed.get(&used.1).is_some_and(|(at, _)| *at < index)
                        || !selected.contains(&used.1);
                };
                if selected.contains(&own.1) {
                    for part in self::inputs(own) {
                        dependencies(part, &selected, &mut seen, &mut check);
                    }
                } else {
                    dependencies(own, &selected, &mut seen, &mut check);
                }
                ordered
            })
    };
    let single = !grouped
        && !window_reads_shared
        && match reading {
            Order::Free => true,
            Order::Result => in_order(),
            Order::Branch => false,
        };
    if !single
        && select.joins.is_empty()
        && filter.is_empty()
        // Repeating a window or an aggregate would repeat work on rows.
        && !definitions.iter().any(|value| value.any_node(|node| aggregate(node) || window(node)))
        && expansion_is_small(&roots, &order)
    {
        // A layer would only project its input: repeat the small values.
        return Ok(select.query());
    }
    if single {
        // One select: each shared value is an item of the select list,
        // read by later items and by WHERE through its alias.
        let mut named = HashMap::new();
        let mut memo = HashMap::new();
        let none = BTreeMap::new();
        let mut projection = Vec::new();
        for definition in &definitions {
            let name = match absorbed.get(&definition.1) {
                Some((_, name)) => name.clone(),
                None => inputs.fresh(&mut taken),
            };
            let value = replace_inputs(definition, &named, &none, None, &mut memo);
            named.insert(definition.1, lateral(&name, &value));
            projection.push(value.aliased(&name));
        }
        let skipped = absorbed
            .values()
            .map(|(index, _)| *index)
            .collect::<HashSet<_>>();
        if reading == Order::Result {
            // Every shared value is an output, already in dependency order.
            let mut by_index = definitions
                .iter()
                .zip(projection.drain(..))
                .map(|(value, item)| (absorbed[&value.1].0, item))
                .collect::<BTreeMap<_, _>>();
            for (index, item) in std::mem::take(&mut select.projection)
                .into_iter()
                .enumerate()
            {
                let item = by_index.remove(&index).unwrap_or_else(|| {
                    let rewritten = replace_inputs(&item, &named, &none, None, &mut memo);
                    match item.output_name() {
                        Some(name) if rewritten.output_name() != Some(name) => {
                            rewritten.aliased(name)
                        }
                        _ => rewritten,
                    }
                });
                projection.push(item);
            }
        }
        for (index, item) in std::mem::take(&mut select.projection)
            .into_iter()
            .enumerate()
        {
            if skipped.contains(&index) {
                continue;
            }
            let rewritten = replace_inputs(&item, &named, &none, None, &mut memo);
            projection.push(match item.output_name() {
                Some(name) if rewritten.output_name() != Some(name) => rewritten.aliased(name),
                _ => rewritten,
            });
        }
        // A join condition cannot read the select list.
        for clause in &mut select.clauses {
            if let Clause::Group(parts) | Clause::Order(parts) = clause {
                for part in parts {
                    *part = replace_inputs(part, &named, &none, None, &mut memo);
                }
            }
        }
        select.projection = projection;
        if !filter.is_empty() {
            let terms = filter
                .iter()
                .map(|term| replace_inputs(term, &named, &none, None, &mut memo))
                .collect();
            select.clauses.insert(0, Clause::Where(terms));
        }
        return Ok(select.query());
    }

    // The select list is fixed or grouped: one input layer computes the
    // shared values over the original rows and filter, and carries the
    // columns the select still reads directly.
    let mut layer_taken = HashSet::new();
    let mut named = HashMap::new();
    let mut memo = HashMap::new();
    let none = BTreeMap::new();
    let mut projection = Vec::new();
    let mut outer = HashMap::new();
    let alias = "v";
    for value in &definitions {
        // A shared output keeps its name across the layer.
        let name = match absorbed.get(&value.1) {
            Some((_, name)) if layer_taken.insert(name.clone()) => name.clone(),
            _ => inputs.fresh(&mut layer_taken),
        };
        let rewritten = replace_inputs(value, &named, &none, None, &mut memo);
        named.insert(value.1, lateral(&name, &rewritten));
        outer.insert(value.1, Sql::column_like(alias, &name, &rewritten));
        projection.push(rewritten.aliased(&name));
    }
    let mut carried = BTreeMap::<SqlId, (Sql, String, usize)>::new();
    let mut seen = HashSet::new();
    for root in &roots {
        dependencies(root, &selected, &mut seen, &mut |used| {
            if !selected.contains(&used.1) && !carried.contains_key(&used.1) {
                // A carried input column keeps its own name where it is free.
                let name = used
                    .as_column()
                    .map(|column| column.name.clone())
                    .filter(|name| !layer_taken.contains(name))
                    .unwrap_or_else(|| {
                        (1..)
                            .map(|index| format!("c{index}"))
                            .find(|name| !layer_taken.contains(name))
                            .unwrap()
                    });
                layer_taken.insert(name.clone());
                carried.insert(used.1, (used.clone(), name, 0));
            }
        });
    }
    projection.extend(
        carried
            .values()
            .map(|(value, name, _)| value.clone().aliased(name)),
    );
    let mut layer = Select::new(projection);
    layer.from = select.from.take();
    layer.joins = std::mem::take(&mut select.joins);
    if !filter.is_empty() {
        let terms = filter
            .iter()
            .map(|term| replace_inputs(term, &named, &none, None, &mut memo))
            .collect();
        layer.clauses.push(Clause::Where(terms));
    }
    let relation = cte(layer.query());

    let mut memo = HashMap::new();
    let projection = std::mem::take(&mut select.projection);
    select.expressions_mut(|value| {
        *value = replace_inputs(value, &outer, &carried, Some(alias), &mut memo);
    });
    select.projection = projection
        .iter()
        .map(|value| {
            let rewritten = replace_inputs(value, &outer, &carried, Some(alias), &mut memo);
            match value.output_name() {
                Some(name) if rewritten.output_name() != Some(name) => rewritten.aliased(name),
                _ => rewritten,
            }
        })
        .collect();
    select.from = Some(From::aliased(relation, alias));
    Ok(select.query())
}

/// Shared values around a window: one CTE per dependency depth, read by
/// qualified columns. A lateral alias is not printed for a window or for a
/// value that a window reads.
fn place_by_depth(mut select: Select, cte: &mut dyn FnMut(Query) -> RelationRef) -> Result<Query> {
    let mut filter = Vec::new();
    select.clauses.retain(|clause| {
        if let Clause::Where(terms) = clause {
            filter.extend(terms.iter().cloned());
            false
        } else {
            true
        }
    });
    let roots = select
        .projection
        .iter()
        .chain(select.clauses.iter().flat_map(Clause::expressions))
        .cloned()
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    for root in roots.iter().chain(&filter) {
        postorder(root, &mut seen, &mut order)?;
    }
    let selected = common(&order, &roots, &filter, grouped(&select));
    if selected.is_empty() {
        if !filter.is_empty() {
            select.clauses.insert(0, Clause::Where(filter));
        }
        return Ok(select.query());
    }

    let definitions = order
        .into_iter()
        .filter(|value| selected.contains(&value.1))
        .map(|value| {
            let mut reads = Vec::new();
            let mut seen = HashSet::new();
            for part in inputs(value) {
                dependencies(part, &selected, &mut seen, &mut |used| {
                    reads.push(used.clone())
                });
            }
            (value, reads)
        })
        .collect::<Vec<_>>();

    let mut filter_reads = Vec::new();
    let mut seen = HashSet::new();
    for term in &filter {
        dependencies(term, &selected, &mut seen, &mut |used| {
            filter_reads.push(used.clone())
        });
    }
    let mut before = filter_reads
        .iter()
        .filter(|value| selected.contains(&value.1))
        .map(|value| value.1)
        .collect::<HashSet<_>>();
    for (value, reads) in definitions.iter().rev() {
        if before.contains(&value.1) {
            before.extend(
                reads
                    .iter()
                    .map(|part| part.1)
                    .filter(|id| selected.contains(id)),
            );
        }
    }

    let mut depths = HashMap::<SqlId, usize>::new();
    let mut filter_level = 0;
    for (value, reads) in &definitions {
        if before.contains(&value.1) {
            let level = reads
                .iter()
                .filter_map(|read| depths.get(&read.1))
                .map(|level| level + 1)
                .max()
                .unwrap_or(0);
            depths.insert(value.1, level);
            filter_level = filter_level.max(level + 1);
        }
    }

    let mut levels = BTreeMap::<usize, Vec<(SqlId, Sql)>>::new();
    let mut raw = BTreeMap::<SqlId, (Sql, String, usize)>::new();
    let mut last = HashMap::<SqlId, usize>::new();
    for (value, reads) in definitions {
        let level = *depths.entry(value.1).or_insert(filter_level);
        let level = reads
            .iter()
            .filter_map(|read| depths.get(&read.1))
            .map(|depth| depth + 1)
            .fold(level, usize::max);
        depths.insert(value.1, level);
        for child in &reads {
            mark_read(child, &selected, level, &mut raw, &mut last);
        }
        levels
            .entry(level)
            .or_default()
            .push((value.1, value.clone()));
    }

    if !filter.is_empty() {
        levels.entry(filter_level).or_default();
        for used in &filter_reads {
            mark_read(used, &selected, filter_level, &mut raw, &mut last);
        }
    }
    let mut seen = HashSet::new();
    for root in &roots {
        dependencies(root, &selected, &mut seen, &mut |used| {
            mark_read(used, &selected, usize::MAX, &mut raw, &mut last);
        });
    }
    let mut alias = "v".to_owned();
    while raw
        .values()
        .any(|(value, _, _)| value.as_column().is_some_and(|c| c.relation == alias))
    {
        alias.push('_');
    }

    let mut input = Select::new(Vec::new());
    input.from = select.from.take();
    input.joins = std::mem::take(&mut select.joins);
    let mut named = HashMap::new();
    let mut carried = BTreeMap::<String, (Sql, usize)>::new();
    for (level, values) in levels {
        let source = (level != 0).then_some(alias.as_str());
        let mut projection = raw
            .values()
            .filter(|(_, _, last)| *last > level)
            .map(|(value, name, _)| {
                let carried = source.map_or_else(
                    || value.clone(),
                    |source| Sql::column_like(source, name, value),
                );
                carried.aliased(name)
            })
            .collect::<Vec<_>>();
        carried.retain(|name, (column, used)| {
            if *used <= level {
                return false;
            }
            projection.push(column.clone().aliased(name));
            true
        });
        let mut memo = HashMap::new();
        if level == filter_level && !filter.is_empty() {
            let terms = std::mem::take(&mut filter)
                .iter()
                .map(|term| replace_inputs(term, &named, &raw, source, &mut memo))
                .collect();
            input.clauses.push(Clause::Where(terms));
        }
        for (id, value) in values {
            let value = replace_inputs(&value, &named, &raw, source, &mut memo);
            let name = numbered_name("v", named.len() + 1);
            let column = Sql::column_like(&alias, &name, &value);
            if let Some(&used) = last.get(&id) {
                carried.insert(name.clone(), (column.clone(), used));
            }
            named.insert(id, column);
            projection.push(value.aliased(&name));
        }
        if projection.is_empty() {
            projection.push(Sql::int(1).aliased("__row"));
        }
        input.projection = projection;
        let relation = cte(input.query());
        input = Select::new(Vec::new());
        input.from = Some(From::aliased(relation, &alias));
    }

    let mut memo = HashMap::new();
    let projection = std::mem::take(&mut select.projection);
    select.expressions_mut(|value| {
        *value = replace_inputs(value, &named, &raw, Some(&alias), &mut memo);
    });
    select.projection = projection
        .iter()
        .map(|value| {
            let rewritten = replace_inputs(value, &named, &raw, Some(&alias), &mut memo);
            match value.output_name() {
                Some(name) if rewritten.output_name() != Some(name) => rewritten.aliased(name),
                _ => rewritten,
            }
        })
        .collect();
    select.from = input.from;
    Ok(select.query())
}

fn mark_read(
    value: &Sql,
    selected: &HashSet<SqlId>,
    level: usize,
    raw: &mut BTreeMap<SqlId, (Sql, String, usize)>,
    last: &mut HashMap<SqlId, usize>,
) {
    if !selected.contains(&value.1) {
        let next = raw.len() + 1;
        let (_, _, used) = raw
            .entry(value.1)
            .or_insert_with(|| (value.clone(), numbered_name("c", next), level));
        *used = (*used).max(level);
    } else {
        let used = last.entry(value.1).or_default();
        *used = (*used).max(level);
    }
}

/// The values of `target` (`__key`, `__value`) at the latest key at or
/// before each key of `input` (or the earliest later one with `Next`).
pub(in crate::sql) fn temporal_lookup(
    input: RelationRef,
    target: RelationRef,
    keys: &[String],
    fallback: crate::formula::AsofFallback,
    key_carrier: PhysicalType,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
) -> RelationRef {
    // The distinct probes of every key column, grouped once over all of
    // them: a value probed by two columns is one point of the timeline.
    let (input, key) = match keys {
        [key] => (input, key.clone()),
        _ => {
            let columns = keys
                .iter()
                .map(|key| {
                    let mut select = Select::new(vec![
                        Sql::column("p", key, key_carrier, true).aliased("__key"),
                    ]);
                    select.from = Some(From::aliased(input.clone(), "p"));
                    select.query()
                })
                .collect();
            (cte(&Query::union(columns), "probes"), "__key".to_owned())
        }
    };
    let probe = Sql::column("p", &key, key_carrier, true);
    let mut probes = Select::new(vec![
        probe.clone().aliased("__key"),
        Sql::null().aliased("__observation"),
        Sql::bool(true).aliased("__probe"),
    ]);
    probes.from = Some(From::aliased(input, "p"));
    probes.clauses.push(Clause::Group(vec![probe.clone()]));
    probes
        .clauses
        .push(Clause::Where(vec![probe.is_null(true)]));
    let mut probe_selects = vec![probes.query()];

    let key = Sql::column("o", "__key", key_carrier, true);
    let value = Sql::logical_column("o", "__value");
    let mut observations = Select::new(vec![key.clone(), value.clone()]);
    observations.from = Some(From::aliased(target, "o"));
    observations
        .clauses
        .push(Clause::Where(vec![key.is_null(true), value.is_null(true)]));
    let observations = cte(&observations.query(), "observations");

    let key = Sql::column("o", "__key", key_carrier, true);
    let mut observed = Select::new(vec![
        key.clone(),
        key.aliased("__observation"),
        Sql::bool(false).aliased("__probe"),
    ]);
    observed.from = Some(From::aliased(observations.clone(), "o"));
    probe_selects.push(observed.query());
    let union = Query::union(probe_selects);

    let key = Sql::column("t", "__key", key_carrier, false);
    let probe = Sql::column("t", "__probe", PhysicalType::Bool, false);
    let observation = Sql::column("t", "__observation", key_carrier, true);
    let previous = Sql::window(
        None,
        vec![Sql::call(Call::Max, [observation.clone()])],
        vec![],
        vec![key.clone()],
        true,
    );
    let selected = match fallback {
        crate::formula::AsofFallback::None => previous,
        crate::formula::AsofFallback::Next => Sql::native(
            NativeOp::Coalesce,
            [
                previous,
                Sql::window(
                    None,
                    vec![Sql::call(Call::Min, [observation])],
                    vec![],
                    vec![],
                    false,
                ),
            ],
        ),
    };
    let selected = Sql::value(ValueOp::WindowResult, [selected]);
    let mut align = Select::new(vec![key, probe, selected.aliased("__selected")]);
    align.from = Some(From::aliased(cte(&union, "timeline"), "t"));

    let mut result = Select::new(vec![
        Sql::column("p", "__key", key_carrier, false),
        Sql::logical_column("o", "__value"),
    ]);
    result.from = Some(From::aliased(cte(&align.query(), "asof_keys"), "p"));
    result.joins.push(JoinClause::equal(
        observations,
        "o",
        Sql::column("p", "__selected", key_carrier, true),
        "__key",
    ));
    result.clauses.push(Clause::Where(vec![Sql::column(
        "p",
        "__probe",
        PhysicalType::Bool,
        false,
    )]));
    cte(&result.query(), "asof")
}

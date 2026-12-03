//! Repeated row subexpressions are computed once, in a stage under the
//! select that reads them (architecture §3.10, «Нормализация»).
use super::super::numbered_name;
use super::SharedKey;
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Declarations {
    visits: HashMap<*const Expression, u8>,
    reads: HashMap<SharedKey, usize>,
    order: Vec<(SharedKey, Sql)>,
}

impl Declarations {
    fn read(&mut self, value: &Sql) {
        if let Expression::Shared(key, definition) = value.0.as_ref() {
            let reads = self.reads.entry(key.clone()).or_default();
            *reads += 1;
            if *reads == 1 {
                self.read(definition);
                self.order.push((key.clone(), definition.clone()));
            }
            return;
        }
        let visits = self.visits.entry(Arc::as_ptr(&value.0)).or_default();
        if *visits >= 2 {
            return;
        }
        *visits += 1;
        match value.0.as_ref() {
            Expression::Alias { value, .. } | Expression::GroupAggregate(value) => self.read(value),
            Expression::Native(_, inputs) | Expression::Value(_, inputs) => {
                for input in inputs {
                    self.read(input);
                }
                if matches!(value.0.as_ref(), Expression::Value(ValueOp::JsonScalar, _))
                    && inputs[0].physical() == PhysicalType::Variant
                {
                    self.read(&inputs[1]);
                }
            }
            _ => {}
        }
    }
}

fn needs_column(reads: &HashMap<SharedKey, usize>, key: &SharedKey, value: &Sql) -> bool {
    reads.get(key).copied().unwrap_or_default() > 1
        && value.row_dependent()
        && value.as_column().is_none()
        && !value.contains_group_aggregate()
}

fn row_inputs(
    value: &Sql,
    bound: &HashSet<SharedKey>,
    column: &mut impl FnMut(&ColumnRef),
    shared: &mut impl FnMut(&SharedKey),
) {
    let mut pending = vec![value];
    let mut seen = HashSet::new();
    while let Some(value) = pending.pop() {
        if !seen.insert(Arc::as_ptr(&value.0)) {
            continue;
        }
        match value.0.as_ref() {
            Expression::Column(input) => column(input),
            Expression::Shared(key, _) if bound.contains(key) => shared(key),
            Expression::Alias { value, .. }
            | Expression::Shared(_, value)
            | Expression::GroupAggregate(value) => pending.push(value),
            Expression::Value(_, inputs) | Expression::Native(_, inputs) => {
                pending.extend(inputs.iter().rev());
            }
            _ => {}
        }
    }
}

/// Bind declared components as soon as all of their input rows are available.
/// Later lookup probes and guards read these columns across the join boundary.
fn share_available_components(
    select: &mut Select,
    before: usize,
    overflowable: &dyn Fn(usize) -> bool,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
) -> bool {
    let scope = select
        .from
        .iter()
        .filter_map(|from| from.alias.as_deref())
        .chain(select.joins[..before].iter().filter_map(JoinClause::alias))
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let mut declared = Declarations::default();
    select.expressions_mut(|value| declared.read(value));
    let mut definitions = BTreeMap::<SharedKey, Sql>::new();
    for join in &mut select.joins[before..] {
        join.expressions_mut(&mut |expression| {
            expression.visit_shared(&mut HashSet::new(), &mut |key, value| {
                if !matches!(key, SharedKey::Component(_))
                    || !needs_column(&declared.reads, &key, value)
                    || value.contains_window()
                {
                    return;
                }
                let mut available = true;
                value.visit_columns(&mut |column| available &= scope.contains(&column.relation));
                if available {
                    definitions.entry(key).or_insert_with(|| value.clone());
                }
            });
        });
    }
    if definitions.is_empty() {
        return false;
    }
    let following = select.joins.split_off(before);
    let preceding = std::mem::replace(&mut select.joins, following);
    let mut alias = "g".to_owned();
    while scope.contains(&alias) || select.joins.iter().any(|join| join.alias() == Some(&alias)) {
        alias.push('_');
    }
    let columns = definitions
        .iter()
        .enumerate()
        .map(|(i, (key, value))| {
            (
                key.clone(),
                Sql::column_like(&alias, &numbered_name("g", i + 1), value),
            )
        })
        .collect::<HashMap<_, _>>();
    select
        .expressions_mut(|value| *value = value.replace_shared(&|key| columns.get(&key).cloned()));
    let mut carried = BTreeMap::<ColumnRef, String>::new();
    select.expressions_mut(|value| {
        value.visit_columns(&mut |column| {
            if scope.contains(&column.relation) {
                let next = carried.len() + 1;
                carried
                    .entry(column.clone())
                    .or_insert_with(|| numbered_name("c", next));
            }
        })
    });
    let mut projection = carried
        .iter()
        .map(|(column, name)| column.at(&column.relation, &column.name).aliased(name))
        .collect::<Vec<_>>();
    for (key, value) in definitions {
        let column = columns[&key].as_column().expect("declared guard column");
        projection.push(value.aliased(&column.name));
    }
    select.expressions_mut(|value| {
        value.map_columns(&|column| carried.get(column).map(|name| column.at(&alias, name)))
    });
    let mut input = Select::new(projection);
    input.from = select.from.take();
    input.joins = preceding;
    let input = share_row_expressions(input, overflowable, cte);
    select.from = Some(From::aliased(cte(&input, "guard_input"), &alias));
    true
}

/// Project lookup operands before joining. If an operand reads a prior
/// lookup, only the columns still used above that lookup cross the new
/// relation boundary.
pub(in crate::sql) fn finish_select(
    mut select: Select,
    overflowable: &dyn Fn(usize) -> bool,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
    temporal_lookup: &mut dyn FnMut(
        RelationRef,
        RelationRef,
        &str,
        crate::formula::AsofFallback,
        PhysicalType,
    ) -> Result<RelationRef>,
) -> Result<Query> {
    select.prune_lookups();
    if select.joins.is_empty() {
        return Ok(share_row_expressions(select, overflowable, cte));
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

    let mut stage_index = 0;
    while let Some(position) = select.joins.iter_mut().position(|join| {
        matches!(join, JoinClause::Temporal { .. })
            || join.equality_keys().iter().any(|key| {
                key.probe.as_column().is_none() && key.probe.physical() != PhysicalType::Variant
            })
    }) {
        let position = if share_available_components(&mut select, position, overflowable, cte) {
            0
        } else {
            position
        };
        stage_index += 1;
        let mut stage_alias = numbered_name("p", stage_index);
        let mut following = select.joins.split_off(position);
        let scope = select
            .from
            .iter()
            .filter_map(|from| from.alias.as_deref())
            .chain(select.joins.iter().filter_map(JoinClause::alias))
            .collect::<HashSet<_>>();
        while scope.contains(stage_alias.as_str())
            || following
                .iter()
                .any(|join| join.alias() == Some(&stage_alias))
        {
            stage_alias.push('_');
        }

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
                        .or_insert_with(|| numbered_name("k", next));
                    key.probe = Sql::column_like(&stage_alias, name, &key.probe);
                }
            }
        }

        if let JoinClause::Temporal {
            target,
            probe,
            fallback,
        } = &following[0]
        {
            let alias = target.alias.clone().ok_or_else(|| {
                crate::CoreError::Internal("temporal lookup needs a target alias".into())
            })?;
            let column = "__typeql_temporal_probe";
            operands.insert(probe.clone(), column.to_owned());
            temporal = Some((
                target.relation.clone(),
                alias,
                *fallback,
                column,
                probe.physical(),
            ));
        }
        let scope = scope.into_iter().map(str::to_owned).collect::<HashSet<_>>();
        let preceding = std::mem::replace(&mut select.joins, following);
        let conditions =
            select.take_input_conditions(&|column| scope.contains(column.relation.as_str()));
        let mut carried = BTreeMap::<ColumnRef, String>::new();
        select.expressions_mut(|expression| {
            expression.visit_columns(&mut |column| {
                if scope.contains(column.relation.as_str()) {
                    let next = carried.len() + 1;
                    carried
                        .entry(column.clone())
                        .or_insert_with(|| numbered_name("c", next));
                }
            });
        });
        select.expressions_mut(|expression| {
            expression.map_columns(&|column| {
                carried
                    .get(column)
                    .map(|name| column.at(&stage_alias, name))
            });
        });

        let mut projection = carried
            .into_iter()
            .map(|(column, name)| column.at(&column.relation, &column.name).aliased(&name))
            .collect::<Vec<_>>();
        projection.extend(
            operands
                .into_iter()
                .map(|(value, name)| value.aliased(&name)),
        );
        let mut stage = Select::new(projection);
        stage.from = select.from.take();
        stage.joins = preceding;
        if !conditions.is_empty() {
            stage.clauses.push(Clause::Where(conditions));
        }
        let stage = share_row_expressions(stage, overflowable, cte);
        let input = cte(&stage, "lookup_keys");
        if let Some((target, target_alias, fallback, key, carrier)) = temporal {
            let values = temporal_lookup(input.clone(), target, key, fallback, carrier)?;
            select.joins[0] = JoinClause::equal(
                values,
                &target_alias,
                Sql::column(&stage_alias, key, carrier, true),
                "__key",
            );
        }
        select.from = Some(From::aliased(input, &stage_alias));
    }

    Ok(share_row_expressions(select, overflowable, cte))
}

/// Each subexpression marked shared that the projection reads more than
/// once becomes a column of a stage CTE. `overflowable` names the shared
/// values that may fail (arithmetic): such a value is materialized only where
/// every row requires it, or under the guard of all of its uses.
pub(in crate::sql) fn share_row_expressions(
    mut select: Select,
    overflowable: &dyn Fn(usize) -> bool,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
) -> Query {
    let mut declarations = Declarations::default();
    for value in select
        .projection
        .iter()
        .chain(select.clauses.iter().flat_map(Clause::expressions))
    {
        declarations.read(value);
    }
    let Declarations {
        reads: counts,
        order,
        ..
    } = declarations;
    let may_fail = |key: &SharedKey| match key {
        SharedKey::Planned(key)
        | SharedKey::GuardedPlanned(key, _)
        | SharedKey::VersionedPlanned(key, _) => overflowable(*key),
        _ => false,
    };
    let mut required = HashSet::new();
    let row_stage = !select
        .clauses
        .iter()
        .any(|clause| matches!(clause, Clause::Group(_)));
    let mut guarded = HashMap::<SharedKey, Option<Sql>>::new();
    if order
        .iter()
        .any(|(key, _)| counts[key] > 1 && may_fail(key))
    {
        let mut memo = HashMap::new();
        // Component definitions are explicit evaluation sites. Their builders
        // already retained the selecting CASE; use the existing placement rule
        // on those definitions, rather than rediscovering guards in formatting.
        let mask = |key| match key {
            SharedKey::Component(_) => {
                Some(Sql::column("component", "value", PhysicalType::Text, true))
            }
            _ => None,
        };
        let mut sites = select.projection.iter().cloned().collect::<Vec<_>>();
        sites.extend(order.iter().filter_map(|(key, value)| {
            matches!(key, SharedKey::Component(_)).then(|| value.clone())
        }));
        for value in &sites {
            required.extend(value.replace_shared(&mask).required_shared(&mut memo, None));
            let mut arms = Vec::new();
            let mut at = value;
            let mut selected = None;
            while let Some((guard, arm)) = at.guarded_arm() {
                let guard = match selected {
                    Some(outer) => Sql::case([(outer, guard.clone())], Sql::bool(false)),
                    None => guard.clone(),
                };
                let mut keys = arm.required_shared(&mut HashMap::new(), Some(&guard));
                guard.visit_shared(&mut HashSet::new(), &mut |key, _| {
                    keys.remove(&key);
                });
                selected = Some(guard.clone());
                arms.push((guard, keys));
                at = arm;
            }
            value.visit_shared(&mut HashSet::new(), &mut |key, _| {
                if counts[&key] == 1 || !may_fail(&key) {
                    return;
                }
                // A filtered projection can contain a nullable reference's
                // own CASE. Demand belongs to the first enclosing arm that
                // requires this value, under every preceding selecting test.
                let condition = arms
                    .iter()
                    .find(|(_, keys)| keys.contains(&key))
                    .map(|(guard, _)| guard.clone());
                guarded
                    .entry(key.clone())
                    .and_modify(|known| {
                        if *known != condition {
                            *known = None;
                        }
                    })
                    .or_insert(condition);
            });
        }
        for clause in &select.clauses {
            for expression in clause.expressions() {
                expression.visit_shared(&mut HashSet::new(), &mut |key, _| {
                    guarded.remove(&key);
                });
            }
        }
    }
    // Builders explicitly declare constructed values; no size threshold or
    // structural hunt is needed. Ordinary cell markers keep their old policy.
    let order = order
        .into_iter()
        .filter(|(key, value)| {
            needs_column(&counts, key, value)
                && (!may_fail(key)
                    || required.contains(key)
                    || guarded.get(key).is_some_and(Option::is_some))
        })
        .collect::<Vec<_>>();
    if order.is_empty() {
        return select.query();
    }
    let mut relations = HashSet::new();
    select.expressions_mut(|value| {
        value.visit_columns(&mut |column| {
            relations.insert(column.relation.clone());
        })
    });
    let mut row_name = "r".to_owned();
    let mut suffix = 0;
    while relations.contains(&row_name) {
        suffix += 1;
        row_name = numbered_name("r", suffix);
    }
    let row_alias = row_name.as_str();
    let declared = order
        .iter()
        .map(|(key, _)| key.clone())
        .collect::<HashSet<_>>();
    let mut input = Select::new(Vec::new());
    input.from = select.from.take();
    input.joins = std::mem::take(&mut select.joins);
    if row_stage {
        select.clauses.retain_mut(|clause| {
            if let Clause::Where(terms) = clause {
                let mut early = Vec::new();
                terms.retain(|term| {
                    let mut reads_declared = false;
                    row_inputs(term, &declared, &mut |_| {}, &mut |_| reads_declared = true);
                    if !reads_declared {
                        early.push(term.clone());
                    }
                    reads_declared
                });
                if !early.is_empty() {
                    input.clauses.push(Clause::Where(early));
                }
                !terms.is_empty()
            } else {
                true
            }
        });
    }
    let mut defined = HashMap::<SharedKey, Sql>::new();
    let mut levels = BTreeMap::<usize, Vec<(SharedKey, Sql)>>::new();
    let mut depths = HashMap::<SharedKey, usize>::new();
    let mut last_column_use = BTreeMap::<ColumnRef, (String, usize)>::new();
    let mut last_shared_use = HashMap::<SharedKey, usize>::new();
    let mut column_names = HashMap::new();
    let mut read = |value: &Sql, at: usize| {
        row_inputs(
            value,
            &declared,
            &mut |column| {
                let next = column_names.len() + 1;
                let name = column_names
                    .entry(column.clone())
                    .or_insert_with(|| numbered_name("c", next));
                let entry = last_column_use
                    .entry(column.clone())
                    .or_insert((name.clone(), at));
                entry.1 = entry.1.max(at);
            },
            &mut |key| {
                let last = last_shared_use.entry(key.clone()).or_insert(at);
                *last = (*last).max(at);
            },
        );
    };
    for (key, value) in order {
        let value = match guarded.remove(&key).flatten() {
            Some(guard) if !required.contains(&key) => Sql::case([(guard, value)], Sql::null()),
            _ => value,
        };
        let mut depth = 0;
        row_inputs(&value, &declared, &mut |_| {}, &mut |child| {
            if let Some(level) = depths.get(child) {
                depth = depth.max(level + 1);
            }
        });
        read(&value, depth);
        depths.insert(key.clone(), depth);
        levels.entry(depth).or_default().push((key, value));
    }
    for value in select
        .projection
        .iter()
        .chain(select.clauses.iter().flat_map(Clause::expressions))
    {
        read(value, usize::MAX);
    }
    let rename = |column: &ColumnRef| {
        column_names
            .get(column)
            .map(|name| column.at(row_alias, name))
    };
    let mut carried = BTreeMap::new();
    for (column, (name, last)) in last_column_use {
        if last > 0 {
            carried.insert(name, (column, last));
        }
    }
    let mut carried_shared = BTreeMap::<String, (Sql, usize)>::new();
    for (depth, values) in levels {
        let mut projection = Vec::new();
        carried.retain(|name, (column, last)| {
            if *last <= depth {
                return false;
            }
            let value = if depth == 0 {
                column.at(&column.relation, &column.name)
            } else {
                column.at(row_alias, name)
            };
            projection.push(value.aliased(name));
            true
        });
        carried_shared.retain(|name, (column, last)| {
            if *last <= depth {
                return false;
            }
            projection.push(column.clone().aliased(name));
            true
        });
        for (key, value) in values {
            let mut value = value.replace_shared(&|child| defined.get(&child).cloned());
            if depth > 0 {
                value.map_columns(&rename);
            }
            let name = numbered_name("v", defined.len() + 1);
            let column = Sql::column_like(row_alias, &name, &value);
            if let Some(&last) = last_shared_use.get(&key) {
                carried_shared.insert(name.clone(), (column.clone(), last));
            }
            defined.insert(key, column);
            projection.push(value.aliased(&name));
        }
        input.projection = projection;
        let relation = cte(&input.query(), "row");
        input = Select::new(Vec::new());
        input.from = Some(From::aliased(relation, row_alias));
    }
    select.expressions_mut(|value| {
        *value = value.replace_shared(&|key| defined.get(&key).cloned());
        value.map_columns(&rename);
    });
    select.from = input.from;
    select.query()
}

/// The values of `target` (`__key`, `__value`) at the latest key at or
/// before each key of `input` (or the earliest later one with `Next`).
pub(in crate::sql) fn temporal_lookup(
    input: RelationRef,
    target: RelationRef,
    key: &str,
    fallback: crate::formula::AsofFallback,
    key_carrier: PhysicalType,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
) -> RelationRef {
    let probe = Sql::column("p", key, key_carrier, true);
    let mut probes = Select::new(vec![
        probe.clone().aliased("__key"),
        Sql::null().aliased("__observation"),
        Sql::bool(true).aliased("__probe"),
    ]);
    probes.from = Some(From::aliased(input, "p"));
    probes.distinct = true;
    probes
        .clauses
        .push(Clause::Where(vec![probe.is_null(true)]));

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
    let union = Query::union(vec![probes.query(), observed.query()], true);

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

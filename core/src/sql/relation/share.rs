//! Repeated row subexpressions are computed once, in a stage under the
//! select that reads them (architecture §3.10, «Нормализация»).
use super::super::numbered_name;
use super::*;
use std::collections::BTreeMap;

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

    let Some(alias) = select.from.as_ref().and_then(|from| from.alias.clone()) else {
        return Err("lookup query has no named input relation".into());
    };

    let mut input_columns = vec![Sql::all_columns(&alias)];
    let mut input_keys = HashMap::<Sql, Sql>::new();
    for join in &mut select.joins {
        for key in join.equality_keys() {
            // A composite probe is laid out (and projected) by the lowering.
            if key.probe.as_column().is_some() || key.probe.physical() == PhysicalType::Variant {
                continue;
            }
            let mut local = true;
            key.probe
                .visit_columns(&mut |column| local &= column.relation == alias);
            if local {
                let projected = input_keys.entry(key.probe.clone()).or_insert_with(|| {
                    let name = numbered_name("__typeql_lookup_key_", input_columns.len());
                    input_columns.push(key.probe.clone().aliased(&name));
                    Sql::column_like(&alias, &name, &key.probe)
                });
                key.probe = projected.clone();
            }
        }
    }
    if !input_keys.is_empty() {
        let mut keys = Select::new(input_columns);
        keys.from = select.from.take();
        select.from = Some(From::aliased(cte(&keys.query(), "lookup_keys"), &alias));
    }

    let mut stage_index = 0;
    while let Some(position) = select.joins.iter_mut().position(|join| {
        matches!(join, JoinClause::Temporal { .. })
            || join.equality_keys().iter().any(|key| {
                key.probe.as_column().is_none() && key.probe.physical() != PhysicalType::Variant
            })
    }) {
        stage_index += 1;
        let stage_alias = numbered_name("__typeql_lookup_input_", stage_index);
        let mut following = select.joins.split_off(position);
        let scope = select
            .from
            .iter()
            .filter_map(|from| from.alias.as_deref())
            .chain(select.joins.iter().filter_map(JoinClause::alias))
            .collect::<HashSet<_>>();

        let mut temporal = None;
        let mut operands = BTreeMap::new();
        for key in following[0].equality_keys() {
            if key.probe.as_column().is_none() && key.probe.physical() != PhysicalType::Variant {
                let next = operands.len() + 1;
                let name = operands
                    .entry(key.probe.clone())
                    .or_insert_with(|| numbered_name("__typeql_lookup_key_", next));
                key.probe = Sql::column_like(&stage_alias, name, &key.probe);
            }
        }

        if let JoinClause::Temporal {
            target,
            probe,
            fallback,
        } = &following[0]
        {
            let alias = target
                .alias
                .clone()
                .ok_or("temporal lookup needs a target alias")?;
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
        let mut carried = BTreeMap::<ColumnRef, String>::new();
        select.expressions_mut(|expression| {
            expression.visit_columns(&mut |column| {
                if scope.contains(column.relation.as_str()) {
                    let next = carried.len() + 1;
                    carried
                        .entry(column.clone())
                        .or_insert_with(|| numbered_name("__typeql_input_column_", next));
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
        let input = cte(&stage.query(), "lookup_keys");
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
fn share_row_expressions(
    mut select: Select,
    overflowable: &dyn Fn(usize) -> bool,
    cte: &mut dyn FnMut(&Query, &str) -> RelationRef,
) -> Query {
    let mut seen = HashSet::new();
    let mut counts = HashMap::<usize, usize>::new();
    let mut order = Vec::new();
    for value in &select.projection {
        value.visit_shared(&mut seen, &mut |key, value| {
            let uses = counts.entry(key).or_default();
            if *uses == 0 {
                order.push((key, value.clone()));
            }
            *uses += 1;
        });
    }
    let mut required = HashSet::new();
    let row_stage = !select
        .clauses
        .iter()
        .any(|clause| matches!(clause, Clause::Group(_)));
    let mut guarded = HashMap::<usize, Option<Sql>>::new();
    if row_stage
        && order
            .iter()
            .any(|(key, _)| counts[key] > 1 && overflowable(*key))
    {
        let mut memo = HashMap::new();
        for value in &select.projection {
            required.extend(value.required_shared(&mut memo));
            let arm = value.guarded_arm().map(|(guard, arm)| {
                let mut keys = arm.required_shared(&mut memo);
                guard.visit_shared(&mut HashSet::new(), &mut |key, _| {
                    keys.remove(&key);
                });
                (guard, keys)
            });
            value.visit_shared(&mut HashSet::new(), &mut |key, _| {
                if counts[&key] == 1 || !overflowable(key) {
                    return;
                }
                let condition = arm
                    .as_ref()
                    .filter(|(_, keys)| keys.contains(&key))
                    .map(|(guard, _)| (*guard).clone());
                guarded
                    .entry(key)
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
    // Arithmetic can overflow. A materialized value must be required on
    // every row, or remain under the same guard at all of its uses.
    order.retain(|(key, _)| {
        counts[key] > 1
            && (!overflowable(*key)
                || required.contains(key)
                || guarded.get(key).is_some_and(Option::is_some))
    });
    if order.is_empty() {
        return select.query();
    }
    let mut relations = HashSet::new();
    select.expressions_mut(|value| {
        value.visit_columns(&mut |column| {
            relations.insert(column.relation.clone());
        })
    });
    let mut row_name = "__typeql_row_input".to_owned();
    let mut suffix = 0;
    while relations.contains(&row_name) {
        suffix += 1;
        row_name = numbered_name("__typeql_row_input_", suffix);
    }
    let row_alias = row_name.as_str();
    let mut names = BTreeMap::<ColumnRef, String>::new();
    let mut fields = Vec::new();
    let mut carry = |column: &ColumnRef| {
        let next = names.len() + 1;
        names.entry(column.clone()).or_insert_with(|| {
            let name = numbered_name("__typeql_src_", next);
            fields.push(column.at(&column.relation, &column.name).aliased(&name));
            name
        });
    };
    select
        .projection
        .iter()
        .for_each(|value| value.visit_columns(&mut carry));
    for clause in &select.clauses {
        clause
            .expressions()
            .iter()
            .for_each(|value| value.visit_columns(&mut carry));
    }
    if fields.is_empty() {
        fields.push(Sql::int(1).aliased("__row"));
    }
    let mut input = Select::new(fields);
    input.from = select.from.take();
    input.joins = std::mem::take(&mut select.joins);
    if row_stage && order.iter().any(|(key, _)| overflowable(*key)) {
        select.clauses.retain(|clause| {
            if matches!(clause, Clause::Where(_)) {
                input.clauses.push(clause.clone());
                false
            } else {
                true
            }
        });
    }
    let mut input = cte(&input.query(), "expression_input");
    let rename = |column: &ColumnRef| names.get(column).map(|name| column.at(row_alias, name));
    let mut defined = HashMap::<usize, Sql>::new();
    for (key, value) in order {
        let value = match guarded.remove(&key).flatten() {
            Some(guard) if !required.contains(&key) => Sql::case([(guard, value)], Sql::null()),
            _ => value,
        };
        let mut value = value.replace_shared(&|child| defined.get(&child).cloned());
        value.map_columns(&rename);
        let name = numbered_name("__typeql_expression_", key);
        defined.insert(key, Sql::column_like(row_alias, &name, &value));
        let mut stage = Select::new(vec![Sql::all_columns(row_alias), value.aliased(&name)]);
        stage.from = Some(From::aliased(input, row_alias));
        input = cte(&stage.query(), "shared_expression");
    }
    select.expressions_mut(|value| {
        *value = value.replace_shared(&|key| defined.get(&key).cloned());
        value.map_columns(&rename);
    });
    select.from = Some(From::aliased(input, row_alias));
    select.query()
}

/// Composite lowering introduces scalar cases after logical row placement.
/// Reuse the row placement pass for repeated, total physical cases.
pub(super) fn physical_expressions(
    ctes: Vec<(String, Query)>,
    query: Query,
) -> (Vec<(String, Query)>, Query) {
    fn lower(query: &Query, result: &mut Vec<(String, Query)>, serial: &mut usize) -> Query {
        query.map_selects(&mut |mut select| {
            let mut identities = HashMap::<Sql, usize>::new();
            select.expressions_mut(|expression| {
                *expression = expression.rewrite(&mut |value| {
                    if !matches!(
                        value.0.as_ref(),
                        Expression::Value(ValueOp::Case, _)
                            | Expression::Native(NativeOp::Case { .. }, _)
                    ) || value.may_raise()
                        || value.contains_group_aggregate()
                        || value.contains_window()
                    {
                        return None;
                    }
                    let next = identities.len() + 1;
                    let key = *identities.entry(value.clone()).or_insert(next);
                    Some(value.clone().shared(key))
                });
            });
            let query = share_row_expressions(select, &|_| false, &mut |query, _| {
                *serial += 1;
                let name = format!("__typeql_physical_{serial}");
                result.push((name.clone(), query.clone()));
                RelationRef::Cte(name)
            });
            match query.0.as_ref() {
                Node::Select(select) => select.clone(),
                _ => unreachable!("row placement returns a select"),
            }
        })
    }
    let mut result = Vec::new();
    let mut serial = 0;
    for (name, input) in ctes {
        let input = lower(&input, &mut result, &mut serial);
        result.push((name, input));
    }
    let query = lower(&query, &mut result, &mut serial);
    (result, query)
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

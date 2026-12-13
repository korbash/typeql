//! Candidate keys are a set, observations are a bag. Restrict a group
//! before aggregation only on its own typed key, never on an event ID.
use super::*;
use crate::sql::relation::{Clause, Expression, JoinClause, JoinKey, NativeOp, ValueOp};

/// Group just the candidate keys so that matching them cannot multiply
/// facts. Unit has an empty key and is present iff the relation has a row.
pub(super) fn keys(ctes: &mut Ctes, input: &Candidates, columns: &[Column]) -> Result<Candidates> {
    let mut group = Vec::new();
    let mut projection = Vec::new();
    for key in &input.keys {
        let (_, _, carrier) = columns
            .iter()
            .find(|c| &c.0 == key)
            .ok_or_else(|| CoreError::from(format!("missing refresh key {key}")))?;
        let value = Sql::column("candidate", key, *carrier, true);
        group.push(value.clone());
        projection.push(value.aliased(key));
    }
    let mut select = Select::new(projection);
    select.from = Some(From::aliased(input.relation.clone(), "candidate"));
    if group.is_empty() {
        select.projection.push(Sql::int(1).aliased("__row"));
        select.clauses.push(Clause::Limit(1));
    } else {
        select.clauses.push(Clause::Group(group));
    }
    Ok(Candidates {
        relation: append(ctes, select.query()),
        keys: input.keys.clone(),
    })
}

fn value<'a>(select: &'a Select, name: &str) -> Option<&'a Sql> {
    select.projection.iter().find_map(|v| match v.0.as_ref() {
        Expression::Alias { name: field, value } if name == field => Some(value),
        Expression::Column(col) if col.name == name => Some(v),
        _ => None,
    })
}

fn join(select: &mut Select, input: &Candidates, probes: Vec<Sql>) {
    let target = From::aliased(input.relation.clone(), "__refresh_keys");
    select.joins.push(if input.keys.is_empty() {
        JoinClause::Cross(target)
    } else {
        JoinClause::Equal {
            target,
            keys: input
                .keys
                .iter()
                .zip(probes)
                .map(|(key, probe)| JoinKey {
                    column: key.clone(),
                    probe,
                    null_safe: true,
                })
                .collect(),
            inner: true,
        }
    });
}

fn window(select: &Select) -> bool {
    select.expressions().any(|value| {
        value.contains(|node| {
            matches!(
                node,
                Expression::Native(NativeOp::Window { .. }, _)
                    | Expression::Value(ValueOp::Window { .. } | ValueOp::WindowResult, _)
            )
        })
    })
}

/// Restrict the input of an unshared stage only if the projection reads
/// its grouping columns directly. A measure or arbitrary output predicate
/// is never a proof that a subset of the input suffices.
fn restrict_group(
    stages: &mut [(String, Query)],
    stage: &str,
    fields: &[String],
    input: &Candidates,
) -> bool {
    if fields.is_empty() {
        return false;
    }
    let Some((_, query)) = stages.iter_mut().find(|(name, _)| name == stage) else {
        return false;
    };
    let mut restricted = None;
    let mut count = 0;
    query.visit_selects(&mut |select| {
        count += 1;
        // A bounded ranking stage can also have GROUP BY. Filtering its
        // input would change which groups survive the ranking.
        if window(select)
            || select
                .clauses
                .iter()
                .any(|clause| !matches!(clause, Clause::Where(_) | Clause::Group(_)))
        {
            return;
        }
        let Some(group) = select.clauses.iter().find_map(|clause| match clause {
            Clause::Group(group) => Some(group),
            _ => None,
        }) else {
            return;
        };
        let Some(probes) = fields
            .iter()
            .map(|field| value(select, field).filter(|v| group.contains(v)).cloned())
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let mut select = select.clone();
        join(&mut select, input, probes);
        restricted = Some(select.query());
    });
    match (count, restricted) {
        (1, Some(result)) => {
            *query = result;
            true
        }
        _ => false,
    }
}

pub(super) fn apply(
    ctes: &mut Ctes,
    start: usize,
    query: Query,
    input: &Candidates,
    columns: &[Column],
) -> Result<Query> {
    // Never cut an inline window's partition or change the rows seen by
    // LIMIT. Restrict the completed rows in a separate select.
    let mut after = false;
    query.visit_selects(&mut |select| {
        after |= window(select)
            || select
                .clauses
                .iter()
                .any(|c| !matches!(c, Clause::Where(_)))
            || select.expressions().any(Sql::contains_group_aggregate);
    });
    if after {
        let mut select = Select::new(
            columns
                .iter()
                .map(|(name, _, kind)| Sql::column("finished", name, *kind, true).aliased(name))
                .collect(),
        );
        if select.projection.is_empty() {
            select.projection.push(Sql::int(1).aliased("__row"));
        }
        select.from = Some(From::aliased(append(ctes, query), "finished"));
        let probes = input
            .keys
            .iter()
            .map(|name| value(&select, name).unwrap().clone())
            .collect();
        join(&mut select, input, probes);
        return Ok(select.query());
    }

    let mut uses = BTreeMap::<String, usize>::new();
    for body in ctes[start..].iter().map(|(_, body)| body).chain([&query]) {
        body.visit_inputs(&mut |name| {
            *uses.entry(name.to_owned()).or_default() += 1;
        });
    }
    query.try_rewrite_selects(&mut |mut select| {
        let probes = input
            .keys
            .iter()
            .map(|key| {
                value(&select, key).cloned().ok_or_else(|| {
                    CoreError::Internal(format!("refresh projection lost key {key}"))
                })
            })
            .collect::<Result<Vec<_>>>()?;

        // An image owns the rows of its group stage. Matching the entire
        // candidate key there also restricts final membership, but other
        // populations can supply separate measures on the same keys.
        let mut restricted = false;
        if let Some(From {
            relation: RelationRef::Cte(name),
            alias: Some(alias),
        }) = &select.from
        {
            let fields = probes
                .iter()
                .map(|probe| {
                    probe
                        .as_column()
                        .filter(|col| &col.relation == alias)
                        .map(|col| col.name.clone())
                })
                .collect::<Option<Vec<_>>>();
            restricted = uses.get(name) == Some(&1)
                && fields
                    .is_some_and(|fields| restrict_group(&mut ctes[start..], name, &fields, input));
        }
        // A measure read by identity on another domain (e.g. User)
        // remains a left join. A missing group yields a null measure.
        for lookup in &select.joins {
            let JoinClause::Equal {
                target:
                    From {
                        relation: RelationRef::Cte(name),
                        ..
                    },
                keys,
                ..
            } = lookup
            else {
                continue;
            };
            if uses.get(name) != Some(&1) {
                continue;
            }
            if let Some(fields) = probes
                .iter()
                .map(|probe| {
                    keys.iter()
                        .find(|key| key.probe == *probe)
                        .map(|key| key.column.clone())
                })
                .collect::<Option<Vec<_>>>()
            {
                restrict_group(&mut ctes[start..], name, &fields, input);
            }
        }
        if !restricted {
            join(&mut select, input, probes);
        }
        Ok(select.query())
    })
}

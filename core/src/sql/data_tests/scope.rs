//! Independent verification scopes (materialization-refresh §9).
//!
//! A scope is computed from bags *before* applying the assertion. Group the
//! tagged snapshots by typed key and payload. A nonzero sum witnesses a
//! change in the multiplicity of that exact tuple, even if a different value
//! changed in the opposite direction. Only candidate keys are deduplicated.
//! Joining them back to the current input keeps every matching row.
//! This proof assumes exact comparison of physical representations and
//! unchanged comparison semantics certified by the interval verifier.
use super::{
    crosschecks::{Ctes, Rows},
    *,
};
use crate::formula::Operator;
use crate::sql::relation::{JoinClause, JoinKey};
use crate::storage::bindings::constraints::identity;

pub(crate) type Previous = Arc<BTreeMap<String, String>>;
type Field = (String, PhysicalType);

#[derive(Clone)]
pub(in crate::sql) struct PhysicalScope {
    current: String,
    old: String,
    fields: Vec<Field>,
    key_len: usize,
}

impl PhysicalScope {
    pub(super) fn plan(
        previous: &Previous,
        table: &TestRelation<'_>,
        query: Option<&TestQuery>,
    ) -> Result<Option<Self>> {
        if previous.is_empty() {
            return Ok(None);
        }
        let current = identity(table.representation)?;
        let Some(old) = previous.get(&current) else {
            return Ok(None);
        };
        let keys = match query {
            Some(TestQuery::Repeated { columns, .. }) => columns,
            _ => &table.key,
        };
        if keys.is_empty()
            || keys.iter().any(|key| {
                !table.columns.contains_key(key) || table.representation.unused.contains(key)
            })
        {
            return Ok(None);
        }
        // Selection predicates, row equations, and their independently
        // recovered operands can depend on any declared physical field.
        let mut fields = Vec::new();
        for name in keys
            .iter()
            .chain(table.columns.keys().filter(|name| !keys.contains(name)))
        {
            if table.representation.unused.contains(name) {
                continue;
            }
            let (ty, read) = untrusted_type(&table.columns[name])?;
            if read != crate::data_tests::ReadAs::Carrier {
                return Ok(None);
            }
            fields.push((name.clone(), PhysicalType::logical(&ty)?));
        }
        Ok(Some(Self {
            current,
            old: old.clone(),
            fields,
            key_len: keys.len(),
        }))
    }

    /// The caller has verified the pinned read, including all deferred
    /// sources. Restrict its raw rows before evaluating any checked expression.
    pub(in crate::sql) fn constrain(&self, ctes: &mut Ctes, output: &mut Query) -> Result<()> {
        let now = RelationRef::Table(self.current.clone());
        let keys = &self.fields[..self.key_len];
        let mut prefix = Vec::new();
        let delta = difference(
            &mut prefix,
            RelationRef::Table(self.old.clone()),
            now.clone(),
            &self.fields,
            self.key_len,
        );
        let candidates = candidate_keys(&mut prefix, vec![delta], keys);
        let scoped = restrict(&mut prefix, now, keys, &self.fields, &candidates);
        for body in ctes.iter_mut().map(|(_, q)| q).chain([output]) {
            *body = replace_tables(body, &|name| (name == self.current).then(|| scoped.clone()));
            let mut residual = false;
            body.visit_tables(&mut |_| residual = true);
            if residual {
                return Err(crate::CoreError::Internal(
                    "unscoped scan after verification planning".into(),
                ));
            }
        }
        prefix.append(ctes);
        *ctes = prefix;
        Ok(())
    }
}

fn replace_tables(query: &Query, replace: &impl Fn(&str) -> Option<RelationRef>) -> Query {
    query.map_selects(&mut |mut select| {
        let rename = |from: &mut From| {
            if let RelationRef::Table(name) = &from.relation {
                if let Some(relation) = replace(name) {
                    from.relation = relation;
                }
            }
        };
        select.from.iter_mut().for_each(rename);
        for join in &mut select.joins {
            match join {
                JoinClause::Cross(from)
                | JoinClause::Role(from)
                | JoinClause::Equal { target: from, .. }
                | JoinClause::On { target: from, .. }
                | JoinClause::Temporal { target: from, .. } => rename(from),
            }
        }
        select
    })
}

fn stage(ctes: &mut Ctes, role: &str, body: Query) -> RelationRef {
    let name = format!("verification_{role}_{}", ctes.len());
    ctes.push((name.clone(), body));
    RelationRef::Cte(name)
}

fn select(source: RelationRef, projection: Vec<Sql>) -> Select {
    let mut result = Select::new(projection);
    result.from = Some(From::aliased(source, "s"));
    result
}

fn column(field: &Field) -> Sql {
    Sql::column("s", &field.0, field.1, true)
}

fn alias(i: usize) -> String {
    format!("part_{i}")
}

fn group_fields(fields: &[Field]) -> Vec<Sql> {
    fields
        .iter()
        .enumerate()
        .map(|(i, (_, ty))| Sql::column("s", &alias(i), *ty, true))
        .collect()
}

fn projected(values: &[Sql]) -> Vec<Sql> {
    values
        .iter()
        .enumerate()
        .map(|(i, value)| value.clone().aliased(&alias(i)))
        .collect()
}

// The first key_len fields form the key. Include all remaining fields
// in the bag comparison but never use them for matching current rows.
fn difference(
    ctes: &mut Ctes,
    old: RelationRef,
    new: RelationRef,
    fields: &[Field],
    key_len: usize,
) -> Query {
    let tagged = |source, weight: i32| {
        let mut items = projected(&fields.iter().map(column).collect::<Vec<_>>());
        items.push(Sql::int(weight).aliased("weight"));
        select(source, items).query()
    };
    let both = stage(
        ctes,
        "both",
        Query::union(vec![tagged(old, -1), tagged(new, 1)], true),
    );
    let group = group_fields(fields);
    let mut items = projected(&group[..key_len]);
    let weight = Sql::column("s", "weight", PhysicalType::Int, false);
    items.push(
        Sql::call(Call::Sum, [weight])
            .group_aggregate()
            .aliased("balance"),
    );
    let mut counts = select(both, items);
    counts.clauses.push(Clause::Group(group));
    let counts = stage(ctes, "multiplicity", counts.query());
    let mut changed = select(counts, projected(&group_fields(&fields[..key_len])));
    changed.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::NotEqual,
        Sql::column("s", "balance", PhysicalType::Int, false),
        Sql::int(0),
        false,
    )]));
    changed.query()
}

fn candidate_keys(ctes: &mut Ctes, deltas: Vec<Query>, keys: &[Field]) -> RelationRef {
    let all = stage(ctes, "changes", Query::union(deltas, true));
    let key = group_fields(keys);
    let mut candidates = select(all, projected(&key));
    candidates.clauses.push(Clause::Group(key));
    stage(ctes, "keys", candidates.query())
}

fn key_join(candidates: &RelationRef, probes: Vec<Sql>) -> JoinClause {
    JoinClause::Equal {
        target: From::aliased(candidates.clone(), "changed"),
        keys: probes
            .into_iter()
            .enumerate()
            .map(|(i, probe)| JoinKey {
                probe,
                column: alias(i),
                null_safe: true,
            })
            .collect(),
        inner: true,
    }
}

fn restrict(
    ctes: &mut Ctes,
    current: RelationRef,
    keys: &[Field],
    fields: &[Field],
    candidates: &RelationRef,
) -> RelationRef {
    let mut rows = select(
        current,
        fields.iter().map(|f| column(f).aliased(&f.0)).collect(),
    );
    rows.joins
        .push(key_join(candidates, keys.iter().map(column).collect()));
    stage(ctes, "current", rows.query())
}

/// Duplicate the already independently planned inputs, changing only
/// physical versions and CTE names. No ordinary recovery is consulted.
fn history(ctes: &mut Ctes, previous: &Previous) -> Option<BTreeMap<String, RelationRef>> {
    let mut names = BTreeMap::new();
    let mut renamed = std::collections::BTreeSet::new();
    let mut old = Vec::new();
    for (name, body) in ctes.iter() {
        let mut complete = true;
        body.visit_tables(&mut |scan| complete &= previous.contains_key(scan));
        body.visit_inputs(&mut |input| complete &= names.contains_key(input));
        if !complete {
            return None;
        }
        let body = body.map_ctes(&|id| names.get(id).cloned());
        let body = replace_tables(&body, &|scan| {
            previous.get(scan).cloned().map(RelationRef::Table)
        });
        body.visit_tables(&mut |scan| complete &= !previous.contains_key(scan));
        body.visit_inputs(&mut |input| complete &= renamed.contains(input));
        if !complete {
            return None;
        }
        let next = stage(&mut old, "before", body);
        if let RelationRef::Cte(old_name) = &next {
            renamed.insert(old_name.clone());
        }
        names.insert(name.clone(), next);
    }
    ctes.extend(old);
    Some(names)
}

fn fields(rows: &Rows, reference: bool, guards: &[String]) -> Vec<Field> {
    let mut fields = rows.keys.clone();
    if let Some(value) = &rows.value {
        if reference {
            fields.insert(0, value.clone());
        } else {
            fields.push(value.clone());
        }
    }
    fields.extend(guards.iter().map(|n| (n.clone(), PhysicalType::Bool)));
    fields
}

/// Joint reference checks read several independent lookups. A change to
/// one target's multiplicity or typed identity affects all preimages on
/// both sides, even if the corresponding probe is itself unchanged.
pub(super) fn joined_rows(
    previous: &Previous,
    ctes: &mut Ctes,
    query: Query,
    key_len: usize,
) -> Result<Query> {
    if previous.is_empty() || key_len == 0 {
        return Ok(query);
    }
    query.try_rewrite_selects(&mut |mut check| {
        let mut rows = check.clone();
        let mut inputs = Vec::new();
        for item in &rows.projection {
            let crate::sql::relation::Expression::Alias { value, .. } = item.0.as_ref() else {
                return Ok(check.query());
            };
            inputs.push(value.clone());
        }
        for clause in std::mem::take(&mut rows.clauses) {
            let Clause::Where(terms) = clause else {
                return Ok(check.query());
            };
            for term in terms {
                term.visit_columns(&mut |col| {
                    let value = col.at(&col.relation, &col.name);
                    if !inputs.contains(&value) {
                        inputs.push(value);
                    }
                });
            }
        }
        if inputs.len() < key_len {
            return Ok(check.query());
        }
        rows.projection = projected(&inputs);
        let fields = inputs
            .iter()
            .enumerate()
            .map(|(i, v)| (alias(i), v.physical()))
            .collect::<Vec<_>>();
        let current = stage(ctes, "links", rows.query());
        let Some(old) = history(ctes, previous) else {
            ctes.pop();
            return Ok(check.query());
        };
        let RelationRef::Cte(name) = &current else {
            unreachable!()
        };
        let changes = difference(ctes, old[name].clone(), current, &fields, key_len);
        let candidates = candidate_keys(ctes, vec![changes], &fields[..key_len]);
        check
            .joins
            .push(key_join(&candidates, inputs[..key_len].to_vec()));
        Ok(check.query())
    })
}

/// A comparison uses both independently computed bags. A reference is
/// partitioned by the probed value, so a deleted target selects every
/// unchanged referencing row as well as both ends of a moved reference.
pub(super) fn comparison(
    previous: &Previous,
    ctes: &mut Ctes,
    actual: &mut Rows,
    expected: &mut Rows,
    guards: &[String],
    reference: bool,
) -> Result<()> {
    if previous.is_empty() {
        return Ok(());
    }
    let key_len = if reference { 1 } else { actual.keys.len() };
    let a = fields(actual, reference, &[]);
    let e = fields(expected, reference, guards);
    if key_len == 0
        || a.len() < key_len
        || e.len() < key_len
        || a[..key_len]
            .iter()
            .map(|f| f.1)
            .ne(e[..key_len].iter().map(|f| f.1))
    {
        return Ok(());
    }
    let (RelationRef::Cte(left), RelationRef::Cte(right)) = (&actual.source, &expected.source)
    else {
        return Ok(());
    };
    let narrow = if reference || !guards.is_empty() {
        None
    } else {
        Groups::trace(ctes, expected).and_then(|group| {
            let (query, fields) = group.members()?;
            let members = stage(ctes, "members", query);
            Some((group, members, fields))
        })
    };
    let Some(before) = history(ctes, previous) else {
        if narrow.is_some() {
            ctes.pop();
        }
        return Ok(());
    };
    let observed = difference(
        ctes,
        before[left].clone(),
        actual.source.clone(),
        &a,
        key_len,
    );
    let required = match &narrow {
        Some((_, members @ RelationRef::Cte(name), fields)) => {
            difference(ctes, before[name].clone(), members.clone(), fields, key_len)
        }
        _ => difference(
            ctes,
            before[right].clone(),
            expected.source.clone(),
            &e,
            key_len,
        ),
    };
    let candidates = candidate_keys(ctes, vec![observed, required], &a[..key_len]);
    actual.source = restrict(ctes, actual.source.clone(), &a[..key_len], &a, &candidates);
    expected.source = if let Some((group, _, _)) = narrow {
        group.recompute(ctes, &candidates)
    } else {
        restrict(
            ctes,
            expected.source.clone(),
            &e[..key_len],
            &e,
            &candidates,
        )
    };
    Ok(())
}

/// Where the independent output is a projection of grouped rows we can
/// derive the scope on the group's *input*, without computing both full
/// aggregates. A change to any input operand or its multiplicity selects
/// the group. Re-evaluation then reads all current members of that group.
struct Groups {
    select: Select,
    keys: Vec<Sql>,
    // Single-input projections above the group, outermost first.
    path: Vec<Query>,
}

impl Groups {
    fn trace(ctes: &Ctes, rows: &Rows) -> Option<Self> {
        use crate::sql::relation::Expression;
        let RelationRef::Cte(name) = &rows.source else {
            return None;
        };
        let mut next = name.clone();
        let mut path = Vec::new();
        let mut keys = rows
            .keys
            .iter()
            .map(|(n, ty)| Sql::column("", n, *ty, true))
            .collect::<Vec<_>>();
        let mut qualifier = String::new();
        for (name, body) in ctes.iter().rev() {
            if *name != next {
                continue;
            }
            let mut selects = Vec::new();
            body.visit_selects(&mut |s| selects.push(s.clone()));
            if selects.len() != 1 {
                return None;
            }
            let select = selects.pop()?;
            if select.distinct
                || select
                    .expressions()
                    .any(|e| e.contains_window() || e.reads_lookup())
                || select
                    .clauses
                    .iter()
                    .any(|c| !matches!(c, Clause::Where(_) | Clause::Group(_) | Clause::Order(_)))
            {
                return None;
            }
            let mut projection = BTreeMap::new();
            for entry in &select.projection {
                match entry.0.as_ref() {
                    Expression::Alias { name, value } => projection.insert(name, value),
                    Expression::Column(col) => projection.insert(&col.name, entry),
                    _ => return None,
                };
            }
            for key in &mut keys {
                let mut covered = true;
                key.visit_columns(&mut |c| {
                    covered &= c.relation == qualifier && projection.contains_key(&c.name)
                });
                if !covered {
                    return None;
                }
                Sql::column_mapper(|col| projection.get(&col.name).copied().cloned())(key);
                if key.contains_group_aggregate() || key.row_may_raise() {
                    return None;
                }
            }
            if select
                .clauses
                .iter()
                .any(|c| matches!(c,Clause::Group(parts) if !parts.is_empty()))
            {
                if select.joins.iter().any(|j| j.alias() == Some("changed"))
                    || select.from.as_ref().and_then(|f| f.alias.as_deref()) == Some("changed")
                    || keys
                        .iter()
                        .zip(&rows.keys)
                        .any(|(key, (_, ty))| key.physical() != *ty)
                {
                    return None;
                }
                return Some(Self { select, keys, path });
            }
            if !select.joins.is_empty() || select.expressions().any(Sql::contains_group_aggregate) {
                return None;
            }
            let input = select.from?;
            let RelationRef::Cte(source) = input.relation else {
                return None;
            };
            qualifier = input.alias.unwrap_or_else(|| source.clone());
            next = source;
            path.push(body.clone());
        }
        None
    }

    fn members(&self) -> Option<(Query, Vec<Field>)> {
        let mut rows = self.select.clone();
        let mut items = self.keys.clone();
        let mut lateral = false;
        for value in self.select.expressions() {
            value.visit_columns(&mut |col| {
                lateral |= col.relation.is_empty();
                let field = col.at(&col.relation, &col.name);
                if !items.contains(&field) {
                    items.push(field);
                }
            });
        }
        if lateral
            || items
                .iter()
                .any(|value| value.physical() == PhysicalType::Variant)
        {
            return None;
        }
        rows.clauses
            .retain(|clause| matches!(clause, Clause::Where(_)));
        rows.projection = projected(&items);
        let fields = items
            .iter()
            .enumerate()
            .map(|(i, value)| (alias(i), value.physical()))
            .collect();
        Some((rows.query(), fields))
    }

    fn recompute(mut self, ctes: &mut Ctes, candidates: &RelationRef) -> RelationRef {
        self.select.joins.push(key_join(candidates, self.keys));
        let mut source = stage(ctes, "groups", self.select.query());
        for body in self.path.into_iter().rev() {
            source = stage(ctes, "projection", body.map_ctes(&|_| Some(source.clone())));
        }
        source
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::relation;

    fn fixture(table: &str, aggregate: bool) -> (Query, Rows) {
        let key = Sql::column("s", "bucket", PhysicalType::Text, true);
        let value = Sql::column("s", "amount", PhysicalType::Int, true);
        let amount = if aggregate {
            Sql::call(Call::Sum, [value]).group_aggregate()
        } else {
            value
        };
        let mut rows = select(
            RelationRef::Table(table.into()),
            vec![key.clone().aliased("bucket"), amount.aliased("amount")],
        );
        if aggregate {
            rows.clauses.push(Clause::Group(vec![key]));
        }
        (
            rows.query(),
            Rows {
                source: RelationRef::Cte(format!("{table}_rows")),
                keys: vec![("bucket".into(), PhysicalType::Text)],
                value: Some(("amount".into(), PhysicalType::Int)),
            },
        )
    }

    #[test]
    fn changed_members_select_groups_before_the_reference_sum() -> Result<()> {
        relation::with_interning(|| {
            let (left, mut observed) = fixture("totals", false);
            let (right, mut expected) = fixture("deals", true);
            let mut ctes = vec![("totals_rows".into(), left), ("deals_rows".into(), right)];
            let mut previous = BTreeMap::from([("totals".into(), "old_totals".into())]);
            comparison(
                &Arc::new(previous.clone()),
                &mut ctes,
                &mut observed,
                &mut expected,
                &[],
                false,
            )?;
            assert_eq!(ctes.len(), 2, "absent history must retain the full plan");
            previous.insert("deals".into(), "old_deals".into());
            comparison(
                &Arc::new(previous),
                &mut ctes,
                &mut observed,
                &mut expected,
                &[],
                false,
            )?;
            let RelationRef::Cte(groups) = &expected.source else {
                unreachable!()
            };
            let (_, group) = ctes.iter().find(|(name, _)| name == groups).unwrap();
            group.visit_selects(&mut |s| {
                assert!(s.clauses.iter().any(|c| matches!(c, Clause::Group(_))));
                assert!(matches!(
                    s.joins.as_slice(),
                    [JoinClause::Equal { inner: true, .. }]
                ));
            });
            let bad = crosschecks::values(&mut ctes, &observed, &expected, None)?;
            let (details, summary) = crosschecks::render(&mut ctes, bad)?;
            for sql in [&details, &summary] {
                assert!(
                    sql.contains("old_deals")
                        && sql.contains("old_totals")
                        && sql.contains("UNION ALL"),
                    "{sql}"
                );
            }
            Ok(())
        })
    }

    #[test]
    fn changed_alternate_value_reads_all_current_rows_with_that_value() -> Result<()> {
        relation::with_interning(|| {
            let scope = PhysicalScope {
                current: "deals".into(),
                old: "old_deals".into(),
                fields: vec![
                    ("bucket".into(), PhysicalType::Text),
                    ("amount".into(), PhysicalType::Int),
                ],
                key_len: 1,
            };
            let mut ctes = Vec::new();
            let (mut current, _) = fixture("deals", false);
            scope.constrain(&mut ctes, &mut current)?;
            let sql = relation::print(&ctes, &current)?;
            assert!(
                sql.contains("INNER JOIN") && sql.contains("IS NOT DISTINCT FROM"),
                "{sql}"
            );
            Ok(())
        })
    }
}

//! Comparisons over independently pinned reads. Only scalar carriers enter
//! these joins. Domain, key roles and logical identity are checked upstream.
use super::*;
use crate::formula::Operator;
use crate::sql::relation::{self, Binary, JoinClause, JoinKey};
use crate::CoreError;

pub(in crate::sql) type Ctes = Vec<(String, Query)>;

pub(in crate::sql) struct Rows {
    pub(in crate::sql) source: RelationRef,
    pub(in crate::sql) keys: Vec<(String, PhysicalType)>,
    pub(in crate::sql) value: Option<(String, PhysicalType)>,
}

fn absent(why: &str) -> CoreError {
    CoreError::UnavailableReference(why.into())
}

fn cte(ctes: &mut Ctes, query: Query) -> RelationRef {
    let name = format!("comparison_{}", ctes.len());
    ctes.push((name.clone(), query));
    RelationRef::Cte(name)
}

fn select(source: &RelationRef, alias: &str, projection: Vec<Sql>) -> Select {
    let mut statement = Select::new(projection);
    statement.from = Some(From::aliased(source.clone(), alias));
    statement
}

fn count() -> Sql {
    Sql::call(Call::Count, [Sql::int(1)]).group_aggregate()
}

fn key_name(index: usize) -> String {
    format!("key_{}", index + 1)
}

impl Rows {
    fn keys_at(&self, alias: &str) -> Vec<Sql> {
        self.keys
            .iter()
            .map(|(name, kind)| Sql::column(alias, name, *kind, true))
            .collect()
    }
    fn value_at(&self, alias: &str) -> Result<Sql> {
        let (name, kind) = self
            .value
            .as_ref()
            .ok_or_else(|| absent("нет скалярного значения для сравнения"))?;
        Ok(Sql::column(alias, name, *kind, true))
    }
    fn compatible(&self, other: &Self) -> Result<()> {
        if self
            .keys
            .iter()
            .map(|(_, kind)| kind)
            .ne(other.keys.iter().map(|(_, kind)| kind))
        {
            return Err(absent("разные физические типы ключей"));
        }
        Ok(())
    }
}

fn labeled(keys: &[Sql]) -> Vec<Sql> {
    keys.iter()
        .enumerate()
        .map(|(i, k)| k.clone().aliased(&key_name(i)))
        .collect()
}

fn grouped(mut rows: Select, keys: Vec<Sql>) -> Query {
    if !keys.is_empty() {
        rows.clauses.push(Clause::Group(keys));
    }
    rows.query()
}

/// Count by typed key, keeping both directions including keys appearing on
/// only one side. A nullable tuple component stays in the GROUP BY.
pub(in crate::sql) fn coverage(
    ctes: &mut Ctes,
    actual: &Rows,
    expected: &Rows,
    optional: bool,
) -> Result<Query> {
    actual.compatible(expected)?;
    let side = |rows: &Rows, observed: bool| {
        let mut cols = labeled(&rows.keys_at("r"));
        cols.push(Sql::int(i32::from(observed)).aliased("observed"));
        cols.push(Sql::int(i32::from(!observed)).aliased("required"));
        select(&rows.source, "r", cols).query()
    };
    let both = cte(
        ctes,
        Query::union(vec![side(actual, true), side(expected, false)], true),
    );
    let keys = |alias: &str| {
        actual
            .keys
            .iter()
            .enumerate()
            .map(|(i, (_, kind))| Sql::column(alias, &key_name(i), *kind, true))
            .collect::<Vec<_>>()
    };
    let mut cols = labeled(&keys("u"));
    for name in ["observed", "required"] {
        let total = Sql::call(
            Call::Sum,
            [Sql::column("u", name, PhysicalType::Int, false)],
        )
        .group_aggregate();
        cols.push(Sql::native(relation::NativeOp::Coalesce, [total, Sql::int(0)]).aliased(name));
    }
    let counts = cte(ctes, grouped(select(&both, "u", cols), keys("u")));
    let mut projection = labeled(&keys("g"));
    let observed = Sql::column("g", "observed", PhysicalType::Int, false);
    let required = Sql::column("g", "required", PhysicalType::Int, false);
    projection.push(observed.clone().aliased("actual_count"));
    projection.push(required.clone().aliased("expected_count"));
    let mut query = select(&counts, "g", projection);
    query.clauses.push(Clause::Where(vec![Sql::predicates(
        false,
        true,
        [
            Sql::binary(
                if optional {
                    Operator::Greater
                } else {
                    Operator::NotEqual
                },
                observed,
                Sql::int(1),
                false,
            ),
            Sql::binary(Operator::NotEqual, required, Sql::int(1), false),
        ],
    )]));
    Ok(query.query())
}

// MIN is read only when COUNT(*) = 1. The count survives even when the
// sole value is NULL. No duplicate can multiply the other side of a join.
fn grouped_values(ctes: &mut Ctes, rows: &Rows) -> Result<RelationRef> {
    let keys = rows.keys_at("s");
    let mut cols = labeled(&keys);
    cols.push(count().aliased("multiplicity"));
    cols.push(
        Sql::call(Call::Min, [rows.value_at("s")?])
            .group_aggregate()
            .aliased("stored"),
    );
    Ok(cte(ctes, grouped(select(&rows.source, "s", cols), keys)))
}

fn cardinality(alias: &str) -> Sql {
    Sql::column(alias, "multiplicity", PhysicalType::Int, true)
}

fn one(alias: &str) -> Sql {
    Sql::binary(Operator::Equal, cardinality(alias), Sql::int(1), false)
}

fn stored(rows: &Rows, alias: &str) -> Result<Sql> {
    Ok(Sql::column(
        alias,
        "stored",
        rows.value_at(alias)?.physical(),
        true,
    ))
}

/// A value is comparable only on uniquely matched facts. For optional
/// storage the caller also supplies the slot evaluated on an all-NULL row.
pub(in crate::sql) fn values(
    ctes: &mut Ctes,
    actual: &Rows,
    expected: &Rows,
    missing: Option<Sql>,
) -> Result<Query> {
    actual.compatible(expected)?;
    let mut found = stored(actual, "a")?;
    let wanted = stored(expected, "e")?;
    if found.physical() != wanted.physical() {
        return Err(absent("разные физические типы значений"));
    }
    let left = grouped_values(ctes, expected)?;
    let right = grouped_values(ctes, actual)?;
    let keys = expected
        .keys
        .iter()
        .enumerate()
        .map(|(i, (_, kind))| Sql::column("e", &key_name(i), *kind, true))
        .collect::<Vec<_>>();
    let eligible = if let Some(value) = missing {
        let absent = if keys.is_empty() {
            Sql::binary(Operator::Equal, cardinality("a"), Sql::int(0), false)
        } else {
            cardinality("a").is_null(false)
        };
        found = Sql::case([(absent.clone(), value)], found);
        Sql::predicates(false, true, [absent, one("a")])
    } else {
        one("a")
    };
    let mut cols = labeled(&keys);
    cols.push(wanted.clone().aliased("expected_value"));
    cols.push(found.clone().aliased("actual_value"));
    let mut query = select(&left, "e", cols);
    query.joins.push(if keys.is_empty() {
        JoinClause::Cross(From::aliased(right, "a"))
    } else {
        JoinClause::keys(
            right,
            "a",
            keys.into_iter()
                .enumerate()
                .map(|(i, probe)| JoinKey {
                    probe,
                    column: key_name(i),
                    null_safe: true,
                })
                .collect(),
        )
    });
    query.clauses.push(Clause::Where(vec![
        one("e"),
        eligible,
        Sql::unary(
            Unary::Not,
            Sql::compare(Binary::NullSafe, found, wanted, true),
            false,
        ),
    ]));
    Ok(query.query())
}

pub(in crate::sql) fn render(ctes: &mut Ctes, violations: Query) -> Result<(String, String)> {
    let print = |ctes: &Ctes, query: &Query| {
        relation::normalize(ctes, query, &relation::Roles::default(), &[])?.print()
    };
    let examples = print(ctes, &violations)?;
    let bad = cte(ctes, violations);
    let summary = select(&bad, "v", vec![count().aliased("C0")]);
    Ok((examples, print(ctes, &summary.query())?))
}

pub(crate) enum Comparison<'a> {
    Reference {
        probe: &'a str,
        target_key: CellId,
    },
    Coverage,
    Stored {
        slot: &'a crate::storage::bindings::equations::Equation,
        expected_slot: Option<&'a str>,
        lookup: Option<(&'a TestRelation<'a>, CellId, CellId)>,
    },
}

fn reference(actual: &Rows, image: &Rows) -> Result<Query> {
    let probe = actual.value_at("a")?;
    let (target_column, _) = image
        .value
        .as_ref()
        .ok_or_else(|| absent("нет скалярного образа для проверки ссылки"))?;
    let id = image.value_at("t")?;
    if probe.physical() != id.physical() {
        return Err(absent("несовместимые типы ссылки и её образа"));
    }
    let mut cols = labeled(&actual.keys_at("a"));
    cols.push(probe.clone().aliased("unmatched_value"));
    let mut query = select(&actual.source, "a", cols);
    query.joins.push(JoinClause::equal(
        image.source.clone(),
        "t",
        probe.clone(),
        target_column,
    ));
    query
        .clauses
        .push(Clause::Where(vec![probe.is_null(true), id.is_null(false)]));
    Ok(query.query())
}

/// A missing reference contributes NULL to the composition. An invalid or
/// ambiguous non-null reference is reported separately, never as a value.
fn lookup(ctes: &mut Ctes, facts: &Rows, target: &Rows) -> Result<Rows> {
    let probe = stored(facts, "d")?;
    if target.keys.len() != 1 || target.keys[0].1 != probe.physical() {
        return Err(absent(
            "нет совместимого скалярного ключа для обратного поиска",
        ));
    }
    // Count before rejecting dangling links. A duplicate with one invalid
    // probe must not turn its surviving sibling into a unique fact.
    let left = grouped_values(ctes, facts)?;
    let right = grouped_values(ctes, target)?;
    let value = stored(target, "t")?;
    let keys = facts
        .keys
        .iter()
        .enumerate()
        .map(|(i, (_, kind))| (key_name(i), *kind))
        .collect::<Vec<_>>();
    let mut cols = keys
        .iter()
        .map(|(name, kind)| Sql::column("d", name, *kind, true).aliased(name))
        .collect::<Vec<_>>();
    cols.push(value.clone().aliased("resolved"));
    let mut query = select(&left, "d", cols);
    query
        .joins
        .push(JoinClause::equal(right, "t", probe.clone(), &key_name(0)));
    query.clauses.push(Clause::Where(vec![
        one("d"),
        Sql::predicates(false, true, [probe.is_null(false), one("t")]),
    ]));
    Ok(Rows {
        source: cte(ctes, query.query()),
        keys,
        value: Some(("resolved".into(), value.physical())),
    })
}

// Evaluate a purely row-local projection on an absent optional row. Carry
// expressions through each single-source projection, replacing only the
// physical leaves with typed NULLs. A WHERE qualifies existing rows only.
fn absent_value(ctes: &Ctes, query: &Query) -> Result<Sql> {
    use relation::Expression;
    let mut stages = BTreeMap::new();
    for (name, stage) in ctes
        .iter()
        .map(|(n, q)| (n.as_str(), q))
        .chain([("", query)])
    {
        let mut selects = Vec::new();
        stage.visit_selects(&mut |s| selects.push(s.clone()));
        let [select] = selects.as_slice() else {
            return Err(absent(
                "невозможно вычислить выражение на отсутствующей строке объединения",
            ));
        };
        if !select.joins.is_empty()
            || select
                .clauses
                .iter()
                .any(|c| !matches!(c, Clause::Where(_)))
        {
            return Err(absent("выражение optional зависит от других строк"));
        }
        let input = match select.from.as_ref().map(|from| &from.relation) {
            Some(RelationRef::Table(_)) => None,
            Some(RelationRef::Cte(n)) => Some(
                stages
                    .get(n.as_str())
                    .ok_or_else(|| absent("источник optional не определён"))?,
            ),
            _ => return Err(absent("нет однозначного входа optional")),
        };
        let mut projection = BTreeMap::<String, Sql>::new();
        let mut mapper = Sql::column_mapper(|col| match input {
            Some(prev) => BTreeMap::<String, Sql>::get(prev, &col.name).cloned(),
            None => Some(crate::sql::scalar::typed_null(col.physical)),
        });
        for item in &select.projection {
            let (label, mut value) = match item.0.as_ref() {
                Expression::Alias { name, value } => (name, value.clone()),
                Expression::Column(col) => (&col.name, item.clone()),
                _ => return Err(absent("нет имени выражения optional")),
            };
            mapper(&mut value);
            if value.row_dependent() {
                return Err(absent("не удалось подставить NULL во все входы optional"));
            }
            projection.insert(label.clone(), value);
        }
        drop(mapper);
        stages.insert(name, projection);
    }
    stages
        .remove("")
        .and_then(|mut values| values.remove("payload"))
        .ok_or_else(|| absent("нет значения отсутствующей строки"))
}

#[derive(Clone, Copy)]
pub(in crate::sql) enum Projection {
    Local(CellId),
    Image(CellId),
    Lookup(CellId, CellId),
}

pub(in crate::sql) fn read(
    store: &Store,
    ctes: &mut Ctes,
    table: &TestRelation<'_>,
    projection: Option<Projection>,
    slot: Option<&str>,
    filters: &[CellId],
) -> Result<(Rows, Option<Sql>)> {
    use crate::recoverability::Build;
    let mut cells = super::cells_for(store)?;
    let (mut rows, mut untrusted) = super::test_rows(&mut cells, table)?;
    untrusted.null_keys = false;
    let mut population = rows.population(table)?;
    // Unfold all requested metrics on one occurrence of the untrusted row.
    // The local formula keeps the table's own key, a lookup asks for the
    // selected logical key alongside its value.
    let mut metrics = filters.to_vec();
    match projection {
        Some(Projection::Lookup(key, value)) => metrics.extend([key, value]),
        Some(Projection::Image(value) | Projection::Local(value)) => metrics.push(value),
        None => (),
    }
    let mut fields = if metrics.is_empty() {
        Vec::new()
    } else {
        super::equations::independent(store, table, &mut rows, &metrics)?.ok_or_else(|| {
            absent("условие, ключ или значение не выводится из независимых скалярных входов")
        })?
    };
    for test in fields.drain(..filters.len()) {
        population = rows.cells.put(CellFormula {
            operation: Operation::Call {
                method: Method::Filter,
                arguments: vec![Argument::Input(1)],
            },
            inputs: Cells::cells([population, test]),
        })?;
    }
    // Never compare display encodings of facts, tuples, Unit or variants.
    if let Some(name) = slot {
        let equation = table
            .equations
            .iter()
            .find(|eq| eq.label == name)
            .ok_or_else(|| absent("нет уравнения для сравнения"))?;
        if !table.scalar(equation)? {
            return Err(absent(
                "значение не имеет независимого скалярного представления",
            ));
        }
    }
    let mut projected = Vec::new();
    if matches!(projection, None | Some(Projection::Local(_))) {
        for (i, key) in table.key.iter().enumerate() {
            if untrusted_type(&table.columns[key])?.1 != crate::data_tests::ReadAs::Carrier {
                return Err(absent(
                    "ключ не имеет независимого скалярного представления",
                ));
            }
            projected.push((key_name(i), rows.column_value(key)?));
        }
    }
    if let Some(name) = slot {
        projected.push(("payload".into(), rows.column(name)?));
    }
    if let Some(payload) = fields.pop() {
        projected.extend(
            fields
                .into_iter()
                .enumerate()
                .map(|(i, key)| (key_name(i), key)),
        );
        projected.push(("payload".into(), payload));
    }
    let mut columns = Vec::new();
    for (name, metric) in projected {
        let member = super::member(rows.cells, population, &name, metric)?;
        columns.push((name, Some(member)));
    }
    let (stages, query, shown) = super::super::planner::QueryRecoveries::pinned(
        store,
        &cells.local,
        &population,
        &columns,
        &untrusted,
    )?;
    let missing = if table.representation.optional && slot.is_some() {
        Some(absent_value(&stages, &query)?)
    } else {
        None
    };
    let mut names = BTreeMap::new();
    for (name, stage) in stages {
        let body = stage.map_ctes(&|id| names.get(id).cloned());
        names.insert(name, cte(ctes, body));
    }
    let source = cte(ctes, query.map_ctes(&|id| names.get(id).cloned()));
    let mut keys = shown
        .into_iter()
        .take(columns.len())
        .map(|c| (c.name, physical(c.kind)))
        .collect::<Vec<_>>();
    let value = if slot.is_some() || projection.is_some() {
        keys.pop()
    } else {
        None
    };
    Ok((
        Rows {
            source,
            keys,
            value,
        },
        missing,
    ))
}

pub(crate) fn compile(
    store: &Store,
    actual: &TestRelation<'_>,
    expected: &TestRelation<'_>,
    filters: &[CellId],
    comparison: Comparison<'_>,
) -> Result<(String, String)> {
    relation::with_interning(|| {
        Type::with_proof_memo(|| {
            let mut ctes = Vec::new();
            let mut input = |table: &TestRelation<'_>,
                             projection: Option<Projection>,
                             slot: Option<&str>,
                             filters: &[CellId]| {
                read(store, &mut ctes, table, projection, slot, filters)
            };
            let violations = match comparison {
                Comparison::Reference { probe, target_key } => {
                    let (actual, _) = input(actual, None, Some(probe), &[])?;
                    let (image, _) =
                        input(expected, Some(Projection::Image(target_key)), None, &[])?;
                    reference(&actual, &image)?
                }
                Comparison::Coverage => {
                    let optional = actual.representation.optional;
                    let (actual, _) = input(actual, None, None, &[])?;
                    let (expected, _) = input(expected, None, None, filters)?;
                    coverage(&mut ctes, &actual, &expected, optional)?
                }
                Comparison::Stored {
                    slot,
                    expected_slot,
                    lookup: link,
                } => {
                    let (actual, missing) = input(actual, None, Some(&slot.label), &[])?;
                    let local = expected_slot
                        .is_none()
                        .then_some(Projection::Local(slot.target));
                    let (mut expected, _) = input(expected, local, expected_slot, filters)?;
                    if let Some((table, key, value)) = link {
                        let (target, _) =
                            input(table, Some(Projection::Lookup(key, value)), None, &[])?;
                        expected = lookup(&mut ctes, &expected, &target)?;
                    }
                    values(&mut ctes, &actual, &expected, missing)?
                }
            };
            render(&mut ctes, violations)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(table: &str, kind: PhysicalType) -> Rows {
        Rows {
            source: RelationRef::Table(table.into()),
            keys: vec![("id".into(), PhysicalType::Int)],
            value: Some(("field".into(), kind)),
        }
    }

    #[test]
    fn typed_keys_keep_nullable_components_and_both_multiplicities() -> Result<()> {
        relation::with_interning(|| {
            let mut a = fixture("first", PhysicalType::Text);
            let mut b = fixture("second", PhysicalType::Text);
            a.keys.push(("part".into(), PhysicalType::Text));
            b.keys.push(("part".into(), PhysicalType::Bool));
            assert!(coverage(&mut Vec::new(), &a, &b, false).is_err());
            b.keys[1].1 = PhysicalType::Text;
            for optional in [false, true] {
                let mut ctes = Vec::new();
                let bad = coverage(&mut ctes, &a, &b, optional)?;
                let (examples, summary) = render(&mut ctes, bad)?;
                for sql in [examples, summary] {
                    assert!(
                        sql.contains("UNION ALL") && sql.contains("GROUP BY"),
                        "{sql}"
                    );
                    assert!(
                        sql.contains("part") && !sql.contains("IS NOT NULL"),
                        "{sql}"
                    );
                }
            }
            Ok(())
        })
    }

    #[test]
    fn missing_link_is_a_null_value_and_not_a_missing_fact() -> Result<()> {
        relation::with_interning(|| {
            let links = fixture("links", PhysicalType::Int);
            let image = fixture("users", PhysicalType::Text);
            let copy = fixture("copy", PhysicalType::Text);
            let mut ctes = Vec::new();
            let expected = lookup(&mut ctes, &links, &image)?;
            let bad = values(&mut ctes, &copy, &expected, None)?;
            let (examples, summary) = render(&mut ctes, bad)?;
            for sql in [examples, summary] {
                assert!(
                    sql.contains("LEFT JOIN") && sql.contains("IS NULL"),
                    "{sql}"
                );
                assert!(sql.contains("IS NOT DISTINCT FROM"), "{sql}");
                assert!(
                    sql.contains("users") && sql.contains("copy") && sql.contains("links"),
                    "{sql}"
                );
            }
            Ok(())
        })
    }

    #[test]
    fn absence_substitutes_null_before_evaluating_the_optional_slot() -> Result<()> {
        relation::with_interning(|| {
            let raw = Sql::column("s", "raw", PhysicalType::Int, true);
            let expression = Sql::native(relation::NativeOp::Coalesce, [raw, Sql::int(0)]);
            let query = select(
                &RelationRef::Table("optional".into()),
                "s",
                vec![expression.aliased("payload")],
            )
            .query();
            let absent = absent_value(&Vec::new(), &query)?;
            assert!(!absent.row_dependent());
            assert!(!absent.nullable());
            assert_eq!(absent.physical(), PhysicalType::Int);
            Ok(())
        })
    }
}

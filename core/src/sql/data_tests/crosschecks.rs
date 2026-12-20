//! Comparisons over independently pinned reads. Only scalar carriers enter
//! these joins. Domain, key roles and logical identity are checked upstream.
use super::*;
use crate::formula::Operator;
use crate::sql::relation::{self, Binary, JoinClause, JoinKey};
use crate::CoreError;

pub(in crate::sql) mod consistency;
pub(crate) use consistency::reference_consistency;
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
    let mut violations = Vec::new();
    if actual.keys.is_empty() {
        // A global aggregate also emits (0, 0) for two empty inputs.
        // That is a match for the empty image of a Unit-keyed history.
        violations.push(Sql::predicates(
            false,
            true,
            [observed.clone(), required.clone()]
                .map(|n| Sql::binary(Operator::Greater, n, Sql::int(0), false)),
        ));
    }
    violations.push(Sql::predicates(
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
    ));
    query.clauses.push(Clause::Where(violations));
    Ok(query.query())
}

// MIN is read only when COUNT(*) = 1. The count survives even when the
// sole value is NULL. No duplicate can multiply the other side of a join.
fn grouped_values(ctes: &mut Ctes, rows: &Rows, guards: &[String]) -> Result<RelationRef> {
    let keys = rows.keys_at("s");
    let mut cols = labeled(&keys);
    // Do not filter broken links before counting. Even one invalid
    // sibling makes a group ineligible, including at the next lookup.
    let multiplicity = if guards.is_empty() {
        count()
    } else {
        let valid = Sql::predicates(
            true,
            false,
            guards
                .iter()
                .map(|name| Sql::column("s", name, PhysicalType::Bool, true)),
        );
        let bit = Sql::case([(valid, Sql::int(1))], Sql::int(0));
        let all = Sql::call(Call::Min, [bit]).group_aggregate();
        Sql::case(
            [(
                Sql::binary(Operator::Equal, all, Sql::int(1), false),
                count(),
            )],
            Sql::int(0),
        )
    };
    cols.push(multiplicity.aliased("multiplicity"));
    let value = rows.value_at("s")?;
    let representative = if value.physical() == PhysicalType::Variant {
        Call::Document(crate::sql::document::Op::Representative)
    } else {
        Call::Min
    };
    cols.push(
        Sql::call(representative, [value])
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

/// Match observed counts by typed identity. With no keys the aggregate
/// always returns a row, so a count of zero marks an absent Unit.
fn observed_group(right: RelationRef, keys: Vec<Sql>) -> (JoinClause, Sql) {
    if keys.is_empty() {
        return (
            JoinClause::Cross(From::aliased(right, "a")),
            Sql::binary(Operator::Equal, cardinality("a"), Sql::int(0), false),
        );
    }
    let join = JoinClause::keys(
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
    );
    (join, cardinality("a").is_null(false))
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
    checked_values(ctes, actual, expected, missing, &[])
}

fn checked_values(
    ctes: &mut Ctes,
    actual: &Rows,
    expected: &Rows,
    missing: Option<Sql>,
    guards: &[String],
) -> Result<Query> {
    compare_values(ctes, actual, expected, missing, guards, None)
}

pub(in crate::sql) fn compare_values(
    ctes: &mut Ctes,
    actual: &Rows,
    expected: &Rows,
    missing: Option<Sql>,
    guards: &[String],
    product: Option<(&Type, [Option<&crate::model::DocumentFormat>; 2])>,
) -> Result<Query> {
    actual.compatible(expected)?;
    let mut found = stored(actual, "a")?;
    let wanted = stored(expected, "e")?;
    if found.physical() != wanted.physical() {
        return Err(absent("разные физические типы значений"));
    }
    let left = grouped_values(ctes, expected, guards)?;
    let right = grouped_values(ctes, actual, &[])?;
    let keys = expected
        .keys
        .iter()
        .enumerate()
        .map(|(i, (_, kind))| Sql::column("e", &key_name(i), *kind, true))
        .collect::<Vec<_>>();
    let mut cols = labeled(&keys);
    let (join, absent) = observed_group(right, keys);
    let eligible = if let Some(value) = missing {
        found = Sql::case([(absent.clone(), value)], found);
        Sql::predicates(false, true, [absent, one("a")])
    } else {
        one("a")
    };
    cols.push(wanted.clone().aliased("expected_value"));
    cols.push(found.clone().aliased("actual_value"));
    let mut query = select(&left, "e", cols);
    query.joins.push(join);
    query.clauses.push(Clause::Where(vec![
        one("e"),
        eligible,
        Sql::unary(
            Unary::Not,
            match product {
                Some((dtype, formats)) => {
                    crate::sql::document::same(found, wanted, dtype, formats)?
                }
                None => Sql::compare(Binary::NullSafe, found, wanted, true),
            },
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
    Reference { probe: &'a str, target_key: CellId },
    Coverage,
    AbsentWhen(&'a FactCheck),
}

/// Physical rows, including duplicates, have their own check. Here only
/// missing rows count. The left input supplies each key; *every* physical
/// column of the missing row is NULL before evaluating either equation.
fn absent_when(
    store: &Store,
    ctes: &mut Ctes,
    table: &TestRelation<'_>,
    observed: &Rows,
    expected: &Rows,
    check: &FactCheck,
) -> Result<Query> {
    observed.compatible(expected)?;
    let keys = observed.keys_at("s");
    let mut projection = labeled(&keys);
    projection.push(count().aliased("multiplicity"));
    let right = cte(
        ctes,
        grouped(select(&observed.source, "s", projection), keys),
    );
    let keys = expected.keys_at("e");
    let projection = if keys.is_empty() {
        vec![Sql::int(1).aliased("VIOLATION")]
    } else {
        keys.iter()
            .zip(&table.key)
            .map(|(key, name)| key.clone().aliased(name))
            .collect()
    };
    let mut query = select(&expected.source, "e", projection);
    let (join, missing) = observed_group(right, keys);
    query.joins.push(join);
    let bad = check.violation(store, |name| {
        let declared = table.columns.get(name).ok_or_else(|| {
            CoreError::Internal(format!("missing optional condition input {name}"))
        })?;
        let (carrier, _) = untrusted_type(declared)?;
        Ok(crate::sql::scalar::typed_null(PhysicalType::logical(
            &carrier,
        )?))
    })?;
    query.clauses.push(Clause::Where(vec![missing, bad]));
    Ok(query.query())
}

pub(in crate::sql) fn reference(actual: &Rows, image: &Rows) -> Result<Query> {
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
pub(in crate::sql) enum Projection<'a> {
    Value {
        key: Option<CellId>,
        path: &'a [CellId],
    },
    Image(CellId),
    Identity(CellId),
    Probes(&'a [&'a str]),
}

struct Input {
    pin: Untrusted,
    cells: crate::storage::LocalCells,
    population: CellId,
    columns: Vec<(String, Option<CellId>)>,
    value: bool,
    optional: bool,
    links: Vec<Pending>,
}

pub(in crate::sql) fn read(
    store: &Store,
    ctes: &mut Ctes,
    table: &TestRelation<'_>,
    projection: Option<Projection>,
    slot: Option<&str>,
    filters: &[CellId],
) -> Result<(Rows, Option<Sql>)> {
    let input = prepare(store, table, projection, slot, filters)?;
    let (rows, missing, _) = lower(store, ctes, &input, input.pin.clone())?;
    Ok((rows, missing))
}

fn prepare(
    store: &Store,
    table: &TestRelation<'_>,
    projection: Option<Projection<'_>>,
    slot: Option<&str>,
    filters: &[CellId],
) -> Result<Input> {
    use crate::recoverability::{application_cell, Build};
    let mut cells = super::cells_for(store)?;
    let (mut rows, mut untrusted) = super::test_rows(&mut cells, table)?;
    untrusted.null_keys = false;
    let mut population = rows.population(table)?;
    // Unfold all requested metrics on one occurrence of the untrusted row.
    // The local formula keeps the table's own key, a lookup asks for the
    // selected logical key alongside its value.
    let mut metrics = filters.to_vec();
    match projection {
        Some(Projection::Value { key, path }) => {
            rows.pending = Some(Vec::new());
            metrics.extend(key);
            metrics.push(application_cell(path, |formula| rows.cells.put(formula))?);
        }
        Some(Projection::Image(value) | Projection::Identity(value)) => metrics.push(value),
        Some(Projection::Probes(_)) | None => (),
    }
    let mut fields = if metrics.is_empty() {
        Vec::new()
    } else {
        super::equations::independent(table, &mut rows, &metrics)?.ok_or_else(|| {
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
    if matches!(
        projection,
        None | Some(
            Projection::Value { key: None, .. } | Projection::Identity(_) | Projection::Probes(_)
        )
    ) {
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
    if let Some(Projection::Probes(slots)) = projection {
        for (i, name) in slots.iter().enumerate() {
            projected.push((format!("probe_{i}"), rows.column(name)?));
        }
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
    let links = rows.pending.take().unwrap_or_default();
    projected.extend(
        links
            .iter()
            .enumerate()
            .map(|(i, link)| (format!("valid_{i}"), link.valid)),
    );
    let mut columns = Vec::new();
    for (name, metric) in projected {
        let member = super::member(rows.cells, population, &name, metric)?;
        columns.push((name, Some(member)));
    }
    Ok(Input {
        pin: untrusted,
        cells: cells.local,
        population,
        columns,
        value: slot.is_some()
            || matches!(
                projection,
                Some(Projection::Value { .. } | Projection::Image(_) | Projection::Identity(_))
            ),
        optional: table.representation.optional && slot.is_some(),
        links,
    })
}

fn lower(
    store: &Store,
    ctes: &mut Ctes,
    input: &Input,
    pin: Untrusted,
) -> Result<(Rows, Option<Sql>, Vec<String>)> {
    let (stages, query, shown) = super::super::planner::QueryRecoveries::pinned(
        store,
        &input.cells,
        &input.population,
        &input.columns,
        &pin,
    )?;
    let missing = if input.optional {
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
        .take(input.columns.len())
        .map(|c| (c.name, physical(c.kind)))
        .collect::<Vec<_>>();
    if keys.len() != input.columns.len() {
        return Err(CoreError::Internal(
            "missing projected independent field".into(),
        ));
    }
    let guards = keys
        .split_off(keys.len() - input.links.len())
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let value = if input.value { keys.pop() } else { None };
    Ok((
        Rows {
            source,
            keys,
            value,
        },
        missing,
        guards,
    ))
}

pub(crate) fn compile(
    store: &Store,
    actual: &TestRelation<'_>,
    expected: &TestRelation<'_>,
    filters: &[CellId],
    comparison: Comparison<'_>,
    previous: &scope::Previous,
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
                    let (mut actual, _) = input(actual, None, Some(probe), &[])?;
                    let (mut image, _) =
                        input(expected, Some(Projection::Image(target_key)), None, &[])?;
                    scope::comparison(previous, &mut ctes, &mut actual, &mut image, &[], true)?;
                    reference(&actual, &image)?
                }
                Comparison::Coverage | Comparison::AbsentWhen(_) => {
                    let (mut observed, _) = input(actual, None, None, &[])?;
                    let (mut expected, _) = input(expected, None, None, filters)?;
                    scope::comparison(
                        previous,
                        &mut ctes,
                        &mut observed,
                        &mut expected,
                        &[],
                        false,
                    )?;
                    if let Comparison::AbsentWhen(check) = comparison {
                        absent_when(store, &mut ctes, actual, &observed, &expected, check)?
                    } else {
                        coverage(
                            &mut ctes,
                            &observed,
                            &expected,
                            actual.representation.optional,
                        )?
                    }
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
    fn alternative_sources_cover_each_input_without_crossing_siblings() -> Result<()> {
        let options =
            [["a", "b"], ["c", "d"], ["e", "f"]].map(|pair| BTreeMap::from(pair.map(|s| (s, s))));
        let mut plans = std::collections::BTreeSet::new();
        for source in options.iter().flat_map(|choices| choices.keys()) {
            let chosen = options
                .iter()
                .map(|choices| choose(choices, source).copied())
                .collect::<Result<Vec<_>>>()?;
            plans.insert(chosen);
        }
        assert_eq!(
            plans,
            std::collections::BTreeSet::from([
                vec!["a", "c", "e"],
                vec!["b", "c", "e"],
                vec!["a", "d", "e"],
                vec!["a", "c", "f"]
            ])
        );
        Ok(())
    }

    #[test]
    fn invalid_links_qualify_the_whole_group() -> Result<()> {
        relation::with_interning(|| {
            let links = fixture("links", PhysicalType::Text);
            let copy = fixture("copy", PhysicalType::Text);
            let mut ctes = Vec::new();
            let bad = checked_values(&mut ctes, &copy, &links, None, &["valid_0".into()])?;
            let (examples, summary) = render(&mut ctes, bad)?;
            for sql in [examples, summary] {
                assert!(
                    sql.contains("valid_0") && sql.contains("COUNT") && sql.contains("MIN"),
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

/// A request fixes the declaration path and the exact key. Repeated
/// probes of the same projection share its derivation and grouped CTE.
type Request<'a> = (&'a str, CellId, Vec<CellId>);
type Witness<'a> = std::rc::Rc<Evidence<'a>>;
type Bindings = std::collections::BTreeSet<String>;
type Demand = Arc<crate::recoverability::ReferenceDemand>;
// The source alone cannot distinguish two keys or different receivers.
// None means a direct proof on the initial row.
type Route<'a> = (&'a str, Option<Demand>);
#[derive(Clone)]
struct Step<'a> {
    demand: Demand,
    value: Witness<'a>,
    membership: Option<Witness<'a>>,
}

struct Evidence<'a> {
    input: Input,
    // Each viable downstream route has one complete local continuation.
    choices: Vec<BTreeMap<Route<'a>, Step<'a>>>,
    routes: std::collections::BTreeSet<Route<'a>>,
}

pub(crate) fn blocked(
    store: &Store,
    table: &TestRelation<'_>,
    keys: impl IntoIterator<Item = CellId>,
    error: CoreError,
) -> Result<CoreError> {
    let reason = error.data_test_reason()?;
    let keys = keys
        .into_iter()
        .map(|key| crate::module_graph::metric_name(store, &key))
        .collect::<Result<Vec<_>>>()?;
    Ok(CoreError::UnavailableReference(format!(
        "{} → {} — {reason}",
        table.representation.name,
        keys.join(" / ")
    )))
}

/// A nonempty suffix requests a scalar on the matching row. An empty
/// suffix requests only evidence of that key on the required population.
fn witnesses<'a>(
    store: &Store,
    domain: CellId,
    key: CellId,
    path: &[CellId],
    allowed: &impl Fn(CellId) -> Vec<&'a TestRelation<'a>>,
    memo: &mut BTreeMap<Request<'a>, Result<Witness<'a>>>,
) -> Result<Vec<(&'a str, Witness<'a>)>> {
    let mut result = Vec::new();
    let mut obstacle = absent("нет независимого перечисления для ссылки");
    for target in allowed(domain) {
        let request = (target.binding, key, path.to_vec());
        if !memo.contains_key(&request) {
            memo.insert(
                request.clone(),
                Err(absent("циклическая зависимость ссылок")),
            );
            let projection = if path.is_empty() {
                Projection::Identity(key)
            } else {
                Projection::Value {
                    key: Some(key),
                    path,
                }
            };
            let proof = resolve(store, target, projection, &[], allowed, memo);
            memo.insert(request.clone(), proof);
        }
        match &memo[&request] {
            Ok(found) => result.push((target.binding, found.clone())),
            Err(e) if e.invalidates_data_test() => return Err(e.clone()),
            Err(e) => obstacle = e.clone(),
        }
    }
    if result.is_empty() {
        return Err(obstacle);
    }
    Ok(result)
}

fn resolve<'a>(
    store: &Store,
    table: &'a TestRelation<'a>,
    projection: Projection<'_>,
    filters: &[CellId],
    allowed: &impl Fn(CellId) -> Vec<&'a TestRelation<'a>>,
    memo: &mut BTreeMap<Request<'a>, Result<Witness<'a>>>,
) -> Result<Witness<'a>> {
    crate::interrupt::planning_charge(1)?;
    let input = prepare(store, table, Some(projection), None, filters)?;
    let mut choices = Vec::new();
    let mut routes = std::collections::BTreeSet::new();
    for Pending {
        direct, demands, ..
    } in &input.links
    {
        let mut options = BTreeMap::new();
        let mut obstacle = absent("нет независимого перечисления для ссылки");
        let mut membership_error = None;
        for demand in demands {
            let values = match witnesses(
                store,
                demand.domain,
                demand.key,
                &demand.path,
                allowed,
                memo,
            ) {
                Ok(found) => found,
                Err(e) if e.invalidates_data_test() => return Err(e),
                Err(e) => {
                    obstacle = e;
                    continue;
                }
            };
            let members = if let Some((domain, name)) = &demand.membership {
                match witnesses(store, *domain, demand.key, &[], allowed, memo) {
                    Ok(found) => found,
                    Err(e) => {
                        membership_error = Some(CoreError::UnavailableReference(format!(
                            "нет подтверждения принадлежности к {name} — {}",
                            e.data_test_reason()?
                        )));
                        continue;
                    }
                }
            } else {
                Vec::new()
            };
            // Pair each witness with the other role's default. Do not
            // multiply alternatives for independent obligations.
            for &(binding, ref value) in &values {
                let step = Step {
                    demand: demand.clone(),
                    value: value.clone(),
                    membership: members.first().map(|(_, m)| m.clone()),
                };
                for route in &value.routes {
                    options.entry(route.clone()).or_insert_with(|| step.clone());
                }
                options.insert((binding, Some(demand.clone())), step);
            }
            for (binding, member) in members {
                options.insert(
                    (binding, Some(demand.clone())),
                    Step {
                        demand: demand.clone(),
                        value: values[0].1.clone(),
                        membership: Some(member),
                    },
                );
            }
        }
        if direct.is_none() && options.is_empty() {
            // List all attempted keys but retain only one failing suffix.
            // Repeating a shared explanation per branch can grow exponentially.
            return Err(blocked(
                store,
                table,
                demands.iter().map(|d| d.key),
                membership_error.unwrap_or(obstacle),
            )?);
        }
        routes.extend(options.keys().cloned());
        choices.push(options);
    }
    Ok(std::rc::Rc::new(Evidence {
        input,
        choices,
        routes,
    }))
}

struct ComparisonPlan<'a> {
    preferred: Route<'a>,
    inputs: Bindings,
    members: BTreeMap<(&'a str, CellId), (RelationRef, PhysicalType)>,
    grouped: BTreeMap<Request<'a>, (RelationRef, PhysicalType, PhysicalType)>,
    ctes: Ctes,
}

fn choose<'a, K: Ord, T>(options: &'a BTreeMap<K, T>, preferred: &K) -> Result<&'a T> {
    options
        .get(preferred)
        .or_else(|| options.values().next())
        .ok_or_else(|| CoreError::Internal("missing independent proof".into()))
}

impl<'a> Evidence<'a> {
    fn build(
        &'a self,
        store: &Store,
        plan: &mut ComparisonPlan<'a>,
    ) -> Result<(Rows, Vec<String>)> {
        let mut pin = self.input.pin.clone();
        plan.inputs.insert(pin.binding.clone());
        for (link, options) in self.input.links.iter().zip(&self.choices) {
            // Cover each available source once. Other inputs take their
            // default witness, never a Cartesian product of alternatives.
            if let Some(cell) = link.direct {
                if !options.contains_key(&plan.preferred) {
                    pin.direct(cell, (link.value, link.valid));
                    continue;
                }
            }
            let Step {
                demand,
                value: child,
                membership,
            } = choose(options, &plan.preferred)?;
            let membership = if let Some(member) = membership {
                let key = (member.input.pin.binding.as_str(), demand.key);
                if !plan.members.contains_key(&key) {
                    let (rows, _) = member.build(store, plan)?;
                    let image = consistency::lookup(&mut plan.ctes, &rows)?;
                    plan.members
                        .insert(key, (image, rows.value_at("m")?.physical()));
                }
                Some(plan.members[&key].clone())
            } else {
                None
            };
            let request = (
                child.input.pin.binding.as_str(),
                demand.key,
                demand.path.clone(),
            );
            if !plan.grouped.contains_key(&request) {
                let (rows, guards) = child.build(store, plan)?;
                let target = grouped_values(&mut plan.ctes, &rows, &guards)?;
                let [(_, key)] = rows.keys.as_slice() else {
                    return Err(absent("нет скалярного ключа для обратного поиска"));
                };
                plan.grouped.insert(
                    request.clone(),
                    (target, *key, rows.value_at("t")?.physical()),
                );
            }
            let (target, key, value) = &plan.grouped[&request];
            if membership.as_ref().is_some_and(|(_, kind)| kind != key) {
                return Err(absent(
                    "несовместимые типы ключа и свидетельства принадлежности",
                ));
            }
            pin.link(
                demand.probe,
                (link.value, link.valid),
                target.clone(),
                membership.map(|(image, _)| image),
                *key,
                *value,
            );
        }
        let (rows, _, guards) = lower(store, &mut plan.ctes, &self.input, pin)?;
        Ok((rows, guards))
    }
}

pub(crate) fn independent<'a>(
    store: &Store,
    actual: &TestRelation<'_>,
    other: &'a TestRelation<'a>,
    filters: &[CellId],
    slot: &crate::storage::bindings::equations::Equation,
    allowed: &impl Fn(CellId) -> Vec<&'a TestRelation<'a>>,
    previous: &scope::Previous,
) -> Result<Vec<(Bindings, (String, String))>> {
    let value = Projection::Value {
        key: None,
        path: &[slot.target],
    };
    let proof = resolve(store, other, value, filters, allowed, &mut BTreeMap::new())?;
    let mut plans = BTreeMap::new();
    let mut covered = Bindings::new();
    let mut obstacle = absent("нет независимой опоры для сравнения");
    // Try another route through an input if a late SQL constraint
    // rejected the previous one. Only successful plans cover a source.
    for preferred in std::iter::once((other.binding, None)).chain(proof.routes.iter().cloned()) {
        if covered.contains(preferred.0) {
            continue;
        }
        let mut plan = ComparisonPlan {
            preferred,
            inputs: Bindings::new(),
            grouped: BTreeMap::new(),
            members: BTreeMap::new(),
            ctes: Vec::new(),
        };
        let query = relation::with_interning(|| {
            Type::with_proof_memo(|| {
                let (mut expected, guards) = proof.build(store, &mut plan)?;
                let (mut observed, missing) =
                    read(store, &mut plan.ctes, actual, None, Some(&slot.label), &[])?;
                scope::comparison(
                    previous,
                    &mut plan.ctes,
                    &mut observed,
                    &mut expected,
                    &guards,
                    false,
                )?;
                let violations =
                    checked_values(&mut plan.ctes, &observed, &expected, missing, &guards)?;
                render(&mut plan.ctes, violations)
            })
        });
        match query {
            Ok(sql) => {
                covered.extend(plan.inputs.iter().cloned());
                plans.entry(plan.inputs).or_insert(sql);
            }
            Err(e) if e.invalidates_data_test() => return Err(e),
            Err(e) => obstacle = e,
        }
    }
    if plans.is_empty() {
        return Err(obstacle);
    }
    Ok(plans.into_iter().collect())
}

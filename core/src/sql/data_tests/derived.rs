//! A reference computed from the logical population and its projected
//! formulas, before presentation. The other input is a pinned physical read.
use super::crosschecks::{self, Ctes, Rows};
use super::*;
use crate::data_tests::ReadAs;
use crate::sql::{planner::QueryRecoveries, relation, scalar};
use crate::storage::bindings::{
    constraints::ReadConstraint, equations::Equation, row_key::RowKeyRule,
};
use crate::CoreError;
use std::collections::BTreeSet;

fn unavailable(reason: &str) -> CoreError {
    CoreError::UnavailableReference(reason.into())
}

pub(crate) struct Comparison {
    pub violations: String,
    pub summary: String,
    /// As written by the physical planner, before quoting by the printer.
    pub scans: BTreeSet<String>,
    pub direct: bool,
}

// One scan followed only by projections and filters. A set of addresses
// alone would miss a self-join or lookup through another alias of the CTE.
fn direct_reference(stages: &[(String, Query)], output: &Query) -> bool {
    let mut scans = 0;
    for query in stages.iter().map(|(_, body)| body).chain([output]) {
        let mut selects = 0;
        let mut direct = true;
        query.visit_selects(&mut |select| {
            selects += 1;
            match select.from.as_ref().map(|from| &from.relation) {
                Some(RelationRef::Table(_)) => scans += 1,
                Some(RelationRef::Cte(_)) => {}
                _ => direct = false,
            }
            direct &= select.joins.is_empty()
                && !select.distinct
                && select.clauses.iter().all(|c| matches!(c, Clause::Where(_)));
            direct &= select.expressions().all(|value| {
                !value.reads_lookup()
                    && !value.contains_group_aggregate()
                    && !value.contains_window()
            });
        });
        if !direct || selects != 1 {
            return false;
        }
    }
    scans == 1
}

/// Check the complete lowered reference before it shares CTEs with the
/// observed side. This also covers keys and joins added after demand.
fn reference_scans(
    stages: &[(String, Query)],
    output: &Query,
    reference: &ReadConstraint,
) -> Result<BTreeSet<String>> {
    let mut scans = BTreeSet::new();
    for query in stages.iter().map(|(_, body)| body).chain([output]) {
        crate::interrupt::check()?;
        query.visit_tables(&mut |name| {
            scans.insert(name.to_owned());
        });
    }
    for scan in &scans {
        reference.verify_scan(scan)?;
    }
    Ok(scans)
}

fn stage(ctes: &mut Ctes, query: Query) -> RelationRef {
    let name = format!("recomputed_{}", ctes.len());
    ctes.push((name.clone(), query));
    RelationRef::Cte(name)
}

// An untrusted Integer is read as a Number. Widen the narrower operand
// exactly rather than narrowing the physical input to its promised type.
fn align(ctes: &mut Ctes, rows: &mut Rows, other: &Rows) -> Result<()> {
    let mut projection = Vec::new();
    let mut changed = false;
    for ((name, kind), (_, peer)) in rows
        .keys
        .iter_mut()
        .chain(&mut rows.value)
        .zip(other.keys.iter().chain(&other.value))
    {
        let common = kind.common(*peer);
        if common == PhysicalType::Variant {
            return Err(unavailable("нет общего точного типа сравнения"));
        }
        let value = Sql::column("s", name, *kind, true);
        projection.push(scalar::widen(&value, *kind, common)?.aliased(name));
        changed |= *kind != common;
        *kind = common;
    }
    if changed {
        let mut query = Select::new(projection);
        query.from = Some(From::aliased(rows.source.clone(), "s"));
        rows.source = stage(ctes, query.query());
    }
    Ok(())
}

pub(crate) enum Assertion {
    Inverse(CellId),
    Reference { field: CellId, target: CellId },
    /// Input positions with another possibly intersecting branch.
    Partition(Vec<usize>),
}

pub(crate) fn contract(
    store: &Store, root: &CellId, assertion: &Assertion, inputs: Arc<BTreeSet<String>>,
) -> Result<Comparison> {
    relation::with_interning(|| Type::with_proof_memo(|| {
        let (mut stages, query) = QueryRecoveries::contract(store, root, assertion, inputs)?;
        let mut scans = BTreeSet::new();
        for part in stages.iter().map(|(_, body)| body).chain([&query]) {
            part.visit_tables(&mut |name| { scans.insert(name.to_owned()); });
        }
        let (violations, summary) = crosschecks::render(&mut stages, query)?;
        Ok(Comparison { violations, summary, scans, direct: false })
    }))
}

pub(crate) fn compile(
    store: &Store,
    actual: &TestRelation<'_>,
    slot: Option<&Equation>,
    inputs: Arc<BTreeSet<String>>,
    reference: &ReadConstraint,
    previous: &scope::Previous,
) -> Result<Comparison> {
    relation::with_interning(|| {
        Type::with_proof_memo(|| {
            let root = actual.representation.domain.cell(store)?;
            let key = &actual.row_key;
            if !matches!(
                key.rule,
                RowKeyRule::Projections
                    | RowKeyRule::InjectiveMetric
                    | RowKeyRule::SingleRow
                    | RowKeyRule::Explicit
            ) {
                return Err(unavailable("ключ требует сохранения идентификатора ветви"));
            }
            let mut cells = super::cells_for(store)?;
            let mut columns = Vec::new();
            for (metric, dtype) in key
                .parts
                .iter()
                .map(|part| (part.metric, &part.dtype))
                .chain(slot.map(|eq| (eq.target, &eq.result)))
            {
                if untrusted_type(dtype)?.1 != ReadAs::Carrier {
                    return Err(unavailable("для сравнения нужно типизированное скалярное представление каждой роли и меры"));
                }
                let id = cells.put(CellFormula::application(root, metric))?;
                columns.push((format!("ref_{}", columns.len()), Some(id)));
            }
            let (stages, query, shown) =
                QueryRecoveries::reference(store, &cells.local, &root, &columns, inputs)?;
            let tables = reference_scans(&stages, &query, reference)?;
            let direct = slot.is_none() && tables.len() == 1 && direct_reference(&stages, &query);
            let mut ctes = Vec::new();
            let mut names = BTreeMap::new();
            for (name, body) in stages {
                let renamed = body.map_ctes(&|id| names.get(id).cloned());
                names.insert(name, stage(&mut ctes, renamed));
            }
            if tables.is_empty() && !(slot.is_none() && key.rule == RowKeyRule::SingleRow) {
                return Err(unavailable("нет независимых физических входов эталона"));
            }
            let source = stage(&mut ctes, query.map_ctes(&|id| names.get(id).cloned()));
            // A projection with no fields uses a constant __row, not a key.
            let mut keys = shown
                .into_iter()
                .take(columns.len())
                .map(|col| (col.name, physical(col.kind)))
                .collect::<Vec<_>>();
            let value = if slot.is_some() { keys.pop() } else { None };
            let mut expected = Rows {
                source,
                keys,
                value,
            };
            let (mut observed, missing) = crosschecks::read(
                store,
                &mut ctes,
                actual,
                None,
                slot.map(|eq| eq.label.as_str()),
                &[],
            )?;
            align(&mut ctes, &mut expected, &observed)?;
            align(&mut ctes, &mut observed, &expected)?;
            scope::comparison(
                previous,
                &mut ctes,
                &mut observed,
                &mut expected,
                &[],
                false,
            )?;
            let differences = if slot.is_some() {
                crosschecks::values(&mut ctes, &observed, &expected, missing)?
            } else {
                crosschecks::coverage(
                    &mut ctes,
                    &observed,
                    &expected,
                    actual.representation.optional,
                )?
            };
            let (violations, summary) = crosschecks::render(&mut ctes, differences)?;
            Ok(Comparison {
                violations,
                summary,
                scans: tables,
                direct,
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::relation::{JoinClause, Lookup};
    use typeql_protocol::refresh::SchemaProfile;

    #[test]
    fn one_address_does_not_prove_a_direct_read() {
        relation::with_interning(|| {
            let table = RelationRef::Table("db.deals".into());
            let mut rows = Select::new(vec![Sql::int(1)]);
            rows.from = Some(From::plain(table.clone()));
            let stages = [("rows".into(), rows.query())];
            let mut filtered = Select::new(vec![Sql::int(1)]);
            let source = RelationRef::Cte("rows".into());
            filtered.from = Some(From::plain(source.clone()));
            assert!(direct_reference(&stages, &filtered.clone().query()));
            let mut joined = filtered.clone();
            joined.joins.push(JoinClause::Cross(From::plain(source)));
            assert!(!direct_reference(&stages, &joined.query()));
            let lookup = Lookup::equal(table, Sql::int(1), "id", false, "same");
            filtered.projection = vec![Sql::found(&lookup, "status", PhysicalType::Text)];
            assert!(!direct_reference(&stages, &filtered.query()));
        });
    }

    #[test]
    fn input_certificate_covers_joins_and_all_branches() {
        relation::with_interning(|| {
            let from = |name: &str| From::plain(RelationRef::Table(name.into()));
            let mut measures = Select::new(vec![Sql::int(1)]);
            measures.from = Some(from("db.facts"));
            measures.joins.push(JoinClause::Cross(from("db.users")));
            let mut extra = Select::new(vec![Sql::int(2)]);
            extra.from = Some(from("db.other"));
            let tables = reference_scans(
                &[],
                &Query::union(vec![measures.query(), extra.query()], true),
                &ReadConstraint::Excluding("db.summary".into(), SchemaProfile::Snowflake),
            )
            .unwrap();
            assert_eq!(
                tables,
                BTreeSet::from(["db.facts".into(), "db.users".into(), "db.other".into()])
            );
        });
    }

    #[test]
    fn a_late_lookup_inside_a_key_cannot_read_the_tested_table_under_an_alias() {
        relation::with_interning(|| {
            let nested = Lookup::equal(
                RelationRef::Table("DB.SUMMARY".into()),
                Sql::int(42),
                "id",
                false,
                "other_name",
            );
            let lookup = Lookup::equal(
                RelationRef::Table("db.users".into()),
                Sql::found(&nested, "buyer_id", PhysicalType::Int),
                "id",
                false,
                "buyer",
            );
            let hidden =
                Select::new(vec![Sql::found(&lookup, "country", PhysicalType::Text)]).query();
            let mut output = Select::new(vec![Sql::int(1)]);
            output.from = Some(From::plain(RelationRef::Cte("decoded".into())));
            let result = reference_scans(
                &[("decoded".into(), hidden)],
                &output.query(),
                &ReadConstraint::Excluding("db.summary".into(), SchemaProfile::Sqlite),
            );
            assert!(matches!(result, Err(CoreError::UnavailableReference(_))));
        });
    }

    #[test]
    fn exact_key_and_measure_widening_preserves_the_untrusted_value() -> Result<()> {
        relation::with_interning(|| {
            let rows = |kind| Rows {
                source: RelationRef::Table("db.buckets".into()),
                keys: vec![("buyer".into(), kind), ("day".into(), PhysicalType::Date)],
                value: Some(("deals".into(), kind)),
            };
            let mut expected = rows(PhysicalType::Int);
            let mut actual = rows(PhysicalType::Decimal);
            let mut ctes = vec![];
            align(&mut ctes, &mut expected, &actual)?;
            align(&mut ctes, &mut actual, &expected)?;
            assert_eq!(expected.keys, actual.keys);
            assert_eq!(expected.value, actual.value);
            assert_eq!(ctes.len(), 1);
            assert_eq!(actual.source, RelationRef::Table("db.buckets".into()));
            assert!(align(&mut ctes, &mut expected, &rows(PhysicalType::Text)).is_err());
            Ok(())
        })
    }
}

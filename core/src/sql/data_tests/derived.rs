//! A reference computed from the logical population and its projected
//! formulas, before presentation. The other input is a pinned physical read.
use super::crosschecks::{self, Ctes, Rows};
use super::*;
use crate::data_tests::ReadAs;
use crate::sql::{
    planner::QueryRecoveries,
    relation::{self, JoinClause},
    scalar,
};
use crate::storage::bindings::row_key::RowKeyRule;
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
}

fn scans(query: &Query, tables: &mut BTreeSet<String>) {
    query.visit_selects(&mut |select| {
        let targets = select.joins.iter().map(|join| match join {
            JoinClause::Cross(target)
            | JoinClause::Role(target)
            | JoinClause::Equal { target, .. }
            | JoinClause::Temporal { target, .. }
            | JoinClause::On { target, .. } => target,
        });
        for input in select.from.iter().chain(targets) {
            if let RelationRef::Table(name) = &input.relation {
                tables.insert(name.clone());
            }
        }
    });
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

pub(crate) fn compile(
    store: &Store,
    actual: &TestRelation<'_>,
    slot: Option<(&str, CellId)>,
    inputs: Arc<BTreeSet<String>>,
) -> Result<Comparison> {
    relation::with_interning(|| {
        Type::with_proof_memo(|| {
            let root = actual.representation.domain.cell(store)?;
            let key = store
                .row_key(actual.binding)?
                .ok_or("missing stored row key")?;
            if !matches!(
                key.rule,
                RowKeyRule::Projections
                    | RowKeyRule::InjectiveMetric
                    | RowKeyRule::SingleRow
                    | RowKeyRule::Explicit
            ) {
                return Err(unavailable("ключ требует сохранения идентификатора ветви"));
            }
            if actual
                .key
                .iter()
                .ne(key.parts.iter().map(|part| &part.column))
            {
                return Err(unavailable("порядок ролей ключа не подтверждён"));
            }
            let mut cells = super::cells_for(store)?;
            let mut columns = Vec::new();
            for metric in key
                .parts
                .iter()
                .map(|part| part.metric)
                .chain(slot.map(|(_, id)| id))
            {
                let crate::semantic_plan::values::StaticType::Metric(dtype) =
                    store.require_result(&metric)?.r#type
                else {
                    return Err(unavailable("нет типа метрики для сравнения"));
                };
                if untrusted_type(&dtype.result)?.1 != ReadAs::Carrier {
                    return Err(unavailable("для сравнения нужно типизированное скалярное представление каждой роли и меры"));
                }
                let id = cells.put(CellFormula::application(root, metric))?;
                columns.push((format!("ref_{}", columns.len()), Some(id)));
            }
            let (stages, query, shown) =
                QueryRecoveries::reference(store, &cells.local, &root, &columns, inputs)?;
            let mut tables = BTreeSet::new();
            let mut ctes = Vec::new();
            let mut names = BTreeMap::new();
            for (name, body) in stages {
                scans(&body, &mut tables);
                let renamed = body.map_ctes(&|id| names.get(id).cloned());
                names.insert(name, stage(&mut ctes, renamed));
            }
            scans(&query, &mut tables);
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
                slot.map(|(name, _)| name),
                &[],
            )?;
            align(&mut ctes, &mut expected, &observed)?;
            align(&mut ctes, &mut observed, &expected)?;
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
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_certificate_covers_joins_and_all_branches() {
        relation::with_interning(|| {
            let from = |name: &str| From::plain(RelationRef::Table(name.into()));
            let mut measures = Select::new(vec![Sql::int(1)]);
            measures.from = Some(from("db.facts"));
            measures.joins.push(JoinClause::Cross(from("db.users")));
            let mut extra = Select::new(vec![Sql::int(2)]);
            extra.from = Some(from("db.other"));
            let mut tables = BTreeSet::new();
            scans(
                &Query::union(vec![measures.query(), extra.query()], true),
                &mut tables,
            );
            assert_eq!(
                tables,
                BTreeSet::from(["db.facts".into(), "db.users".into(), "db.other".into()])
            );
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

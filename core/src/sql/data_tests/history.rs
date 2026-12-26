//! Independent reads of supplier rows, accepted states and derived keys.
//! The supplying relation is never recovered from the copy under test.
use super::crosschecks::{self, Ctes, Rows};
use super::*;
use crate::{
    formula::Operator,
    sql::relation::{self, JoinClause, JoinKey},
};

mod checks;
pub(crate) use checks::{accepted, deliveries, key_columns, reference, snapshot, Claim};

#[cfg(test)]
mod tests;

type Field = (String, PhysicalType);

fn column(alias: &str, (name, kind): &Field) -> Sql {
    Sql::column(alias, name, *kind, true)
}

fn project(fields: &[Field], alias: &str) -> Vec<Sql> {
    fields
        .iter()
        .map(|field| column(alias, field).aliased(&field.0))
        .collect()
}

fn select(source: &RelationRef, mut projection: Vec<Sql>) -> Select {
    // A Unit key has no physical components. Keep the row, including
    // repeated rows of an invalid stored snapshot, without inventing a key.
    if projection.is_empty() {
        projection.push(Sql::int(1).aliased("witness"));
    }
    let mut rows = Select::new(projection);
    rows.from = Some(From::aliased(source.clone(), "h"));
    rows
}

fn stage(ctes: &mut Ctes, query: Query) -> RelationRef {
    let name = format!("states_{}", ctes.len());
    ctes.push((name.clone(), query));
    RelationRef::Cte(name)
}

/// Count raw and stored pairs independently, including identical copies.
fn repeated(ctes: &mut Ctes, rows: &Rows) -> Query {
    let mut fields = project(&rows.keys, "h");
    let name = free_name(
        "multiplicity",
        &rows.keys.iter().map(|f| f.0.clone()).collect::<Vec<_>>(),
    );
    fields.push(
        Sql::call(Call::Count, [Sql::int(1)])
            .group_aggregate()
            .aliased(&name),
    );
    let mut grouped = select(&rows.source, fields);
    grouped.clauses.push(Clause::Group(
        rows.keys.iter().map(|f| column("h", f)).collect(),
    ));
    let summed = stage(ctes, grouped.query());
    let count = Sql::column("h", &name, PhysicalType::Int, false);
    let mut fields = project(&rows.keys, "h");
    fields.push(count.clone().aliased(&name));
    let mut conflicts = select(&summed, fields);
    conflicts.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Greater,
        count,
        Sql::int(1),
        false,
    )]));
    conflicts.query()
}

/// The image of a Unit key: one row exactly when some state exists. An
/// ungrouped count always yields one row; keeping a positive count drops
/// it for an empty history.
fn unit_witness(ctes: &mut Ctes, source: &RelationRef) -> RelationRef {
    let total = Sql::call(Call::Count, [Sql::int(1)])
        .group_aggregate()
        .aliased("witness");
    let counted = stage(ctes, select(source, vec![total]).query());
    let witness = Sql::column("h", "witness", PhysicalType::Int, false);
    let mut observed = select(&counted, vec![witness.clone().aliased("witness")]);
    observed.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Greater,
        witness,
        Sql::int(0),
        false,
    )]));
    stage(ctes, observed.query())
}

/// A required reference to Unit has no physical components. Its presence
/// follows from the selected version. An empty target contributes exactly
/// one row to this cross join, so the referring row is never lost.
pub(in crate::sql) fn missing_unit(
    ctes: &mut Ctes,
    rows: &mut Select,
    target: &RelationRef,
) -> Sql {
    let total = Sql::call(Call::Count, [Sql::int(1)])
        .group_aggregate()
        .aliased("n");
    let count = stage(ctes, select(target, vec![total]).query());
    rows.joins
        .push(JoinClause::Cross(From::aliased(count, "linked")));
    Sql::binary(
        Operator::Equal,
        Sql::column("linked", "n", PhysicalType::Int, false),
        Sql::int(0),
        false,
    )
}

/// Identity and current are keyed by precisely the same roles. Only the
/// latter reads the payload of the greatest revision, even if it is Deleted.
fn image(
    ctes: &mut Ctes,
    states: &Rows,
    revision: &Field,
    current: Option<(&Field, &[Field])>,
) -> RelationRef {
    if states.keys.is_empty() && current.is_none() {
        return unit_witness(ctes, &states.source);
    }
    let mut fields = project(&states.keys, "h");
    if current.is_some() {
        fields.push(
            Sql::call(Call::Max, [column("h", revision)])
                .group_aggregate()
                .aliased(&revision.0),
        );
    }
    let mut grouped = select(&states.source, fields);
    // Without keys MAX alone yields NULL for an empty history, which will
    // not join to a revision.
    if !states.keys.is_empty() {
        grouped.clauses.push(Clause::Group(
            states.keys.iter().map(|f| column("h", f)).collect(),
        ));
    }
    let keys = stage(ctes, grouped.query());
    let Some((version, payload)) = current else {
        return keys;
    };
    let mut fields = project(&states.keys, "h");
    fields.extend(project(payload, "h"));
    let mut latest = select(&states.source, fields);
    latest.joins.push(JoinClause::Equal {
        target: From::aliased(keys, "latest"),
        keys: states
            .keys
            .iter()
            .chain([revision])
            .map(|field| JoinKey {
                probe: column("h", field),
                column: field.0.clone(),
                null_safe: false,
            })
            .collect(),
        inner: true,
    });
    // Labels of live branches are positive. A deletion has none and the label
    // of an error is negative (docs/history-input.md §4).
    latest.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Greater,
        column("h", version),
        Sql::int(0),
        false,
    )]));
    stage(ctes, latest.query())
}

/// Empty deliveries also advance the upper bound of a pinned slice.
fn catalog_mismatches<'a>(
    ctes: &mut Ctes,
    owner: String,
    batches: impl Iterator<Item = (&'a str, &'a typeql_protocol::refresh::Batch)>,
) -> Result<Query> {
    let mut expected = Vec::new();
    for (generation, batch) in batches {
        let stamp = i64::try_from(batch.published_at)
            .ok()
            .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, batch.published_at_nanos))
            .ok_or_else(|| {
                crate::CoreError::UnavailableReference("время публикации вне диапазона".into())
            })?;
        let timestamp = crate::sql::scalar::timestamp_literal(
            &stamp.to_rfc3339_opts(chrono::SecondsFormat::Nanos, false),
        );
        expected.push(
            Select::new(vec![
                Sql::text(generation).aliased("GENERATION"),
                Sql::int(batch.batch_id).aliased("BATCH_ID"),
                timestamp.aliased("PUBLISHED_AT"),
                Sql::bool(batch.breaking).aliased("BREAKING"),
            ])
            .query(),
        );
    }
    let keys = vec![
        ("GENERATION".into(), PhysicalType::Text),
        ("BATCH_ID".into(), PhysicalType::Int),
        ("PUBLISHED_AT".into(), PhysicalType::Timestamp),
        ("BREAKING".into(), PhysicalType::Bool),
    ];
    let observed = Rows {
        source: RelationRef::Batches(owner),
        keys: keys.clone(),
        value: None,
    };
    let required = Rows {
        source: stage(ctes, Query::union(expected)),
        keys,
        value: None,
    };
    crosschecks::coverage(ctes, &observed, &required, false)
}

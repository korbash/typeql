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

fn select(source: &RelationRef, projection: Vec<Sql>) -> Select {
    let mut rows = Select::new(projection);
    rows.from = Some(From::aliased(source.clone(), "h"));
    rows
}

fn stage(ctes: &mut Ctes, query: Query) -> RelationRef {
    let name = format!("states_{}", ctes.len());
    ctes.push((name.clone(), query));
    RelationRef::Cte(name)
}

/// A supplier is allowed to deliver identical copies. Group on *all*
/// payload columns, including the nullable version. A distinct payload
/// remains a separate row and therefore a conflict on the full key.
fn normalize(ctes: &mut Ctes, raw: &RelationRef, fields: &[Field], batch: &Field) -> RelationRef {
    let mut columns = project(fields, "h");
    columns.push(
        Sql::call(Call::Min, [column("h", batch)])
            .group_aggregate()
            .aliased(&batch.0),
    );
    let mut rows = select(raw, columns);
    rows.clauses.push(Clause::Group(
        fields.iter().map(|f| column("h", f)).collect(),
    ));
    stage(ctes, rows.query())
}

/// A raw conflict and a duplicate in accepted storage are independent
/// claims. The latter is a violation even when both copies agree.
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

/// Identity and current are keyed by precisely the same roles. Only the
/// latter reads the payload of the greatest revision, even if it is Deleted.
fn image(
    ctes: &mut Ctes,
    states: &Rows,
    revision: &Field,
    current: Option<(&Field, &[Field])>,
) -> RelationRef {
    let mut fields = project(&states.keys, "h");
    if current.is_some() {
        fields.push(
            Sql::call(Call::Max, [column("h", revision)])
                .group_aggregate()
                .aliased(&revision.0),
        );
    }
    let mut grouped = select(&states.source, fields);
    grouped.clauses.push(Clause::Group(
        states.keys.iter().map(|f| column("h", f)).collect(),
    ));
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
    latest
        .clauses
        .push(Clause::Where(vec![column("h", version).is_null(true)]));
    stage(ctes, latest.query())
}

/// Check each snapshot on the raw bag. The prefix includes every delta
/// and tombstone before the snapshot, never a later delivery.
fn snapshot_mismatches(
    ctes: &mut Ctes,
    raw: &RelationRef,
    keys: &[Field],
    revision: &Field,
    batch: &Field,
    boundary: u64,
) -> Query {
    let labels: Vec<Field> = keys
        .iter()
        .enumerate()
        .map(|(i, f)| (format!("id_{i}"), f.1))
        .collect();
    let mut fields: Vec<_> = keys
        .iter()
        .zip(&labels)
        .map(|(key, label)| column("h", key).aliased(&label.0))
        .collect();
    let present = Sql::binary(
        Operator::Equal,
        column("h", batch),
        Sql::int(boundary),
        false,
    );
    let at_snapshot = Sql::case(
        [(present.clone(), column("h", revision))],
        crate::sql::typed_null(revision.1),
    );
    let occurrence = Sql::case([(present, Sql::int(1))], Sql::int(0));
    fields.extend([
        Sql::call(Call::Sum, [occurrence])
            .group_aggregate()
            .aliased("copies"),
        Sql::call(Call::Max, [at_snapshot])
            .group_aggregate()
            .aliased("observed"),
        Sql::call(Call::Max, [column("h", revision)])
            .group_aggregate()
            .aliased("latest"),
    ]);
    let mut grouped = select(raw, fields);
    grouped.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::LessEqual,
        column("h", batch),
        Sql::int(boundary),
        false,
    )]));
    grouped
        .clauses
        .push(Clause::Group(keys.iter().map(|f| column("h", f)).collect()));
    let totals = stage(ctes, grouped.query());
    let copies = Sql::column("h", "copies", PhysicalType::Int, false);
    let observed = Sql::column("h", "observed", revision.1, true);
    let latest = Sql::column("h", "latest", revision.1, true);
    let mut fields = project(&labels, "h");
    fields.extend([
        copies.clone().aliased("copies"),
        observed.clone().aliased("observed"),
        latest.clone().aliased("latest"),
    ]);
    let mut bad = select(&totals, fields);
    let equal = Sql::compare(relation::Binary::NullSafe, observed, latest, true);
    bad.clauses.push(Clause::Where(vec![Sql::predicates(
        false,
        true,
        [
            Sql::binary(Operator::NotEqual, copies, Sql::int(1), false),
            Sql::unary(Unary::Not, equal, true),
        ],
    )]));
    bad.query()
}

/// Compare complete catalog rows, not just the batches seen in H. Empty
/// deliveries and repeats also advance the upper bound of a pinned slice.
fn catalog_mismatches(
    ctes: &mut Ctes,
    owner: String,
    generation: &str,
    batches: &[typeql_protocol::refresh::HistoryBatch],
) -> Result<Query> {
    use typeql_protocol::refresh::BatchKind;
    let mut expected = Vec::new();
    for batch in batches {
        let stamp = i64::try_from(batch.published_at)
            .ok()
            .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, batch.published_at_nanos))
            .ok_or_else(|| {
                crate::CoreError::UnavailableReference("время публикации вне диапазона".into())
            })?;
        let timestamp = crate::sql::scalar::timestamp_literal(
            &stamp.to_rfc3339_opts(chrono::SecondsFormat::Nanos, false),
        );
        let kind = match batch.kind {
            BatchKind::Snapshot => "snapshot",
            BatchKind::Delta => "delta",
        };
        expected.push(
            Select::new(vec![
                Sql::text(generation).aliased("GENERATION"),
                Sql::int(batch.batch_id).aliased("BATCH_ID"),
                timestamp.aliased("PUBLISHED_AT"),
                Sql::bool(batch.breaking).aliased("BREAKING"),
                Sql::text(kind).aliased("KIND"),
            ])
            .query(),
        );
    }
    let keys = vec![
        ("GENERATION".into(), PhysicalType::Text),
        ("BATCH_ID".into(), PhysicalType::Int),
        ("PUBLISHED_AT".into(), PhysicalType::Timestamp),
        ("BREAKING".into(), PhysicalType::Bool),
        ("KIND".into(), PhysicalType::Text),
    ];
    let observed = Rows {
        source: RelationRef::Batches(owner),
        keys: keys.clone(),
        value: None,
    };
    let required = Rows {
        source: stage(ctes, Query::union(expected, true)),
        keys,
        value: None,
    };
    crosschecks::coverage(ctes, &observed, &required, false)
}

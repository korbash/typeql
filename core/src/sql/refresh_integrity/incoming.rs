//! Validate refinements before folding events. In particular a bad
//! intermediate value cannot be repaired by a later update in this batch.
use super::*;
use typeql_protocol::refresh::FactContract;

fn refinements(
    store: &Store,
    rows: &TestRelation<'_>,
    fact: Option<&FactContract>,
    sql: Dialect,
) -> Result<Vec<String>> {
    let null = Type::builtin(BuiltinKind::Null);
    let mut checked = Vec::new();
    for (name, declared) in &rows.columns {
        // The executor supplies the canonical timestamp from arrival history.
        if fact.is_some_and(|f| name == &f.ingested_at) {
            continue;
        }
        if fact.is_some_and(|f| name == &f.version) {
            // The version check covers the source declaration. A filtered
            // application can make the physical slot strictly narrower.
            let slot = rows
                .equations
                .iter()
                .find(|eq| eq.column.as_ref() == Some(name))
                .ok_or("missing version binding")?;
            let field =
                crate::storage::bindings::fact::direct_field(slot.target, &mut store.fetch())?
                    .ok_or("missing version declaration")?;
            if crate::storage::bindings::declared_type(store, &field)?.subtype(declared)? {
                continue;
            }
        }
        let clean = declared.without_null(&null)?;
        let (carrier, read) = untrusted_type(declared)?;
        let kind = P::logical(declared)?;
        if read != ReadAs::Carrier
            || (sql == Dialect::Sqlite && matches!(kind, P::Date | P::Timestamp | P::Time))
        {
            return Err(format!(
                "{}.{name}: cannot validate {} values in {}",
                rows.representation.name,
                declared.presentation()?,
                sql.as_str()
            )
            .into());
        }
        // The protocol validation already checks the physical class and
        // Boolean range. Never reduce a literal/refinement to that class.
        if (kind == P::Int && &clean == store.sdk_types().require("Integer")?)
            || carrier.without_null(&null)?.subtype(&clean)?
        {
            continue;
        }
        checked.push(name.clone());
    }
    Ok(checked)
}

fn batch(
    rows: &TestRelation<'_>,
    checked: &[String],
    input: String,
    batch_id: u64,
) -> Result<Query> {
    let update = Sql::binary(
        Operator::Equal,
        Sql::column("e", "_op", P::Text, false),
        Sql::text("update"),
        true,
    );
    let mut columns = Vec::new();
    for (name, declared) in &rows.columns {
        let key = rows.key.contains(name);
        if key || checked.contains(name) {
            let value = Sql::column("e", name, P::logical(declared)?, true);
            // Deletes carry only the key. Their other columns are arbitrary
            // and must not even be parsed as values.
            let value = if key {
                value
            } else {
                Sql::case([(update.clone(), value)], Sql::null())
            };
            columns.push(value.aliased(name));
        }
    }
    let mut select = Select::new(columns);
    select.from = Some(From::aliased(RelationRef::Table(input), "e"));
    select.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Equal,
        Sql::column("e", "_batch_id", P::Int, false),
        Sql::int(batch_id),
        false,
    )]));
    Ok(select.query())
}

pub(in crate::sql) fn incoming_values(
    store: &Store,
    rows: &TestRelation<'_>,
    fact: Option<&FactContract>,
    sql: Dialect,
    delivery: Option<(String, u64)>,
) -> Result<Option<Job>> {
    let checked = refinements(store, rows, fact, sql)?;
    if checked.is_empty() {
        return Ok(None);
    }
    let (mut ctes, mut violations) = integrity::values(store, rows, &checked)?;
    let (id, scan) = if let Some((table, batch_id)) = delivery {
        let query = batch(rows, &checked, table, batch_id)?;
        ctes.insert(0, ("incoming".into(), query));
        (
            format!("batch_{batch_id}_promises"),
            RelationRef::Cte("incoming".into()),
        )
    } else {
        ("state_promises".into(), stage(sql))
    };
    redirect(
        &mut ctes,
        &mut violations,
        &physical(&address(rows.representation)?),
        scan,
    )?;
    check(id, &ctes, violations, sql).map(Some)
}

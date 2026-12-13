//! Validate refinements before folding events. In particular a bad
//! intermediate value cannot be repaired by a later update in this batch.
use super::*;

fn refinements(store: &Store, rows: &TestRelation<'_>, sql: Dialect) -> Result<Vec<String>> {
    let null = Type::builtin(BuiltinKind::Null);
    let mut checked = Vec::new();
    for (name, declared) in &rows.columns {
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
    input: &crate::refresh::Address,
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
    select.from = Some(From::aliased(
        RelationRef::Table(format!("{}.{}", input.database, input.table)),
        "e",
    ));
    select.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Equal,
        Sql::column("e", "_batch_id", P::Int, false),
        Sql::int(batch_id),
        false,
    )]));
    Ok(select.query())
}

pub(crate) fn incoming_values(
    store: &Store,
    source: &Representation,
    dialect_name: &str,
    batch_id: u64,
) -> Result<Option<Job>> {
    let Fill::Changes(changes) = &source.fill else {
        return Err("expected ingest source".into());
    };
    let sql = Dialect::try_from(dialect_name)?;
    let publications = store.published_bindings(BindingKind::Table)?;
    let binding = publications
        .iter()
        .find(|(_, record)| {
            matches!(
                &record.contract, Contract::Representation(rep) if rep.name == source.name
            )
        })
        .ok_or("missing published ingest source")?;
    let rows = TestRelation::new(store, &binding.0, source)?;
    let checked = refinements(store, &rows, sql)?;
    if checked.is_empty() {
        return Ok(None);
    }
    relation::with_interning(|| {
        let (mut ctes, mut violations) = integrity::values(store, &rows, &checked)?;
        let name = "incoming";
        redirect(
            &mut ctes,
            &mut violations,
            &physical(&address(source)?),
            RelationRef::Cte(name.into()),
        )?;
        ctes.insert(
            0,
            (
                name.into(),
                batch(&rows, &checked, &changes.input, batch_id)?,
            ),
        );
        check(format!("batch_{batch_id}_promises"), &ctes, violations, sql).map(Some)
    })
}

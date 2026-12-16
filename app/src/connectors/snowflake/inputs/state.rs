//! Validate the physical cut in Snowflake. Only metadata and scalar
//! aggregates leave the database. State hashes include all rows, even those
//! that are invisible in current(), and every journal entry and first batch.
use super::*;

type Layout = BTreeMap<String, SchemaColumn>;

pub(super) fn companion(a: &Address, suffix: &str) -> Address {
    Address {
        database: a.database.clone(),
        table: format!("{}{suffix}", a.table),
    }
}

pub(super) fn exists(db: &Db, a: &Address) -> Result<bool> {
    let parts = a
        .database
        .split('.')
        .chain(a.table.split('.'))
        .collect::<Vec<_>>();
    let (database, schema, name) = match parts.as_slice() {
        [s, t] => (db.database.as_str(), *s, *t),
        [d, s, t] => (*d, *s, *t),
        _ => return Err("refresh: invalid Snowflake table path".into()),
    };
    Ok(scalar(
        db,
        &format!(
            "SELECT COUNT(*) FROM {}.INFORMATION_SCHEMA.TABLES
         WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {}",
            quote(database),
            lit(schema),
            lit(name)
        ),
    )?
    .parse::<u64>()?
        > 0)
}

fn scalar(db: &Db, sql: &str) -> Result<String> {
    let mut rows = db.query(sql)?;
    if rows.len() == 1 && rows[0].len() == 1 {
        return rows[0]
            .pop()
            .flatten()
            .ok_or_else(|| "refresh: unexpected NULL".into());
    }
    Err("refresh: expected a single Snowflake aggregate".into())
}

fn layouts(d: &Definition) -> Result<Vec<(Address, Layout)>> {
    let mut tables = vec![
        (d.address.clone(), derived::layout(d)?),
        (
            companion(&d.address, "_CHANGES"),
            derived::journal_layout(d)?,
        ),
    ];
    if d.history.is_some() {
        let columns = [
            ("GENERATION", "VARCHAR"),
            ("BATCH_ID", "NUMBER(38,0)"),
            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
            ("BREAKING", "BOOLEAN"),
            ("KIND", "VARCHAR"),
        ]
        .into_iter()
        .map(|(name, ty)| {
            (
                name.to_owned(),
                SchemaColumn {
                    ty: ty.to_owned(),
                    nullable: false,
                },
            )
        })
        .collect();
        tables.push((companion(&d.address, "__typeql_batches"), columns));
    }
    Ok(tables)
}

pub(in super::super) fn state_hash(_db: &Db, plan: &RefreshPlan) -> Result<String> {
    let mut hashes = Vec::new();
    for (a, layout) in layouts(&plan.definition)? {
        let sql = registry::digest_sql(&table(&a), &layout)?;
        hashes.push(format!("(SELECT DIGEST FROM ({sql}))"));
    }
    Ok(format!("SHA2(CONCAT({}), 256)", hashes.join(", ")))
}

// This consumer provisions a closed layout before first publication or
// migration. New fields must start empty. Hash the previous columns alone
// until the backfill and the new commitment are published together.
pub(super) fn verify(db: &Db, d: &Definition, saved: Option<&Archive>) -> Result<()> {
    verify_layout(db, d, saved.map(|a| &a.head.receipt.definition))?;
    verify_contents(db, d, saved)
}

pub(super) fn verify_layout(db: &Db, d: &Definition, saved: Option<&Definition>) -> Result<()> {
    let old = saved.map(layouts).transpose()?;
    for (a, expected) in layouts(d)? {
        if registry::schema(db, &a)? != expected {
            return Err(format!("refresh: unexpected Snowflake layout for {}", a.table).into());
        }
        let relation = table(&a);
        let invalid = if let Some(old) = &old {
            let prior = &old
                .iter()
                .find(|(p, _)| p == &a)
                .ok_or("refresh: missing previous physical layout")?
                .1;
            if !prior
                .iter()
                .all(|(name, ty)| expected.get(name) == Some(ty))
            {
                return Err("refresh: incompatible Snowflake layout migration".into());
            }
            expected
                .keys()
                .filter(|n| !prior.contains_key(*n))
                .map(|n| format!("{} IS NOT NULL", quote(n)))
                .collect::<Vec<_>>()
                .join(" OR ")
        } else {
            "TRUE".to_owned()
        };
        if !invalid.is_empty()
            && scalar(
                db,
                &format!("SELECT COUNT(*) FROM {relation} WHERE {invalid}"),
            )? != "0"
        {
            return Err("refresh: unowned rows in a provisioned Snowflake layout".into());
        }
    }
    Ok(())
}

fn verify_contents(db: &Db, d: &Definition, saved: Option<&Archive>) -> Result<()> {
    let Some(archive) = saved else { return Ok(()) };
    let head = &archive.head;
    let state = table(&d.address);
    let mut groups = Vec::new();
    for (relation, mut keys) in [
        (state.clone(), Vec::<String>::new()),
        (journal(d), vec!["GENERATION".into(), "VERSION".into()]),
    ] {
        let current = keys.is_empty();
        for name in &head.receipt.definition.key {
            keys.push(if current {
                quote(name)
            } else {
                quote(&format!("key_{name}"))
            });
        }
        let group = if keys.is_empty() {
            String::new()
        } else {
            format!("GROUP BY {}", keys.join(", "))
        };
        groups.push(format!(
            "SELECT COUNT(*) FROM {relation} {group} HAVING COUNT(*) > 1"
        ));
    }
    if d.history.is_some() {
        groups.push(format!(
            "SELECT COUNT(*) FROM {} GROUP BY GENERATION, BATCH_ID HAVING COUNT(*) > 1",
            table(&companion(&d.address, "__typeql_batches"))
        ));
    }
    let sql = format!(
        "SELECT IFF((SELECT COUNT(*) FROM {state}) = {} AND NOT EXISTS ({})
                    AND {} = {}, 1, 0)",
        head.receipt.counters.rows_after,
        groups.join(" UNION ALL "),
        state_hash(db, &head.plan)?,
        lit(&head.hash),
    );
    if scalar(db, &sql)? != "1" {
        return Err("refresh: changed Snowflake contents, count or duplicate key".into());
    }
    Ok(())
}

pub(super) fn journal_count(db: &Db, d: &Definition, lower: u64, to: &Position) -> Result<u64> {
    Ok(scalar(
        db,
        &format!(
            "SELECT COUNT(*) FROM {} WHERE GENERATION = {} AND VERSION > {lower} AND VERSION <= {}",
            journal(d),
            lit(&to.generation),
            to.version
        ),
    )?
    .parse()?)
}

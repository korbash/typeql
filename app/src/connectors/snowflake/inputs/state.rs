//! Commit each journal delta. Reconcile the entire database only during an audit.
use super::*;

type Layout = BTreeMap<String, SchemaColumn>;

pub(super) fn companion(a: &Address, suffix: &str) -> Address {
    Address {
        database: a.database.clone(),
        table: format!("{}{suffix}", a.table),
    }
}

pub(super) fn exists(db: &Db, a: &Address) -> Result<bool> {
    let a = db.physical(a)?;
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

pub(in super::super) fn layouts(d: &Definition, trusted: bool) -> Result<Vec<(Address, Layout)>> {
    let mut tables = vec![(d.address.clone(), derived::layout(d)?)];
    if !d.view {
        tables.push((
            companion(&d.address, "_CHANGES"),
            derived::journal_layout(d)?,
        ));
    }
    if d.history.is_some() {
        let columns = [
            ("GENERATION", "VARCHAR"),
            ("BATCH_ID", "NUMBER(38,0)"),
            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
            ("BREAKING", "BOOLEAN"),
            ("ROWS", "NUMBER(38,0)"),
            ("CONTENT_HASH", "VARCHAR"),
        ]
        .into_iter()
        .filter(|(name, _)| !trusted || *name != "CONTENT_HASH")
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

pub(in super::super) fn state_hash(d: &Definition, position: &Position) -> Result<String> {
    if d.view {
        // There is no delta journal. The sealed plan and its receipt
        // authenticate the prefix. Never hash a moving view as a snapshot.
        return Ok(lit(&fingerprint(&("view_cut_v1", d, position))));
    }
    let patch = format!(
        "{} WHERE GENERATION = {} AND VERSION = {}",
        journal(d),
        lit(&position.generation),
        position.version
    );
    let digest = registry::digest_sql(&patch, &derived::journal_layout(d)?)?;
    Ok(format!("(SELECT DIGEST FROM ({digest}))"))
}

// This consumer provisions a closed layout before first publication or
// migration. New fields must start empty. Hash the previous columns alone
// until the backfill and the new commitment are published together.
pub(super) fn verify(db: &Db, plan: &RefreshPlan, saved: Option<&Archive>) -> Result<()> {
    verify_layout(db, plan, saved.map(|a| &a.head.receipt.definition))?;
    verify_contents(db, &plan.definition, saved)
}

pub(super) fn verify_layout(db: &Db, plan: &RefreshPlan, saved: Option<&Definition>) -> Result<()> {
    let d = &plan.definition;
    if let Some(routes) = &db.inline {
        if d.view {
            routes.check(d)?;
            if saved.is_some_and(|p| p != d) {
                return Err("refresh: view definition changed in place".into());
            }
            return Ok(());
        }
    }
    let old = saved.map(|d| layouts(d, db.trusted)).transpose()?;
    for (a, expected) in layouts(d, db.trusted)? {
        let mut actual = registry::schema(db, &a)?;
        if d.view {
            if !db.trusted || db.named_slot().is_none() {
                return Err("refresh: untrusted view layout".into());
            }
            // DESCRIBE does not preserve NOT NULL on view expressions.
            // Types and names remain exact. Required values are verified
            // by the ingestion and reader checks against actual rows.
            for (name, column) in &mut actual {
                if let Some(slot) = expected.get(name) {
                    column.nullable = slot.nullable;
                }
            }
        }
        if db.trusted
            && d.history.is_some()
            && a == d.address.batches()
            && actual
                .get("CONTENT_HASH")
                .is_some_and(|c| c.ty == "VARCHAR" && c.nullable)
        {
            actual.remove("CONTENT_HASH");
        }
        if actual != expected {
            return Err(format!("refresh: unexpected Snowflake layout for {}", a.table).into());
        }
        if d.view {
            if saved.is_some_and(|prior| prior != d) {
                return Err("refresh: view definition changed in place".into());
            }
            continue;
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
    for run in &archive.writes {
        if d.view {
            if run.receipt.definition != *d
                || run.hash != fingerprint(&("view_cut_v1", d, &run.receipt.publication))
            {
                return Err("refresh: changed Snowflake view cut".into());
            }
            continue;
        }
        let hash = state_hash(&run.receipt.definition, &run.receipt.publication)?;
        if scalar(db, &format!("SELECT {hash}"))? != run.hash {
            return Err("refresh: changed Snowflake journal".into());
        }
    }
    if d.history.is_some() {
        let catalog = table(&companion(&d.address, "__typeql_batches"));
        if let Some(routes) = db.inline.as_ref().filter(|_| d.view) {
            // Check the small membership index against immutable receipts,
            // including zero-row parts and duplicate or unexpected mappings.
            let source = lit(&d.input.as_ref().ok_or("missing history input")?.scan());
            let mut parts = vec![];
            for run in &archive.writes {
                for batch in &run
                    .bound()?
                    .history
                    .as_ref()
                    .ok_or("missing recorded delivery")?
                    .batches
                {
                    for part in &batch.parts {
                        parts.push((batch.batch_id, part.schema_version));
                    }
                }
            }
            parts.sort_unstable();
            let rows=db.query(&format!("SELECT BATCH_ID,SCHEMA_VERSION FROM {} WHERE SOURCE={source} ORDER BY BATCH_ID,SCHEMA_VERSION",routes.parts()?))?;
            if !rows.into_iter().eq(parts
                .into_iter()
                .map(|(b, s)| vec![Some(b.to_string()), Some(s.to_string())]))
            {
                return Err("refresh: changed Snowflake part membership".into());
            }
        }
        // A release audit compares all confirmed headers in one read per
        // view. Never issue one SQL statement per historical delivery.
        let mut headers = if d.view {
            Some(
                db.query(&format!(
                    r#"SELECT GENERATION,BATCH_ID,LOWER(TO_VARCHAR(BREAKING)),
                TO_VARCHAR(DATE_PART(epoch_nanosecond,PUBLISHED_AT)),"ROWS"
                FROM {catalog} ORDER BY BATCH_ID"#
                ))?
                .into_iter(),
            )
        } else {
            None
        };
        let mut count = 0u64;
        for run in &archive.writes {
            let input = run
                .bound()?
                .intervals
                .first()
                .ok_or("missing history input")?;
            for batch in &input.batches {
                let at = u128::from(batch.published_at) * 1_000_000_000
                    + u128::from(batch.published_at_nanos);
                if let Some(rows) = &mut headers {
                    let expected = [
                        input.to.generation.clone(),
                        batch.batch_id.to_string(),
                        batch.breaking.to_string(),
                        at.to_string(),
                        batch.rows.to_string(),
                    ]
                    .map(Some);
                    if rows.next().as_deref() != Some(expected.as_slice()) {
                        return Err("refresh: changed Snowflake batch reference".into());
                    }
                    continue;
                }
                let digest = if db.trusted {
                    String::new()
                } else {
                    let delivery = run
                        .bound()?
                        .history
                        .as_ref()
                        .and_then(|r| r.batches.iter().find(|b| b.batch_id == batch.batch_id))
                        .ok_or("missing recorded delivery")?;
                    format!(" AND CONTENT_HASH={}", lit(&delivery.content_hash()?))
                };
                let sql=format!("SELECT COUNT(*) FROM {catalog} WHERE \"ROWS\"={}{digest} AND GENERATION={} AND BATCH_ID={} AND PUBLISHED_AT=TO_TIMESTAMP_TZ({at},9) AND BREAKING={}",batch.rows,lit(&input.to.generation),batch.batch_id,batch.breaking);
                if scalar(db, &sql)? != "1" {
                    return Err("refresh: changed Snowflake batch reference".into());
                }
                count += 1;
            }
        }
        let extra = match headers {
            Some(mut rows) => rows.next().is_some(),
            None => scalar(db, &format!("SELECT COUNT(*) FROM {catalog}"))? != count.to_string(),
        };
        if extra {
            return Err("refresh: unexpected Snowflake batch reference".into());
        }
    }
    if d.view {
        return Ok(());
    }
    let state = table(&d.address);
    let mut matching = d
        .slots
        .iter()
        .map(|s| {
            format!(
                "t.{} IS NOT DISTINCT FROM j.{}",
                quote(&s.name),
                quote(&format!("new_{}", s.name))
            )
        })
        .collect::<Vec<_>>();
    if d.history.is_none() {
        let same = d
            .key
            .iter()
            .map(|k| {
                format!(
                    " AND n.{0} IS NOT DISTINCT FROM j.{0}",
                    quote(&format!("key_{k}"))
                )
            })
            .collect::<String>();
        matching.push(format!("j.GENERATION = {} AND NOT EXISTS (SELECT 1 FROM {} n WHERE n.GENERATION=j.GENERATION AND n.VERSION>j.VERSION{same})",lit(&head.receipt.publication.generation),journal(d)));
    }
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
    let sql = format!(
        "SELECT IFF((SELECT COUNT(*) FROM {state}) = {} AND NOT EXISTS ({})
                    AND NOT EXISTS (SELECT 1 FROM {state} t WHERE NOT EXISTS (SELECT 1 FROM {} j WHERE j.IS_PRESENT AND {})), 1, 0)",
        head.receipt.counters.rows_after,
        groups.join(" UNION ALL "),
        journal(d), matching.join(" AND "),
    );
    if scalar(db, &sql)? != "1" {
        return Err("refresh: changed Snowflake contents, count or duplicate key".into());
    }
    Ok(())
}

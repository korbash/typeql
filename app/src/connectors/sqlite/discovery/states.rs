//! Read the batches of a history input from their registry. The rows of the
//! input are decoded and checked by the compiler's SQL.
use super::*;

pub(crate) struct Prefix {
    pub batches: Vec<Batch>,
    pub published_at: u64,
    pub published_at_nanos: u32,
}

fn ordinary_table(db: &Connection, address: &Address) -> Result<Physical> {
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list
         WHERE schema=? COLLATE NOCASE AND name=? COLLATE NOCASE AND type='table')",
        [&address.database, &address.table],
        |r| r.get(0),
    )?;
    if !ordinary {
        return Err("registry: missing or non-table state input".into());
    }
    inspect_columns(db, address, true)
}

fn check_layout(db: &Connection, registry: &Address, d: &Definition) -> Result<()> {
    let expected = ["source", "batch_id", "breaking", "published_at", "rows"];
    if names(&ordinary_table(db, registry)?.ordered) != expected.map(String::from).into() {
        return Err(format!(
            "registry: expected history v{HISTORY_VERSION} BATCHES ({})",
            expected.join(", ")
        )
        .into());
    }
    let input = d.input.as_ref().ok_or("registry: missing state input")?;
    let physical = ordinary_table(db, input)?;
    d.validate_input(&physical.layout, SchemaProfile::Sqlite)
        .map_err(|why| format!("registry: {why}").into())
}

pub(crate) enum Input<'a> {
    Published,
    Standalone,
    Http(&'a Batch),
}

pub(crate) fn discover(
    db: &Connection,
    registry: &Address,
    d: &Definition,
    window: Window,
    mode: Input<'_>,
) -> Result<Prefix> {
    check_layout(db, registry, d)?;
    let address = d.input.as_ref().ok_or("registry: missing state input")?;
    let source = address.scan();
    let mut headers = table(registry);
    if matches!(mode, Input::Standalone) {
        let last: u64 = db.query_row(
            &format!("SELECT coalesce(max(batch_id),0) FROM {headers} WHERE source=?"),
            [&source],
            |r| r.get(0),
        )?;
        if last != window.after {
            return Err(
                "registry: BATCHES must match the history head, stage requests in _TQ_DRAFTS"
                    .into(),
            );
        }
        if storage::exists(db, &registry.database, "_TQ_DRAFTS")? {
            headers = format!("{}._TQ_DRAFTS", quote(&registry.database));
        }
    }
    let mut batches = Vec::new();
    let mut observed = window.after;
    let mut time = (0, 0);
    if let Input::Http(batch) = mode {
        if batch.batch_id != observed + 1 {
            return Err("stale: wrong predecessor".into());
        }
        time = (batch.published_at, batch.published_at_nanos);
        observed = batch.batch_id;
        batches.push(batch.clone());
    } else {
        let mut statement = db.prepare(&format!(
            "SELECT source,batch_id,breaking,published_at,rows FROM {headers}
             WHERE source=?1 AND batch_id<=?2 AND batch_id>?3 ORDER BY batch_id"
        ))?;
        let mut rows = statement.query(params![source, window.through, window.after])?;
        while let Some(row) = rows.next()? {
            let id = row
                .get::<_, u64>(1)
                .map_err(|_| "registry: invalid batch_id")?;
            if row.get_ref(0)?.as_str()? != source || id != observed + 1 {
                return Err(format!(
                    "registry: gap, duplicate or source alias at batch {}",
                    observed + 1
                )
                .into());
            }
            let breaking = match row.get::<_, i64>(2)? {
                0 => false,
                1 => true,
                _ => return Err(format!("registry: invalid breaking flag at batch {id}").into()),
            };
            let count = row
                .get::<_, u64>(4)
                .map_err(|_| format!("registry: invalid rows at batch {id}"))?;
            time = timestamp(row.get_ref(3)?, true)?;
            batches.push(Batch::registered(
                address, id, breaking, time.0, time.1, count,
            ));
            observed = id;
        }
    }
    if observed == 0 {
        return Err("registry: missing initial batch".into());
    }
    if batches.is_empty() {
        // A family reads only the next draft. A gap must not masquerade
        // as an empty queue, in particular when changing a contract.
        if matches!(mode, Input::Standalone)
            && d.history.as_ref().is_some_and(|h| h.family)
            && db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {headers} WHERE source=? AND batch_id>?)"),
                params![source, observed],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err("registry: gap in pending family batches".into());
        }
        let last = db.query_row(
            &format!(
                "SELECT published_at FROM {} WHERE source=? AND batch_id=?",
                table(registry)
            ),
            params![source, observed],
            |r| r.get::<_, rusqlite::types::Value>(0),
        )?;
        time = timestamp((&last).into(), true)?;
    }
    Ok(Prefix {
        batches,
        published_at: time.0,
        published_at_nanos: time.1,
    })
}

/// The registry row of a requested batch, with the rows it really has.
pub(crate) fn observe(
    db: &Connection,
    source: &Address,
    request: &publish::PublishRequest,
    time: Duration,
) -> Result<Batch> {
    let rows = db.query_row(
        &format!("SELECT count(*) FROM {} WHERE _batch_id=?", table(source)),
        [request.batch_id],
        |row| row.get(0),
    )?;
    Ok(Batch::registered(
        source,
        request.batch_id,
        request.breaking,
        time.as_secs(),
        time.subsec_nanos(),
        rows,
    ))
}

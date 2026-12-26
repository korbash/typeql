//! Read the supplier's registry of batches. All the reads here are covered by
//! the caller's coordination revision, including re-discovery before
//! publication. No session state survives a protocol request.
use super::*;
use std::collections::BTreeMap;

mod digest;
pub(super) use digest::{digest_sql, table_fingerprint};

type Layout = BTreeMap<String, InputColumn>;
type Row = Vec<Option<String>>;

/// The columns of BATCHES (docs/history-input.md).
pub(super) const BATCHES: &[(&str, &str)] = &[
    ("SOURCE", "VARCHAR"),
    ("BATCH_ID", "NUMBER(38,0)"),
    ("BREAKING", "BOOLEAN"),
    ("PUBLISHED_AT", "TIMESTAMP_TZ"),
    ("ROWS", "NUMBER(38,0)"),
];

fn required(row: &[Option<String>], index: usize) -> Result<&str> {
    row.get(index)
        .and_then(Option::as_deref)
        .ok_or_else(|| format!("registry: missing or NULL field {index}").into())
}

// The API carries exact epoch nanoseconds as decimal text. In particular,
// never route the fractional second through a JSON or Rust floating point.
fn publication(text: &str) -> Result<(u64, u32)> {
    let n: u128 = text.parse()?;
    if n >= 253_402_300_800_000_000_000 {
        return Err("registry: published_at out of range".into());
    }
    Ok(((n / 1_000_000_000) as u64, (n % 1_000_000_000) as u32))
}

fn batch(row: &Row, input: &Address) -> Result<Batch> {
    let (published_at, nanos) = publication(required(row, 3)?)?;
    Ok(Batch::registered(
        input,
        required(row, 1)?.parse()?,
        required(row, 2)?.parse()?,
        published_at,
        nanos,
        required(row, 4)?.parse()?,
    ))
}

// DESCRIBE emits widths even for default declarations. Preserve narrower
// numbers, timestamps and strings, so they cannot silently attest full width.
fn canonical(ty: &str) -> String {
    match ty.trim().to_ascii_uppercase().as_str() {
        "NUMBER" | "INT" | "INTEGER" | "BIGINT" | "NUMBER(38, 0)" => "NUMBER(38,0)",
        "TIMESTAMP_TZ(9)" => "TIMESTAMP_TZ",
        "TIME(9)" => "TIME",
        "VARCHAR(16777216)" | "TEXT" | "STRING" => "VARCHAR",
        "FLOAT" | "REAL" | "DOUBLE PRECISION" => "DOUBLE",
        "DECFLOAT(38)" => "DECFLOAT",
        other => other,
    }
    .to_owned()
}

pub(super) fn schema(db: &Db, address: &Address) -> Result<Layout> {
    let mut layout = Layout::new();
    for row in db.query(&format!("DESCRIBE TABLE {}", table(address)))? {
        let name = required(&row, 0)?;
        let ty = canonical(required(&row, 1)?);
        if required(&row, 2)? != "COLUMN" {
            return Err("unsupported Snowflake column kind".into());
        }
        let nullable = match required(&row, 3)? {
            "Y" => true,
            "N" => false,
            _ => return Err("invalid Snowflake column nullability".into()),
        };
        if layout
            .insert(name.into(), InputColumn { ty, nullable })
            .is_some()
        {
            return Err("duplicate Snowflake column".into());
        }
    }
    if layout.is_empty() {
        return Err("missing Snowflake input table".into());
    }
    Ok(layout)
}

pub(super) fn check_registry(db: &Db) -> Result<()> {
    let layout = schema(db, &db.registry)?;
    if layout.len() != BATCHES.len()
        || !BATCHES
            .iter()
            .all(|(name, ty)| layout.get(*name).is_some_and(|c| c.ty == *ty))
    {
        return Err(format!("invalid history v{HISTORY_VERSION} BATCHES registry layout").into());
    }
    Ok(())
}

fn check_input(db: &Db, d: &Definition) -> Result<()> {
    let input = d.input.as_ref().ok_or("missing Snowflake input")?;
    Ok(d.validate_input(&schema(db, input)?, SchemaProfile::Snowflake)?)
}

fn header_rows(db: &Db, headers: &Address, source: &str, predicate: &str) -> Result<Vec<Row>> {
    let registry = table(headers);
    let rows = db.query(&format!(
        "SELECT SOURCE,BATCH_ID,LOWER(TO_VARCHAR(BREAKING)),
                TO_VARCHAR(DATE_PART(epoch_nanosecond,PUBLISHED_AT)),\"ROWS\"
         FROM {registry} WHERE SOURCE={} AND {predicate}
         ORDER BY BATCH_ID",
        lit(source)
    ))?;
    if rows
        .iter()
        .any(|r| r.first().and_then(Option::as_deref) != Some(source))
    {
        return Err("registry: ambiguous source name".into());
    }
    Ok(rows)
}

fn read_batches(
    db: &Db,
    headers: &Address,
    input: &Address,
    after: u64,
    pinned: Option<u64>,
) -> Result<Vec<Batch>> {
    let source = input.scan();
    let bound = pinned.map_or(String::new(), |n| format!(" AND BATCH_ID<={n}"));
    let mut batches = Vec::new();
    for row in header_rows(db, headers, &source, &format!("BATCH_ID>{after}{bound}"))? {
        let item = batch(&row, input)?;
        if item.batch_id != after + batches.len() as u64 + 1 {
            return Err("registry: missing or repeated batch".into());
        }
        batches.push(item);
    }
    let through = after + batches.len() as u64;
    if through == 0 || pinned.is_some_and(|p| p != through) {
        return Err("registry: missing or non-contiguous batch".into());
    }
    if db.trusted {
        // The log of this server proves that each header is its own
        // acknowledgement and has not been rewritten since.
        let records = db.query(&format!(
            "SELECT BATCH_ID,BODY FROM _TQ_BATCH_LOG WHERE SOURCE={} AND BATCH_ID>{after} AND BATCH_ID<={through} ORDER BY BATCH_ID",
            lit(&source)
        ))?;
        if records.len() != batches.len() {
            return Err("registry: incomplete accepted input archive".into());
        }
        for (row, batch) in records.iter().zip(&batches) {
            let saved: publish::Confirmation = serde_json::from_str(required(row, 1)?)?;
            saved.verify(db, &source, &fingerprint(input))?;
            if required(row, 0)?.parse::<u64>()? != batch.batch_id || saved.batch != *batch {
                return Err("registry: inconsistent accepted delivery".into());
            }
        }
    }
    Ok(batches)
}

/// The whole accepted prefix of an input. The caller has checked the layout
/// of the registry, which every input shares.
pub(super) fn prefix(db: &Db, d: &Definition, position: &Position) -> Result<Vec<Batch>> {
    check_input(db, d)?;
    read_batches(
        db,
        &db.registry,
        &position.address,
        0,
        Some(position.version),
    )
}

/// The acknowledgement of one batch, if it has been published.
pub(super) fn accepted(
    db: &Db,
    source: &str,
    number: u64,
) -> Result<Option<publish::Confirmation>> {
    let rows = header_rows(db, &db.registry, source, &format!("BATCH_ID={number}"))?;
    let Some(header) = rows.first() else {
        return Ok(None);
    };
    if rows.len() != 1 {
        return Err("registry: ambiguous batch number".into());
    }
    let records = db.query(&format!(
        "SELECT BODY FROM _TQ_BATCH_LOG WHERE SOURCE={} AND BATCH_ID={number} LIMIT 2",
        lit(source)
    ))?;
    let [record] = records.as_slice() else {
        return Err(publish::PublishError::Conflict.into());
    };
    let confirmation: publish::Confirmation = serde_json::from_str(required(record, 0)?)?;
    if batch(header, &confirmation.input.address)? != confirmation.batch {
        return Err(publish::PublishError::Conflict.into());
    }
    Ok(Some(confirmation))
}

/// Check the input table and count the rows of one requested batch.
pub(super) fn measure(db: &Db, d: &Definition, number: u64) -> Result<u64> {
    check_registry(db)?;
    check_input(db, d)?;
    count(db, d.input.as_ref().ok_or("missing Snowflake input")?, number)
}

pub(super) fn count(db: &Db, input: &Address, number: u64) -> Result<u64> {
    let rows = db.query(&format!(
        r#"SELECT COUNT(*) FROM {} WHERE "_batch_id"={number}"#,
        table(input)
    ))?;
    let [row] = rows.as_slice() else {
        return Err("registry: missing row count".into());
    };
    Ok(required(row, 0)?.parse()?)
}

pub(super) fn drafts(db: &Db) -> Address {
    Address {
        database: db.registry.database.clone(),
        table: "_TQ_DRAFTS".into(),
    }
}

pub(super) fn discover(
    db: &Db,
    plan: &RefreshPlan,
    prior: Option<&RefreshPlan>,
    time: u64,
) -> Result<Interval> {
    let input = plan
        .definition
        .input
        .as_ref()
        .ok_or("missing Snowflake input")?;
    let source = input.scan();
    let raw = |state: &Discovery| {
        state
            .intervals
            .iter()
            .find(|i| i.to.address == *input)
            .cloned()
    };
    let generation = fingerprint(input);
    let from = prior
        .and_then(|p| p.request.discovery.as_ref())
        .and_then(raw)
        .map(|i| i.to);
    if from.as_ref().is_some_and(|p| p.generation != generation) {
        return Err("registry: different source generation".into());
    }
    let after = from.as_ref().map_or(0, |p| p.version);
    let pinned = plan
        .request
        .discovery
        .as_ref()
        .and_then(raw)
        .filter(|i| !i.batches.is_empty())
        .map(|i| i.to.version);
    check_registry(db)?;
    check_input(db, &plan.definition)?;
    let head = db.query(&format!(
        "SELECT COALESCE(MAX(BATCH_ID),0) FROM {} WHERE SOURCE={}",
        table(&db.registry),
        lit(&source)
    ))?;
    let high = match head.as_slice() {
        [row] if row.len() == 1 => required(row, 0)?.parse::<u64>()?,
        _ => return Err("registry: missing source high water mark".into()),
    };
    if high < after
        || !db.trusted && high != after
        || db.trusted && pinned.is_some_and(|p| p != high)
    {
        return Err("registry: BATCHES does not match the accepted position".into());
    }
    let (headers, pinned) = if db.trusted {
        (db.registry.clone(), Some(high))
    } else {
        (drafts(db), pinned)
    };
    let batches = read_batches(db, &headers, input, after, pinned)?;
    let stamp = if let Some(batch) = batches.last() {
        (batch.published_at, batch.published_at_nanos)
    } else {
        let rows = header_rows(db, &db.registry, &source, &format!("BATCH_ID={after}"))?;
        let [row] = rows.as_slice() else {
            return Err("registry: missing accepted delivery".into());
        };
        publication(required(row, 3)?)?
    };
    // The publication timestamp alone proves no end-to-end freshness.
    let lag = db.source_lag.and_then(|supplier| {
        time.checked_sub(stamp.0)
            .filter(|seconds| *seconds != 0 || stamp.1 == 0)
            .and_then(|seconds| seconds.checked_add(supplier))
    });
    Ok(Interval {
        from,
        to: Position {
            address: input.clone(),
            generation,
            version: after + batches.len() as u64,
        },
        ancestors: vec![],
        definition: None,
        publications: vec![],
        history: true,
        breaking: batches.iter().any(|b| b.breaking),
        lag,
        volume: None,
        batches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_publication_instant() {
        let input = Address {
            database: "raw".into(),
            table: "S".into(),
        };
        let row = ["raw.S", "1", "false", "1700000000000000001", "0"]
            .map(|v| Some(v.into()))
            .to_vec();
        let batch = batch(&row, &input).unwrap();
        assert_eq!(batch.published_at, 1_700_000_000);
        assert_eq!(batch.published_at_nanos, 1);
        assert_eq!(
            publication("253402300799999999999").unwrap(),
            (253402300799, 999999999)
        );
        assert!(publication("253402300800000000000").is_err());
        assert!(publication("-1").is_err());
    }

    #[test]
    fn declared_widths_stay_exact() {
        assert_eq!(canonical("TIMESTAMP_TZ(9)"), "TIMESTAMP_TZ");
        assert_ne!(canonical("TIMESTAMP_TZ(6)"), "TIMESTAMP_TZ");
        assert_ne!(canonical("NUMBER(37,0)"), "NUMBER(38,0)");
        assert_ne!(canonical("DECFLOAT(37)"), "DECFLOAT");
    }
}

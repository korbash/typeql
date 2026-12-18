//! Local TypeQL Server fixture. The scheduler holds both writer locks from
//! discovery through acceptance. This reader never opens paths from a job.
use super::sql_execution::{fixture_database, prepare_data_test};
use rusqlite::{functions::FunctionFlags, Connection, OptionalExtension};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use typeql_core::{
    datum::Datum,
    statistics::{
        AccessScope, CompletedRun, Evidence, Job, JobResult, Outcome, SchemaEvidence,
        SourceEvidence, StatisticsManifest, FORMAT_VERSION,
    },
};
use typeql_protocol::refresh::RefreshReceipt;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn read_only(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .ok_or("invalid database path")?
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    Ok(format!("file:{path}?mode=ro"))
}

pub fn server(
    manifest: StatisticsManifest,
    managed: &Path,
    raw: Option<&Path>,
    scope: &AccessScope,
    slice: &str,
) -> Result<CompletedRun> {
    if manifest.version != FORMAT_VERSION
        || manifest.compiler != typeql_core::ENGINE_HASH
        || manifest.dialect != "snowflake"
        || &manifest.scope != scope
        || slice.trim().is_empty()
        || manifest.slice.as_deref() != Some(slice)
    {
        return Err("unconfirmed server fixture scope or slice".into());
    }
    let managed = managed.canonicalize()?;

    let db = fixture_database();
    // Refresh stores instants as fixed-width UTC text. In particular a
    // batch catalog comparison joins against timestamp literals in a CTE.
    db.create_scalar_function(
        "TO_TIMESTAMP_TZ",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let Some(text) = ctx.get::<Option<String>>(0)? else {
                return Ok(None);
            };
            let at = chrono::DateTime::parse_from_rfc3339(&text)
                .map_err(|e| rusqlite::Error::UserFunctionError(e.into()))?;
            Ok(Some(
                at.to_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            ))
        },
    )?;
    db.execute_batch("PRAGMA trusted_schema = OFF")?;
    db.execute("ATTACH DATABASE ? AS dwh", [read_only(&managed)?])?;
    let requested = inputs(&manifest);
    let supplier = requested.keys().any(|name| name.starts_with("raw."));
    if supplier {
        let raw = raw.ok_or("missing supplier file")?.canonicalize()?;
        if managed == raw {
            return Err("supplier and managed files must be independent".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let (a, b) = (managed.metadata()?, raw.metadata()?);
            if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
                return Err("aliased supplier file".into());
            }
        }
        db.execute("ATTACH DATABASE ? AS raw", [read_only(&raw)?])?;
    }
    db.execute_batch("PRAGMA query_only = ON; BEGIN")?;
    // The scheduler holds the write locks. Establish a read snapshot of
    // every attached file before inspecting the first input.
    db.query_row("SELECT count(*) FROM dwh.sqlite_schema", [], |_| Ok(()))?;
    if supplier {
        db.query_row("SELECT count(*) FROM raw.sqlite_schema", [], |_| Ok(()))?;
    }
    let sources = inspect(&db, &manifest, requested)?;
    let observed_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    complete(&db, manifest, sources, observed_at)
}

type Inputs<'a> = BTreeMap<&'a str, Option<BTreeSet<&'a str>>>;

fn inputs(manifest: &StatisticsManifest) -> Inputs<'_> {
    let mut requested = Inputs::new();
    for job in &manifest.jobs {
        for input in job.inputs.keys() {
            requested.entry(input).or_default();
        }
    }
    for check in &manifest.checks {
        match &check.evidence {
            Evidence::Schema { input, columns } => {
                requested
                    .entry(input)
                    .or_default()
                    .get_or_insert_with(BTreeSet::new)
                    .extend(columns.keys().map(String::as_str));
            }
            Evidence::Freshness { input, .. } => {
                requested.entry(input).or_default();
            }
            _ => (),
        }
    }

    requested
}

fn inspect(
    db: &Connection,
    manifest: &StatisticsManifest,
    requested: Inputs<'_>,
) -> Result<BTreeMap<String, SourceEvidence>> {
    let mut sources = BTreeMap::new();
    for (input, names) in requested {
        let (database, table) = input.split_once('.').ok_or("unqualified input")?;
        if !matches!(database, "dwh" | "raw")
            || table.is_empty()
            || table.contains(['.', '\\', '\0'])
        {
            return Err("unsupported server fixture address".into());
        }
        let kind: Option<String> = db
            .query_row(
                "SELECT type FROM pragma_table_list WHERE schema=? AND name=? COLLATE NOCASE",
                [database, table],
                |row| row.get(0),
            )
            .optional()?;
        if kind.as_deref().is_some_and(|kind| kind != "table") {
            return Err("a pinned input must be an ordinary table".into());
        }
        let schema = if let Some(names) = names {
            let mut columns = BTreeMap::new();
            let receipt = if database == "dwh" {
                applied(db, table, &manifest.scope)?
            } else {
                None
            };
            let mut query =
                db.prepare("SELECT name,type FROM pragma_table_xinfo(?,?) WHERE hidden=0")?;
            let mut rows = query.query([table, database])?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(0)?;
                if !names.contains(name.as_str()) {
                    continue;
                }
                let declared = row.get_ref(1)?.as_str()?;
                // Only a matching applied slot can specialize a carrier.
                // Never infer that specialization from the expected schema.
                let ty = receipt
                    .as_ref()
                    .and_then(|r| r.definition.slots.iter().find(|s| s.name == name))
                    .map(|s| s.ty.as_str());
                let kind = match (declared, ty) {
                    ("INTEGER", Some("bool")) => "boolean",
                    ("INTEGER", _) => "integer",
                    ("TEXT", Some("date")) => "date",
                    ("TEXT", Some("timestamp")) => "datetime",
                    ("TEXT", Some("time")) => "time",
                    ("TEXT", Some("variant")) | ("JSON", _) => "json",
                    ("TEXT", _) => "string",
                    ("ANY", Some("decimal")) => "number",
                    ("ANY", Some("double")) => "double",
                    ("REAL", _) => "number",
                    _ => "unknown",
                };
                columns.insert(name, kind.into());
            }
            Some(SchemaEvidence {
                exists: kind.is_some(),
                columns,
            })
        } else {
            None
        };
        sources.insert(
            input.to_owned(),
            SourceEvidence {
                slice: manifest.slice.clone(),
                complete_through: None,
                schema,
            },
        );
    }
    Ok(sources)
}

fn applied(db: &Connection, table: &str, scope: &AccessScope) -> Result<Option<RefreshReceipt>> {
    let head: Option<(String, String)> = db.query_row(
        "SELECT h.plan_id, r.receipt FROM dwh._tq_heads h LEFT JOIN dwh._tq_runs r USING(plan_id)
         WHERE h.address=? COLLATE NOCASE",
        [table], |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    let Some((id, json)) = head else {
        return Ok(None);
    };
    let receipt: RefreshReceipt = serde_json::from_str(&json)?;
    let address = &receipt.definition.address;
    if &receipt.scope != scope
        || receipt.plan_id != id
        || address.database != "dwh"
        || address.table != table
    {
        return Err("mismatched managed schema receipt".into());
    }
    Ok(Some(receipt))
}

pub fn complete(
    db: &Connection,
    manifest: StatisticsManifest,
    sources: BTreeMap<String, SourceEvidence>,
    observed_at: u64,
) -> Result<CompletedRun> {
    let mut run = CompletedRun {
        version: manifest.version,
        compiler: manifest.compiler,
        model: manifest.model,
        dialect: manifest.dialect,
        scope: manifest.scope,
        slice: manifest.slice,
        observed_at,
        results: vec![],
        sources,
    };
    for job in &manifest.jobs {
        let outcome = if !job.parameters.is_empty()
            || (job.inputs.len() > 1
                && (run.slice.is_none() || job.inputs.keys().any(|k| !run.sources.contains_key(k))))
        {
            Outcome::NoEvidence {
                reason: "missing parameters or common slice".into(),
            }
        } else {
            summary(db, job).unwrap_or_else(|_| Outcome::Error {
                reason: "query failed".into(),
            })
        };
        run.results.push(JobResult {
            job: job.id.clone(),
            fingerprint: job.fingerprint(),
            slice: run.slice.clone(),
            outcome,
        });
    }
    db.execute_batch("COMMIT")?;
    Ok(run)
}

pub fn summary(db: &Connection, job: &Job) -> rusqlite::Result<Outcome> {
    let mut statement = prepare_data_test(db, &job.sql)?;
    let columns: Vec<_> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    if !statement.readonly() || columns.iter().ne(job.columns.iter().map(|c| &c.column)) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let mut rows = statement.query([])?;
    let row = rows.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    let counts = (0..columns.len())
        .map(|i| {
            let value = row.get::<_, i64>(i)?;
            u64::try_from(value)
                .map(Datum::Unsigned)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(i, value))
        })
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.next()?.is_some() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(Outcome::Summary {
        columns,
        rows: vec![counts],
    })
}

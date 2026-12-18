use super::super::{check_addresses, db::Db, inputs, program, registry, Result};
use std::collections::{BTreeMap, BTreeSet};
use typeql_core::{
    datum::Datum,
    statistics::{
        CompletedRun, Evidence, Job, JobResult, Outcome, SchemaEvidence, SourceEvidence,
        StatisticsManifest,
    },
};
use typeql_protocol::refresh::Address;

pub(super) fn run(db: &Db, manifest: &StatisticsManifest, now: u64) -> Result<CompletedRun> {
    let mut requested = BTreeMap::<&str, Option<BTreeSet<&str>>>::new();
    for job in &manifest.jobs {
        for name in job.inputs.keys() {
            requested.entry(name).or_default();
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
            _ => {}
        }
    }
    let names = requested
        .keys()
        .map(|name| address(name))
        .collect::<Result<Vec<_>>>()?;
    check_addresses(db, &names)?;
    let mut sources = BTreeMap::new();
    for ((name, columns), address) in requested.into_iter().zip(names) {
        let schema = columns
            .map(|columns| schema(db, &address, &columns))
            .transpose()?;
        sources.insert(
            name.to_owned(),
            SourceEvidence {
                slice: manifest.slice.clone(),
                schema,
                // Neither the latest batch time nor a configured lag is a
                // measured upstream completeness watermark.
                complete_through: None,
            },
        );
    }
    let results = manifest
        .jobs
        .iter()
        .map(|job| JobResult {
            job: job.id.clone(),
            fingerprint: job.fingerprint(),
            slice: manifest.slice.clone(),
            outcome: summary(db, job).unwrap_or_else(|_| Outcome::Error {
                reason: "adapter_error".into(),
            }),
        })
        .collect();
    Ok(CompletedRun {
        version: manifest.version,
        compiler: manifest.compiler.clone(),
        model: manifest.model.clone(),
        scope: manifest.scope.clone(),
        slice: manifest.slice.clone(),
        dialect: manifest.dialect.clone(),
        observed_at: now,
        results,
        sources,
    })
}

// In a manifest each component escapes dots and backslashes independently.
// The Snowflake printer then quotes each part of the resolved scan path.
fn address(name: &str) -> Result<Address> {
    let mut chars = name.chars();
    let mut database = None;
    let mut current = String::new();
    while let Some(c) = chars.next() {
        match c {
            '.' if database.is_none() => database = Some(std::mem::take(&mut current)),
            '.' => return Err("data tests: ambiguous input address".into()),
            '\\' => match chars.next() {
                Some(c @ ('.' | '\\')) => current.push(c),
                _ => return Err("data tests: invalid escaped address".into()),
            },
            _ => current.push(c),
        }
    }
    Ok(Address {
        database: database.ok_or("data tests: unqualified address")?,
        table: current,
    })
}

fn schema(db: &Db, address: &Address, wanted: &BTreeSet<&str>) -> Result<SchemaEvidence> {
    let exists = inputs::exists_for_verification(db, address)?;
    let mut columns = BTreeMap::new();
    if exists {
        for (name, column) in registry::schema(db, address)? {
            if wanted.contains(name.as_str()) {
                let carrier = match column.ty.as_str() {
                    "NUMBER(38,0)" => "integer",
                    "DECFLOAT" => "number",
                    "DOUBLE" => "double",
                    "VARCHAR" => "string",
                    "BOOLEAN" => "boolean",
                    "DATE" => "date",
                    "TIME" => "time",
                    "TIMESTAMP_TZ" => "datetime",
                    "VARIANT" => "any",
                    "ARRAY" => "array",
                    "OBJECT" => "object",
                    _ => "unknown",
                };
                columns.insert(name, carrier.into());
            }
        }
    }
    Ok(SchemaEvidence { exists, columns })
}

fn summary(db: &Db, job: &Job) -> Result<Outcome> {
    if !job.parameters.is_empty() {
        return Ok(Outcome::NoEvidence {
            reason: "adapter_no_evidence".into(),
        });
    }
    let columns = job
        .columns
        .iter()
        .map(|c| c.column.clone())
        .collect::<Vec<_>>();
    if !program::one_query(&job.sql)
        || columns.is_empty()
        || columns.iter().any(|c| c.is_empty() || c.contains('\0'))
        || columns.iter().collect::<BTreeSet<_>>().len() != columns.len()
    {
        return Err("data tests: invalid summary".into());
    }
    // Verify rowType in the transport before decoding any counters. Never
    // execute the separate violation/example query from a Check.
    let rows = db.summary(&job.sql, &columns)?;
    let [row] = rows.as_slice() else {
        return Err("data tests: expected a single summary row".into());
    };
    if row.len() != columns.len() {
        return Err("data tests: unexpected summary width".into());
    }
    let values = row
        .iter()
        .map(|value| -> Result<Datum> {
            let text = value.as_deref().ok_or("data tests: missing counter")?;
            if !text.bytes().all(|c| c.is_ascii_digit()) {
                return Err("data tests: invalid counter".into());
            }
            Ok(Datum::Unsigned(text.parse()?))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Outcome::Summary {
        columns,
        rows: vec![values],
    })
}

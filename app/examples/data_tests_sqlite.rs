//! Synthetic consumer for the SQLite-compatible subset of generated summaries.
//! Build with cargo build --manifest-path app/Cargo.toml --example data_tests_sqlite.
//! Use --run app/target/debug/examples/data_tests_sqlite with --slice clean
//! or --slice dirty and --scope pointing at a file containing
//! {"connection":"sqlite-fixture","role":"reader","policy":"all"}.
//! Only summaries are executed. This example has no external data connection.
use rusqlite::Connection;
use std::{
    collections::BTreeMap,
    io,
    time::{SystemTime, UNIX_EPOCH},
};
use typeql_core::statistics::verification::{
    VerificationAnswer, VerificationManifest, VERIFICATION_VERSION,
};
use typeql_core::{
    datum::Datum,
    statistics::{
        AccessScope, CompletedRun, Evidence, Job, JobResult, Outcome, SchemaEvidence,
        SourceEvidence, StatisticsManifest, FORMAT_VERSION,
    },
};

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Request {
    History(Box<VerificationManifest>),
    Full(StatisticsManifest),
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    match serde_json::from_reader(io::stdin().lock())? {
        Request::Full(manifest) => serde_json::to_writer(io::stdout().lock(), &execute(manifest)?)?,
        Request::History(plan) => {
            let interval = &plan.interval;
            if plan.version != VERIFICATION_VERSION
                || interval.scope != plan.manifest.scope
                || plan.manifest.slice.as_ref() != Some(&interval.to)
                || !matches!(interval.from.as_str(), "clean" | "dirty")
                || interval.inputs.iter().any(|(name, input)| {
                    input.previous.database != "prior"
                        || *name != format!("dwh.{}", input.previous.table)
                        || input.publications.is_some()
                })
            {
                return Err("unsupported fixture history".into());
            }
            let answer = VerificationAnswer {
                plan_id: plan.plan_id,
                run: execute_pinned(plan.manifest, Some(&interval.from))?,
            };
            serde_json::to_writer(io::stdout().lock(), &answer)?;
        }
    }
    Ok(())
}

fn fixture_database() -> rusqlite::Result<Connection> {
    use rusqlite::{
        functions::FunctionFlags,
        types::{Value, ValueRef},
    };
    let db = Connection::open_in_memory()?;
    // SQLite's math functions are optional. An integer ID must never pass
    // through f64, even for the integrality test ID = FLOOR(ID).
    db.create_scalar_function(
        "FLOOR",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            Ok(match ctx.get_raw(0) {
                ValueRef::Integer(n) => Value::Integer(n),
                ValueRef::Real(n) => Value::Real(n.floor()),
                ValueRef::Null | ValueRef::Text(_) | ValueRef::Blob(_) => Value::Null,
            })
        },
    )?;
    Ok(db)
}

fn execute(manifest: StatisticsManifest) -> Result<CompletedRun, Box<dyn std::error::Error>> {
    execute_pinned(manifest, None)
}

fn fixture(slice: Option<&str>) -> &'static str {
    match slice {
        Some("dirty") => include_str!("../tests/fixtures/data_cost/dirty.json"),
        _ => include_str!("../tests/fixtures/data_cost/clean.json"),
    }
}

fn execute_pinned(
    manifest: StatisticsManifest,
    previous: Option<&str>,
) -> Result<CompletedRun, Box<dyn std::error::Error>> {
    let scope = AccessScope {
        connection: "sqlite-fixture".into(),
        role: "reader".into(),
        policy: "all".into(),
    };
    let expected_version = if previous.is_some() {
        VERIFICATION_VERSION
    } else {
        FORMAT_VERSION
    };
    if manifest.version != expected_version
        || manifest.scope != scope
        || !matches!(manifest.slice.as_deref(), None | Some("clean" | "dirty"))
    {
        return Err("unsupported fixture version, scope or slice".into());
    }
    let db = fixture_database()?;
    if previous.is_some() {
        load(&db, fixture(previous), true)?;
    }
    let tables = load(&db, fixture(manifest.slice.as_deref()), false)?;
    db.execute_batch("PRAGMA query_only=ON; BEGIN;")?;
    let observed_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let mut run = CompletedRun {
        version: manifest.version,
        compiler: manifest.compiler,
        model: manifest.model,
        dialect: manifest.dialect,
        scope,
        slice: manifest.slice,
        observed_at,
        results: vec![],
        sources: Default::default(),
    };
    for (input, fields) in tables {
        let mut schema = None;
        for check in &manifest.checks {
            if let Evidence::Schema {
                input: requested,
                columns,
            } = &check.evidence
            {
                if requested == &input {
                    let actual = schema.get_or_insert_with(|| SchemaEvidence {
                        exists: true,
                        columns: BTreeMap::new(),
                    });
                    for name in columns.keys() {
                        if let Some(kind) = fields.get(name) {
                            actual.columns.insert(name.clone(), kind.clone());
                        }
                    }
                }
            }
        }
        if schema.is_some() {
            run.sources.insert(
                input,
                SourceEvidence {
                    slice: run.slice.clone(),
                    complete_through: Some(observed_at),
                    schema,
                },
            );
        }
    }
    for job in &manifest.jobs {
        let outcome = if !job.parameters.is_empty()
            || (job.inputs.len() > 1
                && (run.slice.is_none() || job.inputs.keys().any(|k| !run.sources.contains_key(k))))
        {
            Outcome::NoEvidence {
                reason: "missing parameters or common slice".into(),
            }
        } else {
            summary(&db, job).unwrap_or_else(|_| Outcome::Error {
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

#[derive(serde::Deserialize)]
struct Table {
    database: String,
    name: String,
    fields: Vec<Field>,
    rows: Vec<BTreeMap<String, Datum>>,
}

#[derive(serde::Deserialize)]
struct Field {
    name: String,
    kind: String,
}

type Schema = BTreeMap<String, BTreeMap<String, String>>;

fn load(
    db: &Connection,
    fixture: &str,
    previous: bool,
) -> Result<Schema, Box<dyn std::error::Error>> {
    use rusqlite::types::Value;
    let mut schema = Schema::new();
    db.execute_batch(if previous {
        "ATTACH DATABASE ':memory:' AS prior"
    } else {
        "ATTACH DATABASE ':memory:' AS dwh"
    })?;
    for table in serde_json::from_str::<Vec<Table>>(fixture)? {
        // Identifiers come only from the compiled test fixtures.
        let database = if previous { "prior" } else { &table.database };
        let name = format!("{}.{}", database, table.name);
        let columns = table
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        db.execute(&format!("CREATE TABLE {name} ({columns})"), [])?;
        let placeholders = vec!["?"; table.fields.len()].join(",");
        let mut insert = db.prepare(&format!("INSERT INTO {name} VALUES ({placeholders})"))?;
        for row in table.rows {
            let mut cells = Vec::new();
            for field in &table.fields {
                cells.push(match &row[&field.name] {
                    Datum::Null => Value::Null,
                    Datum::Boolean(v) => Value::Integer(i64::from(*v)),
                    Datum::Integer(v) => Value::Integer(*v),
                    Datum::Number(v) => Value::Real(*v),
                    Datum::String(v) => Value::Text(v.clone()),
                    _ => return Err("unsupported fixture value".into()),
                });
            }
            insert.execute(rusqlite::params_from_iter(cells))?;
        }
        schema.insert(
            name,
            table.fields.into_iter().map(|f| (f.name, f.kind)).collect(),
        );
    }
    Ok(schema)
}

fn summary(db: &Connection, job: &Job) -> rusqlite::Result<Outcome> {
    let mut statement = db.prepare(&job.sql)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use typeql_core::statistics::{Counter, CounterSource, ObservationKey, Origin};

    #[test]
    fn integer_summary_preserves_large_ids_and_rejects_fractional_and_missing_ids() {
        let db = fixture_database().unwrap();
        let counts: (i64, i64, i64) = db
            .query_row(
                r#"WITH "users"("ID") AS (
                VALUES (9007199254740993), (9223372036854775807), (0), (-1.25), (2.5), (NULL)
            )
            SELECT COUNT(CASE WHEN NOT COALESCE(("users"."ID" = FLOOR("users"."ID")), FALSE)
                              THEN 1 END) AS "C0",
                   COUNT(CASE WHEN FLOOR("ID") IS NULL THEN 1 END) AS "C1",
                   COUNT(CASE WHEN FLOOR("ID") = -2 THEN 1 END) AS "C2"
            FROM "users""#,
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (3, 1, 1));
    }

    #[test]
    fn sqlite_reads_the_complete_fixture_before_returning_counters() {
        for (slice, expected) in [("clean", [6, 4, 0]), ("dirty", [8, 4, 1])] {
            let job = Job {
                id: "summary".into(),
                sql: "SELECT COUNT(*) AS physical_rows,
                    COUNT(CASE WHEN COALESCE((ID = FLOOR(ID)), FALSE)
                               AND STATUS='paid' THEN 1 END) AS paid,
                    COUNT(ID) - COUNT(DISTINCT ID) AS duplicates FROM dwh.DEALS"
                    .into(),
                parameters: vec![],
                inputs: [("dwh.DEALS".into(), "fixture".into())].into(),
                columns: vec![
                    Counter {
                        column: "physical_rows".into(),
                        source: CounterSource::Observation {
                            key: ObservationKey::Physical {
                                database: "dwh".into(),
                                table: "DEALS".into(),
                            },
                            fingerprint: "fixture".into(),
                            prerequisites: vec![],
                            origin: Origin::FullCount,
                        },
                    },
                    Counter {
                        column: "paid".into(),
                        source: CounterSource::Observation {
                            key: ObservationKey::Logical {
                                population: "Paid".into(),
                            },
                            fingerprint: "paid".into(),
                            prerequisites: vec!["key".into()],
                            origin: Origin::Summary,
                        },
                    },
                    Counter {
                        column: "duplicates".into(),
                        source: CounterSource::Violations {
                            checks: vec!["key".into()],
                        },
                    },
                ],
            };
            let manifest = StatisticsManifest {
                version: FORMAT_VERSION,
                compiler: typeql_core::ENGINE_HASH.into(),
                model: "fixture".into(),
                dialect: "sqlite".into(),
                scope: AccessScope {
                    connection: "sqlite-fixture".into(),
                    role: "reader".into(),
                    policy: "all".into(),
                },
                slice: Some(slice.into()),
                checks: vec![typeql_core::statistics::Check {
                    id: "key".into(),
                    kind: typeql_core::statistics::CheckKind::RowKey,
                    declarations: vec![],
                    guarantee: "unique ID".into(),
                    prerequisites: vec![],
                    unit: typeql_core::statistics::Unit::Keys,
                    evidence: Evidence::Sql {
                        sql: "SELECT ID FROM dwh.DEALS GROUP BY ID HAVING COUNT(*) > 1".into(),
                        parameters: vec![],
                    },
                }],
                jobs: vec![job],
                subsets: vec![],
                coverage: vec![],
            };
            let run = execute(manifest.clone()).unwrap();
            let report = manifest.accept(
                &run,
                &typeql_core::statistics::AcceptanceContext {
                    scope: manifest.scope.clone(),
                    slice: manifest.slice.clone(),
                    now: run.observed_at,
                    max_age: None,
                },
            );
            assert!(report.rejection.is_none(), "{:?}", report.rejection);
            assert_eq!(
                report.snapshot.get(&ObservationKey::Physical {
                    database: "dwh".into(),
                    table: "DEALS".into()
                }),
                Some(expected[0])
            );
            assert_eq!(
                report.snapshot.get(&ObservationKey::Logical {
                    population: "Paid".into()
                }),
                (slice == "clean").then_some(4)
            );
            let Outcome::Summary { rows, .. } = &run.results[0].outcome else {
                panic!("expected summary")
            };
            assert_eq!(
                serde_json::to_value(rows).unwrap(),
                serde_json::json!([expected])
            );
        }
    }
}

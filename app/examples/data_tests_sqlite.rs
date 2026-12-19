//! SQLite consumer for generated summaries using the Snowflake test adapter.
//! Build with cargo build --manifest-path app/Cargo.toml --example data_tests_sqlite.
//! Use --run app/target/debug/examples/data_tests_sqlite with --slice clean
//! or --slice dirty and --scope pointing at a file containing
//! {"connection":"sqlite-fixture","role":"reader","policy":"all"}.
//! The refresh integration test opts into a separate single-table fixture
//! with TYPEQL_DATA_TESTS_SQLITE_FIXTURE=users. It reads managed.db and
//! prior.db in the isolated test project. No path comes from the manifest.
//! The server passes a separate scope, slice and pinned database paths.
#[path = "../src/connectors/sqlite/data_tests.rs"]
mod data_tests;
#[allow(dead_code)]
#[path = "../src/connectors/sqlite/dialect.rs"]
mod dialect;

use rusqlite::Connection;
use dialect::fixture_database;
use std::{
    collections::BTreeMap,
    io,
    time::{SystemTime, UNIX_EPOCH},
};
use typeql_core::statistics::verification::{
    VerificationAnswer, VerificationInterval, VerificationManifest, VERIFICATION_VERSION,
};
use typeql_core::{
    datum::Datum,
    statistics::{
        AccessScope, CompletedRun, Evidence, SchemaEvidence, SourceEvidence, StatisticsManifest,
        FORMAT_VERSION,
    },
};
use typeql_protocol::refresh::RefreshReceipt;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Decode the concrete packet directly. Untagged enum buffering loses
    // JSON integer keys in the version map of a history contract.
    let packet: serde_json::Value = serde_json::from_reader(io::stdin().lock())?;
    if packet.get("interval").is_some() {
        let plan: VerificationManifest = serde_json::from_value(packet)?;
        let interval = &plan.interval;
        if plan.version != VERIFICATION_VERSION
            || interval.scope != plan.manifest.scope
            || plan.manifest.slice.as_ref() != Some(&interval.to)
        {
            return Err("unsupported fixture history".into());
        }
        let answer = VerificationAnswer {
            plan_id: plan.plan_id,
            run: execute_pinned(plan.manifest, Some(interval))?,
        };
        serde_json::to_writer(io::stdout().lock(), &answer)?;
    } else {
        serde_json::to_writer(
            io::stdout().lock(),
            &execute(serde_json::from_value(packet)?)?,
        )?;
    }
    Ok(())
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
    interval: Option<&VerificationInterval<RefreshReceipt>>,
) -> Result<CompletedRun, Box<dyn std::error::Error>> {
    let expected_version = if interval.is_some() {
        VERIFICATION_VERSION
    } else {
        FORMAT_VERSION
    };
    if manifest.version != expected_version {
        return Err("unsupported fixture version".into());
    }
    if std::env::var_os("TYPEQL_DATA_TESTS_SLICE").is_some() {
        return data_tests::server(
            manifest,
            std::path::Path::new(&std::env::var("TYPEQL_REFRESH_SQLITE")?),
            std::env::var_os("TYPEQL_REFRESH_RAW")
                .as_deref()
                .map(std::path::Path::new),
            &serde_json::from_str(&std::env::var("TYPEQL_REFRESH_SCOPE")?)?,
            &std::env::var("TYPEQL_DATA_TESTS_SLICE")?,
        );
    }
    let db = fixture_database();
    let managed = std::env::var("TYPEQL_DATA_TESTS_SQLITE_FIXTURE").as_deref() == Ok("users");
    let tables = if managed {
        pin_users(&db, &manifest, interval)?
    } else {
        let scope = AccessScope {
            connection: "sqlite-fixture".into(),
            role: "reader".into(),
            policy: "all".into(),
        };
        if manifest.scope != scope
            || !matches!(manifest.slice.as_deref(), None | Some("clean" | "dirty"))
        {
            return Err("unsupported fixture scope or slice".into());
        }
        if let Some(interval) = interval {
            if !matches!(interval.from.as_str(), "clean" | "dirty")
                || interval.inputs.iter().any(|(name, input)| {
                    input.previous.database != "prior"
                        || *name != format!("dwh.{}", input.previous.table)
                        || input.publications.is_some()
                })
            {
                return Err("unsupported fixture history".into());
            }
            load(&db, fixture(Some(&interval.from)), true)?;
        }
        let tables = load(&db, fixture(manifest.slice.as_deref()), false)?;
        db.execute_batch("PRAGMA query_only=ON; BEGIN;")?;
        tables
    };
    let observed_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let mut sources = BTreeMap::new();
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
            sources.insert(
                input,
                SourceEvidence {
                    slice: manifest.slice.clone(),
                    complete_through: (!managed).then_some(observed_at),
                    schema,
                },
            );
        }
    }
    data_tests::complete(&db, manifest, sources, observed_at)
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

// A slice in this fixture is the durable head plan ID. Verify keeps the
// publication number, but replaces the head. All checks use the same read
// transaction as the pins, including the independent full copy at "prior".
fn pin_users(
    db: &Connection,
    manifest: &StatisticsManifest,
    interval: Option<&VerificationInterval<RefreshReceipt>>,
) -> Result<Schema, Box<dyn std::error::Error>> {
    let scope = AccessScope {
        connection: "sqlite".into(),
        role: "writer".into(),
        policy: "all".into(),
    };
    if manifest.scope != scope
        || manifest
            .jobs
            .iter()
            .flat_map(|job| job.inputs.keys())
            .any(|name| name != "dwh.USERS_HISTORY")
    {
        return Err("unsupported managed fixture scope".into());
    }
    db.execute_batch("ATTACH 'file:managed.db?mode=ro' AS dwh")?;
    if interval.is_some() {
        db.execute_batch("ATTACH 'file:prior.db?mode=ro' AS prior")?;
    }
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN;")?;
    let pin = |schema: &str,
               slice: Option<&str>|
     -> Result<RefreshReceipt, Box<dyn std::error::Error>> {
        let query = format!(
            "SELECT r.receipt FROM {schema}._tq_heads h
                   JOIN {schema}._tq_runs r USING(plan_id)
                  WHERE h.address='USERS_HISTORY' AND h.plan_id=?"
        );
        let json: String = db.query_row(&query, [slice], |r| r.get(0))?;
        let head: RefreshReceipt = serde_json::from_str(&json)?;
        let expected_schema: bool = db.query_row(
                "SELECT COUNT(*) = 5 FROM pragma_table_info('USERS_HISTORY', ?)
                 WHERE (upper(name) IN ('ID', 'REVISION', 'BATCH_ID', 'VERSION') AND type = 'INTEGER')
                    OR (name = 'GENERATION' AND type = 'TEXT')",
                [schema],
                |r| r.get(0),
            )?;
        if !expected_schema || Some(head.plan_id.as_str()) != slice || head.scope != scope {
            return Err("unavailable managed fixture slice".into());
        }
        Ok(head)
    };
    let current = pin("dwh", manifest.slice.as_deref())?;
    if let Some(interval) = interval {
        let prior = pin("prior", Some(&interval.from))?;
        let input = interval
            .inputs
            .get("dwh.USERS_HISTORY")
            .ok_or("missing users input")?;
        let chain = input
            .publications
            .as_ref()
            .ok_or("missing publication evidence")?;
        if interval.inputs.len() != 1
            || input.previous.database != "prior"
            || input.previous.table != "USERS_HISTORY"
            || !input.comparison.as_ref().is_some_and(|c| {
                c.exact && c.previous == "sqlite-integer-utc-v1" && c.current == c.previous
            })
            || chain.from != prior.publication
            || chain.to != current.publication
            || !chain.entries.contains(&current)
        {
            return Err("unconfirmed managed fixture history".into());
        }
        // The compiler verifies the plan, chain and counters. The executor
        // attests only the actual saved receipts and the pinned lower bound.
        for (index, receipt) in chain.entries.iter().enumerate() {
            let (json, before): (String, String) = db.query_row(
                "SELECT receipt, json_extract(plan,'$.request.discovery.previous.plan_id')
                 FROM dwh._tq_runs WHERE plan_id=?",
                [&receipt.plan_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if serde_json::from_str::<RefreshReceipt>(&json)? != *receipt
                || (index == 0 && before != prior.plan_id)
            {
                return Err("unconfirmed managed fixture receipt".into());
            }
        }
    }
    Ok(BTreeMap::from([(
        "dwh.USERS_HISTORY".into(),
        BTreeMap::from([
            ("id".into(), "integer".into()),
            ("revision".into(), "integer".into()),
            ("VERSION".into(), "integer".into()),
            ("GENERATION".into(), "string".into()),
            ("BATCH_ID".into(), "integer".into()),
        ]),
    )]))
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use data_tests::summary;
    use typeql_core::statistics::{Counter, CounterSource, Job, ObservationKey, Origin, Outcome};

    #[test]
    fn integer_summary_preserves_large_ids_and_rejects_fractional_and_missing_ids() {
        let db = fixture_database();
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
    fn summary_resolves_lateral_aliases_and_rejects_unknown_quoted_names() {
        let db = fixture_database();
        db.execute_batch(
            "CREATE TABLE deals(tier_plus INTEGER, cached INTEGER);
             INSERT INTO deals VALUES (3,0),(2,1),(4,1),(NULL,NULL),(2,0);",
        )
        .unwrap();
        let mut job = Job {
            id: "summary".into(),
            sql: r#"WITH "facts" AS (
                SELECT (("deals"."tier_plus" - 1) >= 2.0) AS "expected",
                       (("deals"."cached" IS NULL) <> ("expected" IS NULL))
                       OR ("deals"."cached" <> "expected") AS "bad"
                FROM "deals"
            ) SELECT COUNT(CASE WHEN "facts"."bad" THEN 1 END) AS "C0" FROM "facts""#
                .into(),
            parameters: vec![],
            inputs: Default::default(),
            columns: vec![Counter {
                column: "C0".into(),
                source: CounterSource::Violations {
                    checks: vec!["cached".into()],
                },
            }],
        };
        let Outcome::Summary { rows, .. } = summary(&db, &job).unwrap() else {
            panic!("expected summary")
        };
        assert_eq!(rows, vec![vec![Datum::Unsigned(2)]]);
        job.sql = r#"SELECT COUNT("unknown") AS "C0" FROM "deals""#.into();
        assert!(summary(&db, &job).is_err());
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

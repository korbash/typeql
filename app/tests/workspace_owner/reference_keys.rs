//! A valid buyer key depends on what the next table can actually supply.
use super::{Fixture, Value};
use rusqlite::Connection;
use std::fs;
use typeql_core::statistics::{CheckKind, CounterSource, Evidence, StatisticsManifest};

fn model(column: &str, user_key: &str, keys_lag: &str) -> String {
    format!(
        r#"
local shop = tq.namespace("shop")
tq.use(shop)
tq.set_default_namespace(shop)
local dwh = tq.namespace("main")
shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {{inverse=true}})
User:declare("alternate", tq.Integer, {{inverse=true}})
User:declare("region", tq.String | nil)
shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {{inverse=true}})
Deal:declare("buyer", User | nil)
local d = Deal:materialized_as{{database="main", table="DEALS", max_lag=tq.minutes(5)}}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.{column} = Deal.buyer.alternate
dwh.DEALS = d
local u = User:materialized_as{{database="main", table="USERS", max_lag=tq.minutes(10)}}
u.ID = User.{user_key}
u.REGION = User.region
dwh.USERS = u
local k = User:materialized_as{{database="main", table="USER_KEYS", max_lag={keys_lag}}}
k.ID = User.id
k.ALT_ID = User.alternate
dwh.USER_KEYS = k
local w = Deal:materialized_as{{database="main", table="EVENTS_WIDE", max_lag=tq.hours(2)}}
w.ID = Deal.id
"#
    )
}

fn cli(fixture: &Fixture, args: &[&str]) -> Value {
    let output = fixture.command().args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

// Keep USER_KEYS and EVENTS_WIDE absent so a stale read fails at execution.
// Disjoint key values also expose joining the wrong columns.
fn fresh_tables(column: &str, user_key: &str) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    let ids = if user_key == "id" {
        (10, 20)
    } else {
        (110, 120)
    };
    db.execute_batch(&format!(
        "
        CREATE TABLE DEALS(ID INTEGER, BUYER_ID INTEGER, {column} INTEGER);
        INSERT INTO DEALS VALUES (1,10,110),(2,NULL,NULL),(3,20,120);
        CREATE TABLE USERS(ID INTEGER, REGION TEXT);
        INSERT INTO USERS VALUES ({},'RU'),({},NULL);
    ",
        ids.0, ids.1
    ))
    .unwrap();
    db
}

#[test]
fn fresh_user_key_works_on_either_side_of_buyer_id_in_column_order() {
    for user_key in ["id", "alternate"] {
        for column in ["ALT_ID", "ZALT_ID"] {
            let fixture = Fixture::new();
            let source = model(column, user_key, "tq.hours(2)")
                + r#"
w.COUNTRY = Deal.buyer.region:lower()
dwh.EVENTS_WIDE = w
Deal:require_storage{from={dwh.DEALS},max_lag=tq.minutes(15)}
return true
"#;
            fs::write(fixture.0.join("model.lua"), source).unwrap();
            fs::write(
                fixture.0.join("report.lua"),
                r#"
local shop = tq.use("shop")
local report = shop.Deal:with_namespace(tq.file_namespace("output"))
report.id = shop.Deal.id
report.country = shop.Deal.buyer.region:lower()
return report
"#,
            )
            .unwrap();
            cli(&fixture, &["check"]);
            let db = fresh_tables(column, user_key);
            for cost in [false, true] {
                let mut args = vec!["sql", "report.lua", "--max-lag", "15m", "--json"];
                if cost {
                    args.push("--explain-cost");
                }
                let query = cli(&fixture, &args);
                let sql = query["sql"].as_str().unwrap();
                let mut statement = db
                    .prepare(sql)
                    .unwrap_or_else(|e| panic!("{column} / {user_key}: {e}: {sql}"));
                let mut rows = statement
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, i64>("id")?,
                            r.get::<_, Option<String>>("country")?,
                        ))
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap();
                rows.sort();
                assert_eq!(
                    rows,
                    [(1, Some("ru".to_owned())), (2, None), (3, None)],
                    "{sql}"
                );
            }
        }
    }
}

#[test]
fn independent_country_check_follows_a_key_that_supplies_region() {
    for (column, user_key, region) in [
        ("ALT_ID", "id", true),
        ("ZALT_ID", "alternate", true),
        ("ALT_ID", "id", false),
    ] {
        let fixture = Fixture::new();
        let mut source = model(column, user_key, "tq.minutes(10)")
            + r#"
User.country = User.region:lower()
w.COUNTRY = Deal.buyer.country
dwh.EVENTS_WIDE = w
return true
"#;
        if !region {
            source = source.replace("u.REGION = User.region", "");
        }
        fs::write(fixture.0.join("model.lua"), source).unwrap();
        fs::write(
            fixture.0.join("scope.json"),
            r#"{"connection":"fixture","role":"reader","policy":"all"}"#,
        )
        .unwrap();
        let args = [
            "data-tests",
            "--batch",
            "--scope",
            "scope.json",
            "--slice",
            "fixture",
        ];
        let manifest: StatisticsManifest = serde_json::from_value(cli(&fixture, &args)).unwrap();
        let country = manifest
            .checks
            .iter()
            .filter(|check| {
                check.kind == CheckKind::StoredFormula
                    && check.guarantee.contains("EVENTS_WIDE.COUNTRY")
            })
            .collect::<Vec<_>>();
        assert!(!country.is_empty(), "{:?}", manifest.checks);
        if !region {
            assert!(
                country.iter().all(
                    |c| matches!(&c.evidence, Evidence::NoEvidence {reason} if !reason.is_empty())
                ),
                "{country:?}"
            );
            continue;
        }
        let (job, index) = manifest
            .jobs
            .iter()
            .find_map(|job| {
                if job.inputs.keys().map(String::as_str).ne([
                    "main.DEALS",
                    "main.EVENTS_WIDE",
                    "main.USERS",
                ]) {
                    return None;
                }
                let index = job
                    .columns
                    .iter()
                    .position(|counter| match &counter.source {
                        CounterSource::Violations { checks } => {
                            country.iter().any(|c| checks.contains(&c.id))
                        }
                        CounterSource::Observation { .. } => false,
                    })?;
                Some((job, index))
            })
            .unwrap_or_else(|| {
                panic!("no independent country summary for {column} / {user_key}: {country:?}")
            });
        let db = fresh_tables(column, user_key);
        db.execute_batch(
            "
            CREATE TABLE EVENTS_WIDE(ID INTEGER, COUNTRY TEXT);
            INSERT INTO EVENTS_WIDE VALUES (1,'wrong'),(2,NULL),(3,NULL);
        ",
        )
        .unwrap();
        let sql = &job.sql;
        let violations = || {
            db.query_row(sql, [], |row| row.get::<_, i64>(index))
                .unwrap_or_else(|e| panic!("{e}: {sql}"))
        };
        assert_eq!(violations(), 1, "{sql}");
        db.execute("UPDATE EVENTS_WIDE SET COUNTRY='ru' WHERE ID=1", [])
            .unwrap();
        assert_eq!(violations(), 0, "{sql}");
    }
}

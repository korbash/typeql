//! A valid buyer key depends on what the next table can actually supply.
use super::{Fixture, Value};
use rusqlite::Connection;
use std::fs;
use typeql_core::statistics::{CheckKind, CounterSource, Evidence, Job, StatisticsManifest, Unit};

fn deal(column: &str) -> String {
    format!(
        r#"
local shop = tq.namespace("shop")
tq.use(shop)
tq.set_default_namespace(shop)
local dwh = tq.namespace("main")
shop.User = tq.dimension{{key=tq.Integer}}
local User = shop.User

User:declare("alternate", tq.Integer, {{inverse=true}})
User:declare("region", tq.String | nil)
shop.Deal = tq.dimension{{key=tq.Integer}}
local Deal = shop.Deal

Deal:declare("buyer", User | nil)
local d = Deal:materialized_as{{database="main", table="DEALS", max_lag=tq.minutes(5)}}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.{column} = Deal.buyer.alternate
"#
    )
}

fn model(column: &str, user_key: &str, keys_lag: &str) -> String {
    // Only one of the two lookup metrics is fresh. Keep a separate
    // canonical key so either lookup can return the same typed facts.
    let user_key = if user_key == "id" { "identifier" } else { user_key };
    deal(column)
        .replace("Deal.buyer.id.key[1]", "Deal.buyer.identifier")
        .replace("local User = shop.User", "local User = shop.User\nUser:declare(\"identifier\", tq.Integer, {inverse=true})")
        + &format!(
            r#"
dwh.DEALS = d
local u = User:materialized_as{{database="main", table="USERS", max_lag=tq.minutes(10)}}
u.NATIVE = User.id.key[1]
u.ID = User.{user_key}
u.REGION = User.region
dwh.USERS = u
local k = User:materialized_as{{database="main", table="USER_KEYS", max_lag={keys_lag}}}
k.NATIVE = User.id.key[1]
k.ID = User.identifier
k.ALT_ID = User.alternate
dwh.USER_KEYS = k
local w = Deal:materialized_as{{database="main", table="EVENTS_WIDE", max_lag=tq.hours(2)}}
w.ID = Deal.id.key[1]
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
        CREATE TABLE USERS(NATIVE INTEGER, ID INTEGER, REGION TEXT);
        INSERT INTO USERS VALUES (71,{},'RU'),(72,{},NULL);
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
report.identifier = shop.Deal.id.key[1]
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
                            r.get::<_, i64>("identifier")?,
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

fn batch(fixture: &Fixture, source: &str) -> StatisticsManifest {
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
    serde_json::from_value(cli(&fixture, &args)).unwrap()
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
        let manifest = batch(&fixture, &source);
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

fn consistency_counter(manifest: &StatisticsManifest) -> Option<(&Job, usize)> {
    let mut checks = manifest
        .checks
        .iter()
        .filter(|c| c.kind == CheckKind::ReferenceConsistency);
    let check = checks
        .next()
        .unwrap_or_else(|| panic!("{:?}", manifest.checks));
    assert_eq!(check.unit, Unit::Rows);
    assert!(checks.next().is_none());
    let mut counters = manifest.jobs.iter().flat_map(|job| {
        job.columns
            .iter()
            .enumerate()
            .filter_map(move |(i, counter)| match &counter.source {
                CounterSource::Violations { checks } if checks.contains(&check.id) => {
                    assert_eq!(checks.len(), 1);
                    Some((job, i))
                }
                _ => None,
            })
    });
    let counter = counters.next();
    if let Evidence::NoEvidence { reason } = &check.evidence {
        assert!(!reason.is_empty());
        assert!(counter.is_none());
    } else {
        assert!(counter.is_some(), "{check:?}");
    }
    assert!(counters.next().is_none());

    counter
}

#[test]
fn buyer_keys_must_identify_one_user_per_deal() {
    for (column, third) in [("ALT_ID", false), ("ZALT_ID", false), ("ALT_ID", true)] {
        let fixture = Fixture::new();
        let mut source = deal(column);
        if third {
            source += r#"
User:declare("third", tq.Integer, {inverse=true})
d.THIRD_ID = Deal.buyer.third
"#;
        }
        source += r#"
Deal:declare("seller", User | nil)
d.SELLER_ID = Deal.seller.id.key[1]
dwh.DEALS = d
local u = User:materialized_as{database="main", table="USERS", max_lag=tq.minutes(10)}
u.ID = User.id.key[1]
u.OTHER_ID = User.alternate
u.REGION = User.region
"#;
        if third {
            source += "u.THIRD_ID = User.third\n";
        }
        source += r#"
dwh.USERS = u
local w = Deal:materialized_as{database="main", table="EVENTS_WIDE", max_lag=tq.hours(2)}
w.ID = Deal.id.key[1]
w.COUNTRY = Deal.buyer.region:lower()
dwh.EVENTS_WIDE = w
return true
"#;
        let manifest = batch(&fixture, &source);
        let (job, index) = consistency_counter(&manifest).unwrap();
        assert!(job
            .inputs
            .keys()
            .map(String::as_str)
            .eq(["main.DEALS", "main.USERS"]));

        // No EVENTS_WIDE. Agreement is independent of the stored country.
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!("
            CREATE TABLE DEALS(ID INTEGER, BUYER_ID INTEGER, {column} INTEGER, SELLER_ID INTEGER, THIRD_ID INTEGER);
            INSERT INTO DEALS VALUES (1,10,1010,11,2010);
            CREATE TABLE USERS(ID INTEGER, OTHER_ID INTEGER, REGION TEXT, THIRD_ID INTEGER);
            INSERT INTO USERS VALUES (10,1010,'RU',2010),(11,1011,'DE',2011);
        ")).unwrap();
        let expect = |change: &str, count: i64| {
            db.execute_batch(&change.replace("ALT_ID", column)).unwrap();
            let actual = db
                .query_row(&job.sql, [], |row| row.get::<_, i64>(index))
                .unwrap_or_else(|e| panic!("{e}: {}", job.sql));
            assert_eq!(
                actual, count,
                "{column} third={third} {change}: {}",
                job.sql
            );
        };
        expect("", 0); // Different buyer and seller are legal.
        if third {
            expect("UPDATE DEALS SET THIRD_ID=2011", 1);
            expect("UPDATE DEALS SET ALT_ID=1011", 1);
            continue;
        }
        expect("UPDATE DEALS SET ALT_ID=1011", 1);
        expect("UPDATE USERS SET REGION='RU'", 1);
        expect("UPDATE DEALS SET BUYER_ID=NULL", 1);
        expect("UPDATE DEALS SET ALT_ID=NULL", 0);
        expect("UPDATE DEALS SET BUYER_ID=10", 1);
        expect("UPDATE DEALS SET ALT_ID=1099", 1);
        expect("UPDATE DEALS SET BUYER_ID=99", 1);
        expect("UPDATE DEALS SET ALT_ID=1010", 1);
        expect("UPDATE DEALS SET BUYER_ID=10", 0);
        // A unique match on the pair does not prove uniqueness of either key.
        expect("INSERT INTO USERS VALUES (10,1099,'RU',2099)", 1);
        expect(
            "UPDATE USERS SET ID=99,OTHER_ID=1010 WHERE THIRD_ID=2099",
            1,
        );
        expect("UPDATE USERS SET ID=10,THIRD_ID=2010 WHERE ID=99", 1);
        expect(
            "INSERT INTO DEALS VALUES (2,10,1010,11,NULL),(3,11,1011,11,NULL)",
            2,
        );
    }
}

#[test]
fn split_buyer_lookups_require_a_shared_user_key() {
    // Identical physical names and types alone cannot identify the same user.
    for key in ["uid", "other_uid"] {
        let fixture = Fixture::new();
        let source = deal("ALT_ID")
            + &format!(
                r#"
dwh.DEALS = d
User:declare("uid", tq.String, {{inverse=true}})
User:declare("other_uid", tq.String, {{inverse=true}})
local u = User:materialized_as{{database="main", table="USERS", key={{"UID"}}}}
u.UID = User.uid
u.ID = User.id.key[1]
dwh.USERS = u
local a = User:materialized_as{{database="main", table="ALTERNATES", key={{"UID"}}}}
a.UID = User.{key}
a.OTHER_ID = User.alternate
dwh.ALTERNATES = a
return true
"#
            );
        let manifest = batch(&fixture, &source);
        let counter = consistency_counter(&manifest);
        if key == "other_uid" {
            assert!(counter.is_none());
            continue;
        }
        let (job, index) = counter.unwrap();
        assert!(job.inputs.keys().map(String::as_str).eq([
            "main.ALTERNATES",
            "main.DEALS",
            "main.USERS"
        ]));
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TABLE DEALS(ID INTEGER, BUYER_ID INTEGER, ALT_ID INTEGER);
            INSERT INTO DEALS VALUES (1,10,1010);
            CREATE TABLE USERS(UID TEXT, ID INTEGER);
            INSERT INTO USERS VALUES ('alice',10),('bob',11);
            CREATE TABLE ALTERNATES(UID TEXT, OTHER_ID INTEGER);
            INSERT INTO ALTERNATES VALUES ('bob',1011),('alice',1010);
        ",
        )
        .unwrap();
        let violations = || {
            db.query_row(&job.sql, [], |row| row.get::<_, i64>(index))
                .unwrap_or_else(|e| panic!("{e}: {}", job.sql))
        };
        assert_eq!(violations(), 0, "{}", job.sql);
        db.execute("UPDATE DEALS SET ALT_ID=1011", []).unwrap();
        assert_eq!(violations(), 1, "{}", job.sql);
    }
}

//! An unavailable lookup blocks independent validation, but a stored result
//! remains usable within its own lag bound.
use super::*;
use typeql_core::statistics::Evidence;

const WITHOUT_USERS: &str =
    include_str!("../../../../tests/fixtures/data_cost_without_users/model.lua");

#[test]
fn stored_country_cannot_serve_as_its_own_reference() {
    for (source, lookup) in [(MODEL, true), (WITHOUT_USERS, false)] {
        let mut project = shop(source);
        let model = Model::new(&mut project);
        let mut checks = model.manifest.checks.iter().filter(|check| {
            check.kind == CheckKind::StoredFormula && check.guarantee.contains("COUNTRY")
        });
        let check = checks.next().expect("stored buyer country");
        assert!(checks.next().is_none(), "unexpected second country check");
        match (&check.evidence, lookup) {
            (Evidence::Sql { sql, .. }, true) => {
                for table in ["EVENTS_WIDE", "DEALS", "USERS"] {
                    assert!(sql.contains(table), "{sql}");
                }
            }
            (Evidence::NoEvidence { reason }, false) => assert!(!reason.trim().is_empty()),
            (other, _) => panic!("unexpected evidence with lookup={lookup}: {other:?}"),
        }
    }
}

#[test]
fn both_planners_can_read_stored_country_without_a_user_source() {
    let mut project = shop(WITHOUT_USERS);
    let model = Model::new(&mut project);
    let db = shop_db();
    db.execute_batch("DROP TABLE dwh.USERS").unwrap();
    let stats = StatisticsSnapshot::default();
    for costed in [false, true] {
        let compile = |file: &str, lag| {
            if costed {
                model.compile(file, &stats, lag)
            } else {
                model.read(file, lag, None)
            }
        };
        for lag in [None, Some(120)] {
            let plan = compile("paid.lua", lag).unwrap();
            let q = &plan.query;
            assert_eq!(q.search.is_some(), costed);
            assert!(q.sql.contains("\"EVENTS_WIDE\""), "{}", q.sql);
            assert!(!q.sql.contains("\"DEALS\""), "{}", q.sql);
            assert!(!q.sql.contains("\"USERS\""), "{}", q.sql);
            let mut columns = q.result_columns.clone();
            columns.sort_by(|a, b| a.name.cmp(&b.name));
            assert_eq!(
                json!(columns),
                json!([
                    {"name":"country", "type":"String", "nullable":true},
                    {"name":"identifier", "type":"Integer", "nullable":false}
                ])
            );
            let mut stmt = db.prepare(&sql(&plan)).unwrap();
            let mut rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>("identifier")?,
                        r.get::<_, Option<String>>("country")?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows.sort();
            // The invoice and subscription also have paid status. Both must
            // disappear, while the two deals with NULL country must remain.
            let actual: Vec<_> = rows.iter().map(|(id, c)| (*id, c.as_deref())).collect();
            assert_eq!(actual, PAID_ROWS);
        }
        match compile("paid.lua", Some(15)) {
            Err(
                CoreError::Invalid(message)
                | CoreError::Read(typeql_core::ReadFailure::SqlLowering { message, .. }),
            ) => {
                assert!(!message.contains("search_incomplete"), "{message}");
            }
            Err(other) => panic!("unexpected planning error: {other:?}"),
            Ok(plan) => panic!("no fresh country source: {}", plan.query.sql),
        }
        let ids = compile("id.lua", Some(5)).unwrap();
        assert!(ids.query.sql.contains("\"DEALS\""), "{}", ids.query.sql);
        assert!(
            !ids.query.sql.contains("\"EVENTS_WIDE\""),
            "{}",
            ids.query.sql
        );
        assert_eq!(
            json!(ids.query.result_columns),
            json!([{"name":"identifier", "type":"Integer", "nullable":false}])
        );
        let mut stmt = db.prepare(&sql(&ids)).unwrap();
        let mut rows = stmt
            .query_map([], |r| r.get::<_, i64>("identifier"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows.sort();
        assert_eq!(rows, [1, 2, 3, 4]);
    }
}

#[test]
fn stored_country_in_two_files_keeps_both_suppliers() {
    let mut project = shop(MODEL);
    project.write(
        "other.lua",
        Some(
            r#"
local shop = tq.use("shop")
local dwh = tq.namespace("dwh")
local D = shop.Deal:with_namespace(shop)
local other = shop.Deal:materialized_as{
    database = "dwh", table = "SECOND_WIDE", max_lag = tq.minutes(30),
}
other.ID = D.id.key[1]
other.KIND = D.kind
other.STATUS = D.status
other.COUNTRY = D.buyer.country
other:with_inverse(function(r) return r:filter(r.KIND:eq("deal")) end)
dwh.SECOND_WIDE = other
"#,
        ),
    );
    let model = Model::new(&mut project);
    let db = shop_db();
    db.execute_batch("CREATE TABLE dwh.SECOND_WIDE AS SELECT * FROM dwh.EVENTS_WIDE")
        .unwrap();
    let check = |plan: &CompiledProjection, winner: &str| {
        for table in ["EVENTS_WIDE", "SECOND_WIDE", "USERS", "DEALS"] {
            assert_eq!(
                plan.query.sql.contains(&format!("\"{table}\"")),
                table == winner,
                "{}",
                plan.query.sql
            );
        }
        let mut stmt = db.prepare(&sql(plan)).unwrap();
        let mut rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>("identifier")?,
                    r.get::<_, Option<String>>("country")?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows.sort();
        let actual: Vec<_> = rows.iter().map(|(id, c)| (*id, c.as_deref())).collect();
        assert_eq!(actual, PAID_ROWS);
    };
    for winner in ["EVENTS_WIDE", "SECOND_WIDE"] {
        let stats = model.snapshot_for(Some(800_001), |table| match table {
            "DEALS" => 1_000_000,
            "USERS" => 100_000,
            "TAGS" => 7,
            "EVENTS_WIDE" | "SECOND_WIDE" if table == winner => 1_050_000,
            "EVENTS_WIDE" | "SECOND_WIDE" => 1_500_000,
            _ => panic!("missing fixture for {table}"),
        });
        check(&model.compile("paid.lua", &stats, None).unwrap(), winner);
        check(
            &model.compile("paid.lua", &stats, Some(30)).unwrap(),
            "SECOND_WIDE",
        );
    }
}

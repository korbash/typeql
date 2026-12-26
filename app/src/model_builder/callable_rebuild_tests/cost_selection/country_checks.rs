//! Exercise the manifest's counterexamples and their corresponding summary
//! against rows that may violate the declarations used by ordinary queries.
use super::*;
use typeql_core::statistics::Evidence;

mod paths;

const WITHOUT_USERS: &str =
    include_str!("../../../../tests/fixtures/data_cost_without_users/model.lua");

fn from_region(source: &str) -> String {
    source
        .replace(
            r#"User:declare("country", tq.String | nil)"#,
            "User:declare(\"region\", tq.String | nil)\nUser.country = User.region:lower()",
        )
        .replace("u.COUNTRY = User.country", "u.REGION = User.region")
}

fn countries(model: &Model) -> impl Iterator<Item = &Check> {
    model.manifest.checks.iter().filter(|check| {
        check.kind == CheckKind::StoredFormula && check.guarantee.contains(".COUNTRY")
    })
}

fn counterexamples(check: &Check) -> &str {
    let Evidence::Sql { sql, parameters } = &check.evidence else {
        panic!("missing counterexample SQL: {check:?}");
    };
    assert!(parameters.is_empty());
    sql
}

type Difference<'a> = (i64, Option<&'a str>, Option<&'a str>);

fn assert_differences(db: &Connection, model: &Model, expected: &[Difference<'_>]) {
    let mut checks = countries(model);
    let check = checks.next().expect("stored country check");
    assert!(checks.next().is_none());
    assert_check(db, model, check, expected);
}

fn assert_check(db: &Connection, model: &Model, check: &Check, expected: &[Difference<'_>]) {
    let mut stmt = db.prepare(counterexamples(check)).unwrap();
    let mut rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>("key_1")?,
                r.get::<_, Option<String>>("expected_value")?,
                r.get::<_, Option<String>>("actual_value")?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.sort();
    let actual: Vec<_> = rows
        .iter()
        .map(|(id, wanted, found)| (*id, wanted.as_deref(), found.as_deref()))
        .collect();
    assert_eq!(actual, expected);

    let (job, index) = summary(model, check);
    assert!(job.parameters.is_empty());
    let count: i64 = db.query_row(&job.sql, [], |row| row.get(index)).unwrap();
    assert_eq!(count, expected.len() as i64);
}

fn summary<'a>(model: &'a Model, check: &Check) -> (&'a typeql_core::statistics::Job, usize) {
    model.manifest.jobs.iter().find_map(|job| {
        job.columns.iter().position(|column| {
            matches!(&column.source, CounterSource::Violations { checks } if checks.contains(&check.id))
        }).map(|i| (job, i))
    }).expect("summary for the stored formula")
}

fn assert_fresh_lookup(db: &Connection, model: &Model, expected: &[(i64, Option<&str>)]) {
    // At 15 minutes only the lookup qualifies. Removing the wide table also
    // catches any accidental read of the value under test.
    let plan = model.read("paid.lua", Some(15), None).unwrap();
    let query = sql(&plan);
    assert!(
        query.contains("\"DEALS\"") && query.contains("\"USERS\""),
        "{query}"
    );
    db.execute_batch("DROP TABLE dwh.EVENTS_WIDE").unwrap();
    let mut stmt = db.prepare(&query).unwrap();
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
    assert_eq!(actual, expected);
}

#[test]
fn direct_and_computed_countries_have_the_same_independent_counterexamples() {
    for computed in [false, true] {
        let source = if computed {
            from_region(MODEL)
        } else {
            MODEL.to_owned()
        };
        let mut project = shop(&source);
        let model = Model::new(&mut project);
        let db = shop_db();
        if computed {
            // Keep the mixed representation: the source has DE, the report needs de.
            db.execute_batch("ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO REGION")
                .unwrap();
        } else {
            db.execute_batch("UPDATE dwh.USERS SET COUNTRY = 'de' WHERE ID = 10")
                .unwrap();
        }
        db.execute_batch("UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'de' WHERE ID IN (1, 4)")
            .unwrap();
        assert_differences(&db, &model, &[]);
        // Missing buyer (2), missing country (3), empty country (5) and
        // repeated references to buyer 10 (1 and 4) are distinct cases.
        db.execute_batch(
            "UPDATE dwh.EVENTS_WIDE SET COUNTRY = CASE ID
               WHEN 1 THEN 'fr' WHEN 2 THEN '' WHEN 3 THEN 'jp'
               WHEN 4 THEN NULL WHEN 5 THEN NULL END
             WHERE ID BETWEEN 1 AND 5",
        )
        .unwrap();
        assert_differences(
            &db,
            &model,
            &[
                (1, Some("de"), Some("fr")),
                (2, None, Some("")),
                (3, None, Some("jp")),
                (4, Some("de"), None),
                (5, Some(""), None),
            ],
        );
        assert_fresh_lookup(
            &db,
            &model,
            &[(1, Some("de")), (2, None), (3, None), (4, Some("de"))],
        );
    }
}

#[test]
fn a_required_region_can_be_physically_null_during_validation() {
    let source = from_region(MODEL).replace(
        r#"User:declare("region", tq.String | nil)"#,
        r#"User:declare("region", tq.String)"#,
    );
    let mut project = shop(&source);
    let model = Model::new(&mut project);
    let db = shop_db();
    db.execute_batch(
        "ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO REGION;
         UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'de' WHERE ID IN (1, 4);
         UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'fr' WHERE ID IN (3, 6);",
    )
    .unwrap();
    // Both deals point at user 20. Its NULL region violates the declaration
    // and must still participate in the lookup and LOWER.
    assert_differences(&db, &model, &[(3, None, Some("fr")), (6, None, Some("fr"))]);
}

#[test]
fn duplicate_country_inputs_are_reported_before_comparing_values() {
    let mut project = shop(&from_region(MODEL));
    let model = Model::new(&mut project);
    let db = shop_db();
    db.execute_batch(
        "ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO REGION;
         INSERT INTO dwh.USERS VALUES (10, 'FR');
         INSERT INTO dwh.EVENTS_WIDE VALUES (3, 'deal', 'paid', 'fr');
         UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID IN (1, 2, 3, 4);",
    )
    .unwrap();
    // User 10 is ambiguous for deals 1 and 4. Deal 3 has two observed rows.
    // Deal 2 remains comparable even though its buyer is absent.
    assert_differences(&db, &model, &[(2, None, Some("wrong"))]);
    for (table, key) in [("USERS", 10), ("EVENTS_WIDE", 3)] {
        assert_duplicate(&db, &model, table, key);
    }
}

fn assert_duplicate(db: &Connection, model: &Model, table: &str, key: i64) {
    let sql = model
        .manifest
        .checks
        .iter()
        .filter(|check| check.kind == CheckKind::RowKey)
        .map(counterexamples)
        .find(|sql| sql.contains(&format!("\"{table}\"")))
        .expect("key multiplicity check");
    let repeats = db
        .prepare(sql)
        .unwrap()
        .query_map([], |r| {
            Ok((r.get::<_, i64>("ID")?, r.get::<_, i64>("ROWS")?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(repeats, [(key, 2)], "{table}");
}

#[test]
fn publishing_the_same_physical_country_again_cannot_replace_users() {
    for source in [WITHOUT_USERS.to_owned(), from_region(WITHOUT_USERS)] {
        assert_missing_reference(shop(&source), "Deal.buyer.country");
    }
}

fn assert_missing_reference(mut project: Project, expression: &str) {
    for copied in [false, true] {
        if copied {
            project.write(
                "copy.lua",
                Some(
                    &r#"
local shop = tq.use("shop")
local dwh = tq.namespace("dwh")
local t = shop.Deal:materialized_as{database = "dwh", table = "EVENTS_WIDE"}
t.ID = shop.Deal.id.key[1]
t.KIND = shop.Deal.kind
t.COUNTRY = shop.Deal.buyer.country
t:with_inverse(function(r) return r:filter(r.KIND:eq("deal")) end)
dwh.OTHER_NAME = t
"#
                    .replace("Deal.buyer.country", expression),
                ),
            );
        }
        let model = Model::new(&mut project);
        let checks: Vec<_> = countries(&model).collect();
        assert_eq!(checks.len(), if copied { 2 } else { 1 }, "{checks:?}");
        for check in checks {
            assert!(
                matches!(&check.evidence, Evidence::NoEvidence { reason } if !reason.trim().is_empty()),
                "{check:?}"
            );
        }
    }
}

#[test]
fn a_local_formula_is_recomputed_from_an_independent_status_column() {
    let source = MODEL.replace(
        "w.STATUS = Deal.status",
        "Deal.normal = Deal.status:lower()\nw.NORMAL = Deal.normal",
    );
    let mut project = shop(&source);
    let model = Model::new(&mut project);
    let db = shop_db();
    db.execute_batch(
        "DROP TABLE dwh.USERS;
         ALTER TABLE dwh.EVENTS_WIDE RENAME COLUMN STATUS TO NORMAL;
         UPDATE dwh.DEALS SET STATUS = 'PaId' WHERE ID = 1;",
    )
    .unwrap();
    let mut checks = model.manifest.checks.iter().filter(|check| {
        check.kind == CheckKind::StoredFormula && check.guarantee.contains("EVENTS_WIDE.NORMAL")
    });
    let check = checks.next().expect("local stored formula");
    assert!(checks.next().is_none());
    assert_check(&db, &model, check, &[]);
    db.execute_batch(
        "UPDATE dwh.EVENTS_WIDE SET NORMAL = 'PaId' WHERE ID = 1;
         UPDATE dwh.DEALS SET STATUS = NULL WHERE ID = 3;",
    )
    .unwrap();
    assert_check(
        &db,
        &model,
        check,
        &[(1, Some("paid"), Some("PaId")), (3, None, Some("paid"))],
    );
}

//! Apply operations at the declared receiver, including across null references.
use super::*;

mod continuations;

const LOWER: &str = "Deal.buyer.region:lower()";
const CITY: &str = "Deal.buyer.city.country";
const ON_DEAL: &str = r#"Deal.buyer.region:coalesce("missing")"#;
const ON_USER: &str = "Deal.buyer.country";

fn model_source(expression: &str, omitted: &str) -> String {
    // The base fixture promises only id and status. Removing a physical
    // input must leave the stored formula and its logical schema intact.
    let mut inputs = String::from(
        r#"
User:declare("region", tq.String | nil)
local u = User:materialized_as{database="dwh", table="USERS", max_lag=tq.minutes(10)}
u.ID = User.id.key[1]
"#,
    );
    if expression == CITY {
        inputs.push_str(
            r#"
shop.City = tq.dimension{key=tq.Integer}
local City = shop.City
City:declare("country", tq.String | nil)
User:declare("city", City | nil)
u.CITY_ID = User.city.id.key[1]
local c = City:materialized_as{database="dwh", table="CITIES", max_lag=tq.minutes(15)}
c.ID = City.id.key[1]
c.COUNTRY = City.country
"#,
        );
        if omitted != "CITIES" {
            inputs.push_str("dwh.CITIES = c\n");
        }
    } else {
        if expression == ON_USER {
            inputs.push_str("User.country = User.region:coalesce(\"missing\")\n");
        }
        if omitted != "REGION" {
            inputs.push_str("u.REGION = User.region\n");
        }
    }
    if omitted != "USERS" {
        inputs.push_str("dwh.USERS = u\n");
    }
    WITHOUT_USERS
        .replace(r#"User:declare("country", tq.String | nil)"#, &inputs)
        .replace("Deal.buyer.country", expression)
}

fn project_for(expression: &str, omitted: &str) -> Project {
    report(&model_source(expression, omitted), expression)
}

fn report(source: &str, expression: &str) -> Project {
    let project = shop(source);
    project.write(
        "paid.lua",
        Some(&PAID.replace("Deal.buyer.country", expression)),
    );
    project
}

fn assert_inputs(model: &Model, cities: bool) {
    let check = countries(model).next().expect("stored country");
    let (job, _) = summary(model, check);
    let mut expected = vec!["dwh.DEALS", "dwh.EVENTS_WIDE", "dwh.USERS"];
    if cities {
        expected.insert(0, "dwh.CITIES");
    }
    assert_eq!(
        job.inputs.keys().map(String::as_str).collect::<Vec<_>>(),
        expected
    );
}

fn assert_broken_city_links(db: &Connection, model: &Model, expected: &[(i64, i64)]) {
    let check = model
        .manifest
        .checks
        .iter()
        .find(|c| c.kind == CheckKind::Reference && c.guarantee.contains("USERS.CITY_ID"))
        .expect("city reference check");
    let rows = db
        .prepare(counterexamples(check))
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>("key_1")?,
                r.get::<_, i64>("unmatched_value")?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows, expected);
    let (job, index) = summary(model, check);
    let count: i64 = db.query_row(&job.sql, [], |row| row.get(index)).unwrap();
    assert_eq!(count, expected.len() as i64);
}

#[test]
fn scalar_after_lookup_and_two_lookups_verify_the_same_country() {
    const DEST: &str = "Deal.dest";
    for expression in [LOWER, CITY, DEST] {
        let via_city = matches!(expression, CITY | DEST);
        let mut project = if expression == DEST {
            let source = model_source(CITY, "").replace(
                "w.COUNTRY = Deal.buyer.city.country",
                "User.country = User.city.country\nDeal.dest = Deal.buyer.country\nw.COUNTRY = Deal.dest",
            );
            report(&source, DEST)
        } else {
            project_for(expression, "")
        };
        let model = Model::new(&mut project);
        let db = shop_db();
        if via_city {
            db.execute_batch(
                "ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO CITY_ID;
                 UPDATE dwh.USERS SET CITY_ID = ID * 10;
                 CREATE TABLE dwh.CITIES(ID INTEGER, COUNTRY TEXT);
                 INSERT INTO dwh.CITIES VALUES (100,'de'),(200,NULL),(300,'');",
            )
            .unwrap();
        } else {
            db.execute_batch("ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO REGION")
                .unwrap();
        }
        db.execute_batch("UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'de' WHERE ID IN (1,4)")
            .unwrap();
        assert_inputs(&model, via_city);
        assert_differences(&db, &model, &[]);
        db.execute_batch("UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID IN (1,2,3)")
            .unwrap();
        assert_differences(
            &db,
            &model,
            &[
                (1, Some("de"), Some("wrong")),
                (2, None, Some("wrong")),
                (3, None, Some("wrong")),
            ],
        );
        if expression == CITY {
            // Neither duplicate is a unique lookup, even if rejecting a
            // dangling link would leave only one row for buyer 10.
            let unaffected = &[(2, None, Some("wrong")), (3, None, Some("wrong"))];
            db.execute_batch("SAVEPOINT city; INSERT INTO dwh.CITIES VALUES (100,'jp')")
                .unwrap();
            assert_duplicate(&db, &model, "CITIES", 100);
            assert_differences(&db, &model, unaffected);

            db.execute_batch("ROLLBACK TO city; INSERT INTO dwh.USERS VALUES (10,999)")
                .unwrap();
            assert_duplicate(&db, &model, "USERS", 10);
            assert_broken_city_links(&db, &model, &[(10, 999)]);
            assert_differences(&db, &model, unaffected);

            db.execute_batch("ROLLBACK TO city; UPDATE dwh.USERS SET CITY_ID = 999 WHERE ID = 10")
                .unwrap();
            assert_broken_city_links(&db, &model, &[(10, 999)]);
            assert_differences(&db, &model, unaffected);

            // An absent city is valid and supplies NULL for both deals.
            db.execute_batch("UPDATE dwh.USERS SET CITY_ID = NULL WHERE ID = 10")
                .unwrap();
            assert_broken_city_links(&db, &model, &[]);
            assert_differences(
                &db,
                &model,
                &[
                    (1, None, Some("wrong")),
                    (2, None, Some("wrong")),
                    (3, None, Some("wrong")),
                    (4, None, Some("de")),
                ],
            );
            db.execute_batch("ROLLBACK TO city; RELEASE city").unwrap();
        }
        assert_fresh_lookup(
            &db,
            &model,
            &[(1, Some("de")), (2, None), (3, None), (4, Some("de"))],
        );
    }
}

#[test]
fn coalesce_after_the_lookup_also_applies_to_an_absent_buyer() {
    for (expression, absent) in [(ON_DEAL, Some("missing")), (ON_USER, None)] {
        let mut project = project_for(expression, "");
        let model = Model::new(&mut project);
        let db = shop_db();
        db.execute_batch(
            "ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO REGION;
             UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID IN (2,3);
             UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'missing' WHERE ID = 6;",
        )
        .unwrap();
        assert_inputs(&model, false);
        assert_differences(
            &db,
            &model,
            &[
                (2, absent, Some("wrong")),
                (3, Some("missing"), Some("wrong")),
            ],
        );
        assert_fresh_lookup(
            &db,
            &model,
            &[
                (1, Some("DE")),
                (2, absent),
                (3, Some("missing")),
                (4, Some("DE")),
            ],
        );
    }
}

#[test]
fn missing_arguments_and_lookup_sources_cannot_be_replaced_by_a_wide_alias() {
    for (expression, omitted) in [
        (LOWER, "REGION"),
        (LOWER, "USERS"),
        (CITY, "USERS"),
        (CITY, "CITIES"),
    ] {
        assert_missing_reference(project_for(expression, omitted), expression);
    }
}

#[test]
fn a_seller_key_or_an_unrelated_region_cannot_establish_buyer_region() {
    // The same target and key, but reached from the wrong receiver.
    let seller = model_source(LOWER, "").replace(
        "d.BUYER_ID = Deal.buyer.id.key[1]",
        "Deal:declare(\"seller\", User | nil)\nd.BUYER_ID = Deal.seller.id.key[1]",
    );
    assert_missing_reference(report(&seller, LOWER), LOWER);

    // Keep the buyer key. Only an unrelated root supplies id and region,
    // with the very same names and types as the missing User table.
    let provider = model_source(LOWER, "USERS").replace(
        "shop.Deal = tq.dimension{key=tq.Integer}",
        r#"
shop.Provider = tq.dimension{key=tq.Integer}
local Provider = shop.Provider
Provider:declare("region", tq.String | nil)
local p = Provider:materialized_as{database="dwh", table="USERS"}
p.ID = Provider.id.key[1]
p.REGION = Provider.region
dwh.USERS = p
shop.Deal = tq.dimension{key=tq.Integer}"#,
    );
    assert_missing_reference(report(&provider, LOWER), LOWER);
}

#[test]
fn buyer_and_seller_region_use_separate_lookups_of_the_same_user_table() {
    let expression = "Deal.buyer.region:coalesce(shop.Deal.seller.region)";
    let source = model_source(expression, "").replace(
        "d.BUYER_ID = Deal.buyer.id.key[1]",
        "Deal:declare(\"seller\", User | nil)\nd.BUYER_ID = Deal.buyer.id.key[1]\nd.SELLER_ID = Deal.seller.id.key[1]",
    );
    let mut project = report(&source, expression);
    let model = Model::new(&mut project);
    let db = shop_db();
    db.execute_batch(
        "ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO REGION;
         INSERT INTO dwh.USERS VALUES (40,'IT');
         ALTER TABLE dwh.DEALS ADD COLUMN SELLER_ID INTEGER;
         UPDATE dwh.DEALS SET SELLER_ID = 40 WHERE ID IN (1,2,3,5);
         UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'IT' WHERE ID IN (2,3);",
    )
    .unwrap();
    // Deal 1 prefers the buyer. Deals 2 and 3 need the seller for different
    // reasons. Deal 5 keeps the buyer's empty string.
    assert_inputs(&model, false);
    assert_differences(&db, &model, &[]);
    db.execute_batch(
        "UPDATE dwh.EVENTS_WIDE SET COUNTRY = CASE ID
           WHEN 1 THEN 'IT' WHEN 2 THEN NULL WHEN 3 THEN NULL WHEN 5 THEN 'IT' END
         WHERE ID IN (1,2,3,5)",
    )
    .unwrap();
    assert_differences(
        &db,
        &model,
        &[
            (1, Some("DE"), Some("IT")),
            (2, Some("IT"), None),
            (3, Some("IT"), None),
            (5, Some(""), Some("IT")),
        ],
    );
    assert_fresh_lookup(
        &db,
        &model,
        &[
            (1, Some("DE")),
            (2, Some("IT")),
            (3, Some("IT")),
            (4, Some("DE")),
        ],
    );
}

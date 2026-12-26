//! A lookup can finish on a stored composition or revisit a source in a new role.
use super::*;

mod subsets;

fn assert_both_planners(
    db: &Connection,
    model: &Model,
    file: &str,
    inputs: &[&str],
    expected: &[(i64, Option<&str>)],
) {
    for plan in [
        model.read(file, Some(15), None).unwrap(),
        model
            .compile(file, &StatisticsSnapshot::default(), Some(15))
            .unwrap(),
    ] {
        let query = sql(&plan);
        assert!(!query.contains("EVENTS_WIDE"), "{query}");
        for name in inputs {
            assert!(query.contains(&format!(r#""{name}""#)), "{query}");
        }
        let mut rows = db
            .prepare(&query)
            .unwrap()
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
        assert_eq!(actual, expected, "{query}");
    }
}

#[test]
fn stored_city_country_finishes_both_buyer_paths_even_with_a_city_key() {
    let source = model_source(CITY, "").replace(
        "c.COUNTRY = City.country",
        "User.country = User.city.country\nu.REGION = User.city.country",
    );
    let with_key = source.replace(
        "dwh.DEALS = d",
        "d.CITY_ID = Deal.buyer.city.id.key[1]\ndwh.DEALS = d",
    );
    for (lua, city_key) in [(&source, false), (&with_key, true)] {
        let mut project = report(lua, CITY);
        project.write("named.lua", Some(PAID));
        let model = Model::new(&mut project);
        let db = shop_db();
        db.execute_batch(
            "ALTER TABLE dwh.USERS RENAME COLUMN COUNTRY TO REGION;
             ALTER TABLE dwh.USERS ADD COLUMN CITY_ID INTEGER;
             UPDATE dwh.USERS SET CITY_ID = ID * 10 WHERE REGION IS NOT NULL;
             CREATE TABLE dwh.CITIES(ID INTEGER);
             INSERT INTO dwh.CITIES VALUES (100),(300);
             UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID = 1;",
        )
        .unwrap();
        if city_key {
            db.execute_batch(
                "ALTER TABLE dwh.DEALS ADD COLUMN CITY_ID INTEGER;
                 UPDATE dwh.DEALS SET CITY_ID = BUYER_ID * 10 WHERE BUYER_ID IN (10,30);",
            )
            .unwrap();
        }
        // User 20 has no city. Deal 2 has no buyer.
        assert_inputs(&model, false);
        assert_differences(&db, &model, &[(1, Some("DE"), Some("wrong"))]);
        for file in ["paid.lua", "named.lua"] {
            assert_both_planners(&db, &model, file, &["DEALS", "USERS"], PAID_ROWS);
        }
    }
    let missing = with_key.replace("u.REGION = User.city.country", "");
    assert_missing_reference(report(&missing, CITY), CITY);
}

#[test]
fn employees_and_managers_can_share_an_independent_source() {
    let source = r#"
local shop = tq.namespace("shop")
tq.use(shop)
tq.set_default_namespace(shop)
local dwh = tq.namespace("dwh")
shop.User = tq.dimension{key=tq.Integer}
local User = shop.User
User:declare("manager", User | nil)
User:declare("region", tq.String | nil)
local u = User:materialized_as{database="dwh", table="USERS", max_lag=tq.minutes(10)}
u.ID = User.id.key[1]
u.MANAGER_ID = User.manager.id.key[1]
u.REGION = User.region
dwh.USERS = u
local w = User:materialized_as{database="dwh", table="EVENTS_WIDE", max_lag=tq.hours(2)}
w.ID = User.id.key[1]
w.COUNTRY = User.manager.region:lower()
dwh.EVENTS_WIDE = w
local report = User:with_namespace(tq.file_namespace("output"))
report.identifier = User.id.key[1]
report.country = User.manager.region:lower()
return report
"#;
    let mut project = Project::new();
    project.write("managers.lua", Some(source));
    let model = Model::new(&mut project);
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh.USERS(ID INTEGER, MANAGER_ID INTEGER, REGION TEXT);
         INSERT INTO dwh.USERS VALUES (1,2,'DE'),(2,NULL,'RU'),(3,1,NULL);
         CREATE TABLE dwh.EVENTS_WIDE(ID INTEGER, COUNTRY TEXT);
         INSERT INTO dwh.EVENTS_WIDE VALUES (1,'wrong'),(2,NULL),(3,'de');",
    )
    .unwrap();
    let (job, _) = summary(&model, countries(&model).next().unwrap());
    assert_eq!(
        job.inputs.keys().map(String::as_str).collect::<Vec<_>>(),
        ["dwh.EVENTS_WIDE", "dwh.USERS"]
    );
    assert_differences(&db, &model, &[(1, Some("ru"), Some("wrong"))]);
    assert_both_planners(
        &db,
        &model,
        "managers.lua",
        &["USERS"],
        &[(1, Some("ru")), (2, None), (3, Some("de"))],
    );

    // Neither row for manager 2 may be selected to compare employee 1.
    db.execute_batch(
        "INSERT INTO dwh.USERS VALUES (2,NULL,'FR');
         UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID IN (2,3)",
    )
    .unwrap();
    assert_duplicate(&db, &model, "USERS", 2);
    assert_differences(&db, &model, &[(3, Some("de"), Some("wrong"))]);

    project.write(
        "managers.lua",
        Some(&source.replace("u.REGION = User.region", "")),
    );
    let missing = Model::new(&mut project);
    let check = countries(&missing).next().expect("stored manager country");
    assert!(
        matches!(&check.evidence, Evidence::NoEvidence { reason } if !reason.trim().is_empty()),
        "{check:?}"
    );
}

#[test]
fn a_direct_city_key_works_without_a_key_for_the_buyer() {
    let source = model_source(CITY, "")
        .replace(
            "d.BUYER_ID = Deal.buyer.id.key[1]",
            "d.CITY_ID = Deal.buyer.city.id.key[1]",
        )
        .replace(
            "dwh.USERS = u",
            "u.REGION = User.city.country\ndwh.USERS = u",
        );
    let mut project = report(&source, CITY);
    let model = Model::new(&mut project);
    let db = shop_db();
    db.execute_batch(
        "DROP TABLE dwh.USERS;
         ALTER TABLE dwh.DEALS RENAME COLUMN BUYER_ID TO CITY_ID;
         UPDATE dwh.DEALS SET CITY_ID = CITY_ID * 10;
         CREATE TABLE dwh.CITIES(ID INTEGER, COUNTRY TEXT);
         INSERT INTO dwh.CITIES VALUES (100,'DE'),(200,NULL),(300,'');
         UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID = 1;",
    )
    .unwrap();
    let (job, _) = summary(&model, countries(&model).next().unwrap());
    assert_eq!(
        job.inputs.keys().map(String::as_str).collect::<Vec<_>>(),
        ["dwh.CITIES", "dwh.DEALS", "dwh.EVENTS_WIDE"]
    );
    assert_differences(&db, &model, &[(1, Some("DE"), Some("wrong"))]);
    assert_both_planners(&db, &model, "paid.lua", &["DEALS", "CITIES"], PAID_ROWS);
}

#[test]
fn a_partial_country_cannot_stand_in_for_every_buyers_city_country() {
    // All users have a row, but REGION is null outside the declaration domain
    // even for a user whose city has a known country.
    let source = model_source(CITY, "").replace(
        "c.COUNTRY = City.country",
        "shop.Selected = User:filter(User.id.key[1]:eq(10))\nshop.Selected.country = User.city.country\nu.REGION = User.country",
    );
    let mut project = report(&source, CITY);
    let model = Model::new(&mut project);
    let check = countries(&model).next().expect("stored buyer country");
    assert!(
        matches!(&check.evidence, Evidence::NoEvidence { reason } if !reason.trim().is_empty()),
        "{check:?}"
    );
    for result in [
        model.read("paid.lua", Some(15), None),
        model.compile("paid.lua", &StatisticsSnapshot::default(), Some(15)),
    ] {
        match result {
            Err(
                CoreError::Invalid(message)
                | CoreError::Read(typeql_core::ReadFailure::SqlLowering { message, .. }),
            ) => assert!(!message.contains("search_incomplete"), "{message}"),
            Err(other) => panic!("unexpected planning error: {other:?}"),
            Ok(plan) => panic!("partial country read as total: {}", plan.query.sql),
        }
    }
}

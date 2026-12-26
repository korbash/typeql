//! Vip inherits the User identity and formula. Only VIP establishes membership.
use super::*;

fn vip_project(publish: bool) -> Project {
    let mut source = model_source(CITY, "")
        .replace(
            "c.COUNTRY = City.country",
            r#"
User.country = User.city.country
u.REGION = User.city.country
shop.Vip = tq.dimension(User)
local Vip = shop.Vip
local v = Vip:materialized_as{database="dwh", table="VIP", max_lag=tq.minutes(10)}
v.ID = Vip.id.key[1]
dwh.VIP = v
"#,
        )
        .replace(
            r#"Deal:declare("buyer", User | nil)"#,
            r#"Deal:declare("buyer", Vip | nil)"#,
        );
    if !publish {
        source = source.replace("dwh.VIP = v", "");
    }
    let project = report(&source, CITY);
    project.write("named.lua", Some(PAID));
    project
}

fn assert_missing_members(db: &Connection, model: &Model, expected: &[(i64, i64)]) {
    let check = model
        .manifest
        .checks
        .iter()
        .find(|c| {
            c.kind == CheckKind::Reference
                && c.guarantee.contains("DEALS.BUYER_ID")
                && matches!(&c.evidence, Evidence::Sql { sql, .. } if sql.contains("\"VIP\""))
        })
        .expect("buyer keys must belong to Vip");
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
fn vip_buyers_use_the_user_country_in_both_planners_and_checks() {
    let mut project = vip_project(true);
    let model = Model::new(&mut project);
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh.DEALS(ID INTEGER, STATUS TEXT, BUYER_ID INTEGER);
         INSERT INTO dwh.DEALS VALUES (1,'paid',10),(2,'paid',NULL),(3,'paid',11);
         CREATE TABLE dwh.USERS(ID INTEGER, REGION TEXT, CITY_ID INTEGER);
         INSERT INTO dwh.USERS VALUES (10,'ru',50),(11,NULL,51);
         CREATE TABLE dwh.VIP(ID INTEGER);
         INSERT INTO dwh.VIP VALUES (10),(11);
         CREATE TABLE dwh.CITIES(ID INTEGER);
         INSERT INTO dwh.CITIES VALUES (50),(51);
         CREATE TABLE dwh.EVENTS_WIDE(ID INTEGER, KIND TEXT, STATUS TEXT, COUNTRY TEXT);
         INSERT INTO dwh.EVENTS_WIDE VALUES
            (1,'deal','paid','ru'),(2,'deal','paid',NULL),(3,'deal','paid',NULL);",
    )
    .unwrap();
    for file in ["paid.lua", "named.lua"] {
        assert_both_planners(
            &db,
            &model,
            file,
            &["DEALS", "VIP", "USERS"],
            &[(1, Some("ru")), (2, None), (3, None)],
        );
    }
    let (job, _) = summary(&model, countries(&model).next().unwrap());
    assert_eq!(
        job.inputs.keys().map(String::as_str).collect::<Vec<_>>(),
        ["dwh.DEALS", "dwh.EVENTS_WIDE", "dwh.USERS", "dwh.VIP"]
    );
    assert_missing_members(&db, &model, &[]);
    assert_differences(&db, &model, &[]);
    // Only data checks run below. Ordinary SQL may trust the declared keys.
    db.execute_batch("UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID = 1")
        .unwrap();
    assert_differences(&db, &model, &[(1, Some("ru"), Some("wrong"))]);

    // A missing buyer and an existing buyer with a NULL country are both
    // comparable. A non-null key with no unique Vip witness is not.
    db.execute_batch(
        "UPDATE dwh.EVENTS_WIDE SET COUNTRY = 'wrong' WHERE ID IN (2,3);
         INSERT INTO dwh.VIP VALUES (10)",
    )
    .unwrap();
    let comparable = &[(2, None, Some("wrong")), (3, None, Some("wrong"))];
    assert_duplicate(&db, &model, "VIP", 10);
    assert_differences(&db, &model, comparable);
    // User 10 is still present. Neither its base row nor a null Vip key
    // establishes membership for the non-null buyer of deal 1.
    db.execute_batch("DELETE FROM dwh.VIP WHERE ID = 10")
        .unwrap();
    assert_missing_members(&db, &model, &[(1, 10)]);
    assert_differences(&db, &model, comparable);
    db.execute_batch("INSERT INTO dwh.VIP VALUES (NULL)")
        .unwrap();
    assert_missing_members(&db, &model, &[(1, 10)]);
    assert_differences(&db, &model, comparable);
}

#[test]
fn missing_vip_source_requires_membership_evidence() {
    let mut project = vip_project(false);
    let model = Model::new(&mut project);
    let check = countries(&model).next().expect("stored buyer country");
    let Evidence::NoEvidence { reason } = &check.evidence else {
        panic!("membership inferred from USERS: {check:?}");
    };
    let reason = reason.to_lowercase();
    assert!(
        reason.contains("принадлеж") && reason.contains("vip"),
        "{reason}"
    );
}

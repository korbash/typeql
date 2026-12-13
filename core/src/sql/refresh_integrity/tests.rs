use super::*;
use crosschecks::Rows;
use rusqlite::Connection;

fn example(source: &str) -> String {
    relation::with_interning(|| {
        let deals = Rows {
            source: RelationRef::Table("dwh.DEALS".into()),
            keys: vec![("ID".into(), P::Int)],
            value: Some(("BUYER_ID".into(), P::Int)),
        };
        let users = Rows {
            source: RelationRef::Table("dwh.USERS".into()),
            keys: vec![],
            value: Some(("ID".into(), P::Int)),
        };
        let mut ctes = Vec::new();
        let mut query = single(&mut ctes, &deals, users).unwrap();
        redirect(&mut ctes, &mut query, source, stage(Dialect::Sqlite)).unwrap();
        check("buyer".into(), &ctes, query, Dialect::Sqlite)
            .unwrap()
            .sql
    })
}

fn violations(db: &Connection, sql: &str) -> Vec<(i64, i64)> {
    db.prepare(sql)
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn post_patch_keys_resolve_for_original_and_breaking_batches() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        ATTACH ':memory:' AS dwh;
        CREATE TABLE dwh.USERS(ID INTEGER);
        INSERT INTO dwh.USERS VALUES (7),(8),(9),(10),(11),(12);
        CREATE TEMP TABLE _tq_old(ID INTEGER, BUYER_ID INTEGER);
        INSERT INTO _tq_old VALUES
            (17,7),(18,7),(19,8),(20,9),(21,10),(22,11),(23,11),(24,12),(25,NULL);
    ",
    )
    .unwrap();
    let sql = example("dwh.DEALS");
    assert!(violations(&db, &sql).is_empty());
    db.execute_batch("UPDATE _tq_old SET BUYER_ID=9 WHERE ID=17;")
        .unwrap();
    assert!(violations(&db, &sql).is_empty());
    db.execute_batch("UPDATE _tq_old SET BUYER_ID=99 WHERE ID=17;")
        .unwrap();
    assert_eq!(violations(&db, &sql), vec![(17, 99)]);
    db.execute_batch("UPDATE _tq_old SET BUYER_ID=9 WHERE ID=17; INSERT INTO dwh.USERS VALUES(8);")
        .unwrap();
    assert_eq!(violations(&db, &sql), vec![(19, 8)]);
}

#[test]
fn deleting_the_other_end_invalidates_untouched_rows() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        ATTACH ':memory:' AS dwh;
        CREATE TABLE dwh.DEALS(ID INTEGER, BUYER_ID INTEGER);
        INSERT INTO dwh.DEALS VALUES (17,7),(18,7),(19,8);
        CREATE TEMP TABLE _tq_old(ID INTEGER);
        INSERT INTO _tq_old VALUES (7),(8);
    ",
    )
    .unwrap();
    let sql = example("dwh.USERS");
    assert!(violations(&db, &sql).is_empty());
    db.execute_batch("DELETE FROM _tq_old WHERE ID=7;").unwrap();
    let mut broken = violations(&db, &sql);
    broken.sort_unstable();
    assert_eq!(broken, vec![(17, 7), (18, 7)]);
}

#[test]
fn inverse_key_collides_with_a_row_outside_the_batch() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        CREATE TEMP TABLE _tq_old(ID INTEGER, LOGIN TEXT);
        INSERT INTO _tq_old VALUES (7,'x'),(8,'x'),(9,NULL),(10,NULL);
    ",
    )
    .unwrap();
    let job = relation::with_interning(|| unique("LOGIN", P::Text, Dialect::Sqlite)).unwrap();
    let values = db
        .prepare(&job.sql)
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(values, ["x"]);
}

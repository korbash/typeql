use super::*;
use rusqlite::Connection;
use typeql_protocol::refresh::AccessScope;

fn named(id: &str) -> Db {
    let mut db = Db::mock(
        AccessScope {
            role: "owner".into(),
            connection: "local".into(),
            policy: "fixture".into(),
        },
        Box::new(|_| panic!("offline")),
    );
    db.trusted = true;
    db.schema = "TECH".into();
    db.registry.database = "DB.raw".into();
    db.set_runs_schema(Some(&format!("DB.MODELS.{id}")))
        .unwrap();
    db
}

#[test]
fn only_relation_paths_are_bound_and_receipts_keep_the_logical_sql() {
    let id = "e".repeat(32);
    let mut db = named(&id);
    let sql = r#"SELECT "MODELS"."value",'FROM "MODELS"."first"' AS "quoted"
        FROM "DB"."MODELS"."first" AS "MODELS"
        LEFT JOIN "MODELS"."second" AS "two" ON TRUE
        UNION ALL SELECT "value", 'a''b' FROM "raw"."input""#;
    let bound = db.routed(sql).unwrap();
    assert!(bound.contains(r#"SELECT "MODELS"."value",'FROM "MODELS"."first"'"#));
    assert!(bound.contains(&format!(r#"FROM "DB"."TECH"."TQ_{id}__first" AS "MODELS""#)));
    assert!(bound.contains(&format!(r#"JOIN "DB"."TECH"."TQ_{id}__second""#)));
    assert!(bound.ends_with(r#"FROM "raw"."input""#));
    assert_eq!(db.routed(&bound).unwrap(), bound);
    let predicate =
        r#"SELECT 1 WHERE v IS NOT DISTINCT FROM "MODELS"."col" OR name LIKE "MODELS"."pat""#;
    assert_eq!(db.routed(predicate).unwrap(), predicate);
    assert_eq!(
        db.routed(r#"CREATE TEMPORARY TABLE "tmp" LIKE "MODELS"."tab""#)
            .unwrap(),
        format!(r#"CREATE TEMPORARY TABLE "tmp" LIKE "DB"."TECH"."TQ_{id}__tab""#)
    );
    assert!(db.set_runs_schema(Some("MODELS.invalid")).is_err());
    assert!(db.set_runs_schema(Some(&format!("DB.TECH.{id}"))).is_err());
    assert!(db.set_runs_schema(None).is_err());
    assert!(db.routed(r#"SELECT 'unterminated"#).is_err());
    assert!(db
        .routed(r#"SELECT 1 FROM "MODELS"."x" -- broken"#)
        .is_err());
}

#[test]
fn pointer_commit_changes_both_views_and_preserves_a_pinned_join() {
    let a = "a".repeat(32);
    let b = "b".repeat(32);
    let first = named(&a);
    let second = named(&b);
    let sql = r#"SELECT l.v,r.v FROM "MODELS"."L" l CROSS JOIN "MODELS"."R" r"#;
    let old = first.routed(sql).unwrap().replace("\"DB\".", "");
    let next = second.routed(sql).unwrap().replace("\"DB\".", "");
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("ATTACH ':memory:' AS TECH;ATTACH ':memory:' AS MODELS; CREATE TABLE TECH.TQ_SERVER_ACTIVE(RELEASE TEXT)").unwrap();
    for (number, id) in [(1, &a), (2, &b)] {
        for table in ["L", "R"] {
            let path = generation_table(id, table).unwrap();
            connection.execute_batch(&format!(r#"CREATE TABLE TECH."{path}"(v INTEGER); INSERT INTO TECH."{path}" VALUES ({number});"#)).unwrap();
        }
    }
    // SQLite TEMP views can span attached databases. They exercise the
    // same one-row selector as the owner's permanent Snowflake views.
    for table in ["L", "R"] {
        connection.execute_batch(&format!(r#"CREATE TEMP VIEW "{table}" AS
            SELECT v FROM TECH."TQ_{a}__{table}" WHERE EXISTS (SELECT 1 FROM TECH.TQ_SERVER_ACTIVE WHERE RELEASE='{a}')
            UNION ALL
            SELECT v FROM TECH."TQ_{b}__{table}" WHERE EXISTS (SELECT 1 FROM TECH.TQ_SERVER_ACTIVE WHERE RELEASE='{b}')"#)).unwrap();
    }
    let public = sql.replace("\"MODELS\".", "");
    let pair = |s: &str| {
        connection
            .query_row(s, [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
    };
    connection
        .execute("INSERT INTO TECH.TQ_SERVER_ACTIVE VALUES (?1)", [&a])
        .unwrap();
    assert_eq!(pair(&public), (1, 1));
    connection
        .execute_batch(&format!(
            "BEGIN;UPDATE TECH.TQ_SERVER_ACTIVE SET RELEASE='{b}';ROLLBACK;"
        ))
        .unwrap();
    assert_eq!(pair(&public), (1, 1));
    connection
        .execute_batch(&format!(
            "BEGIN;UPDATE TECH.TQ_SERVER_ACTIVE SET RELEASE='{b}';COMMIT;"
        ))
        .unwrap();
    assert_eq!(pair(&public), (2, 2));
    assert_eq!(pair(&old), (1, 1));
    assert_eq!(pair(&next), (2, 2));
    assert_ne!(first.runs_table().unwrap(), second.runs_table().unwrap());
    assert_ne!(
        first.archive_pin("cut".into()),
        second.archive_pin("cut".into())
    );
}

#[test]
fn fully_qualified_inputs_stay_in_the_owner_database() {
    let id = "f".repeat(32);
    let db = named(&id);
    let sql = r#"INSERT INTO "DB"."MODELS"."Sales" SELECT * FROM "DB"."raw"."events""#;
    assert_eq!(
        db.routed(sql).unwrap(),
        format!(r#"INSERT INTO "DB"."TECH"."TQ_{id}__Sales" SELECT * FROM "DB"."raw"."events""#)
    );
}

#[test]
fn the_same_schema_name_in_three_databases_is_unambiguous() {
    let id = "c".repeat(32);
    let mut db = named(&id);
    db.registry.database = "A.COMMON".into();
    db.database = "C".into();
    db.schema = "COMMON".into();
    db.set_runs_schema(Some(&format!("B.COMMON.{id}"))).unwrap();
    let sql = r#"INSERT INTO "B"."COMMON"."out" SELECT * FROM "A"."COMMON"."in""#;
    assert_eq!(
        db.routed(sql).unwrap(),
        format!(r#"INSERT INTO "C"."COMMON"."TQ_{id}__out" SELECT * FROM "A"."COMMON"."in""#)
    );
    assert!(db.routed(r#"SELECT * FROM "D"."COMMON"."in""#).is_err());
    assert!(db.set_runs_schema(Some(&format!("A.COMMON.{id}"))).is_err());
    assert_eq!(
        db.runs_table().unwrap(),
        format!(r#""C"."COMMON"."TQ_{id}___TQ_RUNS""#)
    );
}

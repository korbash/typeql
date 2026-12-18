use super::*;
use rusqlite::Connection;
fn archive() -> Archive {
    Archive {
        address: Address {
            database: "main".into(),
            table: "H".into(),
        },
        columns: BTreeMap::from([
            (vec!["version".into()], ("V".into(), P::Int)),
            (vec!["alt".into(), "a".into()], ("A".into(), P::Int)),
            (vec!["alt".into(), "b".into()], ("B".into(), P::Int)),
        ]),
    }
}
fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TEMP TABLE _tq_changed_main_H(ID,R,V,LINK,LINK_R,A,B);
         CREATE TABLE H(ID,R,V,A,B,PRIMARY KEY(ID,R));
         CREATE INDEX alt ON H(A,B,V);
         CREATE TEMP VIEW _tq_latest_main_H AS SELECT r.* FROM H r
          WHERE r.R=(SELECT MAX(p.R) FROM H p WHERE p.ID=r.ID);",
    )
    .unwrap();
    db
}

fn violations(db: &Connection, sql: &str) -> i64 {
    db.query_row(&format!("SELECT COUNT(*) FROM ({sql})"), [], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
}

fn indexed(db: &Connection, sql: &str, index: &str) {
    let rows = db
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        rows.iter()
            .any(|row| row.contains("SEARCH") && row.contains(index)),
        "{rows:?}\n{sql}"
    );
}

#[test]
fn only_touched_inverse_values_are_grouped_including_null_tuple_components() {
    let db = database();
    db.execute_batch(
        "INSERT INTO H(ID,R,V,A,B) VALUES
            (1,1,1,10,NULL),(2,1,1,10,NULL),(3,1,2,NULL,NULL),(4,1,1,NULL,NULL);
         INSERT INTO _tq_changed_main_H(ID,R,V,A,B) VALUES (4,1,1,NULL,NULL);",
    )
    .unwrap();
    let query = relation::with_interning(|| {
        let job = inverse(
            Dialect::Sqlite,
            &archive(),
            1,
            "alt",
            &mut HistoryScope::Delivery(
                &[(1, [("A".into(), true), ("B".into(), true)].into())].into(),
            ),
        )
        .unwrap();
        job.sql
    });
    // The duplicate under a different key is outside this delivery.
    assert_eq!(violations(&db, &query), 0);
    indexed(&db, &query, "alt");
    db.execute_batch("INSERT INTO H(ID,R,V,A,B) VALUES (5,1,1,NULL,NULL);")
        .unwrap();
    assert_eq!(violations(&db, &query), 1);
    // Filter on branch and value only after selecting the winning revision.
    db.execute_batch("INSERT INTO H VALUES (5,3,NULL,NULL,NULL),(5,2,1,NULL,NULL);")
        .unwrap();
    assert_eq!(violations(&db, &query), 0);
    db.execute_batch("INSERT INTO H VALUES (5,4,1,NULL,NULL);")
        .unwrap();
    assert_eq!(violations(&db, &query), 1);
}

use super::*;
use rusqlite::Connection;

#[test]
fn inverse_key_collides_with_a_row_outside_the_batch() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        CREATE TEMP TABLE CANDIDATE(ID INTEGER, LOGIN TEXT);
        INSERT INTO CANDIDATE VALUES (7,'x'),(8,'x'),(9,NULL),(10,NULL);
    ",
    )
    .unwrap();
    let sql = relation::with_interning(|| {
        let field = ("LOGIN".to_owned(), P::Text);
        let q = group_keys(
            RelationRef::Table("CANDIDATE".into()),
            &[field.clone()],
            count().aliased("n"),
            Some(read("s", &field).is_null(true)),
        );
        relation::print_for(&vec![], &q, Dialect::Sqlite).unwrap()
    });
    let values = db
        .prepare(&format!("SELECT k0 FROM ({sql}) WHERE n>1"))
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(values, ["x"]);
}

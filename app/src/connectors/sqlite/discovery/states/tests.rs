use super::*;

#[test]
fn json_is_excluded_but_text_and_revision_still_contribute() {
    use rusqlite::types::ValueRef::{Integer, Text};
    let tags: String = ["JSON", "TEXT", "INTEGER"]
        .map(history_hash::affinity_tag)
        .into_iter()
        .collect();
    let digest = |doc: &'static [u8], text: &'static [u8], revision| {
        history_hash::row(
            &tags,
            [Text(doc), Text(text), Integer(revision)].into_iter(),
        )
    };
    assert_eq!(digest(b"{}", b"a", 1), digest(b"{\"more\":2}", b"a", 1));
    assert_ne!(digest(b"{}", b"a", 1), digest(b"{}", b"b", 1));
    assert_ne!(digest(b"{}", b"a", 1), digest(b"{}", b"a", 2));
}

// The producer guide and Snowflake use these same cross-profile vectors.
// The declared NOTE type is TEXT even in the typed NULL case.
#[test]
fn common_digest_vectors_keep_types_order_and_block_boundaries() -> Result<()> {
    let db = connection()?;
    register(&db)?;
    db.execute_batch(
        "CREATE TABLE notes(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL, NOTE TEXT);
         INSERT INTO notes VALUES(7,17,10,'ёж'), (7,18,20,NULL), (7,18,20,''),
                (7,-1,9007199254740993,'a'||char(0)||'b');",
    )?;
    for (ids, expected) in [
        (
            "[]",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            "[1]",
            "a2e9a0cbc03ce1ecc3d8153987f43a65a906184b58614029d94697eff1c6b413",
        ),
        (
            "[2]",
            "e065a69dde2992444ec60045fa183a09199f7cc9805f28eb003d7d4f52395c10",
        ),
        (
            "[3]",
            "6ce1451435526a2129a57fb8b288f3b7f25eb495f723b8eed00f8c846fd5726b",
        ),
        (
            "[4]",
            "6540128d9bc0ad575e92357f96e993033f8f0a3038de627a4d99bff89e16e1b0",
        ),
        (
            "[1,2]",
            "43403101eaea4d7cbbbf0f2b4a4cd0be57f9d481136e1aaf23784eb4685b2236",
        ),
        (
            "[2,1]",
            "43403101eaea4d7cbbbf0f2b4a4cd0be57f9d481136e1aaf23784eb4685b2236",
        ),
        (
            "[1,1,2]",
            "749ea98b039ac793b071f12bfffd22201b89124109b8ba1003d7db925d6bfa99",
        ),
        (
            &serde_json::to_string(&vec![1; 4097])?,
            "bfeee46e2210fb8e457f83e7d7dddb1b2f35e6fdd43da277c1b7b996b6a48c4e",
        ),
    ] {
        let actual: String = db.query_row(
            "SELECT _tq_state_digest(h ORDER BY h) FROM
                (SELECT _tq_state_row('TIII',n.NOTE,n._batch_id,n.id,n.revision) h
                   FROM json_each(?) e JOIN notes n ON n.rowid=e.value)",
            [ids],
            |r| r.get(0),
        )?;
        assert_eq!(actual, expected);
    }
    Ok(())
}

// From materialization-refresh.md, including the exact block boundary.
#[test]
fn deleted_state_hashes_follow_the_published_integer_vectors() -> Result<()> {
    let db = connection()?;
    register(&db)?;
    let rs = "108b2957fccfb258a4e1bff750f2b92f0f2b3cff4e88627a62ac0050f86501c1";
    for (ids, expected) in [
        (
            "[1]",
            "e4a101c9bfeb7461c92516b368dc0ad15f5eccad3787d5999b6f2d6b06c7d87c",
        ),
        (
            "[3]",
            "2aa6ad0f0cd1e375c9086ddf8008596229915bb19ca957ef0d41d6582f1bf5b0",
        ),
        ("[1,2]", rs),
        ("[2,1]", rs),
        (
            "[1,1,2]",
            "7f3f1d372c6ca89fc58e68fd82b1b116304d13f079de84d8954d650f18c7708d",
        ),
        (
            &serde_json::to_string(&vec![1; 4096])?,
            "29339ab642260b2ae896fed232817552f0e69c8007de3b6ae28f09b5f1ebc9e2",
        ),
        (
            &serde_json::to_string(&vec![1; 4097])?,
            "cea4828424178b615e755543513c3e63671a9fdbc634738b45cdcfc1ca378e60",
        ),
    ] {
        let actual: String = db.query_row(
            "WITH deleted(idx,id,revision,_batch_id) AS (VALUES(1,17,20,2),(2,19,21,2),(3,17,21,2))
             SELECT _tq_state_digest(h ORDER BY h) FROM
               (SELECT _tq_state_row('III',d._batch_id,d.id,d.revision) h
                  FROM json_each(?) e JOIN deleted d ON d.idx=e.value)",
            [ids],
            |r| r.get(0),
        )?;
        assert_eq!(actual, expected);
    }
    Ok(())
}

#[test]
fn rowid_aliases_and_ordinary_columns() -> Result<()> {
    let db = connection()?;
    db.execute_batch("ATTACH ':memory:' AS raw")?;
    let raw = |name: &str| Address {
        database: "raw".into(),
        table: name.into(),
    };
    db.execute_batch(
        "CREATE TABLE raw.A(ID INTEGER PRIMARY KEY, V TEXT NOT NULL);
         CREATE TABLE raw.B(ID INTEGER PRIMARY KEY DESC);
         CREATE TABLE raw.C(ID INTEGER,K INTEGER,PRIMARY KEY(ID,K));",
    )?;
    let cols = inspect(&db, &raw("A"))?.layout;
    assert!(!cols["ID"].nullable && !cols["V"].nullable);
    assert!(inspect(&db, &raw("B"))?.layout["ID"].nullable);
    assert!(inspect(&db, &raw("C"))?.layout["ID"].nullable);
    Ok(())
}

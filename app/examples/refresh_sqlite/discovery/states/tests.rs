use super::*;

// The producer guide and Snowflake use these same cross-profile vectors.
// The declared NOTE type is TEXT even in the typed NULL case.
#[test]
fn common_digest_vectors_keep_types_order_and_block_boundaries() -> Result<()> {
    let db = connection()?;
    register(&db)?;
    db.execute_batch(
        "CREATE TABLE notes(_batch_id INTEGER, ID INTEGER, REV INTEGER, NOTE TEXT);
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
            "062029fccc4ebcdcace87fcf974cdc068e09a246746d44a11ec8880c54800c8c",
        ),
        (
            "[2]",
            "c498677605e74adf2f325fd5f2e753f5c3c459a6329945c1ea98f962525028f0",
        ),
        (
            "[3]",
            "5b7f5fb4163c86bcdc8fbd1bcd92ada24dc16085030e798cd8e41a5c0d78f118",
        ),
        (
            "[4]",
            "df6631686c7bb1dc3d7b6deba280f20b6a1ff4f459cc2b2454369dba7d5215e6",
        ),
        (
            "[1,2]",
            "84870a0c9e3d5124d63134f41082be1604a0775e70111e131d5037da7bae0890",
        ),
        (
            "[2,1]",
            "84870a0c9e3d5124d63134f41082be1604a0775e70111e131d5037da7bae0890",
        ),
        (
            "[1,1,2]",
            "a3062a848147a4449e996331de3b24e4294b3b4b6ac4cb6c25b1beb65f0f2054",
        ),
        (
            &serde_json::to_string(&vec![1; 4097])?,
            "4e07840c74151c6f575f48ff7af2a51e8781fe18f30930fc901d0a4be94656d9",
        ),
    ] {
        let actual: String = db.query_row(
            "SELECT _tq_state_digest(h ORDER BY h) FROM
                (SELECT _tq_state_row('ITII',n.ID,n.NOTE,n.REV,n._batch_id) h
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
    let rs = "0e85d1b77a8b7d8b25cc6a10282fc0e83d3dd4e1fcdbb702ff97e53d124b35ba";
    for (ids, expected) in [
        (
            "[1]",
            "8f11689d1f3e606636d9c68f009cbf3754272e113d0672badd47a719bb68d3cd",
        ),
        (
            "[3]",
            "30a4ca91edb19eb36f1356a4f92c7e5ff0bee0f98e6689b29632de3f38c9e7f4",
        ),
        ("[1,2]", rs),
        ("[2,1]", rs),
        (
            "[1,1,2]",
            "e1133933eb3cbf4fdc9790fd078d934255df0099a606cbc256d5b80d09b389f2",
        ),
        (
            &serde_json::to_string(&vec![1; 4096])?,
            "4cc88d1b5cb24c14c44df3e75b102c3a478b5ed23b2e6bb8955be68d65b825e1",
        ),
        (
            &serde_json::to_string(&vec![1; 4097])?,
            "097baa5171ca214128502ad64b851c386086269fb9316924f69a2dd4458ac482",
        ),
    ] {
        let actual: String = db.query_row(
            "WITH deleted(idx,id,rev,_batch_id) AS (VALUES(1,17,20,2),(2,19,21,2),(3,17,21,2))
             SELECT _tq_state_digest(h ORDER BY h) FROM
               (SELECT _tq_state_row('III',d.id,d.rev,d._batch_id) h
                  FROM json_each(?) e JOIN deleted d ON d.idx=e.value)",
            [ids],
            |r| r.get(0),
        )?;
        assert_eq!(actual, expected);
    }
    Ok(())
}

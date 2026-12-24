use super::*;

#[test]
fn an_empty_batch_and_an_undeclared_document_key_are_accepted() -> Result<()> {
    let (f, plan) = fixture()?;
    let db = f.source()?;
    db.execute_batch(
        "UPDATE EVENTS SET params=json_set(params,'$.comment',9);
         INSERT INTO _TQ_DRAFTS VALUES('raw.EVENTS',2,0,2,0);",
    )?;
    let receipt = f.execute(bound(&f, plan)?)?;
    assert_eq!(receipt.positions[0].version, 2);
    assert_eq!(receipt.counters.inserted, 1);
    assert_eq!(
        f.current()?
            .query_row("SELECT V FROM T", [], |r| r.get::<_, i64>(0))?,
        42
    );
    let batches: Vec<(i64, i64)> = db
        .prepare("SELECT batch_id,rows FROM BATCHES ORDER BY 1")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(batches, [(1, 1), (2, 0)]);
    Ok(())
}

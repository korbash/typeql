//! Reconstruct the prior input directly from published raw rows, then replay
//! each candidate query. The full comparisons below do not use the adapter's log.
use super::fixture::{rows, Case, Run};
use rusqlite::Connection;
use typeql_protocol::refresh::{Address, JobRole, Stage};

pub(super) fn stage(c: &Case, run: &Run) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute("ATTACH ?1 AS raw", [c.raw.path().unwrap()])
        .unwrap();
    db.execute("ATTACH ?1 AS dwh", [c.dwh.path().unwrap()])
        .unwrap();
    let previous = run
        .plan
        .request
        .discovery
        .as_ref()
        .unwrap()
        .previous
        .as_ref()
        .unwrap();
    let cut = previous
        .ancestors
        .iter()
        .find(|p| p.address.database == "raw" && p.address.table == "DEALS")
        .unwrap()
        .version;
    let deals = Address {
        database: "dwh".into(),
        table: "DEALS".into(),
    };
    let before = Stage::Before(&deals).name();
    let changed = Stage::Changed(&deals).name();
    // The buyers fixture keeps USERS fixed across the observed interval.
    let users = Address {
        database: "dwh".into(),
        table: "USERS".into(),
    };
    assert_eq!(
        previous.positions.iter().find(|p| p.address == users),
        run.receipt.positions.iter().find(|p| p.address == users)
    );
    let buyers = Stage::Before(&users).name();
    let changed_buyers = Stage::Changed(&users).name();
    let old = Stage::Old.name();
    db.execute_batch(&format!(
        "CREATE TEMP TABLE {buyers} AS SELECT ID FROM dwh.USERS;
         CREATE TEMP TABLE {changed_buyers} (ID INTEGER);
         CREATE TEMP TABLE {before} AS
            WITH ranked AS (
                SELECT d.*, ROW_NUMBER() OVER (
                    PARTITION BY ID ORDER BY _batch_id DESC, _seq DESC) AS priority
                FROM raw.DEALS d JOIN raw.BATCHES b ON b.batch_id=d._batch_id
                WHERE b.source='raw.DEALS' AND b.batch_id <= {cut} AND b.batch_id >= (
                    SELECT MAX(batch_id) FROM raw.BATCHES WHERE source='raw.DEALS'
                    AND kind='snapshot' AND batch_id <= {cut}))
            SELECT ID,BUYER_ID,AMOUNT,STATUS FROM ranked WHERE priority=1 AND _op='update';
         CREATE TEMP TABLE {changed} AS
            SELECT ID FROM (SELECT * FROM {before}
                EXCEPT SELECT ID,BUYER_ID,AMOUNT,STATUS FROM dwh.DEALS)
            UNION
            SELECT ID FROM (SELECT ID,BUYER_ID,AMOUNT,STATUS FROM dwh.DEALS
                EXCEPT SELECT * FROM {before});
         CREATE TEMP TABLE {old} AS
            SELECT BUYER_ID,SUM(AMOUNT) AS TOTAL,COUNT(*) AS DEALS FROM {before}
            WHERE STATUS='paid' AND BUYER_ID IS NOT NULL GROUP BY BUYER_ID;"
    ))
    .unwrap();
    for job in &run.plan.jobs {
        if let JobRole::Candidates { slot } = &job.role {
            let name = Stage::Candidates(slot.as_deref()).name();
            db.execute(&format!("CREATE TEMP TABLE {name} AS {}", job.sql), [])
                .unwrap();
        }
    }
    db
}

/// Missing rows differ from present rows with a null measure. EXCEPT in both
/// directions also catches group moves even if the group count stays constant.
pub(super) fn verify(c: &Case, run: &Run, exact: Option<(&[i64], &[i64])>) {
    let db = stage(c, run);
    let old = Stage::Old.name();
    db.execute_batch(
        "CREATE TEMP TABLE expected AS
            SELECT BUYER_ID,SUM(AMOUNT) AS TOTAL,COUNT(*) AS DEALS FROM dwh.DEALS
            WHERE STATUS='paid' AND BUYER_ID IS NOT NULL GROUP BY BUYER_ID;",
    )
    .unwrap();
    for slot in [None, Some("DEALS"), Some("TOTAL")] {
        let name = Stage::Candidates(slot).name();
        let columns = slot.map_or_else(|| "BUYER_ID".into(), |s| format!("BUYER_ID,{s}"));
        let missing = rows(&db, &format!(
            "WITH different AS (
                 SELECT BUYER_ID FROM (SELECT {columns} FROM expected EXCEPT SELECT {columns} FROM {old})
                 UNION
                 SELECT BUYER_ID FROM (SELECT {columns} FROM {old} EXCEPT SELECT {columns} FROM expected))
             SELECT BUYER_ID FROM different EXCEPT SELECT BUYER_ID FROM {name}"
        ));
        assert!(missing.is_empty(), "{slot:?} omitted {missing:?}");
        let mut stmt = db
            .prepare(&format!("SELECT BUYER_ID FROM {name} ORDER BY 1"))
            .unwrap();
        let keys = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(keys.len() as u64, run.candidates(slot));
        assert!(
            keys.windows(2).all(|pair| pair[0] < pair[1]),
            "{slot:?}: {keys:?}"
        );
        if let Some((membership, total)) = exact {
            assert_eq!(
                keys,
                if slot == Some("TOTAL") {
                    total
                } else {
                    membership
                }
            );
        }
    }
}

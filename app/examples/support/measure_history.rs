//! Revision deliveries for measure_refresh --history. Only AMOUNT changes.
//! The input registry, hashes and schema are shared with the CLI acceptance test.
use super::{
    history, journal, replay, summary, verify_aggregates, Case, Project, Result, DEALS, GROUPS,
};
use rusqlite::{params, Connection};
use serde_json::json;
use std::fs;

fn batch(db: &mut Connection, case: Case, batch: i64) -> Result<()> {
    let tx = db.transaction()?;
    if batch == 1 {
        let mut user = tx.prepare("INSERT INTO USERS_V1 VALUES(1, ?, 10, ?)")?;
        for id in 1..=GROUPS {
            user.execute(params![id, format!("buyer-{id}")])?;
        }
    }
    let snapshot = batch == 1 || case == Case::Snapshot;
    let rows = if snapshot { DEALS } else { case.changed() };
    {
        let mut deal = tx.prepare("INSERT INTO DEALS_V1 VALUES(?, ?, ?, ?, ?, 'paid')")?;
        for id in 1..=rows {
            let changed = i64::from(batch == 2 && id <= case.changed());
            deal.execute([
                batch,
                id,
                10 + 10 * changed,
                case.buyer(id),
                id % 101 + changed,
            ])?;
        }
    }
    // Freeze all raw rows before publishing each complete manifest in its
    // own transaction. The registry is the visibility boundary.
    tx.commit()?;
    if batch == 1 {
        history::manifest(db, "USERS", 1, "snapshot", false, &[0, 1]);
    }
    if snapshot {
        history::manifest(db, "DEALS", batch, "snapshot", false, &[0, 1, 2]);
    } else {
        history::manifest(db, "DEALS", batch, "delta", false, &[1]);
    }
    Ok(())
}

// The oracle only uses the deterministic generator parameters. Read in key
// order so duplicates, missing rows and unexpected extra rows are observable.
fn verify(db: &Connection, case: Case, generation: &str) -> Result<()> {
    let mut states = db.prepare(
        "SELECT id, revision, VERSION, GENERATION, BATCH_ID, BUYER_ID, AMOUNT, STATUS
         FROM DEAL_HISTORY ORDER BY id, revision",
    )?;
    let mut current =
        db.prepare("SELECT ID, VERSION, BUYER_ID, AMOUNT, STATUS FROM DEALS ORDER BY ID")?;
    let mut groups =
        db.prepare("SELECT BUYER_ID, TOTAL, DEALS FROM BUYER_TOTALS ORDER BY BUYER_ID")?;
    let mut states = states.query([])?;
    let mut current = current.query([])?;
    let mut groups = groups.query([])?;
    let mut expected = vec![(0, 0); GROUPS as usize];
    for id in 1..=DEALS {
        let buyer = case.buyer(id);
        let latest = 1 + i64::from(id <= case.changed());
        for batch in 1..=latest {
            let row = states.next()?.ok_or("missing DEAL_HISTORY row")?;
            assert_eq!(
                (
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get_ref(3)?.as_str()?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, f64>(6)?,
                    row.get_ref(7)?.as_str()?
                ),
                (
                    id,
                    10 * batch,
                    1,
                    generation,
                    batch,
                    buyer,
                    (id % 101 + batch - 1) as f64,
                    "paid"
                ),
                "{case:?} DEAL_HISTORY id={id} batch={batch}"
            );
        }
        let amount = id % 101 + latest - 1;
        let row = current.next()?.ok_or("missing DEALS row")?;
        assert_eq!(
            (
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, f64>(3)?,
                row.get_ref(4)?.as_str()?
            ),
            (id, 1, buyer, amount as f64, "paid"),
            "{case:?} DEALS id={id}"
        );
        let group = &mut expected[(buyer - 1) as usize];
        group.0 += amount;
        group.1 += 1;
    }
    for (index, (total, count)) in expected.into_iter().enumerate() {
        let row = groups.next()?.ok_or("missing BUYER_TOTALS row")?;
        assert_eq!(
            (
                row.get::<_, i64>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, i64>(2)?
            ),
            (index as i64 + 1, total as f64, count),
            "{case:?} BUYER_TOTALS"
        );
    }
    assert!(states.next()?.is_none() && current.next()?.is_none() && groups.next()?.is_none());
    Ok(())
}

pub(super) fn measure(project: &Project, case: Case, run: usize) -> Result<()> {
    let dir = project.root.join(format!("{case:?}-{run}"));
    fs::create_dir(&dir)?;
    let raw = dir.join("raw.db");
    let base = dir.join("initial.db");
    {
        let mut db = Connection::open(&raw)?;
        history::schema(&db);
        batch(&mut db, case, 1)?;
    }
    for target in [
        "dwh.USER_HISTORY",
        "dwh.DEAL_HISTORY",
        "dwh.DEALS",
        "dwh.BUYER_TOTALS",
    ] {
        project.apply(&raw, &base, target, false)?;
    }
    let (history_before, current_before, totals_before) = {
        let db = Connection::open(&base)?;
        (
            journal(&db, "DEAL_HISTORY")?,
            journal(&db, "DEALS")?,
            journal(&db, "BUYER_TOTALS")?,
        )
    };
    batch(&mut Connection::open(&raw)?, case, 2)?;
    let received = project.apply(&raw, &base, "dwh.DEAL_HISTORY", false)?;
    let source = summary(
        &Connection::open(&base)?,
        "DEAL_HISTORY",
        history_before,
        &received,
    )?;
    assert_eq!(
        source["counters"]["operations"],
        if case == Case::Snapshot {
            DEALS
        } else {
            case.changed()
        }
    );
    assert_eq!(source["journal_rows"], case.changed());
    assert_eq!(source["counters"]["inserted"], case.changed());
    assert_eq!(source["counters"]["rows_after"], DEALS + case.changed());
    let generation = received["receipt"]["positions"]
        .as_array()
        .ok_or("missing positions")?
        .iter()
        .find(|p| p["address"]["database"] == "raw" && p["address"]["table"] == "DEALS")
        .and_then(|p| p["generation"].as_str())
        .ok_or("missing raw.DEALS generation")?;

    for full in [run % 2 == 0, run % 2 != 0] {
        let managed = dir.join(if full { "full.db" } else { "incremental.db" });
        fs::copy(&base, &managed)?;
        let deals = project.apply(&raw, &managed, "dwh.DEALS", full)?;
        let mut current = summary(
            &Connection::open(&managed)?,
            "DEALS",
            current_before,
            &deals,
        )?;
        assert_eq!(current["journal_rows"], case.changed());
        assert_eq!(current["counters"]["updated"], case.changed());
        assert_eq!(current["counters"]["rows_after"], DEALS);
        assert_eq!(current["action"], if full { "full" } else { "incremental" });
        replay::observe_history(&base, &base, &deals["plan"], &mut current)?;

        // Preserve the upper input and the lower target cut for untimed replay.
        let prior = dir.join("before_totals.db");
        fs::copy(&managed, &prior)?;
        let output = project.apply(&raw, &managed, "dwh.BUYER_TOTALS", full)?;
        let db = Connection::open(&managed)?;
        let mut target = summary(&db, "BUYER_TOTALS", totals_before, &output)?;
        replay::observe_history(&base, &prior, &output["plan"], &mut target)?;
        verify(&db, case, generation)?;
        verify_aggregates(case, full, &mut target)?;
        println!(
            "{}",
            json!({
                "case":format!("{case:?}"), "run":run,
                "compiler":output["plan"]["compiler"], "sqlite":rusqlite::version(),
                "deals":DEALS, "groups":GROUPS, "source":source, "current":current, "target":target,
            })
        );
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn deliveries_keep_first_batches_and_only_changed_revisions() -> Result<()> {
    let model = super::refresh::model_from("```lua history\n");
    assert!(model.contains("dwh.DEAL_HISTORY") && model.contains("dwh.BUYER_TOTALS"));
    for case in super::CASES {
        let mut db = Connection::open_in_memory()?;
        history::schema(&db);
        batch(&mut db, case, 1)?;
        batch(&mut db, case, 2)?;
        let (parts, rows, hashed): (i64, i64, bool) = db.query_row(
            "SELECT count(*),sum(rows), min(length(content_hash)=64)
               FROM BATCHES WHERE source='raw.DEALS' AND batch_id=2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert!(hashed);
        assert_eq!(
            (parts, rows),
            if case == Case::Snapshot {
                (3, DEALS)
            } else {
                (1, case.changed())
            }
        );
        // V1 is the only non-empty branch here. Use the actual raw rows to
        // cross-check the Rust oracle, without running the SDK or its adapter.
        db.execute_batch(
            "CREATE TEMP TABLE DEAL_HISTORY AS
               SELECT id, revision, 1 AS VERSION, 'test' AS GENERATION,
                      min(_batch_id) AS BATCH_ID, BUYER_ID, AMOUNT, STATUS
                 FROM DEALS_V1 GROUP BY id, revision, BUYER_ID, AMOUNT, STATUS;
             CREATE TEMP TABLE DEALS AS
               SELECT h.* FROM DEAL_HISTORY h
                 JOIN (SELECT id, max(revision) AS revision FROM DEAL_HISTORY GROUP BY id)
                 USING (id, revision);
             CREATE TEMP TABLE BUYER_TOTALS AS
               SELECT BUYER_ID, sum(AMOUNT) AS TOTAL, count(*) AS DEALS
                 FROM DEALS WHERE STATUS='paid' GROUP BY BUYER_ID;",
        )?;
        verify(&db, case, "test")?;
    }
    Ok(())
}

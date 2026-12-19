//! Immutable reports are the audit trail and transactional outbox.
use super::{Journal, PullRequests, Report, Result};
use rusqlite::{params, OptionalExtension, Transaction};

pub(super) struct Item {
    ticket: i64,
    event: i64,
    pub report: Report,
}

fn db(e: rusqlite::Error) -> String {
    format!("deploy queue: {e}")
}

fn init(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS tq_deploy_queue(
            ticket INTEGER PRIMARY KEY, number INTEGER NOT NULL,
            latest INTEGER, done INTEGER NOT NULL DEFAULT 0);
         CREATE UNIQUE INDEX IF NOT EXISTS tq_deploy_pending
            ON tq_deploy_queue(number) WHERE done=0;
         CREATE TABLE IF NOT EXISTS tq_deploy_reports(
            event INTEGER PRIMARY KEY, ticket INTEGER NOT NULL,
            report TEXT NOT NULL, delivered INTEGER NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS tq_deploy_outbox
            ON tq_deploy_reports(event) WHERE delivered=0;",
    )
    .map_err(db)
}

pub(super) fn enqueue(journal: &Journal, number: u64) -> Result<i64> {
    enqueue_report(journal, Report::queued(number))
}

pub(super) fn enqueue_report(journal: &Journal, report: Report) -> Result<i64> {
    let id = i64::try_from(report.number).map_err(|_| "deploy: invalid PR number")?;
    journal.transaction(|tx| {
        init(tx)?;
        if report.stage.is_some() && first(tx)?.is_some() {
            return Err("deploy: another release already queued".into());
        }
        let n = tx
            .execute(
                "INSERT INTO tq_deploy_queue(number) VALUES(?) ON CONFLICT DO NOTHING",
                [id],
            )
            .map_err(db)?;
        if n == 0 {
            return tx
                .query_row(
                    "SELECT ticket FROM tq_deploy_queue WHERE number=? AND done=0",
                    [id],
                    |r| r.get(0),
                )
                .map_err(db);
        }
        let ticket = tx.last_insert_rowid();
        insert(tx, ticket, &report)?;
        Ok(ticket)
    })
}

fn insert(tx: &Transaction<'_>, ticket: i64, report: &Report) -> Result<i64> {
    let json = serde_json::to_string(report).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO tq_deploy_reports(ticket, report) VALUES (?,?)",
        params![ticket, json],
    )
    .map_err(db)?;
    let event = tx.last_insert_rowid();
    tx.execute(
        "UPDATE tq_deploy_queue SET latest=?, done=? WHERE ticket=?",
        params![event, report.terminal(), ticket],
    )
    .map_err(db)?;
    Ok(event)
}

fn decode(text: String) -> Result<Report> {
    serde_json::from_str(&text).map_err(|_| "deploy: corrupted report".into())
}

pub(super) fn report(journal: &Journal, ticket: i64) -> Result<Report> {
    journal.transaction(|tx| {
        let json = tx.query_row("SELECT report FROM tq_deploy_reports WHERE event=(SELECT latest FROM tq_deploy_queue WHERE ticket=?)",[ticket],|r|r.get(0)).map_err(db)?;
        decode(json)
    })
}

fn first(tx: &Transaction<'_>) -> Result<Option<(i64, i64)>> {
    tx.query_row(
        "SELECT ticket, latest FROM tq_deploy_queue WHERE done=0 ORDER BY ticket LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(db)
}

// Old installations and fresh bootstraps may not have a deployment
// queue yet. Never create it on the reader or batch publication path.
pub(in crate::server) fn paused(tx: &Transaction<'_>) -> Result<bool> {
    let installed: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='tq_deploy_queue')",
            [],
            |row| row.get(0),
        )
        .map_err(db)?;
    if !installed {
        return Ok(false);
    }
    Ok(current(tx)?.is_some_and(|item| item.report.pauses_increments()))
}

pub(super) fn front(journal: &Journal) -> Result<Option<Item>> {
    journal.transaction(|tx| {
        init(tx)?;
        current(tx)
    })
}

fn current(tx: &Transaction<'_>) -> Result<Option<Item>> {
    let Some((ticket, event)) = first(tx)? else {
        return Ok(None);
    };
    let json = tx
        .query_row(
            "SELECT report FROM tq_deploy_reports WHERE event=? AND ticket=?",
            [event, ticket],
            |r| r.get(0),
        )
        .map_err(db)?;
    Ok(Some(Item {
        ticket,
        event,
        report: decode(json)?,
    }))
}

impl Item {
    pub fn require_front(&self, tx: &Transaction<'_>) -> Result<()> {
        if first(tx)? != Some((self.ticket, self.event)) {
            return Err("deploy: another worker already advanced this queue".into());
        }
        Ok(())
    }
    pub fn record(&mut self, journal: &Journal, report: &Report) -> Result<()> {
        self.record_with(journal, report, |_| Ok(()))
    }
    pub fn record_with(
        &mut self,
        journal: &Journal,
        report: &Report,
        update: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        self.event = journal.transaction(|tx| {
            self.require_front(tx)?;
            update(tx)?;
            insert(tx, self.ticket, report)
        })?;
        self.report = report.clone();
        Ok(())
    }
}

pub(super) fn deliver(journal: &Journal, repo: &impl PullRequests) -> Result<()> {
    loop {
        let Some((event,json))=journal.transaction(|tx|{
            init(tx)?;
            tx.query_row("SELECT event, report FROM tq_deploy_reports WHERE delivered=0 ORDER BY event LIMIT 1",[], |r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db)
        })? else {return Ok(())};
        repo.publish(event, &decode(json)?)?;
        journal.transaction(|tx| {
            tx.execute(
                "UPDATE tq_deploy_reports SET delivered=1 WHERE event=?",
                [event],
            )
            .map_err(db)?;
            Ok(())
        })?;
    }
}

//! Offline transfer from one standalone SQLite executor. Only the operator
//! can request a transfer, between initialization and the first main pin.
//! Never activate a reader or execute a refresh as part of this command.
use super::{
    pinned_generation, refresh_sqlite::Settings, writer::db, Build, Config, ConsumerRepository,
    Journal, Result,
};
use crate::{refresh::saved_plan, release};
use rusqlite::{params, Connection, OpenFlags, Transaction};
use std::path::Path;
use typeql_protocol::refresh::{
    Action, AdapterRequest, AdapterResponse, RecoveryRequest, RefreshPlan, RefreshReceipt,
    RefreshRequest, ReleaseRequest, ReleaseSnapshot,
};

pub(super) fn pending(tx: &Transaction<'_>) -> Result<bool> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='tq_server_adoption' COLLATE NOCASE)",
        [], |r| r.get(0),
    ).map_err(db)?;
    if !exists {
        return Ok(false);
    }
    let generation: Option<String> = tx
        .query_row(
            "SELECT release FROM tq_server_adoption WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if generation.is_some() && Journal::current(tx)?.or(Journal::pinned(tx)?).is_none() {
        return Err("server: imported generation lost its pin".into());
    }
    Ok(generation.is_none())
}

/// Persist intent first. A failed transfer must never turn a later start,
/// --check or --open-first into an empty installation by accident.
pub(super) fn reserve(config: &Config) -> Result<Journal> {
    let journal = Journal::open(config)?;
    journal.transaction(|tx| {
        let used: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tq_server_generation)
                OR EXISTS(SELECT 1 FROM tq_server_operations)
                OR EXISTS(SELECT 1 FROM tq_server_reserved)",
                [],
                |r| r.get(0),
            )
            .map_err(db)?;
        if used || Journal::pinned(tx)?.is_some() || release::active(tx)?.is_some() {
            return Err(
                "server: adoption requires an unused --init journal, inspect --status".into(),
            );
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS tq_server_adoption(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), release TEXT
             ) STRICT;
             INSERT INTO tq_server_adoption VALUES(1,NULL) ON CONFLICT DO NOTHING;",
        )
        .map_err(db)?;
        if !pending(tx)? {
            return Err("server: adoption already completed".into());
        }
        Ok(())
    })?;
    Ok(journal)
}

pub fn adopt(config: &Config, source: &Path) -> Result<()> {
    let journal = reserve(config)?;
    let build = config.repository.main()?;
    let model = release::model(config, &build)?;
    let request = release::request(config, &model, None)?;
    let settings = Settings::server(source, &config.scope)?;
    transfer(&journal, config, &settings, &build, &request, |snapshot| {
        let pinned = release::model(config, &build)?;
        if release::request(config, &pinned, Some(snapshot.clone()))? != request {
            return Err("server: saved contract changed during transfer".into());
        }
        let mut inputs = Vec::new();
        for head in &snapshot.heads {
            if head.definition.input.is_some() {
                inputs.push(saved_plan(
                    &pinned,
                    &RefreshRequest {
                        target: head.definition.target.clone(),
                        scope: Some(config.scope.clone()),
                        dialect: "sqlite".into(),
                        full: false,
                        reset: false,
                        discovery: None,
                    },
                    false,
                )?);
            }
        }
        Ok(inputs)
    })
}

fn lock(path: &Path) -> Result<Connection> {
    if !path.is_absolute() || !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("server: adoption requires existing regular SQLite files".into());
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(db)?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; BEGIN IMMEDIATE;")
        .map_err(db)?;
    let valid: bool = conn
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE
            lower(name) GLOB '_tq_server_*' OR lower(name) GLOB 'tq_server_*'
            OR lower(name) IN ('_tq_published','_tq_pending_schema'))",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if !valid {
        return Err("server: refusing to adopt another installation's SQLite file".into());
    }
    Ok(conn)
}

fn inspect(settings: &Settings, request: &ReleaseRequest) -> Result<ReleaseSnapshot> {
    match settings
        .run(AdapterRequest::InspectRelease(request.clone()))
        .map_err(|e| e.to_string())?
    {
        AdapterResponse::Release(snapshot) => Ok(snapshot),
        _ => Err("server: incomplete managed snapshot during transfer".into()),
    }
}

// InspectRelease checks every head, the actual typed rows and keys, physical
// layouts, first observations and reachable publications. Also check archived
// runs outside the current slice, including superseded Verify receipts.
fn archive(conn: &Connection, request: &ReleaseRequest) -> Result<()> {
    let intact: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(db)?;
    let unsafe_schema: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger'
            OR lower(name) GLOB '_tq_server_*' OR lower(name) GLOB 'tq_server_*'
            OR (type='view' AND lower(name) GLOB '_tq_*'))",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    if intact != "ok" || unsafe_schema {
        return Err("server: damaged or unsupported managed SQLite schema".into());
    }
    let mut runs = conn
        .prepare("SELECT plan_id,plan,receipt FROM _tq_runs")
        .map_err(db)?;
    let mut rows = runs.query([]).map_err(db)?;
    let mut publications = 0u64;
    let mut batches = 0u64;
    while let Some(row) = rows.next().map_err(db)? {
        let id: String = row.get(0).map_err(db)?;
        let plan: RefreshPlan = serde_json::from_str(&row.get::<_, String>(1).map_err(db)?)
            .map_err(|_| "server: unreadable archived plan")?;
        let encoded: String = row.get(2).map_err(db)?;
        let receipt: RefreshReceipt =
            serde_json::from_str(&encoded).map_err(|_| "server: unreadable archived receipt")?;
        let target = &receipt.definition.target;
        if request.targets.get(target) != Some(&receipt.definition.address) {
            return Err("server: archive contains a target outside the pinned contract".into());
        }
        RecoveryRequest {
            version: plan.version,
            plan_id: id,
            target: target.clone(),
            scope: request.scope.clone(),
            dialect: request.dialect.clone(),
        }
        .accept(&plan, &receipt)?;
        let cut = plan
            .request
            .discovery
            .as_ref()
            .ok_or("server: missing archived input cut")?;
        if let Some(prior) = &cut.previous {
            let previous: String = conn
                .query_row(
                    "SELECT receipt FROM _tq_runs WHERE plan_id=?",
                    [&prior.plan_id],
                    |r| r.get(0),
                )
                .map_err(db)?;
            if serde_json::from_str::<RefreshReceipt>(&previous)
                .ok()
                .as_ref()
                != Some(prior)
            {
                return Err("server: broken archived receipt chain".into());
            }
        }
        if plan.action == Action::Verify {
            continue;
        }
        let p = &receipt.publication;
        conn.query_row(
            "SELECT 1 FROM _tq_publications WHERE target=? AND generation=? AND version=? AND receipt=?",
            params![target, p.generation, p.version, encoded], |_| Ok(()),
        ).map_err(|_| "server: missing archived publication")?;
        publications += 1;
        for interval in &cut.intervals {
            for batch in &interval.batches {
                let saved: String = conn.query_row(
                    "SELECT batch FROM _tq_batches WHERE target=? AND generation=? AND batch_id=?",
                    params![target, interval.to.generation, batch.batch_id], |r| r.get(0),
                ).map_err(db)?;
                if serde_json::from_str::<typeql_protocol::refresh::Batch>(&saved)
                    .ok()
                    .as_ref()
                    != Some(batch)
                {
                    return Err("server: altered batch archive".into());
                }
                batches += 1;
            }
        }
    }
    let complete: bool = conn
        .query_row(
            "SELECT (SELECT count(*) FROM _tq_heads)=?
            AND (SELECT count(*) FROM _tq_publications)=?
            AND (SELECT count(*) FROM _tq_batches)=?",
            params![request.targets.len(), publications, batches],
            |r| r.get(0),
        )
        .map_err(db)?;
    if !complete || publications == 0 {
        return Err("server: incomplete or unrelated managed archive".into());
    }
    Ok(())
}

/// Exercise the normal reservation and transfer with a fixture's pinned
/// plan, without exposing either internal step outside the server.
#[cfg(test)]
pub(crate) fn transfer_fixture(
    config: &Config,
    source: &Settings,
    build: &Build,
    request: &ReleaseRequest,
    plans: impl FnOnce(&ReleaseSnapshot) -> Result<Vec<RefreshPlan>>,
) -> Result<()> {
    let journal = reserve(config)?;
    transfer(&journal, config, source, build, request, plans)
}

pub(super) fn transfer(
    journal: &Journal,
    config: &Config,
    source: &Settings,
    build: &Build,
    request: &ReleaseRequest,
    plans: impl FnOnce(&ReleaseSnapshot) -> Result<Vec<RefreshPlan>>,
) -> Result<()> {
    if source.scope != config.scope
        || request.scope != config.scope
        || request.build != build.build_id
        || config.read_scope.is_none()
    {
        return Err("server: transfer requires matching writer scope and a separate reader".into());
    }
    let _managed = lock(&source.path)?;
    let _raw = lock(
        source
            .raw
            .as_deref()
            .ok_or("server: missing raw SQLite file")?,
    )?;
    let original = inspect(source, request)?;
    let plans = plans(&original)?;
    if plans.is_empty() {
        return Err("server: no accepted inputs to transfer".into());
    }
    let mut inputs = original
        .heads
        .iter()
        .filter(|h| h.definition.input.is_some());
    for plan in plans {
        let head = inputs.next().ok_or("server: unexpected input")?;
        if head.definition != plan.definition {
            return Err("server: transfer requires the original input contract".into());
        }
        let AdapterResponse::Discovered(cut) = source
            .run(AdapterRequest::Discover(plan))
            .map_err(|e| e.to_string())?
        else {
            return Err("server: cannot verify transferred supplier".into());
        };
        // The release audit checks the retained archive. Refuse a source that advanced since that audit.
        if cut.previous.as_ref() != Some(head)
            || !cut.intervals.iter().map(|i| &i.to).eq(&head.positions)
        {
            return Err("server: drain the previous supplier before adoption".into());
        }
    }
    if inputs.next().is_some() {
        return Err("server: missing input plan".into());
    }
    source.history_inputs(&original)?;
    journal.pin_initial(
        build,
        |tx| {
            if config.repository.main()? != *build {
                return Err("stale: main changed during transfer".into());
            }
            let count = tx
                .execute(
                    "UPDATE tq_server_adoption SET release=? WHERE singleton=1 AND release IS NULL",
                    [pinned_generation(tx)?],
                )
                .map_err(db)?;
            if count != 1 {
                return Err("server: lost SQLite transfer reservation".into());
            }
            Ok(())
        },
        true,
        |destination| {
            let copied = release::copy_generation(&source.path, destination)?;
            copied
                .execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;")
                .map_err(db)?;
            archive(&copied, request)?;
            let mut candidate = source.clone();
            candidate.path = destination.into();
            if inspect(&candidate, request)? != original {
                return Err("server: copied snapshot differs from the original".into());
            }
            Ok(copied)
        },
    )
}

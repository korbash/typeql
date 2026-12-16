//! In-process consumer for a full, owner-generated data-test manifest.
//! Each SQL API call can use a new session. All readers and writers share
//! _TQ_LOCK, and the scheduler also re-inspects the release on both sides.
use super::{check_addresses, db::Db, inputs, Result as DbResult};
use std::collections::BTreeMap;
use typeql_core::statistics::{CompletedRun, HistoryInput, StatisticsManifest, FORMAT_VERSION};
use typeql_protocol::refresh::{fingerprint, Address, Batch, ReleaseRequest, ReleaseSnapshot};

mod history;
mod jobs;
#[cfg(test)]
mod tests;

type Archives = BTreeMap<Address, BTreeMap<u64, Batch>>;

pub(crate) fn history_inputs(
    snapshot: &ReleaseSnapshot,
    expected_rev: u64,
    runs_schema: Option<&str>,
    request: &ReleaseRequest,
) -> Result<Vec<HistoryInput>, String> {
    let db = Db::open_for_generation(&snapshot.scope, runs_schema)
        .map_err(|_| "data tests: cannot open Snowflake scope")?;
    pinned(&db, request, snapshot, expected_rev, |archives, _| {
        history::read(&db, snapshot, archives)
    })
    .map_err(|_| "data tests: cannot verify Snowflake delivery prefix on this cut".into())
}

pub(crate) fn execute(
    manifest: &StatisticsManifest,
    expected_rev: u64,
    snapshot: &ReleaseSnapshot,
    runs_schema: Option<&str>,
    request: &ReleaseRequest,
) -> Result<CompletedRun, String> {
    validate(manifest, snapshot)?;
    let db = Db::open_for_generation(&snapshot.scope, runs_schema)
        .map_err(|_| "data tests: cannot open Snowflake scope")?;
    pinned(&db, request, snapshot, expected_rev, |_, now| {
        jobs::run(&db, manifest, now)
    })
    .map_err(|_| "data tests: unable to verify Snowflake release on this cut".into())
}

fn validate(manifest: &StatisticsManifest, snapshot: &ReleaseSnapshot) -> Result<(), String> {
    if manifest.version != FORMAT_VERSION
        || manifest.compiler != typeql_core::ENGINE_HASH
        || manifest.model.trim().is_empty()
        || manifest.dialect != "snowflake"
        || manifest.scope != snapshot.scope
        || manifest.slice.as_ref() != Some(&fingerprint(snapshot))
    {
        return Err("data tests: mismatched Snowflake manifest".into());
    }
    Ok(())
}

fn pinned<T>(
    db: &Db,
    request: &ReleaseRequest,
    snapshot: &ReleaseSnapshot,
    expected_rev: u64,
    operation: impl FnOnce(Archives, u64) -> DbResult<T>,
) -> DbResult<T> {
    if !db.coordinated
        || request.dialect != "snowflake"
        || request.compiler != typeql_core::ENGINE_HASH
        || request.scope != db.scope
    {
        return Err("data tests: invalid or uncoordinated Snowflake release".into());
    }
    request.accept(snapshot)?;
    check_addresses(db, request.targets.values().chain(&request.ordinary))?;
    let (rev, now) = db.revision()?;
    if rev != expected_rev {
        return Err("data tests: stale Snowflake revision".into());
    }
    let archives = inputs::verification_archives(db, request, snapshot)?;
    let result = operation(archives, now / 1000);
    // Re-reading the archive verifies the original dialect, role, heads
    // and database/schema pin. Reject the entire answer if any writer
    // advanced the revision, including a change only to ordinary inputs.
    inputs::verification_archives(db, request, snapshot)?;
    db.context()?;
    db.verify_revision(expected_rev)?;
    result
}

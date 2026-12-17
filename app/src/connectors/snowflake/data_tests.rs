//! In-process consumer for a full, owner-generated data-test manifest.
//! Verify both the administrative journal and the input positions around each check.
use super::{check_addresses, db::Db, inputs, Result as DbResult};
use inputs::Archives;
use typeql_core::statistics::{CompletedRun, HistoryInput, StatisticsManifest, FORMAT_VERSION};
use typeql_protocol::refresh::{fingerprint, ReleaseRequest, ReleaseSnapshot};

mod history;
mod jobs;
#[cfg(test)]
mod tests;

/// A lagging but valid release is missing evidence, not a failed SQL check.
pub(crate) fn check_current(
    snapshot: &ReleaseSnapshot,
    request: &ReleaseRequest,
    runs_schema: Option<&str>,
    expected_rev: u64,
) -> Result<bool, String> {
    let db = Db::open_for_generation(&snapshot.scope, runs_schema)
        .map_err(|_| "data tests: cannot open Snowflake scope")?;
    pinned(&db, request, snapshot, expected_rev, |_, _| Ok(()))
        .map(|result| result.is_some())
        .map_err(|_| "data tests: cannot verify Snowflake input positions".into())
}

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
    .map_err(|_| "data tests: cannot verify Snowflake delivery prefix on this cut")?
    .ok_or_else(|| "data tests: missing common Snowflake input cut".into())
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
    .map_err(|_| "data tests: unable to verify Snowflake release on this cut")?
    .ok_or_else(|| "data tests: missing common Snowflake input cut".into())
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
) -> DbResult<Option<T>> {
    if !db.coordinated
        || request.dialect != "snowflake"
        || request.compiler != typeql_core::ENGINE_HASH
        || request.scope != db.scope
    {
        return Err("data tests: invalid or uncoordinated Snowflake release".into());
    }
    request.accept(snapshot)?;
    check_addresses(
        db,
        request.targets.values().chain(&request.ordinary).chain(
            snapshot
                .heads
                .iter()
                .flat_map(|h| h.positions.iter().chain(&h.ancestors).map(|p| &p.address)),
        ),
    )?;
    let check_journal = || -> DbResult<()> {
        if db.query("SELECT PARSE_JSON(BODY):revision FROM _TQ_SERVER LIMIT 2")?
            != [vec![Some(expected_rev.to_string())]]
        {
            return Err("data tests: changed server journal".into());
        }
        Ok(())
    };
    check_journal()?;
    let now = db.now_ms()?;
    let archives = inputs::verification_archives(db, request, snapshot)?;
    let current = archives.is_some();
    let result = archives.map(|a| operation(a, now / 1000)).transpose();
    // Re-reading the archive verifies the original dialect, role, heads
    // and database/schema pin.
    if inputs::verification_archives(db, request, snapshot)?.is_some() != current {
        return Err("data tests: changed Snowflake input positions".into());
    }
    db.context()?;
    check_journal()?;
    result
}

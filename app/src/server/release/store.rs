//! One journal transaction updates the writer, generation and reader pointer.
//! Candidates have no row in the reader-visible release table.
use super::*;
use rusqlite::{params, OptionalExtension};

fn json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(error)
}

fn decode<T: serde::de::DeserializeOwned>(value: &str) -> Result<T> {
    serde_json::from_str(value).map_err(|_| "release: invalid saved record".into())
}

pub(super) fn schema(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS tq_server_candidates(
             release TEXT PRIMARY KEY, candidate TEXT NOT NULL, verified TEXT, attempt INTEGER NOT NULL DEFAULT 0
         ) STRICT;
         CREATE TABLE IF NOT EXISTS tq_server_releases(
             release TEXT PRIMARY KEY REFERENCES tq_server_candidates(release),
             scope TEXT NOT NULL, profile TEXT NOT NULL,
             manifest TEXT NOT NULL, evidence TEXT NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS tq_server_active(
             singleton INTEGER PRIMARY KEY CHECK(singleton=1),
             release TEXT NOT NULL REFERENCES tq_server_releases(release)
         ) STRICT;",
    )
    .map_err(error)
}

pub fn active(tx: &Transaction) -> Result<Option<Opened>> {
    schema(tx)?;
    let row = tx
        .query_row(
            "SELECT a.release, r.manifest, r.evidence
         FROM tq_server_active a LEFT JOIN tq_server_releases r USING(release)
         WHERE a.singleton=1",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()
        .map_err(error)?;
    let current = Journal::current(tx)?;
    match (current, row) {
        (None, None) => Ok(None),
        (Some(build), Some((release, manifest, evidence))) => {
            let opened: Opened = decode(&evidence)?;
            if opened.build != build
                || opened.manifest.release != release
                || opened.generation != pinned_generation(tx)?
                || opened.manifest != decode::<ReadManifest>(&manifest)?
                || opened.slice_id != fingerprint(&opened.snapshot)
            {
                return Err("release: inconsistent writer or active manifest".into());
            }
            crate::server::check_generation(tx, &opened.generation)?;
            Ok(Some(opened))
        }
        _ => Err("release: incomplete active release".into()),
    }
}

pub(super) fn record(tx: &Transaction, candidate: &Candidate) -> Result<()> {
    tx.execute(
        "INSERT INTO tq_server_candidates(release,candidate) VALUES(?1,?2)",
        params![candidate.release, json(candidate)?],
    )
    .map_err(error)?;
    Ok(())
}

pub(super) fn load(tx: &Transaction, id: &str) -> Result<Option<Candidate>> {
    let candidate = tx
        .query_row(
            "SELECT candidate FROM tq_server_candidates WHERE release=?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(error)?;
    candidate.as_deref().map(decode).transpose()
}

pub(super) fn verified(tx: &Transaction, id: &str) -> Result<Opened> {
    let value = tx
        .query_row(
            "SELECT verified FROM tq_server_candidates WHERE release=?1",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .map_err(error)?
        .ok_or("release: complete verification is required")?;
    decode(&value)
}

pub(super) fn begin_verification(tx: &Transaction, id: &str) -> Result<i64> {
    tx.query_row(
        "UPDATE tq_server_candidates SET verified=NULL,attempt=attempt+1 WHERE release=?1
        AND NOT EXISTS(SELECT 1 FROM tq_server_releases WHERE release=?1) RETURNING attempt",
        [id],
        |row| row.get(0),
    )
    .map_err(error)
}

pub(super) fn verification(
    tx: &Transaction,
    id: &str,
    attempt: i64,
    verified: &Opened,
) -> Result<()> {
    let count = tx
        .execute(
            "UPDATE tq_server_candidates SET verified=?3 WHERE release=?1 AND attempt=?2
        AND NOT EXISTS(SELECT 1 FROM tq_server_releases WHERE release=?1)",
            params![id, attempt, json(verified)?],
        )
        .map_err(error)?;
    if count != 1 {
        return Err("stale: cannot modify a superseded or published candidate".into());
    }
    Ok(())
}

// GitHub creates the final commit at merge time. Retain the checked
// generation and evidence. Only a closed, verified candidate can change.
pub(crate) fn confirm_merge(tx: &Transaction, id: &str, old: &Build, actual: &Build) -> Result<()> {
    let mut candidate = load(tx, id)?.ok_or("deploy: missing closed candidate")?;
    let mut opened = verified(tx, id)?;
    if candidate.build != *old
        || opened.build != *old
        || opened.manifest.commit != old.commit
        || candidate.expected.is_none()
        || opened.manifest.release != id
    {
        return Err("deploy: wrong candidate at commit confirmation".into());
    }
    candidate.build.commit.clone_from(&actual.commit);
    opened.build.commit.clone_from(&actual.commit);
    opened.manifest.commit.clone_from(&actual.commit);
    if candidate.build != *actual
        || tx
            .execute(
                "UPDATE tq_server_candidates SET candidate=?2, verified=?3 WHERE release=?1
         AND NOT EXISTS(SELECT 1 FROM tq_server_releases WHERE release=?1)",
                params![id, json(&candidate)?, json(&opened)?],
            )
            .map_err(error)?
            != 1
    {
        return Err("deploy: cannot change an open release".into());
    }
    Ok(())
}

pub(super) fn publish(tx: &Transaction, candidate: &Candidate, opened: &Opened) -> Result<()> {
    let manifest = &opened.manifest;
    tx.execute(
        "INSERT INTO tq_server_releases(release,scope,profile,manifest,evidence)
        VALUES(?1,?2,?3,?4,?5)",
        params![
            manifest.release,
            json(&manifest.scope)?,
            manifest.profile.as_str(),
            json(manifest)?,
            json(opened)?
        ],
    )
    .map_err(error)?;
    let applied = match &candidate.expected {
        None => tx.execute(
            "INSERT INTO tq_server_active(singleton,release) VALUES(1,?1)",
            [&manifest.release],
        ),
        Some(previous) => tx.execute(
            "UPDATE tq_server_active SET release=?1
             WHERE singleton=1 AND release=?2",
            params![manifest.release, previous],
        ),
    }
    .map_err(error)?;
    if applied != 1 {
        return Err("stale: active release changed".into());
    }
    tx.execute(
        "INSERT INTO tq_server_generation(singleton, release) VALUES(1,?1)
         ON CONFLICT(singleton) DO UPDATE SET release=excluded.release",
        [&candidate.generation],
    )
    .map_err(error)?;
    Ok(())
}

/// VACUUM INTO includes committed WAL pages. The new file is not reachable
/// through the reader pointer and has its own identity before any writes.
pub(crate) fn copy_generation(previous: &Path, destination: &Path) -> Result<Connection> {
    let source = Connection::open_with_flags(
        previous,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(error)?;
    source
        .execute_batch("PRAGMA trusted_schema=OFF")
        .map_err(error)?;
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(destination).map_err(error)?;
    let path = destination
        .to_str()
        .ok_or("release: invalid destination path")?;
    source.execute("VACUUM INTO ?1", [path]).map_err(error)?;
    file.sync_all().map_err(error)?;
    let dest = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(error)?;
    Ok(dest)
}

pub(super) fn register_copy(
    journal: &Journal,
    tx: &Transaction,
    dest: &Connection,
    id: &str,
) -> Result<()> {
    journal.verify_generation(dest, &pinned_generation(tx)?)?;
    dest.execute_batch("DROP TABLE _tq_server_generation")
        .map_err(error)?;
    crate::server::register_generation(tx, dest, id)
}

//! Open a read manifest for Web Explorer in one transaction with the server
//! journal and the inputs pinned to it. Release rows are inserted once and
//! never updated or deleted, so every earlier address stays readable.
use super::state::{self, replace_inputs, Input, State};
use super::*;
use std::collections::BTreeSet;
use typeql_protocol::read_manifest::{ReadManifest, SnowflakeRoute};

pub struct Release<'a> {
    /// Manifest exactly as readers will parse it.
    pub manifest: &'a ReadManifest,
    /// The active manifest this switch replaces, or None for the first open.
    pub expected: Option<&'a ReadManifest>,
    /// Pinned writer generation of every managed table in the manifest.
    pub generation: &'a str,
}

const MOVED: &str = "stale: the active release differs from the expected one";
const RELOAD: &str = "server: reload Snowflake state before retry";
const UNKNOWN: &str = "server: cannot confirm Snowflake writer state";

/// Count pointers before any scope or profile filtering. A dangling pointer
/// is an error too. Both opening and status use this same validation.
fn active(db: &Db) -> Result<Option<(ReadManifest, SnowflakeRoute)>> {
    let rows = db.query(
        "SELECT a.RELEASE, r.MANIFEST, r.SCOPE, r.PROFILE, r.ROUTE,
              CURRENT_DATABASE(), CURRENT_SCHEMA()
         FROM TQ_SERVER_ACTIVE a LEFT JOIN TQ_SERVER_RELEASES r ON r.RELEASE=a.RELEASE LIMIT 2",
    )?;
    let row = match rows.as_slice() {
        [] => return Ok(None),
        [row] => row,
        _ => return Err("release: ambiguous active pointer or release".into()),
    };
    let [fields @ .., Some(database), Some(control)] = row.as_slice() else {
        return Err("release: malformed active pointer or release".into());
    };
    if database != &db.database || control != &db.schema {
        return Err("release: inconsistent active release metadata".into());
    }
    decode(db, fields).map(Some)
}

pub(super) fn decode(db: &Db, row: &[Option<String>]) -> Result<(ReadManifest, SnowflakeRoute)> {
    let [Some(id), Some(m), Some(scope), Some(profile), Some(route)] = row else {
        return Err("release: malformed active pointer or release".into());
    };
    let manifest: ReadManifest = serde_json::from_str(m)?;
    let mapping: SnowflakeRoute = serde_json::from_str(route)?;
    if profile != "snowflake"
        || *id != manifest.release
        || *scope != serde_json::to_string(&manifest.scope)?
        || *m != serde_json::to_string(&manifest)?
        || *route != serde_json::to_string(&mapping)?
    {
        return Err("release: inconsistent active release metadata".into());
    }
    check(
        db,
        &Release {
            manifest: &manifest,
            expected: None,
            generation: &mapping.generation,
        },
        &[],
        if db.trusted {
            &manifest.sdk
        } else {
            typeql_core::ENGINE_HASH
        },
    )?;
    mapping.check_bindings(&manifest, &db.database, &db.schema)?;
    Ok((manifest, mapping))
}

pub(super) fn checked(db: &Db, state: Option<&State>) -> Result<Option<ReadManifest>> {
    verify(db, state, active(db)?)
}

pub(super) fn verify(
    db: &Db,
    state: Option<&State>,
    observed: Option<(ReadManifest, SnowflakeRoute)>,
) -> Result<Option<ReadManifest>> {
    let stored = state.and_then(|s| s.release.as_ref());
    match observed {
        None if stored.is_none() => Ok(None),
        Some((m, route))
            if Some(&m.release) == stored
                && state.is_some_and(|s| {
                    s.slots
                        .current
                        .as_ref()
                        .is_some_and(|g| g.route(db, &s.slots.predecessors) == route)
                }) =>
        {
            Ok(Some(m))
        }
        _ => Err("release: active pointer or route differs from the writer state".into()),
    }
}

/// The active manifest, to pass as `Release::expected` to the next switch.
pub fn active_release(scope: &AccessScope) -> std::result::Result<Option<ReadManifest>, String> {
    let read = || -> Result<Option<ReadManifest>> {
        let db = state::open(scope)?;
        let found = active(&db)?.map(|(m, _)| m);
        Ok(found)
    };
    read().map_err(|e| reason(e, UNKNOWN))
}

/// Checks that need no state. The executor applies the same validation
/// to the manifest before reading, and the reader role must not write.
fn check(db: &Db, release: &Release, inputs: &[Input], compiler: &str) -> Result<()> {
    let m = release.manifest;
    m.validate(&m.scope, SchemaProfile::Snowflake, compiler, &db.database)
        .map_err(|e| format!("release: {e}"))?;
    if m.scope.role.eq_ignore_ascii_case(&db.scope.role) {
        return Err("release: readers need a separate role without write access".into());
    }
    if [release.generation, m.release.as_str()]
        .iter()
        .any(|id| id.trim().is_empty() || id.trim() != *id || id.chars().any(char::is_control))
    {
        return Err("release: invalid release or generation ID".into());
    }
    for b in &m.bindings {
        check_paths(&db.database, [&b.address])?;
        check_paths(&db.database, [&b.physical])?;
    }
    if inputs
        .iter()
        .any(|input| input.bootstrap || input.contract != m.release)
    {
        return Err("release: inputs must be pinned to the opened release".into());
    }
    Ok(())
}

/// Without separate generation schemas a switch cannot isolate new data
/// from current readers. It may only keep or drop managed tables, keeping
/// each one under its identical binding, for one reader scope. No binding
/// of the new release may read a dropped managed table or its registry.
fn compatible(old: &ReadManifest, new: &ReadManifest, database: &str) -> bool {
    let key = |a: &Address| SchemaProfile::Snowflake.resolved_key(a, database);
    let touched: BTreeSet<String> = new
        .bindings
        .iter()
        .flat_map(|b| [&b.address, &b.physical])
        .flat_map(|a| [key(a), key(&a.batches()), key(&a.key_image())])
        .collect();
    old.scope == new.scope
        && new
            .bindings
            .iter()
            .filter(|b| b.managed)
            .all(|b| old.bindings.contains(b))
        && old
            .bindings
            .iter()
            .filter(|b| b.managed && !new.bindings.contains(b))
            .all(|b| {
                !touched.contains(&key(&b.physical))
                    && !touched.contains(&key(&b.physical.batches()))
                    && !touched.contains(&key(&b.physical.key_image()))
            })
}

fn switch(db: &Db, state: &mut State, p: &mut Program, release: &Release) -> Result<()> {
    let m = release.manifest;
    if m.sdk != typeql_core::ENGINE_HASH {
        return Err("release: candidate compiler differs from the running SDK".into());
    }
    if state.operation.is_some() {
        return Err("release: settle the pending refresh first".into());
    }
    let previous = checked(db, Some(state))?;
    let prior_route = state
        .slots
        .current
        .as_ref()
        .map(|g| g.route(db, &state.slots.predecessors));
    let route = state.slots.promote(db, release.generation, &m.release)?;
    route.check_bindings(m, &db.database, &db.schema)?;
    if route.named_tables {
        for b in m.bindings.iter().filter(|b| b.managed) {
            if b.physical.table
                != typeql_protocol::read_manifest::generation_table(
                    &route.generation,
                    &b.address.table,
                )?
                && !release
                    .expected
                    .is_some_and(|old| old.sdk == m.sdk && old.bindings.contains(b))
            {
                return Err(
                    "release: retained physical target differs from the active binding".into(),
                );
            }
        }
    }
    generation::set_primary(state);
    let route_text = lit(&serde_json::to_string(&route)?);
    let manifest = lit(&serde_json::to_string(m)?);
    let reader = lit(&serde_json::to_string(&m.scope)?);
    let new = lit(&m.release);
    p.require(format!(
        "SELECT COUNT(*)=0 FROM TQ_SERVER_RELEASES WHERE RELEASE={new}"
    ));
    let pointer = match (previous, release.expected) {
        (None, None) => {
            p.require("SELECT COUNT(*)=0 FROM TQ_SERVER_ACTIVE");
            format!("INSERT INTO TQ_SERVER_ACTIVE (RELEASE) VALUES ({new})")
        }
        (Some(old), Some(expected)) => {
            let previous_route = prior_route.ok_or(MOVED)?;
            if old != *expected {
                return Err(MOVED.into());
            }
            if old.scope != m.scope
                || (route == previous_route && !compatible(&old, m, &db.database))
            {
                return Err("release: change of scope or managed content in a reused slot".into());
            }
            let prev = lit(&old.release);
            p.require(format!(
                "SELECT COUNT(*)=1 AND MAX(RELEASE)={prev} FROM TQ_SERVER_ACTIVE"
            ));
            p.require(format!(
                "SELECT COUNT(*)=1 AND MAX(MANIFEST)={} AND MAX(SCOPE)={}
                 AND MAX(PROFILE)='snowflake' AND MAX(ROUTE)={} FROM TQ_SERVER_RELEASES WHERE RELEASE={prev}",
                lit(&serde_json::to_string(&old)?),
                lit(&serde_json::to_string(&old.scope)?),
                lit(&serde_json::to_string(&previous_route)?)
            ));
            format!("UPDATE TQ_SERVER_ACTIVE SET RELEASE={new} WHERE RELEASE={prev}")
        }
        _ => return Err(MOVED.into()),
    };
    p.dml(format!(
        "INSERT INTO TQ_SERVER_RELEASES (RELEASE, MANIFEST, SCOPE, ROUTE, PROFILE)
         VALUES ({new}, {manifest}, {reader}, {route_text}, 'snowflake')"
    ));
    p.affected(1);
    p.dml(pointer);
    p.affected(1);
    // What Web Explorer will read, checked before the commit.
    p.require(format!(
        "SELECT COUNT(*)=1 AND MAX(RELEASE)={new} FROM TQ_SERVER_ACTIVE"
    ));
    p.require(format!(
        "SELECT COUNT(*)=1 AND MAX(RELEASE)={new} AND MAX(MANIFEST)={manifest}
         AND MAX(SCOPE)={reader} AND MAX(PROFILE)='snowflake' AND MAX(ROUTE)={route_text}
         FROM TQ_SERVER_RELEASES JOIN TQ_SERVER_ACTIVE USING (RELEASE)"
    ));
    state.release = Some(m.release.clone());
    Ok(())
}

/// Read the writer and the reader projection under the same writer revision.
fn confirm(db: &Db, project: &str, m: &ReadManifest, body: &str) -> Result<()> {
    let (_, stored) = state::read_raw(db, project)?;
    let expected: State = serde_json::from_str(body)?;
    expected.validate(db)?;
    if stored.as_deref() != Some(body) || checked(db, Some(&expected))?.as_ref() != Some(m) {
        return Err("server: the release is not confirmed".into());
    }
    Ok(())
}

// The last bootstrap batch can finish between measuring the opening and
// acquiring the publication fence. Compare every header while holding it.
pub(super) fn guard_cut(
    db: &Db,
    p: &mut Program,
    inputs: &[Input],
    snapshot: &ReleaseSnapshot,
) -> Result<()> {
    let mut names = inputs
        .iter()
        .map(|i| i.address.scan())
        .collect::<BTreeSet<_>>();
    if names.len() != inputs.len() || snapshot.scope != db.scope {
        return Err(MOVED.into());
    }
    for head in &snapshot.heads {
        if head.definition.history.is_none() {
            continue;
        }
        let [pos] = head.positions.as_slice() else {
            return Err(MOVED.into());
        };
        let name = pos.address.scan();
        if head.definition.input.as_ref() != Some(&pos.address)
            || pos.version == 0
            || pos.generation != fingerprint(&pos.address)
            || !names.remove(&name)
        {
            return Err(MOVED.into());
        }
        let n = pos.version;
        p.require(format!("SELECT COUNT(*)={n} AND COUNT(DISTINCT BATCH_ID)={n} AND MIN(BATCH_ID)=1 AND MAX(BATCH_ID)={n} FROM {} WHERE SOURCE={}",table(&db.registry),lit(&name)));
    }
    if !names.is_empty() {
        return Err(MOVED.into());
    }
    Ok(())
}

pub(super) fn open(
    db: &Db,
    project: &str,
    rev: u64,
    next: &str,
    inputs: &[Input],
    release: &Release,
) -> std::result::Result<(), String> {
    open_at(db, project, rev, next, inputs, release, None)
}

fn open_at(
    db: &Db,
    project: &str,
    rev: u64,
    next: &str,
    inputs: &[Input],
    release: &Release,
    snapshot: Option<&ReleaseSnapshot>,
) -> std::result::Result<(), String> {
    let m = release.manifest;
    let prepared = check(db, release, inputs, typeql_core::ENGINE_HASH).and_then(|()| {
        state::prepare(db, project, rev, |state, p| {
            if db.trusted {
                guard_cut(
                    db,
                    p,
                    inputs,
                    snapshot.ok_or("release: expected a verified input cut")?,
                )?;
            }
            switch(db, state, p, release)?;
            replace_inputs(db, state, inputs)?;
            state.journal = next.to_owned();
            Ok(())
        })
    });
    // Nothing was sent yet. Report the refusal.
    let transition = prepared.map_err(|e| reason(e, UNKNOWN))?;
    // A lost reply may have committed, and a reply alone does not show
    // what readers see. Confirm in both cases.
    let _ = state::commit(db, &transition);
    confirm(db, project, m, &transition.body).map_err(|_| RELOAD.to_owned())
}

/// Open the first release, or switch from `expected`, together with the
/// journal and the inputs pinned to the release. Succeeds only after
/// reading back what Web Explorer reads. A refusal before any write keeps
/// its reason, any other failure requires `status` before a retry.
pub fn open_release(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
    inputs: &[Input],
    release: &Release,
) -> std::result::Result<(), String> {
    let db = state::open(scope).map_err(|e| reason(e, UNKNOWN))?;
    open(&db, project, rev, next, inputs, release)
}

pub(crate) fn open_verified(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
    inputs: &[Input],
    release: &Release,
    snapshot: &ReleaseSnapshot,
) -> std::result::Result<(), String> {
    let db = state::open(scope).map_err(|e| reason(e, UNKNOWN))?;
    open_at(&db, project, rev, next, inputs, release, Some(snapshot))
}

#[cfg(test)]
mod tests;

//! The pinned batch cut and private check results use the same schema owner,
//! state and writer revision as the release being verified.
use super::{fingerprint, lit, reason, state, table, AccessScope, Db, Result};
use std::collections::{BTreeMap, BTreeSet};

pub fn upper_bounds(
    scope: &AccessScope,
    project: &str,
    revision: u64,
) -> std::result::Result<BTreeMap<String, u64>, String> {
    state::open(scope)
        .and_then(|db| bounds(&db, project, revision))
        .map_err(|e| reason(e, "server: cannot confirm published batch positions"))
}

fn bounds(db: &Db, project: &str, revision: u64) -> Result<BTreeMap<String, u64>> {
    let (observed, state) = state::read(db, project)?;
    if observed != revision {
        return Err("stale: Snowflake writer advanced revision".into());
    }
    let inputs = state.ok_or("server: missing input state")?.inputs;
    let mut positions = BTreeMap::new();
    for (source, input) in &inputs {
        if *source != input.address.scan() || input.generation != fingerprint(&input.address) {
            return Err("server: input generation does not match its address".into());
        }
        positions.insert(source.clone(), 0);
    }
    if !positions.is_empty() {
        let names = positions
            .keys()
            .map(|name| lit(name))
            .collect::<Vec<_>>()
            .join(",");
        let rows = db.query(&format!(
            "SELECT SOURCE, MIN(BATCH_ID), MAX(BATCH_ID), COUNT(DISTINCT BATCH_ID),
             COUNT(*)-COUNT(BATCH_ID) FROM {} WHERE SOURCE IN ({names}) GROUP BY SOURCE",
            table(&db.registry)
        ))?;
        let mut seen = BTreeSet::new();
        for row in &rows {
            let [Some(name), Some(first), Some(last), Some(count), Some(missing)] = row.as_slice()
            else {
                return Err("server: malformed batch positions".into());
            };
            let through = last.parse::<u64>()?;
            if !seen.insert(name)
                || first != "1"
                || through == 0
                || count.parse::<u64>()? != through
                || missing != "0"
            {
                return Err("server: non-contiguous batch positions".into());
            }
            *positions
                .get_mut(name)
                .ok_or("server: unexpected input name")? = through;
        }
    }
    db.verify_revision(revision)?;
    Ok(positions)
}

fn key(db: &Db, project: &str, run_id: &str) -> Result<(String, String)> {
    if project.trim().is_empty() || run_id.trim().is_empty() || run_id.chars().any(char::is_control)
    {
        return Err("server: missing check identity".into());
    }
    Ok((lit(&state::owner(db, project)), lit(run_id)))
}

/// Append a private result and advance its journal in one statement block.
/// The caller can resolve a lost reply using the immutable result and status.
pub fn save_check(
    scope: &AccessScope,
    project: &str,
    revision: u64,
    next: &str,
    run_id: &str,
    body: &str,
) -> std::result::Result<(), String> {
    state::open(scope)
        .and_then(|db| write(&db, project, revision, next, run_id, body))
        .map_err(|e| reason(e, "server: reload Snowflake state before retry"))
}

fn write(
    db: &Db,
    project: &str,
    revision: u64,
    next: &str,
    run_id: &str,
    body: &str,
) -> Result<()> {
    let (owner, id) = key(db, project, run_id)?;
    let value = lit(body);
    state::transition(db, project, revision, |state, p| {
        if state.operation.is_some() {
            return Err("server: settle the pending refresh first".into());
        }
        let filter = format!("FROM _TQ_CHECKS WHERE OWNER_ID={owner} AND RUN_ID={id}");
        p.require(format!("SELECT COUNT(*)=0 {filter}"));
        p.dml(format!(
            "INSERT INTO _TQ_CHECKS (OWNER_ID,RUN_ID,BODY) VALUES ({owner},{id},{value})"
        ));
        p.affected(1);
        p.require(format!("SELECT COUNT(*)=1 AND MAX(BODY)={value} {filter}"));
        state.journal = next.to_owned();
        Ok(())
    })
    .map(drop)
}

pub fn check_record(
    scope: &AccessScope,
    project: &str,
    run_id: &str,
) -> std::result::Result<Option<String>, String> {
    state::open(scope)
        .and_then(|db| record(&db, project, run_id))
        .map_err(|e| reason(e, "server: cannot confirm check result"))
}

fn record(db: &Db, project: &str, run_id: &str) -> Result<Option<String>> {
    let (owner, id) = key(db, project, run_id)?;
    let (rev, stored) = state::read(db, project)?;
    let rows = db.query(&format!(
        "SELECT BODY FROM _TQ_CHECKS WHERE OWNER_ID={owner} AND RUN_ID={id} LIMIT 2"
    ))?;
    db.verify_revision(rev)?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] if stored.is_some() => match row.as_slice() {
            [Some(value)] => Ok(Some(value.clone())),
            _ => Err("server: malformed check record".into()),
        },
        _ => Err("server: ambiguous or orphaned check record".into()),
    }
}

#[cfg(test)]
mod tests;

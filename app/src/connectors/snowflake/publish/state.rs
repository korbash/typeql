//! One state row per protected service schema. All server transitions use
//! the same writer revision as raw data, approvals and refresh publication.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub address: Address,
    pub generation: String,
    /// ID of the trusted build (bootstrap) or open release.
    pub contract: String,
    /// Sealed static Snowflake refresh proposal for this input.
    pub plan_id: String,
    pub bootstrap: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub(super) journal: String,
    pub(super) inputs: BTreeMap<String, Input>,
}

pub(super) fn open(scope: &AccessScope) -> Result<Db> {
    if std::env::var("TYPEQL_SERVER_LOADERS").as_deref() != Ok("guarded") {
        return Err("server: guarded loader protocol required".into());
    }
    let db = Db::open(scope)?;
    protocols(&db)?;
    Ok(db)
}

pub(super) fn protocols(db: &Db) -> Result<()> {
    if !db.serialized || !db.coordinated {
        return Err("server: serialized writers and coordinated delivery required".into());
    }
    check_addresses(db, [&db.registry])
}

pub(super) fn owner(db: &Db, project: &str) -> String {
    fingerprint(&(project, &db.scope, &db.database, &db.schema, &db.registry))
}

pub(super) fn read(db: &Db, project: &str) -> Result<(u64, Option<State>)> {
    protocols(db)?;
    if project.trim().is_empty() {
        return Err("server: missing project".into());
    }
    let rev = db.revision()?.0;
    let rows = db.query("SELECT OWNER_ID, BODY FROM _TQ_SERVER LIMIT 2")?;
    let state = match rows.as_slice() {
        [] => None,
        [row] => match row.as_slice() {
            [Some(key), Some(body)] if key == &owner(db, project) => {
                Some(serde_json::from_str(body)?)
            }
            _ => return Err("server: foreign or malformed state".into()),
        },
        _ => return Err("server: ambiguous state".into()),
    };
    db.verify_revision(rev)?;
    Ok((rev, state))
}

pub(super) fn save_state(
    db: &Db,
    project: &str,
    rev: u64,
    journal: &str,
    inputs: Option<&[Input]>,
) -> Result<()> {
    let (actual, previous) = read(db, project)?;
    if rev != actual {
        return Err("stale: Snowflake writer advanced revision".into());
    }
    let initial = previous.is_none();
    let mut state = previous.unwrap_or_default();
    state.journal = journal.to_owned();
    if let Some(inputs) = inputs {
        check_addresses(db, inputs.iter().map(|input| &input.address))?;
        state.inputs.clear();
        for input in inputs {
            if input.generation.trim().is_empty()
                || input.contract.trim().is_empty()
                || input.plan_id.len() != 64
                || !input.plan_id.bytes().all(|c| c.is_ascii_hexdigit())
                || state
                    .inputs
                    .insert(input.address.scan(), input.clone())
                    .is_some()
            {
                return Err("server: invalid or duplicate input".into());
            }
        }
    }
    let owner = lit(&owner(db, project));
    let body = lit(&serde_json::to_string(&state)?);
    let mut p = Program::default();
    if initial {
        p.require("SELECT COUNT(*)=0 FROM _TQ_SERVER");
        p.dml(format!(
            "INSERT INTO _TQ_SERVER (OWNER_ID, BODY) VALUES ({owner}, {body})"
        ));
    } else {
        p.dml(format!(
            "UPDATE _TQ_SERVER SET BODY={body} WHERE OWNER_ID={owner}"
        ));
    }
    p.affected(1);
    let rows = db.query(&p.server_transaction(rev)?)?;
    if rows != [vec![Some("committed".to_owned())]] {
        return Err("server: state change not confirmed".into());
    }
    Ok(())
}

pub fn load(
    scope: &AccessScope,
    project: &str,
) -> std::result::Result<(u64, Option<String>), String> {
    open(scope)
        .and_then(|db| read(&db, project))
        .map(|(rev, state)| (rev, state.map(|s| s.journal)))
        .map_err(|_| "server: cannot confirm Snowflake writer state".into())
}

/// Save operation state while retaining the existing release's inputs.
pub fn save(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
) -> std::result::Result<(), String> {
    open(scope)
        .and_then(|db| save_state(&db, project, rev, next, None))
        .map_err(|_| "server: reload Snowflake state before retry".into())
}

/// Pin trusted bootstrap inputs or switch the entire set of active contracts
/// together with the service journal. A lost response requires another load.
pub fn save_with_inputs(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
    inputs: &[Input],
) -> std::result::Result<(), String> {
    open(scope)
        .and_then(|db| save_state(&db, project, rev, next, Some(inputs)))
        .map_err(|_| "server: reload Snowflake state before retry".into())
}

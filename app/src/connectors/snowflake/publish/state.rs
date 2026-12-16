//! One state row per protected service schema. All server transitions use
//! the same writer revision as raw data, approvals and refresh publication.
use super::generation::Slots;
use super::writer::Fence;
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use typeql_protocol::read_manifest::ReadManifest;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub address: Address,
    pub generation: String,
    /// ID of the trusted build (bootstrap) or open release.
    pub contract: String,
    /// Sealed static Snowflake refresh proposal for this input.
    pub plan_id: String,
    /// Target name for a direct, sealed lookup. Legacy bindings omit it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    pub bootstrap: bool,
}

/// The only refresh allowed to write the managed area of the scope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// Server attempt ID. Another attempt of the same plan needs a new ID.
    pub id: String,
    /// Sealed bound plan allowed to write.
    pub plan_id: String,
    /// Pinned writer generation of the tables written by the plan.
    pub generation: String,
    #[serde(default)]
    pub runs_schema: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub(super) journal: String,
    pub(super) inputs: BTreeMap<String, Input>,
    #[serde(default)]
    pub(super) slots: Slots,
    /// Writer revision committed by the transition that stored this body.
    /// No two transitions store equal text, so a guard compares the text.
    #[serde(default)]
    pub(super) revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) generation: Option<String>,
    /// Release opened in `TQ_SERVER_ACTIVE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) release: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) operation: Option<Operation>,
}

/// Server view after a restart or a lost reply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Status {
    pub revision: u64,
    pub runs_schema: Option<String>,
    pub current: Option<Generation>,
    pub active: Option<ReadManifest>,
    pub candidate: Option<Generation>,
    pub used: Vec<Generation>,
    pub predecessors: Vec<String>,
    pub inputs: BTreeMap<String, Input>,
    pub journal: String,
    pub generation: Option<String>,
    pub release: Option<String>,
    /// Write right of the pending operation in the current state. A grant
    /// from before a later transition differs in its revision and is revoked.
    pub fence: Option<Fence>,
}

pub(in super::super) fn open(scope: &AccessScope) -> Result<Db> {
    if std::env::var("TYPEQL_SERVER_LOADERS").as_deref() != Ok("guarded") {
        return Err("server: guarded loader protocol required".into());
    }
    let db = Db::open(scope)?;
    protocols(&db)?;
    Ok(db)
}

/// Same guarded profile as open. The metadata SELECT additionally returns
/// CURRENT_DATABASE(), CURRENT_SCHEMA(), CURRENT_ROLE() on every row.
pub(in super::super) fn observe(
    scope: &AccessScope,
    sql: impl FnOnce(&Db) -> Result<String>,
) -> Result<(Db, db::Rows)> {
    if std::env::var("TYPEQL_SERVER_LOADERS").as_deref() != Ok("guarded") {
        return Err("server: guarded loader protocol required".into());
    }
    Db::observe(scope, |db| {
        protocols(db)?;
        sql(db)
    })
}

pub(super) fn protocols(db: &Db) -> Result<()> {
    if !db.serialized || !db.coordinated {
        return Err("server: serialized writers and coordinated delivery required".into());
    }
    check_addresses(db, [&db.registry])
}

pub(in super::super) fn owner(db: &Db, project: &str) -> String {
    fingerprint(&(project, &db.scope, &db.database, &db.schema, &db.registry))
}

/// The stored text itself. A guard compares this text, never a new
/// serialization of the parsed state.
pub(super) fn read_raw(db: &Db, project: &str) -> Result<(u64, Option<String>)> {
    protocols(db)?;
    if project.trim().is_empty() {
        return Err("server: missing project".into());
    }
    let rev = db.revision()?.0;
    let rows = db.query("SELECT OWNER_ID, BODY FROM _TQ_SERVER LIMIT 2")?;
    let body = match rows.as_slice() {
        [] => None,
        [row] => match row.as_slice() {
            [Some(key), Some(body)] if key == &owner(db, project) => Some(body.clone()),
            _ => return Err("server: foreign or malformed state".into()),
        },
        _ => return Err("server: ambiguous state".into()),
    };
    db.verify_revision(rev)?;
    Ok((rev, body))
}

impl State {
    pub(super) fn writer(&self, op: &Operation) -> Result<&Generation> {
        self.slots
            .find(&op.generation)
            .filter(|s| s.runs_schema == op.runs_schema)
            .ok_or_else(|| "server: refresh outside the pinned Snowflake writer or archive".into())
    }

    pub(super) fn validate(&self, db: &Db, revision: u64) -> Result<()> {
        self.slots.validate(db)?;
        if self.revision > revision
            || self.generation.as_ref() != self.slots.primary().map(|s| &s.generation)
            || self.release.is_some() != self.slots.current.is_some()
        {
            return Err("server: inconsistent Snowflake state".into());
        }
        if let Some(op) = &self.operation {
            self.writer(op)?;
        }
        check_addresses(db, self.inputs.values().map(|input| &input.address))?;
        for (name, input) in &self.inputs {
            if *name != input.address.scan()
                || !input.valid(db)
                || self.slots.primary().is_some()
                    && match &self.release {
                        Some(id) => input.bootstrap || input.contract != *id,
                        None => !input.bootstrap,
                    }
            {
                return Err("server: inconsistent Snowflake input".into());
            }
        }
        Ok(())
    }
}

impl Input {
    pub(super) fn valid(&self, db: &Db) -> bool {
        let key = |a: &Address| SchemaProfile::Snowflake.resolved_key(a, &db.database);
        let source = key(&self.address);
        let registry = key(&db.registry);
        self.generation == fingerprint(&self.address)
            && !self.address.table.contains('.')
            && source != registry
            && source.rsplit_once('.').map(|(s, _)| s) == registry.rsplit_once('.').map(|(s, _)| s)
            && !self.contract.trim().is_empty()
            && self.plan_id.len() == 64
            && self.plan_id.bytes().all(|c| c.is_ascii_hexdigit())
    }
}

pub(super) fn read(db: &Db, project: &str) -> Result<(u64, Option<State>)> {
    let (rev, body) = read_raw(db, project)?;
    let state = body
        .map(|body| serde_json::from_str::<State>(&body))
        .transpose()?;
    if let Some(s) = &state {
        s.validate(db, rev)?;
    }
    Ok((rev, state))
}

/// One state change and its statements, rendered for a single request.
pub(super) struct Transition {
    pub(super) sql: String,
    /// Body stored if the transaction commits.
    pub(super) body: String,
}

/// Apply `change` to the state read at `rev`. The update matches the exact
/// stored body, so it never applies a change computed from another state.
pub(super) fn prepare(
    db: &Db,
    project: &str,
    rev: u64,
    change: impl FnOnce(&mut State, &mut Program) -> Result<()>,
) -> Result<Transition> {
    let (actual, previous) = read_raw(db, project)?;
    if rev != actual {
        return Err("stale: Snowflake writer advanced revision".into());
    }
    let mut state = match &previous {
        Some(body) => serde_json::from_str(body)?,
        None => State::default(),
    };
    state.validate(db, rev)?;
    let mut p = Program::default();
    change(&mut state, &mut p)?;
    state.revision = rev.checked_add(1).ok_or("server: revision overflow")?;
    state.validate(db, state.revision)?;
    let body = serde_json::to_string(&state)?;
    let owner = lit(&owner(db, project));
    match &previous {
        None => {
            p.require("SELECT COUNT(*)=0 FROM _TQ_SERVER");
            p.dml(format!(
                "INSERT INTO _TQ_SERVER (OWNER_ID, BODY) VALUES ({owner}, {})",
                lit(&body)
            ));
        }
        Some(old) => p.dml(format!(
            "UPDATE _TQ_SERVER SET BODY={} WHERE OWNER_ID={owner} AND BODY={}",
            lit(&body),
            lit(old)
        )),
    }
    p.affected(1);
    Ok(Transition {
        sql: p.server_transaction(rev)?,
        body,
    })
}

pub(super) fn commit(db: &Db, transition: &Transition) -> Result<()> {
    let rows = db.query(&transition.sql)?;
    if rows != [vec![Some("committed".to_owned())]] {
        return Err("server: state change not confirmed".into());
    }
    Ok(())
}

pub(super) fn transition(
    db: &Db,
    project: &str,
    rev: u64,
    change: impl FnOnce(&mut State, &mut Program) -> Result<()>,
) -> Result<String> {
    let t = prepare(db, project, rev, change)?;
    commit(db, &t)?;
    Ok(t.body)
}

/// Replace the whole set of active contracts. An input address keeps its
/// generation. A new generation requires a new input address.
pub(super) fn replace_inputs(db: &Db, state: &mut State, inputs: &[Input]) -> Result<()> {
    check_addresses(db, inputs.iter().map(|input| &input.address))?;
    let key = |a: &Address| SchemaProfile::Snowflake.resolved_key(a, &db.database);
    let generations: BTreeMap<String, String> = state
        .inputs
        .values()
        .map(|input| (key(&input.address), input.generation.clone()))
        .collect();
    state.inputs.clear();
    for input in inputs {
        if !input.valid(db)
            || generations
                .get(&key(&input.address))
                .is_some_and(|generation| *generation != input.generation)
            || state
                .inputs
                .insert(input.address.scan(), input.clone())
                .is_some()
        {
            return Err("server: invalid or duplicate input".into());
        }
    }
    Ok(())
}

pub(super) fn save_state(
    db: &Db,
    project: &str,
    rev: u64,
    journal: &str,
    inputs: Option<&[Input]>,
) -> Result<()> {
    transition(db, project, rev, |state, _| {
        if state.operation.is_some() {
            return Err("server: settle the pending refresh first".into());
        }
        state.journal = journal.to_owned();
        match inputs {
            Some(inputs) => replace_inputs(db, state, inputs),
            None => Ok(()),
        }
    })
    .map(drop)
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

pub(super) fn view(state: State) -> Status {
    Status {
        revision: state.revision,
        runs_schema: state.slots.primary().and_then(|s| s.runs_schema.clone()),
        current: state.slots.current,
        active: None,
        candidate: state.slots.candidate,
        used: state.slots.used,
        predecessors: state.slots.predecessors,
        inputs: state.inputs,
        fence: state.operation.map(|operation| Fence {
            revision: state.revision,
            operation,
        }),
        journal: state.journal,
        generation: state.generation,
        release: state.release,
    }
}

/// Revision and full server state, including the pending write right.
pub fn status(
    scope: &AccessScope,
    project: &str,
) -> std::result::Result<(u64, Option<Status>), String> {
    observe(scope, |_| Ok(snapshot::SNAPSHOT.to_owned()))
        .and_then(|(db, rows)| snapshot::decode(&db, project, rows))
        .map_err(|_| "server: cannot confirm Snowflake writer state".into())
}

mod snapshot;
pub(super) use snapshot::snapshot;

/// Save the journal while retaining the existing release's inputs.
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

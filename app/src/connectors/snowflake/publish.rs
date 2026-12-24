//! Server-side Snowflake ingestion. A trusted service selects a pinned model
//! from the stored contract. HTTP clients supply only a delivery description.
use super::*;
use serde::{Deserialize, Serialize};
use typeql_core::refresh::HistoryDelivery;
use typeql_protocol::refresh::publish::{PairConflict, PublishRequest, Violation};

mod evidence;
mod generation;
mod release;
pub use evidence::{check_record, save_check, upper_bounds};
pub use generation::{abandon_candidate, pin_candidate, Generation};
mod receipt;
pub(super) use receipt::Confirmation;
mod state;
mod writer;
pub(crate) use release::open_verified;
pub use release::{active_release, open_release, Release};
pub use state::{load, save, save_with_inputs, status, Input, Operation, Status};
pub(super) use state::{observe, open, owner};
pub use writer::{begin_refresh, end_refresh, refresh, Fence, RefreshError};

/// Report a refusal made before any write. Keep other details out of the
/// server response and its logs.
fn reason(error: Box<dyn std::error::Error>, fallback: &str) -> String {
    let message = error.to_string();
    let safe = message.len() <= 1024
        && !message.chars().any(char::is_control)
        && ["server: ", "release: ", "stale: ", "refresh: ", "check: "]
            .iter()
            .any(|prefix| message.starts_with(prefix));
    if safe {
        message
    } else {
        fallback.into()
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PublishError {
    Conflict,
    Rejected,
    Row(Box<Violation>),
    PredecessorNotAccepted,
    Unresolved(u64),
    Unavailable,
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(out, "Snowflake batch publication: {self:?}")
    }
}
impl std::error::Error for PublishError {}

/// One delivery of a loader to the inputs of a project.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub project: &'a str,
    pub delivery: &'a PublishRequest,
}

impl Request<'_> {
    fn matches(&self, b: &Batch) -> bool {
        let d = self.delivery;
        (d.batch_id, d.breaking, d.rows) == (b.batch_id, b.breaking, b.rows)
    }
}

pub(super) fn guard_sql(source: &str, generation: &str) -> String {
    format!(
        "SELECT COUNT(*)=1 AND MAX(GENERATION)={} AND MAX(PROTOCOL)='sequential-v1' FROM _TQ_GUARDS WHERE SOURCE={}",
        lit(generation), lit(source)
    )
}

/// The static proposal and the one-delivery compiler are derived from
/// the same attested build. Neither is supplied by a loader.
pub struct Proposal {
    pub checks: Vec<Address>,
    pub plan: RefreshPlan,
    pub jobs: Box<Compile>,
}

pub type Compile =
    dyn FnOnce(&RefreshPlan, &str, &Batch) -> std::result::Result<HistoryDelivery, String>;

fn replay(
    db: &Db,
    req: &Request,
    saved: Confirmation,
    expected: Option<&Confirmation>,
) -> Result<Batch> {
    saved.verify(db, &req.delivery.source, &req.delivery.generation)?;
    if expected.is_some_and(|expected| *expected != saved) {
        return Err("server: changed publication outcome".into());
    }
    // The log and the header agree already. A trusted loader never changes
    // accepted rows, so its retry is acknowledged without reading them.
    let id = saved.batch.batch_id;
    if !req.matches(&saved.batch)
        || !db.trusted && registry::count(db, &saved.input.address, id)? != saved.batch.rows
    {
        return Err(PublishError::Conflict.into());
    }
    Ok(saved.batch)
}

fn guard(db: &Db, req: &Request) -> Result<u64> {
    if db.trusted {
        return db.now_ms();
    }
    let rows = db.query(&format!(
        "SELECT GENERATION,PROTOCOL,DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP()) FROM _TQ_GUARDS WHERE SOURCE={} LIMIT 2",
        lit(&req.delivery.source)
    ))?;
    let [row] = rows.as_slice() else {
        return Err("server: missing loader guard".into());
    };
    match row.as_slice() {
        [Some(generation), Some(protocol), Some(ms)] if protocol == "sequential-v1" => {
            if *generation == req.delivery.generation {
                Ok(ms.parse()?)
            } else {
                Err(PublishError::Conflict.into())
            }
        }
        _ => Err("server: unsupported loader guard".into()),
    }
}

fn append(p: &mut Program, record: &Confirmation) -> Result<()> {
    let batch = &record.batch;
    let source = lit(&record.input.address.scan());
    let id = batch.batch_id;
    p.require(format!(
        "SELECT COUNT(*)=0 FROM _TQ_BATCH_LOG WHERE SOURCE={source} AND BATCH_ID={id}"
    ));
    p.dml(format!(
        "INSERT INTO _TQ_BATCH_LOG (SOURCE,BATCH_ID,BODY) VALUES ({source},{id},{})",
        lit(&serde_json::to_string(record)?)
    ));
    p.affected(1);
    Ok(())
}

fn submit(
    db: &Db,
    req: &Request,
    delivery: NewDelivery,
    proof: Option<&str>,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
) -> Result<Batch> {
    let NewDelivery { rev, stamp, status } = delivery;
    let input = status
        .inputs
        .get(&req.delivery.source)
        .ok_or(PublishError::Conflict)?;
    if !input.valid(db) || input.generation != req.delivery.generation || input.address.scan() != req.delivery.source
    {
        return Err(PublishError::Conflict.into());
    }
    if req.delivery.batch_id > 1 && !accepted(db, &req.delivery.source, req.delivery.batch_id - 1)? {
        return Err(PublishError::PredecessorNotAccepted.into());
    }
    let Proposal { plan, jobs, checks } = planner(rev, input, &status)?;
    plan.validate()?;
    if plan.plan_id != input.plan_id
        || input.target != plan.request.target
        || plan.request.scope.as_ref() != Some(&db.scope)
        || plan.request.dialect != "snowflake"
        || plan.request.discovery.is_some()
        || plan.definition.history.is_none()
        || plan.definition.input.as_ref() != Some(&input.address)
        || plan.action != Action::Ingest
    {
        return Err("server: untrusted Snowflake contract".into());
    }
    check_plan(db, &plan, None)?;
    let previous = inputs::draft(db, &plan)?;
    let anchor = previous.as_ref().and_then(|r| r.positions.first()).cloned();
    if anchor.as_ref().map_or(0, |p| p.version).checked_add(1) != Some(req.delivery.batch_id) {
        return Err(PublishError::Conflict.into());
    }
    let rows = registry::measure(db, &plan.definition, req.delivery.batch_id)?;
    let batch = Batch::registered(
        &input.address,
        req.delivery.batch_id,
        req.delivery.breaking,
        stamp / 1000,
        ((stamp % 1000) * 1_000_000) as u32,
        rows,
    );
    if !req.matches(&batch) {
        return Err(PublishError::Rejected.into());
    }
    let record = Confirmation {
        input: input.clone(),
        batch: batch.clone(),
    };
    let interval = Interval {
        from: anchor,
        to: Position {
            address: input.address.clone(),
            generation: input.generation.clone(),
            version: batch.batch_id,
        },
        volume: None,
        publications: vec![],
        definition: None,
        ancestors: vec![],
        history: true,
        breaking: batch.breaking,
        lag: db.source_lag,
        batches: vec![batch.clone()],
    };
    let discovery = Discovery {
        version: plan.version,
        plan_id: plan.plan_id.clone(),
        scope: db.scope.clone(),
        capabilities: Capabilities {
            transactions: true,
            atomic_switch: false,
            pinned_reads: true,
            consistent_inputs: true,
        },
        pin: db.archive_pin(fingerprint(&(&batch, &previous))),
        now: stamp / 1000,
        previous,
        intervals: vec![interval],
    };
    let mut p = Program::default();
    p.check_views(&checks);
    if db.trusted {
        // A stage may have paused or replaced the writer after planning.
        // Lock before the predecessor check and keep it through COMMIT.
        p.serialize();
        p.require(format!("SELECT COUNT(*)=1 AND MAX(OWNER_ID)={} AND MAX(PARSE_JSON(BODY):revision::NUMBER)={rev} FROM _TQ_SERVER",lit(&state::owner(db,req.project))));
    } else {
        p.require(guard_sql(&req.delivery.source, &req.delivery.generation));
    }
    if let Some(claim) = proof {
        p.require(claim);
    }
    let checks = jobs(&plan, &input.generation, &batch)?;
    if checks.jobs.is_empty() || checks.jobs.iter().any(|job| !program::one_query(&job.sql)) {
        return Err("invalid delivery jobs".into());
    }
    let mut bound = plan;
    bound.jobs = checks.jobs;
    bound.request.discovery = Some(discovery);
    bound.seal();
    bound.validate()?;
    append(&mut p, &record)?;
    let sql = execute::history_transaction(db, &bound, stamp, p, None)?;
    let response = db.query(&sql);
    if let Ok(rows) = &response {
        if let [row] = rows.as_slice() {
            if let [Some(message)] = row.as_slice() {
                if message.starts_with("refresh: stage=") || message.starts_with("stale: stage=") {
                    return Err(PublishError::Rejected.into());
                }
                if message.starts_with("check: ") {
                    let history = bound
                        .definition
                        .history
                        .as_ref()
                        .ok_or("missing history contract")?;
                    return Err(check_error(req, message, history.key.len()).into());
                }
            }
        }
    }
    // A missing manifest is not proof of rollback after a lost response.
    let manifest = match registry::accepted(db, &req.delivery.source, req.delivery.batch_id) {
        Ok(Some(saved)) => saved,
        _ if response.is_err() => {
            return Err(PublishError::Unresolved(db.uncertainty_seconds()).into())
        }
        _ => return Err("unknown publication outcome".into()),
    };
    if manifest.batch != record.batch {
        return Err("server: another delivery occupied the same number".into());
    }
    replay(db, req, manifest, Some(&record))
}

fn accepted(db: &Db, source: &str, id: u64) -> Result<bool> {
    let rows = db.query(&format!(
        "SELECT 1 FROM {} WHERE SOURCE={} AND BATCH_ID={id} LIMIT 2",
        table(&db.registry),
        lit(source)
    ))?;
    match rows.as_slice() {
        [] => Ok(false),
        [_] => Ok(true),
        _ => Err("registry: ambiguous predecessor".into()),
    }
}

pub(crate) fn predecessor(scope: &AccessScope, source: &str, id: u64) -> Result<bool> {
    accepted(&state::open(scope)?, source, id)
}

fn run(
    db: &mut Db,
    req: &Request,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
) -> Result<Batch> {
    guarded_run(db, req, planner, None)
}

enum Delivery {
    Published(Batch),
    New(Box<NewDelivery>),
}

struct NewDelivery {
    rev: u64,
    stamp: u64,
    status: Status,
}

fn inspect(db: &mut Db, req: &Request) -> Result<Delivery> {
    let (rev, state) = state::snapshot(db, req.project)?;
    let status = state.ok_or("server: missing state")?;
    db.set_runs_schema(status.runs_schema.as_deref())?;
    let stamp = guard(db, req)?;
    if let Some(original) = registry::accepted(db, &req.delivery.source, req.delivery.batch_id)? {
        return replay(db, req, original, None).map(Delivery::Published);
    }
    Ok(Delivery::New(Box::new(NewDelivery { rev, stamp, status })))
}

// Undecoded rows and repeated pairs have a payload-free projection. Keep
// every other sample private, including malformed or truncated diagnostics.
fn check_error(req: &Request, message: &str, key_width: usize) -> PublishError {
    let scalar = |v: &serde_json::Value| v.is_string() || v.is_number() || v.is_boolean();
    if let Some(json) = message.strip_prefix("check: row ") {
        return match serde_json::from_str::<Violation>(json) {
            Ok(row)
                if row.revision.as_ref().is_some_and(scalar)
                    && row
                        .id
                        .as_ref()
                        .is_some_and(|id| id.len() == key_width && id.iter().all(scalar)) =>
            {
                PublishError::Row(Box::new(row))
            }
            _ => PublishError::Rejected,
        };
    }
    let Some(json) = message.strip_prefix("check: pair ") else {
        return PublishError::Rejected;
    };
    let Ok(mut pair) =
        serde_json::from_str::<PairConflict>(json)
    else {
        return PublishError::Rejected;
    };
    if pair.pair_conflict != 1
        || pair.new_batch != req.delivery.batch_id
        || pair.new_id.len() != key_width
        || !pair.new_id.iter().all(scalar)
        || !scalar(&pair.new_revision)
    {
        return PublishError::Rejected;
    }
    // The model uses a physical address. Report the external source whose
    // batch was fenced by this request, including any contextual alias.
    pair.source = req.delivery.source.clone();
    PublishError::Row(Box::new(pair.violation()))
}

fn guarded_run(
    db: &mut Db,
    req: &Request,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
    proof: Option<&str>,
) -> Result<Batch> {
    if req.project.trim().is_empty() || !req.delivery.valid() {
        return Err(PublishError::Rejected.into());
    }
    let delivery = match inspect(db, req)? {
        Delivery::Published(batch) => return Ok(batch),
        Delivery::New(delivery) => delivery,
    };
    submit(db, req, *delivery, proof, planner)
}

/// Check a predecessor after an interrupted synchronous correction. A
/// competing release or a changed row count invalidates this observation.
pub(crate) fn confirmed(
    scope: &AccessScope,
    project: &str,
    source: &str,
    generation: &str,
    batch_id: u64,
) -> Result<bool> {
    let db = state::open(scope)?;
    let (_, stored) = state::read(&db, project)?;
    if stored.is_none() {
        return Ok(false);
    }
    let Some(batch) = registry::accepted(&db, source, batch_id)? else {
        return Ok(false);
    };
    let delivery = PublishRequest {
        source: source.into(),
        generation: generation.into(),
        batch_id,
        breaking: batch.batch.breaking,
        rows: batch.batch.rows,
    };
    let request = Request {
        project,
        delivery: &delivery,
    };
    guard(&db, &request)?;
    replay(&db, &request, batch, None)?;
    Ok(true)
}

pub(crate) fn publish_claimed(
    scope: &AccessScope,
    req: &Request,
    planner: impl FnMut(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
    id: &str,
    token: &str,
) -> std::result::Result<Batch, PublishError> {
    state::open(scope)
        .and_then(|mut db| run_claimed(&mut db, req, planner, id, token))
        .map_err(|e| {
            e.downcast::<PublishError>()
                .map(|v| *v)
                .unwrap_or(PublishError::Unavailable)
        })
}

fn run_claimed(
    db: &mut Db,
    req: &Request,
    planner: impl FnMut(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
    id: &str,
    token: &str,
) -> Result<Batch> {
    let proof = super::queue::proof(db, req.project, id, token)?;
    guarded_run(db, req, planner, Some(&proof))
}

/// The planner must use the trusted build at the given journal position. The
/// callback runs on the server and is never part of a loader's wire format.
pub fn publish(
    scope: &AccessScope,
    request: &Request,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
) -> std::result::Result<Batch, PublishError> {
    state::open(scope)
        .and_then(|mut db| run(&mut db, request, planner))
        .map_err(|e| {
            e.downcast::<PublishError>()
                .map(|v| *v)
                .unwrap_or(PublishError::Unavailable)
        })
}

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod tests;

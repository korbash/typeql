//! Server-side Snowflake ingestion. A trusted service selects a pinned model
//! from the stored contract. HTTP clients supply only a delivery description.
use super::*;
use registry::draft;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use typeql_core::refresh::HistoryDelivery;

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
    RepeatedPair(Box<typeql_protocol::refresh::publish::Violation>),
    ApprovalRequired(Vec<String>),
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

/// Batch time and hashes are outputs. Part rows are expectations on input.
pub struct Request<'a> {
    pub project: &'a str,
    pub source: &'a str,
    pub generation: &'a str,
    pub batch: &'a HistoryBatch,
}

impl Request<'_> {
    fn valid(&self) -> bool {
        let b = self.batch;
        !self.project.trim().is_empty()
            && !self.source.trim().is_empty()
            && !self.generation.trim().is_empty()
            && b.batch_id > 0
            && !b.parts.is_empty()
            && b.parts.iter().all(|p| p.schema_version > 0)
            && b.parts.windows(2).all(|p| p[0].version < p[1].version)
    }

    fn matches(&self, b: &HistoryBatch) -> bool {
        self.batch.batch_id == b.batch_id
            && self.batch.breaking == b.breaking
            && self.batch.parts.len() == b.parts.len()
            && self
                .batch
                .parts
                .iter()
                .zip(&b.parts)
                .all(|(expected, actual)| {
                    expected.version == actual.version
                        && expected.schema_version == actual.schema_version
                        && expected.rows == actual.rows
                })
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

pub type Compile = dyn FnOnce(
    &RefreshPlan,
    &str,
    &HistoryRegistry,
) -> std::result::Result<HistoryDelivery, String>;

fn replay(
    db: &Db,
    req: &Request,
    saved: &Confirmation,
    expected: Option<&Confirmation>,
) -> Result<HistoryBatch> {
    let manifest = &saved.batch;
    saved.verify(db, req.source, req.generation, manifest)?;
    if expected.is_some_and(|expected| expected != saved) {
        return Err("server: changed publication outcome".into());
    }
    if !req.matches(manifest) {
        return Err(PublishError::Conflict.into());
    }
    if db.trusted {
        // draft::get already matched the header to its durable receipt.
        // Never re-read previously accepted rows to acknowledge a retry.
        return Ok(manifest.clone());
    }
    let mut measured = manifest.clone();
    let (formats, _) =
        draft::measure(db, &saved.input.address, &mut measured)?.ok_or(PublishError::Conflict)?;
    if measured != *manifest || formats != saved.formats {
        return Err(PublishError::Conflict.into());
    }
    Ok(measured)
}

fn guard(db: &Db, req: &Request) -> Result<u64> {
    if db.trusted {
        return db.now_ms();
    }
    let rows = db.query(&format!(
        "SELECT GENERATION,PROTOCOL,DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP()) FROM _TQ_GUARDS WHERE SOURCE={} LIMIT 2",
        lit(req.source)
    ))?;
    let [row] = rows.as_slice() else {
        return Err("server: missing loader guard".into());
    };
    match row.as_slice() {
        [Some(generation), Some(protocol), Some(ms)] if protocol == "sequential-v1" => {
            if generation == req.generation {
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

// Schema decisions include the exact manifest timestamp. Persist the offered
// instant on stop so an operator can confirm the same transition on retry.
fn offer(db: &Db, record: &mut Confirmation, stamp: u64, possible: bool) -> Result<(String, bool)> {
    let id = fingerprint(&(&record.input, &record.batch, &record.formats));
    let times = if possible {
        db.query(&format!(
            "SELECT STAMP_MS FROM _TQ_OFFERS WHERE ID={}",
            lit(&id)
        ))?
    } else {
        Vec::new()
    };
    let (ms, exists) = match times.as_slice() {
        [] => (stamp, false),
        [row] => (
            row.first()
                .and_then(Option::as_deref)
                .ok_or("missing offer")?
                .parse::<u64>()?,
            true,
        ),
        _ => return Err("ambiguous pending schema change".into()),
    };
    record.batch.published_at = ms / 1000;
    record.batch.published_at_nanos = ((ms % 1000) * 1_000_000) as u32;
    Ok((id, exists))
}

fn submit(
    db: &Db,
    req: &Request,
    delivery: NewDelivery,
    proof: Option<&str>,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
) -> Result<HistoryBatch> {
    let NewDelivery { rev, stamp, status } = delivery;
    let input = status
        .inputs
        .get(req.source)
        .ok_or(PublishError::Conflict)?;
    if !input.valid(db) || input.generation != req.generation || input.address.scan() != req.source
    {
        return Err(PublishError::Conflict.into());
    }
    if req.batch.batch_id > 1 && !accepted(db, req.source, req.batch.batch_id - 1)? {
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
    if anchor.as_ref().map_or(0, |p| p.version).checked_add(1) != Some(req.batch.batch_id) {
        return Err(PublishError::Conflict.into());
    }
    let latest = previous
        .as_ref()
        .and_then(|r| r.history.as_ref())
        .map(|e| e.latest.clone())
        .unwrap_or_default();
    let mut batch = req.batch.clone();
    batch.published_at = 0;
    batch.published_at_nanos = 0;
    let (formats, others) =
        draft::measure(db, &input.address, &mut batch)?.ok_or(PublishError::Rejected)?;
    if !req.matches(&batch) {
        return Err(PublishError::Rejected.into());
    }
    let mut record = Confirmation {
        input: input.clone(),
        batch,
        formats,
    };
    let possible = plan.definition.on_schema_change == SchemaPolicy::Stop
        && record.batch.parts.iter().any(|p| {
            latest
                .get(&p.version)
                .is_some_and(|s| s.schema_version != p.schema_version)
        });
    let (offer_id, offered) = offer(db, &mut record, stamp, possible)?;
    let mut formats = draft::previous(db, &input.address, &latest)?;
    formats.extend(record.formats.clone());
    let registry = HistoryRegistry {
        trusted: db.trusted,
        previous: latest,
        formats,
        batches: vec![record.batch.clone()],
        ..Default::default()
    };
    let interval = Interval {
        from: anchor,
        to: Position {
            address: input.address.clone(),
            generation: input.generation.clone(),
            version: record.batch.batch_id,
        },
        volume: None,
        publications: vec![],
        definition: None,
        ancestors: vec![],
        history: true,
        breaking: record.batch.breaking,
        lag: db.source_lag,
        batches: registry.summaries(&input.address)?,
    };
    let mut discovery = Discovery {
        version: plan.version,
        plan_id: plan.plan_id.clone(),
        scope: db.scope.clone(),
        capabilities: Capabilities {
            transactions: true,
            atomic_switch: false,
            pinned_reads: true,
            consistent_inputs: true,
        },
        pin: db.archive_pin(fingerprint(&(&registry, &previous))),
        now: stamp / 1000,
        previous,
        intervals: vec![interval],
        history: Some(registry),
    };
    let changes = plan
        .definition
        .schema_changes(&discovery, "snowflake")
        .map_err(|_| PublishError::Rejected)?;
    let registry = discovery.history.as_mut().ok_or("missing history")?;
    if changes
        .iter()
        .any(|change| change.decision == SchemaDecision::Incompatible)
    {
        return Err(PublishError::Rejected.into());
    }
    let mut pending = changes
        .iter()
        .filter(|change| change.decision == SchemaDecision::Stop)
        .map(|change| change.id.clone())
        .collect::<Vec<_>>();
    if !pending.is_empty() {
        let ids = pending
            .iter()
            .map(|id| lit(id))
            .collect::<Vec<_>>()
            .join(",");
        for row in db.query(&format!("SELECT ID FROM _TQ_APPROVALS WHERE ID IN ({ids})"))? {
            let id = row
                .first()
                .and_then(Option::as_ref)
                .ok_or("missing approval")?;
            if !pending.contains(id) || !registry.confirmations.insert(id.clone()) {
                return Err("server: ambiguous schema approval".into());
            }
        }
        pending.retain(|id| !registry.confirmations.contains(id));
    }
    let mut p = Program::default();
    p.check_views(&checks);
    if db.trusted {
        // A stage may have paused or replaced the writer after planning.
        // Lock before the predecessor check and keep it through COMMIT.
        p.serialize();
        p.require(format!("SELECT COUNT(*)=1 AND MAX(OWNER_ID)={} AND MAX(PARSE_JSON(BODY):revision::NUMBER)={rev} FROM _TQ_SERVER",lit(&state::owner(db,req.project))));
    } else {
        p.require(guard_sql(req.source, req.generation));
    }
    if let Some(claim) = proof {
        p.require(claim);
    }
    if !pending.is_empty() {
        if !offered {
            let at = record.batch.published_at * 1000
                + u64::from(record.batch.published_at_nanos / 1_000_000);
            p.dml(format!(
                "INSERT INTO _TQ_OFFERS (ID,STAMP_MS) VALUES ({},{at})",
                lit(&offer_id)
            ));
            p.affected(1);
            db.limit_start(&mut p)?;
            let rows = db
                .query(&p.server_transaction()?)
                .map_err(|_| PublishError::Unresolved(db.uncertainty_seconds()))?;
            if rows != [vec![Some("committed".to_owned())]] {
                return Err("schema proposal could not be pinned".into());
            }
        }
        return Err(PublishError::ApprovalRequired(pending).into());
    }
    for id in &registry.confirmations {
        p.require(format!(
            "SELECT COUNT(*)=1 FROM _TQ_APPROVALS WHERE ID={}",
            lit(id)
        ));
    }

    let checks = jobs(&plan, &input.generation, registry)?;
    if checks.jobs.is_empty() || checks.jobs.iter().any(|job| !program::one_query(&job.sql)) {
        return Err("invalid delivery jobs".into());
    }
    let mut bound = plan;
    bound.jobs = checks.jobs;
    bound.schema_changes = bound.definition.schema_changes(&discovery, "snowflake")?;
    bound.request.discovery = Some(discovery);
    bound.seal();
    bound.validate()?;
    for address in others.into_iter().filter(|_| !db.trusted) {
        p.require(format!(
            r#"NOT EXISTS (SELECT 1 FROM {} WHERE "_batch_id"={})"#,
            table(&address),
            record.batch.batch_id
        ));
    }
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
    let manifest = match draft::get(db, req.source, req.batch.batch_id) {
        Ok(Some(saved)) => saved,
        _ if response.is_err() => {
            return Err(PublishError::Unresolved(db.uncertainty_seconds()).into())
        }
        _ => return Err("unknown publication outcome".into()),
    };
    if manifest.batch != record.batch {
        return Err("server: another delivery occupied the same number".into());
    }
    replay(db, req, &manifest, Some(&record))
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
) -> Result<HistoryBatch> {
    guarded_run(db, req, planner, None)
}

enum Delivery {
    Published(HistoryBatch),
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
    if let Some(original) = draft::get(db, req.source, req.batch.batch_id)? {
        return replay(db, req, &original, None).map(Delivery::Published);
    }
    Ok(Delivery::New(Box::new(NewDelivery { rev, stamp, status })))
}

// Only the two pair checks have a payload-free projection. Keep every other
// sample private, including malformed or truncated diagnostics.
fn check_error(req: &Request, message: &str, key_width: usize) -> PublishError {
    let Some(json) = message.strip_prefix("check: pair ") else {
        return PublishError::Rejected;
    };
    let Ok(mut pair) =
        serde_json::from_str::<typeql_protocol::refresh::publish::PairConflict>(json)
    else {
        return PublishError::Rejected;
    };
    let scalar = |v: &serde_json::Value| v.is_string() || v.is_number() || v.is_boolean();
    if pair.pair_conflict != 1
        || pair.new_batch != req.batch.batch_id
        || pair.new_id.len() != key_width
        || !pair.new_id.iter().all(scalar)
        || !scalar(&pair.new_revision)
    {
        return PublishError::Rejected;
    }
    // The model uses a physical address. Report the external source whose
    // batch was fenced by this request, including any contextual alias.
    pair.source = req.source.to_owned();
    PublishError::RepeatedPair(Box::new(pair.violation()))
}

fn guarded_run(
    db: &mut Db,
    req: &Request,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
    proof: Option<&str>,
) -> Result<HistoryBatch> {
    if !req.valid() {
        return Err(PublishError::Rejected.into());
    }
    let delivery = match inspect(db, req)? {
        Delivery::Published(batch) => return Ok(batch),
        Delivery::New(delivery) => delivery,
    };
    submit(db, req, *delivery, proof, planner)
}

/// Check a predecessor after an interrupted synchronous correction. A
/// competing release or changed raw rows invalidate this observation.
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
    let Some(batch) = draft::get(&db, source, batch_id)? else {
        return Ok(false);
    };
    let request = Request {
        project,
        source,
        generation,
        batch: &batch.batch,
    };
    guard(&db, &request)?;
    replay(&db, &request, &batch, None)?;
    Ok(true)
}

pub(crate) fn publish_claimed(
    scope: &AccessScope,
    req: &Request,
    planner: impl FnMut(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
    id: &str,
    token: &str,
) -> std::result::Result<HistoryBatch, PublishError> {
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
) -> Result<HistoryBatch> {
    let proof = super::queue::proof(db, req.project, id, token)?;
    guarded_run(db, req, planner, Some(&proof))
}

/// The planner must use the trusted build at the given journal position. The
/// callback runs on the server and is never part of a loader's wire format.
pub fn publish(
    scope: &AccessScope,
    request: &Request,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
) -> std::result::Result<HistoryBatch, PublishError> {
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

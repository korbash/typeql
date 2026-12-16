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
pub(super) use receipt::previous_format;
use receipt::{saved, Confirmation, Frontier, Saved};
mod state;
mod writer;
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
    ApprovalRequired(Vec<String>),
    /// No write was attempted or the transaction confirmed its rollback.
    /// The same operation may return to the queue without a recovery fence.
    DeferredDraft,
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
            && self.batch.kind == b.kind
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
        "SELECT COUNT(*)=1 AND MAX(GENERATION)={} AND MAX(PROTOCOL)='locked-v1' FROM _TQ_GUARDS WHERE SOURCE={}",
        lit(generation), lit(source)
    )
}

/// The static proposal and the one-delivery compiler are derived from
/// the same attested build. Neither is supplied by a loader.
pub struct Proposal {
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
    manifest: &HistoryBatch,
    expected: Option<&Confirmation>,
) -> Result<HistoryBatch> {
    let saved = saved(db, req, manifest)?
        .ok_or(PublishError::Conflict)?
        .record;
    if expected.is_some_and(|expected| expected != &saved) {
        return Err("server: changed publication outcome".into());
    }
    if !req.matches(manifest) {
        return Err(PublishError::Conflict.into());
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
    let rows = db.query(&format!(
        "SELECT GENERATION,PROTOCOL,DATE_PART(EPOCH_MILLISECOND, CURRENT_TIMESTAMP()) FROM _TQ_GUARDS WHERE SOURCE={} LIMIT 2",
        lit(req.source)
    ))?;
    let [row] = rows.as_slice() else {
        return Err("server: missing loader guard".into());
    };
    match row.as_slice() {
        [Some(generation), Some(protocol), Some(ms)] if protocol == "locked-v1" => {
            if generation == req.generation {
                Ok(ms.parse()?)
            } else {
                Err(PublishError::Conflict.into())
            }
        }
        _ => Err("server: unsupported loader guard".into()),
    }
}

fn append(
    p: &mut Program,
    db: &Db,
    record: &Confirmation,
    tail: Option<&HistoryBatch>,
    prior: Option<&Saved>,
) -> Result<()> {
    let batch = &record.batch;
    let registry = table(&db.registry);
    let source = lit(&record.input.address.scan());
    let id = batch.batch_id;
    let versions = batch.parts.iter().map(|p| p.version).collect::<Vec<_>>();
    let parts = lit(&serde_json::to_string(&versions)?);
    let kind = match batch.kind {
        BatchKind::Snapshot => "snapshot",
        BatchKind::Delta => "delta",
    };
    let instant =
        u128::from(batch.published_at) * 1_000_000_000 + u128::from(batch.published_at_nanos);
    let rows =
        batch
            .parts
            .iter()
            .map(|part| {
                format!(
        "SELECT {source},{id},{},{},'{kind}',{},TO_TIMESTAMP_TZ({instant},9),{parts},{},{}",
        part.version, part.schema_version, batch.breaking, part.rows, lit(&part.content_hash)
    )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
    // The protected last record and the global revision together carry
    // the prefix proof. Require this same tail and the absence of a later
    // publication in both relations under the writer lock.
    if let Some(last) = tail {
        let n = last.batch_id;
        let count = last.parts.len();
        p.require(format!(
            "SELECT COUNT(*)={count} AND MAX(BATCH_ID)={n} FROM {registry} WHERE SOURCE={source} AND BATCH_ID>={n}"
        ));
        if let Some(saved) = prior {
            let body = lit(&saved.body);
            p.require(format!(
                "SELECT COUNT(*)=1 AND MAX(BATCH_ID)={n} AND MAX(BODY)={body} FROM _TQ_BATCH_LOG WHERE SOURCE={source} AND BATCH_ID>={n}"
            ));
        } else {
            p.require(format!(
                "SELECT COUNT(*)=0 FROM _TQ_BATCH_LOG WHERE SOURCE={source}"
            ));
        }
    } else {
        p.require(format!(
            "SELECT COUNT(*)=0 FROM {registry} WHERE SOURCE={source}"
        ));
        p.require(format!(
            "SELECT COUNT(*)=0 FROM _TQ_BATCH_LOG WHERE SOURCE={source}"
        ));
    }
    p.dml(format!(
        r#"INSERT INTO {registry} (SOURCE,BATCH_ID,VERSION,SCHEMA_VERSION,KIND,BREAKING,PUBLISHED_AT,PARTS,"ROWS",CONTENT_HASH) {rows}"#
    ));
    p.affected(batch.parts.len());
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

/// Only these outcomes prove that this attempt has made no persistent
/// changes. SQL errors and an unknown commit never carry this marker.
#[derive(Debug)]
struct StaleDraft;
impl std::fmt::Display for StaleDraft {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str("stale: delivery needs a new revision")
    }
}
impl std::error::Error for StaleDraft {}

fn rolled_back(rows: &db::Rows) -> bool {
    matches!(rows.as_slice(), [row] if matches!(row.as_slice(), [Some(message)] if message == program::ROLLED_BACK))
}

fn submit(
    db: &Db,
    req: &Request,
    delivery: NewDelivery,
    proof: Option<&str>,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
) -> Result<HistoryBatch> {
    let NewDelivery {
        rev,
        stamp,
        status,
        tail,
    } = delivery;
    let input = status
        .inputs
        .get(req.source)
        .ok_or(PublishError::Conflict)?;
    if !input.valid(db)
        || input.generation != req.generation
        || input.address.scan() != req.source
        || (input.bootstrap && req.batch.batch_id != 1)
        || (req.batch.batch_id == 1 && req.batch.kind != BatchKind::Snapshot)
        || tail
            .as_ref()
            .map_or(0, |batch| batch.batch_id)
            .checked_add(1)
            != Some(req.batch.batch_id)
    {
        return Err(PublishError::Conflict.into());
    }
    let prior = tail
        .as_ref()
        .map(|batch| saved(db, req, batch))
        .transpose()?
        .flatten();
    let Proposal { plan, jobs } = planner(rev, input, &status)?;
    plan.validate()?;
    if plan.plan_id != input.plan_id
        || (!input.target.is_empty() && input.target != plan.request.target)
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
    let mut frontier = match tail.as_ref() {
        Some(batch) => Frontier::continuation(db, req, &plan.definition, batch, prior.as_ref())?,
        None => Frontier::default(),
    };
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
        frontier: None,
    };
    let possible = plan.definition.on_schema_change == SchemaPolicy::Stop
        && frontier.changes_format(&record.batch);
    let (offer_id, offered) = offer(db, &mut record, stamp, possible)?;
    let mut registry = frontier.registry(db, req, &record, &plan.definition)?;
    let position = Position {
        address: input.address.clone(),
        generation: input.generation.clone(),
        version: record.batch.batch_id,
    };
    let changes = plan
        .definition
        .delivery_changes(&registry, &db.scope, &position, SchemaProfile::Snowflake)
        .map_err(|_| PublishError::Rejected)?;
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
    p.require(guard_sql(req.source, req.generation));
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
            let rows = db.query(&p.server_transaction(rev)?)?;
            if rolled_back(&rows) {
                return Err(StaleDraft.into());
            }
            if rows != [vec![Some("committed".to_owned())]] {
                return Err("schema proposal could not be pinned".into());
            }
        } else {
            db.verify_revision(rev)?;
        }
        return Err(PublishError::ApprovalRequired(pending).into());
    }
    if !registry.confirmations.is_empty() {
        let confirmed = plan.definition.delivery_changes(
            &registry,
            &db.scope,
            &position,
            SchemaProfile::Snowflake,
        )?;
        if confirmed.iter().any(|change| {
            !matches!(
                change.decision,
                SchemaDecision::Compatible | SchemaDecision::Confirmed
            )
        }) {
            return Err("server: stale approval".into());
        }
    }
    for id in &registry.confirmations {
        p.require(format!(
            "SELECT COUNT(*)=1 FROM _TQ_APPROVALS WHERE ID={}",
            lit(id)
        ));
    }

    let accepted = inputs::draft(db, &plan)?;
    let checks = jobs(&plan, &input.generation, &registry)?;
    if checks.jobs.is_empty() || checks.jobs.iter().any(|job| !program::one_query(&job.sql)) {
        return Err("server: invalid delivery jobs".into());
    }
    let mut scratch = Program::default();
    // The queue lock is independent of REV. A former worker must also
    // prove its claim before checking, even if it would otherwise reject.
    if let Some(claim) = proof {
        scratch.require(claim);
    }
    ingest::check_draft(
        &mut scratch,
        db,
        &plan,
        &record.batch,
        &record.formats,
        &checks,
        accepted,
        &others,
    )?;
    frontier.extend(&record)?;
    record.frontier = Some(frontier);
    append(&mut p, db, &record, tail.as_ref(), prior.as_ref())?;
    if db.revision()?.0 != rev {
        return Err(StaleDraft.into());
    }
    let response = db.query(&p.publish_transaction(rev, &scratch)?);
    if let Ok(rows) = response {
        if matches!(rows.as_slice(), [row] if matches!(row.as_slice(), [Some(message)] if message == program::PENDING_REFERENCE))
        {
            return Err(PublishError::DeferredDraft.into());
        }
        if rolled_back(&rows) {
            return Err(StaleDraft.into());
        }
        if matches!(rows.as_slice(), [row] if matches!(row.as_slice(), [Some(message)] if message.starts_with("check: ")))
        {
            // guarded_run verifies REV again before returning a refusal.
            return Err(PublishError::Rejected.into());
        }
    }
    // A definite reply and a lost reply require the same independent
    // readback of exactly this number. Never resubmit the transaction.
    let now = db.revision()?.0;
    let manifest =
        draft::get(db, req.source, req.batch.batch_id)?.ok_or("unknown publication outcome")?;
    if manifest != record.batch {
        return Err("server: another delivery occupied the same number".into());
    }
    let result = replay(db, req, &manifest, Some(&record))?;
    db.verify_revision(now)?;
    Ok(result)
}

fn run(
    db: &mut Db,
    req: &Request,
    planner: impl FnOnce(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
) -> Result<HistoryBatch> {
    guarded_run(db, req, planner, None)
}

/// A publication wakes the scheduler. Its grant, completion and first
/// observation can each move the shared writer revision while a client
/// immediately replays the batch. These retries cover only that read.
/// A queue worker can separately retry a proven, fully rolled-back draft.
const READ_ATTEMPTS: usize = 4;

enum Delivery {
    Published(HistoryBatch),
    New(Box<NewDelivery>),
}

struct NewDelivery {
    rev: u64,
    stamp: u64,
    status: Status,
    tail: Option<HistoryBatch>,
}

fn inspect(db: &mut Db, req: &Request) -> Result<Delivery> {
    let mut observed = None;
    for _ in 0..READ_ATTEMPTS {
        let (rev, state) = match state::snapshot(db, req.project) {
            Err(e) if e.is::<db::RevisionChanged>() => continue,
            outcome => outcome?,
        };
        let status = state.ok_or("server: missing state")?;
        db.set_runs_schema(status.runs_schema.as_deref())?;
        let stamp = match guard(db, req) {
            Ok(ms) => ms,
            Err(error) => {
                db.verify_revision(rev)?;
                return Err(error);
            }
        };
        let tail = draft::tail(db, req.source)?;
        let original = match &tail {
            Some(last) if last.batch_id == req.batch.batch_id => Some(last.clone()),
            Some(last) if last.batch_id > req.batch.batch_id => Some(
                draft::get(db, req.source, req.batch.batch_id)?
                    .ok_or("server: missing earlier delivery")?,
            ),
            _ => None,
        };
        if observed
            .as_ref()
            .is_some_and(|first| Some(first) != original.as_ref())
        {
            // A disappearing or changing published manifest is never a
            // fresh draft, even if a newer revision would allow its number.
            return Err("server: published manifest changed during replay".into());
        }
        let Some(original) = original else {
            return Ok(Delivery::New(Box::new(NewDelivery {
                rev,
                stamp,
                status,
                tail,
            })));
        };
        let result = replay(db, req, &original, None);
        if db.revision()?.0 == rev {
            return result.map(Delivery::Published);
        }
        observed = Some(original);
    }
    Err(db::RevisionChanged.into())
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
    let rev = delivery.rev;
    let outcome = submit(db, req, *delivery, proof, planner);
    if outcome.as_ref().is_err_and(|e| {
        matches!(
            e.downcast_ref::<PublishError>(),
            Some(PublishError::Rejected | PublishError::Conflict)
        )
    }) {
        db.verify_revision(rev)?;
    }
    outcome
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
    let (rev, stored) = state::read(&db, project)?;
    if stored.is_none() {
        return Ok(false);
    }
    let Some(batch) = draft::get(&db, source, batch_id)? else {
        db.verify_revision(rev)?;
        return Ok(false);
    };
    let request = Request {
        project,
        source,
        generation,
        batch: &batch,
    };
    guard(&db, &request)?;
    replay(&db, &request, &batch, None)?;
    db.verify_revision(rev)?;
    Ok(true)
}

/// A recovering attempt first fences the previous owner. If the earlier
/// transaction has entered _TQ_LOCK, the barrier must wait for its outcome.
/// Otherwise that transaction will observe the replacement claim. Never
/// hold the queue lock during a data transaction.
pub(crate) fn publish_claimed(
    scope: &AccessScope,
    req: &Request,
    planner: impl FnMut(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
    id: &str,
    token: &str,
    recovering: bool,
) -> std::result::Result<HistoryBatch, PublishError> {
    state::open(scope)
        .and_then(|mut db| run_claimed(&mut db, req, planner, id, token, recovering))
        .map_err(|e| {
            e.downcast::<PublishError>()
                .map(|v| *v)
                .unwrap_or(PublishError::Unavailable)
        })
}

fn run_claimed(
    db: &mut Db,
    req: &Request,
    mut planner: impl FnMut(u64, &Input, &Status) -> std::result::Result<Proposal, String>,
    id: &str,
    token: &str,
    recovering: bool,
) -> Result<HistoryBatch> {
    let proof = super::queue::proof(db, req.project, id, token)?;
    if recovering {
        let rev = db.revision()?.0;
        let mut fence = Program::default();
        fence.require(proof.clone());
        let rows = db.query(&fence.server_transaction(rev)?)?;
        if rows != [vec![Some("committed".to_owned())]] {
            return Err("server: unconfirmed queue recovery".into());
        }
    }
    let first = guarded_run(db, req, &mut planner, Some(&proof));
    if first.as_ref().is_err_and(|e| e.is::<StaleDraft>()) {
        // Exactly one fresh attempt on this same claim. The transaction
        // checks the token again after acquiring the shared data lock.
        if db.query(&format!("SELECT IFF(({proof}),1,0)"))? != [vec![Some("1".into())]] {
            return Err("server: queue claim changed before retry".into());
        }
        return match guarded_run(db, req, planner, Some(&proof)) {
            // Both attempts proved that they committed nothing. A recovery
            // fence here could invalidate the refresh that changed REV.
            Err(error) if error.is::<StaleDraft>() => Err(PublishError::DeferredDraft.into()),
            other => other,
        };
    }
    first
}

/// The planner must use the trusted build at the given global writer revision. The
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

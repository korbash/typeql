//! Server-side Snowflake ingestion. A trusted service selects a pinned model
//! from the stored contract. HTTP clients supply only a delivery description.
use super::*;
use registry::draft;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod state;
pub use state::{load, save, save_with_inputs, Input};

#[derive(Debug, Eq, PartialEq)]
pub enum PublishError {
    Conflict,
    Rejected,
    ApprovalRequired(Vec<String>),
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

    fn guard(&self) -> String {
        format!(
            "SELECT COUNT(*)=1 AND MAX(GENERATION)={} AND MAX(PROTOCOL)='locked-v1' FROM _TQ_GUARDS WHERE SOURCE={}",
            lit(self.generation), lit(self.source)
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    input: Input,
    batch: HistoryBatch,
    formats: BTreeMap<u64, HistorySchema>,
}

impl Confirmation {
    fn summary(&self) -> Result<Batch> {
        let registry = HistoryRegistry {
            batches: vec![self.batch.clone()],
            formats: self.formats.clone(),
            ..Default::default()
        };
        Ok(registry.summaries(&self.input.address)?.remove(0))
    }
}

/// Check the durable record separately from the supplier's visible manifest.
/// The old contract is authoritative for a retry, even after a release switch.
fn saved(db: &Db, req: &Request, manifest: &HistoryBatch) -> Result<Confirmation> {
    let rows = db.query(&format!(
        "SELECT BODY FROM _TQ_BATCH_LOG WHERE SOURCE={} AND BATCH_ID={}",
        lit(req.source),
        manifest.batch_id
    ))?;
    let [row] = rows.as_slice() else {
        return Err(PublishError::Conflict.into());
    };
    let saved: Confirmation = serde_json::from_str(
        row.first()
            .and_then(Option::as_deref)
            .ok_or("missing saved confirmation")?,
    )?;
    if saved.input.generation != req.generation
        || saved.input.address.scan() != req.source
        || saved.batch != *manifest
    {
        return Err(PublishError::Conflict.into());
    }
    Ok(saved)
}

fn replay(db: &Db, req: &Request, manifest: &HistoryBatch) -> Result<HistoryBatch> {
    let saved = saved(db, req, manifest)?;
    if !req.matches(manifest) {
        return Err(PublishError::Conflict.into());
    }
    let mut measured = manifest.clone();
    let formats =
        draft::measure(db, &saved.input.address, &mut measured)?.ok_or(PublishError::Conflict)?;
    if measured != *manifest || formats != saved.formats {
        return Err(PublishError::Conflict.into());
    }
    Ok(measured)
}

fn guard(db: &Db, req: &Request) -> Result<()> {
    let rows = db.query(&format!(
        "SELECT GENERATION,PROTOCOL FROM _TQ_GUARDS WHERE SOURCE={} LIMIT 2",
        lit(req.source)
    ))?;
    let [row] = rows.as_slice() else {
        return Err("server: missing loader guard".into());
    };
    match row.as_slice() {
        [Some(generation), Some(protocol)] if protocol == "locked-v1" => {
            if generation == req.generation {
                Ok(())
            } else {
                Err(PublishError::Conflict.into())
            }
        }
        _ => Err("server: unsupported loader guard".into()),
    }
}

fn append(p: &mut Program, db: &Db, record: &Confirmation) -> Result<()> {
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
    p.require(format!(
        "SELECT COUNT(DISTINCT BATCH_ID)={id}-1 AND COALESCE(MAX(BATCH_ID),0)={id}-1 FROM {registry} WHERE SOURCE={source}"
    ));
    p.require(format!(
        "SELECT COUNT(*)=0 FROM _TQ_BATCH_LOG WHERE SOURCE={source} AND BATCH_ID={id}"
    ));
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
fn offer(db: &Db, record: &mut Confirmation) -> Result<(String, bool)> {
    let id = fingerprint(&(&record.input, &record.batch, &record.formats));
    let times = db.query(&format!(
        "SELECT STAMP_MS FROM _TQ_OFFERS WHERE ID={}",
        lit(&id)
    ))?;
    let (ms, exists) = match times.as_slice() {
        [] => (db.revision()?.1, false),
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
    rev: u64,
    input: Input,
    mut prefix: Vec<HistoryBatch>,
    mut planner: impl FnMut(&Input, Option<Discovery>) -> std::result::Result<RefreshPlan, String>,
) -> Result<HistoryBatch> {
    if input.generation != req.generation
        || input.address.scan() != req.source
        || (input.bootstrap && req.batch.batch_id != 1)
        || (req.batch.batch_id == 1 && req.batch.kind != BatchKind::Snapshot)
        || req.batch.batch_id != prefix.len() as u64 + 1
    {
        return Err(PublishError::Conflict.into());
    }
    let plan = planner(&input, None)?;
    plan.validate()?;
    if plan.plan_id != input.plan_id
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
    let mut batch = req.batch.clone();
    batch.published_at = 0;
    batch.published_at_nanos = 0;
    let formats = draft::measure(db, &input.address, &mut batch)?.ok_or(PublishError::Rejected)?;
    if !req.matches(&batch) {
        return Err(PublishError::Rejected.into());
    }
    for format in formats.values() {
        plan.definition
            .validate_history_schema(format, SchemaProfile::Snowflake)
            .map_err(|_| PublishError::Rejected)?;
    }
    let mut record = Confirmation {
        input,
        batch,
        formats,
    };
    if record.batch.batch_id == 1 {
        let initial = HistoryRegistry {
            batches: vec![record.batch.clone()],
            formats: record.formats.clone(),
            ..Default::default()
        };
        initial
            .validate_prefix(
                &plan.definition,
                &Position {
                    address: record.input.address.clone(),
                    generation: record.input.generation.clone(),
                    version: 1,
                },
                SchemaProfile::Snowflake,
            )
            .map_err(|_| PublishError::Rejected)?;
    }
    let (offer_id, offered) = offer(db, &mut record)?;
    prefix.push(record.batch.clone());
    let discovery = inputs::discover_with_draft(db, &plan, db.revision()?.1 / 1000, Some(prefix))?;
    check_plan(db, &plan, Some(&discovery))?;
    plan.accept_discovery(&discovery)?;
    let registry = discovery.history.as_ref().ok_or("missing private cut")?;
    let [raw] = discovery.intervals.as_slice() else {
        return Err("expected one raw interval".into());
    };
    if raw.batches.last() != Some(&record.summary()?) {
        return Err("changed private delivery".into());
    }
    // Ordinary discovery compares accepted batches against _TQ_RUNS. Also
    // verify every not-yet-consumed publication against its original log.
    for (published, summary) in registry.batches.iter().zip(&raw.batches) {
        if published.batch_id != record.batch.batch_id
            && saved(db, req, published)?.summary()? != *summary
        {
            return Err(PublishError::Conflict.into());
        }
    }

    let changes = plan.definition.schema_changes(&discovery, "snowflake")?;
    if changes
        .iter()
        .any(|change| change.decision == SchemaDecision::Incompatible)
    {
        return Err(PublishError::Rejected.into());
    }
    let pending = changes
        .iter()
        .filter(|change| change.decision == SchemaDecision::Stop)
        .map(|change| change.id.clone())
        .collect::<Vec<_>>();
    let mut p = Program::default();
    p.require(req.guard());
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

    let bound = planner(&record.input, Some(discovery.clone()))?;
    bound.validate()?;
    if bound.request.discovery.as_ref() != Some(&discovery)
        || bound.compiler != plan.compiler
        || bound.definition != plan.definition
        || bound.request.dialect != plan.request.dialect
        || bound.check_reads != plan.check_reads
        || bound.check_definitions != plan.check_definitions
        || bound.jobs.iter().any(|job| !program::one_query(&job.sql))
    {
        return Err("server: changed Snowflake draft plan".into());
    }
    check_plan(db, &bound, Some(&discovery))?;
    ingest::check_draft(&mut p, &bound)?;
    append(&mut p, db, &record)?;
    db.verify_revision(rev)?;
    let response = db.query(&p.server_transaction(rev)?);
    if let Ok(rows) = response {
        if matches!(rows.as_slice(), [row] if matches!(row.as_slice(), [Some(message)] if message.starts_with("check: ")))
        {
            return Err(PublishError::Rejected.into());
        }
    }
    // Even a "committed" string is insufficient evidence. Read back the
    // immutable confirmation in a new session, just as on a lost response.
    let now = db.revision()?.0;
    let prefix = draft::prefix(db, req.source)?;
    let result = replay(
        db,
        req,
        prefix
            .iter()
            .find(|b| b.batch_id == req.batch.batch_id)
            .ok_or("unknown publication outcome")?,
    )?;
    db.verify_revision(now)?;
    Ok(result)
}

fn run(
    db: &Db,
    req: &Request,
    planner: impl FnMut(&Input, Option<Discovery>) -> std::result::Result<RefreshPlan, String>,
) -> Result<HistoryBatch> {
    if !req.valid() {
        return Err(PublishError::Rejected.into());
    }
    let (rev, state) = state::read(db, req.project)?;
    let mut state = state.ok_or("server: missing state")?;
    guard(db, req)?;
    let prefix = draft::prefix(db, req.source)?;
    if let Some(original) = prefix.iter().find(|b| b.batch_id == req.batch.batch_id) {
        let result = replay(db, req, original);
        db.verify_revision(rev)?;
        return result;
    }
    let input = state
        .inputs
        .remove(req.source)
        .ok_or(PublishError::Conflict)?;
    let outcome = submit(db, req, rev, input, prefix, planner);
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

/// The planner must use the exact trusted build referenced by Input. The
/// callback runs on the server and is never part of a loader's wire format.
pub fn publish(
    scope: &AccessScope,
    request: &Request,
    planner: impl FnMut(&Input, Option<Discovery>) -> std::result::Result<RefreshPlan, String>,
) -> std::result::Result<HistoryBatch, PublishError> {
    state::open(scope)
        .and_then(|db| run(&db, request, planner))
        .map_err(|e| {
            e.downcast::<PublishError>()
                .map(|v| *v)
                .unwrap_or(PublishError::Unavailable)
        })
}

#[cfg(test)]
mod tests;

//! The run log is append-only. A verification is the latest acknowledgement,
//! but only a writing run can prove a particular publication.
use super::*;
use std::rc::Rc;

pub(super) struct Run {
    pub plan: RefreshPlan,
    pub receipt: RefreshReceipt,
    pub hash: String,
    rev: u64,
}

impl Run {
    pub(super) fn decode(
        scope: &AccessScope,
        database: &str,
        row: &[Option<String>],
        lookup: Option<&RecoveryRequest>,
    ) -> Result<Self> {
        let [Some(rev), Some(target), Some(address), Some(generation), Some(version), Some(id), Some(plan), Some(receipt), Some(written), Some(hash)] =
            row
        else {
            return Err("refresh: incomplete Snowflake run archive".into());
        };
        let plan: RefreshPlan = serde_json::from_str(plan)?;
        let receipt: RefreshReceipt = serde_json::from_str(receipt)?;
        let p = &receipt.publication;
        if plan.plan_id != *id
            || plan.request.dialect != "snowflake"
            || plan.definition.target != *target
            || receipt.scope != *scope
            || SchemaProfile::Snowflake.resolved_key(&p.address, database) != *address
            || p.generation != *generation
            || p.version != version.parse::<u64>()?
            || written
                != if plan.action == Action::Verify {
                    "0"
                } else {
                    "1"
                }
            || hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("refresh: inconsistent Snowflake run archive or scope".into());
        }
        receipt.validate_history_evidence()?;
        match lookup {
            Some(request) => request.accept(&plan, &receipt)?,
            None => plan.accept(&receipt)?,
        }
        Ok(Self {
            plan,
            receipt,
            hash: hash.clone(),
            rev: rev.parse()?,
        })
    }

    pub fn bound(&self) -> &Discovery {
        self.plan
            .request
            .discovery
            .as_ref()
            .expect("accepted run is bound")
    }

    pub fn proof(&self) -> AppliedInput {
        let r = &self.receipt;
        AppliedInput {
            publication: r.publication.clone(),
            definition: r.definition.clone(),
            positions: r.positions.clone(),
            read_equations: r.read_equations.clone(),
            order_independent: r.order_independent,
        }
    }
}

fn runs(db: &Db, predicate: &str, lookup: Option<&RecoveryRequest>) -> Result<Vec<Run>> {
    db.query(&format!(
        "SELECT REV, TARGET, ADDRESS, GENERATION, VERSION, PLAN_ID, PLAN, RECEIPT,
                WRITTEN::INTEGER, STATE_HASH
         FROM {} WHERE {predicate} ORDER BY REV",
        db.runs_table()?
    ))?
    .iter()
    .map(|row| Run::decode(&db.scope, &db.database, row, lookup))
    .collect()
}

pub(in super::super) fn replay(
    db: &Db,
    lookup: &RecoveryRequest,
) -> Result<Option<(RefreshPlan, RefreshReceipt)>> {
    if lookup.dialect != "snowflake" || db.scope != lookup.scope {
        return Err("refresh: wrong recovery dialect or scope".into());
    }
    let mut found = runs(
        db,
        &format!("PLAN_ID = {}", lit(&lookup.plan_id)),
        Some(lookup),
    )?;
    let Some(run) = found.pop() else {
        return Ok(None);
    };
    if !found.is_empty() {
        return Err("refresh: ambiguous archived plan ID".into());
    }
    Ok(Some((run.plan, run.receipt)))
}

fn exact(db: &Db, p: &Position) -> Result<Run> {
    let mut found = runs(
        db,
        &format!(
            "WRITTEN AND ADDRESS = {} AND GENERATION = {} AND VERSION = {}",
            lit(&key(db, &p.address)),
            lit(&p.generation),
            p.version,
        ),
        None,
    )?;
    let run = found
        .pop()
        .ok_or("refresh: missing archived input publication")?;
    if !found.is_empty() || run.receipt.publication != *p || run.plan.action == Action::Verify {
        return Err("refresh: conflicting archived input publication".into());
    }
    Ok(run)
}

pub(in super::super) fn prior_input(db: &Db, position: &Position) -> Result<Definition> {
    Ok(exact(db, position)?.receipt.definition)
}

type Delivery = (HistoryBatch, BTreeMap<u64, HistorySchema>);

/// During adoption, an already accepted manifest may predate the server log.
/// Select just the writing runs containing the requested deliveries. JSON
/// paths restrict the lookup; the original sealed plan and its receipt are
/// still validated by Run::decode, including the complete history evidence.
pub(in super::super) fn archived_delivery(
    db: &Db,
    d: &Definition,
    ids: &BTreeSet<u64>,
) -> Result<BTreeMap<u64, Delivery>> {
    let mut found = BTreeMap::new();
    if ids.is_empty() {
        return Ok(found);
    }
    let input = d.input.as_ref().ok_or("missing adoption input")?;
    let history = d.history.as_ref().ok_or("missing adoption history")?;
    let generation = fingerprint(input);
    let intervals = ids.iter().map(|id| format!(
        "{id} BETWEEN GET_PATH(PARSE_JSON(PLAN),'request.discovery.history.batches[0].batch_id')::NUMBER \
         AND GET_PATH(PARSE_JSON(RECEIPT),'positions[0].version')::NUMBER"
    )).collect::<Vec<_>>().join(" OR ");
    let predicate = format!(
        "WRITTEN AND ADDRESS={} AND TARGET={} \
         AND GET_PATH(PARSE_JSON(RECEIPT),'positions[0].generation')::VARCHAR={} \
         AND ({intervals})",
        lit(&key(db, &d.address)),
        lit(&d.target),
        lit(&generation),
    );
    for run in runs(db, &predicate, None)? {
        let prior = &run.receipt.definition;
        if run.plan.action == Action::Verify
            || prior.target != d.target
            || prior.address != d.address
            || prior.input != d.input
            || prior
                .history
                .as_ref()
                .is_none_or(|h| h.identity != history.identity)
            || !matches!(run.receipt.positions.as_slice(), [p] if p.address==*input && p.generation==generation)
        {
            return Err("registry: unrelated adoption archive".into());
        }
        let registry = run
            .bound()
            .history
            .as_ref()
            .ok_or("missing adoption registry")?;
        for batch in registry
            .batches
            .iter()
            .filter(|b| ids.contains(&b.batch_id))
        {
            let mut selected = BTreeMap::new();
            for part in &batch.parts {
                let schema = registry
                    .formats
                    .get(&part.schema_version)
                    .filter(|s| s.version == part.version)
                    .ok_or("missing archived delivery format")?;
                selected.insert(part.schema_version, schema.clone());
            }
            if found
                .insert(batch.batch_id, (batch.clone(), selected))
                .is_some()
            {
                return Err("registry: duplicate adoption archive".into());
            }
        }
    }
    if found.len() != ids.len() {
        return Err("registry: incomplete adoption evidence".into());
    }
    Ok(found)
}

/// A guarded loader never reconstructs the chain. The append-only log and
/// managed tables advance together under the same writer revision.
pub(super) fn head(db: &Db, address: &Address, target: Option<&str>) -> Result<Option<Run>> {
    let location = format!("ADDRESS = {}", lit(&key(db, address)));
    let predicate = match target {
        Some(target) => format!("({location} OR TARGET = {})", lit(target)),
        None => location,
    };
    let mut latest = runs(
        db,
        &format!("{predicate} QUALIFY REV = MAX(REV) OVER ()"),
        None,
    )?;
    let Some(run) = latest.pop() else {
        return Ok(None);
    };
    let definition = &run.receipt.definition;
    if !latest.is_empty()
        || definition.address != *address
        || target.is_some_and(|t| t != definition.target)
    {
        return Err("refresh: moved target or ambiguous Snowflake head".into());
    }
    if run.plan.action == Action::Verify {
        let written = exact(db, &run.receipt.publication)?;
        if run.rev <= written.rev || run.proof() != written.proof() || run.hash != written.hash {
            return Err("refresh: verification changed its publication".into());
        }
    }
    Ok(Some(run))
}

pub(super) struct Archive {
    pub head: Rc<Run>,
    pub writes: Vec<Rc<Run>>,
}

impl Archive {
    pub fn read(db: &Db, address: &Address, target: Option<&str>) -> Result<Option<Self>> {
        let mut predicate = format!("ADDRESS = {}", lit(&key(db, address)));
        if let Some(name) = target {
            predicate.push_str(&format!(" OR TARGET = {}", lit(name)));
        }
        let mut previous: Option<Rc<Run>> = None;
        let mut writes = Vec::new();
        let mut positions = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for run in runs(db, &predicate, None)?.into_iter().map(Rc::new) {
            let receipt = &run.receipt;
            if receipt.definition.address != *address
                || target.is_some_and(|t| t != receipt.definition.target)
                || run.bound().previous.as_ref() != previous.as_ref().map(|r| &r.receipt)
                || previous.as_ref().is_some_and(|r| r.rev >= run.rev)
                || !ids.insert(run.plan.plan_id.clone())
                || (run.plan.action != Action::Verify
                    && !positions.insert(receipt.publication.clone()))
            {
                return Err("refresh: moved target, duplicate or broken publication chain".into());
            }
            if run.plan.action != Action::Verify {
                writes.push(run.clone());
            }
            previous = Some(run);
        }
        let Some(head) = previous else {
            return Ok(None);
        };
        let written = writes.last().ok_or("refresh: missing writing run")?;
        if head.proof() != written.proof() || head.hash != written.hash {
            return Err("refresh: verification changed its publication".into());
        }
        Ok(Some(Self { head, writes }))
    }

    /// The driving plan already lists the exact (possibly lagging) managed
    /// ancestors. Re-read each writing run, never substitute its current head.
    pub fn proofs(&self, db: &Db, evidence: &mut BTreeMap<Position, AppliedInput>) -> Result<()> {
        let root = self.writes.last().expect("verified archive");
        for expected in root.bound().intervals.iter().flat_map(|i| &i.publications) {
            let p = &expected.publication;
            if !evidence.contains_key(p) {
                evidence.insert(p.clone(), exact(db, p)?.proof());
            }
            if &evidence[p] != expected {
                return Err("refresh: input evidence differs from its writing run".into());
            }
        }
        let proof = root.proof();
        if evidence
            .insert(proof.publication.clone(), proof.clone())
            .is_some_and(|old| old != proof)
        {
            return Err("refresh: conflicting root publication".into());
        }
        Ok(())
    }

    pub fn batches(&self, input: &Address) -> Result<BTreeMap<u64, Batch>> {
        let mut batches = BTreeMap::new();
        for run in &self.writes {
            if run.plan.definition.input.as_ref() != Some(input) {
                continue;
            }
            for b in run.bound().intervals.iter().flat_map(|i| &i.batches) {
                if batches
                    .insert(b.batch_id, b.clone())
                    .is_some_and(|old| old != *b)
                {
                    return Err("refresh: incompatible archived delivery".into());
                }
            }
        }
        Ok(batches)
    }
}

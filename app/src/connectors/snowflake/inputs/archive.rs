//! The run log is append-only. A verification is the latest acknowledgement,
//! but only a writing run can prove a particular publication.
use super::*;
use std::rc::Rc;

pub(super) struct Run {
    pub plan: RefreshPlan,
    pub receipt: RefreshReceipt,
    pub hash: String,
    sequence: u64,
}

impl Run {
    pub(super) fn decode(
        scope: &AccessScope,
        database: &str,
        row: &[Option<String>],
        lookup: Option<&RecoveryRequest>,
    ) -> Result<Self> {
        let [Some(sequence), Some(target), Some(address), Some(generation), Some(version), Some(id), Some(plan), Some(receipt), Some(written), Some(hash)] =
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
            sequence: sequence.parse()?,
        })
    }

    pub fn bound(&self) -> Result<&Discovery> {
        self.plan
            .request
            .discovery
            .as_ref()
            .ok_or_else(|| "refresh: unbound accepted run".into())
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

pub(super) fn runs(db: &Db, predicate: &str, lookup: Option<&RecoveryRequest>) -> Result<Vec<Run>> {
    db.query(&format!(
        "SELECT RUN_SEQ, TARGET, ADDRESS, GENERATION, VERSION, PLAN_ID, PLAN, RECEIPT,
                WRITTEN::INTEGER, STATE_HASH
         FROM {} WHERE {predicate} ORDER BY RUN_SEQ",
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

pub(in super::super) fn history_bound(db: &Db, position: &Position, d: &Definition) -> Result<u64> {
    let prior = exact(db, position)?.receipt;
    match prior.positions.as_slice() {
        [input]
            if prior.definition == *d
                && Some(&input.address) == d.input.as_ref()
                && input.generation == fingerprint(&input.address) =>
        {
            Ok(input.version)
        }
        _ => Err("refresh: inconsistent history view cut".into()),
    }
}

pub(in super::super) fn prior_input(db: &Db, position: &Position) -> Result<Definition> {
    Ok(exact(db, position)?.receipt.definition)
}

/// A guarded loader never reconstructs the chain. The append-only log and
/// managed tables advance together in the same transaction.
pub(super) fn head(db: &Db, address: &Address, target: Option<&str>) -> Result<Option<Run>> {
    let location = format!("ADDRESS = {}", lit(&key(db, address)));
    let predicate = match target {
        Some(target) => format!("({location} OR TARGET = {})", lit(target)),
        None => location,
    };
    let mut latest = runs(
        db,
        &format!("{predicate} QUALIFY RUN_SEQ = MAX(RUN_SEQ) OVER ()"),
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
        if run.sequence <= written.sequence
            || run.proof() != written.proof()
            || run.hash != written.hash
        {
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
    pub fn recent(
        db: &Db,
        address: &Address,
        target: Option<&str>,
        from: Option<&Position>,
    ) -> Result<Option<Self>> {
        let Some(last) = head(db, address, target)? else {
            return Ok(None);
        };
        Self::through(db, last, from).map(Some)
    }

    pub fn pinned_history(db: &Db, position: &Position, from: Option<&Position>) -> Result<Self> {
        Self::through(db, exact(db, position)?, from)
    }

    fn through(db: &Db, last: Run, from: Option<&Position>) -> Result<Self> {
        let head = Rc::new(last);
        let to = &head.receipt.publication;
        let mut writes = Vec::new();
        if let Some(from) = from.filter(|p| p.generation == to.generation) {
            for version in from.version.saturating_add(1)..to.version {
                writes.push(Rc::new(exact(
                    db,
                    &Position {
                        version,
                        ..to.clone()
                    },
                )?));
            }
        }
        if head.plan.action == Action::Verify {
            writes.push(Rc::new(exact(db, to)?));
        } else {
            writes.push(head.clone());
        }
        Ok(Self { head, writes })
    }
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
                || run.bound()?.previous.as_ref() != previous.as_ref().map(|r| &r.receipt)
                || previous
                    .as_ref()
                    .is_some_and(|r| r.sequence >= run.sequence)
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
        let root = self.writes.last().ok_or("refresh: empty archive")?;
        for expected in root.bound()?.intervals.iter().flat_map(|i| &i.publications) {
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

    pub fn batches(&self, input: &Address, trusted: bool) -> Result<BTreeMap<u64, Batch>> {
        let mut batches = BTreeMap::new();
        for run in &self.writes {
            if run.plan.definition.input.as_ref() != Some(input) {
                continue;
            }
            // Empty physical parts leave no rows for an independent scan.
            let mut observed = run
                .bound()?
                .history
                .clone()
                .ok_or("missing history evidence")?;
            for batch in &mut observed.batches {
                if trusted {
                    // The trusted log preserves explicit empty parts. Normalize
                    // old runs only after checking the original sealed plan.
                    batch.trust_counts();
                } else {
                    batch.parts.retain(|p| p.rows > 0);
                }
            }
            observed.trusted = trusted;
            for b in &observed.summaries(input)? {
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

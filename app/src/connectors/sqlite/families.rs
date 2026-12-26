//! A delivery is one or more sealed plans sharing the same writer reservation.
//! Each family decodes once into its own uncommitted history. Reference jobs
//! read those histories only after all patches, before any receipt or manifest.
use super::*;

pub(super) fn published(mut receipts: Vec<RefreshReceipt>) -> AdapterResponse {
    if receipts.len() == 1 {
        AdapterResponse::Published(receipts.pop().unwrap())
    } else {
        AdapterResponse::FamiliesPublished(receipts)
    }
}

pub(super) fn replay(db: &Connection, plans: &[RefreshPlan]) -> Result<Option<AdapterResponse>> {
    let mut receipts = Vec::new();
    for plan in plans {
        if let Some(saved) = storage::replay(db, &plan.definition, &plan.plan_id)? {
            plan.accept(&saved)?;
            receipts.push(saved);
        }
    }
    if receipts.is_empty() {
        return Ok(None);
    }
    if receipts.len() != plans.len() {
        return Err("refresh: incomplete joint delivery evidence".into());
    }
    Ok(Some(published(receipts)))
}

// Per-plan staging names can repeat, in particular two sources can both
// deliver batch 1. SQLite drops the temporary indexes with their tables.
fn release_staging(db: &Connection, d: &Definition, input: &Interval) -> Result<()> {
    for stage in [
        Stage::Changed(&d.address),
        Stage::Latest(&d.address),
        Stage::Old,
    ] {
        db.execute(
            &format!("DROP VIEW IF EXISTS temp.{}", quote(&stage.name())),
            [],
        )?;
    }
    db.execute("DROP TABLE temp._tq_delta", [])?;
    let name = Stage::Delivery(input.to.version).name();
    db.execute(&format!("DROP TABLE temp.{}", quote(&name)), [])?;
    Ok(())
}

impl Settings {
    pub(super) fn validate_group(&self, plans: &[RefreshPlan]) -> Result<String> {
        if !self.coordinated {
            return Err(
                "refresh: joint delivery requires TYPEQL_REFRESH_DELIVERY=coordinated".into(),
            );
        }
        let prefix = crate::refresh::validate_delivery(plans)?;
        let first = &plans[0];
        let mut sources = BTreeSet::new();
        let mut destinations = BTreeSet::new();
        let mut families = BTreeSet::new();
        let mut targets = BTreeSet::new();
        for plan in plans {
            let d = &plan.definition;
            let source = d.input.as_ref().ok_or("refresh: missing family input")?;
            let history = d
                .history
                .as_ref()
                .ok_or("refresh: missing family contract")?;
            if !source
                .database
                .eq_ignore_ascii_case(&self.registry.database)
                || d.address.database != first.definition.address.database
                || plan.compiler != first.compiler
                || !sources.insert(source.table.to_ascii_lowercase())
                || !families.insert(&history.identity)
                || !targets.insert(&d.target)
                || !destinations.insert(d.address.table.to_ascii_lowercase())
                || !destinations.insert(d.address.batches().table.to_ascii_lowercase())
            {
                return Err("refresh: conflicting joint delivery sources or destinations".into());
            }
        }
        Ok(prefix)
    }

    // A reference to a family with no published state yet must probe an
    // empty set. An unrelated table, even at the same address, proves nothing.
    fn stage_targets(&self, tx: &Connection, plans: &[RefreshPlan]) -> Result<()> {
        let mut targets = BTreeMap::new();
        for plan in plans {
            let d = &plan.definition;
            let Some(history) = &d.history else { continue };
            for target in &history.targets {
                let address = &target.address;
                let invalid = "refresh: incompatible family reference target";
                if address.database != d.address.database {
                    return Err(invalid.into());
                }
                if let Some(old) = targets.insert(address.table.to_ascii_lowercase(), target) {
                    if old != target {
                        return Err(invalid.into());
                    }
                    continue;
                }
                let owner =
                    if let Some(member) = plans.iter().find(|p| p.definition.address == *address) {
                        Some(member.definition.history.clone().ok_or(invalid)?)
                    } else if let Some((_, head)) = storage::owned_head(tx, address, &self.scope)? {
                        discovery::stored_columns(tx, &head.definition)?;
                        Some(head.definition.history.ok_or(invalid)?)
                    } else {
                        None
                    };
                let query = if let Some(owner) = owner {
                    if !owner.family || owner.key != target.key || owner.identity != target.identity
                    {
                        return Err(invalid.into());
                    }
                    format!("SELECT * FROM {}", table(address))
                } else {
                    let mut fields: Vec<_> = target
                        .key
                        .iter()
                        .map(|name| format!("NULL AS {}", quote(name)))
                        .collect();
                    if fields.is_empty() {
                        fields.push("1".to_owned());
                    }
                    format!("SELECT {} WHERE 0", fields.join(", "))
                };
                let relation = quote(&Stage::At(address).name());
                tx.execute(&format!("CREATE TEMP VIEW {relation} AS {query}"), [])?;
            }
        }
        Ok(())
    }

    pub(super) fn accept_in_transaction(
        &self,
        tx: &Connection,
        plans: &[RefreshPlan],
        start: Instant,
    ) -> Result<Vec<RefreshReceipt>> {
        (self.progress)(Checkpoint::BeforePrepare)?;
        let mut receipts = Vec::with_capacity(plans.len());
        let mut deferred = Vec::new();
        for plan in plans {
            let bound = plan
                .request
                .discovery
                .as_ref()
                .ok_or("missing acceptance cut")?;
            let mut checks = Vec::new();
            receipts.push(self.apply(tx, plan, bound, start, &mut checks)?);
            deferred.push(checks);
            if plans.len() > 1 {
                release_staging(tx, &plan.definition, &bound.intervals[0])?;
            }
        }
        if deferred.iter().any(|checks| !checks.is_empty()) {
            self.stage_targets(tx, plans)?;
        }
        for ((plan, receipt), checks) in plans.iter().zip(&mut receipts).zip(deferred) {
            let d = &plan.definition;
            for index in checks {
                let job = &plan.jobs[index];
                let start = Instant::now();
                jobs::check_row(
                    tx,
                    &job.id,
                    job.sql.trim().trim_end_matches(';'),
                    &d.key,
                    Some(d),
                )?;
                (self.progress)(Checkpoint::JobFinished)?;
                receipt.results.insert(
                    index,
                    JobResult {
                        id: job.id.clone(),
                        rows: 0,
                        duration_us: Some(start.elapsed().as_micros().try_into()?),
                    },
                );
            }
            receipt.completed_at = now()?.as_secs();
            receipt.counters.duration_ms = start.elapsed().as_millis().try_into()?;
            plan.accept(receipt)?;
        }
        for (plan, receipt) in plans.iter().zip(&receipts) {
            let bound = plan
                .request
                .discovery
                .as_ref()
                .ok_or("missing acceptance cut")?;
            self.record_batches(tx, bound, &plan.definition)?;
            storage::save(tx, plan, receipt)?;
        }
        (self.progress)(Checkpoint::BeforeCommit)?;
        let time = now()?.as_secs();
        for plan in plans {
            plan.check_freshness(time)?;
        }
        Ok(receipts)
    }
}

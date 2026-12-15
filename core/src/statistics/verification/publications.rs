//! A receipt is evidence of normalized before/after presence. The size of an
//! input batch, the number of groups and the count of modified slots are not.
use super::*;
use typeql_protocol::refresh::{Action, BatchKind, JobRole, Lineage, SchemaProfile};

#[derive(Clone, Debug, Serialize)]
pub struct TransitionReport {
    pub input: Address,
    pub generation: String,
    pub batch_id: u64,
    pub kind: BatchKind,
    pub operations: u64,
    pub checked: TransitionCheck,
    pub fingerprint: String,
    pub publication: Position,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionCheck {
    AllSteps,
    Reachability,
    Breaking,
    States,
}

#[derive(Default)]
pub(super) struct Counters {
    pub(super) receipts: BTreeMap<String, RefreshReceipt>,
    pub(super) transitions: Vec<TransitionReport>,
    // Compare paths through any common ancestor at the destination slice.
    ancestors: BTreeMap<String, Position>,
    lineage: Option<Lineage>,
    pub(super) profile: Option<SchemaProfile>,
    counts: BTreeMap<ObservationKey, u64>,
    pub(super) observations: Vec<Measurement>,
    completed_at: u64,
}

impl Counters {
    pub(super) fn verify(
        &mut self,
        name: &str,
        publications: &Publications,
        previous: &Chain<'_>,
        interval: &VerificationInterval,
    ) -> Result<()> {
        let first = &publications.from;
        let dialect = publications
            .entries
            .first()
            .ok_or_else(|| missing("empty publication chain"))?
            .plan
            .request
            .dialect
            .as_str();
        let profile = SchemaProfile::try_from(dialect)
            .map_err(|_| missing("unknown verification profile"))?;
        if previous
            .publication_profile
            .or(self.profile)
            .is_some_and(|p| p != profile)
        {
            return Err(missing(
                "publication profile changed within verification chain",
            ));
        }
        self.profile = Some(profile);
        if first.generation.trim().is_empty()
            || first.version == 0
            || address(&first.address.database, &first.address.table) != name
            || publications.to.address != first.address
            || publications.to.generation != first.generation
            || publications.entries.is_empty()
        {
            return Err(missing("publication generation or predecessor changed"));
        }
        let key = ObservationKey::Physical {
            database: first.address.database.clone(),
            table: first.address.table.clone(),
        };
        let mut count = previous
            .report
            .acceptance
            .snapshot
            .get(&key)
            .filter(|_| publications.same_visibility);
        let mut cursor = first;
        let mut prior = previous.receipts.get(name);
        let mut seen = BTreeMap::new();
        let mut last_inputs = None;
        for entry in &publications.entries {
            let Publication { plan, receipt } = entry;
            if let Some(retry) = seen.insert(&plan.plan_id, entry) {
                if retry.plan != *plan || retry.receipt != *receipt {
                    return Err(missing("conflicting refresh retry"));
                }
                continue;
            }
            plan.accept(receipt)
                .map_err(|_| missing("invalid refresh receipt"))?;
            let discovery = plan
                .request
                .discovery
                .as_ref()
                .ok_or_else(|| missing("unbound publication"))?;
            if plan.request.dialect != dialect {
                return Err(missing("publication uses a different verification profile"));
            }
            last_inputs = Some(&discovery.intervals);
            let before = discovery
                .previous
                .as_ref()
                .ok_or_else(|| missing("publication lacks a predecessor"))?;
            if plan.compiler != previous.full.compiler
                || receipt.scope != interval.scope
                || &before.publication != cursor
                || prior.is_some_and(|prior| prior != before)
                || receipt.definition != before.definition
                || receipt.publication.generation != first.generation
                || receipt.publication.address != first.address
                || discovery
                    .intervals
                    .iter()
                    .any(|i| i.from.as_ref() != Some(&i.to) && !i.history)
            {
                return Err(missing("discontinuous or incompatible publication"));
            }
            let c = &receipt.counters;
            if receipt.definition.history.is_some() && (c.deleted != 0 || c.updated != 0) {
                return Err(missing("a history publication must be append-only"));
            }
            if plan.action == Action::Verify {
                if &receipt.publication != cursor
                    || count.is_some_and(|n| n != c.rows_before)
                    || c.inserted != 0
                    || c.deleted != 0
                    || c.updated != 0
                {
                    return Err(missing("verification changed physical data"));
                }
                prior = Some(receipt);
                self.completed_at = self.completed_at.max(receipt.completed_at);
                continue;
            }
            if receipt.predecessor.as_ref() != Some(cursor)
                || cursor.version.checked_add(1) != Some(receipt.publication.version)
                || c.rows_before != before.counters.rows_after
                || c.rows_before
                    .checked_sub(c.deleted)
                    .and_then(|n| n.checked_add(c.inserted))
                    != Some(c.rows_after)
                || count.is_some_and(|n| n != c.rows_before)
            {
                return Err(missing("invalid physical row count or publication gap"));
            }
            if let Some(input) = &receipt.definition.input {
                let source = discovery
                    .intervals
                    .iter()
                    .find(|i| &i.to.address == input)
                    .ok_or_else(|| missing("missing source interval"))?;
                if !plan
                    .jobs
                    .iter()
                    .any(|job| matches!(job.role, JobRole::Check))
                {
                    return Err(missing("missing transition checks"));
                }
                for batch in &source.batches {
                    self.transitions.push(TransitionReport {
                        input: input.clone(),
                        generation: source.to.generation.clone(),
                        batch_id: batch.batch_id,
                        kind: batch.kind,
                        operations: batch.rows,
                        checked: if receipt.definition.history.is_some() {
                            TransitionCheck::States
                        } else {
                            match (batch.breaking, batch.kind) {
                                (true, _) => TransitionCheck::Breaking,
                                (false, BatchKind::Delta) => TransitionCheck::AllSteps,
                                (false, BatchKind::Snapshot) => TransitionCheck::Reachability,
                            }
                        },
                        fingerprint: batch.fingerprint.clone(),
                        publication: receipt.publication.clone(),
                    });
                }
            }
            self.completed_at = self.completed_at.max(receipt.completed_at);
            count = count.map(|_| c.rows_after);
            cursor = &receipt.publication;
            prior = Some(receipt);
        }
        let Some(last) = prior.filter(|_| cursor == &publications.to) else {
            return Err(missing("incomplete publication chain"));
        };
        for position in std::iter::once(cursor)
            .chain(&last.positions)
            .chain(&last.ancestors)
        {
            if self
                .ancestors
                .entry(profile.key(&position.address))
                .or_insert_with(|| position.clone())
                != position
            {
                return Err(missing("mismatched common ancestor"));
            }
        }
        if last_inputs.is_some_and(|inputs| {
            !self
                .lineage
                .get_or_insert_with(|| Lineage::new(profile))
                .compatible(&last.publication.address, inputs, Some(last))
        }) {
            return Err(missing("inconsistent physical input lineage"));
        }
        self.receipts.insert(name.into(), last.clone());
        if let Some(value) = count {
            self.counts.insert(key, value);
        }
        Ok(())
    }

    /// Scoping a mixed summary drops all its observations. Restore the required
    /// full physical size from a proven chain or a separate unfiltered scan.
    /// Logical counters can only come from the remaining full summaries.
    pub(super) fn plan_counts(
        &mut self,
        full: &StatisticsManifest,
        next: &mut StatisticsManifest,
        scoped: &BTreeSet<String>,
    ) -> Result<()> {
        for job in &full.jobs {
            for counter in &job.columns {
                let CounterSource::Observation {
                    key: key @ ObservationKey::Physical { database, table },
                    fingerprint,
                    origin: Origin::FullCount,
                    ..
                } = &counter.source
                else {
                    continue;
                };
                let input = address(database, table);
                let id = format!("physical-{fingerprint}");
                if let Some(value) = self.counts.get(key) {
                    self.observations.push(Measurement {
                        job: id,
                        column: "rows_after".into(),
                        key: key.clone(),
                        fingerprint: fingerprint.clone(),
                        origin: Origin::ExactMetadata,
                        prerequisites: vec![],
                        value: Some(*value),
                        estimated: false,
                        rejection: None,
                    });
                    if job.columns.len() == 1
                        && next
                            .jobs
                            .iter()
                            .any(|j| j.id != job.id && j.inputs.contains_key(&input))
                    {
                        next.jobs.retain(|j| j.id != job.id);
                    }
                } else if scoped.contains(&job.id) {
                    next.jobs.push(Job {
                        id,
                        sql: crate::sql::data_tests::full_count(database, table)?,
                        parameters: vec![],
                        inputs: BTreeMap::from([(input, fingerprint.clone())]),
                        columns: vec![Counter {
                            column: "C0".into(),
                            source: counter.source.clone(),
                        }],
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn check_slice(&self, run: &CompletedRun) -> Result<()> {
        if run.observed_at < self.completed_at
            || !self.receipts.keys().all(|name| pinned(run, name))
        {
            return Err(missing("unconfirmed publication slice"));
        }
        Ok(())
    }
}

//! Validate metadata, never infer data facts from a successful exchange.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn require(valid: bool, message: &'static str) -> Result<(), String> {
    valid.then_some(()).ok_or_else(|| message.into())
}

impl Address {
    fn valid(&self) -> bool {
        !self.database.trim().is_empty() && !self.table.trim().is_empty()
    }
}

impl Definition {
    fn validate(&self) -> Result<(), String> {
        let names = self.slots.iter().map(|s| &s.name).collect::<BTreeSet<_>>();
        require(
            self.address.valid()
                && !self.target.is_empty()
                && !self.domain.is_empty()
                && self.every != Some(0)
                && self.input.is_some() == (self.mode == Mode::Ingest)
                && self.input.as_ref().is_none_or(Address::valid)
                && self.input.as_ref() != Some(&self.address)
                && self.slots.len() == names.len()
                && match self.single_row {
                    Some(_) => self.key.is_empty(),
                    None => !self.key.is_empty() || self.mode != Mode::Ingest,
                }
                && !self.slots.is_empty()
                && self.key.iter().collect::<BTreeSet<_>>().len() == self.key.len()
                && self.key.iter().all(|key| names.contains(key))
                && self
                    .slots
                    .iter()
                    .all(|s| !s.name.is_empty() && !s.ty.is_empty() && !s.formula.is_empty()),
            "invalid refresh definition, key or slots",
        )
    }

    pub(super) fn valid_size(&self, rows: u64) -> bool {
        !self.key.is_empty()
            || (rows <= 1 && (self.single_row != Some(SingleRow::Required) || rows == 1))
    }

    fn validate_counts(&self, counts: &Counters) -> Result<(), String> {
        counts.validate()?;
        // There is only one possible identity. A delete followed by an
        // insertion of that identity is an update or a cancellation.
        require(
            !self.key.is_empty()
                || (counts.rows_before <= 1
                    && self.valid_size(counts.rows_after)
                    && (counts.deleted == 0 || counts.inserted == 0)),
            "inconsistent single-row refresh counters",
        )
    }
}
impl RefreshPlan {
    pub fn validate(&self) -> Result<(), String> {
        let mut copy = self.clone();
        copy.seal();
        require(
            self.version == VERSION && self.plan_id == copy.plan_id,
            "stale or invalid refresh plan",
        )?;
        self.definition.validate()?;
        let req = &self.request;
        let ingest = self.definition.mode == Mode::Ingest;
        require(
            req.target == self.definition.target
                && !self.compiler.is_empty()
                && !req.dialect.is_empty()
                && (!req.full || !ingest)
                && (!req.reset || ingest)
                && req.scope.as_ref().is_none_or(|s| {
                    !s.connection.trim().is_empty()
                        && !s.role.trim().is_empty()
                        && !s.policy.trim().is_empty()
                }),
            "invalid refresh request or access scope",
        )?;
        let mut reads = BTreeSet::new();
        let mut checks = BTreeSet::new();
        require(
            self.reads
                .iter()
                .all(|a| a.valid() && a != &self.definition.address && reads.insert(a))
                && self
                    .check_reads
                    .iter()
                    .all(|(a, _)| reads.contains(a) && checks.insert(a))
                && self
                    .definition
                    .input
                    .as_ref()
                    .is_none_or(|a| reads.contains(a) && !checks.contains(a)),
            "invalid refresh read set",
        )?;
        let mut expected = BTreeSet::new();
        for d in &self.check_definitions {
            d.validate()?;
            require(
                checks.contains(&d.address) && expected.insert(&d.address),
                "unexpected or repeated integrity definition",
            )?;
        }
        for e in &self.read_equations {
            require(
                reads.contains(&e.address)
                    && !checks.contains(&e.address)
                    && !e.formula.is_empty()
                    && !e.fingerprint.is_empty()
                    && e.columns.iter().all(|c| !c.is_empty()),
                "invalid refresh read equation",
            )?;
        }
        let mut ids = BTreeSet::new();
        require(
            self.jobs
                .iter()
                .all(|j| !j.id.is_empty() && ids.insert(&j.id) && !j.sql.trim().is_empty()),
            "invalid or duplicate refresh job",
        )?;
        if let Some(discovery) = &req.discovery {
            self.validate_pins(discovery)?;
            if self.action.executable() {
                self.validate_execution(discovery)?;
            }
        }
        Ok(())
    }

    pub fn accept_discovery(&self, discovery: &Discovery) -> Result<(), String> {
        self.validate()?;
        require(
            self.request.discovery.is_none() && self.plan_id == discovery.plan_id,
            "discovery does not match the static plan",
        )?;
        self.validate_pins(discovery)
    }

    fn validate_pins(&self, discovery: &Discovery) -> Result<(), String> {
        require(
            discovery.version == VERSION
                && self.request.scope.as_ref() == Some(&discovery.scope)
                && !discovery.pin.trim().is_empty()
                && !discovery.plan_id.is_empty(),
            "refresh discovery version, scope or pin mismatch",
        )?;
        let target = &self.definition.address;
        if let Some(previous) = &discovery.previous {
            previous.definition.validate()?;
            require(
                previous.version == VERSION
                    && previous.scope == discovery.scope
                    && previous.definition.target == self.definition.target
                    && previous.definition.address == *target
                    && previous.publication.address == *target
                    && previous.publication.version > 0
                    && !previous.publication.generation.is_empty()
                    && previous.completed_at <= discovery.now
                    && !previous.plan_id.is_empty(),
                "invalid prior refresh publication",
            )?;
            previous.definition.validate_counts(&previous.counters)?;
            unique_positions(&previous.positions, target)?;
            unique_positions(&previous.ancestors, target)?;
            require(
                !previous
                    .positions
                    .iter()
                    .any(|p| previous.ancestors.iter().any(|a| a.address == p.address)),
                "ambiguous prior refresh lineage",
            )?;
        }
        let mut reads: BTreeSet<_> = self
            .reads
            .iter()
            .filter(|a| !self.check_reads.iter().any(|(check, _)| check == *a))
            .collect();
        let mut lineage = BTreeMap::new();
        let mut proofs = BTreeMap::new();
        for interval in &discovery.intervals {
            let address = &interval.to.address;
            let previous = discovery
                .previous
                .as_ref()
                .and_then(|r| r.positions.iter().find(|p| p.address == *address));
            require(
                reads.remove(address)
                    && interval.from.as_ref() == previous
                    && previous.is_none_or(|p| {
                        p.generation != interval.to.generation || p.version <= interval.to.version
                    }),
                "refresh input predecessor mismatch or regression",
            )?;
            require(
                interval
                    .volume
                    .as_ref()
                    .is_none_or(|v| v.matches(interval, &discovery.scope)),
                "input volume does not match the pinned scope, publication or journal interval",
            )?;
            unique_positions(&interval.ancestors, address)?;
            validate_publications(interval, &mut proofs)?;
            for p in std::iter::once(&interval.to).chain(&interval.ancestors) {
                require(
                    p.address != *target
                        && p.address.valid()
                        && !p.generation.trim().is_empty()
                        && lineage.insert(&p.address, p).is_none_or(|other| other == p),
                    "inconsistent refresh ancestor or cyclic read",
                )?;
            }
            if self.definition.input.as_ref() == Some(address) {
                validate_registry(interval)?;
            } else {
                require(
                    interval.batches.is_empty(),
                    "unexpected raw batches on state input",
                )?;
                if let Some(definition) = &interval.definition {
                    definition.validate()?;
                    require(
                        definition.address == *address,
                        "input definition address mismatch",
                    )?;
                }
            }
        }
        require(reads.is_empty(), "missing refresh input position")
    }

    // The compiler proves which projections depend on each missing input.
    // The wire contract checks that every gap has an exact address, a
    // retained source for keys and explicit candidate jobs for all backfills.
    fn sufficient_history(&self, discovery: &Discovery) -> bool {
        let mut gaps = BTreeSet::new();
        let mut comparable = false;
        for input in &discovery.intervals {
            let Some(from) = &input.from else {
                return false;
            };
            if from.generation == input.to.generation && (from == &input.to || input.history) {
                comparable = true;
            } else if input.history
                || (input.definition.is_some() && from.generation != input.to.generation)
            {
                return false;
            } else {
                gaps.insert(&input.to.address);
            }
        }
        if gaps.is_empty() {
            return self.migration.missing_history.is_empty();
        }
        let candidates = self
            .jobs
            .iter()
            .filter_map(|job| match &job.role {
                JobRole::Candidates { slot } => Some(slot.as_deref()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        comparable
            && !self.definition.key.is_empty()
            && candidates.contains(&None)
            && self.migration.missing_history.iter().all(|(input, slots)| {
                gaps.remove(input)
                    && !slots.is_empty()
                    && slots.iter().collect::<BTreeSet<_>>().len() == slots.len()
                    && slots.iter().all(|slot| {
                        !self.definition.key.contains(slot)
                            && self.migration.backfill.contains(slot)
                            && candidates.contains(&Some(slot.as_str()))
                    })
            })
            && gaps.is_empty()
    }

    fn validate_execution(&self, discovery: &Discovery) -> Result<(), String> {
        let c = &discovery.capabilities;
        require(
            c.pinned_reads && c.consistent_inputs && (c.transactions || c.atomic_switch),
            "executor cannot pin and atomically publish this refresh",
        )?;
        let source = self.definition.input.is_some();
        let previous = discovery.previous.as_ref();
        let changed = discovery
            .intervals
            .iter()
            .any(|i| i.from.as_ref() != Some(&i.to));
        let allowed = match self.action {
            Action::Initial => !source && previous.is_none(),
            Action::Ingest => {
                source
                    && !self.request.reset
                    && previous.is_none_or(|r| {
                        self.definition.input == r.definition.input
                            && (!changed || self.definition.contract == r.definition.contract)
                    })
            }
            Action::Reset => previous.is_some_and(|r| {
                if source {
                    self.request.reset
                        && r.definition.input.is_some()
                        && r.definition.input != self.definition.input
                } else {
                    self.request.full
                }
            }),
            Action::Full => !source && (self.request.full || self.definition.mode == Mode::Full),
            Action::Incremental => {
                !source
                    && previous.is_some()
                    && self.sufficient_history(discovery)
                    && !self.request.full
                    && self.definition.mode == Mode::Incremental
            }
            Action::Verify => {
                !changed
                    && !self.request.reset
                    && !self.request.full
                    && previous.is_some_and(|r| {
                        r.definition == self.definition
                            && r.positions.len() == discovery.intervals.len()
                            && r.ancestors.iter().eq(ancestors(discovery))
                    })
            }
            _ => false,
        };
        require(allowed, "invalid refresh action for this boundary")?;
        if self.action == Action::Verify {
            return require(self.jobs.is_empty(), "verification cannot write");
        }
        let mut checked = false;
        let mut patches = vec![];
        for job in &self.jobs {
            match &job.role {
                JobRole::Check => checked = true,
                JobRole::Candidates { slot } => {
                    require(
                        slot.as_ref()
                            .is_none_or(|s| self.definition.slots.iter().any(|t| t.name == *s)),
                        "unknown candidate slot",
                    )?;
                }
                JobRole::Patch { batch } => {
                    require(!source || checked, "missing validation before source patch")?;
                    checked = false;
                    patches.push(*batch);
                }
            }
        }
        if source {
            if self.definition.single_row.is_some() {
                for (i, job) in self.jobs.iter().enumerate() {
                    if matches!(job.role, JobRole::Patch { .. }) {
                        require(
                            self.jobs
                                .get(i + 1)
                                .is_some_and(|j| matches!(j.role, JobRole::Check)),
                            "missing single-row state check after source patch",
                        )?;
                    }
                }
            }
            let input = discovery
                .intervals
                .iter()
                .find(|i| Some(&i.to.address) == self.definition.input.as_ref())
                .ok_or("missing source interval")?;
            require(
                input.to.version > 0
                    && patches
                        .iter()
                        .copied()
                        .eq(input.batches.iter().map(|b| Some(b.batch_id))),
                "source patch order does not match the batch registry",
            )
        } else {
            require(patches == [None], "expected one derived patch")
        }
    }

    /// A preview only establishes observed age at discovery. Recheck at
    /// publication, including time queued and spent executing SQL.
    pub fn check_freshness(&self, at: u64) -> Result<(), String> {
        if self.definition.input.is_some() {
            return Ok(());
        }
        let Some(limit) = self.definition.max_lag else {
            return Ok(());
        };
        let d = self
            .request
            .discovery
            .as_ref()
            .ok_or("missing bound refresh plan")?;
        let elapsed = at
            .checked_sub(d.now)
            .ok_or("refresh: publication predates discovery")?;
        require(
            d.intervals.iter().all(|i| {
                i.lag
                    .and_then(|age| age.checked_add(elapsed))
                    .is_some_and(|age| age <= limit)
            }),
            "stale: observed lag unknown or exceeds max_lag at publication",
        )
    }

    pub fn accept(&self, receipt: &RefreshReceipt) -> Result<(), String> {
        self.validate()?;
        let d = self
            .request
            .discovery
            .as_ref()
            .ok_or("cannot accept a static refresh plan")?;
        require(
            self.action.executable()
                && receipt.version == VERSION
                && self.plan_id == receipt.plan_id
                && receipt.scope == d.scope
                && receipt.definition == self.definition
                && receipt.read_equations == self.read_equations
                && receipt.completed_at >= d.now
                && receipt.publication.address == self.definition.address
                && !receipt.publication.generation.is_empty(),
            "refresh receipt does not match the bound plan",
        )?;
        self.check_freshness(receipt.completed_at)?;
        let prior = d.previous.as_ref().map(|r| &r.publication);
        let reset = self.action == Action::Reset;
        require(
            receipt.predecessor.as_ref() == prior
                && match (prior, self.action) {
                    (Some(p), Action::Verify) => receipt.publication == *p,
                    (Some(p), Action::Reset) => {
                        receipt.publication.version == 1
                            && receipt.publication.generation != p.generation
                    }
                    (Some(p), _) => {
                        receipt.publication.generation == p.generation
                            && p.version.checked_add(1) == Some(receipt.publication.version)
                    }
                    (None, _) => receipt.publication.version == 1,
                },
            "invalid refresh predecessor, generation or version",
        )?;
        require(
            receipt
                .positions
                .iter()
                .eq(d.intervals.iter().map(|i| &i.to))
                && receipt.ancestors.iter().eq(ancestors(d))
                && receipt.breaking == d.intervals.iter().any(|i| i.breaking),
            "receipt input positions, ancestry or breaking marker mismatch",
        )?;
        let counts = &receipt.counters;
        self.definition.validate_counts(counts)?;
        let before = if reset {
            0
        } else {
            d.previous.as_ref().map_or(0, |p| p.counters.rows_after)
        };
        let operations = d
            .intervals
            .iter()
            .flat_map(|i| &i.batches)
            .try_fold(0_u64, |sum, b| sum.checked_add(b.rows));
        require(
            counts.rows_before == before
                && operations == Some(counts.operations)
                && (!matches!(self.action, Action::Initial | Action::Full | Action::Reset)
                    || counts.written == counts.rows_after)
                && (self.action != Action::Verify || (counts.written == 0 && counts.deleted == 0)),
            "inconsistent refresh operation or prior row count",
        )?;
        require(
            receipt.results.len() == self.jobs.len(),
            "incomplete refresh job results",
        )?;
        if matches!(self.action, Action::Ingest | Action::Incremental)
            && self.migration.added.is_empty()
        {
            require(
                counts.inserted.checked_add(counts.updated) == Some(counts.written),
                "physical writes do not match changes",
            )?;
        }
        // Patches contain distinct changed keys, not operations. Between
        // snapshots the executor reports no intermediate table size, so
        // propagate its possible range through every individual patch.
        let mut batches = d.intervals.iter().flat_map(|i| &i.batches);
        let (mut minimum, mut maximum) = (before, before);
        let mut source_patches = 0u64;
        let mut largest_patch = 0u64;
        for (job, result) in self.jobs.iter().zip(&receipt.results) {
            require(job.id == result.id, "mismatched refresh job result")?;
            match &job.role {
                JobRole::Check => {
                    require(result.rows == 0, "cannot publish failed refresh checks")?
                }
                JobRole::Patch { batch: None } => require(
                    Some(result.rows) == counts.written.checked_add(counts.deleted),
                    "inconsistent refresh patch count",
                )?,
                JobRole::Patch { batch: Some(_) } => {
                    // validate_execution already matched each patch to the
                    // registry in order, even across intervening check jobs.
                    let batch = batches.next().ok_or("missing patch batch")?;
                    let patched = result.rows;
                    require(
                        !self.definition.key.is_empty() || patched <= 1,
                        "multiple changes for the single-row key",
                    )?;
                    // At most one insertion/deletion per changed key. When
                    // patched > maximum, the excess keys must be insertions.
                    minimum = minimum
                        .saturating_sub(patched)
                        .max(patched.saturating_sub(maximum));
                    maximum = maximum.saturating_add(patched);
                    match batch.kind {
                        BatchKind::Delta => {
                            require(patched <= batch.rows, "delta patch exceeds operations")?
                        }
                        BatchKind::Snapshot => {
                            // Includes the upper bound patched <= old + new,
                            // and forces patched == new on an empty base.
                            require(
                                (minimum..=maximum).contains(&batch.rows),
                                "impossible snapshot patch count",
                            )?;
                            minimum = batch.rows;
                            maximum = batch.rows;
                        }
                    }
                    if self.definition.key.is_empty() {
                        maximum = maximum.min(1);
                        if self.definition.single_row == Some(SingleRow::Required) {
                            minimum = minimum.max(1);
                        }
                        require(minimum <= maximum, "impossible single-row batch state")?;
                    }
                    largest_patch = largest_patch.max(patched);
                    source_patches = source_patches
                        .checked_add(patched)
                        .ok_or("source patch count overflow")?;
                }
                _ => {}
            }
        }
        // Each cancellation in the largest patch requires at least one
        // other patch to the same key. With one batch the net change must
        // therefore equal its patch size exactly.
        if self.definition.input.is_some() {
            let least_changes = largest_patch.saturating_sub(source_patches - largest_patch);
            require(
                (minimum..=maximum).contains(&counts.rows_after)
                    && counts
                        .inserted
                        .checked_add(counts.updated)
                        .and_then(|n| n.checked_add(counts.deleted))
                        .is_some_and(|n| (least_changes..=source_patches).contains(&n)),
                "inconsistent source size or net change count",
            )?;
        }
        Ok(())
    }
}

/// Validate a flat, exact proof of the pinned cut. Only positions, definitions
/// and read equations cross this boundary. A reachability count also catches
/// cycles without recursively walking untrusted adapter data.
fn validate_publications<'a>(
    interval: &'a Interval,
    shared: &mut BTreeMap<&'a Position, &'a AppliedInput>,
) -> Result<(), String> {
    let Some(definition) = &interval.definition else {
        return require(
            interval.publications.is_empty() && interval.ancestors.is_empty(),
            "unmanaged refresh input has publication evidence",
        );
    };
    let mut incoming = std::iter::once(&interval.to)
        .chain(&interval.ancestors)
        .map(|p| (p, 0_usize))
        .collect::<BTreeMap<_, _>>();
    let mut nodes = BTreeMap::new();
    for applied in &interval.publications {
        let p = &applied.publication;
        applied.definition.validate()?;
        unique_positions(&applied.positions, &p.address)?;
        require(
            p.version > 0
                && applied.definition.address == p.address
                && incoming.contains_key(p)
                && nodes.insert(p, applied).is_none()
                && shared
                    .insert(p, applied)
                    .is_none_or(|other| other == applied),
            "invalid, repeated or inconsistent managed publication",
        )?;
        let direct = applied
            .positions
            .iter()
            .map(|pos| &pos.address)
            .collect::<BTreeSet<_>>();
        require(
            applied
                .definition
                .input
                .as_ref()
                .is_none_or(|raw| direct.len() == 1 && direct.contains(raw))
                && applied.read_equations.iter().all(|e| {
                    direct.contains(&e.address)
                        && !e.formula.is_empty()
                        && !e.fingerprint.is_empty()
                        && e.columns.iter().all(|name| !name.is_empty())
                }),
            "applied equation does not match the recorded input positions",
        )?;
        for input in &applied.positions {
            *incoming
                .get_mut(input)
                .ok_or("publication uses an unpinned input")? += 1;
        }
    }
    require(
        nodes
            .get(&interval.to)
            .is_some_and(|node| node.definition == *definition)
            && incoming[&interval.to] == 0,
        "missing or conflicting root publication",
    )?;
    let mut ready = vec![&interval.to];
    let mut reached = 0;
    while let Some(p) = ready.pop() {
        reached += 1;
        if let Some(node) = nodes.get(p) {
            for input in &node.positions {
                let count = incoming
                    .get_mut(input)
                    .ok_or("unreachable publication input")?;
                *count -= 1;
                if *count == 0 {
                    ready.push(input);
                }
            }
        }
    }
    require(
        reached == incoming.len(),
        "incomplete, unrelated or cyclic publication evidence",
    )
}

fn ancestors(discovery: &Discovery) -> BTreeSet<&Position> {
    discovery
        .intervals
        .iter()
        .flat_map(|i| &i.ancestors)
        .filter(|a| {
            !discovery
                .intervals
                .iter()
                .any(|i| i.to.address == a.address)
        })
        .collect()
}

fn unique_positions(positions: &[Position], excluded: &Address) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    require(
        positions.iter().all(|p| {
            p.address.valid()
                && p.address != *excluded
                && !p.generation.trim().is_empty()
                && seen.insert(&p.address)
        }),
        "invalid, cyclic or duplicate refresh position",
    )
}

fn validate_registry(interval: &Interval) -> Result<(), String> {
    let version = interval.from.as_ref().map_or(0, |p| p.version);
    require(
        interval.definition.is_none()
            && interval.ancestors.is_empty()
            && interval
                .from
                .as_ref()
                .is_none_or(|p| p.generation == interval.to.generation),
        "invalid raw input generation",
    )?;
    if !interval.batches.is_empty() {
        validate_batches(version, &interval.batches)?;
    }
    require(
        interval.batches.last().map_or(version, |b| b.batch_id) == interval.to.version
            && interval.breaking == interval.batches.iter().any(|b| b.breaking),
        "incomplete batches or breaking marker mismatch",
    )
}

/// Validate the continuous raw registry prefix before building or applying SQL.
pub fn validate_batches(mut version: u64, batches: &[Batch]) -> Result<(), String> {
    require(
        version != 0 || !batches.is_empty(),
        "initial snapshot is missing",
    )?;
    for batch in batches {
        require(
            version.checked_add(1) == Some(batch.batch_id)
                && (version > 0 || batch.kind == BatchKind::Snapshot)
                && !batch.fingerprint.trim().is_empty(),
            "refresh requires a contiguous registry starting with a snapshot",
        )?;
        version = batch.batch_id;
    }
    Ok(())
}

impl Counters {
    fn validate(&self) -> Result<(), String> {
        let retained = self
            .rows_before
            .checked_sub(self.deleted)
            .ok_or("invalid refresh delete count")?;
        require(
            retained.checked_add(self.inserted) == Some(self.rows_after)
                && self.updated <= retained
                && self.written <= self.rows_after
                && self
                    .updated
                    .checked_add(self.inserted)
                    .is_some_and(|v| v <= self.written),
            "inconsistent refresh counters",
        )
    }
}

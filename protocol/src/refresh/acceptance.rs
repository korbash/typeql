//! Validate metadata, never infer data facts from a successful exchange.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) mod release;

pub(super) fn require(valid: bool, message: &'static str) -> Result<(), String> {
    valid.then_some(()).ok_or_else(|| message.into())
}

mod lineage;
pub use lineage::Lineage;

impl Address {
    pub(super) fn valid(&self) -> bool {
        !self.database.trim().is_empty() && !self.table.trim().is_empty()
    }
}

impl Definition {
    /// Also validate an independently loaded projection before SQL binding.
    pub fn validate(&self) -> Result<(), String> {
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
                && (!self.key.is_empty() || self.single_row.is_some() || self.mode != Mode::Ingest)
                && !self.slots.is_empty()
                && self.key.iter().collect::<BTreeSet<_>>().len() == self.key.len()
                && self.key.iter().all(|key| names.contains(key))
                && self.fixed_key_role.as_ref().is_none_or(|role| {
                    !self.key.is_empty() && self.single_row.is_none() && !role.trim().is_empty()
                })
                && self
                    .slots
                    .iter()
                    .all(|s| !s.name.is_empty() && !s.ty.is_empty() && !s.formula.is_empty()),
            "invalid refresh definition, key or slots",
        )?;
        require(
            self.key_proof.is_none()
                || self
                    .slots
                    .iter()
                    .any(|slot| self.key_identity(slot).is_some()),
            "invalid scalar key proof or mismatched key slot",
        )?;
        if let Some(history) = &self.history {
            history.validate(self)?;
        }
        require(
            self.input.is_some() == self.history.is_some(),
            "changes requires a complete history",
        )?;
        Ok(())
    }

    pub fn valid_size(&self, rows: u64) -> bool {
        match self.single_row {
            Some(SingleRow::Required) => rows == 1,
            Some(SingleRow::Optional) => rows <= 1,
            None => !self.key.is_empty() || rows <= 1,
        }
    }

    fn validate_counts(&self, counts: &Counters) -> Result<(), String> {
        counts.validate()?;
        // Only the empty key has one possible identity. Two different
        // explicit keys can produce a deletion and insertion in one batch.
        require(
            (if self.view && self.history.is_none() {
                counts.rows_after == 0 && counts.rows_before == 0
            } else {
                self.valid_size(counts.rows_after)
            }) && (!self.key.is_empty()
                || (counts.rows_before <= 1 && (counts.deleted == 0 || counts.inserted == 0))),
            "inconsistent single-row refresh counters",
        )
    }
}

/// Within one cut, every occurrence of a fact must refer to the same
/// source and writer, including historical proofs shared by lagging heads.
fn validate_fact_owners<'a>(
    definitions: impl Iterator<Item = &'a Definition>,
) -> Result<(), String> {
    let mut identities = BTreeMap::new();
    let mut histories = BTreeMap::new();
    for d in definitions {
        if let Some(history) = &d.history {
            require(
                histories
                    .insert(&history.identity, (&d.target, &d.address, &d.input))
                    .is_none_or(|owner| owner == (&d.target, &d.address, &d.input))
                    && identities
                        .insert(&d.address, &history.identity)
                        .is_none_or(|identity| identity == &history.identity),
                "inconsistent ownership of state history",
            )?;
        }
    }
    Ok(())
}

/// Check physical ownership in addition to the logical publication keys.
/// A stored position may appear in several branches of the same cut.
fn validate_physical<'a>(
    profile: SchemaProfile,
    definitions: impl Iterator<Item = &'a Definition>,
    scans: impl Iterator<Item = &'a Address>,
) -> Result<(), String> {
    let mut histories = Vec::new();
    for d in definitions {
        let mut names = BTreeSet::from([profile.identifier("UPDATED_AT")]);
        if d.history.is_some() {
            histories.push(&d.address);
            // An adapter puts these beside the slots of a decoded delivery.
            for name in [BATCH_COLUMN, PROBLEM_COLUMN, LABEL_COLUMN] {
                names.insert(profile.identifier(name));
            }
        }
        for slot in &d.slots {
            if !names.insert(profile.identifier(&slot.name)) {
                return Err(format!(
                    "{}: reserved or duplicate physical refresh column {}",
                    d.address.scan(),
                    slot.name
                ));
            }
        }
    }
    profile.check_batch_addresses(histories, scans)
}

impl RefreshPlan {
    pub fn validate(&self) -> Result<(), String> {
        let mut copy = self.clone();
        copy.seal();
        require(
            self.version == self.definition.protocol_version(),
            "unsupported refresh protocol version (history requires v6)",
        )?;
        require(
            self.plan_id == copy.plan_id,
            "stale or invalid refresh plan",
        )?;
        self.definition.validate()?;
        if self.definition.history.is_some() {
            require(
                self.mode == Mode::Ingest && (self.action.executable() || self.jobs.is_empty()),
                "invalid history mode or jobs in a blocked history plan",
            )?;
        }
        let req = &self.request;
        let profile = SchemaProfile::try_from(req.dialect.as_str())?;
        require(
            self.potential_aliases.iter().all(|(short, full)| {
                let path = profile.key(full);
                profile == SchemaProfile::Snowflake
                    && short.valid()
                    && full.valid()
                    && path.split('.').count() == 3
                    && path
                        .split_once('.')
                        .is_some_and(|(_, suffix)| suffix == profile.key(short))
            }),
            "invalid context-dependent publication aliases",
        )?;
        let ingest = self.definition.mode == Mode::Ingest;
        if self.definition.view {
            require(
                profile == SchemaProfile::Snowflake
                    && !req.reset
                    && self.definition.every.is_none()
                    && (ingest || self.definition.mode == Mode::Full)
                    && (!self.action.executable()
                        || self
                            .view_query
                            .as_ref()
                            .is_some_and(|sql| !sql.trim().is_empty())),
                "invalid Snowflake view plan",
            )?;
        }
        require(
            (self.view_query.is_none() || self.definition.view)
                && (self.view_check.is_none() || (self.definition.view && !ingest)),
            "unexpected view projection",
        )?;
        require(
            (self.read_strategy == ReadStrategy::Automatic || !ingest)
                && (self.read_strategy != ReadStrategy::Managed || !self.reads.is_empty())
                && self.input_issue.is_none_or(|issue| {
                    self.read_strategy == ReadStrategy::Managed
                        && self.action == Action::Unavailable
                        && req.discovery.is_some()
                        && self.jobs.is_empty()
                        && matches!(
                            issue,
                            InputIssue::InconsistentLineage
                                | InputIssue::StaleDefinition
                                | InputIssue::StaleEquations
                                | InputIssue::ExcessiveLag
                        )
                }),
            "invalid refresh read strategy or input issue",
        )?;
        require(
            req.target == self.definition.target
                && !self.compiler.is_empty()
                && (!req.full || !ingest)
                && (!req.reset || ingest)
                && req.scope.as_ref().is_none_or(|s| {
                    !s.connection.trim().is_empty()
                        && !s.role.trim().is_empty()
                        && !s.policy.trim().is_empty()
                }),
            "invalid refresh request or access scope",
        )?;
        // A metadata-only verification cannot mint new evidence. Partial
        // rewrites may retain old slots and require a proven predecessor.
        let prior = req.discovery.as_ref().and_then(|d| d.previous.as_ref());
        require(
            !self.order_independent
                || (!ingest
                    && profile == SchemaProfile::Sqlite
                    && req
                        .discovery
                        .as_ref()
                        .is_some_and(|d| d.intervals.iter().any(|i| i.definition.is_none()))
                    && match self.action {
                        Action::Initial | Action::Full | Action::Reset => true,
                        Action::Incremental | Action::Verify => {
                            prior.is_some_and(|p| p.order_independent)
                        }
                        _ => false,
                    }),
            "missing evidence for order-independent ordinary reads",
        )?;
        validate_physical(
            profile,
            std::iter::once(&self.definition),
            std::iter::once(&self.definition.address).chain(&self.reads),
        )?;
        let mut scans = BTreeSet::from([profile.key(&self.definition.address)]);
        let mut reads = BTreeSet::new();
        let mut checks = BTreeSet::new();
        require(
            self.reads
                .iter()
                .all(|a| a.valid() && scans.insert(profile.key(a)) && reads.insert(a))
                && self.check_reads.iter().all(|(a, slots)| {
                    let image = self.definition.history.as_ref().is_some_and(|h| {
                        (*a == self.definition.address || *a == self.definition.address.key_image())
                            && slots.iter().any(|s| s.name == h.version)
                            && slots.iter().all(|s| self.definition.slots.contains(s))
                    });
                    (image || reads.contains(a)) && checks.insert(a)
                })
                && self
                    .definition
                    .input
                    .as_ref()
                    .is_none_or(|a| reads.contains(a) && !checks.contains(a)),
            "invalid refresh read set",
        )?;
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

    pub fn accept_unavailable(
        &self,
        plan_id: &str,
        scope: &AccessScope,
        reason: InputIssue,
    ) -> Result<(), String> {
        self.validate()?;
        require(
            self.request.discovery.is_none()
                && self.plan_id == plan_id
                && self.request.scope.as_ref() == Some(scope)
                && self.action.executable()
                && self.read_strategy == ReadStrategy::Managed
                && matches!(
                    reason,
                    InputIssue::MissingInput | InputIssue::InconsistentLineage
                ),
            "unexpected refresh discovery refusal",
        )
    }

    fn validate_pins(&self, discovery: &Discovery) -> Result<(), String> {
        require(
            discovery.version == self.version
                && self.request.scope.as_ref() == Some(&discovery.scope)
                && !discovery.pin.trim().is_empty()
                && !discovery.plan_id.is_empty(),
            "refresh discovery version, scope or pin mismatch",
        )?;
        let target = &self.definition.address;
        let profile = SchemaProfile::try_from(self.request.dialect.as_str())?;
        if let Some(previous) = &discovery.previous {
            previous.definition.validate()?;
            previous.validate_history_evidence()?;
            require(
                previous.scope == discovery.scope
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
            if previous.definition.history.is_some() {
                require(
                    matches!(previous.positions.as_slice(), [raw]
                        if raw.version > 0 && Some(&raw.address) == previous.definition.input.as_ref())
                        && previous.ancestors.is_empty(),
                    "invalid prior fact source position",
                )?;
            }
            require(
                Lineage::new(profile)
                    .inputs(target, previous.positions.iter().chain(&previous.ancestors))
                    && !previous
                        .positions
                        .iter()
                        .any(|p| previous.ancestors.contains(p)),
                "ambiguous prior refresh lineage",
            )?;
        }
        let mut reads: BTreeSet<_> = self
            .reads
            .iter()
            .filter(|a| !self.check_reads.iter().any(|(check, _)| check == *a))
            .collect();
        // Discovery may still be replanned when SQLite observations are
        // order-sensitive. No executable plan may use that inconsistent cut.
        let mut lineage = Lineage::new(profile);
        let consistent = if self.request.discovery.is_some() && self.action.executable() {
            lineage.compatible(target, &discovery.intervals, None)
        } else {
            lineage.inputs(
                target,
                discovery
                    .intervals
                    .iter()
                    .flat_map(|i| std::iter::once(&i.to).chain(&i.ancestors)),
            )
        };
        require(consistent, "inconsistent refresh ancestor or cyclic read")?;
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
            if let Some(definition) = &interval.definition {
                validate_publications(
                    &interval.to,
                    &interval.ancestors,
                    definition,
                    &interval.publications,
                    &mut proofs,
                )?;
            } else {
                require(
                    interval.publications.is_empty() && interval.ancestors.is_empty(),
                    "unmanaged refresh input has publication evidence",
                )?;
            }
            for p in std::iter::once(&interval.to).chain(&interval.ancestors) {
                require(
                    p.address.valid() && !p.generation.trim().is_empty(),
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
        require(reads.is_empty(), "missing refresh input position")?;
        validate_physical(
            profile,
            proofs.values().map(|p| &p.definition),
            std::iter::once(target).chain(&self.reads).chain(
                discovery
                    .intervals
                    .iter()
                    .flat_map(|i| i.ancestors.iter().map(|p| &p.address)),
            ),
        )?;
        validate_fact_owners(
            std::iter::once(&self.definition).chain(proofs.values().map(|p| &p.definition)),
        )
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

    fn candidate_roles(&self, discovery: &Discovery) -> Result<BTreeSet<Option<&str>>, String> {
        let mut roles = BTreeSet::new();
        if self.action != Action::Incremental {
            return Ok(roles);
        }
        let old = &discovery
            .previous
            .as_ref()
            .ok_or("missing previous target")?
            .definition;
        let new = &self.definition;
        let migration = &self.migration;
        let mut prior = old
            .slots
            .iter()
            .map(|s| (&s.name, s))
            .collect::<BTreeMap<_, _>>();
        let mut added = migration.added.iter().collect::<BTreeSet<_>>();
        let mut backfill = migration.backfill.iter().collect::<BTreeSet<_>>();
        require(
            old.same_row_key(new)
                && (old.domain == new.domain || migration.membership)
                && added.len() == migration.added.len()
                && migration.copies.keys().all(|name| added.contains(name))
                && backfill.len() == migration.backfill.len(),
            "invalid incremental key, membership or backfill",
        )?;
        for slot in &new.slots {
            let name = &slot.name;
            let key = new.key.contains(name);
            let recompute = !key && backfill.remove(name);
            let valid = match prior.remove(name) {
                Some(applied) => {
                    applied.ty == slot.ty
                        && applied.nullable == slot.nullable
                        && (new.same_key_formula(old, slot, applied) || recompute)
                }
                None => added.remove(name) && recompute,
            };
            require(valid, "inconsistent incremental slot migration")?;
            if !new.key.is_empty() && !key {
                roles.insert(Some(name.as_str()));
            }
        }
        require(
            prior.is_empty() && added.is_empty() && backfill.is_empty(),
            "inconsistent added, removed or backfilled slots",
        )?;
        if !new.key.is_empty() {
            roles.insert(None);
        }
        Ok(roles)
    }

    fn validate_execution(&self, discovery: &Discovery) -> Result<(), String> {
        let c = &discovery.capabilities;
        require(
            c.pinned_reads && c.consistent_inputs && (c.transactions || c.atomic_switch),
            "executor cannot pin and atomically publish this refresh",
        )?;
        let source = self.definition.input.is_some();
        let previous = discovery.previous.as_ref();
        let history = self.definition.history.is_some();
        if let Some(prior) = previous {
            require(
                history == prior.definition.history.is_some(),
                "cannot switch delivery protocols without migration evidence",
            )?;
            if history {
                self.validate_history_migration(&prior.definition)?;
            }
        }
        require(
            self.migration.copies.is_empty()
                || (history
                    && previous.is_some()
                    && matches!(self.action, Action::Ingest | Action::Reset)),
            "only a fact source migration can copy retained columns",
        )?;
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
                            && self.definition.preserves_history(&r.definition)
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
                    && previous.is_some_and(|r| {
                        r.definition.refresh_semantics == self.definition.refresh_semantics
                    })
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
            let snapshot_check = !source
                && self.request.dialect == "sqlite"
                && discovery.intervals.iter().any(|i| i.definition.is_none())
                && matches!(
                    self.jobs.as_slice(),
                    [Job {
                        role: JobRole::Check,
                        ..
                    }]
                );
            return require(
                self.jobs.is_empty() || snapshot_check,
                "verification cannot write",
            );
        }
        if self.definition.view && !source {
            return require(
                self.jobs.iter().all(|job| job.role == JobRole::Check),
                "a formula view may only validate rows",
            );
        }
        let mut probing = 0;
        let mut checked = false;
        let mut decoded = None;
        let mut patches = vec![];
        let mut candidates = self.candidate_roles(discovery)?;
        for job in &self.jobs {
            match &job.role {
                JobRole::Decode { batch } => {
                    require(
                        source && probing == 0 && decoded.replace(*batch).is_none(),
                        "unexpected or repeated decoding of a history batch",
                    )?;
                    checked = false;
                }
                JobRole::Check => checked = true,
                JobRole::PairCheck(_) => {
                    require(
                        decoded.is_some() && checked && JobRole::PAIR_CHECKS.get(probing) == Some(&job.role),
                        "unexpected or out-of-order history pair check",
                    )?;
                    probing += 1;
                }
                JobRole::Candidates { slot } => {
                    require(
                        patches.is_empty() && candidates.remove(&slot.as_deref()),
                        "unexpected, duplicate or late refresh candidate job",
                    )?;
                }
                JobRole::Patch { batch } => {
                    require(
                        decoded.take() == *batch && (!source || probing == JobRole::PAIR_CHECKS.len()),
                        "missing decoding or validation before source patch",
                    )?;
                    checked = false;
                    probing = 0;
                    patches.push(*batch);
                }
            }
        }
        require(
            probing == 0 && decoded.is_none() && candidates.is_empty(),
            "missing refresh candidate job",
        )?;
        if source {
            let input = discovery
                .intervals
                .iter()
                .find(|i| Some(&i.to.address) == self.definition.input.as_ref())
                .ok_or("missing source interval")?;
            if self.request.dialect == "sqlite" {
                if let Some(h) = self.definition.history.as_ref().filter(|h| h.family) {
                    let mut expected = BTreeSet::new();
                    for target in &h.targets {
                        let check = family_reference_id(&target.address);
                        for batch in &input.batches {
                            expected.insert(format!("batch_{}_{check}", batch.batch_id));
                        }
                        if previous.is_some_and(|r| r.definition != self.definition) {
                            expected.insert(check);
                        }
                    }
                    require(
                        input.batches.len() <= 1
                            && self.jobs.iter().filter(|j| j.family_reference_check())
                                .all(|job| expected.remove(&job.id))
                            && expected.is_empty(),
                        "expected one family delivery with its reference checks",
                    )?;
                }
            }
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

    // Return an upper bound on the number of updated common keys this
    // job could account for. Only membership is confined to Old ∪ New.
    // A group candidate may be outside the target's own filter.
    fn candidate_capacity(
        &self,
        slot: Option<&String>,
        rows: u64,
        c: &Counters,
    ) -> Result<u64, String> {
        let changes = c
            .inserted
            .checked_add(c.deleted)
            .ok_or("membership change count overflow")?;
        let Some(name) = slot else {
            let union = c.rows_before.checked_add(c.inserted);
            require(
                rows >= changes
                    && if self.migration.membership {
                        union == Some(rows)
                    } else {
                        union.is_none_or(|max| rows <= max)
                    },
                "inconsistent membership candidate count",
            )?;
            // SQLite can retain the same numeric key while changing its
            // observable storage class, even without any value slots.
            let numeric_key = self.request.dialect == "sqlite"
                && self.definition.slots.iter().any(|slot| {
                    self.definition.key.contains(&slot.name) && slot.has_numeric_classes()
                });
            return Ok(if numeric_key { rows - changes } else { 0 });
        };
        if self.migration.backfill.contains(name) {
            require(
                rows == c.rows_after,
                "backfill must cover the entire new domain",
            )?;
            // A new physical slot never changes a pre-existing value.
            return Ok(if self.migration.added.contains(name) {
                0
            } else {
                rows - c.inserted
            });
        }
        // Normally every A(f) includes ΔD. When membership is redefined
        // these are data-only candidates. The patch adds insertions itself.
        if self.migration.membership {
            Ok(rows)
        } else {
            rows.checked_sub(changes)
                .ok_or_else(|| "slot candidates omit membership changes".into())
        }
    }

    /// Validate the publication binding before a transactional executor
    /// knows the row counts. This alone never authorizes a receipt.
    pub fn validate_receipt_binding(&self, receipt: &RefreshReceipt) -> Result<(), String> {
        self.validate()?;
        let d = self
            .request
            .discovery
            .as_ref()
            .ok_or("cannot accept a static refresh plan")?;
        require(
            self.action.executable()
                && receipt.version == self.version
                && receipt.history == self.history_evidence()?
                && self.plan_id == receipt.plan_id
                && receipt.scope == d.scope
                && receipt.definition == self.definition
                && receipt.read_equations == self.read_equations
                && receipt.order_independent == self.order_independent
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
        let history = self.definition.history.is_some();
        let before = if reset && !history {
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
            counts.rows_before == before && operations == Some(counts.operations),
            "inconsistent refresh operation or prior row count",
        )?;
        require(
            receipt.results.len() == self.jobs.len(),
            "incomplete refresh job results",
        )?;
        require(
            self.jobs
                .iter()
                .zip(&receipt.results)
                .all(|(job, result)| job.id == result.id),
            "mismatched refresh job result",
        )
    }

    pub fn accept(&self, receipt: &RefreshReceipt) -> Result<(), String> {
        self.validate_receipt_binding(receipt)?;
        let d = self
            .request
            .discovery
            .as_ref()
            .ok_or("missing receipt discovery")?;
        let counts = &receipt.counters;
        self.definition.validate_counts(counts)?;
        let history = self.definition.history.is_some();
        require(
            (!matches!(self.action, Action::Initial | Action::Full | Action::Reset)
                || history
                || counts.written == counts.rows_after)
                && (self.action != Action::Verify || (counts.written == 0 && counts.deleted == 0)),
            "inconsistent refresh operation or prior row count",
        )?;
        if history {
            receipt.validate_history_evidence()?;
            return self.accept_history_results(d, receipt);
        }
        if self.action == Action::Incremental && !self.migration.added.is_empty() {
            require(
                counts.written == counts.rows_after,
                "incomplete new slot writes",
            )?;
        } else if matches!(self.action, Action::Ingest | Action::Incremental) {
            require(
                counts.inserted.checked_add(counts.updated) == Some(counts.written),
                "physical writes do not match changes",
            )?;
        }
        let mut uncovered = counts.updated;
        for (job, result) in self.jobs.iter().zip(&receipt.results) {
            match &job.role {
                JobRole::Check => {
                    require(result.rows == 0, "cannot publish failed refresh checks")?
                }
                JobRole::Patch { batch: None } => require(
                    Some(result.rows) == counts.written.checked_add(counts.deleted),
                    "inconsistent refresh patch count",
                )?,
                JobRole::Decode { .. }
                | JobRole::PairCheck(_)
                | JobRole::Patch { batch: Some(_) } => {
                    return Err("unexpected history job on derived target".into())
                }
                JobRole::Candidates { slot } => {
                    // The union can be smaller than the sum. Subtract
                    // possible contributions without summing huge counts.
                    let capacity = self.candidate_capacity(slot.as_ref(), result.rows, counts)?;
                    uncovered = uncovered.saturating_sub(capacity);
                }
            }
        }
        if self.action == Action::Incremental && !self.definition.key.is_empty() {
            require(
                uncovered == 0,
                "slot candidates cannot cover the reported updates",
            )?;
        }
        Ok(())
    }
}

/// Validate a flat, exact proof of the pinned cut. Only positions, definitions
/// and read equations cross this boundary. A reachability count also catches
/// cycles without recursively walking untrusted adapter data.
fn validate_publications<'a>(
    to: &Position,
    ancestors: &[Position],
    definition: &Definition,
    publications: impl IntoIterator<Item = &'a AppliedInput>,
    shared: &mut BTreeMap<&'a Position, &'a AppliedInput>,
) -> Result<(), String> {
    let mut incoming = std::iter::once(to)
        .chain(ancestors)
        .map(|p| (p, 0_usize))
        .collect::<BTreeMap<_, _>>();
    let mut nodes = BTreeMap::new();
    for applied in publications {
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
                && ((applied.definition.history.is_none())
                    || applied.positions.iter().all(|p| p.version > 0))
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
            .get(to)
            .is_some_and(|node| node.definition == *definition)
            && incoming[to] == 0,
        "missing or conflicting root publication",
    )?;
    let mut ready = vec![to];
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
    require(
        interval
            .batches
            .iter()
            .all(|b| b.belongs_to(&interval.to.address)),
        "history batch does not match its registry row",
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
        "initial batch is missing",
    )?;
    for batch in batches {
        require(
            version.checked_add(1) == Some(batch.batch_id) && !batch.fingerprint.trim().is_empty(),
            "refresh requires contiguous batches",
        )?;
        require(
            batch.published_at_nanos < 1_000_000_000,
            "invalid fractional published_at",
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

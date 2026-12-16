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

impl FixedFactRole {
    fn valid(&self, stored: usize) -> bool {
        if self.index > stored {
            return false;
        }
        match (&self.value, self.ty.as_str()) {
            (KeyLiteral::Null, "bool" | "int" | "decimal" | "double" | "text") => self.nullable,
            (KeyLiteral::Bool(_), "bool")
            | (KeyLiteral::Text(_), "text")
            | (KeyLiteral::Integer(_), "int" | "decimal" | "double") => true,
            (KeyLiteral::Number(s), "decimal" | "double") => s
                .parse::<f64>()
                .is_ok_and(|v| v.is_finite() && v.fract() != 0. && v.to_string() == *s),
            _ => false,
        }
    }
}

impl Definition {
    fn validate(&self, validation: Validation) -> Result<(), String> {
        let names = self.slots.iter().map(|s| &s.name).collect::<BTreeSet<_>>();
        require(
            self.address.valid()
                && !self.target.is_empty()
                && !self.domain.is_empty()
                && self.every != Some(0)
                && self.input.is_some() == (self.mode == Mode::Ingest)
                && (self.input.is_some() || self.on_schema_change.is_compatible())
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
            history.validate(self, validation)?;
        }
        if let Some(fact) = &self.fact {
            let required = |name: &String, ty: &str| {
                !self.key.contains(name)
                    && !fact.key.contains(name)
                    && fact.properties.contains_key(name)
                    && self
                        .slots
                        .iter()
                        .any(|s| s.name == *name && s.ty == ty && !s.nullable)
            };
            require(
                self.mode == Mode::Ingest
                    && !self.key.is_empty()
                    // A reduced tuple key contains projections, never the
                    // directly bound scalar property of the same name.
                    && (self.fixed_key_role.is_none()
                        || self.key.iter().all(|k| !fact.properties.contains_key(k)))
                    && (!self.is_scalar_key()
                        || self
                            .slots
                            .iter()
                            .any(|s| s.name == self.key[0] && !s.nullable))
                    && !fact.key.is_empty()
                    && fact.key.iter().collect::<BTreeSet<_>>().len() == fact.key.len()
                    && fact.key.iter().all(|key| names.contains(key))
                    && fact.fixed.as_ref().is_none_or(|r| r.valid(fact.key.len()))
                    && !fact.identity.trim().is_empty()
                    && required(&fact.version, "int")
                    && required(&fact.ingested_at, "timestamp")
                    && fact.properties.iter().all(|(column, property)| {
                        names.contains(column) && !property.trim().is_empty()
                    })
                    && fact.declarations.iter().all(|(column, declaration)| {
                        names.contains(column)
                            && !declaration.identity.trim().is_empty()
                            && match &declaration.reference {
                                Some(key) => !key.trim().is_empty(),
                                None => fact.properties.contains_key(column),
                            }
                    }),
                "invalid fact identity, property, version or ingested_at binding",
            )?;
        }
        Ok(())
    }

    /// A reset may rename physical columns. The identity proof and the
    /// ordered representation of every archived component must still agree.
    pub fn can_transfer_fact_history(&self, applied: &Self) -> bool {
        let (Some(new), Some(old)) = (&self.fact, &applied.fact) else {
            return false;
        };
        if new.identity != old.identity || new.key.is_empty() || old.key.is_empty() {
            return false;
        }
        fn layout<'a>(d: &'a Definition, fact: &'a FactContract) -> Option<Vec<(&'a str, bool)>> {
            if fact
                .fixed
                .as_ref()
                .is_some_and(|r| !r.valid(fact.key.len()))
            {
                return None;
            }
            let slots = d
                .slots
                .iter()
                .map(|s| (s.name.as_str(), (s.ty.as_str(), s.nullable)))
                .collect::<BTreeMap<_, _>>();
            fact.key_roles()
                .map(|role| match role {
                    FactKeyRole::Column(name) => slots.get(name).copied(),
                    FactKeyRole::Constant(r) => Some((r.ty.as_str(), r.nullable)),
                })
                .collect()
        }
        layout(self, new).is_some_and(|current| layout(applied, old) == Some(current))
    }

    /// A physical key fingerprints its role. A logical key can read the
    /// same declaration directly or via the filtered population. Only a
    /// retained, unchanged equation can supply such a copy across versions.
    pub fn same_fact_value(&self, x: &Slot, y: &Slot) -> bool {
        x.ty == y.ty
            && x.nullable == y.nullable
            && (x.formula == y.formula
                || self.fact.as_ref().is_some_and(|fact| {
                    let key = |slot: &Slot| {
                        self.key.contains(&slot.name) || fact.key.contains(&slot.name)
                    };
                    (key(x) || key(y))
                        && fact
                            .properties
                            .get(&x.name)
                            .is_some_and(|p| fact.properties.get(&y.name) == Some(p))
                }))
    }

    /// Find a retained source for a new column. Prefer the corresponding
    /// prior logical role when a new alias sorts before its original column.
    /// The retained equation itself must be unchanged, including its predicate.
    pub fn copy_source<'a>(&self, old: &'a Self, slot: &Slot) -> Result<Option<&'a Slot>, String> {
        if self.history.is_some() {
            return self.history_copy_source(old, slot);
        }
        let (Some(new), Some(previous)) = (&self.fact, &old.fact) else {
            return Ok(None);
        };
        let property = new.properties.get(&slot.name);
        let role = new
            .key
            .iter()
            .position(|k| k == &slot.name)
            .and_then(|i| previous.key.get(i));
        let mut matched = false;
        let source = old
            .slots
            .iter()
            .filter(|s| {
                let same_formula = s.formula == slot.formula;
                let same_property =
                    property.is_some_and(|p| previous.properties.get(&s.name) == Some(p));
                if !same_formula && !same_property {
                    return false;
                }
                matched = true;
                self.same_fact_value(s, slot) && self.slots.contains(s)
            })
            .min_by_key(|s| (role != Some(&s.name), &s.name));
        if matched && source.is_none() {
            return Err(format!(
                "{}: copying a changed property or carrier requires a separate migration",
                slot.name
            ));
        }
        Ok(source)
    }

    /// Within a generation a key slot may only move to an added exact copy.
    /// The bound plan must also carry this choice in Migration::copies.
    pub fn keeps_fact_key(&self, old: &Self) -> bool {
        let (Some(new), Some(previous)) = (&self.fact, &old.fact) else {
            return self.fact.is_none() && old.fact.is_none();
        };
        self.can_transfer_fact_history(old)
            && new.fixed == previous.fixed
            && new.key.iter().zip(&previous.key).all(|(name, prior)| {
                if name == prior {
                    return true;
                }
                if old.slots.iter().any(|s| &s.name == name) {
                    return false;
                }
                let Some(added) = self.slots.iter().find(|s| &s.name == name) else {
                    return false;
                };
                matches!(self.copy_source(old, added), Ok(Some(s)) if &s.name == prior)
            })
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
            self.valid_size(counts.rows_after)
                && (!self.key.is_empty()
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
    let mut owners = BTreeMap::new();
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
        if let Some(fact) = &d.fact {
            require(
                owners.insert(&fact.identity, d).is_none_or(|prior| {
                    d.target == prior.target
                        && d.address == prior.address
                        && d.input == prior.input
                        && d.can_transfer_fact_history(prior)
                }) && identities
                    .insert(&d.address, &fact.identity)
                    .is_none_or(|prior| prior == &fact.identity),
                "inconsistent ownership of fact ingested_at",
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
            names.insert(profile.identifier("_batch_id"));
        }
        require(
            d.slots
                .iter()
                .all(|s| names.insert(profile.identifier(&s.name))),
            "reserved or duplicate physical refresh column",
        )?;
    }
    profile.check_batch_addresses(histories, scans)
}

impl RefreshPlan {
    pub fn validate(&self) -> Result<(), String> {
        self.validate_for(Validation::Current)
    }

    fn validate_for(&self, validation: Validation) -> Result<(), String> {
        let mut copy = self.clone();
        copy.seal();
        require(
            self.version == self.definition.protocol_version() && self.plan_id == copy.plan_id,
            "stale or invalid refresh plan",
        )?;
        self.definition.validate(validation)?;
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
            std::iter::once(&self.definition).chain(&self.check_definitions),
            std::iter::once(&self.definition.address).chain(&self.reads),
        )?;
        let mut scans = BTreeSet::from([profile.key(&self.definition.address)]);
        let mut reads = BTreeSet::new();
        let mut checks = BTreeSet::new();
        require(
            self.reads
                .iter()
                .all(|a| a.valid() && scans.insert(profile.key(a)) && reads.insert(a))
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
            d.validate(validation)?;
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
            self.validate_pins(discovery, validation)?;
            if self.action.executable() {
                self.validate_execution(discovery)?;
            }
        } else {
            require(
                self.schema_changes.is_empty(),
                "schema decisions require pinned deliveries",
            )?;
        }
        Ok(())
    }

    pub fn accept_discovery(&self, discovery: &Discovery) -> Result<(), String> {
        self.validate()?;
        require(
            self.request.discovery.is_none() && self.plan_id == discovery.plan_id,
            "discovery does not match the static plan",
        )?;
        self.validate_pins(discovery, Validation::Current)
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

    fn validate_pins(&self, discovery: &Discovery, validation: Validation) -> Result<(), String> {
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
            previous.definition.validate(validation)?;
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
            if previous.definition.fact.is_some() || previous.definition.history.is_some() {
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
                    validation,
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
                    definition.validate(validation)?;
                    require(
                        definition.address == *address,
                        "input definition address mismatch",
                    )?;
                }
            }
        }
        if let Some(last) = discovery.available_through {
            require(
                matches!(discovery.intervals.as_slice(), [raw]
                    if self.definition.input.as_ref() == Some(&raw.to.address)
                        && self.definition.every.is_none()
                        && !raw.batches.is_empty()
                        && raw.to.version < last),
                "expected a nonempty raw prefix before the available boundary",
            )?;
        }
        require(reads.is_empty(), "missing refresh input position")?;
        require(
            self.definition.fact.is_none() || discovery.intervals.len() == 1,
            "expected one registry for a fact source",
        )?;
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
            std::iter::once(&self.definition)
                .chain(&self.check_definitions)
                .chain(proofs.values().map(|p| &p.definition)),
        )?;
        self.validate_schema_changes(discovery, validation)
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

    // Both incremental targets and fact sources carry forward old columns.
    // Only keyed incremental plans stage candidates for each non-key slot.
    fn candidate_roles(&self, discovery: &Discovery) -> Result<BTreeSet<Option<&str>>, String> {
        let mut roles = BTreeSet::new();
        let source = self.action == Action::Ingest
            && self.definition.fact.is_some()
            && discovery.previous.is_some();
        if self.action != Action::Incremental && !source {
            return Ok(roles);
        }
        let old = &discovery
            .previous
            .as_ref()
            .ok_or("missing previous target")?
            .definition;
        let new = &self.definition;
        let migration = &self.migration;
        if source && !migration.backfill.is_empty() {
            require(
                self.jobs.iter().any(|j| j.role == JobRole::Check),
                "missing validation of migrated fact properties",
            )?;
        }
        // A delta cannot establish the validity of retained values under
        // changed predicates. A later snapshot does not cover that delta.
        let starts_with_delta = source
            && discovery.intervals.iter().any(|i| {
                i.batches
                    .first()
                    .is_some_and(|b| b.kind == BatchKind::Delta)
            });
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
            let key =
                new.key.contains(name) || old.fact.as_ref().is_some_and(|f| f.key.contains(name));
            let recompute = !key && backfill.remove(name);
            let valid = match prior.remove(name) {
                Some(applied) => {
                    require(
                        !starts_with_delta || applied.formula == slot.formula,
                        "changed fact properties require an empty queue or a leading snapshot",
                    )?;
                    applied.ty == slot.ty
                        && applied.nullable == slot.nullable
                        && (new.same_key_formula(old, slot, applied)
                            || (recompute
                                && old
                                    .fact
                                    .as_ref()
                                    .is_none_or(|f| f.properties.contains_key(name))))
                }
                None => {
                    let copy = new.copy_source(old, slot)?;
                    require(
                        migration.copies.get(name) == copy.map(|s| &s.name),
                        "missing or inconsistent fact column copy",
                    )?;
                    added.remove(name) && recompute && (!source || slot.nullable || copy.is_some())
                }
            };
            require(valid, "inconsistent incremental slot migration")?;
            if !source && !new.key.is_empty() && !key {
                roles.insert(Some(name.as_str()));
            }
        }
        require(
            prior.is_empty() && added.is_empty() && backfill.is_empty(),
            "inconsistent added, removed or backfilled slots",
        )?;
        if !source && !new.key.is_empty() {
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
                    && matches!(self.action, Action::Ingest | Action::Reset))
                || (self.action == Action::Ingest
                    && self.definition.fact.is_some()
                    && previous.is_some()),
            "only a fact source migration can copy retained columns",
        )?;
        if self.action == Action::Reset {
            if let (Some(current), Some(old)) =
                (&self.definition.fact, previous.map(|p| &p.definition))
            {
                require(
                    old.fact
                        .as_ref()
                        .is_none_or(|f| f.identity != current.identity)
                        || self.definition.can_transfer_fact_history(old),
                    "incompatible key layout for first arrival history",
                )?;
            }
        }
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
                            && (history || !changed
                                || self.definition.contract == r.definition.contract
                                // The planner checked the existing transitions
                                // separately from rules for newly added slots.
                                || (self.definition.fact.is_some()
                                    && !self.migration.transitions
                                    && !self.migration.added.is_empty()))
                            && matches!(discovery.intervals.as_slice(), [input]
                                if self.definition.accepts_source_baseline(&r.definition, input))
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
        let mut checked = false;
        let mut patches = vec![];
        let mut candidates = self.candidate_roles(discovery)?;
        for job in &self.jobs {
            match &job.role {
                JobRole::Check => checked = true,
                JobRole::Candidates { slot } => {
                    require(
                        patches.is_empty() && candidates.remove(&slot.as_deref()),
                        "unexpected, duplicate or late refresh candidate job",
                    )?;
                }
                JobRole::Patch { batch } => {
                    require(!source || checked, "missing validation before source patch")?;
                    checked = false;
                    patches.push(*batch);
                }
            }
        }
        require(candidates.is_empty(), "missing refresh candidate job")?;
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

    pub fn accept(&self, receipt: &RefreshReceipt) -> Result<(), String> {
        self.accept_for(receipt, Validation::Current)
    }

    pub(super) fn accept_for(
        &self,
        receipt: &RefreshReceipt,
        validation: Validation,
    ) -> Result<(), String> {
        self.validate_for(validation)?;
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
        self.definition.validate_counts(counts)?;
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
            counts.rows_before == before
                && operations == Some(counts.operations)
                && (!matches!(self.action, Action::Initial | Action::Full | Action::Reset)
                    || history
                    || counts.written == counts.rows_after)
                && (self.action != Action::Verify || (counts.written == 0 && counts.deleted == 0)),
            "inconsistent refresh operation or prior row count",
        )?;
        require(
            receipt.results.len() == self.jobs.len(),
            "incomplete refresh job results",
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
        // Patches contain distinct changed keys, not operations. Between
        // snapshots the executor reports no intermediate table size, so
        // propagate its possible range through every individual patch.
        let mut batches = d.intervals.iter().flat_map(|i| &i.batches);
        let (mut minimum, mut maximum) = (before, before);
        let mut source_patches = 0u64;
        let mut largest_patch = 0u64;
        let mut uncovered = counts.updated;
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
                    if let Some(rule) = self.definition.single_row {
                        maximum = maximum.min(1);
                        if rule == SingleRow::Required {
                            minimum = minimum.max(1);
                        }
                        require(minimum <= maximum, "impossible single-row batch state")?;
                    }
                    largest_patch = largest_patch.max(patched);
                    source_patches = source_patches
                        .checked_add(patched)
                        .ok_or("source patch count overflow")?;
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
    to: &Position,
    ancestors: &[Position],
    definition: &Definition,
    publications: impl IntoIterator<Item = &'a AppliedInput>,
    shared: &mut BTreeMap<&'a Position, &'a AppliedInput>,
    validation: Validation,
) -> Result<(), String> {
    let mut incoming = std::iter::once(to)
        .chain(ancestors)
        .map(|p| (p, 0_usize))
        .collect::<BTreeMap<_, _>>();
    let mut nodes = BTreeMap::new();
    for applied in publications {
        let p = &applied.publication;
        applied.definition.validate(validation)?;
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
                && ((applied.definition.fact.is_none() && applied.definition.history.is_none())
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
    let mut formats = BTreeMap::new();
    for batch in batches {
        require(
            version.checked_add(1) == Some(batch.batch_id)
                && (version > 0 || batch.kind == BatchKind::Snapshot)
                && !batch.fingerprint.trim().is_empty(),
            "refresh requires a contiguous registry starting with a snapshot",
        )?;
        require(
            batch.published_at_nanos < 1_000_000_000,
            "invalid fractional published_at",
        )?;
        require(
            match (batch.schema_version, batch.format.as_deref()) {
                (None, None) => true,
                (Some(schema), Some(format)) => {
                    schema > 0
                        && !format.trim().is_empty()
                        && formats
                            .insert(schema, format)
                            .is_none_or(|old| old == format)
                }
                _ => false,
            },
            "missing or inconsistent delivery format for schema_version",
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

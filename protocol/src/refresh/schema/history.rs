//! Validate every selected branch independently of the contents of its
//! delivery. In particular an empty part still has a physical schema.
use super::*;

mod delivery;
use delivery::Boundary;

impl HistorySchema {
    /// Called on catalog-attested layouts before scanning, and independently
    /// on the wire. SQLite's identifier folding must not accept case aliases.
    pub fn validate_state_columns(&self) -> Result<(), String> {
        for name in ["_batch_id", "id", "revision"] {
            if self.layout.get(name).is_none_or(|column| column.nullable) {
                return Err(format!(
                    "history input requires exact NOT NULL column {name}"
                ));
            }
        }
        require(
            self.columns.get("id").is_some_and(|name| name == "id")
                && !self.columns.contains_key("revision")
                && !self.columns.contains_key("_batch_id"),
            "history requires id mapped to id and reads revision and _batch_id directly",
        )
    }
}

impl Definition {
    pub fn validate_history_schema(
        &self,
        schema: &HistorySchema,
        profile: SchemaProfile,
    ) -> Result<(), String> {
        self.check_history_schema(schema, profile, Validation::Current)
    }

    fn check_history_schema(
        &self,
        schema: &HistorySchema,
        profile: SchemaProfile,
        validation: Validation,
    ) -> Result<(), String> {
        let history = self.history.as_ref().ok_or("missing history contract")?;
        history.validate(self, validation)?;
        if validation == Validation::Current {
            schema.validate_state_columns()?;
        }
        let fields = history
            .branches
            .get(&schema.version)
            .ok_or("unknown history branch")?;
        let mut columns = BTreeMap::new();
        for (name, column) in &schema.layout {
            if name.trim().is_empty()
                || name.contains('\0')
                || column.ty.trim().is_empty()
                || columns.insert(profile.identifier(name), column).is_some()
            {
                return Err(format!("invalid or ambiguous history column {name}"));
            }
        }
        let mut used = BTreeSet::from(["updated_at", "_updated_at"].map(|n| profile.identifier(n)));
        let mut bind = |slot: &str, ty: &str, nullable: bool, raw: &str| {
            let key = profile.identifier(raw);
            let col = columns
                .get(&key)
                .ok_or_else(|| format!("missing raw column {raw} for {slot}"))?;
            if !used.insert(key) {
                return Err(format!("reserved or duplicate raw column {raw} for {slot}"));
            }
            if !profile.lossless(&col.ty, false, ty) || (col.nullable && !nullable) {
                return Err(format!(
                    "column {raw} ({}) cannot supply {slot} ({ty}) without loss or NULL",
                    col.ty
                ));
            }
            Ok(())
        };
        bind("_batch_id", "int", false, "_batch_id")?;
        let slots = self
            .slots
            .iter()
            .map(|s| (&s.name, s))
            .collect::<BTreeMap<_, _>>();
        let revision = slots
            .get(&history.revision)
            .ok_or("missing revision slot")?;
        bind(&history.revision, &revision.ty, false, &history.revision)?;
        let mut mappings = schema.columns.keys().collect::<BTreeSet<_>>();
        for (name, nullable) in history
            .key
            .iter()
            .map(|key| (key, false))
            .chain(fields.iter().map(|(key, &nullable)| (key, nullable)))
        {
            let slot = slots
                .get(name)
                .ok_or_else(|| format!("unknown history slot {name}"))?;
            let raw = schema
                .columns
                .get(name)
                .ok_or_else(|| format!("missing format mapping for {name}"))?;
            mappings.remove(name);
            bind(name, &slot.ty, nullable, raw)?;
        }
        if let Some(extra) = mappings.first() {
            return Err(format!("unexpected history format mapping for {extra}"));
        }
        Ok(())
    }
}

impl HistoryRegistry {
    /// Independent delivery checks may examine a complete supplier prefix
    /// without relying on or minting any acceptance or policy confirmations.
    pub fn validate_prefix(
        &self,
        def: &Definition,
        position: &Position,
        profile: SchemaProfile,
    ) -> Result<(), String> {
        require(
            self.previous.is_empty()
                && self
                    .delivery_predecessors
                    .as_ref()
                    .is_none_or(Vec::is_empty)
                && def.input.as_ref() == Some(&position.address)
                && !position.generation.trim().is_empty()
                && position.version > 0
                && self.batches.last().map(|b| b.batch_id) == Some(position.version),
            "invalid full history prefix",
        )?;
        validate_batches(0, &self.summaries(&position.address)?)?;
        self.validate_formats(def, &position.address, profile, Validation::Current)?;
        for schema in self.formats.values() {
            def.validate_history_schema(schema, profile)?;
        }
        Ok(())
    }

    fn validate_formats(
        &self,
        def: &Definition,
        source: &Address,
        profile: SchemaProfile,
        validation: Validation,
    ) -> Result<(), String> {
        let history = def.history.as_ref().ok_or("missing history contract")?;
        let mut selected = BTreeSet::new();
        for (version, prior) in &self.previous {
            let schema = self
                .formats
                .get(&prior.schema_version)
                .ok_or("missing previous history schema")?;
            if self.delivery_predecessors.is_some() {
                schema.validate_state_columns()?;
            }
            require(
                prior.schema_version > 0
                    && schema.version == *version
                    && schema.reference(source, prior.schema_version) == *prior,
                "previous immutable history schema has changed",
            )?;
            selected.insert(prior.schema_version);
        }
        for batch in &self.batches {
            require(
                batch.kind != BatchKind::Snapshot
                    || batch
                        .parts
                        .iter()
                        .map(|p| &p.version)
                        .eq(history.branches.keys()),
                "snapshot does not cover exactly the history branches of the supplied definition, including Deleted",
            )?;
            for part in &batch.parts {
                require(
                    history.branches.contains_key(&part.version),
                    "unknown history branch in delivery",
                )?;
                selected.insert(part.schema_version);
            }
        }
        require(
            selected.len() == self.formats.len(),
            "missing or unused history schema",
        )?;
        // Per-slot losslessness alone permits both INTEGER and REAL for
        // Number in SQLite. A family must use one carrier for each role,
        // including Deleted and the preceding format of every branch.
        if validation == Validation::Current {
            for name in ["id", "revision"] {
                let mut types = self.formats.values().filter_map(|s| s.layout.get(name));
                if let Some(first) = types.next() {
                    if types.any(|c| !profile.same_carrier(&first.ty, &c.ty)) {
                        return Err(format!("inconsistent physical history type for {name}"));
                    }
                }
            }
        }
        let reserved = [
            profile.key(&def.address),
            profile.key(&def.address.batches()),
        ];
        let mut owners = BTreeMap::new();
        for schema in self.formats.values() {
            let physical = profile.key(&schema.address);
            require(
                schema.address.valid()
                    && !reserved.contains(&physical)
                    && owners
                        .insert(physical, schema.version)
                        .is_none_or(|version| version == schema.version),
                "ambiguous history table or branch ownership",
            )?;
        }
        Ok(())
    }
}

// Render differences with the same label conventions as older plans.
// This is an output projection only. Never reinterpret v1 schema mappings.
impl HistorySchema {
    fn describe(&self) -> InputSchema {
        InputSchema {
            address: self.address.clone(),
            columns: self.layout.clone(),
            fields: self
                .columns
                .iter()
                .map(|(slot, name)| (slot.clone(), SchemaField::Column(name.clone())))
                .collect(),
        }
    }
}

impl Definition {
    pub(super) fn history_changes(
        &self,
        discovery: &Discovery,
        profile: SchemaProfile,
        validation: Validation,
    ) -> Result<Vec<SchemaChange>, String> {
        require(
            discovery.schemas.is_none() && discovery.version == HISTORY_VERSION,
            "state histories require a v2 history registry",
        )?;
        let registry = discovery
            .history
            .as_ref()
            .ok_or("missing history registry")?;
        let [input] = discovery.intervals.as_slice() else {
            return Err("history requires one raw registry".into());
        };
        let source = &input.to.address;
        require(
            Some(source) == self.input.as_ref() && input.batches == registry.summaries(source)?,
            "history batch summaries do not match the pinned manifests",
        )?;
        let prior = discovery
            .previous
            .as_ref()
            .filter(|r| r.definition.input == self.input);
        require(
            match prior {
                Some(r) => r
                    .history
                    .as_ref()
                    .is_some_and(|h| registry.previous == h.latest),
                None => registry.previous.is_empty(),
            },
            "previous formats do not match accepted history evidence",
        )?;
        let boundary = if registry.delivery_predecessors.is_some() {
            let after = input.from.as_ref().map_or(0, |p| p.version);
            Boundary::delivery(self, registry, &discovery.scope, profile, after)?
        } else {
            // Preserve the original cut-based ID for standalone refreshes
            // and recovery of previously sealed plans.
            Boundary::Refresh(fingerprint(&(
                "history transition",
                HISTORY_VERSION,
                profile,
                &discovery.scope,
                self,
                &input.from,
                &input.to.generation,
                discovery.previous.as_ref().and_then(|r| r.history.as_ref()),
            )))
        };
        self.transitions(
            registry,
            &input.to,
            &input.batches,
            profile,
            validation,
            boundary,
        )
    }

    fn transitions(
        &self,
        registry: &HistoryRegistry,
        to: &Position,
        summaries: &[Batch],
        profile: SchemaProfile,
        validation: Validation,
        mut boundary: Boundary,
    ) -> Result<Vec<SchemaChange>, String> {
        let source = &to.address;
        registry.validate_formats(self, source, profile, validation)?;
        let mut previous = registry.previous.clone();
        let mut changes = Vec::new();
        let mut checks = BTreeMap::new();
        for (batch, summary) in registry.batches.iter().zip(summaries) {
            let from = Position {
                version: batch
                    .batch_id
                    .checked_sub(1)
                    .ok_or("zero history batch number")?,
                ..to.clone()
            };
            let prefix = boundary.advance(&previous, batch, summary);
            for part in &batch.parts {
                let schema = &registry.formats[&part.schema_version];
                let first = !checks.contains_key(&part.schema_version);
                let (current, proof) = checks.entry(part.schema_version).or_insert_with(|| {
                    (
                        schema.reference(source, part.schema_version),
                        self.check_history_schema(schema, profile, validation),
                    )
                });
                // A repeated format from an earlier publication also needs
                // proof against the current definition. A failed transition
                // inside this cut has already recorded a blocking decision.
                let Some(before) = previous
                    .insert(part.version, current.clone())
                    .filter(|before| before != current)
                else {
                    if !first {
                        continue;
                    }
                    proof.as_ref().map_err(|why| {
                        format!(
                            "{}.{} batch {} version {} schema {}: {why}",
                            source.database,
                            source.table,
                            batch.batch_id,
                            part.version,
                            part.schema_version
                        )
                    })?;
                    continue;
                };
                let id = fingerprint(&(&prefix, &from, part.version, &before, &current));
                let (decision, reason) = match proof {
                    Err(reason) => (SchemaDecision::Incompatible, reason.clone()),
                    Ok(()) if self.on_schema_change == SchemaPolicy::Compatible => (
                        SchemaDecision::Compatible,
                        "all history inputs are available without loss".into(),
                    ),
                    Ok(()) if registry.confirmations.contains(&id) => (
                        SchemaDecision::Confirmed,
                        "compatible branch transition confirmed by the owner".into(),
                    ),
                    Ok(()) => (
                        SchemaDecision::Stop,
                        "on_schema_change=stop requires confirmation of this branch transition"
                            .into(),
                    ),
                };
                changes.push(SchemaChange {
                    id,
                    version: Some(part.version),
                    from: from.clone(),
                    batch_id: batch.batch_id,
                    differences: decision::differences(
                        &registry.formats[&before.schema_version].describe(),
                        &schema.describe(),
                    ),
                    previous: before,
                    current: current.clone(),
                    decision,
                    reason,
                });
            }
        }
        Ok(changes)
    }
}

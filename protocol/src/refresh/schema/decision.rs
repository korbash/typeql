//! The planner and the executor use the same proof at a pinned schema
//! boundary. No observation about a particular batch establishes its type.
use super::*;

#[cfg(test)]
mod tests;

impl Definition {
    /// Validate every source slot, regardless of report visibility. Mutable
    /// fields, references, conditions and keys already use these bindings.
    /// The adapter can repeat this proof before projecting the staged rows.
    pub fn validate_input_schema(
        &self,
        schema: &InputSchema,
        direct: bool,
        profile: SchemaProfile,
    ) -> Result<(), String> {
        let mut columns = BTreeMap::new();
        for (name, column) in &schema.columns {
            if columns.insert(profile.identifier(name), column).is_some() {
                return Err(format!("ambiguous input column {name}"));
            }
        }
        let mut used = BTreeSet::from(["updated_at", "_updated_at"].map(|n| profile.identifier(n)));
        let mut bind = |slot: &str, ty: &str, name: &str| {
            let key = profile.identifier(name);
            let column = columns
                .get(&key)
                .ok_or_else(|| format!("missing raw column {name} for {slot}"))?;
            if !used.insert(key) {
                return Err(format!(
                    "reserved or duplicate raw column {name} for {slot}"
                ));
            }
            if !profile.lossless(&column.ty, direct, ty) {
                return Err(format!(
                    "column {name} ({}) cannot supply {slot} ({ty}) without loss",
                    column.ty
                ));
            }
            // Physical NULL is preserved. Deletes may omit non-key values.
            // In every case the operation, key and required values are
            // checked on the actual rows before endpoints are computed.
            Ok(())
        };
        for (name, ty) in [("_batch_id", "int"), ("_seq", "int"), ("_op", "text")] {
            bind(name, ty, name)?;
        }
        let mut mappings = schema.fields.keys().collect::<BTreeSet<_>>();
        for slot in &self.slots {
            let name = &slot.name;
            if self
                .fact
                .as_ref()
                .is_some_and(|fact| name == &fact.ingested_at)
            {
                if columns.contains_key(&profile.identifier(name)) || mappings.contains(name) {
                    return Err(format!(
                        "the supplier must omit the ingestion time column {name}"
                    ));
                }
                continue;
            }
            mappings.remove(name);
            match schema.fields.get(name) {
                Some(SchemaField::Column(raw)) => bind(name, &slot.ty, raw)?,
                Some(SchemaField::Version(n))
                    if *n > 0 && self.fact.as_ref().is_some_and(|f| name == &f.version) => {}
                // A tuple may contain an observed NULL role. Replacing the
                // entire role with a constant would discard key evidence.
                Some(SchemaField::Null)
                    if slot.nullable
                        && !self.key.contains(name)
                        && self.fact.as_ref().is_none_or(|f| !f.key.contains(name)) => {}
                None => {
                    return Err(format!(
                        "requires explicit format mapping for column {name}"
                    ))
                }
                _ => return Err(format!("invalid mapping for {name}")),
            }
        }
        if let Some(extra) = mappings.first() {
            return Err(format!("unexpected format mapping for {extra}"));
        }
        Ok(())
    }

    pub fn schema_changes(
        &self,
        discovery: &Discovery,
        dialect: &str,
    ) -> Result<Vec<SchemaChange>, String> {
        self.schema_changes_for(discovery, dialect, Validation::Current)
    }

    pub(super) fn schema_changes_for(
        &self,
        discovery: &Discovery,
        dialect: &str,
        validation: Validation,
    ) -> Result<Vec<SchemaChange>, String> {
        if self.history.is_some() {
            return self.history_changes(discovery, SchemaProfile::try_from(dialect)?, validation);
        }
        require(
            discovery.history.is_none(),
            "unexpected history registry on a v1 plan",
        )?;
        let Some((profile, registry, raw)) = self.schema_registry(discovery, dialect)? else {
            return Ok(vec![]);
        };
        let mut changes = Vec::new();
        let mut previous = registry.previous.as_ref();
        let mut checks = BTreeMap::new();
        for (index, batch) in raw.batches.iter().enumerate() {
            let prior = previous
                .replace(batch)
                .filter(|p| p.schema_version != batch.schema_version);
            if index != 0 && prior.is_none() {
                continue;
            }
            let current = reference(batch)?;
            let schema = registry
                .formats
                .get(&current.schema_version)
                .ok_or("missing input schema")?;
            let proof = checks
                .entry(current.schema_version)
                .or_insert_with(|| self.validate_input_schema(schema, registry.direct, profile));
            let Some(prior) = prior else {
                // The initial snapshot establishes the baseline. A repeated
                // format still has to support the current definition, even
                // when the accepted prefix predated an added binding.
                proof.as_ref().map_err(|reason| {
                    format!(
                        "{}.{} batch {} schema {} {reason}",
                        raw.to.address.database,
                        raw.to.address.table,
                        batch.batch_id,
                        current.schema_version
                    )
                })?;
                continue;
            };
            let before = reference(prior)?;
            let old = registry
                .formats
                .get(&before.schema_version)
                .ok_or("missing prior input schema")?;
            let from = Position {
                version: prior.batch_id,
                ..raw.to.clone()
            };
            // Exclude the observation clock, pin, approvals and unprocessed
            // tail. Both authenticated batch records include their formats.
            let id = fingerprint(&(
                "schema transition",
                profile,
                &discovery.scope,
                self,
                &raw.from,
                &from,
                prior,
                batch,
            ));
            let (decision, reason) = match proof {
                Err(reason) => (SchemaDecision::Incompatible, reason.clone()),
                Ok(()) if self.on_schema_change == SchemaPolicy::Compatible => (
                    SchemaDecision::Compatible,
                    "all required inputs are available without loss".into(),
                ),
                Ok(()) if registry.confirmations.contains(&id) => (
                    SchemaDecision::Confirmed,
                    "compatible transition confirmed by the owner".into(),
                ),
                Ok(()) => (
                    SchemaDecision::Stop,
                    "on_schema_change=stop requires explicit confirmation of this transition"
                        .into(),
                ),
            };
            changes.push(SchemaChange {
                version: None,
                id,
                from,
                batch_id: batch.batch_id,
                previous: before,
                current,
                differences: differences(old, schema),
                decision,
                reason,
            });
        }
        Ok(changes)
    }
}

fn reference(batch: &Batch) -> Result<SchemaRef, String> {
    Ok(SchemaRef {
        schema_version: batch.schema_version.ok_or("missing schema version")?,
        format: batch.format.clone().ok_or("missing format fingerprint")?,
    })
}

pub(super) fn differences(old: &InputSchema, new: &InputSchema) -> Vec<String> {
    let mut result = Vec::new();
    if old.address != new.address {
        result.push(format!(
            "input table {}.{} -> {}.{}",
            old.address.database, old.address.table, new.address.database, new.address.table
        ));
    }
    let describe =
        |c: &SchemaColumn| format!("{} {}", c.ty, if c.nullable { "NULL" } else { "NOT NULL" });
    for (name, before) in &old.columns {
        match new.columns.get(name) {
            None => result.push(format!("removed column {name} {}", describe(before))),
            Some(after) if before != after => result.push(format!(
                "changed column {name} {} -> {}",
                describe(before),
                describe(after)
            )),
            _ => {}
        }
    }
    for (name, column) in &new.columns {
        if !old.columns.contains_key(name) {
            result.push(format!("added column {name} {}", describe(column)));
        }
    }
    let render = |mapping: Option<&SchemaField>| match mapping {
        Some(SchemaField::Column(name)) => format!("column {name}"),
        Some(SchemaField::Version(n)) => format!("constant version {n}"),
        Some(SchemaField::Null) => "NULL".into(),
        None => "absent".into(),
    };
    for name in old
        .fields
        .keys()
        .chain(new.fields.keys())
        .collect::<BTreeSet<_>>()
    {
        let (before, after) = (old.fields.get(name), new.fields.get(name));
        if before != after {
            result.push(format!(
                "mapping {name} {} -> {}",
                render(before),
                render(after)
            ));
        }
    }
    result
}

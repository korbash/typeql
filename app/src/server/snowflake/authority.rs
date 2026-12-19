//! Trusted deployment settings and the schema owner's private attestations.
//! Readers match the pinned manifest against the read-only owner inventory.
use super::{Config, Record, Result};
use crate::{connectors::snowflake::publish::Generation, server::deploy::snowflake::Layout};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::{
    read_manifest::ReadManifest,
    refresh::{fingerprint, Address, ReleaseSnapshot, SchemaProfile},
};

const MISMATCH: &str = "server: Snowflake owner, generation or address mismatch";

pub(super) fn admit(config: &Config, var: impl Fn(&str) -> Option<String>) -> Result<Layout> {
    let layouts = config.snowflake.as_deref().unwrap_or_default();
    Layout::validate_all(layouts)?;
    let first = layouts.first().ok_or(MISMATCH)?;
    let registry = var("TYPEQL_REFRESH_BATCHES").ok_or(MISMATCH)?;
    let (path, table) = registry.rsplit_once('.').ok_or(MISMATCH)?;
    let registry = Address {
        database: path.into(),
        table: table.into(),
    };
    if config.profile != SchemaProfile::Snowflake
        || var(super::MODE).as_deref()
            != Some(if first.slot().is_some() {
                "production"
            } else {
                "test"
            })
        || config
            .read_scope
            .as_ref()
            .is_none_or(|scope| scope.role.eq_ignore_ascii_case(&config.scope.role))
        || config
            .snowflake_owner
            .as_ref()
            .is_none_or(|p| !p.is_absolute() || p.file_name().is_none())
        || !config.journal.is_absolute()
        || config.journal.file_name().is_none()
        || var("SNOWFLAKE_DATABASE").as_ref() != Some(&first.database)
        || var("SNOWFLAKE_SCHEMA").as_ref() != Some(&first.control)
        || !first.contains(&first.source, &registry)
        || first.slot().is_some()
            && (registry.table != "BATCHES" || registry.database != first.source)
    {
        return Err("server: require matching Snowflake mode, trusted schema assignments and separate reader access".into());
    }
    Ok(first.clone())
}

pub(super) fn slot(layout: &Layout, generation: &str) -> Generation {
    Generation {
        generation: generation.into(),
        writer_schema: layout.writer.clone(),
        reader_schema: layout.reader.clone(),
        runs_schema: layout.runs_schema.clone(),
    }
}

pub(super) fn layout<'a>(config: &'a Config, slot: &Generation) -> Result<&'a Layout> {
    config
        .snowflake
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|schema| {
            schema.slot().is_none_or(|id| id == slot.generation)
                && schema.writer == slot.writer_schema
                && schema.reader == slot.reader_schema
                && schema.runs_schema == slot.runs_schema
        })
        .ok_or_else(|| MISMATCH.into())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Attestation {
    pub(super) generation: String,
    pub(super) layout: Layout,
    pub(super) bindings: Vec<Mapping>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mapping {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) result: Option<super::routing::Physical>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) binding: Option<String>,
    pub(super) writer: Address,
    pub(super) reader: Address,
    pub(super) history_registry: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) view: Option<ViewProof>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct ViewProof {
    pub(super) recipe: crate::connectors::snowflake::inline::Recipe,
    pub(super) definition: String,
    pub(super) reads: Vec<Address>,
    pub(super) check: Option<String>,
    pub(super) query: Option<String>,
    pub(super) formats: BTreeMap<u64, String>,
}

impl ViewProof {
    fn verify(&self, plan: &typeql_protocol::refresh::RefreshPlan) -> Result<()> {
        if !self.recipe.matches(plan)
            || self.definition != fingerprint(&plan.definition)
            || self.query != plan.view_query.as_ref().map(fingerprint)
            || self.reads != plan.reads
            || self.check != plan.view_check.as_ref().map(fingerprint)
            || self.formats.is_empty() == plan.definition.history.is_some()
            || self.formats.len() != self.recipe.formats.len()
            || self
                .recipe
                .formats
                .iter()
                .any(|(id, f)| self.formats.get(id) != Some(&fingerprint(f)))
        {
            return Err("server: view differs from the owner projection".into());
        }
        Ok(())
    }

    pub(in crate::server) fn accepts(
        &self,
        registry: &typeql_protocol::refresh::HistoryRegistry,
    ) -> Result<()> {
        if registry
            .formats
            .iter()
            .any(|(id, format)| self.formats.get(id) != Some(&fingerprint(format)))
        {
            return Err("server: input format outside the provisioned history view".into());
        }
        Ok(())
    }
}

// Compare the entire projection graph before reserving a slot. In
// particular, the first source cannot publish with a missing dependent
// reader check. Read the owner file once for all views of this proposal.
pub(super) fn verify_projections<'a>(
    config: &'a Config,
    release: &'a str,
) -> impl FnMut(&typeql_protocol::refresh::RefreshPlan) -> Result<()> + 'a {
    let named = config
        .snowflake
        .iter()
        .flatten()
        .any(|l| l.slot() == Some(release));
    let mut proofs = None;
    move |plan| {
        if !named && !plan.definition.view {
            return Ok(());
        }
        if proofs.is_none() {
            let owner = attestations(config)?.remove(release).ok_or(MISMATCH)?;
            proofs = Some(
                owner
                    .bindings
                    .into_iter()
                    .map(|m| (m.writer.clone(), m))
                    .collect::<BTreeMap<_, _>>(),
            );
        }
        let mapping = proofs
            .as_ref()
            .and_then(|v| v.get(&plan.definition.address))
            .ok_or(MISMATCH)?;
        if named && mapping.binding.is_none() {
            return Err(MISMATCH.into());
        }
        match (&mapping.view, &mapping.result) {
            (Some(proof), None) if plan.definition.view => proof.verify(plan),
            (None, Some(result))
                if !plan.definition.view
                    && result.definition == plan.definition
                    && result.compiler == typeql_core::ENGINE_HASH
                    && result.reads == plan.reads =>
            {
                Ok(())
            }
            _ => Err(MISMATCH.into()),
        }
    }
}

pub(in crate::server) fn view_proof(
    config: &Config,
    generation: Option<&str>,
    plan: &typeql_protocol::refresh::RefreshPlan,
) -> Result<ViewProof> {
    let id = generation
        .or_else(|| config.snowflake.as_ref()?.first()?.slot())
        .ok_or(MISMATCH)?;
    let owner = attestations(config)?.remove(id).ok_or(MISMATCH)?;
    let proof = owner
        .bindings
        .into_iter()
        .find(|m| m.writer == plan.definition.address)
        .and_then(|m| m.view)
        .ok_or(MISMATCH)?;
    proof.verify(plan)?;
    Ok(proof)
}

/// Reuse evidence only when the old writer and every reader contract
/// survive unchanged. New physical formats may extend the old catalogue.
pub(super) fn reusable_histories(
    config: &Config,
    old: &ReadManifest,
    new: &ReadManifest,
) -> Result<Vec<String>> {
    if old.sdk != new.sdk || old.scope != new.scope || old.profile != new.profile {
        if new
            .bindings
            .iter()
            .any(|b| b.managed && old.bindings.contains(b))
        {
            return Err(MISMATCH.into());
        }
        return Ok(vec![]);
    }
    let entries = attestations(config)?;
    let previous = entries.get(&old.release).ok_or(MISMATCH)?;
    let next = entries.get(&new.release).ok_or(MISMATCH)?;
    let mut names = vec![];
    let safe = super::routing::eligible(previous, next)?;
    for b in &new.bindings {
        if b.managed && b.physical.table != next.layout.reader_table(&b.address.table)? {
            if !old.bindings.contains(b) || !safe.contains(&b.address) {
                return Err("server: cannot share changed results across releases".into());
            }
            names.push(b.name.clone());
            continue;
        }
        if !b.managed
            || !old.bindings.iter().any(|a| {
                a.managed
                    && a.address == b.address
                    && a.name == b.name
                    && a.definition == b.definition
                    && a.readers == b.readers
            })
        {
            continue;
        }
        let proof = |entry: &Attestation| {
            entry
                .bindings
                .iter()
                .find(|m| m.writer == b.address && m.history_registry)
                .and_then(|m| m.view.clone())
        };
        if let (Some(before), Some(after)) = (proof(previous), proof(next)) {
            if before.definition == after.definition
                && !before.formats.is_empty()
                && before
                    .formats
                    .iter()
                    .all(|(id, v)| after.formats.get(id) == Some(v))
            {
                names.push(b.name.clone());
            }
        }
    }
    Ok(names)
}

/// Follow only dependencies selected by this slot's compiler. Physical
/// publications form boundaries; their readers change when they are written.
pub(in crate::server) fn downstream_checks(
    config: &Config,
    generation: Option<&str>,
    source: &Address,
) -> Result<Vec<Address>> {
    let Some(layout) = config.snowflake.as_ref().and_then(|layouts| {
        layouts
            .iter()
            .find(|l| l.slot().is_some() && generation.is_none_or(|id| l.slot() == Some(id)))
    }) else {
        if config
            .snowflake
            .iter()
            .flatten()
            .any(|l| l.slot().is_some())
        {
            return Err(MISMATCH.into());
        }
        return Ok(vec![]);
    };
    let slot = layout.slot().ok_or(MISMATCH)?;
    let owner = attestations(config)?.remove(slot).ok_or(MISMATCH)?;
    let mut dirty = BTreeSet::from([source]);
    let mut checks = vec![];
    loop {
        let count = dirty.len();
        for m in &owner.bindings {
            let Some(proof) = &m.view else { continue };
            if m.history_registry
                || dirty.contains(&m.writer)
                || !proof.reads.iter().any(|a| dirty.contains(a))
            {
                continue;
            }
            dirty.insert(&m.writer);
            if proof.check.is_some() {
                checks.push(crate::connectors::snowflake::provision::check_address(
                    &m.reader, slot, &m.writer,
                )?);
            }
        }
        if count == dirty.len() {
            break;
        }
    }
    Ok(checks)
}

pub(super) fn attestations(config: &Config) -> Result<BTreeMap<String, Attestation>> {
    let owner = config.snowflake_owner.as_ref().ok_or(MISMATCH)?;
    let entries: Vec<Attestation> = serde_json::from_slice(
        &std::fs::read(owner).map_err(|_| "server: no Snowflake owner attestation")?,
    )
    .map_err(|_| "server: invalid Snowflake owner attestation")?;
    let layouts = config.snowflake.as_deref().unwrap_or_default();
    let mut by_id = BTreeMap::new();
    let mut writers = BTreeSet::new();
    for mut attestation in entries {
        if !layouts.contains(&attestation.layout)
            || attestation
                .layout
                .slot()
                .is_some_and(|id| id != attestation.generation)
            || !writers.insert(
                attestation
                    .layout
                    .slot()
                    .unwrap_or(&attestation.layout.writer)
                    .to_string(),
            )
            || attestation.generation.len() != 32
            || !attestation
                .generation
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        {
            return Err(MISMATCH.into());
        }
        attestation.bindings.sort_by(|x, y| x.writer.cmp(&y.writer));
        if by_id
            .insert(attestation.generation.clone(), attestation)
            .is_some()
        {
            return Err(MISMATCH.into());
        }
    }
    Ok(by_id)
}

/// Named slots are known in advance. Reject an unapproved target before
/// the first write, including during bootstrap. The opening rechecks the
/// complete mapping against the actual, measured heads.
pub(super) fn authorize(
    config: &Config,
    schema: &Layout,
    manifest: &ReadManifest,
    definitions: &BTreeMap<String, typeql_protocol::refresh::Definition>,
) -> Result<()> {
    let Some(id) = schema.slot() else {
        return Ok(());
    };
    let entries = attestations(config)?;
    let owner = entries
        .get(id)
        .ok_or("server: missing Snowflake slot attestation")?;
    if owner.layout != *schema
        || manifest.release != id
        || manifest.sdk != typeql_core::ENGINE_HASH
        || owner.bindings.len() != definitions.len()
        || definitions.is_empty()
    {
        return Err(MISMATCH.into());
    }
    let mut pending = definitions.clone();
    for b in manifest.bindings.iter().filter(|b| b.managed) {
        let d = pending.remove(&b.name).ok_or(MISMATCH)?;
        if !schema.contains(&schema.writer, &b.address)
            || d.address != b.address
            || !schema.contains(&schema.reader, &b.physical)
            || (b.physical.table != schema.reader_table(&d.address.table)?
                && (!super::routing::shareable(&d)
                    || !crate::connectors::snowflake::inline::physical_name(
                        &b.physical.table,
                        &d.address.table,
                    )))
            || !owner.bindings.iter().any(|m| {
                m.writer == d.address
                    && m.result.as_ref().is_none_or(|r| r.definition == d)
                    && m.binding
                        .as_ref()
                        .is_none_or(|v| v == &crate::connectors::snowflake::inline::binding_key(b))
                    && m.reader == b.physical
                    && m.history_registry == d.history.is_some()
                    && m.view.is_some() == d.view
                    && m.view.as_ref().is_none_or(|v| {
                        v.definition == fingerprint(&d) && v.query.is_some() == d.history.is_none()
                    })
            })
        {
            return Err(MISMATCH.into());
        }
    }
    if !pending.is_empty() {
        return Err(MISMATCH.into());
    }
    Ok(())
}

impl Record {
    /// Retain the owner's exact statement for each opened writer slot.
    /// A report-only release cannot rewrite even a retired address.
    pub(super) fn retain_owner(&mut self, config: &Config) -> Result<()> {
        let entries = attestations(config)?;
        let owner = entries.get(&self.generation).ok_or(MISMATCH)?;
        let digest = fingerprint(owner);
        if self
            .owners
            .entry(self.generation.clone())
            .or_insert_with(|| digest.clone())
            != &digest
        {
            return Err(MISMATCH.into());
        }
        Ok(())
    }

    pub(super) fn confirm_owners(&self, config: &Config) -> Result<()> {
        let entries = attestations(config)?;
        if self.owners.len() != self.predecessors.len() + 1 {
            return Err(MISMATCH.into());
        }
        for id in self.predecessors.iter().chain([&self.generation]) {
            let entry = entries.get(id).ok_or(MISMATCH)?;
            if self.owners.get(id) != Some(&fingerprint(entry))
                || entry.layout != *layout(config, self.writer(id)?)?
            {
                return Err("server: missing or changed owner attestation".into());
            }
        }
        let current = self.active.as_ref().ok_or(MISMATCH)?;
        check(
            config,
            self.writer(&self.generation)?,
            &current.manifest,
            &current.snapshot,
            entries.get(&self.generation).ok_or(MISMATCH)?,
        )
    }
}

/// Confirm the owner's slot inventory against the measured publication.
pub(super) fn attest(
    config: &Config,
    generation: &Generation,
    manifest: &ReadManifest,
    snapshot: &ReleaseSnapshot,
) -> Result<()> {
    let entries = attestations(config)?;
    let entry = entries.get(&generation.generation).ok_or(MISMATCH)?;
    check(config, generation, manifest, snapshot, entry)
}

fn check(
    config: &Config,
    generation: &Generation,
    manifest: &ReadManifest,
    snapshot: &ReleaseSnapshot,
    entry: &Attestation,
) -> Result<()> {
    let schema = layout(config, generation)?;
    let scope = config.read_scope.as_ref().ok_or(MISMATCH)?;
    manifest.validate(
        scope,
        SchemaProfile::Snowflake,
        if schema.slot().is_some() {
            &manifest.sdk
        } else {
            typeql_core::ENGINE_HASH
        },
        &schema.database,
    )?;
    if entry.layout != *schema || manifest.bindings.is_empty() || snapshot.scope != config.scope {
        return Err(MISMATCH.into());
    }
    let mut bindings = BTreeMap::new();
    for b in &entry.bindings {
        if !schema.contains(&schema.writer, &b.writer)
            || !schema.contains(&schema.reader, &b.reader)
            || (schema.reader_table(&b.writer.table)? != b.reader.table
                && !(schema.slot().is_some()
                    && b.result
                        .as_ref()
                        .is_some_and(|r| super::routing::shareable(&r.definition))
                    && crate::connectors::snowflake::inline::physical_name(
                        &b.reader.table,
                        &b.writer.table,
                    )))
            || bindings.insert(&b.writer, b).is_some()
        {
            return Err("server: invalid owner mapping".into());
        }
    }
    let mut heads: BTreeMap<_, _> = snapshot
        .heads
        .iter()
        .map(|r| (&r.definition.address, r))
        .collect();
    if heads.len() != snapshot.heads.len() || heads.is_empty() {
        return Err(MISMATCH.into());
    }
    for binding in &manifest.bindings {
        if !binding.managed {
            if !schema.contains(&schema.source, &binding.address)
                || binding.physical != binding.address
            {
                return Err(MISMATCH.into());
            }
            continue;
        }
        let mapping = bindings.remove(&binding.address).ok_or(MISMATCH)?;
        let head = heads.remove(&binding.address).ok_or(MISMATCH)?;
        if binding.name != head.definition.target
            || binding.physical != mapping.reader
            || mapping.history_registry != head.definition.history.is_some()
            || mapping.view.is_some() != head.definition.view
            || mapping
                .view
                .as_ref()
                .is_some_and(|v| v.definition != fingerprint(&head.definition))
        {
            return Err(MISMATCH.into());
        }
    }
    if !heads.is_empty() || !bindings.is_empty() {
        return Err("server: incomplete generation bindings".into());
    }
    Ok(())
}

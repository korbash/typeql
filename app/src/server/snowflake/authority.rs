//! Trusted deployment settings and the schema owner's private attestations.
//! The reader receives only the immutable manifest and route from Snowflake.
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
    pub(super) writer: Address,
    pub(super) reader: Address,
    pub(super) history_registry: bool,
}

fn attestations(config: &Config) -> Result<BTreeMap<String, Attestation>> {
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
            || b.physical.table != schema.reader_table(&d.address.table)?
            || !owner.bindings.iter().any(|m| {
                m.writer == d.address
                    && m.reader == b.physical
                    && m.history_registry == d.history.is_some()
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

/// The owner provisions immutable reader views, including a history's
/// companion registry, before opening. Only the server sees this file.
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
            || schema.reader_table(&b.writer.table)? != b.reader.table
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
        {
            return Err(MISMATCH.into());
        }
    }
    if !heads.is_empty() || !bindings.is_empty() {
        return Err("server: incomplete generation bindings".into());
    }
    Ok(())
}

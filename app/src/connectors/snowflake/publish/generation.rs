//! Writer slots are reserved at most once. Preparing a slot must not move
//! the active generation or reopen a name used by a reader or a late worker.
use super::{
    lit, reason,
    state::{self, State},
    AccessScope, Address, Db, Result, SchemaProfile,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use typeql_protocol::read_manifest::SnowflakeRoute;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generation {
    /// Immutable ID of the release that first opens this slot.
    pub generation: String,
    pub writer_schema: String,
    pub reader_schema: String,
    /// Only the first slot may use the initial archive in the control schema.
    pub runs_schema: Option<String>,
}

impl Generation {
    pub(super) fn route(&self, db: &Db, predecessors: &[String]) -> SnowflakeRoute {
        SnowflakeRoute {
            named_tables: self.named(),
            generation: self.generation.clone(),
            writer_schema: self.writer_schema.clone(),
            reader_schema: self.reader_schema.clone(),
            source_schema: if self.named() {
                db.registry.database.clone()
            } else {
                db.registry
                    .database
                    .strip_prefix(&format!("{}.", db.database))
                    .unwrap_or(&db.registry.database)
                    .to_owned()
            },
            predecessors: predecessors.to_vec(),
        }
    }

    pub(super) fn owns(&self, db: &Db, address: &Address) -> bool {
        if self.named() && typeql_protocol::read_manifest::stream_key(address) {
            return true;
        }
        let writer = if self.named() {
            self.writer_schema.clone()
        } else {
            format!("{}.{}", db.database, self.writer_schema)
        };
        !address.table.contains('.')
            && SchemaProfile::Snowflake.resolved_key(address, &db.database)
                == format!("{writer}.{}", address.table)
    }

    pub(super) fn named(&self) -> bool {
        self.runs_schema.as_deref().is_some_and(|s| s.contains('.'))
    }

    fn schemas(&self) -> impl Iterator<Item = &str> {
        [self.writer_schema.as_str(), self.reader_schema.as_str()]
            .into_iter()
            .chain(
                self.runs_schema
                    .as_deref()
                    .filter(|s| *s != self.writer_schema),
            )
    }
}

/// Keep the history of reservations private. Only the opening transaction
/// can move a candidate into current; only current IDs enter predecessors.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Slots {
    pub current: Option<Generation>,
    pub candidate: Option<Generation>,
    pub used: Vec<Generation>,
    pub predecessors: Vec<String>,
}

impl Slots {
    pub(super) fn primary(&self) -> Option<&Generation> {
        self.current.as_ref().or(self.candidate.as_ref())
    }

    pub(super) fn find(&self, id: &str) -> Option<&Generation> {
        self.current
            .iter()
            .chain(&self.candidate)
            .find(|slot| slot.generation == id)
    }

    /// Reject a reused or overlapping namespace, including a previous
    /// archive under a reader name and a previous reader under a writer name.
    pub(super) fn validate(&self, db: &Db) -> Result<()> {
        let mut ids = BTreeSet::new();
        let mut schemas = BTreeSet::new();
        let registry = SchemaProfile::Snowflake.resolved_key(&db.registry, &db.database);
        for (index, slot) in self.used.iter().enumerate() {
            slot.route(db, &[]).validate(&db.database, &db.schema)?;
            if slot.named() {
                if !db.trusted
                    || !ids.insert(&slot.generation)
                    || slot.runs_schema
                        != Some(format!("{}.{}", slot.writer_schema, slot.generation))
                    || self.used.first().is_none_or(|first| {
                        first.writer_schema != slot.writer_schema
                            || first.reader_schema != slot.reader_schema
                            || !first.named()
                    })
                {
                    return Err("server: invalid or repeated named writer generation".into());
                }
                continue;
            }
            if db.trusted
                || !ids.insert(&slot.generation)
                || (index > 0 && slot.runs_schema.is_none())
                || slot.schemas().any(|schema| {
                    schema.trim().is_empty()
                        || schema.trim() != schema
                        || schema.chars().any(char::is_control)
                        || schema.chars().count() > 255
                        || schema.contains('.')
                        || schema == db.schema
                        || registry.starts_with(&format!("{}.{schema}.", db.database))
                        || !schemas.insert(schema)
                })
            {
                return Err("server: reused or conflicting Snowflake generation".into());
            }
        }
        let mut opened = BTreeSet::new();
        if self
            .predecessors
            .iter()
            .any(|id| !ids.contains(id) || !opened.insert(id))
            || self
                .current
                .iter()
                .chain(&self.candidate)
                .any(|s| !self.used.contains(s) || !opened.insert(&s.generation))
            || self.current.is_none() && !self.predecessors.is_empty()
            || self
                .candidate
                .as_ref()
                .is_some_and(|s| Some(s) != self.used.last())
        {
            return Err("server: invalid Snowflake slot history".into());
        }
        Ok(())
    }

    pub(super) fn reserve(&mut self, db: &Db, slot: &Generation) -> Result<()> {
        if self.candidate.is_some() {
            return Err("server: a Snowflake candidate is already reserved".into());
        }
        let mut next = self.clone();
        next.candidate = Some(slot.clone());
        next.used.push(slot.clone());
        next.validate(db)?;
        *self = next;
        Ok(())
    }

    pub(super) fn abandon(&mut self, slot: &Generation) -> Result<()> {
        if self.candidate.as_ref() != Some(slot) {
            return Err("stale: cannot abandon another Snowflake candidate".into());
        }
        self.candidate = None;
        Ok(())
    }

    /// Advance the generation only for the reserved candidate. A report-only
    /// switch keeps the route, including the list of prior opening records.
    pub(super) fn promote(
        &mut self,
        db: &Db,
        generation: &str,
        release: &str,
    ) -> Result<SnowflakeRoute> {
        if self
            .current
            .as_ref()
            .is_some_and(|s| s.generation == generation)
        {
            if db.trusted
                || self.candidate.is_some()
                || self.used.iter().any(|s| s.generation == release)
            {
                return Err("release: ID belongs to a reserved generation".into());
            }
        } else {
            if generation != release
                || !self
                    .candidate
                    .as_ref()
                    .is_some_and(|s| s.generation == generation)
            {
                return Err("release: first opening must name the reserved generation".into());
            }
            if let Some(old) = self.current.take() {
                self.predecessors.push(old.generation);
            }
            self.current = self.candidate.take();
        }
        let active = self.current.as_ref().ok_or("release: missing generation")?;
        Ok(active.route(db, &self.predecessors))
    }
}

pub(super) fn set_primary(state: &mut State) {
    state.generation = state.slots.primary().map(|g| g.generation.clone());
}

pub(super) fn change(
    db: &Db,
    project: &str,
    rev: u64,
    next: &str,
    slot: &Generation,
    reserve: Option<&[String]>,
) -> Result<()> {
    state::transition(db, project, rev, |state, p| {
        if state.operation.is_some() {
            return Err("server: settle the pending refresh first".into());
        }
        if state.slots.used.is_empty() && (state.generation.is_some() || state.release.is_some()) {
            return Err("server: cannot replace a legacy writer pin".into());
        }
        if let Some(reuse) = reserve {
            state.slots.reserve(db, slot)?;
            if !reuse.is_empty() {
                let current = state
                    .slots
                    .current
                    .as_ref()
                    .ok_or("server: missing active slot")?;
                if !db.trusted
                    || !slot.named()
                    || !current.named()
                    || current.writer_schema != slot.writer_schema
                {
                    return Err("server: incompatible history view slots".into());
                }
                let relation = |s: &Generation, name:&str| -> Result<String> {
                    Ok(super::super::table(&Address {
                        database: format!("{}.{}", db.database, db.schema),
                        table: typeql_protocol::read_manifest::generation_table(
                            &s.generation, name,
                        )?,
                    }))
                };
                let source=relation(current,"_TQ_RUNS")?;
                let dest=relation(slot,"_TQ_RUNS")?;
                let names = reuse
                    .iter()
                    .map(|name| lit(name))
                    .collect::<Vec<_>>()
                    .join(",");
                // Same transaction as reservation and writer pause. An
                // interrupted attempt cannot leave a half-seeded archive.
                p.require(format!("SELECT COUNT(*)=0 FROM {dest}"));
                let columns = "RUN_SEQ,TARGET,ADDRESS,GENERATION,VERSION,PLAN_ID,PLAN,RECEIPT,WRITTEN,STATE_HASH";
                p.dml(format!(
                    "INSERT INTO {dest} ({columns}) SELECT {columns} FROM {source} WHERE TARGET IN ({names})"
                ));
                p.require(format!(
                    "SELECT COUNT(DISTINCT TARGET)={} FROM {dest} WHERE WRITTEN",
                    reuse.len()
                ));
                // Retain only the acceptance metadata of admitted histories.
                let from=relation(current,"_TQ_PARTS")?;
                let into=relation(slot,"_TQ_PARTS")?;
                p.require(format!("SELECT COUNT(*)=0 FROM {into}"));
                p.dml(format!("INSERT INTO {into} (SOURCE,BATCH_ID,SCHEMA_VERSION) SELECT SOURCE,BATCH_ID,SCHEMA_VERSION FROM {from} WHERE SOURCE IN (SELECT DISTINCT CONCAT(doc:input:database::VARCHAR,'.',doc:input:table::VARCHAR) FROM (SELECT PARSE_JSON(RECEIPT):definition doc FROM {dest} WHERE WRITTEN) WHERE doc:view::BOOLEAN AND doc:input IS NOT NULL)"));
            }
            p.require(format!(
                "SELECT COUNT(*)=0 FROM TQ_SERVER_RELEASES WHERE RELEASE={}",
                lit(&slot.generation)
            ));
        } else {
            state.slots.abandon(slot)?;
        }
        set_primary(state);
        state.journal = next.to_owned();
        Ok(())
    })
    .map(drop)
}

pub fn pin_candidate(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
    slot: &Generation,
    reuse: &[String],
) -> std::result::Result<(), String> {
    state::open(scope)
        .and_then(|db| change(&db, project, rev, next, slot, Some(reuse)))
        .map_err(|e| reason(e, "server: reload Snowflake state before retry"))
}

pub fn abandon_candidate(
    scope: &AccessScope,
    project: &str,
    rev: u64,
    next: &str,
    slot: &Generation,
) -> std::result::Result<(), String> {
    state::open(scope)
        .and_then(|db| change(&db, project, rev, next, slot, None))
        .map_err(|e| reason(e, "server: reload Snowflake state before retry"))
}

#[cfg(test)]
mod tests;

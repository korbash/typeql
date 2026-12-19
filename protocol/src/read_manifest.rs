//! Immutable input to one analytical execution. Generation retention is a
//! guarantee of the issuing database, not a TTL inferred by the reader.
use crate::refresh::{AccessScope, Address, SchemaProfile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const VERSION: u32 = 1;

/// Internal relation key for a supplier with no persisted output. The
/// compiler and writer recompute this key from the actual source.
pub const HISTORY_DOMAIN: &str = "__typeql_input";
pub fn stream(input: &Address) -> Address {
    Address {
        database: HISTORY_DOMAIN.into(),
        table: format!("H_{}", crate::refresh::fingerprint(input)),
    }
}
pub fn stream_key(a: &Address) -> bool {
    a.database == HISTORY_DOMAIN
        && a.table.strip_prefix("H_").is_some_and(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
}
/// A report-only release may still point to the previous writer generation.
/// Read both pointers in one snapshot, before opening any generation file.
pub const FETCH_SQLITE: &str = "SELECT r.release, r.manifest, s.installation, g.release
    FROM tq_server_releases r JOIN tq_server_active a ON a.release=r.release
    JOIN tq_server_state s ON s.singleton=a.singleton
    JOIN tq_server_generation g ON g.singleton=a.singleton
    WHERE a.singleton=1 AND r.scope=?1 AND r.profile=?2";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadManifest {
    pub version: u32,
    pub sdk: String,
    pub scope: AccessScope,
    pub profile: SchemaProfile,
    pub release: String,
    pub commit: String,
    pub bindings: Vec<ReadBinding>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadBinding {
    pub name: String,
    pub address: Address,
    pub physical: Address,
    /// Includes ordinary aliases at the managed address.
    pub managed: bool,
    pub definition: String,
    pub population: String,
    pub equations: BTreeMap<String, String>,
    /// Exact additional reading declarations verified in this release.
    /// An older manifest grants no additional equations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub readers: BTreeMap<String, String>,
    pub max_lag: Option<u64>,
}

/// Public projection of the owner's approved slot. It contains neither
/// archive locations nor information about candidates or the server journal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnowflakeRoute {
    /// Logical names stay in the models schema. The immutable reader
    /// address is a generation-qualified table in the control schema.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named_tables: bool,
    pub generation: String,
    pub writer_schema: String,
    pub reader_schema: String,
    /// External publications can only point into this installation's input schema.
    pub source_schema: String,
    /// Earlier opened generation IDs, oldest first. An abandoned slot is private.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub predecessors: Vec<String>,
}

/// Owner-issued, canonical generation identifiers for shared schemas.
pub fn generation_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub fn generation_table(id: &str, table: &str) -> Result<String, String> {
    let name = format!("TQ_{id}__{table}");
    if !generation_id(id)
        || table.is_empty()
        || table.contains(['.', '"'])
        || table.chars().any(char::is_control)
        || name.chars().count() > 255
    {
        return Err("invalid Snowflake generation table".into());
    }
    Ok(name)
}

/// A named-slot route stores the exact database and schema of each
/// external location. No component is a SQL fragment or an implicit default.
pub fn qualified_schema(path: &str) -> bool {
    let Some((db, schema)) = path.split_once('.') else {
        return false;
    };
    [db, schema].into_iter().all(|s| {
        !s.is_empty()
            && s.trim() == s
            && s.chars().count() <= 255
            && !s.contains(['.', '"'])
            && !s.chars().any(char::is_control)
    }) && !schema.eq_ignore_ascii_case("INFORMATION_SCHEMA")
}

impl SnowflakeRoute {
    pub fn validate(&self, database: &str, control: &str) -> Result<(), String> {
        let valid =
            |v: &str| !v.trim().is_empty() && v.trim() == v && !v.chars().any(char::is_control);
        let mut ids = std::collections::BTreeSet::from([&self.generation]);
        if !valid(&self.generation)
            || self
                .predecessors
                .iter()
                .any(|id| !valid(id) || !ids.insert(id))
            || [database, control, &self.reader_schema]
                .iter()
                .any(|s| !valid(s) || s.contains('.') || s.chars().count() > 255)
            || self.writer_schema == self.source_schema
            || if self.named_tables {
                let tech = format!("{database}.{control}");
                self.reader_schema != control
                    || !generation_id(&self.generation)
                    || self.predecessors.iter().any(|id| !generation_id(id))
                    || self.writer_schema == tech
                    || self.source_schema == tech
                    || [&self.writer_schema, &self.source_schema, &tech]
                        .iter()
                        .any(|s| !qualified_schema(s))
            } else {
                self.reader_schema == control
                    || [&self.writer_schema, &self.source_schema].iter().any(|s| {
                        !valid(s)
                            || s.contains('.')
                            || s.chars().count() > 255
                            || *s == control
                            || *s == &self.reader_schema
                    })
            }
        {
            return Err("invalid Snowflake generation or schemas".into());
        }
        Ok(())
    }

    /// Validate both halves of each managed path, resolving two-part
    /// declarations in the same database used by the reader and publisher.
    pub fn check_bindings(
        &self,
        m: &ReadManifest,
        database: &str,
        control: &str,
    ) -> Result<(), String> {
        self.validate(database, control)?;
        if self.named_tables && m.release != self.generation {
            return Err("named Snowflake release differs from its physical generation".into());
        }
        let prefix = |path: &str| {
            if self.named_tables {
                format!("{path}.")
            } else {
                format!("{database}.{path}.")
            }
        };
        let writer = prefix(&self.writer_schema);
        let reader = format!("{database}.{}.", self.reader_schema);
        let source = prefix(&self.source_schema);
        let key = |a: &Address| SchemaProfile::Snowflake.resolved_key(a, database);
        for b in &m.bindings {
            let logical = key(&b.address);
            let physical = key(&b.physical);
            let valid = if b.managed {
                let expected = if self.named_tables {
                    generation_table(&self.generation, &b.address.table)?
                } else {
                    b.address.table.clone()
                };
                !b.address.table.contains('.')
                    && (expected == b.physical.table
                        || self.named_tables
                            && !stream_key(&b.address)
                            && self.predecessors.iter().any(|id| {
                                generation_table(id, &b.address.table).ok().as_ref()
                                    == Some(&b.physical.table)
                            }))
                    && (logical.strip_prefix(&writer) == Some(b.address.table.as_str())
                        || self.named_tables && stream_key(&b.address))
                    && physical.strip_prefix(&reader) == Some(b.physical.table.as_str())
            } else {
                logical == physical
                    && !b.address.table.contains('.')
                    && logical.strip_prefix(&source) == Some(b.address.table.as_str())
            };
            if !valid {
                return Err(format!("invalid Snowflake release mapping for {logical}"));
            }
        }
        Ok(())
    }
}

impl ReadManifest {
    /// Resolve two-part Snowflake paths in the same context as execution.
    /// An alias, including one spelled with a different case on SQLite,
    /// cannot reclassify a managed address as an external input.
    pub fn validate(
        &self,
        scope: &AccessScope,
        profile: SchemaProfile,
        sdk: &str,
        database: &str,
    ) -> Result<(), String> {
        if self.version != VERSION || self.sdk != sdk {
            return Err(format!(
                "release {} uses protocol {} / SDK {} instead of {} / {}; update the SDK",
                self.commit, self.version, self.sdk, VERSION, sdk
            ));
        }
        if &self.scope != scope
            || self.profile != profile
            || self.release.is_empty()
            || self.commit.is_empty()
            || [&scope.role, &scope.connection, &scope.policy]
                .iter()
                .any(|s| s.trim().is_empty())
            || (profile == SchemaProfile::Snowflake && database.is_empty())
        {
            return Err("wrong or incomplete release scope, profile or revision".into());
        }
        let key = |address: &Address| profile.resolved_key(address, database);
        let mut logical = BTreeMap::new();
        let mut physical = BTreeMap::new();
        for b in &self.bindings {
            for a in [&b.address, &b.physical] {
                let path = a.scan();
                let parts = path.split('.').count();
                let table = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                if path.contains('\0')
                    || path.split('.').any(str::is_empty)
                    || !(parts == 2 || profile == SchemaProfile::Snowflake && parts == 3)
                    || table.starts_with("tq_server_")
                    || table.starts_with("_tq_server_")
                {
                    return Err(format!("invalid release address {path}"));
                }
            }
            if b.name.is_empty() || b.definition.is_empty() || b.population.is_empty() {
                return Err("incomplete release binding".into());
            }
            if (!b.managed && !b.readers.is_empty())
                || b.readers
                    .iter()
                    .any(|(name, hash)| name.is_empty() || name == &b.name || hash.is_empty())
            {
                return Err("invalid release reader".into());
            }
            let source = key(&b.address);
            let pinned = key(&b.physical);
            if logical
                .insert(source.clone(), b.managed)
                .is_some_and(|managed| b.managed || managed)
                || physical
                    .insert(pinned.clone(), source.clone())
                    .is_some_and(|other| other != source)
                || b.managed == (source == pinned)
            {
                return Err(format!("conflicting release binding {source} -> {pinned}"));
            }
        }
        for b in self.bindings.iter().filter(|b| b.managed) {
            for path in [
                key(&b.physical),
                key(&b.physical.batches()),
                key(&b.address.batches()),
            ] {
                if logical.contains_key(&path)
                    || path != key(&b.physical) && physical.contains_key(&path)
                {
                    return Err(format!("overlapping release addresses at {path}"));
                }
            }
        }
        Ok(())
    }
}

//! Immutable input to one analytical execution. Generation retention is a
//! guarantee of the issuing database, not a TTL inferred by the reader.
use crate::refresh::{AccessScope, Address, SchemaProfile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const VERSION: u32 = 1;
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
    pub max_lag: Option<u64>,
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

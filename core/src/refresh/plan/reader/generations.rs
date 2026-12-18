//! A previous manifest proves that an old branch declared a real deployment.
//! It never supplies a scan. Even for a relocated publication the chosen
//! realization must match the saved local equations and the current release.
use super::{BTreeMap, BTreeSet, ReadBinding, ReadManifest, Result, SchemaProfile};

pub(super) struct Published<'a> {
    previous: BTreeMap<String, &'a ReadBinding>,
    current: BTreeMap<&'a str, &'a ReadBinding>,
}

fn same_publication(a: &ReadBinding, b: &ReadBinding) -> bool {
    a.managed
        && b.managed
        && a.name == b.name
        && a.address.table == b.address.table
        && a.definition == b.definition
        && a.population == b.population
        && a.equations == b.equations
        && a.readers == b.readers
        && a.max_lag == b.max_lag
}

impl<'a> Published<'a> {
    /// The reader has verified the immutable predecessor chain in the
    /// database. Recheck all protocol, policy and address constraints here.
    pub(super) fn checked(
        active: &'a ReadManifest,
        predecessors: &'a [ReadManifest],
        database: &str,
    ) -> Result<Self> {
        let mut current = BTreeMap::new();
        let mut previous = BTreeMap::new();
        if predecessors.is_empty() {
            return Ok(Self { previous, current });
        }
        let profile = SchemaProfile::Snowflake;
        if active.profile != profile {
            return Err("only Snowflake releases may use historical addresses".into());
        }
        let mut ids = BTreeSet::new();
        let mut retired = BTreeSet::new();
        let schema = |path: String| path.rsplit_once('.').map(|(prefix, _)| prefix.to_owned());
        for release in std::iter::once(active).chain(predecessors) {
            release.validate(&active.scope, profile, crate::ENGINE_HASH, database)?;
            if !ids.insert(&release.release) {
                return Err("duplicate release in generation history".into());
            }
            let mut names = BTreeSet::new();
            for binding in release.bindings.iter().filter(|b| b.managed) {
                let logical = profile.resolved_key(&binding.address, database);
                let physical = profile.resolved_key(&binding.physical, database);
                let local = |path: &str| path.split('.').next() == Some(database);
                if !local(&logical)
                    || !local(&physical)
                    || binding.address.table != binding.physical.table
                    || !names.insert(&binding.name)
                {
                    return Err("foreign or ambiguous managed release binding".into());
                }
                if release.release != active.release {
                    retired.extend(schema(logical.clone()));
                    retired.extend(schema(physical));
                }
                if release.release == active.release {
                    // A wider active table has a different fingerprint. Check
                    // it against its own equations, including unused columns.
                    if binding.definition
                        != super::read_definition(
                            &binding.population,
                            &binding.equations,
                            &binding.readers,
                            binding.max_lag,
                        )?
                    {
                        return Err("inconsistent active managed release definition".into());
                    }
                    current.insert(binding.name.as_str(), binding);
                } else if previous
                    .insert(logical, binding)
                    .is_some_and(|prior| prior != binding)
                {
                    return Err("conflicting historical writer bindings".into());
                }
            }
        }
        // An ordinary alias must not reopen an earlier writer, reader
        // view, or history companion. All live scans use the current route.
        for b in &active.bindings {
            for path in [&b.address, &b.physical] {
                if schema(profile.resolved_key(path, database))
                    .is_some_and(|s| retired.contains(&s))
                {
                    return Err("active binding overlaps a historical generation".into());
                }
            }
        }
        Ok(Self { previous, current })
    }

    pub(super) fn relocated(
        &self,
        local: &ReadBinding,
        address: &str,
    ) -> Option<(&'a ReadBinding, Option<&'static str>)> {
        let published = self.previous.get(address)?;
        let current = *self.current.get(local.name.as_str())?;
        // The previous release establishes provenance. After relocation use
        // the usual ReadPin checks of population, lag and demanded equations
        // against the current binding, just as at an unchanged address.
        let reason = if !same_publication(local, published) {
            Some("local publication differs from the earlier managed binding")
        } else if local.address.table != current.address.table {
            Some("relocated table name changed")
        } else {
            None
        };
        Some((current, reason))
    }
}

//! Recompile eligible jobs against a second, pinned set of physical inputs.
//! The ordinary batch contains no history, credentials or mutable run state.
use super::{
    batch::{address, Batch},
    fingerprint, BindingKind, Contract, Result, Store,
};
use crate::sql::data_tests::scope::Previous;
use crate::statistics::{CounterSource, Evidence, StatisticsManifest};
use crate::storage::bindings::constraints::scan;
use crate::{CoreError, PublishedModel};
use std::collections::{BTreeMap, BTreeSet};

type Snapshots = BTreeMap<String, (String, String)>;

impl PublishedModel {
    /// Compile-only SQL for verification over two snapshots. Each source maps
    /// a manifest input address to (database, table) of its previous snapshot.
    /// Eligibility requires evidence of the same physical schema and SQL
    /// semantics on both sides. GROUP BY and key joins must use exact typed
    /// equality (including binary text and compatible numeric carriers).
    /// Without that evidence the verifier must omit the job from eligible.
    /// The published address reads the current one. The second result names
    /// jobs actually narrowed. Only the refresh verifier may certify their
    /// result, after validating baseline, intervals, scope and lineage.
    pub fn scoped_data_tests(
        &self,
        manifest: &StatisticsManifest,
        sources: &Snapshots,
        eligible: &BTreeSet<String>,
    ) -> Result<(StatisticsManifest, BTreeSet<String>)> {
        let full = self.statistics_manifest(manifest.scope.clone(), manifest.slice.clone())?;
        if fingerprint(manifest)? != fingerprint(&full)? {
            return Err(CoreError::InputConflict(
                "scoped data tests require this publication's full manifest".into(),
            ));
        }
        if eligible.is_empty()
            || sources.is_empty()
            || full.slice.as_deref().is_none_or(|s| s.trim().is_empty())
        {
            return Ok((full, BTreeSet::new()));
        }
        self.with_reader(|store, _| compile(store, full, sources, eligible))
    }
}

// Input addresses preserve the database/table split. A physical scan does
// not, so ambiguous addresses and aliases cannot certify independent snapshots.
fn previous(store: &Store, sources: &Snapshots) -> Result<Previous> {
    let mut scans = BTreeMap::<String, BTreeSet<(String, String)>>::new();
    for (_, binding) in store.published_bindings(BindingKind::Table)? {
        let Contract::Representation(table) = &binding.contract else {
            continue;
        };
        let Some((db, name)) = table.storage.table() else {
            continue;
        };
        let current = scan(db, name);
        scans
            .entry(current.to_ascii_lowercase())
            .or_default()
            .insert((address(db, name), current));
    }
    let mut copies = BTreeMap::<String, usize>::new();
    for (db, name) in sources.values() {
        *copies
            .entry(scan(db, name).to_ascii_lowercase())
            .or_default() += 1;
    }
    let mut previous = BTreeMap::new();
    for inputs in scans.values().filter(|inputs| inputs.len() == 1) {
        for (input, current) in inputs {
            let Some((db, name)) = sources.get(input) else {
                continue;
            };
            let old = scan(db, name);
            let key = old.to_ascii_lowercase();
            if !db.trim().is_empty()
                && !name.trim().is_empty()
                && !old.contains('\0')
                && !scans.contains_key(&key)
                && copies[&key] == 1
            {
                previous.insert(current.clone(), old);
            }
        }
    }
    Ok(Previous::new(previous))
}

fn compile(
    store: &Store,
    mut full: StatisticsManifest,
    sources: &Snapshots,
    eligible: &BTreeSet<String>,
) -> Result<(StatisticsManifest, BTreeSet<String>)> {
    let mut applied = BTreeSet::new();
    let previous = previous(store, sources)?;
    if previous.is_empty() {
        return Ok((full, applied));
    }
    let batch = Batch::build_with(store, previous)?;
    let mut compiled = batch
        .jobs
        .into_iter()
        .map(|j| (j.id.clone(), j))
        .collect::<BTreeMap<_, _>>();
    let details = batch
        .checks
        .into_iter()
        .map(|c| (c.id, c.evidence))
        .collect::<BTreeMap<_, _>>();
    let mut selected = BTreeSet::new();
    for job in &mut full.jobs {
        if !eligible.contains(&job.id)
            || !job.parameters.is_empty()
            || !job.inputs.keys().all(|input| sources.contains_key(input))
        {
            continue;
        }
        let Some(replacement) = compiled.remove(&job.id) else {
            continue;
        };
        // Unsupported shapes retain their full plan. A scoped counter can
        // witness exactly the original claims and never a size observation.
        let violations = job
            .columns
            .iter()
            .filter(|c| matches!(c.source, CounterSource::Violations { .. }))
            .collect::<Vec<_>>();
        if violations.is_empty()
            || replacement.sql == job.sql
            || replacement.inputs != job.inputs
            || !replacement.parameters.is_empty()
            || fingerprint(&violations)? != fingerprint(&replacement.columns)?
        {
            continue;
        }
        let ids = violations
            .iter()
            .flat_map(|column| match &column.source {
                CounterSource::Violations { checks } => checks.iter(),
                _ => unreachable!(),
            })
            .collect::<Vec<_>>();
        if ids.iter().any(|id| !matches!(details.get(*id), Some(Evidence::Sql { parameters, .. }) if parameters.is_empty())) {
            continue;
        }
        selected.extend(ids.into_iter().cloned());
        applied.insert(job.id.clone());
        *job = replacement;
    }
    for check in &mut full.checks {
        if selected.contains(&check.id) {
            check.evidence = details[&check.id].clone();
        }
    }
    // Version 1 accepts only full jobs. A partial set of counters must
    // pass through the interval verifier before it can establish a pass.
    if !applied.is_empty() {
        full.version = crate::statistics::verification::VERIFICATION_VERSION;
    }
    Ok((full, applied))
}

//! Mutable inputs read while constructing a physical plan. The caller keys
//! immutable roots and query options. A CellId already commits to its formula
//! and all immutable inputs, so no traversal of those inputs is needed here.
use super::*;
use crate::{
    interrupt::poll,
    semantic_plan::identity::NominalDeclKey,
    statistics::{Observation, ObservationKey},
    storage::bindings::Contract,
};
use std::sync::Mutex;

#[derive(Default, Serialize)]
pub(in crate::storage) struct Reads {
    names: BTreeSet<NameKey>,
    populations: BTreeSet<String>,
    bindings: BTreeSet<String>,
    catalogs: BTreeSet<(&'static [u8], Option<NominalDeclKey>)>,
    // The statistics snapshot can change independently of the model. Compare
    // these exact inputs on every lookup, including on the same publication.
    #[serde(skip)]
    observations: BTreeMap<ObservationKey, Option<Observation>>,
}

impl Store {
    pub(crate) fn read_observation(&self, key: &ObservationKey) -> Option<&Observation> {
        let value = self.query_cost.as_ref()?.observation(key);
        if let Some(reads) = self.plan_reads.borrow_mut().as_mut() {
            if !reads.observations.contains_key(key) {
                reads.observations.insert(key.clone(), value.cloned());
            }
        }
        value
    }

    pub(crate) fn observation(&self, key: &ObservationKey) -> Option<u64> {
        self.read_observation(key).map(|value| value.value)
    }

    pub(crate) fn observation_estimated(&self, key: &ObservationKey) -> bool {
        self.read_observation(key)
            .is_some_and(|value| value.estimated)
    }
}

impl Reads {
    pub(super) fn catalog(&mut self, prefix: &'static [u8], roots: &[NominalDeclKey]) {
        // An empty slice still reads the bucket for unrooted declarations.
        self.catalogs.insert((prefix, None));
        self.catalogs
            .extend(roots.iter().map(|root| (prefix, Some(root.clone()))));
    }

    pub(in crate::storage) fn name(&mut self, key: &NameKey) {
        if !self.names.contains(key) {
            self.names.insert(key.clone());
        }
    }

    pub(in crate::storage) fn binding(&mut self, key: &str) {
        if !self.bindings.contains(key) {
            self.bindings.insert(key.into());
        }
    }

    pub(super) fn population(&mut self, key: &str) {
        if !self.populations.contains(key) {
            self.populations.insert(key.into());
        }
    }

    // Hash self-delimiting values in index order. Keep the keys of the
    // queries, including empty ranges, but no snapshot or copied contracts.
    fn fingerprint(&self, index: &RevisionIndex) -> Result<[u8; 32]> {
        let mut digest = Sha256::new();
        let cell = |key: &NameKey| {
            index
                .names
                .get(key)
                .and_then(|row| row.as_ref())
                .map(|name| name.cell.0)
        };
        poll()?;
        digest.update(encode(&("sdk", index.sdk_types.identity()))?);
        for key in &self.names {
            poll()?;
            digest.update(encode(&("name", cell(key)))?);
        }
        let mut pending = self.bindings.iter().collect::<BTreeSet<_>>();
        for (prefix, root) in &self.catalogs {
            poll()?;
            digest.update(encode(&("catalog", prefix, root))?);
            let Some(keys) = index
                .names
                .buckets(prefix)
                .and_then(|buckets| buckets.get(root))
            else {
                continue;
            };
            for key in keys {
                poll()?;
                let Some(Some(entry)) = index.names.get(key) else {
                    continue;
                };
                if *prefix == NameKey::BINDING_PREFIX {
                    if !names::table_publication(entry) {
                        continue;
                    }
                    if let NameKey::Project(ProjectName::Binding(binding)) = key {
                        pending.insert(binding);
                    }
                }
                digest.update(encode(&("member", key, entry.cell.0))?);
            }
        }
        for population in &self.populations {
            for failed in [false, true] {
                poll()?;
                digest.update(encode(&("range", failed))?);
                for key in index.names.recoveries(&(population.clone(), failed)) {
                    poll()?;
                    let NameKey::Project(ProjectName::Binding(binding)) = key else {
                        unreachable!("only bindings have recovery selectors");
                    };
                    digest.update(encode(&("candidate", binding))?);
                    pending.insert(binding);
                }
            }
        }

        // All tables in the recovery participate in the choice. Even an
        // unchosen table can change without changing the recovery root.
        let mut seen = BTreeSet::new();
        while let Some(binding) = pending.pop_first() {
            poll()?;
            if !seen.insert(binding) {
                continue;
            }
            let key = NameKey::Project(ProjectName::Binding(binding.clone()));
            let row = index.physical.get(binding);
            digest.update(encode(&(
                "binding",
                binding,
                cell(&key),
                row.map(|row| row.digest),
            ))?);
            for (slot, id) in index.names.binding_inputs(binding) {
                poll()?;
                digest.update(encode(&("slot", slot, id.0))?);
            }
            if let Some(row) = row {
                if let Contract::Recovery(recovery) = &row.binding.contract {
                    poll()?;
                    pending.extend(recovery.sources.values());
                }
            }
        }
        Ok(digest.finalize().into())
    }
}

pub(crate) struct Manifest {
    // Identifies immutable reader state without retaining its snapshot.
    publication: Mutex<Arc<()>>,
    reads: Reads,
    fingerprint: [u8; 32],
    weight: usize,
}

impl Manifest {
    // A nested hit would skip recording its dependencies in the enclosing
    // manifest. Rebuild under the active recorder without opening a new one.
    fn reusable_publication(store: &Store) -> Option<&Arc<()>> {
        if !store.read_only
            || store.name_draft.borrow().is_some()
            || store.plan_reads.borrow().is_some()
        {
            return None;
        }
        store.publication.as_ref()
    }

    pub(crate) fn capture<T, E: From<crate::CoreError>>(
        store: &Store,
        compile: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<(T, Option<Self>), E> {
        let Some(publication) = Self::reusable_publication(store) else {
            return compile().map(|plan| (plan, None));
        };
        struct Recording<'a>(&'a Store);
        impl Drop for Recording<'_> {
            fn drop(&mut self) {
                self.0.plan_reads.borrow_mut().take();
            }
        }
        let _recording = Recording(store);
        *store.plan_reads.borrow_mut() = Some(Reads::default());
        let plan = compile()?;
        let mut reads = store
            .plan_reads
            .borrow_mut()
            .take()
            .expect("recording plan reads");
        // Bound inputs are checked together by binding range. Keep exact
        // point reads that have no corresponding binding lookup.
        reads.names.retain(|key| match key {
            NameKey::Project(
                ProjectName::Binding(binding) | ProjectName::BindingInput { binding, .. },
            ) => !reads.bindings.contains(binding),
            _ => true,
        });
        let fingerprint = reads.fingerprint(&store.revision_index.borrow())?;
        let weight = std::mem::size_of::<Self>()
            + encode(&reads)?.len()
            + 2 * (reads.names.len() * std::mem::size_of::<NameKey>()
                + (reads.populations.len() + reads.bindings.len()) * std::mem::size_of::<String>());
        let weight = weight
            + 2 * reads.catalogs.len() * std::mem::size_of::<(&[u8], Option<NominalDeclKey>)>();
        let weight = reads
            .observations
            .iter()
            .fold(weight, |bytes, (key, value)| {
                bytes
                    .saturating_add(
                        2 * std::mem::size_of::<(ObservationKey, Option<Observation>)>(),
                    )
                    .saturating_add(key.weight())
                    .saturating_add(value.as_ref().map_or(0, Observation::weight))
            });
        Ok((
            plan,
            Some(Self {
                publication: Mutex::new(publication.clone()),
                reads,
                fingerprint,
                weight,
            }),
        ))
    }

    pub(crate) fn valid(&self, store: &Store) -> Result<bool> {
        let Some(publication) = Self::reusable_publication(store) else {
            return Ok(false);
        };
        poll()?;
        for (key, previous) in &self.reads.observations {
            poll()?;
            if store
                .query_cost
                .as_ref()
                .and_then(|options| options.observation(key))
                != previous.as_ref()
            {
                return Ok(false);
            }
        }
        if Arc::ptr_eq(&self.publication.lock().unwrap(), publication) {
            return Ok(true);
        }
        // Readers may race to remember different publications. Each is
        // validated against the original fingerprint, outside the lock.
        if self.reads.fingerprint(&store.revision_index.borrow())? != self.fingerprint {
            return Ok(false);
        }
        *self.publication.lock().unwrap() = publication.clone();
        Ok(true)
    }

    pub(crate) fn weight(&self) -> usize {
        self.weight
    }
}

#[test]
fn fingerprint_distinguishes_empty_catalog_buckets() -> Result<()> {
    let root = |name: &str| NominalDeclKey {
        namespace: "shop".into(),
        name: name.into(),
    };
    let mut reads = Reads::default();
    reads.catalog(&[7], &[root("Paid")]);
    reads.catalog(&[7], &[root("Deal")]);
    let index = RevisionIndex::default();
    let empty = reads.fingerprint(&index)?;
    let with_request = |bucket| {
        let mut next = index.clone();
        next.names.set(
            NameKey::Project(ProjectName::Recovery {
                source: "sales".into(),
                binding: "totals".into(),
            }),
            Some(Name {
                cell: CellId::fixture("sales"),
                source: None,
                metadata: NameMetadata::fixture("fixture", None, None),
            }),
            bucket,
            false,
            None,
        );
        reads.fingerprint(&next)
    };
    assert_eq!(empty, with_request(Some(root("User")))?);
    let paid = with_request(Some(root("Paid")))?;
    assert_ne!(empty, paid);
    assert_ne!(paid, with_request(Some(root("Deal")))?);
    assert_ne!(empty, with_request(None)?);
    Ok(())
}

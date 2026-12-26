//! Mutable inputs read while constructing a physical plan. The caller keys
//! immutable roots and query options. A CellId already commits to its formula
//! and all immutable inputs, so no traversal of those inputs is needed here.
use super::*;
use crate::{
    interrupt::poll,
    semantic_plan::identity::NominalDeclKey,
    storage::bindings::Contract,
};
use std::sync::Mutex;

#[derive(Default, Serialize)]
pub(in crate::storage) struct Reads {
    names: BTreeSet<NameKey>,
    populations: BTreeSet<String>,
    bindings: BTreeSet<String>,
    catalogs: BTreeSet<(&'static [u8], Option<NominalDeclKey>)>,
}

impl Store {
    pub(in crate::storage) fn observe_read(&self, observe: impl FnOnce(&mut Reads)) {
        if let Access::Published { reads, .. } = &self.access {
            if let Some(record) = reads.borrow_mut().as_mut() {
                observe(record);
            }
        }
    }

    /// Nested hits must not skip the outer capture's reads.
    pub(crate) fn can_reuse_plan(&self) -> bool {
        matches!(&self.access, Access::Published { reads, .. } if reads.borrow().is_none())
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
    fn fingerprint(&self, store: &Store, index: &RevisionIndex) -> Result<[u8; 32]> {
        let mut digest = Sha256::new();
        let cell = |key: &NameKey| {
            index
                .names
                .get(key)
                .and_then(|row| row.as_ref())
                .map(|name| name.cell.0)
        };
        poll()?;
        digest.update(crate::canonical::key(&("sdk", index.sdk_types.identity()))?);
        for key in &self.names {
            poll()?;
            digest.update(crate::canonical::key(&("name", cell(key)))?);
            // A second claim can withdraw a publication without changing the
            // formula held at this exact key. Old choices no longer apply.
            if key.registered_publication() {
                if let Some(Some(holder)) = index.names.get(key) {
                    digest.update([u8::from(store.available_publication(key, holder)?)]);
                }
            }
        }
        let mut pending = self.bindings.clone();
        for (prefix, root) in &self.catalogs {
            poll()?;
            digest.update(crate::canonical::key(&("catalog", prefix, root))?);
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
                        pending.insert(binding.clone());
                    }
                }
                digest.update(crate::canonical::key(&("member", key, entry.cell.0))?);
            }
        }
        for population in &self.populations {
            for failed in [false, true] {
                poll()?;
                digest.update(crate::canonical::key(&("range", failed))?);
                for key in index.names.recoveries(&(population.clone(), failed)) {
                    poll()?;
                    let NameKey::Project(ProjectName::Binding(binding)) = key else {
                        unreachable!("only bindings have recovery selectors");
                    };
                    digest.update(crate::canonical::key(&("candidate", binding))?);
                    pending.insert(binding.clone());
                }
            }
        }

        // All tables in the recovery participate in the choice. Even an
        // unchosen table can change without changing the recovery root.
        // A binding's cell records its whole contract.
        let mut seen = BTreeSet::new();
        while let Some(binding) = pending.pop_first() {
            poll()?;
            if !seen.insert(binding.clone()) {
                continue;
            }
            let key = NameKey::Project(ProjectName::Binding(binding.clone()));
            let bound = cell(&key);
            digest.update(crate::canonical::key(&("binding", &binding, bound))?);
            for (slot, id) in index.names.binding_inputs(&binding) {
                poll()?;
                digest.update(crate::canonical::key(&("slot", slot, id.0))?);
            }
            if let Some(Contract::Recovery(recovery)) =
                bound.map(|id| store.contract(&CellId(id))).transpose()?.flatten()
            {
                poll()?;
                pending.extend(recovery.sources.into_values());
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
    pub(crate) fn capture<T, E: From<crate::CoreError>>(
        store: &Store,
        compile: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<(T, Option<Self>), E> {
        let Access::Published { token, reads } = &store.access else {
            return compile().map(|plan| (plan, None));
        };
        if reads.borrow().is_some() {
            return compile().map(|plan| (plan, None));
        }
        struct Recording<'a>(&'a RefCell<Option<Reads>>);
        impl Drop for Recording<'_> {
            fn drop(&mut self) {
                self.0.take();
            }
        }
        let _recording = Recording(reads);
        reads.replace(Some(Reads::default()));
        let plan = compile()?;
        let mut reads = reads.take().expect("recording plan reads");
        // Bound inputs are checked together by binding range. Keep exact
        // point reads that have no corresponding binding lookup.
        reads.names.retain(|key| match key {
            NameKey::Project(
                ProjectName::Binding(binding) | ProjectName::BindingInput { binding, .. },
            ) => !reads.bindings.contains(binding),
            _ => true,
        });
        let fingerprint = reads.fingerprint(store, &store.revision_index.borrow())?;
        let weight = std::mem::size_of::<Self>()
            + crate::canonical::key(&reads)?.len()
            + 2 * (reads.names.len() * std::mem::size_of::<NameKey>()
                + (reads.populations.len() + reads.bindings.len()) * std::mem::size_of::<String>());
        let weight = weight
            + 2 * reads.catalogs.len() * std::mem::size_of::<(&[u8], Option<NominalDeclKey>)>();
        Ok((
            plan,
            Some(Self {
                publication: Mutex::new(token.clone()),
                reads,
                fingerprint,
                weight,
            }),
        ))
    }

    pub(crate) fn valid(&self, store: &Store) -> Result<bool> {
        let Access::Published {
            token: publication,
            reads,
        } = &store.access
        else {
            return Ok(false);
        };
        if reads.borrow().is_some() {
            return Ok(false);
        }
        poll()?;
        if Arc::ptr_eq(&self.publication.lock().unwrap(), publication) {
            return Ok(true);
        }
        // Readers may race to remember different publications. Each is
        // validated against the original fingerprint, outside the lock.
        if self.reads.fingerprint(store, &store.revision_index.borrow())? != self.fingerprint {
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
    let store = Store::memory()?;
    let index = RevisionIndex::default();
    let empty = reads.fingerprint(&store, &index)?;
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
        reads.fingerprint(&store, &next)
    };
    assert_eq!(empty, with_request(Some(root("User")))?);
    let paid = with_request(Some(root("Paid")))?;
    assert_ne!(empty, paid);
    assert_ne!(paid, with_request(Some(root("Deal")))?);
    assert_ne!(empty, with_request(None)?);
    Ok(())
}

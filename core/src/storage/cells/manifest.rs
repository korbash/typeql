//! Mutable inputs read while constructing a physical plan. The caller keys
//! immutable roots and query options. A CellId already commits to its formula
//! and all immutable inputs, so no traversal of those inputs is needed here.
use super::*;
use crate::{
    interrupt::{check_plan_capacity, exhausted},
    storage::bindings::Contract,
};
use std::sync::Mutex;

#[derive(Default, Serialize)]
pub(in crate::storage) struct Reads {
    names: BTreeSet<NameKey>,
    populations: BTreeSet<String>,
    bindings: BTreeSet<String>,
}

impl Reads {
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

    // A cold plan must retain the full remaining allowance for printing.
    // Bound this optional pass by the same remaining capacity, and discard
    // partial work if it cannot fit. Never mask cancellation or a request
    // that has already exhausted its allowance.
    fn try_fingerprint(&self, index: &RevisionIndex) -> Result<Option<[u8; 32]>> {
        check_plan_capacity(1)?;
        match self.fingerprint(index) {
            Err(error) if exhausted(&error) => Ok(None),
            result => result.map(Some),
        }
    }

    // Hash self-delimiting values in index order. Keep the keys of the
    // queries, including empty ranges, but no snapshot or copied contracts.
    fn fingerprint(&self, index: &RevisionIndex) -> Result<[u8; 32]> {
        let mut work = 0usize;
        let mut visit = |cost| {
            work = work.saturating_add(cost);
            check_plan_capacity(work)
        };
        let mut digest = Sha256::new();
        let cell = |key: &NameKey| {
            index
                .names
                .get(key)
                .and_then(|row| row.as_ref())
                .map(|name| name.cell.0)
        };
        visit(1)?;
        digest.update(encode(&("sdk", index.sdk_types.identity()))?);
        for key in &self.names {
            visit(1)?;
            digest.update(encode(&("name", cell(key)))?);
        }
        let mut pending = self.bindings.iter().collect::<BTreeSet<_>>();
        for population in &self.populations {
            for failed in [false, true] {
                visit(1)?;
                digest.update(encode(&("range", failed))?);
                for key in index.names.recoveries(&(population.clone(), failed)) {
                    visit(1)?;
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
            visit(1)?;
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
                visit(1)?;
                digest.update(encode(&("slot", slot, id.0))?);
            }
            if let Some(row) = row {
                if let Contract::Recovery(recovery) = &row.binding.contract {
                    visit(recovery.sources.len())?;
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
    pub(crate) fn capture<T, E: From<crate::CoreError>>(
        store: &Store,
        compile: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<(T, Option<Self>), E> {
        let Some(publication) = &store.publication else {
            return compile().map(|plan| (plan, None));
        };
        if !store.read_only
            || store.name_draft.borrow().is_some()
            || store.plan_reads.borrow().is_some()
        {
            return compile().map(|plan| (plan, None));
        }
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
        let Some(fingerprint) = reads.try_fingerprint(&store.revision_index.borrow())? else {
            return Ok((plan, None));
        };
        let weight = std::mem::size_of::<Self>()
            + encode(&reads)?.len()
            + 2 * (reads.names.len() * std::mem::size_of::<NameKey>()
                + (reads.populations.len() + reads.bindings.len()) * std::mem::size_of::<String>());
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
        if !store.read_only || store.name_draft.borrow().is_some() {
            return Ok(false);
        }
        let Some(publication) = &store.publication else {
            return Ok(false);
        };
        check_plan_capacity(0)?;
        if Arc::ptr_eq(&self.publication.lock().unwrap(), publication) {
            return Ok(true);
        }
        // Readers may race to remember different publications. Each is
        // validated against the original fingerprint, outside the lock.
        if self.reads.try_fingerprint(&store.revision_index.borrow())? != Some(self.fingerprint) {
            return Ok(false);
        }
        *self.publication.lock().unwrap() = publication.clone();
        Ok(true)
    }

    pub(crate) fn weight(&self) -> usize {
        self.weight
    }
}

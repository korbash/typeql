//! Explicit preflight of a closed consumer snapshot. Use the actual applied
//! recipes, even if a new plan would choose different intermediates today.
use super::{address, migration, Fill, PublishedModel, Result, Tables};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{AccessScope, ReleaseRequest, ReleaseSnapshot, VERSION};

impl PublishedModel {
    /// Before inspection enumerate the managed tables. Afterwards repeat
    /// the same read and require the snapshot to match this saved build.
    pub fn refresh_release(
        &self,
        scope: AccessScope,
        snapshot: Option<&ReleaseSnapshot>,
    ) -> Result<ReleaseRequest> {
        self.with_reader(|store, _| {
            let tables = Tables::collect(store, None)?;
            let mut targets = BTreeMap::new();
            let mut ordinary = BTreeSet::new();
            let mut scans = BTreeMap::new();
            for table in tables.publications() {
                crate::interrupt::check()?;
                let a = &table.address;
                if scans.insert(address(a), a).is_some_and(|other| other != a) {
                    return Err("refresh: ambiguous physical table address".into());
                }
                if matches!(table.representation.fill, Fill::Unmanaged) {
                    ordinary.insert(a.clone());
                } else {
                    targets.insert(table.representation.name.clone(), a.clone());
                }
            }
            for a in targets.values() {
                ordinary.remove(a); // read-only aliases of the active writer
            }
            let request = ReleaseRequest {
                version: VERSION,
                compiler: crate::ENGINE_HASH.into(),
                build: store.saved_build()?,
                scope,
                targets,
                ordinary,
            };
            if let Some(snapshot) = snapshot {
                let publications = request.accept(snapshot)?;
                // Verify can advance the head without writing a new version.
                // Its readings must still describe the stored result.
                for head in &snapshot.heads {
                    let r = &head.receipt;
                    let original = publications[&r.publication];
                    if !migration::compatible_reads(&original.read_equations, &r.read_equations) {
                        return Err("refresh: head and publication read equations disagree".into());
                    }
                }
                for applied in publications.values() {
                    crate::interrupt::check()?;
                    if let Some((_, reason)) =
                        tables.check_publication(store, applied, &publications, "sqlite")?
                    {
                        return Err(reason.into());
                    }
                }
            } else {
                request.validate()?;
            }
            Ok(request)
        })
    }
}

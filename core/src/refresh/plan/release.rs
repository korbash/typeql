//! Explicit preflight of a closed consumer snapshot. Use the actual applied
//! recipes, even if a new plan would choose different intermediates today.
use super::{migration, Fill, PublishedModel, Result, Tables};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    AccessScope, ReleaseRequest, ReleaseSnapshot, SchemaProfile, VERSION,
};

impl PublishedModel {
    /// Before inspection enumerate the managed tables. Afterwards repeat
    /// the same read and require the snapshot to match this saved build.
    pub fn refresh_release(
        &self,
        scope: AccessScope,
        dialect: String,
        snapshot: Option<&ReleaseSnapshot>,
    ) -> Result<ReleaseRequest> {
        self.with_reader(|store| {
            let profile = SchemaProfile::try_from(dialect.as_str())?;
            let tables = Tables::collect(store, None, profile)?;
            let mut targets = BTreeMap::new();
            let mut ordinary = BTreeSet::new();
            for table in tables.publications() {
                crate::interrupt::check()?;
                let a = &table.address;
                if !matches!(table.representation.fill, Fill::Unmanaged) {
                    targets.insert(table.representation.name.clone(), a.clone());
                }
            }
            let mut conflicts = Vec::new();
            for alias in tables
                .publications()
                .filter(|t| matches!(t.representation.fill, Fill::Unmanaged))
            {
                if let Some(writer) = tables.physical_writer(&alias.address) {
                    // Any published column may be selected by future queries.
                    alias.checked_read_columns(store, writer, None, &dialect, &mut conflicts)?;
                } else {
                    ordinary.insert(alias.address.clone());
                }
            }
            if !conflicts.is_empty() {
                conflicts.sort();
                return Err(crate::CoreError::UnavailableReference(conflicts.join("\n")));
            }
            let request = ReleaseRequest {
                version: VERSION,
                dialect,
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
                for r in &snapshot.heads {
                    let original = publications[&r.publication];
                    if !migration::compatible_reads(&original.read_equations, &r.read_equations) {
                        return Err("refresh: head and publication read equations disagree".into());
                    }
                }
                for applied in publications.values() {
                    crate::interrupt::check()?;
                    if let Some((_, reason)) =
                        tables.check_publication(store, applied, &publications, &request.dialect)?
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

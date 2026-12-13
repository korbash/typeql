//! Explicit preflight of a closed consumer snapshot. Use the actual applied
//! recipes, even if a new plan would choose different intermediates today.
use super::{address, migration, Address, Fill, PublishedModel, Result, Store, Table, Tables};
use crate::{
    scalar::{Conversion, ScalarKind},
    storage::bindings::{declared_type, physical_columns},
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{AccessScope, ReleaseRequest, ReleaseSnapshot, VERSION};

fn sqlite_address(a: &Address) -> (String, String) {
    (
        a.database.to_ascii_lowercase(),
        a.table.to_ascii_lowercase(),
    )
}

/// Ordinary readers can be selected by a future query even when no applied
/// refresh used their equations. Only writer slots are readable, never
/// technical columns such as updated_at. Include NULL in the subtype proof.
fn check_alias(store: &Store, writer: &Table, alias: &Table) -> Result<()> {
    let columns = physical_columns(store, &writer.representation)?
        .into_iter()
        .map(|(name, cell)| (name.to_ascii_lowercase(), cell))
        .collect::<BTreeMap<_, _>>();
    let read = &alias.representation;
    for (name, cell) in physical_columns(store, read)? {
        crate::interrupt::check()?;
        if read.unused.contains(&name) {
            continue;
        }
        let Some(source) = columns.get(&name.to_ascii_lowercase()) else {
            return Err(format!(
                "refresh: read alias {} needs missing column {}.{name}",
                read.name,
                address(&writer.address)
            )
            .into());
        };
        let stored = declared_type(store, source)?;
        let required = declared_type(store, &cell)?;
        if !stored.subtype(&required)?
            || ScalarKind::logical(&stored)?.conversion(ScalarKind::logical(&required)?)
                != Conversion::Exact
        {
            return Err(format!(
                "refresh: incompatible column {}.{name} for read alias {}",
                address(&writer.address),
                read.name
            )
            .into());
        }
    }
    Ok(())
}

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
            let mut writers = BTreeMap::new();
            let mut ordinary = BTreeSet::new();
            let mut scans = BTreeMap::new();
            for table in tables.publications() {
                crate::interrupt::check()?;
                let a = &table.address;
                if scans.insert(address(a), a).is_some_and(|other| other != a) {
                    return Err("refresh: ambiguous physical table address".into());
                }
                if !matches!(table.representation.fill, Fill::Unmanaged) {
                    if writers.insert(sqlite_address(a), table).is_some() {
                        return Err("refresh: ambiguous SQLite writer address".into());
                    }
                    targets.insert(table.representation.name.clone(), a.clone());
                }
            }
            for alias in tables
                .publications()
                .filter(|t| matches!(t.representation.fill, Fill::Unmanaged))
            {
                if let Some(writer) = writers.get(&sqlite_address(&alias.address)) {
                    check_alias(store, writer, alias)?;
                } else {
                    ordinary.insert(alias.address.clone());
                }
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
                for r in &snapshot.heads {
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

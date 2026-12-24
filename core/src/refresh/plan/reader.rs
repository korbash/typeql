//! Match locally published implementations against one retained generation.
//! No release object enters the name graph or participates in type checking.
use super::{definition::digest, Fill, PublishedModel, Result, Table, Tables};
use crate::{
    read_model::{CompiledProjection, DisplayRequest},
    sql::planner::Planning,
    storage::{
        bindings::{self, Recovery, Representation},
        Store,
    },
    CoreError,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::{
    read_manifest::{ReadBinding, ReadManifest},
    refresh::{Address, SchemaProfile},
};

mod generations;

fn read_definition(
    population: &str,
    equations: &BTreeMap<String, String>,
    readers: &BTreeMap<String, String>,
    max_lag: Option<u64>,
) -> Result<String> {
    if readers.is_empty() {
        digest(&("read_v1", population, equations, max_lag))
    } else {
        digest(&(
            "read_with_aliases_v1",
            population,
            equations,
            readers,
            max_lag,
        ))
    }
}

impl Table {
    fn read_binding(&self, store: &Store) -> Result<ReadBinding> {
        let rep = &self.representation;
        let (key, inverse) = self.population_key(store, "missing read key")?;
        let history = if matches!(rep.fill, Fill::Changes(_)) {
            Some((&rep.fill, bindings::history::contract(store, rep)?))
        } else {
            None
        };
        // A cell includes resolved overloads and their inputs recursively.
        // Include membership even for a query projecting no physical columns.
        let population = digest(&(
            "read_population_v1",
            rep.domain.cell(store)?,
            rep.optional,
            key.population_rule(),
            super::definition::key_parts(&key),
            &key.premises,
            &key.fixed,
            inverse,
            history,
        ))?;
        let population = super::definition::document_population(rep, population)?;
        let mut columns = BTreeMap::new();
        for (name, cell) in bindings::physical_columns(store, rep)? {
            let (ty, nullable) = bindings::physical_result(cell, &mut store.fetch())?;
            columns.insert(
                name,
                (
                    bindings::declared_type(store, &cell)?.identity(),
                    ty.identity(),
                    nullable,
                ),
            );
        }
        let mut equations = BTreeMap::new();
        for eq in rep.equations(store)? {
            let carriers = eq
                .columns
                .iter()
                .map(|c| {
                    columns
                        .get(c)
                        .map(|t| (c, t))
                        .ok_or_else(|| CoreError::Invalid(format!("unresolved column {c}")))
                })
                .collect::<Result<Vec<_>>>()?;
            equations.insert(
                eq.label,
                digest(&(eq.target, eq.expression, eq.result.identity(), carriers))?,
            );
        }
        let definition = read_definition(&population, &equations, &BTreeMap::new(), rep.max_lag)?;
        Ok(ReadBinding {
            name: rep.name.clone(),
            address: self.address.clone(),
            physical: self.address.clone(),
            managed: !rep.fill.unmanaged(),
            population,
            definition,
            equations,
            readers: BTreeMap::new(),
            max_lag: rep.max_lag,
        })
    }
}

/// A narrower local projection may use a wider release table. An ordinary
/// declaration is never a separate authority over a managed physical address.
fn changed_equations(local: &ReadBinding, deployed: &ReadBinding) -> BTreeSet<String> {
    local
        .equations
        .iter()
        .filter(|(slot, eq)| deployed.equations.get(*slot) != Some(*eq))
        .map(|(slot, _)| slot.clone())
        .collect()
}

fn mismatch(
    local: &ReadBinding,
    deployed: &ReadBinding,
    max_lag: Option<u64>,
) -> Option<&'static str> {
    if !deployed.managed {
        return local.managed.then_some("no managed generation");
    }
    if local.population != deployed.population {
        if !changed_equations(local, deployed).is_empty() {
            return Some("population, key, predicate or history changed and a read equation no longer matches");
        }
        return Some("population, key, predicate or history changed");
    }
    if !bindings::meets_lag(deployed.max_lag, max_lag) {
        return Some("deployed max_lag not established");
    }
    None
}

impl PublishedModel {
    #[cfg(test)]
    pub(crate) fn population_fingerprints(&self, name: &str) -> Result<(String, String)> {
        self.with_reader(|store| {
            let tables = Tables::load(store, name)?;
            let table = tables.target(name)?;
            let read = table.read_binding(store)?;
            let scan = table.address.scan();
            let membership = tables.read_equations(store, &scan, None, "sqlite")?.remove(0);
            assert!(membership.columns.is_empty());
            Ok((read.population, membership.fingerprint))
        })
    }

    /// The issuer verifies the saved build and replaces logical addresses
    /// with retained physical ones before publishing this inventory.
    pub fn read_bindings(&self, profile: SchemaProfile) -> Result<(String, Vec<ReadBinding>)> {
        self.bindings_for(profile, None)
    }

    /// The local display plan and the issuer use the same definition,
    /// including every certified alias at a selected writer address.
    pub fn query_bindings(
        &self,
        reads: &[crate::read_model::RelationRead],
    ) -> Result<(String, Vec<ReadBinding>)> {
        let scans = reads.iter().map(|read| read.scan.as_str()).collect();
        self.bindings_for(SchemaProfile::Snowflake, Some(&scans))
    }

    fn bindings_for(
        &self,
        profile: SchemaProfile,
        scans: Option<&BTreeSet<&str>>,
    ) -> Result<(String, Vec<ReadBinding>)> {
        self.with_reader(|store| {
            if scans.is_some_and(BTreeSet::is_empty) {
                return Ok((store.saved_build()?, Vec::new()));
            }
            let tables = Tables::collect(store, None, profile)?;
            // A legacy stored formula has a serialized recipe, not a local
            // source DAG. Keep the complete inventory for those recipes.
            let scans = scans.filter(|used| !tables.publications().any(|t| {
                used.contains(t.address.scan().as_str())
                    && matches!(t.representation.fill, Fill::Refresh(_))
                    && t.representation.fill.view()
            }));
            let mut bindings = Vec::new();
            let mut readers = BTreeMap::<String, BTreeMap<String, String>>::new();
            for table in tables.publications() {
                crate::interrupt::check()?;
                if scans.is_some_and(|s| !s.contains(table.address.scan().as_str())) {
                    continue;
                }
                let local = table.read_binding(store)?;
                if !local.managed {
                    if let Some(writer) = tables.physical_writer(&local.address) {
                        let mut conflicts = Vec::new();
                        table.checked_read_columns(
                            store,
                            writer,
                            None,
                            profile.as_str(),
                            &mut conflicts,
                        )?;
                        if !conflicts.is_empty() {
                            return Err(CoreError::UnavailableReference(conflicts.join("\n")));
                        }
                        readers
                            .entry(writer.representation.name.clone())
                            .or_default()
                            .insert(local.name, local.definition);
                        continue;
                    }
                }
                bindings.push(local);
            }
            for binding in &mut bindings {
                if let Some(certified) = readers.remove(&binding.name) {
                    binding.definition = read_definition(
                        &binding.population,
                        &binding.equations,
                        &certified,
                        binding.max_lag,
                    )?;
                    binding.readers = certified;
                }
            }
            Ok((store.saved_build()?, bindings))
        })
    }

    pub fn compile_release(
        &self,
        request: DisplayRequest,
        manifest: &ReadManifest,
        predecessors: &[ReadManifest],
        database: &str,
    ) -> Result<CompiledProjection> {
        manifest.validate(
            &manifest.scope,
            manifest.profile,
            crate::ENGINE_HASH,
            database,
        )?;
        let generations = generations::Published::checked(manifest, predecessors, database)?;
        self.with_reader(|store| {
            let pin = ReadPin::resolve(store, manifest, &generations, database, request.max_lag)?;
            let result = crate::dimension_display::compile(
                store, &self.plans, request, Some(Planning::Release(&pin))
            );
            match result {
                Err(error) if !error.invalidates_command() && !pin.rejected.is_empty() => {
                    Err(CoreError::UnavailableReference(format!(
                        "{error}; release {} (commit {}): {}. Update the branch or publish compatible bindings",
                        manifest.release, manifest.commit, pin.rejected.join("; ")
                    )))
                }
                other => other,
            }
        })
    }
}

pub(crate) struct ReadPin {
    pub profile: SchemaProfile,
    allowed: BTreeMap<String, (Address, Address)>,
    unavailable: BTreeMap<String, BTreeSet<String>>,
    rejected: Vec<String>,
}

impl ReadPin {
    fn resolve(
        store: &Store,
        manifest: &ReadManifest,
        generations: &generations::Published<'_>,
        database: &str,
        max_lag: Option<u64>,
    ) -> Result<Self> {
        let profile = manifest.profile;
        let key = |address: &Address| profile.resolved_key(address, database);
        let deployed = manifest
            .bindings
            .iter()
            .map(|b| (key(&b.address), b))
            .collect::<BTreeMap<_, _>>();
        let mut pin = Self {
            profile,
            allowed: BTreeMap::new(),
            unavailable: BTreeMap::new(),
            rejected: Vec::new(),
        };
        let tables = Tables::collect(store, None, profile)?;
        for table in tables.publications() {
            crate::interrupt::check()?;
            let local = table.read_binding(store)?;
            let address = key(&local.address);
            // Only a declaration sealed into the opened release may use a
            // different population or carrier promise at a managed address.
            // No relocation, partial matching, or local alias by name alone.
            if let Some(&b) = deployed.get(&address) {
                if !local.managed
                    && b.managed
                    && b.readers.get(&local.name) == Some(&local.definition)
                    && bindings::meets_lag(b.max_lag, max_lag)
                    && b.definition
                        == read_definition(&b.population, &b.equations, &b.readers, b.max_lag)?
                {
                    pin.allowed
                        .insert(local.name, (local.address, b.physical.clone()));
                    continue;
                }
            }
            let (deployed, mut reason) = match deployed.get(&address) {
                Some(&b) => (Some(b), mismatch(&local, b, max_lag)),
                None => match generations.relocated(&local, &address) {
                    Some((b, issue)) => (Some(b), issue.or_else(|| mismatch(&local, b, max_lag))),
                    None => (None, Some("address absent from active manifest")),
                },
            };
            let mut partial = false;
            if let Some(b) = deployed.filter(|b| b.managed && reason.is_none()) {
                let changed = changed_equations(&local, b);
                if !changed.is_empty() {
                    reason = Some("read equation or carrier changed");
                    // For short equations the slot is exactly one physical
                    // column. Never drop a key premise, a row predicate or
                    // only part of a full expression under this rule.
                    let rep = &table.representation;
                    let key = store.row_key(&table.binding)?.ok_or("missing read key")?;
                    // The saved builder emits both row and slot cells even
                    // for the short form. Inspect the resolved left sides.
                    if rep.row_conditions().is_empty()
                        && key.parts.iter().all(|p| !changed.contains(&p.column))
                        && rep.equations(store)?.iter().all(|equation| {
                            equation.column.as_deref() == Some(equation.label.as_str())
                        })
                    {
                        pin.unavailable.insert(table.binding.clone(), changed);
                        partial = true;
                    }
                }
            }
            if let Some(reason) = reason {
                pin.rejected.push(format!(
                    "{} ({address}): {reason}, local {}, deployed {}",
                    local.name,
                    local.definition,
                    deployed.map_or("absent", |b| &b.definition)
                ));
            }
            if let Some(b) = deployed.filter(|_| reason.is_none() || partial) {
                pin.allowed
                    .insert(local.name, (local.address, b.physical.clone()));
            }
        }
        Ok(pin)
    }

    pub fn permits(&self, source: &Representation) -> bool {
        source.storage.table().is_none_or(|(db, table)| {
            self.allowed
                .get(&source.name)
                .is_some_and(|(address, _)| address.database == db && address.table == table)
        })
    }

    pub fn permits_column(&self, binding: &str, column: &str) -> bool {
        self.unavailable
            .get(binding)
            .is_none_or(|columns| !columns.contains(column))
    }

    /// Remove affected shortcuts before demand and cover selection.
    /// A partition must continue to prove every member independently.
    pub fn restrict(&self, record: &mut Recovery) -> bool {
        if self.unavailable.is_empty() {
            return true;
        }
        if record
            .parts
            .iter()
            .any(|part| self.unavailable.contains_key(&part.binding))
        {
            return false;
        }
        let mut removed_fields = BTreeSet::new();
        for read in &mut record.reads {
            if let Some(excluded) = self.unavailable.get(&read.binding) {
                read.fields.retain(|field| {
                    if field.columns.iter().any(|name| excluded.contains(name)) {
                        if let Some(cell) = &field.cell {
                            removed_fields.insert(cell.0.clone());
                        }
                        return false;
                    }
                    true
                });
            }
        }
        record.stored.retain(|slot| {
            // A promised measure is indexed under its logical field name.
            // Its recipe is the same cell that we just filtered by column.
            if slot.field.is_some() {
                return slot
                    .cell
                    .as_ref()
                    .is_some_and(|cell| !removed_fields.contains(&cell.0));
            }
            record
                .sources
                .get(&slot.table)
                .is_none_or(|binding| self.permits_column(binding, &slot.slot))
        });
        true
    }

    pub fn scan(&self, name: &str, db: &str, table: &str) -> Result<String> {
        match self.allowed.get(name) {
            Some((address, physical)) if address.database == db && address.table == table => {
                Ok(physical.scan())
            }
            _ => Err(CoreError::UnavailableReference(format!(
                "no pinned generation for {name} at {db}.{table}"
            ))),
        }
    }
}

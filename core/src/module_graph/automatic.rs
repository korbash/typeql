//! Discover recovery candidates after name substitution. The name index is
//! the catalogue, including during a draft. Only the affected root ranges are
//! read, and only the ordinary recovery declarations outlive this pass.
use super::bindings::{binding_key, recovery_formula, recovery_slots, table_key};
use super::derivation::PreparedRecovery;
use super::*;
use crate::{
    scope::FileScope,
    semantic_plan::{domains::Domain, identity::NominalDeclKey, values::Value},
    storage::{
        bindings::{columns, BindingCell, Contract, Recovery, RecoveryRole, Representation},
        CellInput, CellNameKey, CellUser, ProjectName, Store,
    },
};

type Root = Option<NominalDeclKey>;

/// Passed straight to publication and consumed in this saved wave.
pub(super) type PreparedGroups = BTreeMap<String, PreparedRecovery>;

pub(super) fn automatic_key(
    population: CellId,
    sources: &BTreeMap<String, String>,
) -> Result<String> {
    binding_key(&("automatic", population, sources))
}

struct Table {
    object: CellNameKey,
    binding: String,
    table: Representation,
    domain: Domain,
}

impl Table {
    fn applies(&self, domain: &Domain) -> Result<bool> {
        Ok(self.table.read_kind(domain, &self.domain)?.is_some())
    }
}

fn tables(store: &Store, roots: &[NominalDeclKey]) -> Result<Vec<Table>> {
    let mut tables = Vec::new();
    for (name, entry) in store.catalog_bindings(roots) {
        let CellNameKey::Project(ProjectName::Binding(binding)) = name else {
            continue;
        };
        // Invalid publications keep their own diagnostics and dependencies.
        if !store.physical_is_published(&binding)? {
            continue;
        }
        let Some(Contract::Representation(table)) =
            store.physical_binding(&binding)?.map(|row| row.contract)
        else {
            continue;
        };
        let Some(domain) = store.cell_dimension_domain(&table.domain.cell(store)?)? else {
            continue;
        };
        // An alias is not another physical table. Recover the exact object
        // key through its existing edge, never by parsing a dotted label.
        for user in store.cell_users(&entry.cell)? {
            let CellUser::Name {
                key: object @ CellNameKey::Object { .. },
                ..
            } = user
            else {
                continue;
            };
            let (namespace, name) = object.member().expect("table object");
            if table_key(&namespace.to_string(), name)? == binding
                && store
                    .cell_get_name(&object)?
                    .is_some_and(|current| current.cell == entry.cell)
            {
                tables.push(Table {
                    object,
                    binding,
                    table,
                    domain,
                });
                break;
            }
        }
    }
    tables.sort_by(|a, b| a.object.cmp(&b.object));
    Ok(tables)
}

fn subscription(root: &Root) -> Result<CellNameKey> {
    Ok(Recovery::source_name(&format!(
        "catalog:{}",
        binding_key(root)?
    )))
}

impl Graph {
    /// Record negative lookups too. A new alternative has no previous object
    /// Name capable of waking readers of the affected population.
    fn watch_catalog(&self, domain: &Domain) -> Result<Vec<NominalDeclKey>> {
        let roots = domain.nominal_roots().unwrap_or_default();
        let mut dependencies = self.catalog_dependencies.borrow_mut();
        if domain.upper().nominal_root().is_none() {
            dependencies.insert(subscription(&None)?);
        }
        for root in &roots {
            dependencies.insert(subscription(&Some(root.clone()))?);
            dependencies.insert(CellNameKey::base_key(root)?);
        }
        Ok(roots)
    }

    pub(super) fn take_catalog_dependencies(&self) -> Vec<CellNameKey> {
        std::mem::take(&mut *self.catalog_dependencies.borrow_mut())
            .into_iter()
            .collect()
    }

    pub(super) fn catalog_recoveries(
        &self,
        domain: &Domain,
    ) -> Result<Vec<(CellNameKey, CellName)>> {
        let roots = self.watch_catalog(domain)?;
        Ok(crate::context::current().store.catalog_requests(&roots))
    }

    pub(super) fn catalog_tables(&self, target: &CellId) -> Result<Vec<CellNameKey>> {
        let store = &crate::context::current().store;
        let Some(domain) = store.cell_dimension_domain(target)? else {
            return Ok(vec![]);
        };
        let mut objects = Vec::new();
        for table in tables(store, &self.watch_catalog(&domain)?)? {
            if table.applies(&domain)? {
                objects.push(table.object);
            }
        }
        Ok(objects)
    }

    pub(super) fn refresh_catalog(&mut self) -> Result<PreparedGroups> {
        let mut prepared = PreparedGroups::new();
        let store = &crate::context::current().store;
        let mut changed = store.take_catalog_changes();
        // Changing a selected property or a filter can change compatible
        // keys even if the table itself was not re-executed.
        for name in &self.affected_recoveries {
            let Some(entry) = store.cell_get_name(name)? else {
                continue;
            };
            let recovery = store.recovery_recipe(&entry.cell)?;
            if recovery.is_automatic() {
                let target = recovery.target.cell(store)?;
                let root = store
                    .cell_dimension_domain(&target)?
                    .and_then(|d| d.upper().nominal_root().cloned());
                changed
                    .entry(root)
                    .or_default()
                    .extend(recovery.sources.into_values());
            }
        }
        if changed.is_empty() {
            return Ok(prepared);
        }
        let roots = changed.keys().flatten().cloned().collect::<Vec<_>>();
        let mut obsolete = BTreeMap::new();
        let mut affected = BTreeSet::new();
        for (name, entry) in store.catalog_requests(&roots) {
            let recovery = store.recovery_recipe(&entry.cell)?;
            if !recovery.is_automatic() {
                continue;
            }
            let target = recovery.target.cell(store)?;
            let domain = store.cell_dimension_domain(&target)?;
            let root = domain
                .as_ref()
                .and_then(|d| d.upper().nominal_root().cloned());
            if let Some(keys) = changed.get(&root) {
                if recovery.sources.values().any(|key| keys.contains(key)) {
                    if let Some(domain) = domain {
                        affected.insert(domain.key()?);
                    }
                }
                obsolete.insert(name, recovery);
            }
        }
        let mut by_root = BTreeMap::<Root, Vec<Table>>::new();
        for table in tables(store, &roots)? {
            let root = table.domain.upper().nominal_root().cloned();
            if changed.contains_key(&root) {
                by_root.entry(root).or_default().push(table);
            }
        }
        for (root, changed_tables) in changed {
            crate::interrupt::check()?;
            for user in store.name_users(&subscription(&root)?)? {
                if let CellUser::Cell(id) = user {
                    if let Some(CellFormula {
                        operation: Operation::ImplementationRecovery { binding, recovery },
                        ..
                    }) = store.formula(&id)?
                    {
                        self.affected_recoveries.insert(recovery.name(&binding));
                    }
                }
            }
            let Some(tables) = by_root.get(&root) else {
                continue;
            };
            let mut targets = BTreeMap::new();
            for table in tables {
                if table.table.optional {
                    continue;
                }
                // A filter enumerates its own set. Its parent can also be
                // enumerated when the available parts prove a partition.
                let mut target = table.table.domain.cell(store)?;
                while let Some(domain) = store.cell_dimension_domain(&target)? {
                    targets.entry(domain.key()?).or_insert((target, domain));
                    let Some((parent, _)) = super::derivation::filter_of(store, &target)? else {
                        break;
                    };
                    target = parent;
                }
            }
            // A root bucket can also contain unrelated filters or images.
            // Recompute only former groups of the changed tables and targets
            // that can now use one of their new publications.
            let additions = tables
                .iter()
                .filter(|table| changed_tables.contains(&table.binding))
                .collect::<Vec<_>>();
            for (population, (target, domain)) in targets {
                if !affected.contains(&population) {
                    for table in &additions {
                        if table.applies(&domain)? {
                            affected.insert(population);
                            break;
                        }
                    }
                }
                if affected.contains(&population) {
                    self.automatic_target(
                        population,
                        target,
                        &domain,
                        tables,
                        &mut obsolete,
                        &mut prepared,
                    )?;
                }
            }
        }
        for (name, previous) in obsolete {
            if let Some(domain) = store.cell_dimension_domain(&previous.target.cell(store)?)? {
                if !affected.contains(&domain.key()?) {
                    continue;
                }
            }
            let CellNameKey::Project(ProjectName::Recovery { binding, .. }) = &name else {
                unreachable!("only recovery declarations are indexed")
            };
            store.cell_delete_name(&CellNameKey::Project(ProjectName::Binding(binding.clone())))?;
            for slot in recovery_slots(&previous, binding) {
                store.cell_delete_name(&slot.0)?;
            }
            store.cell_delete_name(&name)?;
            self.affected_recoveries.remove(&name);
        }
        Ok(prepared)
    }

    fn automatic_target(
        &mut self,
        population: CellId,
        target: CellId,
        domain: &Domain,
        tables: &[Table],
        obsolete: &mut BTreeMap<CellNameKey, Recovery>,
        prepared: &mut PreparedGroups,
    ) -> Result<()> {
        let store = &crate::context::current().store;
        let mut scope = FileScope::default();
        let mut candidates = BTreeMap::new();
        let mut equations = Vec::new();
        for table in tables {
            if table.applies(domain)? {
                candidates.insert(table.table.name.clone(), table.binding.clone());
                equations.extend(
                    columns(store, &table.table.selection.cell(store)?)?
                        .into_iter()
                        .map(|(_, id)| id),
                );
                scope
                    .imports
                    .extend(table.table.scope.imports.iter().cloned());
            }
        }
        scope.canonicalize();
        let visible = automatic_selection(target, domain, &scope, equations)?;
        let groups = match self.automatic_groups(&target, &visible, &candidates) {
            Ok(groups) => groups,
            Err(error) if error.invalidates_command() => return Err(error),
            Err(_) => return Ok(()),
        };
        for (sources, proof) in groups {
            let key = automatic_key(population, &sources)?;
            if let Some(proof) = proof {
                prepared.insert(key.clone(), proof);
            }
            let objects = tables
                .iter()
                .filter(|table| sources.contains_key(&table.table.name))
                .map(|table| table.object.clone())
                .collect();
            let declaration = Recovery {
                role: RecoveryRole::Automatic,
                target: BindingCell::named(&key, "target"),
                target_selection: BindingCell::named(&key, "target_selection"),
                target_view: scope.clone(),
                identity: String::new(),
                fact_value: vec![],
                reads: vec![],
                sources,
                tables: objects,
                lookups: vec![],
                parts: vec![],
                discriminator: None,
                stored: vec![],
            };
            let name = declaration.name(&key);
            self.affected_recoveries.insert(name.clone());
            let visibility = BindingCell::named(&key, "visible");
            if let Some(previous) = obsolete.remove(&name) {
                if previous.target.cell(store)? == target
                    && visibility.cell(store)? == visible
                    && previous.target_view == scope
                    && previous.tables == declaration.tables
                {
                    continue;
                }
                for slot in recovery_slots(&previous, &key) {
                    store.cell_delete_name(&slot.0)?;
                }
            }
            // Ownership belongs to the group, independent of which module
            // published first or which of its members is withdrawn next.
            let origin = NameOwner::from_module(format!("@automatic/{key}"));
            let slots = vec![
                (declaration.target.clone(), target),
                (declaration.target_selection.clone(), visible),
                (visibility, visible),
            ];
            let (operation, inputs) = recovery_formula(store, &key, declaration, slots, &origin)?;
            store.cell_put_name(
                &name,
                &CellName {
                    source: None,
                    cell: complete(CellFormula { operation, inputs })?,
                    metadata: NameMetadata::new(origin, NameProvenance::RecoveryDeclaration(None)),
                },
            )?;
        }
        Ok(())
    }
}

fn automatic_selection(
    target: CellId,
    domain: &Domain,
    scope: &FileScope,
    mut equations: Vec<CellId>,
) -> Result<CellId> {
    let scope = complete(CellFormula {
        operation: Operation::Scope(scope.clone()),
        inputs: vec![],
    })?;
    let access = cell_operation::AccessScope {
        key: CellNameKey::QualifiedScope,
        // Preserve prepared fields of a local image as in an unqualified read.
        qualified: false,
    };
    let decision = select_declaration(&CellFormula {
        operation: Operation::Interface(cell_operation::Interface::new(access)),
        inputs: vec![CellInput::Cell(target), CellInput::Cell(scope)],
    })?;
    let interface = complete(decision.formula)?;
    let store = &crate::context::current().store;
    let Value::Composition { members, .. } = store.require_result(&interface)?.value else {
        return Ok(interface);
    };
    // A qualified metric in an equation need not be imported by any
    // publishing file. Recover its exact declared field without granting
    // that namespace visibility or changing any logical lookup.
    let mut names = super::bindings::view_name_counts(&members);
    // Only a unique member is already usable. Its exact cell needs no
    // further coverage proof, but its formula may use other hidden fields.
    let visible = members
        .iter()
        .filter(|(name, _)| names[name] == 1)
        .map(|(_, id)| *id)
        .collect::<BTreeSet<_>>();
    use crate::semantic_plan::identity::metric_label;
    let mut fields = BTreeMap::new();
    let mut fetch = store.fetch();
    let mut seen = BTreeSet::new();
    while let Some(id) = equations.pop() {
        if !seen.insert(id) {
            continue;
        }
        let cell = store.require_cell(&id)?;
        if !matches!(cell.result.value, Value::Metric(_)) {
            continue;
        }
        if let Operation::SourceField { key, .. } = &cell.formula.operation {
            if visible.contains(&id) {
                continue;
            }
            if let Some(receiver) = Domain::metric_cell(&id, &mut fetch)? {
                if receiver.covers(domain)? {
                    fields.insert(
                        id,
                        (metric_label(&key.name).to_owned(), Some(key.namespace.clone())),
                    );
                }
            }
            continue;
        }
        equations.extend(cell.formula.inputs.iter().filter_map(|input| match input {
            CellInput::Cell(cell) => Some(*cell),
            CellInput::Name(_) => None,
        }));

        // Published images no longer carry their prepared descriptor.
        // Keep the exact cell selected by a direct read of a projection
        // or measure. A guarded read or a relation cannot be unwrapped.
        let Operation::Member(member) = &cell.formula.operation else {
            continue;
        };
        let (Some(name), Some(selected)) = (
            &member.name,
            crate::semantic_plan::application::direct_set_metric(&cell.result.value, &mut fetch)?,
        ) else {
            continue;
        };
        if visible.contains(&selected) {
            continue;
        }
        let Some(receiver) = Domain::metric_cell(&selected, &mut fetch)? else {
            continue;
        };
        if receiver.covers(domain)? {
            fields
                .entry(selected)
                .or_insert_with(|| (metric_label(name).to_owned(), None));
        }
    }
    if fields.is_empty() {
        return Ok(interface);
    }
    let mut selected = members;
    for (id, (name, namespace)) in fields {
        let name = if !names.contains_key(&name) {
            name
        } else if let Some(namespace) = namespace {
            format!("{namespace}.{name}@{id}")
        } else {
            format!("(metric:{id})")
        };
        names.insert(name.clone(), 1);
        selected.push((name, id));
    }
    let (names, mut inputs): (_, Vec<_>) = selected
        .into_iter()
        .map(|(name, id)| (name, CellInput::Cell(id)))
        .unzip();
    // Keep the ordinary interface as a constraint so later changes to its
    // Name ranges still invalidate the physical view.
    inputs.push(CellInput::Cell(interface));
    complete(CellFormula {
        operation: Operation::Composition(names),
        inputs,
    })
}

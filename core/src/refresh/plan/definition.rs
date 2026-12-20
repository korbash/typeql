//! Resolve a publication once in the reader's saved revision. The column type
//! comes from the physical declaration, the expression from the right-hand
//! side of the equation. They need not be the same cell.
use super::{address, Fill, Result};
use crate::{
    model::{Column, PhysicalType},
    refresh::RefreshMode,
    scalar::Conversion,
    semantic_plan::{
        domains::Domain,
        identity::BuiltinKind,
        source, subject,
        values::{self, StaticType},
        Type,
    },
    storage::{
        bindings::{self, fact, row_key, BindingKind, Contract, Representation},
        cell_operation::Operation,
        CellId, Store,
    },
    CoreError,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    Address, Definition, KeyProof, Mode, ReadEquation, RefreshSemantics, SchemaProfile, SingleRow,
    Slot,
};

pub(super) struct Table {
    pub(super) binding: String,
    pub representation: Representation,
    pub address: Address,
}

pub(super) struct Target {
    pub definition: Definition,
    pub reader_check: Option<typeql_protocol::refresh::Job>,
    pub root: CellId,
    pub columns: Vec<Column>,
    pub expressions: Vec<(String, CellId, PhysicalType)>,
}

pub(super) struct Tables {
    tables: BTreeMap<String, Table>,
    profile: SchemaProfile,
    /// Map only writers. Read-only publications keep their individual
    /// binding names, even if they are aliases of the same physical scan.
    writers: BTreeMap<String, String>,
    readers: BTreeMap<String, Vec<String>>,
    pub(super) potential_aliases: Vec<(Address, Address)>,
}

impl Tables {
    /// Resolve only the catalog publications actually used by this plan
    /// or by the supplied applied upstream. A removed binding cannot prove
    /// the validity of an already materialized intermediate.
    pub(super) fn catalogs<'a>(
        store: &Store,
        names: impl IntoIterator<Item = &'a String>,
    ) -> Result<BTreeMap<String, String>> {
        let mut catalogs = BTreeMap::new();
        for binding in names {
            crate::interrupt::check()?;
            let rep = match store
                .checked_physical_binding(binding)?
                .map(|record| record.contract)
            {
                Some(Contract::Representation(rep)) if rep.storage.table().is_none() => rep,
                _ => {
                    return Err(CoreError::UnavailableReference(format!(
                        "unavailable catalog binding {binding}"
                    )))
                }
            };
            catalogs.insert(binding.clone(), input_fingerprint(store, &rep)?);
        }
        Ok(catalogs)
    }

    #[cfg(test)]
    pub fn load(store: &Store, target: &str) -> Result<Self> {
        Self::load_for(store, target, "sqlite")
    }

    pub fn load_for(store: &Store, target: &str, dialect: &str) -> Result<Self> {
        Self::collect(store, Some(target), SchemaProfile::try_from(dialect)?)
    }

    /// A release covers the entire inventory. Never discard an invalid
    /// publication merely because it was not needed for a particular plan.
    pub(super) fn collect(
        store: &Store,
        target: Option<&str>,
        profile: SchemaProfile,
    ) -> Result<Self> {
        let mut tables = BTreeMap::new();
        for (binding, row, cause) in store.bindings_with_causes(BindingKind::Table)? {
            let Contract::Representation(representation) = row.contract else {
                continue;
            };
            if let Some(error) = cause {
                if target.is_none_or(|name| representation.name == name)
                    || error.invalidates_command()
                {
                    return Err(error);
                }
                continue;
            }
            let Some((database, table)) = representation.storage.table() else {
                continue;
            };
            let address = Address {
                database: database.into(),
                table: table.into(),
            };
            let previous = tables.insert(
                representation.name.clone(),
                Table {
                    binding,
                    representation,
                    address,
                },
            );
            if target.is_none() && previous.is_some() {
                return Err("refresh: ambiguous table publication name".into());
            }
        }
        // First-acceptance metadata belongs to the history writer, even
        // when a second declaration only wants to read it as an ordinary
        // table. Include raw sources in the same address check.
        let mut histories = Vec::new();
        let mut scans = Vec::new();
        let mut writers = BTreeMap::new();
        let mut readers = BTreeMap::<String, Vec<String>>::new();
        for (name, table) in &tables {
            scans.push(&table.address);
            if let Fill::Changes(changes) = &table.representation.fill {
                scans.push(&changes.input);
                if bindings::history::contract(store, &table.representation)?.is_some() {
                    histories.push(&table.address);
                }
            }
            if table.representation.fill.unmanaged() {
                readers
                    .entry(profile.key(&table.address))
                    .or_default()
                    .push(name.clone());
                continue;
            }
            let key = profile.key(&table.address);
            if let Some(other) = writers.insert(key.clone(), name.clone()) {
                return Err(format!(
                    "refresh: ambiguous physical writer address {key} ({other}, {name})"
                )
                .into());
            }
        }
        let potential_aliases = profile.publication_aliases(
            writers.values().map(|name| &tables[name].address),
            &histories,
            &scans,
        )?;
        Ok(Self {
            potential_aliases,
            tables,
            writers,
            readers,
            profile,
        })
    }

    pub(super) fn publications(&self) -> impl Iterator<Item = &Table> {
        self.tables.values()
    }

    pub fn target(&self, name: &str) -> Result<&Table> {
        self.tables.get(name).ok_or_else(|| {
            CoreError::UnavailableReference(format!("refresh: unknown published table {name}"))
        })
    }

    // A logical alias must never hide the writer or let the query use an
    // unmanaged shortcut through the target's physical address.
    pub fn writer(&self, scan: &str) -> Result<&Table> {
        if let Some(owner) = self.writers.get(&self.profile.scan_key(scan)) {
            let table = self.target(owner)?;
            if table.address.scan() != scan {
                // Slots and pins in v1 are recorded under exact spellings.
                // A case variant cannot establish a second, ordinary input.
                return Err(CoreError::UnavailableReference(format!(
                    "refresh: ordinary read {scan} aliases a SQLite writer"
                )));
            }
            return Ok(table);
        }
        self.publications()
            .find(|table| table.address.scan() == scan)
            .ok_or_else(|| CoreError::UnavailableReference(format!("unknown physical read {scan}")))
    }

    pub fn derived(&self) -> impl Iterator<Item = &Table> {
        self.publications()
            .filter(|table| matches!(table.representation.fill, Fill::Refresh(_)))
    }

    pub(super) fn physical_writer(&self, alias: &Address) -> Option<&Table> {
        self.writers
            .get(&self.profile.key(alias))
            .and_then(|owner| self.tables.get(owner))
    }

    pub(super) fn reader_contracts<'a>(
        &'a self,
        store: &Store,
        writer: &Table,
    ) -> Result<Vec<crate::sql::refresh_integrity::ReaderContract<'a>>> {
        use crate::sql::refresh_integrity::ReaderContract;
        let mut contracts = Vec::new();
        let mut columns = BTreeMap::new();
        for name in self
            .readers
            .get(&self.profile.key(&writer.address))
            .into_iter()
            .flatten()
        {
            let alias = &self.tables[name];
            crate::interrupt::check()?;
            if columns.is_empty() {
                for (name, cell) in bindings::physical_columns(store, &writer.representation)? {
                    columns.insert(
                        self.profile.identifier(&name),
                        (name, bindings::declared_type(store, &cell)?),
                    );
                }
            }
            let table =
                crate::data_tests::TestRelation::new(store, &alias.binding, &alias.representation)?;
            let mut names = BTreeMap::new();
            let mut narrower = BTreeSet::new();
            for (name, required) in &table.columns {
                if alias.representation.unused.contains(name) {
                    continue;
                }
                // A missing or incompatible column blocks its own reads
                // and preflight. It cannot stop unrelated writer jobs.
                let Some((physical, stored)) = columns.get(&self.profile.identifier(name)) else {
                    continue;
                };
                if !fits_carrier(stored, required)? {
                    continue;
                }
                names.insert(name.clone(), physical.clone());
                // Equal logical tuples need not read the same JSON paths.
                // A differing physical layout requires the original row check.
                let remapped = required.has_product_type()
                    && table.documents.get(name).and_then(|f| f.keys())
                        != writer
                            .representation
                            .document_storage(store, physical)?
                            .as_ref()
                            .and_then(|f| f.keys());
                if remapped || !stored.subtype(required)? {
                    narrower.insert(name.clone());
                }
            }
            let conditions = crate::sql::fact_predicate::checks(store, &table)?;
            if !narrower.is_empty() || !conditions.is_empty() {
                contracts.push(ReaderContract {
                    table,
                    names,
                    narrower,
                    conditions,
                });
            }
        }
        Ok(contracts)
    }

    /// One physical scan can combine several publications. A change to a
    /// read-only alias is significant even if the writer never changed.
    pub fn read_equations(
        &self,
        store: &Store,
        scan: &str,
        demand: Option<&BTreeSet<String>>,
        dialect: &str,
    ) -> Result<Vec<ReadEquation>> {
        let writer = self.writer(scan)?;
        let mut result = Vec::new();
        for table in self.tables.values().filter(|t| address(&t.address) == scan) {
            table.record_equations(store, writer, demand, dialect, &mut result)?;
        }
        Ok(result)
    }
}

pub(super) fn digest(value: &impl serde::Serialize) -> Result<String> {
    crate::contract_fingerprint::refresh_v1(value)
}

fn managed_read(
    address: &Address,
    population: &str,
    slot: &Slot,
    used: bool,
) -> Result<ReadEquation> {
    Ok(ReadEquation {
        address: address.clone(),
        used,
        fingerprint: digest(&(
            "managed",
            population,
            &slot.formula,
            &slot.ty,
            slot.nullable,
        ))?,
        formula: slot.formula.clone(),
        columns: vec![slot.name.clone()],
    })
}

/// A filter removes facts without changing their declared ID. Prove this
/// separately from the population-sensitive slot formula kept in receipts.
/// A physical uniqueness promise on each subset would not be sufficient
/// to compare the union of two populations.
fn direct_key_proof(
    store: &Store,
    root: CellId,
    key: &row_key::RowKey,
    slots: &[Slot],
) -> Result<Option<KeyProof>> {
    let [part] = key.parts.as_slice() else {
        return Ok(None);
    };
    if key.fixed.is_some() || !part.role.is_empty() {
        return Ok(None);
    }
    let slot = slots
        .iter()
        .find(|s| s.name == part.column)
        .ok_or("missing key slot")?;
    if slot.nullable {
        return Ok(None);
    }
    let mut fetch = store.fetch();
    let Some(field) = fact::direct_field(part.metric, &mut fetch)? else {
        return Ok(None);
    };
    let declaration = store.require_cell(&field)?;
    let Operation::SourceField { key: property, .. } = &declaration.formula.operation else {
        unreachable!()
    };
    let StaticType::Metric(dtype) = &declaration.result.r#type else {
        return Err("invalid key declaration".into());
    };
    if !part.dtype.subtype(&dtype.result)?
        || declaration.formula.source_when().is_some()
        || store.invertibility(&field)?.is_none()
    {
        return Ok(None);
    }
    // Keep a selected formula alias, path or application on another fact
    // opaque even when its normalized term happens to be the same leaf.
    if part.metric != field {
        let read = store.require_cell(&part.metric)?;
        let Operation::Member(member) = &read.formula.operation else {
            return Ok(None);
        };
        if member.name.as_ref() != Some(&property.name)
            || !member.path.as_ref().is_some_and(Vec::is_empty)
            || !subject::member_inputs(&read.formula, &mut fetch)?
                .is_some_and(|(_, selected)| selected == field)
        {
            return Ok(None);
        }
    }
    let owner = Domain::metric_cell(&field, &mut fetch)?.ok_or("missing key declaration domain")?;
    let domain = Domain::dimension_cell(&root, &mut fetch)?.ok_or("missing table domain")?;
    if !domain.population().filters_from(owner.population())? || !owner.covers(&domain)? {
        return Ok(None);
    }
    Ok(Some(KeyProof {
        identity: digest(&(
            "direct key",
            owner.key()?,
            field,
            key.rule.name(),
            &part.role,
            &part.role_name,
            dtype.result.identity(),
        ))?,
        formula: slot.formula.clone(),
    }))
}

struct Physical {
    dtype: Type,
    column: Column,
    ty: PhysicalType,
}

impl Physical {
    fn slot(&self, formula: String) -> Slot {
        Slot {
            name: self.column.name.clone(),
            ty: self.ty.slot_type().into(),
            nullable: self.column.nullable,
            formula,
        }
    }
}

// A document role can select rows even when no document column is returned.
pub(super) fn document_population(rep: &Representation, population: String) -> Result<String> {
    match &rep.storage {
        bindings::Storage::Table(table) if !table.json.is_empty() => {
            digest(&("document storage v1", &population, &table.json))
        }
        _ => Ok(population),
    }
}

// The manifest and the refresh receipt describe the same key and row
// predicate, but use distinct, versioned tuple layouts. Keep the encoders
// separate so neither changes the other's field order or optional fields.
impl Table {
    pub(super) fn population_key(
        &self,
        store: &Store,
        missing: &'static str,
    ) -> Result<(row_key::RowKey, Vec<CellId>)> {
        let key = store.row_key(&self.binding)?.ok_or(missing)?;
        Ok((key, row_inverse(store, &self.representation)?))
    }
}

pub(super) fn key_parts(key: &row_key::RowKey) -> impl serde::Serialize + '_ {
    key.parts
        .iter()
        .map(|p| {
            (
                &p.column,
                p.metric,
                &p.role,
                &p.role_name,
                p.dtype.identity(),
            )
        })
        .collect::<Vec<_>>()
}

fn row_inverse(store: &Store, rep: &Representation) -> Result<Vec<CellId>> {
    rep.row_inverse.iter().map(|c| c.cell(store)).collect()
}

fn input_fingerprint(store: &Store, rep: &Representation) -> Result<String> {
    digest(&(
        rep.domain.cell(store)?,
        rep.selection.cell(store)?,
        rep.row.as_ref().map(|c| c.cell(store)).transpose()?,
        rep.slots.as_ref().map(|c| c.cell(store)).transpose()?,
        row_inverse(store, rep)?,
        &rep.storage,
        rep.optional,
        &rep.fill,
        rep.max_lag,
    ))
}

fn fits_carrier(stored: &Type, required: &Type) -> Result<bool> {
    let from = PhysicalType::logical(stored)?;
    let to = PhysicalType::logical(required)?;
    // A fixed product binding declares the existing document codec.
    // Text stays text in storage, receipts and hashes. The reader must
    // still prove the full product contract on the original selected rows.
    if from == PhysicalType::Text && to == PhysicalType::Variant && required.has_product_type() {
        return match crate::scalar::validate_document_layout(required) {
            Ok(()) => Ok(true),
            Err(cause) if cause.invalidates_data_test() => Err(cause),
            Err(_) => Ok(false),
        };
    }
    Ok(from == to || (from.conversion(to) == Conversion::Exact && stored.subtype(required)?))
}

impl Table {
    pub(super) fn resolve_for(
        &self,
        store: &Store,
        dialect: &str,
        tables: &Tables,
    ) -> Result<Target> {
        let (target, layout) = self.proposal_for(store, dialect, tables)?;
        layout?;
        Ok(target)
    }

    /// Preview can report an unsupported layout on the affected target.
    /// All executable paths require a fully resolved, checked definition.
    pub(super) fn proposal_for(
        &self,
        store: &Store,
        dialect: &str,
        tables: &Tables,
    ) -> Result<(Target, Result<()>)> {
        use crate::sql::refresh_write::Dialect;

        let (mut target, layout) = self.proposal(store)?;
        if layout.is_err() {
            return Ok((target, layout));
        }
        let definition = &mut target.definition;
        if definition.mode == Mode::Ingest
            && dialect == Dialect::Sqlite.as_str()
            && definition.slots.iter().any(Slot::has_numeric_classes)
        {
            definition.refresh_semantics = Some(RefreshSemantics::V2);
        }
        let readers = tables.reader_contracts(store, self)?;
        if !readers.is_empty() {
            // A previous publication certifies only the predicates checked
            // by that writer. Never lend its evidence to a new reader.
            let contracts = readers
                .iter()
                .map(|r| input_fingerprint(store, r.table.representation))
                .collect::<Result<Vec<_>>>()?;
            definition.contract =
                digest(&("reader contracts v1", &definition.contract, contracts))?;
            target.reader_check = crate::sql::refresh_integrity::readers(
                store, &readers, definition, dialect, false,
            )?;
        }
        Ok((target, layout))
    }

    /// Only writer slots can be read through an ordinary alias. Technical
    /// columns such as updated_at have no before image or logical delta.
    /// Check just the projected columns, or every column on a release.
    pub(super) fn checked_read_columns(
        &self,
        store: &Store,
        writer: &Table,
        demand: Option<&BTreeSet<String>>,
        dialect: &str,
        conflicts: &mut Vec<String>,
    ) -> Result<BTreeMap<String, CellId>> {
        let read = &self.representation;
        let physical = bindings::physical_columns(store, read)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        if matches!(writer.representation.fill, Fill::Unmanaged) {
            return Ok(physical);
        }
        let profile = SchemaProfile::try_from(dialect)?;
        let identifier = |name: &str| profile.identifier(name);
        let columns = bindings::physical_columns(store, &writer.representation)?
            .into_iter()
            .map(|(name, cell)| (identifier(&name), cell))
            .collect::<BTreeMap<_, _>>();
        for (name, cell) in &physical {
            crate::interrupt::check()?;
            if read.unused.contains(name) || demand.is_some_and(|names| !names.contains(name)) {
                continue;
            }
            let required = bindings::declared_type(store, cell)?;
            let Some(source) = columns.get(&identifier(name)) else {
                conflicts.push(format!(
                    "refresh: read alias {} needs missing column {}.{name} from writer {} (expected {})",
                    read.name,
                    address(&writer.address),
                    writer.representation.name,
                    required.qualified()?
                ));
                continue;
            };
            let stored = bindings::declared_type(store, source)?;
            if required.has_product_type() {
                read.document_storage(store, name)?;
            }
            // Use the same physical compatibility rule as reader_contracts.
            if !fits_carrier(&stored, &required)? {
                conflicts.push(format!(
                    "refresh: incompatible column {}.{name} for read alias {} (expected {}, writer {} provides {})",
                    address(&writer.address),
                    read.name,
                    required.qualified()?,
                    writer.representation.name,
                    stored.qualified()?
                ));
            }
        }
        Ok(physical)
    }

    fn record_equations(
        &self,
        store: &Store,
        writer: &Table,
        demand: Option<&BTreeSet<String>>,
        dialect: &str,
        result: &mut Vec<ReadEquation>,
    ) -> Result<()> {
        crate::interrupt::check()?;
        let scan = &writer.address;
        let rep = &self.representation;
        let (key, inverse) = self.population_key(store, "missing input row key")?;
        // Even COUNT(*) depends on enumeration, recovered identity and the
        // row predicate. Neither the observation count nor the SQL text is
        // evidence for unchanged membership.
        let population = digest(&(
            "population",
            &rep.name,
            rep.domain.cell(store)?,
            rep.optional,
            key.population_rule(),
            key_parts(&key),
            &key.premises,
            inverse,
        ))?;
        // Earlier readers treated a reduced tuple as a scalar and could
        // silently drop a row whose one stored component was NULL.
        let population = match &key.fixed {
            Some(fixed) => digest(&(&population, fixed))?,
            None => population,
        };
        let population = document_population(rep, population)?;
        result.push(ReadEquation {
            address: scan.clone(),
            formula: digest(&("membership", &rep.name))?,
            columns: vec![],
            fingerprint: population.clone(),
            used: true,
        });
        let used = |column: &String| {
            demand.is_none_or(|names| names.contains(column))
                || key.parts.iter().any(|part| part.column == *column)
        };
        if !matches!(rep.fill, Fill::Unmanaged) {
            // Managed slots are direct, typed and validated at publication.
            // Two columns holding the exact same formula can share the old
            // image. Keep the column names separate from that proof.
            for slot in &self.resolve(store)?.definition.slots {
                result.push(managed_read(scan, &population, slot, used(&slot.name))?);
            }
        } else {
            // A trusted equation over an ordinary table may be non-invertible.
            // Record both sides plus the typed column declarations. In
            // particular, swapping A and B changes the interpretation even
            // when the consumer sees the very same physical snapshot.
            let mut conflicts = Vec::new();
            let physical =
                self.checked_read_columns(store, writer, demand, dialect, &mut conflicts)?;
            if !conflicts.is_empty() {
                return Err(CoreError::UnavailableReference(conflicts.join("\n")));
            }
            for eq in rep.equations(store)? {
                let columns = eq.columns.into_iter().collect::<Vec<_>>();
                let carriers = columns
                    .iter()
                    .map(|name| physical.get(name))
                    .collect::<Vec<_>>();
                result.push(ReadEquation {
                    address: scan.clone(),
                    used: columns.is_empty() || columns.iter().any(used),
                    formula: eq.target.to_string(),
                    fingerprint: digest(&(
                        "ordinary",
                        &population,
                        eq.target,
                        eq.expression,
                        eq.result.identity(),
                        &columns,
                        carriers,
                    ))?,
                    columns,
                });
            }
        }
        Ok(())
    }

    /// Seal the static proposal against a change to any input equation,
    /// including custom left-hand expressions on ordinary readable tables.
    pub fn describe_input(&self, store: &Store) -> Result<String> {
        let fingerprint = input_fingerprint(store, &self.representation)?;
        Ok(format!("read {} ({fingerprint})", address(&self.address)))
    }

    fn physical(&self, store: &Store) -> Result<Vec<Physical>> {
        let mut physical = Vec::new();
        for (name, cell) in bindings::physical_columns(store, &self.representation)? {
            let (result, nullable) = bindings::physical_result(cell, &mut store.fetch())?;
            let ty = PhysicalType::logical(&result)?;
            let column = Column {
                document: match &self.representation.storage {
                    bindings::Storage::Table(table) => table.json.get(&name).cloned(),
                    _ => None,
                },
                physical: Some(name.clone()),
                name,
                kind: result.storage_kind()?,
                nullable,
                physical_type: Some(ty),
                ..Default::default()
            };
            physical.push(Physical {
                dtype: result,
                column,
                ty,
            });
        }
        physical.sort_by(|a, b| a.column.name.cmp(&b.column.name));
        Ok(physical)
    }

    pub fn resolve(&self, store: &Store) -> Result<Target> {
        let (target, layout) = self.proposal(store)?;
        layout?;
        Ok(target)
    }

    fn proposal(&self, store: &Store) -> Result<(Target, Result<()>)> {
        let rep = &self.representation;
        // A state is addressed by its family, full ID and revision. Adding
        // a branch changes the accepted payload, not the identity of the
        // already published states or their structural projections.
        let history = if matches!(rep.fill, Fill::Changes(_)) {
            bindings::history::contract(store, rep)?
        } else {
            None
        };
        let (mode, input, on_schema_change, every, contract) = match &rep.fill {
            Fill::Changes(changes) => (
                Mode::Ingest,
                Some(changes.input.clone()),
                changes.on_schema_change,
                None,
                digest(
                    history
                        .as_ref()
                        .ok_or("changes requires a complete history")?,
                )?,
            ),
            Fill::Refresh(refresh) => (
                match refresh.mode {
                    RefreshMode::View | RefreshMode::Full => Mode::Full,
                    RefreshMode::Incremental => Mode::Incremental,
                },
                None,
                Default::default(),
                refresh.every,
                digest(&"derived")?,
            ),
            Fill::Unmanaged => {
                return Err(format!("{} has no changes or refresh declaration", rep.name).into())
            }
        };
        let root = rep.domain.cell(store)?;
        let StaticType::Set(dtype) = store.require_result(&root)?.r#type else {
            return Err("materialized domain is not a set".into());
        };
        let mut fetch = store.fetch();
        let population = crate::refresh::states::population(root, &mut fetch)?;
        let (domain, projections) = match &history {
            Some(history) => (
                digest(&("history", &history.identity))?,
                Some(bindings::history::fingerprints(store, rep)?),
            ),
            None if population.is_some() => (root.to_string(), None),
            None => (source::for_cell(&root, &mut fetch)?.id().to_string(), None),
        };
        let row_key = store.row_key(&self.binding)?.ok_or("missing row key")?;
        let single_row =
            if row_key.rule == row_key::RowKeyRule::SingleRow || store.singleton_root(&dtype)? {
                Some(
                    if row_key::unit_domain(&dtype)? && row_key::requires_unit(store, &root)? {
                        SingleRow::Required
                    } else {
                        SingleRow::Optional
                    },
                )
            } else {
                None
            };
        row_key.validate_managed()?;
        let key = row_key
            .parts
            .iter()
            .map(|part| part.column.clone())
            .collect();
        let mut equations = bindings::columns(store, &rep.selection.cell(store)?)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        if mode == Mode::Ingest {
            // Read-only key aliases were validated with the history.
            for equation in rep.equations(store)? {
                if equation.column.as_ref().is_some_and(|name| name != &equation.label) {
                    equations.remove(&equation.label);
                }
            }
        }
        let mut columns = Vec::new();
        let mut expressions = Vec::new();
        let mut slots = Vec::new();
        let null = Type::builtin(BuiltinKind::Null);
        let mut layout = Ok(());
        for physical in self.physical(store)? {
            let name = &physical.column.name;
            if physical.ty == PhysicalType::Variant && layout.is_ok() {
                if row_key.parts.iter().any(|p| &p.column == name) {
                    layout = Err(format!(
                        "{}.{name}: a managed key needs scalar columns",
                        rep.name
                    )
                    .into());
                } else if let Err(error) = crate::scalar::validate_document_layout(&physical.dtype)
                {
                    if error.invalidates_data_test() {
                        return Err(error);
                    }
                    layout = Err(format!("{}.{name}: {error}", rep.name).into());
                }
            }
            let cell = equations
                .remove(name)
                .ok_or_else(|| format!("{}.{} has no writable formula", rep.name, name))?;
            // Immutable logical cells already include selected overloads and
            // their inputs. Looking through aliases is safe on the exact
            // population only. Never hash a display projection or source site.
            let logical = values::stored_key(cell, &mut fetch)?;
            let formula = if let Some(projections) = &projections {
                projections
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("{}.{} has no history projection", rep.name, name))?
            } else if let Some(part) = row_key.parts.iter().find(|p| &p.column == name) {
                // For a projected key, the value *is* the fact (or its role).
                // A change to the defining filter changes membership without
                // changing what the key means on the common rows.
                let structural = match &population {
                    Some(domain) => crate::refresh::states::key_path(cell, domain, &mut fetch)?
                        .map(|path| (&domain.family, domain.id.identity(), path)),
                    None => None,
                };
                if let Some(role) = structural {
                    digest(&("history key", role, part.dtype.identity()))?
                } else {
                    let path = row_key::projection(&dtype, &cell, &null, &mut fetch)?;
                    let metric = path.is_none().then_some(logical);
                    digest(&(
                        row_key.rule.name(),
                        &part.role,
                        &part.role_name,
                        part.dtype.identity(),
                        path,
                        metric,
                    ))?
                }
            } else {
                logical.to_string()
            };
            // Changing an object key changes the physical value even when
            // the logical tuple and all of its leaves are unchanged.
            let formula = match &physical.column.document {
                Some(format) => digest(&("document keys v1", formula, format))?,
                None => formula,
            };
            expressions.push((name.clone(), cell, physical.ty));
            slots.push(physical.slot(formula));
            columns.push(physical.column);
        }
        if !equations.is_empty() {
            return Err(format!("{} contains a non-column equation", rep.name).into());
        }
        let key_proof = if mode != Mode::Ingest && single_row.is_none() {
            direct_key_proof(store, root, &row_key, &slots)?
        } else {
            None
        };
        let definition = Definition {
            target: rep.name.clone(),
            refresh_semantics: Some(RefreshSemantics::V2),
            view: rep.fill.view(),
            history,
            address: self.address.clone(),
            catalogs: BTreeMap::new(),
            key,
            fixed_key_role: row_key.fixed.as_ref().map(digest).transpose()?,
            key_proof,
            single_row,
            domain,
            slots,
            contract,
            input,
            on_schema_change,
            mode,
            every,
            max_lag: rep.max_lag,
        };
        let target = Target {
            definition,
            reader_check: None,
            root,
            columns,
            expressions,
        };
        Ok((target, layout))
    }
}

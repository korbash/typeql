//! Resolve a publication once in the reader's saved revision. The column type
//! comes from the physical declaration, the expression from the right-hand
//! side of the equation. They need not be the same cell.
use super::{address, Fill, Result};
use crate::{
    model::{Column, PhysicalType},
    refresh::{Changes, RefreshMode},
    scalar::Conversion,
    semantic_plan::{
        domains::Domain,
        identity::BuiltinKind,
        source, subject,
        values::{self, StaticType},
        Type,
    },
    sql::refresh_integrity,
    storage::{
        bindings::{self, fact, row_key, BindingKind, Contract, Representation},
        cell_operation::Operation,
        CellId, Store,
    },
    CoreError,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    Address, Definition, FactContract, FactDeclaration, FixedFactRole, Job, KeyLiteral, KeyProof,
    Mode, ReadEquation, RefreshSemantics, SchemaProfile, SingleRow, Slot,
};

pub(super) struct Table {
    pub(super) binding: String,
    pub representation: Representation,
    pub address: Address,
}

pub(super) struct Target {
    pub definition: Definition,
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
        for (name, table) in &tables {
            scans.push(&table.address);
            if let Fill::Changes(changes) = &table.representation.fill {
                scans.push(&changes.input);
                if bindings::history::contract(store, &table.representation)?.is_some() {
                    histories.push(&table.address);
                }
            }
            if table.representation.fill.unmanaged() {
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

    pub(super) fn source_integrity(
        &self,
        store: &Store,
        source: &Table,
        dialect: &str,
        scope: refresh_integrity::HistoryScope<'_>,
    ) -> Result<(Vec<Address>, Vec<Job>, BTreeSet<String>)> {
        refresh_integrity::source_integrity(
            store,
            &source.representation,
            dialect,
            scope,
            |name, demand| {
                let alias = self.target(name)?;
                let Some(writer) = self.physical_writer(&alias.address) else {
                    return Ok(alias.address.clone());
                };
                if !matches!(writer.representation.fill, Fill::Changes(_)) {
                    return Err(CoreError::UnavailableReference(format!(
                        "refresh: {name} has no unique current source for integrity checks"
                    )));
                }
                alias.checked_read_columns(store, writer, demand, dialect)?;
                Ok(writer.address.clone())
            },
        )
    }

    pub(super) fn source_definition(
        &self,
        store: &Store,
        table: &Table,
        dialect: &str,
    ) -> Result<Definition> {
        let mut definition = table.resolve_for(store, dialect)?.definition;
        let (_, _, catalogs) = self.source_integrity(
            store,
            table,
            dialect,
            refresh_integrity::HistoryScope::Archive,
        )?;
        definition.catalogs = Self::catalogs(store, &catalogs)?;
        Ok(definition)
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

/// Recover the exact key equation for a new direct copy. The key formula
/// includes its physical role. Keep both original fingerprints on receipts
/// and check the writer's population so an ordinary alias cannot stand in.
pub(in crate::refresh) fn copied_key_read(
    d: &Definition,
    reads: &[ReadEquation],
    alias: &ReadEquation,
) -> Option<ReadEquation> {
    let [name] = alias.columns.as_slice() else {
        return None;
    };
    d.fact.as_ref()?;
    let slot = d.slots.iter().find(|s| s.name == *name)?;
    let key = d
        .slots
        .iter()
        .find(|s| d.key.contains(&s.name) && d.same_fact_value(s, slot))?;
    let membership = digest(&("membership", &d.target)).ok()?;
    let population = &reads
        .iter()
        .find(|eq| eq.address == d.address && eq.columns.is_empty() && eq.formula == membership)?
        .fingerprint;
    if managed_read(&d.address, population, slot, alias.used).ok()? != *alias {
        return None;
    }
    managed_read(&d.address, population, key, true).ok()
}

/// Compare transition rules on the previously accepted layout. A rule for
/// a new property never governed an event on the old layout. Do include
/// every old column, including those which used to be immutable.
pub(super) fn transitions(changes: &Changes, previous: Option<&Definition>) -> Result<String> {
    let Some(previous) = previous.filter(|d| d.fact.is_some()) else {
        return digest(&(changes.allow_delete, &changes.mutable));
    };
    let mut rules = BTreeMap::new();
    for slot in &previous.slots {
        if let Some(rule) = changes.mutable.get(&slot.name) {
            rules.insert(&slot.name, rule);
        }
    }
    digest(&(changes.allow_delete, rules))
}

struct HistoryKey {
    identity: String,
    columns: Vec<String>,
    fixed: Option<FixedFactRole>,
}

/// A trusted physical key only identifies a row within its generation.
/// First ingestion belongs to the fact recovered by the stable equations.
/// Invoke the publication proof without an explicit key, ordering competing
/// proofs by their logical expressions before breaking ties between copies.
fn history_key(
    store: &Store,
    rep: &Representation,
    changes: &Changes,
    root: CellId,
    expressions: &[(String, CellId, PhysicalType)],
) -> Result<HistoryKey> {
    let domain = rep.domain.cell(store)?;
    let mut fetch = store.fetch();
    let members = expressions
        .iter()
        .map(|(name, metric, _)| (name.clone(), *metric))
        .collect::<Vec<_>>();
    let mut stable = fact::identity_columns(changes, &domain, &members, &mut fetch)?;
    let mut logical = BTreeMap::new();
    for (_, metric) in &stable {
        let token = match subject::term(metric, &mut fetch)?.direct_slot() {
            Some(slot) => slot,
            None => (values::stored_key(*metric, &mut fetch)?, None),
        };
        logical.insert(*metric, token);
    }
    stable.sort_by(|(a, x), (b, y)| logical[x].cmp(&logical[y]).then_with(|| a.cmp(b)));
    let key = bindings::infer_row_key(
        Some(&rep.name),
        &domain,
        &store.require_result(&domain)?,
        &stable,
        None,
        &mut fetch,
    )?;
    key.validate_managed()?;
    let mut parts = Vec::new();
    for part in &key.parts {
        let token = &logical[&part.metric];
        let dtype = history_type(store, &key, &part.dtype, token)?;
        parts.push((token.clone(), part.role.clone(), dtype.identity()));
    }
    // A selected tuple projection and the exact same projection supplied
    // by a filter have one identity. Keep its actual value in the row key
    // so the archive can include several populations of the same root.
    let fixed = if let Some(fixed) = &key.fixed {
        let [role] = fixed.as_slice() else {
            return Err("legacy fact keys support only one fixed component".into());
        };
        let token = (role.metric, Some(role.role.clone()));
        let dtype = history_type(store, &key, &role.dtype, &token)?;
        parts.insert(role.index, (token, Vec::new(), dtype.identity()));
        Some(fixed_role(role, &dtype)?)
    } else {
        None
    };
    Ok(HistoryKey {
        identity: digest(&("fact", root, parts))?,
        columns: key.parts.into_iter().map(|p| p.column).collect(),
        fixed,
    })
}

fn fixed_role(role: &row_key::FixedRole, dtype: &Type) -> Result<FixedFactRole> {
    use crate::datum::Datum;
    use PhysicalType::*;

    let ty = PhysicalType::logical(dtype)?;
    let nullable = !dtype.disjoint(&Type::builtin(BuiltinKind::Null))?;
    // Literal construction already canonicalizes integral numbers. Do
    // not round an out-of-range integer through a floating-point cast.
    let value = match (&role.value, ty) {
        (Datum::Null, _) if nullable => KeyLiteral::Null,
        (Datum::Boolean(v), Bool) => KeyLiteral::Bool(*v),
        (Datum::String(v), Text) => KeyLiteral::Text(v.clone()),
        (Datum::Integer(v), Int | Decimal | Double) => KeyLiteral::Integer(*v),
        (Datum::Number(v), Decimal | Double) if v.is_finite() && v.fract() != 0. => {
            KeyLiteral::Number(v.to_string())
        }
        _ => return Err(format!("cannot encode fixed fact key role {} exactly", role.role).into()),
    };
    Ok(FixedFactRole {
        index: role.index,
        ty: ty.slot_type().into(),
        nullable,
        value,
    })
}

/// A filter can narrow an ID or a tuple role to a literal. The archived
/// value still belongs to the declared carrier of the selected injection.
/// Only inspect a leaf named by the actual key proof: a normalized term
/// alone may stand for a synthetic projection with no stored cell.
fn history_type(
    store: &Store,
    key: &row_key::RowKey,
    actual: &Type,
    (metric, role): &(CellId, Option<String>),
) -> Result<Type> {
    if key.premises.contains(metric) {
        let declaration = store.require_cell(metric)?;
        if let (Operation::SourceField { .. }, StaticType::Metric(dtype)) =
            (&declaration.formula.operation, &declaration.result.r#type)
        {
            let declared = match role {
                None => dtype.result.clone(),
                Some(role) => {
                    dtype
                        .result
                        .role_projection(role, &Type::builtin(BuiltinKind::Null))?
                        .ok_or("missing declared fact key role")?
                        .dtype
                }
            };
            if actual.subtype(&declared)? {
                return Ok(declared);
            }
        }
    }
    Ok(actual.clone())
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

fn fact_contract(
    store: &Store,
    rep: &Representation,
    expressions: &[(String, CellId, PhysicalType)],
) -> Result<Option<FactContract>> {
    let Fill::Changes(changes) = &rep.fill else {
        return Ok(None);
    };
    let Some(fact) = fact::contract(store, rep)? else {
        return Ok(None);
    };
    let history = history_key(store, rep, changes, fact.root, expressions)?;
    let mut fetch = store.fetch();
    let mut properties = BTreeMap::new();
    let mut declarations = BTreeMap::new();
    for (name, metric, _) in expressions {
        let Some(binding) = fact::property_binding(*metric, &mut fetch)? else {
            continue;
        };
        let source = store.require_cell(&binding.field)?;
        let Operation::SourceField { key, .. } = &source.formula.operation else {
            return Err("missing direct property declaration".into());
        };
        // A relation can survive a widening of its result type. Only the
        // same exact target key lets us compare two observations directly.
        let reference = binding.reference();
        declarations.insert(
            name.clone(),
            FactDeclaration {
                identity: digest(key)?,
                reference: reference
                    .map(|projection| digest(&projection))
                    .transpose()?,
            },
        );
        // A reference without a condition still needs an exact equation
        // for ordinary migration and backfill.
        if reference.is_some() && source.formula.source_when().is_none() {
            continue;
        }
        // The slot formula retains the entire condition. Match the same
        // declaration across changes to its condition, and permit changing
        // the accepted versions only after validating the new state.
        let declared = source
            .formula
            .source_declared_type()
            .ok_or("missing property type")?;
        let fingerprint = match reference {
            Some((key, domain)) => digest(&(
                "reference",
                &source.formula.operation,
                declared,
                key,
                domain,
            ))?,
            None => digest(&(
                &source.formula.operation,
                (name != &fact.version).then_some(declared),
            ))?,
        };
        properties.insert(name.clone(), fingerprint);
    }
    Ok(Some(FactContract {
        identity: history.identity,
        key: history.columns,
        fixed: history.fixed,
        version: fact.version,
        ingested_at: fact.ingested_at,
        properties,
        declarations,
    }))
}

struct Physical {
    column: Column,
    cell: CellId,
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

fn input_fingerprint(store: &Store, rep: &Representation) -> Result<String> {
    digest(&(
        rep.domain.cell(store)?,
        rep.selection.cell(store)?,
        rep.row.as_ref().map(|c| c.cell(store)).transpose()?,
        rep.slots.as_ref().map(|c| c.cell(store)).transpose()?,
        rep.row_inverse
            .iter()
            .map(|c| c.cell(store))
            .collect::<Result<Vec<_>>>()?,
        &rep.storage,
        rep.optional,
        rep.fill.read_contract(),
        rep.max_lag,
    ))
}

impl Table {
    pub(super) fn resolve_for(&self, store: &Store, dialect: &str) -> Result<Target> {
        use crate::sql::refresh_write::Dialect;

        let mut target = self.resolve(store)?;
        let definition = &mut target.definition;
        if definition.mode == Mode::Ingest
            && dialect == Dialect::Sqlite.as_str()
            && definition.slots.iter().any(Slot::has_numeric_classes)
        {
            definition.refresh_semantics = Some(RefreshSemantics::V2);
        }
        Ok(target)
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
            let Some(source) = columns.get(&identifier(name)) else {
                return Err(CoreError::UnavailableReference(format!(
                    "refresh: read alias {} needs missing column {}.{name}",
                    read.name,
                    address(&writer.address)
                )));
            };
            let stored = bindings::declared_type(store, source)?;
            let required = bindings::declared_type(store, cell)?;
            if !stored.subtype(&required)?
                || PhysicalType::logical(&stored)?.conversion(PhysicalType::logical(&required)?)
                    != Conversion::Exact
            {
                return Err(CoreError::UnavailableReference(format!(
                    "refresh: incompatible column {}.{name} for read alias {}",
                    address(&writer.address),
                    read.name
                )));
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
        let key = store
            .row_key(&self.binding)?
            .ok_or("missing input row key")?;
        let parts = key
            .parts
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
            .collect::<Vec<_>>();
        let inverse = rep
            .row_inverse
            .iter()
            .map(|c| c.cell(store))
            .collect::<Result<Vec<_>>>()?;
        // Even COUNT(*) depends on enumeration, recovered identity and the
        // row predicate. Neither the observation count nor the SQL text is
        // evidence for unchanged membership.
        let population = digest(&(
            "population",
            &rep.name,
            rep.domain.cell(store)?,
            rep.optional,
            key.rule.name(),
            parts,
            &key.premises,
            inverse,
        ))?;
        // Earlier readers treated a reduced tuple as a scalar and could
        // silently drop a row whose one stored component was NULL.
        let population = match &key.fixed {
            Some(fixed) => digest(&(&population, fixed))?,
            None => population,
        };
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
            let physical = self.checked_read_columns(store, writer, demand, dialect)?;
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
                physical: Some(name.clone()),
                name,
                kind: result.storage_kind()?,
                nullable,
                physical_type: Some(ty),
                ..Default::default()
            };
            physical.push(Physical { column, cell, ty });
        }
        physical.sort_by(|a, b| a.column.name.cmp(&b.column.name));
        Ok(physical)
    }

    /// Schema required even if an inbound integrity read has no rows yet.
    pub fn check_slots(&self, store: &Store) -> Result<Vec<Slot>> {
        Ok(self
            .physical(store)?
            .into_iter()
            .map(|p| p.slot(p.cell.to_string()))
            .collect())
    }

    pub fn resolve(&self, store: &Store) -> Result<Target> {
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
                match &history {
                    Some(history) => digest(history)?,
                    None => transitions(changes, None)?,
                },
            ),
            Fill::Refresh(refresh) => (
                match refresh.mode {
                    RefreshMode::Full => Mode::Full,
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
        let single_row = if row_key::unit_domain(&dtype)? {
            Some(if row_key::requires_unit(store, &root)? {
                SingleRow::Required
            } else {
                SingleRow::Optional
            })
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
        let mut columns = Vec::new();
        let mut expressions = Vec::new();
        let mut slots = Vec::new();
        let null = Type::builtin(BuiltinKind::Null);
        for physical in self.physical(store)? {
            let name = &physical.column.name;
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
            expressions.push((name.clone(), cell, physical.ty));
            slots.push(physical.slot(formula));
            columns.push(physical.column);
        }
        if !equations.is_empty() {
            return Err(format!("{} contains a non-column equation", rep.name).into());
        }
        let fact = if history.is_none() {
            fact_contract(store, rep, &expressions)?
        } else {
            None
        };
        let key_proof = if mode != Mode::Ingest && single_row.is_none() {
            direct_key_proof(store, root, &row_key, &slots)?
        } else {
            None
        };
        let definition = Definition {
            target: rep.name.clone(),
            // All derived results may have missed changes through nested
            // references or numeric observations, including catalog-only
            // computations with no table reads to fingerprint.
            // Versioned sources start with V2 even before their first
            // Number column. Adding one cannot create legacy observations.
            refresh_semantics: (mode != Mode::Ingest || fact.is_some() || history.is_some())
                .then_some(RefreshSemantics::V2),
            fact,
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
        Ok(Target {
            definition,
            root,
            columns,
            expressions,
        })
    }
}

// Golden digest for the bbefef3e refresh_v1 format. Distinct published
// inputs exercise the order of row, slots and the inverse conditions as
// well as the nested default omitted by Fill::read_contract.
#[test]
fn existing_refresh_input_fingerprint_survives_the_storage_format_change() -> Result<()> {
    use crate::{
        refresh::{Mutation, SchemaPolicy},
        semantic_plan::identity::NominalDeclKey,
        storage::{
            bindings::{BindingCell, Storage},
            CellFormula, CellName, NameMetadata,
        },
    };

    let store = Store::memory()?;
    let bind = |slot: &str| -> Result<BindingCell> {
        let key = BindingCell::named("shop.Items", slot);
        let cell = store.cell_put(&CellFormula {
            operation: Operation::Dimension {
                declaration: NominalDeclKey {
                    namespace: "shop".into(),
                    name: slot.into(),
                },
            },
            inputs: vec![],
        })?;
        store.cell_put_name(
            &key.0,
            &CellName {
                cell,
                source: None,
                metadata: NameMetadata::fixture("shop", None, None),
            },
        )?;
        Ok(key)
    };
    let rep = Representation {
        domain: bind("Item")?,
        selection: bind("selection")?,
        row: Some(bind("row")?),
        slots: Some(bind("slots")?),
        row_inverse: vec![bind("left")?, bind("right")?],
        storage: Storage::Table {
            database: "db".into(),
            table: "items".into(),
            key: Some(vec!["id".into()]),
        },
        optional: false,
        max_lag: Some(15),
        fill: Fill::Changes(Changes {
            input: Address {
                database: "db".into(),
                table: "delta".into(),
            },
            on_schema_change: SchemaPolicy::Stop,
            allow_delete: false,
            mutable: BTreeMap::from([("amount".into(), Mutation::Any)]),
        }),
        name: "shop.Items".into(),
        scope: Default::default(),
        unused: vec![],
    };
    assert_eq!(
        input_fingerprint(&store, &rep)?,
        "5b0200dc9cdb14fd712188e60f171294af2d8e54299f5749903456f3cc30519e"
    );
    Ok(())
}

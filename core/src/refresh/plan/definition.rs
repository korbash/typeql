//! Resolve a publication once in the reader's saved revision. The column type
//! comes from the physical declaration, the expression from the right-hand
//! side of the equation. They need not be the same cell.
use super::{address, Fill, Result};
use crate::{
    model::{Column, PhysicalType},
    refresh::RefreshMode,
    scalar::Conversion,
    semantic_plan::{
        identity::BuiltinKind,
        source,
        values::{self, StaticType, Value},
        Type,
    },
    sql::refresh_integrity,
    storage::{
        bindings::{self, row_key, BindingKind, Contract, Representation},
        CellId, Store,
    },
    CoreError,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    Address, Definition, Job, Mode, ReadEquation, RefreshSemantics, SingleRow, Slot,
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

pub(super) struct Tables(BTreeMap<String, Table>);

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

    pub fn load(store: &Store, target: &str) -> Result<Self> {
        Self::collect(store, Some(target))
    }

    /// A release covers the entire inventory. Never discard an invalid
    /// publication merely because it was not needed for a particular plan.
    pub(super) fn collect(store: &Store, target: Option<&str>) -> Result<Self> {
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
        Ok(Self(tables))
    }

    pub(super) fn publications(&self) -> impl Iterator<Item = &Table> {
        self.0.values()
    }

    pub fn target(&self, name: &str) -> Result<&Table> {
        self.0.get(name).ok_or_else(|| {
            CoreError::UnavailableReference(format!("refresh: unknown published table {name}"))
        })
    }

    // A logical alias must never hide the writer or let the query use an
    // unmanaged shortcut through the target's physical address.
    pub fn writer(&self, scan: &str) -> Result<&Table> {
        self.0
            .values()
            .filter(|table| address(&table.address) == scan)
            .min_by_key(|table| matches!(table.representation.fill, Fill::Unmanaged))
            .ok_or_else(|| CoreError::UnavailableReference(format!("unknown physical read {scan}")))
    }

    pub fn derived(&self) -> impl Iterator<Item = &Table> {
        self.0
            .values()
            .filter(|table| matches!(table.representation.fill, Fill::Refresh(_)))
    }

    fn physical_writers<'a>(
        &'a self,
        table: &'a Table,
        dialect: &'a str,
    ) -> impl Iterator<Item = &'a Table> {
        self.publications().filter(move |t| {
            !t.representation.fill.unmanaged()
                && refresh_integrity::same_address(&t.address, &table.address, dialect)
        })
    }

    pub(super) fn source_integrity(
        &self,
        store: &Store,
        source: &Table,
        dialect: &str,
    ) -> Result<(Vec<Address>, Vec<Job>, BTreeSet<String>)> {
        refresh_integrity::source_integrity(
            store,
            &source.representation,
            dialect,
            |name, demand| {
                let alias = self.target(name)?;
                let mut owners = self.physical_writers(alias, dialect);
                let Some(writer) = owners.next() else {
                    return Ok(alias.address.clone());
                };
                if owners.next().is_some()
                    || !matches!(writer.representation.fill, Fill::Changes(_))
                {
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
        let (_, _, catalogs) = self.source_integrity(store, table, dialect)?;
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
        if dialect == "sqlite" && writer.representation.fill.unmanaged() {
            // A case variant must not turn a managed address into an
            // independent ordinary scan, even before its first publication.
            if self.physical_writers(writer, dialect).next().is_some() {
                return Err(
                    format!("refresh: ordinary read {scan} aliases a SQLite writer").into(),
                );
            }
        }
        let mut result = Vec::new();
        for table in self.0.values().filter(|t| address(&t.address) == scan) {
            table.record_equations(store, writer, demand, dialect, &mut result)?;
        }
        Ok(result)
    }
}

pub(super) fn digest(value: &impl serde::Serialize) -> Result<String> {
    Ok(CellId::digest(&crate::storage::canonical_key(&("refresh_v1", value))?).to_string())
}

fn carrier(ty: PhysicalType) -> &'static str {
    match ty {
        PhysicalType::Bool => "bool",
        PhysicalType::Int => "int",
        PhysicalType::Decimal => "decimal",
        PhysicalType::Double => "double",
        PhysicalType::Text => "text",
        PhysicalType::Date => "date",
        PhysicalType::Timestamp => "timestamp",
        PhysicalType::Time => "time",
        PhysicalType::Variant => "variant",
    }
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
            ty: carrier(self.ty).into(),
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
        &rep.fill,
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
        let identifier = |name: &str| {
            if dialect == "sqlite" {
                name.to_ascii_lowercase()
            } else {
                name.to_owned()
            }
        };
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
            for slot in self.resolve(store)?.definition.slots {
                result.push(ReadEquation {
                    address: scan.clone(),
                    used: used(&slot.name),
                    fingerprint: digest(&(
                        "managed",
                        &population,
                        &slot.formula,
                        slot.ty,
                        slot.nullable,
                    ))?,
                    formula: slot.formula,
                    columns: vec![slot.name],
                });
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
            let result = store.require_result(&cell)?;
            let (Value::Metric(plan), StaticType::Metric(dtype)) = (result.value, result.r#type)
            else {
                return Err(
                    format!("{}.{name}: no physical type", self.representation.name).into(),
                );
            };
            let ty = PhysicalType::logical(&dtype.result)?;
            let column = Column {
                physical: Some(name.clone()),
                name,
                kind: dtype.result.storage_kind()?,
                nullable: plan.properties.nullable,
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
        let (mode, input, every, contract) = match &rep.fill {
            Fill::Changes(changes) => (
                Mode::Ingest,
                Some(changes.input.clone()),
                None,
                digest(&(changes.allow_delete, &changes.mutable))?,
            ),
            Fill::Refresh(refresh) => (
                match refresh.mode {
                    RefreshMode::Full => Mode::Full,
                    RefreshMode::Incremental => Mode::Incremental,
                },
                None,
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
        let domain = source::for_cell(&root, &mut fetch)?.id().to_string();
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
            let formula = if let Some(part) = row_key.parts.iter().find(|p| &p.column == name) {
                // For a projected key, the value *is* the fact (or its role).
                // A change to the defining filter changes membership without
                // changing what the key means on the common rows.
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
        let definition = Definition {
            target: rep.name.clone(),
            // All derived results may have missed changes through nested
            // references or numeric observations, including catalog-only
            // computations with no table reads to fingerprint.
            refresh_semantics: (mode != Mode::Ingest).then_some(RefreshSemantics::V2),
            address: self.address.clone(),
            catalogs: BTreeMap::new(),
            key,
            single_row,
            domain,
            slots,
            contract,
            input,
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

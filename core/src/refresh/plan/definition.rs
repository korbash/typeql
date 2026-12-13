//! Resolve a publication once in the reader's saved revision. The column type
//! comes from the physical declaration, the expression from the right-hand
//! side of the equation. They need not be the same cell.
use super::{address, Fill, Result};
use crate::{
    model::{Column, PhysicalType},
    refresh::RefreshMode,
    semantic_plan::{
        identity::BuiltinKind,
        source,
        values::{self, StaticType, Value},
        Type,
    },
    storage::{
        bindings::{self, row_key, BindingKind, Contract, Representation},
        CellId, Store,
    },
    CoreError,
};
use std::collections::BTreeMap;
use typeql_protocol::refresh::{Address, Definition, Mode, Slot};

pub(super) struct Table {
    binding: String,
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
    pub fn load(store: &Store, target: &str) -> Result<Self> {
        let mut tables = BTreeMap::new();
        for (binding, row, cause) in store.bindings_with_causes(BindingKind::Table)? {
            let Contract::Representation(representation) = row.contract else {
                continue;
            };
            if let Some(error) = cause {
                if representation.name == target || error.invalidates_command() {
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
            tables.insert(
                representation.name.clone(),
                Table {
                    binding,
                    representation,
                    address,
                },
            );
        }
        Ok(Self(tables))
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

impl Table {
    /// Seal the static proposal against a change to any input equation,
    /// including custom left-hand expressions on ordinary readable tables.
    pub fn describe_input(&self, store: &Store) -> Result<String> {
        let rep = &self.representation;
        let fingerprint = digest(&(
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
        ))?;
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
                Some(Address {
                    database: changes.input.database.clone(),
                    table: changes.input.table.clone(),
                }),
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
            address: self.address.clone(),
            key,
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

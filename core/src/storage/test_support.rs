//! Test-only graph cells and name metadata fixtures.
use super::{
    cells::{
        operation::{Datum, Operation},
        Name, NameKey,
    },
    NameMetadata, NameOwner, NameProvenance, Result, Store,
};
use crate::lua_boundary::DeclarationLocation;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FixtureOperation(pub(crate) String, pub(crate) Datum);

impl Operation {
    pub(crate) fn fixture(label: String, value: Datum) -> Self {
        Self::Fixture(FixtureOperation(label, value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FixtureName {
    pub(super) definition: Option<DeclarationLocation>,
    pub(super) doc: Option<String>,
}

impl NameMetadata {
    pub(crate) fn fixture(
        owner: impl Into<String>,
        definition: Option<DeclarationLocation>,
        doc: Option<String>,
    ) -> Self {
        Self::new(
            NameOwner::from_module(owner),
            NameProvenance::Fixture(FixtureName { definition, doc }),
        )
    }
}

impl Store {
    pub(crate) fn cell_bind(&self, namespace: &str, name: &str, value: &Name) -> Result<()> {
        let mut value = value.clone();
        if value.metadata.owner() == "fixture" {
            if let Some((module, factory)) = self.saved_name_context() {
                value.metadata = value.metadata.with_owner(NameOwner::new(module, factory));
            }
        }
        self.cell_put_name(&NameKey::fixture(namespace, name), &value)
    }
    pub(crate) fn cell_unbind(&self, namespace: &str, name: &str) -> Result<()> {
        self.cell_delete_name(&NameKey::fixture(namespace, name))
    }
    pub(crate) fn cell_name(&self, namespace: &str, name: &str) -> Result<Option<Name>> {
        self.cell_get_name(&NameKey::fixture(namespace, name))
    }
    pub(crate) fn cell_previous_name(&self, namespace: &str, name: &str) -> Result<Option<Name>> {
        self.cell_saved_name(&NameKey::fixture(namespace, name))
    }
    pub(crate) fn cell_members(&self, namespace: &str) -> Result<Vec<(String, Name)>> {
        let rows = self.cell_namespace_members(&namespace.into())?;
        Ok(rows
            .into_iter()
            .map(|(key, value)| (key.fixture_name(), value))
            .collect())
    }
}

/// Exercise the same compact record adapter as redb, including nested values.
pub(crate) fn roundtrip<T: Serialize + serde::de::DeserializeOwned>(value: &T) -> Result<T> {
    super::decode(&super::encode(value)?)
}

impl Store {
    /// What evaluating the table cell would prove, from the fixture's cells.
    fn fixture_row_key(&self, table: &super::bindings::Representation) -> Result<crate::table_key::KeyProof> {
        use super::bindings::{self, Storage};
        let members = bindings::key_columns(
            &bindings::columns(self, &table.selection.cell(self)?)?,
            &bindings::row_columns(self, table)?,
            &bindings::row_slots(self, table)?,
            &mut |cell| self.formula(cell)?.ok_or_else(|| "a slot expression has no formula".into()),
        )?;
        let domain_cell = table.domain.cell(self)?;
        let domain = self.require_result(&domain_cell)?;
        let singleton = match &domain.r#type {
            crate::semantic_plan::values::StaticType::Set(dtype) => self.singleton_root(dtype)?,
            _ => false,
        };
        let (name, explicit) = match &table.storage {
            Storage::Table(source) => (Some(source.table.as_str()), source.key.as_deref()),
            Storage::Finite { .. } => (None, None),
        };
        let key = bindings::infer_row_key(
            name, &domain_cell, &domain, singleton, &members, explicit, &mut self.fetch(),
        )?;
        Ok(crate::table_key::KeyProof::of(&key))
    }

    /// Publish a fixture contract the way the graph does: as the cell that
    /// records it. A table cell reads its inputs through the conventional
    /// names of `key`; `root` stands in for a table domain the fixture does
    /// not name. A recovery cell has its target `root` as the first input.
    pub(crate) fn stage_physical_binding(
        &self,
        key: &str,
        root: super::CellId,
        contract: super::bindings::Contract,
        origin: NameOwner,
        definition: Option<DeclarationLocation>,
    ) -> Result<()> {
        use super::{
            bindings::{BindingCell, Contract},
            CellFormula, CellInput,
        };
        use crate::semantic_plan::values::{Completed, StaticType, Value};
        let composition = |constraints| {
            Completed::new(
                Value::Composition {
                    members: vec![],
                    constraints,
                },
                StaticType::Composition(vec![]),
            )
        };
        let save = |operation, inputs: Vec<super::CellId>, constraints| {
            let formula = CellFormula {
                operation,
                inputs: inputs.into_iter().map(CellInput::Cell).collect(),
            };
            self.save_cell(formula, composition(constraints)?)
        };
        let cell = match contract {
            Contract::Representation(table) => {
                let input = |slot: &str, given: Option<&BindingCell>| -> Result<super::CellId> {
                    let cell = match given
                        .map(|given| self.cell_get_name(&given.0))
                        .transpose()?
                        .flatten()
                    {
                        Some(name) => name.cell,
                        None if slot == "domain" || slot == "selection" => root,
                        None => save(Operation::Composition(vec![]), vec![], vec![])?,
                    };
                    self.physical_input(key, slot, cell, origin.clone())?;
                    Ok(cell)
                };
                let mut inputs = vec![
                    input("selection", Some(&table.selection))?,
                    input("domain", Some(&table.domain))?,
                    input("row", table.row.as_ref())?,
                    input("slots", table.slots.as_ref())?,
                ];
                for (index, condition) in table.row_inverse.iter().enumerate() {
                    inputs.push(input(&format!("row_inverse:{index}"), Some(condition))?);
                }
                // A fixture without provable facts keeps an unchecked table.
                let checked = match self.fixture_row_key(&table) {
                    Ok(proof) => Completed::new(Value::Table(Box::new(proof)), StaticType::Composition(vec![]))?,
                    Err(_) => composition(vec![])?,
                };
                let operation = Operation::ImplementationRepresentation {
                    binding: key.into(),
                    storage: table.storage,
                    scope: table.scope,
                    name: table.name,
                    unused: table.unused,
                    optional: table.optional,
                    max_lag: table.max_lag,
                    fill: table.fill,
                };
                self.save_cell(
                    CellFormula {
                        operation,
                        inputs: inputs.into_iter().map(CellInput::Cell).collect(),
                    },
                    checked,
                )?
            }
            Contract::Recovery(recovery) => save(
                Operation::ImplementationRecovery {
                    binding: key.into(),
                    recovery: Box::new(recovery),
                },
                vec![root],
                vec![root],
            )?,
        };
        self.publish_physical_binding(key, cell, origin, definition)
    }
}

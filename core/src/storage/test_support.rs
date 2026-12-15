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

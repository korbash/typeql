//! Storage carriers shared by bindings and SQL: physical types, stored layouts
//! and the columns of a physical read.
pub use crate::storage_kind::StorageKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const FACT_IDENTITY: &str = "__typeql_fact_identity";
/// The field of `row.COL` (`t:row`): the prefix keeps it apart from every
/// logical property name.
pub(crate) const ROW_COLUMN: &str = "row:";
pub(crate) const FACT_KEY: &str = "__typeql_fact_key";
pub(crate) const READ_IDENTITY: &str = "__typeql_read_identity";
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PhysicalType {
    Bool,
    Int,
    Decimal,
    Double,
    Text,
    Date,
    Timestamp,
    Time,
    Variant,
}

/// The logical identity recoverable from a composite physical column.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) enum StoredKey {
    Scalar(PhysicalType),
    ScalarUnion {
        kinds: Vec<PhysicalType>,
        unit: bool,
    },
    Nominal(crate::semantic_plan::identity::BaseIdentity),
    /// ARRAY and scalar kinds distinguish these alternatives in storage.
    ScalarOrProduct {
        scalar: Box<StoredKey>,
        product: Box<StoredKey>,
    },
    Product {
        fields: Vec<(String, StoredKey)>,
    },
}

/// Physical representation only. The product and its roles are unchanged.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DocumentStorage {
    Text,
    Variant,
}

/// A physical column can map logical role paths to object keys. Keep the
/// plain carrier's original encoding for existing plans and saved bindings.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub(crate) enum DocumentFormat {
    Storage(DocumentStorage),
    Mapped(Option<DocumentStorage>, BTreeMap<String, String>),
}

impl DocumentFormat {
    pub(crate) fn storage(&self) -> Option<DocumentStorage> {
        match self {
            Self::Storage(storage) => Some(*storage),
            Self::Mapped(storage, _) => *storage,
        }
    }

    pub(crate) fn keys(&self) -> Option<&BTreeMap<String, String>> {
        match self {
            Self::Storage(_) => None,
            Self::Mapped(_, names) => Some(names),
        }
    }

    pub(crate) fn resolved(&self, carrier: DocumentStorage) -> Self {
        match self {
            Self::Storage(_) => Self::Storage(carrier),
            Self::Mapped(_, names) => Self::Mapped(Some(carrier), names.clone()),
        }
    }
}

/// A logical path is never a SQL path. Renaming a parent must not change
/// how its children's aliases are resolved (including through arrays).
#[derive(Default)]
pub(crate) struct DocumentPath<'a> {
    keys: Option<&'a BTreeMap<String, String>>,
    pub(crate) path: String,
}

impl<'a> DocumentPath<'a> {
    pub(crate) fn new(format: Option<&'a DocumentFormat>) -> Self {
        Self {
            keys: format.and_then(DocumentFormat::keys),
            path: String::new(),
        }
    }

    pub(crate) fn child<'b>(&'b self, role: &'b str) -> (&'b str, Self) {
        let Some(keys) = self.keys else {
            return (role, Self::default());
        };
        let path = if self.path.is_empty() {
            role.to_owned()
        } else {
            format!("{}.{role}", self.path)
        };
        let name = keys.get(&path).map_or(role, String::as_str);
        (
            name,
            Self {
                keys: self.keys,
                path,
            },
        )
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Column {
    pub name: String,
    #[serde(default)]
    pub kind: StorageKind,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub unique: bool,
    pub physical: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) physical_type: Option<PhysicalType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stored_key: Option<StoredKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) document: Option<DocumentFormat>,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub(crate) enum FactDomain {
    Nominal(crate::semantic_plan::identity::BaseIdentity),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MetricShape {
    Scalar,
    Row,
}

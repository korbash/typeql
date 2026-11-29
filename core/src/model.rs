//! Storage carriers shared by bindings and SQL: physical types, stored layouts
//! and the columns of a physical read.
pub use crate::storage_kind::StorageKind;
use serde::{Deserialize, Serialize};

pub(crate) const FACT_IDENTITY: &str = "__typeql_fact_identity";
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
        roles: Vec<String>,
        left: Box<StoredKey>,
        right: Box<StoredKey>,
    },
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

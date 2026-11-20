//! Closed expression and plan inputs to the Rust SQL compiler.
use crate::datum::Datum;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) const FACT_IDENTITY: &str = "__typeql_fact_identity";
pub(crate) const FACT_KEY: &str = "__typeql_fact_key";
pub(crate) const READ_IDENTITY: &str = "__typeql_read_identity";
type Id = usize;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    #[default]
    Plan,
    Unit,
    Group,
    Filter,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Source {
    #[serde(default)]
    pub tag: SourceKind,
    pub id: Option<Id>,
    pub input: Option<Box<Source>>,
    #[serde(default)]
    pub dimensions: Vec<Id>,
    pub dimension_filter: Option<Id>,
    pub key: Option<String>,
    #[serde(default)]
    pub alternatives: Vec<Source>,
    #[serde(default)]
    pub branches: Vec<Source>,
}
impl Source {
    pub(crate) fn plan(&self) -> Option<Id> {
        self.id
            .or_else(|| self.input.as_ref().and_then(|v| v.plan()))
    }
    pub(crate) fn grouping(&self) -> Option<&Self> {
        match self.tag {
            SourceKind::Group => Some(self),
            SourceKind::Filter => self.input.as_deref()?.grouping(),
            SourceKind::Plan | SourceKind::Unit => None,
        }
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Column<T = String> {
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub unique: bool,
    pub physical: Option<Physical>,
    pub expression: Option<Id>,
    pub formula: Option<Id>,
    #[serde(default)]
    pub unused: bool,
    pub value_type: Option<String>,
    pub type_key: Option<T>,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Physical {
    pub table: String,
    pub column: String,
    pub source_name: Option<String>,
    pub unique: Option<bool>,
    pub nullable: Option<bool>,
    pub grain: Option<Value>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanKind {
    Result,
    Cube,
    Cross,
    Values,
    Table,
    Filter,
    Project,
    Union,
}

impl PlanKind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Result => "result",
            Self::Cube => "cube",
            Self::Cross => "cross",
            Self::Values => "values",
            Self::Table => "table",
            Self::Filter => "filter",
            Self::Project => "project",
            Self::Union => "union",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Plan<T = String, S = Source> {
    pub id: Id,
    pub tag: PlanKind,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub schema: Vec<Column<T>>,
    pub identity: Option<String>,
    /// A newly declared dimension has its own fact identity, even when its
    /// fields are projected from another dimension. Views leave this unset.
    #[serde(default)]
    pub fact_domain: Option<T>,
    pub table: Option<String>,
    pub input: Option<Id>,
    pub left: Option<Id>,
    pub right: Option<Id>,
    #[serde(default)]
    pub branches: Vec<Id>,
    #[serde(default)]
    pub conditions: Vec<Id>,
    #[serde(default)]
    pub rows: Vec<BTreeMap<String, Datum>>,
    pub result_source: Option<S>,
    #[serde(default)]
    pub projections: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MetricShape {
    Scalar,
    Row,
    Pair {
        components: usize,
        contains_rollup: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum CubeProjection {
    Value {
        cast: CubeCast,
        rolled: bool,
        keyed: bool,
    },
    RawValue,
    Key,
    Grouping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum CubeCast {
    Variant,
    String,
    Number,
    Boolean,
    DateTime,
    Date,
    Time,
}

impl CubeCast {
    pub(crate) fn from_storage(storage: crate::storage_kind::StorageKind) -> Self {
        use crate::storage_kind::StorageKind as Kind;
        match storage {
            Kind::String => Self::String,
            Kind::Number => Self::Number,
            Kind::Boolean => Self::Boolean,
            Kind::DateTime => Self::DateTime,
            Kind::Date => Self::Date,
            Kind::Time => Self::Time,
            _ => Self::Variant,
        }
    }

    pub(crate) fn sql(self) -> Option<&'static str> {
        Some(match self {
            Self::String => "VARCHAR",
            Self::Number => "DOUBLE",
            Self::Boolean => "BOOLEAN",
            Self::DateTime => "TIMESTAMP_TZ",
            Self::Date => "DATE",
            Self::Time => "TIME",
            Self::Variant => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct CubeRole {
    pub name: String,
    pub rolled: bool,
}

//! Closed expression and plan inputs to the Rust SQL compiler.
use crate::datum::Datum;
pub use crate::storage_kind::StorageKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const FACT_IDENTITY: &str = "__typeql_fact_identity";
pub(crate) const FACT_KEY: &str = "__typeql_fact_key";
pub(crate) const READ_IDENTITY: &str = "__typeql_read_identity";
type Id = usize;
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(tag = "tag", rename_all = "snake_case")]
pub enum Source {
    Plan {
        id: Id,
        key: Option<String>,
    },
    Unit,
    Group {
        input: Box<Source>,
        dimensions: Vec<Id>,
        dimension_filter: Option<Id>,
        key: Option<String>,
    },
    Filter {
        input: Box<Source>,
        dimension_filter: Id,
        key: String,
    },
}
impl Source {
    pub(crate) fn relation(id: Id) -> Self {
        Self::Plan { id, key: None }
    }
    pub(crate) fn plan(&self) -> Option<Id> {
        match self {
            Self::Plan { id, .. } => Some(*id),
            Self::Group { input, .. } | Self::Filter { input, .. } => input.plan(),
            Self::Unit => None,
        }
    }
    pub(crate) fn grouping(&self) -> Option<&Self> {
        match self {
            Self::Group { .. } => Some(self),
            Self::Filter { input, .. } => input.grouping(),
            Self::Unit | Self::Plan { .. } => None,
        }
    }
    pub(crate) fn dimensions(&self) -> &[Id] {
        match self {
            Self::Group { dimensions, .. } => dimensions,
            _ => &[],
        }
    }
    pub(crate) fn dimension_filter(&self) -> Option<Id> {
        match self {
            Self::Group {
                dimension_filter, ..
            } => *dimension_filter,
            Self::Filter {
                dimension_filter, ..
            } => Some(*dimension_filter),
            _ => None,
        }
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
    pub physical: Option<Physical>,
    pub expression: Option<Id>,
    pub formula: Option<Id>,
    #[serde(default)]
    pub unused: bool,
    pub value_type: Option<String>,
    pub(crate) type_key: Option<crate::semantic_plan::identity::BaseIdentity>,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Physical {
    pub table: String,
    pub column: String,
    pub source_name: Option<String>,
    pub unique: Option<bool>,
    pub nullable: Option<bool>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "tag", rename_all = "snake_case")]
pub enum Plan {
    Result {
        result_source: Source,
    },
    Image {
        result_source: Source,
    },
    Cross {
        left: Id,
        right: Id,
    },
    Values {
        #[serde(default)]
        rows: Vec<BTreeMap<String, Datum>>,
    },
    Table {
        table: String,
    },
    Filter {
        input: Id,
        #[serde(default)]
        conditions: Vec<Id>,
    },
    Project {
        input: Id,
        #[serde(default)]
        conditions: Vec<Id>,
    },
    Union {
        branches: Vec<Id>,
    },
}

impl Plan {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Result { .. } => "result",
            Self::Image { .. } => "image",
            Self::Cross { .. } => "cross",
            Self::Values { .. } => "values",
            Self::Table { .. } => "table",
            Self::Filter { .. } => "filter",
            Self::Project { .. } => "project",
            Self::Union { .. } => "union",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub(crate) enum FactDomain {
    Nominal(crate::semantic_plan::identity::BaseIdentity),
    PhysicalRead(String),
    Population(String),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Relation {
    pub id: Id,
    #[serde(flatten)]
    pub plan: Plan,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub schema: Vec<Column>,
    pub identity: Option<String>,
    /// A newly declared dimension has its own fact identity, even when its
    /// fields are projected from another dimension. Views leave this unset.
    pub(crate) fact_domain: Option<FactDomain>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MetricShape {
    Scalar,
    Row,
}


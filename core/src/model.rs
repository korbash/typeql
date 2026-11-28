//! Closed expression and plan inputs to the Rust SQL compiler.
use crate::datum::Datum;
pub use crate::storage_kind::StorageKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const FACT_IDENTITY: &str = "__typeql_fact_identity";
pub(crate) const FACT_KEY: &str = "__typeql_fact_key";
pub(crate) const READ_IDENTITY: &str = "__typeql_read_identity";
/// The identity column of a recovered image or by-key result: the key value
/// rebuilt from its decoded projections, typed like the computed key.
pub(crate) const FACT_VALUE_IDENTITY: &str = "__typeql_fact_value";
type Id = usize;
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(tag = "tag", rename_all = "snake_case")]
pub enum Source {
    Plan {
        id: Id,
    },
    Unit,
    Group {
        input: Box<Source>,
        group_key: Option<Id>,
        dimension_filter: Option<Id>,
        key: Option<String>,
    },
    Filter {
        input: Box<Source>,
        dimension_filter: Id,
        key: String,
        /// The parts of the recovered union under the filters that the
        /// planner selected (`sql::planner::reads::selected_parts`), carried
        /// to the previous compiler until step 7 moves the read stage.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parts: Option<Vec<usize>>,
    },
}
impl Source {
    pub(crate) fn relation(id: Id) -> Self {
        Self::Plan { id }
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
            Self::Group { group_key, .. } => group_key.as_slice(),
            _ => &[],
        }
    }
    pub(crate) fn group_key(&self) -> Option<Id> {
        match self {
            Self::Group { group_key, .. } => *group_key,
            _ => None,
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
    Product {
        roles: Vec<String>,
        left: Box<StoredKey>,
        right: Box<StoredKey>,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Column {
    /// Field expression for the undecoded key added while lowering a probe.
    #[serde(skip)]
    pub(crate) raw_probe: Option<Id>,
    pub name: String,
    #[serde(default)]
    pub kind: StorageKind,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub unique: bool,
    pub physical: Option<String>,
    pub expression: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) physical_type: Option<PhysicalType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stored_key: Option<StoredKey>,
    pub(crate) type_key: Option<crate::semantic_plan::identity::BaseIdentity>,
    pub(crate) fact_key_column: Option<String>,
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
        roles: Vec<String>,
    },
    Values {
        #[serde(default)]
        rows: Vec<BTreeMap<String, Datum>>,
    },
    Table {
        table: String,
    },
    Project {
        input: Id,
        #[serde(default)]
        conditions: Vec<Id>,
    },
    Union {
        branches: Vec<Id>,
        /// Terminal read tags, in branch order, of a proven covering partition.
        #[serde(default)]
        partition: Vec<String>,
        #[serde(default)]
        active_parts: Option<Vec<usize>>,
    },
}

impl Relation {
    /// Select physical members while preserving the full partition proof and
    /// branch addresses used by membership tests and decoded expressions.
    pub(crate) fn restrict_parts(
        &self,
        union: &Self,
        selected: Vec<usize>,
        next: Id,
        expressions: &mut crate::formula::Expressions,
    ) -> Result<Option<[Self; 2]>, crate::CoreError> {
        let mut union = union.clone();
        let Plan::Union {
            partition,
            active_parts,
            ..
        } = &mut union.plan
        else {
            return Ok(None);
        };
        if partition.is_empty()
            || active_parts.as_ref().map_or(partition.len(), Vec::len) == selected.len()
        {
            return Ok(None);
        }
        *active_parts = Some(selected);
        let previous = union.id;
        union.id = next;
        let mut result = self.clone();
        result.id = next + 1;
        result.plan = Plan::Result {
            result_source: Source::relation(next),
        };
        let roots = result
            .schema
            .iter()
            .filter_map(|column| column.expression)
            .collect::<Vec<_>>();
        let mut projected = expressions
            .rebind_fields(&roots, previous, next)?
            .into_iter();
        for column in &mut result.schema {
            if column.expression.is_some() {
                column.expression = projected.next();
            }
        }
        Ok(Some([union, result]))
    }
}

impl Plan {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Result { .. } => "result",
            Self::Image { .. } => "image",
            Self::Cross { .. } => "cross",
            Self::Values { .. } => "values",
            Self::Table { .. } => "table",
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
    /// The row key of a terminal table read: the schema columns whose values
    /// identify a row (semantics §5.4). Empty for a single-row table. A
    /// catalog read is keyed by its record number instead.
    #[serde(default)]
    pub(crate) row_key: Option<Vec<String>>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MetricShape {
    Scalar,
    Row,
}

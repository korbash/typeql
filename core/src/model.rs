//! Closed expression and plan inputs to the Rust SQL compiler.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) const FACT_IDENTITY: &str = "__typeql_fact_identity";
pub(crate) const FACT_KEY: &str = "__typeql_fact_key";
pub(crate) const READ_IDENTITY: &str = "__typeql_read_identity";
type Id = usize;
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Source {
    #[serde(default)]
    pub tag: String,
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
    /// Preserve transport metadata without keeping a second raw source record.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}
impl Source {
    pub(crate) fn plan(&self) -> Option<Id> {
        self.id
            .or_else(|| self.input.as_ref().and_then(|v| v.plan()))
    }
    pub(crate) fn grouping(&self) -> Option<&Self> {
        match self.tag.as_str() {
            "group" => Some(self),
            "filter" => self.input.as_deref()?.grouping(),
            _ => None,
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
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Plan<T = String, S = Source> {
    pub id: Id,
    pub tag: String,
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
    pub rows: Vec<BTreeMap<String, Value>>,
    pub result_source: Option<S>,
    #[serde(default)]
    pub projections: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MetricShape {
    Scalar,
    Row,
    Struct,
    Pair,
}

//! Semantic records shared by formula, catalog and SQL, without registries.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
type Id = usize;
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Source {
    #[serde(default)]
    pub tag: String,
    pub id: Option<Id>,
    pub input: Option<Box<Source>>,
    #[serde(default)]
    pub dimensions: Vec<Id>,
    #[serde(default)]
    pub dimension_metrics: Vec<u64>,
    pub dimension_filter: Option<Id>,
    pub key: Option<String>,
    pub dependency_tag: Option<String>,
    #[serde(default)]
    pub conditions: Vec<u64>,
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
}
#[derive(Clone, Debug, Deserialize, Serialize)]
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
#[derive(Clone, Debug, Deserialize, Serialize)]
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
    pub fact_domain: Option<String>,
    pub table: Option<String>,
    pub reverse: Option<Id>,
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
    pub variants: Vec<BTreeMap<String, String>>,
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
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Refinement<T = String> {
    pub target: T,
    pub subtype: T,
    #[serde(default)]
    pub preserve_null: bool,
}
/// Canonical metric metadata. Lua owns callable declarations and source locations.
/// Production reads share Rc snapshots; full copies are only available in tests
/// that exercise copy-on-write mutation.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Location {
    pub path: String,
    pub line: i64,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Materialization {
    pub database: String,
    pub table: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct MetricPhysical<T = String> {
    pub table: String,
    pub column: String,
    pub source_name: Option<String>,
    pub unique: Option<bool>,
    pub nullable: Option<bool>,
    pub grain: Option<Value>,
    pub r#type: Option<T>,
    pub semantic_type: Option<T>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Annotations<T = String> {
    pub definition: Option<Location>,
    pub source_definition: Option<Location>,
    pub materialization_definition: Option<Location>,
    pub physical: Option<MetricPhysical<T>>,
    pub materialization: Option<Materialization>,
    pub materialization_origin: Option<u64>,
    #[serde(default)]
    pub is_result: bool,
    #[serde(default)]
    pub components: Vec<u64>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Metric<T = String> {
    pub id: u64,
    pub project_id: Option<u64>,
    #[serde(default)]
    pub annotations: Annotations<T>,
    pub shape: MetricShape,
    #[serde(rename = "type")]
    pub dtype: T,
    pub returns: T,
    pub source_id: u64,
    pub expression: Option<usize>,
    pub formula: Option<usize>,
    pub plan: Option<u64>,
    pub name: Option<String>,
    pub doc: Option<String>,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub unused: bool,
    pub unused_origins: Option<Vec<String>>,
    #[serde(default)]
    pub fields: BTreeMap<String, u64>,
    #[serde(default)]
    pub semantic_fields: BTreeMap<String, u64>,
    #[serde(default)]
    pub ordered_fields: Vec<u64>,
    #[serde(default)]
    pub parents: Vec<u64>,
    #[serde(default)]
    pub true_refinements: Vec<Refinement<T>>,
    #[serde(default)]
    pub false_refinements: Vec<Refinement<T>>,
}
impl Metric {
    pub(crate) fn source(&self) -> Value {
        json!({"source_id":self.source_id})
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct DimensionSource {
    pub(crate) plan: Option<u64>,
    pub(crate) identity: Option<String>,
    pub(crate) expression: Option<usize>,
    pub(crate) source_id: Option<u64>,
}

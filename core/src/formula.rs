//! Canonical typed formula nodes. JSON is a transport representation only.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
pub type Id = usize;
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum FormulaSource {
    Runtime { _runtime: u64 },
    Stored { source_id: u64 },
    Data(crate::catalog::Source),
}
impl FormulaSource {
    fn map_links(
        &mut self,
        f: &mut impl FnMut(Id, &str) -> Result<Id, String>,
    ) -> Result<(), String> {
        fn source(
            s: &mut crate::catalog::Source,
            f: &mut impl FnMut(Id, &str) -> Result<Id, String>,
        ) -> Result<(), String> {
            for id in &mut s.dimensions {
                *id = f(*id, "dimensions")?;
            }
            if let Some(id) = &mut s.dimension_filter {
                *id = f(*id, "dimension_filter")?;
            }
            if let Some(input) = &mut s.input {
                source(input, f)?;
            }
            for s in s.alternatives.iter_mut().chain(&mut s.branches) {
                source(s, f)?;
            }
            Ok(())
        }
        if let Self::Data(s) = self {
            source(s, f)?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_fields: Option<Vec<NamedField>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_parent: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension_filter: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inverse: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonfinite: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asof: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_type: Option<FormulaSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_plan: Option<Id>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Branch {
    pub when: Id,
    pub then_value: Id,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NamedField {
    pub name: String,
    pub value: Id,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "tag")]
pub enum Expression {
    #[serde(rename = "field")]
    Field {
        #[serde(flatten)]
        meta: Metadata,
        plan: Id,
        name: String,
    },
    #[serde(rename = "literal")]
    Literal {
        #[serde(flatten)]
        meta: Metadata,
        #[serde(default)]
        value: Value,
    },
    #[serde(rename = "null")]
    Null {
        #[serde(flatten)]
        meta: Metadata,
    },
    #[serde(rename = "parameter")]
    Parameter {
        #[serde(flatten)]
        meta: Metadata,
        name: String,
    },
    #[serde(rename = "binary")]
    Binary {
        #[serde(flatten)]
        meta: Metadata,
        operator: String,
        left: Id,
        right: Id,
    },
    #[serde(rename = "compare")]
    Compare {
        #[serde(flatten)]
        meta: Metadata,
        operator: String,
        left: Id,
        right: Id,
    },
    #[serde(rename = "boolean")]
    Boolean {
        #[serde(flatten)]
        meta: Metadata,
        operator: String,
        left: Id,
        right: Id,
    },
    #[serde(rename = "unary")]
    Unary {
        #[serde(flatten)]
        meta: Metadata,
        operator: String,
        operand: Id,
    },
    #[serde(rename = "call")]
    Call {
        #[serde(flatten)]
        meta: Metadata,
        name: String,
        #[serde(default)]
        arguments: Vec<Id>,
    },
    #[serde(rename = "coalesce")]
    Coalesce {
        #[serde(flatten)]
        meta: Metadata,
        #[serde(default)]
        arguments: Vec<Id>,
    },
    #[serde(rename = "case")]
    Case {
        #[serde(flatten)]
        meta: Metadata,
        #[serde(default)]
        branches: Vec<Branch>,
        default: Id,
    },
    #[serde(rename = "in")]
    In {
        #[serde(flatten)]
        meta: Metadata,
        value: Id,
        #[serde(default)]
        candidates: Vec<Id>,
    },
    #[serde(rename = "in_query")]
    InQuery {
        #[serde(flatten)]
        meta: Metadata,
        value: Id,
        candidate: Id,
        candidate_source: FormulaSource,
    },
    #[serde(rename = "null_check")]
    NullCheck {
        #[serde(flatten)]
        meta: Metadata,
        value: Id,
    },
    #[serde(rename = "range_contains")]
    RangeContains {
        #[serde(flatten)]
        meta: Metadata,
        parameter: Id,
        value: Id,
    },
    #[serde(rename = "aggregate")]
    Aggregate {
        #[serde(flatten)]
        meta: Metadata,
        name: String,
        metric: Id,
        #[serde(default)]
        dimensions: Vec<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metric_source: Option<FormulaSource>,
    },
    #[serde(rename = "window")]
    Window {
        #[serde(flatten)]
        meta: Metadata,
        name: String,
        metric: Id,
        #[serde(default)]
        arguments: Vec<Id>,
        #[serde(default)]
        partition_by: Vec<Id>,
        #[serde(default)]
        order_by: Vec<Id>,
    },
    #[serde(rename = "cube")]
    Cube {
        #[serde(flatten)]
        meta: Metadata,
        value: Id,
    },
    #[serde(rename = "grouping_flag")]
    GroupingFlag {
        #[serde(flatten)]
        meta: Metadata,
        value: Id,
    },
    #[serde(rename = "top")]
    Top {
        #[serde(flatten)]
        meta: Metadata,
        value: Id,
        by: Id,
        other: Id,
        limit: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_source: Option<FormulaSource>,
    },
    #[serde(rename = "pair")]
    Pair {
        #[serde(flatten)]
        meta: Metadata,
        #[serde(default)]
        values: Vec<Id>,
    },
    #[serde(rename = "value_union")]
    ValueUnion {
        #[serde(flatten)]
        meta: Metadata,
        #[serde(default)]
        alternatives: Vec<Id>,
    },
    #[serde(rename = "relation")]
    Relation {
        #[serde(flatten)]
        meta: Metadata,
        parent: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<crate::catalog::Physical>,
        target: crate::catalog::Physical,
    },
    #[serde(rename = "metric_relation")]
    MetricRelation {
        #[serde(flatten)]
        meta: Metadata,
        parent: Id,
        key: Id,
        value: Id,
        value_source: FormulaSource,
    },
    #[serde(rename = "record")]
    Record {
        #[serde(flatten)]
        meta: Metadata,
        plan: Id,
    },
    #[serde(rename = "property")]
    Property {
        #[serde(flatten)]
        meta: Metadata,
        parent: Id,
        name: String,
    },
    #[serde(rename = "result")]
    Result {
        #[serde(flatten)]
        meta: Metadata,
    },
    #[serde(rename = "struct")]
    Struct {
        #[serde(flatten)]
        meta: Metadata,
        name: String,
    },
    #[serde(rename = "unused")]
    Unused {
        #[serde(flatten)]
        meta: Metadata,
        name: String,
    },
    #[serde(rename = "group")]
    Group {
        #[serde(flatten)]
        meta: Metadata,
        #[serde(default)]
        dimensions: Vec<Id>,
    },
}
impl Expression {
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Field { .. } => "field",
            Self::Literal { .. } => "literal",
            Self::Null { .. } => "null",
            Self::Parameter { .. } => "parameter",
            Self::Binary { .. } => "binary",
            Self::Compare { .. } => "compare",
            Self::Boolean { .. } => "boolean",
            Self::Unary { .. } => "unary",
            Self::Call { .. } => "call",
            Self::Coalesce { .. } => "coalesce",
            Self::Case { .. } => "case",
            Self::In { .. } => "in",
            Self::InQuery { .. } => "in_query",
            Self::NullCheck { .. } => "null_check",
            Self::RangeContains { .. } => "range_contains",
            Self::Aggregate { .. } => "aggregate",
            Self::Window { .. } => "window",
            Self::Cube { .. } => "cube",
            Self::GroupingFlag { .. } => "grouping_flag",
            Self::Top { .. } => "top",
            Self::Pair { .. } => "pair",
            Self::ValueUnion { .. } => "value_union",
            Self::Relation { .. } => "relation",
            Self::MetricRelation { .. } => "metric_relation",
            Self::Record { .. } => "record",
            Self::Property { .. } => "property",
            Self::Result { .. } => "result",
            Self::Struct { .. } => "struct",
            Self::Unused { .. } => "unused",
            Self::Group { .. } => "group",
        }
    }
    pub(crate) fn meta(&self) -> &Metadata {
        match self {
            Self::Field { meta, .. }
            | Self::Literal { meta, .. }
            | Self::Null { meta, .. }
            | Self::Parameter { meta, .. }
            | Self::Binary { meta, .. }
            | Self::Compare { meta, .. }
            | Self::Boolean { meta, .. }
            | Self::Unary { meta, .. }
            | Self::Call { meta, .. }
            | Self::Coalesce { meta, .. }
            | Self::Case { meta, .. }
            | Self::In { meta, .. }
            | Self::InQuery { meta, .. }
            | Self::NullCheck { meta, .. }
            | Self::RangeContains { meta, .. }
            | Self::Aggregate { meta, .. }
            | Self::Window { meta, .. }
            | Self::Cube { meta, .. }
            | Self::GroupingFlag { meta, .. }
            | Self::Top { meta, .. }
            | Self::Pair { meta, .. }
            | Self::ValueUnion { meta, .. }
            | Self::Relation { meta, .. }
            | Self::MetricRelation { meta, .. }
            | Self::Record { meta, .. }
            | Self::Property { meta, .. }
            | Self::Result { meta, .. }
            | Self::Struct { meta, .. }
            | Self::Unused { meta, .. }
            | Self::Group { meta, .. } => meta,
        }
    }
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("typed expression serializes")
    }
    pub fn from_value(value: Value) -> Result<Self, String> {
        let fields = value.as_object().ok_or("formula must be an object")?;
        let tag = fields
            .get("tag")
            .and_then(Value::as_str)
            .ok_or("formula requires a tag")?;
        let allowed: &[&str] = match tag {
            "field" => &["plan", "name"],
            "literal" => &["value"],
            "null" => &[],
            "parameter" => &["name"],
            "binary" => &["operator", "left", "right"],
            "compare" => &["operator", "left", "right"],
            "boolean" => &["operator", "left", "right"],
            "unary" => &["operator", "operand"],
            "call" => &["name", "arguments"],
            "coalesce" => &["arguments"],
            "case" => &["branches", "default"],
            "in" => &["value", "candidates"],
            "in_query" => &["value", "candidate", "candidate_source"],
            "null_check" => &["value"],
            "range_contains" => &["parameter", "value"],
            "aggregate" => &["name", "metric", "dimensions", "metric_source"],
            "window" => &["name", "metric", "arguments", "partition_by", "order_by"],
            "cube" => &["value"],
            "grouping_flag" => &["value"],
            "top" => &["value", "by", "other", "limit", "input_source"],
            "pair" => &["values"],
            "value_union" => &["alternatives"],
            "relation" => &["parent", "identity", "target"],
            "metric_relation" => &["parent", "key", "value", "value_source"],
            "record" => &["plan"],
            "property" => &["parent", "name"],
            "result" => &[],
            "struct" => &["name", "named_fields"],
            "unused" => &["name"],
            "group" => &["dimensions"],
            _ => return Err(format!("unknown formula variant {tag}")),
        };
        const META: &[&str] = &[
            "plan",
            "field_name",
            "named_fields",
            "name",
            "origin",
            "field_parent",
            "dimension_filter",
            "description",
            "value_type",
            "value_kind",
            "metric_type",
            "kind",
            "inverse",
            "negated",
            "nonfinite",
            "asof",
            "source_type",
            "target_plan",
        ];
        for key in fields.keys() {
            if key != "tag" && !allowed.contains(&key.as_str()) && !META.contains(&key.as_str()) {
                return Err(format!("unknown {tag} formula field {key}"));
            }
        }
        serde_json::from_value(value).map_err(|e| format!("invalid formula: {e}"))
    }
    pub fn new(tag: &str, data: BTreeMap<String, Value>) -> Self {
        let mut value = json!(data);
        value["tag"] = json!(tag);
        Self::from_value(value).expect("Rust builder constructed an invalid formula")
    }
    pub fn data(&self) -> BTreeMap<String, Value> {
        let Value::Object(fields) = self.to_value() else {
            unreachable!("formula variants serialize as objects")
        };
        let mut data: BTreeMap<String, Value> = fields.into_iter().collect();
        data.remove("tag");
        data
    }
    pub fn value(&self, key: &str) -> Value {
        match (self, key) {
            (Self::Field { plan, .. }, "plan") => json!(plan),
            (Self::Field { name, .. }, "name") => json!(name),
            (Self::Literal { value, .. }, "value") => json!(value),
            (Self::Parameter { name, .. }, "name") => json!(name),
            (Self::Binary { operator, .. }, "operator") => json!(operator),
            (Self::Binary { left, .. }, "left") => json!(left),
            (Self::Binary { right, .. }, "right") => json!(right),
            (Self::Compare { operator, .. }, "operator") => json!(operator),
            (Self::Compare { left, .. }, "left") => json!(left),
            (Self::Compare { right, .. }, "right") => json!(right),
            (Self::Boolean { operator, .. }, "operator") => json!(operator),
            (Self::Boolean { left, .. }, "left") => json!(left),
            (Self::Boolean { right, .. }, "right") => json!(right),
            (Self::Unary { operator, .. }, "operator") => json!(operator),
            (Self::Unary { operand, .. }, "operand") => json!(operand),
            (Self::Call { name, .. }, "name") => json!(name),
            (Self::Call { arguments, .. }, "arguments") => json!(arguments),
            (Self::Coalesce { arguments, .. }, "arguments") => json!(arguments),
            (Self::Case { branches, .. }, "branches") => json!(branches),
            (Self::Case { default, .. }, "default") => json!(default),
            (Self::In { value, .. }, "value") => json!(value),
            (Self::In { candidates, .. }, "candidates") => json!(candidates),
            (Self::InQuery { value, .. }, "value") => json!(value),
            (Self::InQuery { candidate, .. }, "candidate") => json!(candidate),
            (
                Self::InQuery {
                    candidate_source, ..
                },
                "candidate_source",
            ) => json!(candidate_source),
            (Self::NullCheck { value, .. }, "value") => json!(value),
            (Self::RangeContains { parameter, .. }, "parameter") => json!(parameter),
            (Self::RangeContains { value, .. }, "value") => json!(value),
            (Self::Aggregate { name, .. }, "name") => json!(name),
            (Self::Aggregate { metric, .. }, "metric") => json!(metric),
            (Self::Aggregate { dimensions, .. }, "dimensions") => json!(dimensions),
            (Self::Aggregate { metric_source, .. }, "metric_source") => json!(metric_source),
            (Self::Window { name, .. }, "name") => json!(name),
            (Self::Window { metric, .. }, "metric") => json!(metric),
            (Self::Window { arguments, .. }, "arguments") => json!(arguments),
            (Self::Window { partition_by, .. }, "partition_by") => json!(partition_by),
            (Self::Window { order_by, .. }, "order_by") => json!(order_by),
            (Self::Cube { value, .. }, "value") => json!(value),
            (Self::GroupingFlag { value, .. }, "value") => json!(value),
            (Self::Top { value, .. }, "value") => json!(value),
            (Self::Top { by, .. }, "by") => json!(by),
            (Self::Top { other, .. }, "other") => json!(other),
            (Self::Top { limit, .. }, "limit") => json!(limit),
            (Self::Top { input_source, .. }, "input_source") => json!(input_source),
            (Self::Pair { values, .. }, "values") => json!(values),
            (Self::ValueUnion { alternatives, .. }, "alternatives") => json!(alternatives),
            (Self::Relation { parent, .. }, "parent") => json!(parent),
            (Self::Relation { identity, .. }, "identity") => json!(identity),
            (Self::Relation { target, .. }, "target") => json!(target),
            (Self::MetricRelation { parent, .. }, "parent") => json!(parent),
            (Self::MetricRelation { key, .. }, "key") => json!(key),
            (Self::MetricRelation { value, .. }, "value") => json!(value),
            (Self::MetricRelation { value_source, .. }, "value_source") => json!(value_source),
            (Self::Record { plan, .. }, "plan") => json!(plan),
            (Self::Property { parent, .. }, "parent") => json!(parent),
            (Self::Property { name, .. }, "name") => json!(name),
            (Self::Struct { name, .. }, "name") => json!(name),

            (Self::Unused { name, .. }, "name") => json!(name),
            (Self::Group { dimensions, .. }, "dimensions") => json!(dimensions),
            _ => match key {
                "plan" => json!(self.meta().plan),
                "field_name" => json!(self.meta().field_name),
                "named_fields" => json!(self.meta().named_fields),
                "name" => json!(self.meta().name),
                "origin" => json!(self.meta().origin),
                "field_parent" => json!(self.meta().field_parent),
                "dimension_filter" => json!(self.meta().dimension_filter),
                "description" => json!(self.meta().description),
                "value_type" => json!(self.meta().value_type),
                "value_kind" => json!(self.meta().value_kind),
                "metric_type" => json!(self.meta().metric_type),
                "kind" => json!(self.meta().kind),
                "inverse" => json!(self.meta().inverse),
                "negated" => json!(self.meta().negated),
                "nonfinite" => json!(self.meta().nonfinite),
                "asof" => json!(self.meta().asof),
                "source_type" => json!(self.meta().source_type),
                "target_plan" => json!(self.meta().target_plan),
                _ => Value::Null,
            },
        }
    }
    pub fn flag(&self, key: &str) -> bool {
        match key {
            "inverse" => self.meta().inverse.unwrap_or(false),
            "negated" => self.meta().negated.unwrap_or(false),
            "nonfinite" => self.meta().nonfinite.unwrap_or(false),
            _ => false,
        }
    }
    pub fn id(&self, key: &str) -> Id {
        match (self, key) {
            (Self::Field { plan, .. }, "plan") => *plan,
            (Self::Binary { left, .. }, "left") => *left,
            (Self::Binary { right, .. }, "right") => *right,
            (Self::Compare { left, .. }, "left") => *left,
            (Self::Compare { right, .. }, "right") => *right,
            (Self::Boolean { left, .. }, "left") => *left,
            (Self::Boolean { right, .. }, "right") => *right,
            (Self::Unary { operand, .. }, "operand") => *operand,
            (Self::Case { default, .. }, "default") => *default,
            (Self::In { value, .. }, "value") => *value,
            (Self::InQuery { value, .. }, "value") => *value,
            (Self::InQuery { candidate, .. }, "candidate") => *candidate,
            (Self::NullCheck { value, .. }, "value") => *value,
            (Self::RangeContains { parameter, .. }, "parameter") => *parameter,
            (Self::RangeContains { value, .. }, "value") => *value,
            (Self::Aggregate { metric, .. }, "metric") => *metric,
            (Self::Window { metric, .. }, "metric") => *metric,
            (Self::Cube { value, .. }, "value") => *value,
            (Self::GroupingFlag { value, .. }, "value") => *value,
            (Self::Top { value, .. }, "value") => *value,
            (Self::Top { by, .. }, "by") => *by,
            (Self::Top { other, .. }, "other") => *other,
            (Self::Relation { parent, .. }, "parent") => *parent,
            (Self::MetricRelation { parent, .. }, "parent") => *parent,
            (Self::MetricRelation { key, .. }, "key") => *key,
            (Self::MetricRelation { value, .. }, "value") => *value,
            (Self::Record { plan, .. }, "plan") => *plan,
            (Self::Property { parent, .. }, "parent") => *parent,
            _ => match key {
                "plan" => self.meta().plan.unwrap_or(0),
                "origin" => self.meta().origin.unwrap_or(0),
                "field_parent" => self.meta().field_parent.unwrap_or(0),
                "dimension_filter" => self.meta().dimension_filter.unwrap_or(0),
                "target_plan" => self.meta().target_plan.unwrap_or(0),
                _ => 0,
            },
        }
    }
    pub fn ids(&self, key: &str) -> Vec<Id> {
        match (self, key) {
            (Self::Call { arguments, .. }, "arguments") => arguments.clone(),
            (Self::Coalesce { arguments, .. }, "arguments") => arguments.clone(),
            (Self::In { candidates, .. }, "candidates") => candidates.clone(),
            (Self::Aggregate { dimensions, .. }, "dimensions") => dimensions.clone(),
            (Self::Window { arguments, .. }, "arguments") => arguments.clone(),
            (Self::Window { partition_by, .. }, "partition_by") => partition_by.clone(),
            (Self::Window { order_by, .. }, "order_by") => order_by.clone(),
            (Self::Pair { values, .. }, "values") => values.clone(),
            (Self::ValueUnion { alternatives, .. }, "alternatives") => alternatives.clone(),
            (Self::Group { dimensions, .. }, "dimensions") => dimensions.clone(),
            _ => Vec::new(),
        }
    }
    pub fn text(&self, key: &str) -> &str {
        match (self, key) {
            (Self::Field { name, .. }, "name") => name,
            (Self::Parameter { name, .. }, "name") => name,
            (Self::Binary { operator, .. }, "operator") => operator,
            (Self::Compare { operator, .. }, "operator") => operator,
            (Self::Boolean { operator, .. }, "operator") => operator,
            (Self::Unary { operator, .. }, "operator") => operator,
            (Self::Call { name, .. }, "name") => name,
            (Self::Aggregate { name, .. }, "name") => name,
            (Self::Window { name, .. }, "name") => name,
            (Self::Property { name, .. }, "name") => name,
            (Self::Struct { name, .. }, "name") => name,
            (Self::Unused { name, .. }, "name") => name,
            _ => match key {
                "description" => self.meta().description.as_deref().unwrap_or(""),
                "value_type" => self.meta().value_type.as_deref().unwrap_or(""),
                "value_kind" => self.meta().value_kind.as_deref().unwrap_or(""),
                "metric_type" => self.meta().metric_type.as_deref().unwrap_or(""),
                "kind" => self.meta().kind.as_deref().unwrap_or(""),
                "asof" => self.meta().asof.as_deref().unwrap_or(""),
                "field_name" => self.meta().field_name.as_deref().unwrap_or(""),
                "name" => self.meta().name.as_deref().unwrap_or(""),
                _ => "",
            },
        }
    }
    pub(crate) fn meta_mut(&mut self) -> &mut Metadata {
        match self {
            Self::Field { meta, .. }
            | Self::Literal { meta, .. }
            | Self::Null { meta, .. }
            | Self::Parameter { meta, .. }
            | Self::Binary { meta, .. }
            | Self::Compare { meta, .. }
            | Self::Boolean { meta, .. }
            | Self::Unary { meta, .. }
            | Self::Call { meta, .. }
            | Self::Coalesce { meta, .. }
            | Self::Case { meta, .. }
            | Self::In { meta, .. }
            | Self::InQuery { meta, .. }
            | Self::NullCheck { meta, .. }
            | Self::RangeContains { meta, .. }
            | Self::Aggregate { meta, .. }
            | Self::Window { meta, .. }
            | Self::Cube { meta, .. }
            | Self::GroupingFlag { meta, .. }
            | Self::Top { meta, .. }
            | Self::Pair { meta, .. }
            | Self::ValueUnion { meta, .. }
            | Self::Relation { meta, .. }
            | Self::MetricRelation { meta, .. }
            | Self::Record { meta, .. }
            | Self::Property { meta, .. }
            | Self::Result { meta, .. }
            | Self::Struct { meta, .. }
            | Self::Unused { meta, .. }
            | Self::Group { meta, .. } => meta,
        }
    }
    pub fn mark_origin(&mut self, id: Id) {
        let meta = match self {
            Self::Field { meta, .. }
            | Self::Literal { meta, .. }
            | Self::Null { meta, .. }
            | Self::Parameter { meta, .. }
            | Self::Binary { meta, .. }
            | Self::Compare { meta, .. }
            | Self::Boolean { meta, .. }
            | Self::Unary { meta, .. }
            | Self::Call { meta, .. }
            | Self::Coalesce { meta, .. }
            | Self::Case { meta, .. }
            | Self::In { meta, .. }
            | Self::InQuery { meta, .. }
            | Self::NullCheck { meta, .. }
            | Self::RangeContains { meta, .. }
            | Self::Aggregate { meta, .. }
            | Self::Window { meta, .. }
            | Self::Cube { meta, .. }
            | Self::GroupingFlag { meta, .. }
            | Self::Top { meta, .. }
            | Self::Pair { meta, .. }
            | Self::ValueUnion { meta, .. }
            | Self::Relation { meta, .. }
            | Self::MetricRelation { meta, .. }
            | Self::Record { meta, .. }
            | Self::Property { meta, .. }
            | Self::Result { meta, .. }
            | Self::Struct { meta, .. }
            | Self::Unused { meta, .. }
            | Self::Group { meta, .. } => meta,
        };
        if meta.origin.is_none() {
            meta.origin = Some(id);
        }
    }
    pub fn map_links(
        &mut self,
        sources: bool,
        f: &mut impl FnMut(Id, &str) -> Result<Id, String>,
    ) -> Result<(), String> {
        match self {
            Self::Field { .. } => {}
            Self::Literal { .. } => {}
            Self::Null { .. } => {}
            Self::Parameter { .. } => {}
            Self::Binary { left, right, .. } => {
                *left = f(*left, "left")?;
                *right = f(*right, "right")?;
            }
            Self::Compare { left, right, .. } => {
                *left = f(*left, "left")?;
                *right = f(*right, "right")?;
            }
            Self::Boolean { left, right, .. } => {
                *left = f(*left, "left")?;
                *right = f(*right, "right")?;
            }
            Self::Unary { operand, .. } => {
                *operand = f(*operand, "operand")?;
            }
            Self::Call { arguments, .. } => {
                for id in arguments {
                    *id = f(*id, "arguments")?;
                }
            }
            Self::Coalesce { arguments, .. } => {
                for id in arguments {
                    *id = f(*id, "arguments")?;
                }
            }
            Self::Case {
                branches, default, ..
            } => {
                for b in branches {
                    b.when = f(b.when, "when")?;
                    b.then_value = f(b.then_value, "then_value")?;
                }
                *default = f(*default, "default")?;
            }
            Self::In {
                value, candidates, ..
            } => {
                *value = f(*value, "value")?;
                for id in candidates {
                    *id = f(*id, "candidates")?;
                }
            }
            Self::InQuery {
                value,
                candidate,
                candidate_source,
                ..
            } => {
                *value = f(*value, "value")?;
                *candidate = f(*candidate, "candidate")?;
                if sources {
                    candidate_source.map_links(f)?;
                }
            }
            Self::NullCheck { value, .. } => {
                *value = f(*value, "value")?;
            }
            Self::RangeContains {
                parameter, value, ..
            } => {
                *parameter = f(*parameter, "parameter")?;
                *value = f(*value, "value")?;
            }
            Self::Aggregate {
                metric,
                dimensions,
                metric_source,
                ..
            } => {
                *metric = f(*metric, "metric")?;
                for id in dimensions {
                    *id = f(*id, "dimensions")?;
                }
                if sources {
                    if let Some(s) = metric_source {
                        s.map_links(f)?;
                    }
                }
            }
            Self::Window {
                metric,
                arguments,
                partition_by,
                order_by,
                ..
            } => {
                *metric = f(*metric, "metric")?;
                for id in arguments {
                    *id = f(*id, "arguments")?;
                }
                for id in partition_by {
                    *id = f(*id, "partition_by")?;
                }
                for id in order_by {
                    *id = f(*id, "order_by")?;
                }
            }
            Self::Cube { value, .. } => {
                *value = f(*value, "value")?;
            }
            Self::GroupingFlag { value, .. } => {
                *value = f(*value, "value")?;
            }
            Self::Top {
                value,
                by,
                other,
                input_source,
                ..
            } => {
                *value = f(*value, "value")?;
                *by = f(*by, "by")?;
                *other = f(*other, "other")?;
                if sources {
                    if let Some(s) = input_source {
                        s.map_links(f)?;
                    }
                }
            }
            Self::Pair { values, .. } => {
                for id in values {
                    *id = f(*id, "values")?;
                }
            }
            Self::ValueUnion { alternatives, .. } => {
                for id in alternatives {
                    *id = f(*id, "alternatives")?;
                }
            }
            Self::Relation { parent, .. } => {
                *parent = f(*parent, "parent")?;
            }
            Self::MetricRelation {
                parent,
                key,
                value,
                value_source,
                ..
            } => {
                *parent = f(*parent, "parent")?;
                *key = f(*key, "key")?;
                *value = f(*value, "value")?;
                if sources {
                    value_source.map_links(f)?;
                }
            }
            Self::Record { .. } => {}
            Self::Property { parent, .. } => {
                *parent = f(*parent, "parent")?;
            }
            Self::Result { .. } => {}
            Self::Struct { .. } => {}
            Self::Unused { .. } => {}
            Self::Group { dimensions, .. } => {
                for id in dimensions {
                    *id = f(*id, "dimensions")?;
                }
            }
        }
        let meta = self.meta_mut();
        for field in meta.named_fields.iter_mut().flatten() {
            field.value = f(field.value, "named_fields")?;
        }
        if let Some(id) = &mut meta.dimension_filter {
            *id = f(*id, "dimension_filter")?;
        }
        if let Some(id) = &mut meta.field_parent {
            *id = f(*id, "field_parent")?;
        }
        Ok(())
    }
}
pub(crate) const CHILDREN: &[&str] = &[
    "left",
    "right",
    "operand",
    "metric",
    "parent",
    "candidate",
    "key",
    "by",
    "other",
    "default",
    "parameter",
    "dimension_filter",
    "field_parent",
];
pub(crate) const LISTS: &[&str] = &[
    "arguments",
    "dimensions",
    "candidates",
    "partition_by",
    "order_by",
    "alternatives",
    "values",
];
pub(crate) const SOURCES: &[&str] = &[
    "candidate_source",
    "value_source",
    "input_source",
    "metric_source",
];

/// Formula views use stable IDs in native and standalone requests.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Expressions {
    nodes: BTreeMap<usize, Expression>,
    next: usize,
    global_ids: bool,
}
impl Expressions {
    pub fn get(&self, id: usize) -> Option<&Expression> {
        self.nodes.get(&id)
    }
    pub fn add(&mut self, node: Expression) -> usize {
        let id = if self.global_ids {
            crate::allocate() as usize
        } else {
            self.next
        };
        self.next = id + 1;
        self.nodes.insert(id, node);
        id
    }
}
impl<'de> serde::Deserialize<'de> for Expressions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Input {
            nodes: BTreeMap<String, Value>,
            next: usize,
            #[serde(default)]
            global_ids: bool,
        }
        let input = Input::deserialize(deserializer)?;
        let nodes = input
            .nodes
            .into_iter()
            .map(|(id, node)| {
                Ok((
                    id.parse::<usize>().map_err(serde::de::Error::custom)?,
                    Expression::from_value(node).map_err(serde::de::Error::custom)?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>, D::Error>>()?;
        if nodes.keys().any(|id| *id == 0 || *id >= input.next) {
            return Err(serde::de::Error::custom(
                "invalid formula allocation boundary",
            ));
        }
        Ok(Self {
            nodes,
            next: input.next,
            global_ids: input.global_ids,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unknown_variants_bad_reference_types_and_unknown_fields() {
        for v in [
            json!({"tag":"mystery"}),
            json!({"tag":"binary","operator":"+","left":"1","right":2}),
            json!({"tag":"field","plan":1,"name":"id","typo":true}),
        ] {
            assert!(Expression::from_value(v).is_err());
        }
        assert!(
            Expression::from_value(json!({"tag":"field","plan":1,"name":"id","origin":9})).is_ok()
        );
    }
    #[test]
    fn one_walk_handles_branches_named_fields_and_source_dimensions() {
        let mut e=Expression::from_value(json!({"tag":"case","branches":[{"when":1,"then_value":2}],"default":3,"dimension_filter":4})).unwrap();
        let mut links = Vec::new();
        e.map_links(true, &mut |id, _| {
            links.push(id);
            Ok(id + 10)
        })
        .unwrap();
        assert_eq!(links, vec![1, 2, 3, 4]);
        assert_eq!(e.to_value()["default"], 13);
        let mut e=Expression::from_value(json!({"tag":"in_query","value":1,"candidate":2,"candidate_source":{"tag":"group","dimensions":[3],"input":{"tag":"unit"}}})).unwrap();
        let mut links = Vec::new();
        e.map_links(true, &mut |id, _| {
            links.push(id);
            Ok(id)
        })
        .unwrap();
        assert_eq!(links, vec![1, 2, 3]);
        let mut e = Expression::from_value(
            json!({"tag":"struct","name":"s","named_fields":[{"name":"x","value":4}]}),
        )
        .unwrap();
        let mut links = Vec::new();
        e.map_links(false, &mut |id, _| {
            links.push(id);
            Ok(id)
        })
        .unwrap();
        assert_eq!(links, vec![4]);
    }
}

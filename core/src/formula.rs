//! Canonical typed formula nodes. JSON is a transport representation only.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
pub type Id = usize;
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Plan,
    Name,
    Value,
    Operator,
    Left,
    Right,
    Operand,
    Arguments,
    Branches,
    Default,
    Candidates,
    Candidate,
    CandidateSource,
    Parameter,
    Metric,
    Dimensions,
    MetricSource,
    PartitionBy,
    OrderBy,
    By,
    Other,
    Limit,
    InputSource,
    Values,
    Alternatives,
    Parent,
    Identity,
    Target,
    Key,
    ValueSource,
    FieldName,
    NamedFields,
    Origin,
    FieldParent,
    DimensionFilter,
    Description,
    ValueType,
    ValueKind,
    MetricType,
    Kind,
    Inverse,
    Negated,
    Nonfinite,
    Asof,
    SourceType,
    TargetPlan,
}
/// Closed SQL operators: transport data can never inject arbitrary SQL tokens.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Operator {
    #[serde(rename = "+")]
    Add,
    #[serde(rename = "-")]
    Subtract,
    #[serde(rename = "*")]
    Multiply,
    #[serde(rename = "/")]
    Divide,
    #[serde(rename = "%")]
    Modulo,
    #[serde(rename = "||")]
    Concat,
    #[serde(rename = "=")]
    Equal,
    #[serde(rename = "<>")]
    NotEqual,
    #[serde(rename = "<")]
    Less,
    #[serde(rename = "<=")]
    LessEqual,
    #[serde(rename = ">")]
    Greater,
    #[serde(rename = ">=")]
    GreaterEqual,
    #[serde(rename = "AND")]
    And,
    #[serde(rename = "OR")]
    Or,
    #[serde(rename = "NOT")]
    Not,
}
impl Operator {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Subtract => "-",
            Self::Multiply => "*",
            Self::Divide => "/",
            Self::Modulo => "%",
            Self::Concat => "||",
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::Less => "<",
            Self::LessEqual => "<=",
            Self::Greater => ">",
            Self::GreaterEqual => ">=",
            Self::And => "AND",
            Self::Or => "OR",
            Self::Not => "NOT",
        }
    }
}
impl std::ops::Deref for Operator {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl std::fmt::Display for Operator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum FormulaSource {
    Runtime { _runtime: u64 },
    Stored { source_id: u64 },
    Data(crate::model::Source),
}
impl FormulaSource {
    fn map_links(
        &mut self,
        f: &mut impl FnMut(Id, &str) -> Result<Id, String>,
    ) -> Result<(), String> {
        fn source(
            s: &mut crate::model::Source,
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
        operator: Operator,
        left: Id,
        right: Id,
    },
    #[serde(rename = "compare")]
    Compare {
        #[serde(flatten)]
        meta: Metadata,
        operator: Operator,
        left: Id,
        right: Id,
    },
    #[serde(rename = "boolean")]
    Boolean {
        #[serde(flatten)]
        meta: Metadata,
        operator: Operator,
        left: Id,
        right: Id,
    },
    #[serde(rename = "unary")]
    Unary {
        #[serde(flatten)]
        meta: Metadata,
        operator: Operator,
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
        identity: Option<crate::model::Physical>,
        target: crate::model::Physical,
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
        let node: Self =
            serde_json::from_value(value).map_err(|e| format!("invalid formula: {e}"))?;
        node.validate()?;
        Ok(node)
    }
    pub(crate) fn validate(&self) -> Result<(), String> {
        use Operator as O;
        let valid_operator = match self {
            Self::Binary { operator, .. } => matches!(
                operator,
                O::Add | O::Subtract | O::Multiply | O::Divide | O::Modulo | O::Concat
            ),
            Self::Compare { operator, .. } => matches!(
                operator,
                O::Equal | O::NotEqual | O::Less | O::LessEqual | O::Greater | O::GreaterEqual
            ),
            Self::Boolean { operator, .. } => matches!(operator, O::And | O::Or),
            Self::Unary { operator, .. } => matches!(operator, O::Subtract | O::Not),
            _ => true,
        };
        if !valid_operator {
            return Err(format!("invalid {} formula operator", self.tag()));
        }
        if let Self::Call { name, .. }
        | Self::Aggregate { name, .. }
        | Self::Window { name, .. }
        | Self::Parameter { name, .. } = self
        {
            let mut bytes = name.bytes();
            if !bytes
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                || !bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                return Err(format!("invalid {} SQL name", self.tag()));
            }
        }
        Ok(())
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
    pub fn value(&self, key: Field) -> Value {
        match (self, key) {
            (Self::Field { plan, .. }, Field::Plan) => json!(plan),
            (Self::Field { name, .. }, Field::Name) => json!(name),
            (Self::Literal { value, .. }, Field::Value) => json!(value),
            (Self::Parameter { name, .. }, Field::Name) => json!(name),
            (Self::Binary { operator, .. }, Field::Operator) => json!(operator),
            (Self::Binary { left, .. }, Field::Left) => json!(left),
            (Self::Binary { right, .. }, Field::Right) => json!(right),
            (Self::Compare { operator, .. }, Field::Operator) => json!(operator),
            (Self::Compare { left, .. }, Field::Left) => json!(left),
            (Self::Compare { right, .. }, Field::Right) => json!(right),
            (Self::Boolean { operator, .. }, Field::Operator) => json!(operator),
            (Self::Boolean { left, .. }, Field::Left) => json!(left),
            (Self::Boolean { right, .. }, Field::Right) => json!(right),
            (Self::Unary { operator, .. }, Field::Operator) => json!(operator),
            (Self::Unary { operand, .. }, Field::Operand) => json!(operand),
            (Self::Call { name, .. }, Field::Name) => json!(name),
            (Self::Call { arguments, .. }, Field::Arguments) => json!(arguments),
            (Self::Coalesce { arguments, .. }, Field::Arguments) => json!(arguments),
            (Self::Case { branches, .. }, Field::Branches) => json!(branches),
            (Self::Case { default, .. }, Field::Default) => json!(default),
            (Self::In { value, .. }, Field::Value) => json!(value),
            (Self::In { candidates, .. }, Field::Candidates) => json!(candidates),
            (Self::InQuery { value, .. }, Field::Value) => json!(value),
            (Self::InQuery { candidate, .. }, Field::Candidate) => json!(candidate),
            (
                Self::InQuery {
                    candidate_source, ..
                },
                Field::CandidateSource,
            ) => json!(candidate_source),
            (Self::NullCheck { value, .. }, Field::Value) => json!(value),
            (Self::RangeContains { parameter, .. }, Field::Parameter) => json!(parameter),
            (Self::RangeContains { value, .. }, Field::Value) => json!(value),
            (Self::Aggregate { name, .. }, Field::Name) => json!(name),
            (Self::Aggregate { metric, .. }, Field::Metric) => json!(metric),
            (Self::Aggregate { dimensions, .. }, Field::Dimensions) => json!(dimensions),
            (Self::Aggregate { metric_source, .. }, Field::MetricSource) => json!(metric_source),
            (Self::Window { name, .. }, Field::Name) => json!(name),
            (Self::Window { metric, .. }, Field::Metric) => json!(metric),
            (Self::Window { arguments, .. }, Field::Arguments) => json!(arguments),
            (Self::Window { partition_by, .. }, Field::PartitionBy) => json!(partition_by),
            (Self::Window { order_by, .. }, Field::OrderBy) => json!(order_by),
            (Self::Cube { value, .. }, Field::Value) => json!(value),
            (Self::GroupingFlag { value, .. }, Field::Value) => json!(value),
            (Self::Top { value, .. }, Field::Value) => json!(value),
            (Self::Top { by, .. }, Field::By) => json!(by),
            (Self::Top { other, .. }, Field::Other) => json!(other),
            (Self::Top { limit, .. }, Field::Limit) => json!(limit),
            (Self::Top { input_source, .. }, Field::InputSource) => json!(input_source),
            (Self::Pair { values, .. }, Field::Values) => json!(values),
            (Self::ValueUnion { alternatives, .. }, Field::Alternatives) => json!(alternatives),
            (Self::Relation { parent, .. }, Field::Parent) => json!(parent),
            (Self::Relation { identity, .. }, Field::Identity) => json!(identity),
            (Self::Relation { target, .. }, Field::Target) => json!(target),
            (Self::MetricRelation { parent, .. }, Field::Parent) => json!(parent),
            (Self::MetricRelation { key, .. }, Field::Key) => json!(key),
            (Self::MetricRelation { value, .. }, Field::Value) => json!(value),
            (Self::MetricRelation { value_source, .. }, Field::ValueSource) => json!(value_source),
            (Self::Record { plan, .. }, Field::Plan) => json!(plan),
            (Self::Property { parent, .. }, Field::Parent) => json!(parent),
            (Self::Property { name, .. }, Field::Name) => json!(name),
            (Self::Struct { name, .. }, Field::Name) => json!(name),

            (Self::Unused { name, .. }, Field::Name) => json!(name),
            (Self::Group { dimensions, .. }, Field::Dimensions) => json!(dimensions),
            _ => match key {
                Field::Plan => json!(self.meta().plan),
                Field::FieldName => json!(self.meta().field_name),
                Field::NamedFields => json!(self.meta().named_fields),
                Field::Name => json!(self.meta().name),
                Field::Origin => json!(self.meta().origin),
                Field::FieldParent => json!(self.meta().field_parent),
                Field::DimensionFilter => json!(self.meta().dimension_filter),
                Field::Description => json!(self.meta().description),
                Field::ValueType => json!(self.meta().value_type),
                Field::ValueKind => json!(self.meta().value_kind),
                Field::MetricType => json!(self.meta().metric_type),
                Field::Kind => json!(self.meta().kind),
                Field::Inverse => json!(self.meta().inverse),
                Field::Negated => json!(self.meta().negated),
                Field::Nonfinite => json!(self.meta().nonfinite),
                Field::Asof => json!(self.meta().asof),
                Field::SourceType => json!(self.meta().source_type),
                Field::TargetPlan => json!(self.meta().target_plan),
                _ => Value::Null,
            },
        }
    }
    pub fn flag(&self, key: Field) -> bool {
        match key {
            Field::Inverse => self.meta().inverse.unwrap_or(false),
            Field::Negated => self.meta().negated.unwrap_or(false),
            Field::Nonfinite => self.meta().nonfinite.unwrap_or(false),
            _ => false,
        }
    }
    pub fn id(&self, key: Field) -> Result<Id, String> {
        match (self, key) {
            (Self::Field { plan, .. }, Field::Plan) => Some(*plan),
            (Self::Binary { left, .. }, Field::Left) => Some(*left),
            (Self::Binary { right, .. }, Field::Right) => Some(*right),
            (Self::Compare { left, .. }, Field::Left) => Some(*left),
            (Self::Compare { right, .. }, Field::Right) => Some(*right),
            (Self::Boolean { left, .. }, Field::Left) => Some(*left),
            (Self::Boolean { right, .. }, Field::Right) => Some(*right),
            (Self::Unary { operand, .. }, Field::Operand) => Some(*operand),
            (Self::Case { default, .. }, Field::Default) => Some(*default),
            (Self::In { value, .. }, Field::Value) => Some(*value),
            (Self::InQuery { value, .. }, Field::Value) => Some(*value),
            (Self::InQuery { candidate, .. }, Field::Candidate) => Some(*candidate),
            (Self::NullCheck { value, .. }, Field::Value) => Some(*value),
            (Self::RangeContains { parameter, .. }, Field::Parameter) => Some(*parameter),
            (Self::RangeContains { value, .. }, Field::Value) => Some(*value),
            (Self::Aggregate { metric, .. }, Field::Metric) => Some(*metric),
            (Self::Window { metric, .. }, Field::Metric) => Some(*metric),
            (Self::Cube { value, .. }, Field::Value) => Some(*value),
            (Self::GroupingFlag { value, .. }, Field::Value) => Some(*value),
            (Self::Top { value, .. }, Field::Value) => Some(*value),
            (Self::Top { by, .. }, Field::By) => Some(*by),
            (Self::Top { other, .. }, Field::Other) => Some(*other),
            (Self::Relation { parent, .. }, Field::Parent) => Some(*parent),
            (Self::MetricRelation { parent, .. }, Field::Parent) => Some(*parent),
            (Self::MetricRelation { key, .. }, Field::Key) => Some(*key),
            (Self::MetricRelation { value, .. }, Field::Value) => Some(*value),
            (Self::Record { plan, .. }, Field::Plan) => Some(*plan),
            (Self::Property { parent, .. }, Field::Parent) => Some(*parent),
            _ => match key {
                Field::Plan => self.meta().plan,
                Field::Origin => self.meta().origin,
                Field::FieldParent => self.meta().field_parent,
                Field::DimensionFilter => self.meta().dimension_filter,
                Field::TargetPlan => self.meta().target_plan,
                _ => None,
            },
        }
        .ok_or_else(|| format!("{} formula has no {key:?} reference", self.tag()))
    }
    pub fn ids(&self, key: Field) -> Vec<Id> {
        match (self, key) {
            (Self::Call { arguments, .. }, Field::Arguments) => arguments.clone(),
            (Self::Coalesce { arguments, .. }, Field::Arguments) => arguments.clone(),
            (Self::In { candidates, .. }, Field::Candidates) => candidates.clone(),
            (Self::Aggregate { dimensions, .. }, Field::Dimensions) => dimensions.clone(),
            (Self::Window { arguments, .. }, Field::Arguments) => arguments.clone(),
            (Self::Window { partition_by, .. }, Field::PartitionBy) => partition_by.clone(),
            (Self::Window { order_by, .. }, Field::OrderBy) => order_by.clone(),
            (Self::Pair { values, .. }, Field::Values) => values.clone(),
            (Self::ValueUnion { alternatives, .. }, Field::Alternatives) => alternatives.clone(),
            (Self::Group { dimensions, .. }, Field::Dimensions) => dimensions.clone(),
            _ => Vec::new(),
        }
    }
    pub fn text(&self, key: Field) -> Result<&str, String> {
        match (self, key) {
            (Self::Field { name, .. }, Field::Name) => Some(name.as_str()),
            (Self::Parameter { name, .. }, Field::Name) => Some(name.as_str()),
            (Self::Binary { operator, .. }, Field::Operator) => Some(operator.as_str()),
            (Self::Compare { operator, .. }, Field::Operator) => Some(operator.as_str()),
            (Self::Boolean { operator, .. }, Field::Operator) => Some(operator.as_str()),
            (Self::Unary { operator, .. }, Field::Operator) => Some(operator.as_str()),
            (Self::Call { name, .. }, Field::Name) => Some(name.as_str()),
            (Self::Aggregate { name, .. }, Field::Name) => Some(name.as_str()),
            (Self::Window { name, .. }, Field::Name) => Some(name.as_str()),
            (Self::Property { name, .. }, Field::Name) => Some(name.as_str()),
            (Self::Struct { name, .. }, Field::Name) => Some(name.as_str()),
            (Self::Unused { name, .. }, Field::Name) => Some(name.as_str()),
            _ => match key {
                Field::Description => Some(self.meta().description.as_deref().unwrap_or("")),
                Field::ValueType => Some(self.meta().value_type.as_deref().unwrap_or("")),
                Field::ValueKind => Some(self.meta().value_kind.as_deref().unwrap_or("")),
                Field::MetricType => Some(self.meta().metric_type.as_deref().unwrap_or("")),
                Field::Kind => Some(self.meta().kind.as_deref().unwrap_or("")),
                Field::Asof => Some(self.meta().asof.as_deref().unwrap_or("")),
                Field::FieldName => Some(self.meta().field_name.as_deref().unwrap_or("")),
                Field::Name => Some(self.meta().name.as_deref().unwrap_or("")),
                _ => None,
            },
        }
        .ok_or_else(|| format!("{} formula has no {key:?} text", self.tag()))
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
    pub fn add(&mut self, node: Expression) -> Result<usize, String> {
        node.validate()?;
        let id = if self.global_ids {
            crate::allocate()? as usize
        } else {
            self.next
        };
        self.next = id + 1;
        self.nodes.insert(id, node);
        Ok(id)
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
            json!({"tag":"binary","operator":"+ (SELECT secret) +","left":1,"right":2}),
            json!({"tag":"binary","operator":"NOT","left":1,"right":2}),
            json!({"tag":"call","name":"x) FROM secret --","arguments":[]}),
            json!({"tag":"parameter","name":"value; SELECT secret"}),
            json!({"tag":"field","plan":1,"name":"id","typo":true}),
        ] {
            assert!(Expression::from_value(v).is_err());
        }
        assert!(
            Expression::from_value(json!({"tag":"field","plan":1,"name":"id","origin":9})).is_ok()
        );
    }
    #[test]
    fn absent_required_references_are_errors_and_optional_metadata_stays_optional() {
        let node = Expression::from_value(json!({"tag":"literal","value":1})).unwrap();
        assert!(node.id(Field::Left).is_err());
        assert!(node.id(Field::Plan).is_err());
        assert!(node.text(Field::Operator).is_err());
        assert!(node.meta().plan.is_none());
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

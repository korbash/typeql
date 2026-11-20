//! Canonical typed formula nodes. JSON is a transport representation only.
use crate::{datum::Datum, storage_kind::StorageKind};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::json;
use serde_json::Value;
use std::collections::BTreeMap;
pub type Id = usize;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Aggregate {
    Sum,
    Avg,
    Min,
    Max,
    Count,
    Uniq,
}

impl Aggregate {
    pub(crate) fn from_method(method: crate::operations::Method) -> Result<Self, crate::CoreError> {
        use crate::operations::Method;
        match method {
            Method::Sum => Ok(Self::Sum),
            Method::Avg => Ok(Self::Avg),
            Method::Min => Ok(Self::Min),
            Method::Max => Ok(Self::Max),
            Method::Count => Ok(Self::Count),
            Method::Uniq => Ok(Self::Uniq),
            _ => Err("expected an aggregate method".into()),
        }
    }

    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Sum => "SUM",
            Self::Avg => "AVG",
            Self::Min => "MIN",
            Self::Max => "MAX",
            Self::Count | Self::Uniq => "COUNT",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Window {
    RowNumber,
    Lag,
}

impl Window {
    pub(crate) fn from_method(method: crate::operations::Method) -> Result<Self, crate::CoreError> {
        use crate::operations::Method;
        match method {
            Method::RowNumber => Ok(Self::RowNumber),
            Method::Lag => Ok(Self::Lag),
            _ => Err("expected a window method".into()),
        }
    }

    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::RowNumber => "ROW_NUMBER",
            Self::Lag => "LAG",
        }
    }
}
/// Closed SQL operators: transport data can never inject arbitrary SQL tokens.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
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
    #[serde(rename = "||", alias = "..")]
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
impl std::fmt::Display for Operator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(untagged)]
pub enum FormulaSource {
    Data(Box<crate::model::Source>),
}
impl FormulaSource {
    pub(crate) fn source(&self) -> &crate::model::Source {
        let Self::Data(source) = self;
        source
    }

    #[cfg(test)]
    fn map_links(
        &mut self,
        f: &mut impl FnMut(Id, &str) -> Result<Id, crate::CoreError>,
    ) -> Result<(), crate::CoreError> {
        fn source(
            s: &mut crate::model::Source,
            f: &mut impl FnMut(Id, &str) -> Result<Id, crate::CoreError>,
        ) -> Result<(), crate::CoreError> {
            match s {
                crate::model::Source::Group {
                    input,
                    dimensions,
                    dimension_filter,
                    ..
                } => {
                    for id in dimensions {
                        *id = f(*id, "dimensions")?;
                    }
                    if let Some(id) = dimension_filter {
                        *id = f(*id, "dimension_filter")?;
                    }
                    source(input, f)?;
                }
                crate::model::Source::Filter {
                    input,
                    dimension_filter,
                    ..
                } => {
                    *dimension_filter = f(*dimension_filter, "dimension_filter")?;
                    source(input, f)?;
                }
                _ => {}
            }
            Ok(())
        }
        let Self::Data(s) = self;
        source(s, f)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AsofFallback {
    None,
    Next,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(bound(deserialize = "E: Deserialize<'de>, P: Deserialize<'de>, S: Deserialize<'de>"))]
pub struct Metadata<E = Id, P = Id, S = FormulaSource> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<P>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_fields: Option<Vec<NamedField<E>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<E>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_parent: Option<E>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension_filter: Option<E>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_kind: Option<StorageKind>,
    /// Nominal identity of a scalar projection, attached during SQL lowering.
    #[serde(skip)]
    pub fact_domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric_type: Option<StorageKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inverse: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonfinite: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asof: Option<AsofFallback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_type: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_plan: Option<P>,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Branch<E = Id> {
    pub when: E,
    pub then_value: E,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct NamedField<E = Id> {
    pub name: String,
    pub value: E,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Expression<E = Id, P = Id, S = FormulaSource> {
    #[serde(flatten)]
    pub kind: ExpressionKind<E, P, S>,
    #[serde(flatten)]
    pub meta: Metadata<E, P, S>,
}

impl<'de, E, P, S> Deserialize<'de> for Expression<E, P, S>
where
    E: Deserialize<'de>,
    P: Deserialize<'de>,
    S: Deserialize<'de>,
{
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(bound(
            deserialize = "E: Deserialize<'de>, P: Deserialize<'de>, S: Deserialize<'de>"
        ))]
        struct Flat<E, P, S> {
            #[serde(flatten)]
            kind: ExpressionKind<E, P, S>,
            #[serde(flatten)]
            meta: Metadata<E, P, S>,
        }

        let Flat { kind, mut meta } = Flat::deserialize(deserializer)?;
        // The flattened tagged body borrows fields before metadata is decoded.
        // A field supplied by the body still belongs to that body alone.
        if matches!(kind, ExpressionKind::Field { .. }) {
            meta.plan = None;
        }
        if matches!(
            kind,
            ExpressionKind::Field { .. }
                | ExpressionKind::Parameter { .. }
                | ExpressionKind::Call { .. }
                | ExpressionKind::Aggregate { .. }
                | ExpressionKind::Window { .. }
                | ExpressionKind::Property { .. }
        ) {
            meta.name = None;
        }
        Ok(Self { kind, meta })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(
    tag = "tag",
    bound(deserialize = "E: Deserialize<'de>, P: Deserialize<'de>, S: Deserialize<'de>")
)]
pub enum ExpressionKind<E = Id, P = Id, S = FormulaSource> {
    #[serde(rename = "field")]
    Field { plan: P, name: String },
    #[serde(rename = "literal")]
    Literal {
        #[serde(default)]
        value: Datum,
    },
    #[serde(rename = "null")]
    Null {},
    #[serde(rename = "parameter")]
    Parameter { name: String },
    #[serde(rename = "binary")]
    Binary {
        operator: Operator,
        left: E,
        right: E,
    },
    #[serde(rename = "compare")]
    Compare {
        operator: Operator,
        left: E,
        right: E,
    },
    #[serde(rename = "boolean")]
    Boolean {
        operator: Operator,
        left: E,
        right: E,
    },
    #[serde(rename = "unary")]
    Unary { operator: Operator, operand: E },
    #[serde(rename = "call")]
    Call {
        name: String,
        #[serde(default)]
        arguments: Vec<E>,
    },
    #[serde(rename = "coalesce")]
    Coalesce {
        #[serde(default)]
        arguments: Vec<E>,
    },
    #[serde(rename = "case")]
    Case {
        #[serde(default)]
        branches: Vec<Branch<E>>,
        default: E,
    },
    #[serde(rename = "in")]
    In {
        value: E,
        #[serde(default)]
        candidates: Vec<E>,
    },
    #[serde(rename = "in_query")]
    InQuery {
        value: E,
        candidate: E,
        candidate_source: S,
    },
    #[serde(rename = "null_check")]
    NullCheck { value: E },
    #[serde(rename = "range_contains")]
    RangeContains { parameter: E, value: E },
    #[serde(rename = "aggregate")]
    Aggregate {
        name: Aggregate,
        metric: E,
        #[serde(default)]
        dimensions: Vec<E>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metric_source: Option<S>,
    },
    #[serde(rename = "window")]
    Window {
        name: Window,
        metric: E,
        #[serde(default)]
        arguments: Vec<E>,
        #[serde(default)]
        partition_by: Vec<E>,
        #[serde(default)]
        order_by: Vec<E>,
    },
    #[serde(rename = "cube")]
    Cube { value: E },
    #[serde(rename = "cube_axis")]
    CubeAxis {
        row: E,
        index: usize,
        projection: crate::model::CubeProjection,
    },
    #[serde(rename = "cube_level")]
    CubeLevel {
        row: E,
        roles: Vec<crate::model::CubeRole>,
    },
    #[serde(rename = "grouping_flag")]
    GroupingFlag { value: E },
    #[serde(rename = "top")]
    Top {
        value: E,
        by: E,
        other: E,
        limit: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_source: Option<S>,
    },
    #[serde(rename = "pair")]
    Pair {
        #[serde(default)]
        values: Vec<E>,
    },
    #[serde(rename = "metric_relation")]
    MetricRelation {
        parent: E,
        key: E,
        value: E,
        value_source: S,
    },
    #[serde(rename = "property")]
    Property { parent: E, name: String },
    #[serde(rename = "group")]
    Group {
        #[serde(default)]
        dimensions: Vec<E>,
    },
}
impl<E, P, S> Default for Metadata<E, P, S> {
    fn default() -> Self {
        Self {
            plan: None,
            field_name: None,
            named_fields: None,
            name: None,
            origin: None,
            field_parent: None,
            dimension_filter: None,
            description: None,
            value_type: None,
            value_kind: None,
            fact_domain: None,
            metric_type: None,
            inverse: None,
            negated: None,
            nonfinite: None,
            asof: None,
            source_type: None,
            target_plan: None,
        }
    }
}
impl<E, P, S> Metadata<E, P, S> {
    fn try_map_refs<E2, P2, S2>(
        self,
        expression: &mut impl FnMut(E) -> Result<E2, crate::CoreError>,
        map_plan: &mut impl FnMut(P) -> Result<P2, crate::CoreError>,
        source: &mut impl FnMut(S) -> Result<S2, crate::CoreError>,
    ) -> Result<Metadata<E2, P2, S2>, crate::CoreError> {
        Ok(Metadata {
            plan: self.plan.map(&mut *map_plan).transpose()?,
            field_name: self.field_name,
            named_fields: self
                .named_fields
                .map(|fields| {
                    fields
                        .into_iter()
                        .map(|f| {
                            Ok(NamedField {
                                name: f.name,
                                value: expression(f.value)?,
                            })
                        })
                        .collect::<Result<Vec<_>, crate::CoreError>>()
                })
                .transpose()?,
            name: self.name,
            origin: self.origin.map(&mut *expression).transpose()?,
            field_parent: self.field_parent.map(&mut *expression).transpose()?,
            dimension_filter: self.dimension_filter.map(&mut *expression).transpose()?,
            description: self.description,
            value_type: self.value_type,
            value_kind: self.value_kind,
            fact_domain: self.fact_domain,
            metric_type: self.metric_type,
            inverse: self.inverse,
            negated: self.negated,
            nonfinite: self.nonfinite,
            asof: self.asof,
            source_type: self.source_type.map(&mut *source).transpose()?,
            target_plan: self.target_plan.map(&mut *map_plan).transpose()?,
        })
    }
}
impl<E, P, S> Metadata<E, P, S> {
    fn visit_refs<'a>(
        &'a self,
        expression: &mut impl FnMut(&'a E) -> Result<(), crate::CoreError>,
        map_plan: &mut impl FnMut(&'a P) -> Result<(), crate::CoreError>,
        source: &mut impl FnMut(&'a S) -> Result<(), crate::CoreError>,
    ) -> Result<(), crate::CoreError> {
        for value in [&self.origin, &self.field_parent, &self.dimension_filter]
            .into_iter()
            .flatten()
        {
            expression(value)?;
        }
        for value in [&self.plan, &self.target_plan].into_iter().flatten() {
            map_plan(value)?;
        }
        if let Some(fields) = &self.named_fields {
            for field in fields {
                expression(&field.value)?;
            }
        }
        if let Some(value) = &self.source_type {
            source(value)?;
        }
        Ok(())
    }
}
// Each variant declares its reference fields once, in their traversal order.
macro_rules! expression_fields {
    ($walk:ident($($parameters:tt)*)) => {
        $walk!(($($parameters)*);
            Field { plan: plan, name: data },
            Literal { value: data },
            Null {},
            Parameter { name: data },
            Binary { operator: data, left: expr, right: expr },
            Compare { operator: data, left: expr, right: expr },
            Boolean { operator: data, left: expr, right: expr },
            Unary { operator: data, operand: expr },
            Call { name: data, arguments: exprs },
            Coalesce { arguments: exprs },
            Case { branches: branches, default: expr },
            In { value: expr, candidates: exprs },
            InQuery { value: expr, candidate: expr, candidate_source: source },
            NullCheck { value: expr },
            RangeContains { parameter: expr, value: expr },
            Aggregate { name: data, metric: expr, dimensions: exprs, metric_source: optional_source },
            Window { name: data, metric: expr, arguments: exprs, partition_by: exprs, order_by: exprs },
            Cube { value: expr },
            CubeAxis { row: expr, index: data, projection: data },
            CubeLevel { row: expr, roles: data },
            GroupingFlag { value: expr },
            Top { value: expr, by: expr, other: expr, limit: data, input_source: optional_source },
            Pair { values: exprs },
            MetricRelation { parent: expr, key: expr, value: expr, value_source: source },
            Property { parent: expr, name: data },
            Group { dimensions: exprs },
        )
    };
}

macro_rules! walk_variants {
    (($node:expr, $field_op:ident $context:tt); $($variant:ident { $($field:ident: $role:ident),* }),* $(,)?) => {
        match $node {
            $(ExpressionKind::$variant { $($field),* } => {
                $($field_op!($role, $field, $context);)*
            })*
        }
    };
}

macro_rules! map_variants {
    (($node:expr, $expr:ident, $plan:ident, $source:ident); $($variant:ident { $($field:ident: $role:ident),* }),* $(,)?) => {
        match $node {
            $(ExpressionKind::$variant { $($field),* } => ExpressionKind::$variant {
                $($field: map_field!($role, $field, $expr, $plan, $source),)*
            }),*
        }
    };
}
macro_rules! map_field {
    (data, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $v
    };
    (expr, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $e($v)?
    };
    (exprs, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $v.into_iter()
            .map(&mut *$e)
            .collect::<Result<Vec<_>, _>>()?
    };
    (plan, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $p($v)?
    };
    (source, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $s($v)?
    };
    (optional_source, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $v.map(&mut *$s).transpose()?
    };
    (branches, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $v.into_iter()
            .map(|b| {
                Ok(Branch {
                    when: $e(b.when)?,
                    then_value: $e(b.then_value)?,
                })
            })
            .collect::<Result<Vec<_>, crate::CoreError>>()?
    };
}
macro_rules! visit_field {
    (data, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        let _ = $v;
    };
    (expr, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        $e($v)?
    };
    (exprs, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        for v in $v {
            $e(v)?;
        }
    };
    (plan, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        $p($v)?
    };
    (source, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        $s($v)?
    };
    (optional_source, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        for v in $v.iter() {
            $s(v)?;
        }
    };
    (branches, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        for b in $v {
            $e(&b.when)?;
            $e(&b.then_value)?;
        }
    };
}
#[cfg(test)]
macro_rules! link_field {
    (data, $v:ident, ($f:ident, $sources:ident)) => {
        let _ = $v;
    };
    (plan, $v:ident, ($f:ident, $sources:ident)) => {
        let _ = $v;
    };
    (expr, $v:ident, ($f:ident, $sources:ident)) => {
        *$v = $f(*$v, stringify!($v))?;
    };
    (exprs, $v:ident, ($f:ident, $sources:ident)) => {
        for v in $v {
            *v = $f(*v, stringify!($v))?;
        }
    };
    (source, $v:ident, ($f:ident, $sources:ident)) => {
        if $sources {
            $v.map_links($f)?;
        }
    };
    (optional_source, $v:ident, ($f:ident, $sources:ident)) => {
        if $sources {
            for v in $v.iter_mut() {
                v.map_links($f)?;
            }
        }
    };
    (branches, $v:ident, ($f:ident, $sources:ident)) => {
        for b in $v {
            b.when = $f(b.when, "when")?;
            b.then_value = $f(b.then_value, "then_value")?;
        }
    };
}
impl<E, P, S> Expression<E, P, S> {
    pub(crate) fn meta_mut(&mut self) -> &mut Metadata<E, P, S> {
        &mut self.meta
    }
    pub(crate) fn try_map_refs<E2, P2, S2>(
        self,
        expression: &mut impl FnMut(E) -> Result<E2, crate::CoreError>,
        plan: &mut impl FnMut(P) -> Result<P2, crate::CoreError>,
        source: &mut impl FnMut(S) -> Result<S2, crate::CoreError>,
    ) -> Result<Expression<E2, P2, S2>, crate::CoreError> {
        let meta = self.meta.try_map_refs(expression, plan, source)?;
        let kind = self.kind.try_map_refs(expression, plan, source)?;
        Ok(Expression { meta, kind })
    }
    pub(crate) fn visit_refs<'a>(
        &'a self,
        expression: &mut impl FnMut(&'a E) -> Result<(), crate::CoreError>,
        plan: &mut impl FnMut(&'a P) -> Result<(), crate::CoreError>,
        source: &mut impl FnMut(&'a S) -> Result<(), crate::CoreError>,
    ) -> Result<(), crate::CoreError> {
        self.meta.visit_refs(expression, plan, source)?;
        self.kind.visit_refs(expression, plan, source)?;
        Ok(())
    }
}

impl<E, P, S> ExpressionKind<E, P, S> {
    pub(crate) fn try_map_refs<E2, P2, S2>(
        self,
        expression: &mut impl FnMut(E) -> Result<E2, crate::CoreError>,
        plan: &mut impl FnMut(P) -> Result<P2, crate::CoreError>,
        source: &mut impl FnMut(S) -> Result<S2, crate::CoreError>,
    ) -> Result<ExpressionKind<E2, P2, S2>, crate::CoreError> {
        Ok(expression_fields!(map_variants(
            self, expression, plan, source
        )))
    }

    pub(crate) fn visit_refs<'a>(
        &'a self,
        expression: &mut impl FnMut(&'a E) -> Result<(), crate::CoreError>,
        plan: &mut impl FnMut(&'a P) -> Result<(), crate::CoreError>,
        source: &mut impl FnMut(&'a S) -> Result<(), crate::CoreError>,
    ) -> Result<(), crate::CoreError> {
        expression_fields!(walk_variants(self, visit_field(expression, plan, source)));
        Ok(())
    }
}

impl Expression {
    pub fn tag(&self) -> &'static str {
        match &self.kind {
            ExpressionKind::Field { .. } => "field",
            ExpressionKind::Literal { .. } => "literal",
            ExpressionKind::Null { .. } => "null",
            ExpressionKind::Parameter { .. } => "parameter",
            ExpressionKind::Binary { .. } => "binary",
            ExpressionKind::Compare { .. } => "compare",
            ExpressionKind::Boolean { .. } => "boolean",
            ExpressionKind::Unary { .. } => "unary",
            ExpressionKind::Call { .. } => "call",
            ExpressionKind::Coalesce { .. } => "coalesce",
            ExpressionKind::Case { .. } => "case",
            ExpressionKind::In { .. } => "in",
            ExpressionKind::InQuery { .. } => "in_query",
            ExpressionKind::NullCheck { .. } => "null_check",
            ExpressionKind::RangeContains { .. } => "range_contains",
            ExpressionKind::Aggregate { .. } => "aggregate",
            ExpressionKind::Window { .. } => "window",
            ExpressionKind::Cube { .. } => "cube",
            ExpressionKind::CubeAxis { .. } => "cube_axis",
            ExpressionKind::CubeLevel { .. } => "cube_level",
            ExpressionKind::GroupingFlag { .. } => "grouping_flag",
            ExpressionKind::Top { .. } => "top",
            ExpressionKind::Pair { .. } => "pair",
            ExpressionKind::MetricRelation { .. } => "metric_relation",
            ExpressionKind::Property { .. } => "property",
            ExpressionKind::Group { .. } => "group",
        }
    }
    pub(crate) fn meta(&self) -> &Metadata {
        &self.meta
    }
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("typed expression serializes")
    }
    pub fn from_value(value: Value) -> Result<Self, crate::CoreError> {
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
            "cube_axis" => &["row", "index", "projection"],
            "cube_level" => &["row", "roles"],
            "grouping_flag" => &["value"],
            "top" => &["value", "by", "other", "limit", "input_source"],
            "pair" => &["values"],
            "metric_relation" => &["parent", "key", "value", "value_source"],
            "property" => &["parent", "name"],
            "group" => &["dimensions"],
            _ => return Err(format!("unknown formula variant {tag}").into()),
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
            "inverse",
            "negated",
            "nonfinite",
            "asof",
            "source_type",
            "target_plan",
        ];
        for key in fields.keys() {
            if key != "tag" && !allowed.contains(&key.as_str()) && !META.contains(&key.as_str()) {
                return Err(format!("unknown {tag} formula field {key}").into());
            }
        }
        let node: Self = serde_json::from_value(value)
            .map_err(|e| crate::CoreError::Invalid(format!("invalid formula: {e}")))?;
        node.validate()?;
        Ok(node)
    }
    pub(crate) fn validate(&self) -> Result<(), crate::CoreError> {
        use Operator as O;
        let valid_operator = match &self.kind {
            ExpressionKind::Binary { operator, .. } => matches!(
                operator,
                O::Add | O::Subtract | O::Multiply | O::Divide | O::Modulo | O::Concat
            ),
            ExpressionKind::Compare { operator, .. } => matches!(
                operator,
                O::Equal | O::NotEqual | O::Less | O::LessEqual | O::Greater | O::GreaterEqual
            ),
            ExpressionKind::Boolean { operator, .. } => matches!(operator, O::And | O::Or),
            ExpressionKind::Unary { operator, .. } => matches!(operator, O::Subtract | O::Not),
            _ => true,
        };
        if !valid_operator {
            return Err(format!("invalid {} formula operator", self.tag()).into());
        }
        if let ExpressionKind::Call { name, .. } | ExpressionKind::Parameter { name, .. } =
            &self.kind
        {
            let mut bytes = name.bytes();
            if !bytes
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                || !bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                return Err(format!("invalid {} SQL name", self.tag()).into());
            }
        }
        Ok(())
    }
    #[cfg(test)]
    fn map_links(
        &mut self,
        sources: bool,
        f: &mut impl FnMut(Id, &str) -> Result<Id, crate::CoreError>,
    ) -> Result<(), crate::CoreError> {
        expression_fields!(walk_variants(&mut self.kind, link_field(f, sources)));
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
/// Expression indices belong to a single closed SQL graph.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Expressions {
    nodes: BTreeMap<usize, Expression>,
    next: usize,
}
impl Expressions {
    pub(crate) fn standalone() -> Self {
        Self {
            nodes: BTreeMap::new(),
            next: 1,
        }
    }
    pub fn get(&self, id: usize) -> Option<&Expression> {
        self.nodes.get(&id)
    }
    pub fn add(&mut self, node: Expression) -> Result<usize, crate::CoreError> {
        node.validate()?;
        let id = self.next;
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
        assert!(Expression::from_value(json!({"tag":"binary","operator":"+","right":1})).is_err());
        assert!(node.meta().plan.is_none());
    }
    #[test]
    fn fields_and_call_names_are_not_duplicated_in_metadata_on_reload() {
        let node =
            Expression::from_value(json!({"tag":"field","plan":1,"name":"id","origin":9})).unwrap();
        assert!(node.meta.plan.is_none() && node.meta.name.is_none());
        assert_eq!(
            node.to_value(),
            json!({"tag":"field","plan":1,"name":"id","origin":9})
        );
        let call =
            Expression::from_value(json!({"tag":"call","name":"round","arguments":[1]})).unwrap();
        let decoded: Expression =
            serde_json::from_str(&serde_json::to_string(&call).unwrap()).unwrap();
        assert!(decoded.meta.name.is_none());
        assert_eq!(decoded.to_value(), call.to_value());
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
            json!({"tag":"call","name":"tuple","arguments":[],"named_fields":[{"name":"x","value":4}]}),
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

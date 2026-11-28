//! Canonical typed formula nodes. JSON is a transport representation only.
use crate::{datum::Datum, storage_kind::StorageKind};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::json;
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
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AsofFallback {
    None,
    Next,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct ParameterType {
    pub(crate) carrier: ParameterCarrier,
    pub(crate) nullable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub(crate) enum ParameterCarrier {
    Sdk(String),
    Declared(crate::semantic_plan::identity::NominalDeclKey),
    Primitive(StorageKind),
}

impl std::fmt::Display for ParameterType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match &self.carrier {
            ParameterCarrier::Sdk(name) => name.as_str(),
            ParameterCarrier::Declared(key) => key.name.as_str(),
            ParameterCarrier::Primitive(kind) => match kind {
                StorageKind::Number => "Number",
                StorageKind::Boolean => "Bool",
                StorageKind::String => "String",
                StorageKind::DateTime => "Time",
                StorageKind::Date => "Date",
                StorageKind::Time => "TimeOfDay",
                StorageKind::Null => "Null",
                kind => kind.as_str(),
            },
        };
        f.write_str(name)?;
        if self.nullable && name != "Null" {
            f.write_str(" | Null")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct ProductField {
    pub position: usize,
    pub keyed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub(crate) enum ValueShape {
    Roles(Vec<String>),
    Domain(crate::model::FactDomain),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(bound(deserialize = "E: Deserialize<'de>, P: Deserialize<'de>, S: Deserialize<'de>"))]
pub struct Metadata<E = Id, P = Id, S = Box<crate::model::Source>> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<P>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_fields: Option<Vec<NamedField<E>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension_filter: Option<E>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_type: Option<ParameterType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) physical_type: Option<crate::model::PhysicalType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) product_field: Option<ProductField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) shape: Option<ValueShape>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) display_kinds: Vec<StorageKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric_type: Option<StorageKind>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negated: bool,
    /// Ordered logical branches impose their reachability on SQL lookup keys.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ordered_case: bool,
    /// The branches of a `case` that the planner keeps on the facts of each
    /// recovered part, by part binding: the branch index and whether its
    /// condition holds on every fact of the part
    /// (`sql::planner::reads::case_branches`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) part_branches: Option<PartBranches>,
    /// The binding proves that a vertical table stores this whole population.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inner_join: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nonfinite: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asof: Option<AsofFallback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_type: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_plan: Option<P>,
}
/// Branches of a `case` kept on each part: `(branch index, always holds)`.
pub(crate) type PartBranches = BTreeMap<String, Vec<(usize, bool)>>;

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
pub struct Expression<E = Id, P = Id, S = Box<crate::model::Source>> {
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
            #[serde(flatten)]
            remaining: BTreeMap<String, serde::de::IgnoredAny>,
        }

        let Flat {
            kind,
            mut meta,
            remaining,
        } = Flat::deserialize(deserializer)?;
        if let Some(field) = remaining
            .keys()
            .find(|field| *field != "tag" && !kind.includes_field(field))
        {
            return Err(serde::de::Error::custom(format!(
                "unknown {} formula field {field}",
                kind.tag()
            )));
        }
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
        let node = Self { kind, meta };
        node.validate().map_err(serde::de::Error::custom)?;
        Ok(node)
    }
}

impl<E, P, S> Default for Metadata<E, P, S> {
    fn default() -> Self {
        Self {
            plan: None,
            field_name: None,
            named_fields: None,
            name: None,
            dimension_filter: None,
            description: None,
            value_type: None,
            physical_type: None,
            product_field: None,
            shape: None,
            display_kinds: Vec::new(),
            metric_type: None,
            negated: false,
            ordered_case: false,
            part_branches: None,
            inner_join: false,
            nonfinite: false,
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
            dimension_filter: self.dimension_filter.map(&mut *expression).transpose()?,
            description: self.description,
            value_type: self.value_type,
            physical_type: self.physical_type,
            product_field: self.product_field,
            shape: self.shape,
            display_kinds: self.display_kinds,
            metric_type: self.metric_type,
            negated: self.negated,
            ordered_case: self.ordered_case,
            part_branches: self.part_branches,
            inner_join: self.inner_join,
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
        if let Some(value) = &self.dimension_filter {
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
macro_rules! map_field {
    (data, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $v
    };
    (expr, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $e($v)?
    };
    (optional_expr, $v:ident, $e:ident, $p:ident, $s:ident) => {
        $v.map(&mut *$e).transpose()?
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
    (optional_expr, $v:ident, ($e:ident, $p:ident, $s:ident)) => {
        if let Some(value) = $v {
            $e(value)?;
        }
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
// One declaration drives the wire tags, field validation and reference walks.
macro_rules! expression_kinds {
    ($($tag:literal => $variant:ident { $($(#[$attr:meta])* $field:ident: $ty:ty => $role:ident),* $(,)? }),* $(,)?) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
        #[serde(tag = "tag", bound(deserialize = "E: Deserialize<'de>, P: Deserialize<'de>, S: Deserialize<'de>"))]
        pub enum ExpressionKind<E = Id, P = Id, S = Box<crate::model::Source>> {
            $(#[serde(rename = $tag)] $variant { $($(#[$attr])* $field: $ty),* }),*
        }

        impl<E, P, S> ExpressionKind<E, P, S> {
            pub fn tag(&self) -> &'static str {
                match self { $(Self::$variant { .. } => $tag),* }
            }

            fn includes_field(&self, key: &str) -> bool {
                match self {
                    $(Self::$variant { .. } => false $(|| key == stringify!($field))*),*
                }
            }

            pub(crate) fn try_map_refs<E2, P2, S2>(
                self,
                expression: &mut impl FnMut(E) -> Result<E2, crate::CoreError>,
                plan: &mut impl FnMut(P) -> Result<P2, crate::CoreError>,
                source: &mut impl FnMut(S) -> Result<S2, crate::CoreError>,
            ) -> Result<ExpressionKind<E2, P2, S2>, crate::CoreError> {
                Ok(match self {
                    $(Self::$variant { $($field),* } => ExpressionKind::$variant {
                        $($field: map_field!($role, $field, expression, plan, source)),*
                    }),*
                })
            }

            pub(crate) fn visit_refs<'a>(
                &'a self,
                expression: &mut impl FnMut(&'a E) -> Result<(), crate::CoreError>,
                plan: &mut impl FnMut(&'a P) -> Result<(), crate::CoreError>,
                source: &mut impl FnMut(&'a S) -> Result<(), crate::CoreError>,
            ) -> Result<(), crate::CoreError> {
                match self {
                    $(Self::$variant { $($field),* } => {
                        $(visit_field!($role, $field, (expression, plan, source));)*
                    }),*
                }
                Ok(())
            }
        }
    };
}

expression_kinds! {
    "field" => Field { plan: P => plan, name: String => data },
    "literal" => Literal {
        #[serde(default)]
        value: Datum => data,
    },
    "null" => Null {},
    "unit" => Unit {},
    "parameter" => Parameter { name: String => data },
    "binary" => Binary {
        operator: Operator => data,
        left: E => expr,
        right: E => expr,
    },
    "compare" => Compare {
        operator: Operator => data,
        left: E => expr,
        right: E => expr,
    },
    "boolean" => Boolean {
        operator: Operator => data,
        left: E => expr,
        right: E => expr,
    },
    "unary" => Unary { operator: Operator => data, operand: E => expr },
    "call" => Call {
        name: String => data,
        #[serde(default)]
        arguments: Vec<E> => exprs,
    },
    "exact_key" => ExactKey { value: E => expr },
    "keyed_value" => KeyedValue { carrier: E => expr, key: E => expr },
    "top_key" => TopKey { ranked: E => expr },
    "coalesce" => Coalesce {
        #[serde(default)]
        arguments: Vec<E> => exprs,
    },
    "case" => Case {
        #[serde(default)]
        branches: Vec<Branch<E>> => branches,
        default: E => expr,
    },
    "in" => In {
        value: E => expr,
        #[serde(default)]
        candidates: Vec<E> => exprs,
    },
    "in_query" => InQuery {
        value: E => expr,
        candidate: E => expr,
        candidate_source: S => source,
    },
    "null_check" => NullCheck { value: E => expr },
    "range_contains" => RangeContains { parameter: E => expr, value: E => expr },
    "aggregate" => Aggregate {
        name: Aggregate => data,
        metric: E => expr,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_key: Option<E> => optional_expr,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metric_source: Option<S> => optional_source,
    },
    "window" => Window {
        name: Window => data,
        metric: E => expr,
        #[serde(default)]
        arguments: Vec<E> => exprs,
        #[serde(default)]
        partition_by: Vec<E> => exprs,
        #[serde(default)]
        order_by: Vec<E> => exprs,
    },
    "top" => Top {
        value: E => expr,
        by: E => expr,
        other: E => expr,
        limit: u64 => data,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_source: Option<S> => optional_source,
    },
    "metric_relation" => MetricRelation {
        parent: E => expr,
        key: E => expr,
        value: E => expr,
        value_source: S => source,
    },
    "property" => Property { parent: E => expr, name: String => data },
    "group" => Group {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_key: Option<E> => optional_expr,
    },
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

impl<E, P, S> Expression<E, P, S> {
    pub fn tag(&self) -> &'static str {
        self.kind.tag()
    }
    pub(crate) fn meta(&self) -> &Metadata<E, P, S> {
        &self.meta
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
    /// Rebind current-row fields to a projected population, leaving lookup
    /// scopes and their plans intact.
    pub(crate) fn rebind_fields(
        &mut self,
        roots: &[usize],
        from: usize,
        to: usize,
    ) -> Result<Vec<usize>, crate::CoreError> {
        use std::collections::{BTreeSet, HashMap};
        let mut work = roots.to_vec();
        let mut order = BTreeSet::new();
        while let Some(id) = work.pop() {
            if id == 0 || !order.insert(id) {
                continue;
            }
            let node = self.get(id).ok_or("missing projected expression")?;
            match &node.kind {
                ExpressionKind::MetricRelation { parent, .. }
                | ExpressionKind::InQuery { value: parent, .. } => work.push(*parent),
                _ => node.visit_refs(
                    &mut |child| {
                        work.push(*child);
                        Ok(())
                    },
                    &mut |_| Ok(()),
                    &mut |_| Ok(()),
                )?,
            }
        }
        let mut mapped = HashMap::new();
        for id in order {
            let original = self.get(id).ok_or("missing projected expression")?.clone();
            let mut replacement = original.clone();
            let remap = |child| mapped.get(&child).copied().unwrap_or(child);
            match &mut replacement.kind {
                ExpressionKind::MetricRelation { parent, .. }
                | ExpressionKind::InQuery { value: parent, .. } => *parent = remap(*parent),
                _ => {
                    replacement =
                        replacement.try_map_refs(&mut |child| Ok(remap(child)), &mut Ok, &mut Ok)?
                }
            }
            if let ExpressionKind::Field { plan, .. } = &mut replacement.kind {
                if *plan == from {
                    *plan = to;
                }
            }
            if replacement != original {
                mapped.insert(id, self.add(replacement)?);
            }
        }
        Ok(roots
            .iter()
            .map(|id| mapped.get(id).copied().unwrap_or(*id))
            .collect())
    }

    pub fn add(&mut self, node: Expression) -> Result<usize, crate::CoreError> {
        node.validate()?;
        let id = self.next;
        self.next = id + 1;
        self.nodes.insert(id, node);
        Ok(id)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, to_value};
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
            assert!(from_value::<Expression>(v).is_err());
        }
        for name in ["origin", "field_parent", "fact_domain"] {
            let mut field = json!({"tag":"field","plan":1,"name":"id"});
            field[name] = json!(9);
            assert_eq!(
                from_value::<Expression>(field).unwrap_err().to_string(),
                format!("unknown field formula field {name}")
            );
        }
    }
    #[test]
    fn absent_required_references_are_errors_and_optional_metadata_stays_optional() {
        let node = from_value::<Expression>(json!({"tag":"literal","value":1})).unwrap();
        assert!(
            from_value::<Expression>(json!({"tag":"binary","operator":"+","right":1})).is_err()
        );
        assert!(node.meta().plan.is_none());
    }
    #[test]
    fn fields_and_call_names_are_not_duplicated_in_metadata_on_reload() {
        let node = from_value::<Expression>(json!({"tag":"field","plan":1,"name":"id"})).unwrap();
        assert!(node.meta.plan.is_none() && node.meta.name.is_none());
        assert_eq!(
            to_value(&node).unwrap(),
            json!({"tag":"field","plan":1,"name":"id"})
        );
        let call =
            from_value::<Expression>(json!({"tag":"call","name":"round","arguments":[1]})).unwrap();
        let decoded: Expression =
            serde_json::from_str(&serde_json::to_string(&call).unwrap()).unwrap();
        assert!(decoded.meta.name.is_none());
        assert_eq!(to_value(&decoded).unwrap(), to_value(&call).unwrap());
    }

    #[test]
    fn one_walk_handles_branches_named_fields_and_source_dimensions() {
        let node = from_value::<Expression>(json!({"tag":"case","branches":[{"when":1,"then_value":2}],"default":3,"dimension_filter":4})).unwrap();
        let mut links = Vec::new();
        let mapped = node
            .try_map_refs(
                &mut |id| {
                    links.push(id);
                    Ok(id + 10)
                },
                &mut Ok,
                &mut Ok,
            )
            .unwrap();
        assert_eq!(links, vec![4, 1, 2, 3]);
        assert_eq!(to_value(&mapped).unwrap()["default"], 13);
        let node = from_value::<Expression>(json!({"tag":"in_query","value":1,"candidate":2,"candidate_source":{"tag":"group","group_key":3,"input":{"tag":"unit"}}})).unwrap();
        let mut links = Vec::new();
        let mut source_links = Vec::new();
        node.visit_refs(
            &mut |id| {
                links.push(*id);
                Ok(())
            },
            &mut |_| Ok(()),
            &mut |source| {
                source_links.extend_from_slice(source.dimensions());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(links, vec![1, 2]);
        assert_eq!(source_links, vec![3]);
        let node = from_value::<Expression>(json!({"tag":"call","name":"tuple","arguments":[],"named_fields":[{"name":"x","value":4}]})).unwrap();
        let mut links = Vec::new();
        node.visit_refs(
            &mut |id| {
                links.push(*id);
                Ok(())
            },
            &mut |_| Ok(()),
            &mut |_| Ok(()),
        )
        .unwrap();
        assert_eq!(links, vec![4]);
    }
}

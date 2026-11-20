//! Immutable, typed recipes for the cell graph. References remain in Formula.inputs.
use super::NameKey;
use crate::{
    formula::Operator,
    lua_boundary::{CallableKey, SetOperator},
    scope::FileScope,
    semantic_plan::{
        identity::{BaseIdentity, MetricDeclKey, NominalDeclKey},
        saved::SelectionCondition,
        LiteralKind, Type,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Operation {
    Set(SetRecipe),
    SetExpression {
        operator: SetOperator,
        fields: Vec<String>,
    },
    Dimension {
        declaration: NominalDeclKey,
        identity: Option<String>,
    },
    SourceField {
        key: MetricDeclKey,
        kind: FieldKind,
        unique: bool,
        unused: bool,
    },
    Formula {
        unique: bool,
        cube_measure: bool,
    },
    LiftLiteral,
    Literal(Datum),
    TypedLiteral {
        value: Datum,
        singleton: bool,
        duration: bool,
    },
    Member(Member),
    Interface(Interface),
    NamedValue {
        key: NameKey,
        condition: Option<SelectionCondition>,
    },
    MetricFamily {
        key: NameKey,
        groups: Option<BTreeMap<String, Vec<NameKey>>>,
    },
    Namespace(String),
    CodeExport(CallableKey),
    Composition(Vec<String>),
    Scope(FileScope),
    Binary {
        operator: Operator,
        operands: [Option<Scalar>; 2],
    },
    Unary(Operator),
    Call {
        method: Method,
        arguments: Vec<Argument>,
    },
    Case,
    OneOf,
    Product {
        pair: bool,
        named: bool,
        fields: Vec<Component>,
    },
    Defined,
    Fact,
    Witness,
    CubePopulation(Argument),
    CubeAxis(String),
    CubeLevel,
    CubeLevelOnKeys(BTreeSet<String>),
    ImplementationRead(String),
    ImplementationColumn(String),
    Error(String),
    #[cfg(test)]
    Fixture(String, Datum),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum SetRecipe {
    Base(BaseIdentity),
    Subset(NominalDeclKey),
    Node(crate::sets::Node<Option<usize>, Datum, SetKind>),
    Structural(Type),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SetKind {
    Empty,
    Any,
    Union,
    Intersection,
    Product,
    Literal,
    Refinement,
    Negate,
}
impl SetKind {
    pub(crate) fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag {
            "empty" => Self::Empty,
            "any" => Self::Any,
            "union" => Self::Union,
            "intersection" => Self::Intersection,
            "product" => Self::Product,
            "literal" => Self::Literal,
            "refinement" => Self::Refinement,
            "not" => Self::Negate,
            _ => return None,
        })
    }
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Any => "any",
            Self::Union => "union",
            Self::Intersection => "intersection",
            Self::Product => "product",
            Self::Literal => "literal",
            Self::Refinement => "refinement",
            Self::Negate => "not",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum FieldKind {
    Source,
    Identity,
    IdentityRepresentation,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct AccessScope {
    pub key: NameKey,
    pub qualified: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Member {
    pub name: Option<String>,
    pub scope: Option<AccessScope>,
    pub condition: Option<SelectionCondition>,
    pub projection: bool,
    pub path: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Interface {
    pub name: Option<String>,
    pub scope: AccessScope,
    pub condition: Option<SelectionCondition>,
    pub members: Vec<String>,
    pub paths: Vec<Vec<String>>,
}

impl Interface {
    pub(crate) fn new(scope: AccessScope) -> Self {
        Self {
            name: None,
            scope,
            condition: None,
            members: vec![],
            paths: vec![],
        }
    }
}

impl Operation {
    pub(crate) fn is_lookup(&self) -> bool {
        matches!(
            self,
            Self::Member(_) | Self::Interface(_) | Self::NamedValue { .. }
        )
    }

    pub(crate) fn condition(&self) -> Option<&SelectionCondition> {
        match self {
            Self::Member(member) => member.condition.as_ref(),
            Self::Interface(interface) => interface.condition.as_ref(),
            Self::NamedValue { condition, .. } => condition.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn set_condition(&mut self, value: Option<SelectionCondition>) {
        match self {
            Self::Member(member) => member.condition = value,
            Self::Interface(interface) => interface.condition = value,
            Self::NamedValue { condition, .. } => *condition = value,
            _ => unreachable!("selection condition on non-selection operation"),
        }
    }

    pub(crate) fn is_projection(&self) -> bool {
        matches!(
            self,
            Self::Member(Member {
                projection: true,
                ..
            })
        )
    }
}

/// A value literal retains numeric representation and ordered record keys.
/// The existing semantic expression and type kernels consume JSON literal leaves.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) enum Datum {
    #[default]
    Null,
    Boolean(bool),
    Integer(i64),
    Unsigned(u64),
    Number(f64),
    String(String),
    List(Vec<Datum>),
    Record(BTreeMap<String, Datum>),
}
impl From<serde_json::Value> for Datum {
    fn from(value: serde_json::Value) -> Self {
        use serde_json::Value;
        match value {
            Value::Null => Self::Null,
            Value::Bool(value) => Self::Boolean(value),
            Value::Number(value) => {
                if let Some(value) = value.as_i64() {
                    Self::Integer(value)
                } else if let Some(value) = value.as_u64() {
                    Self::Unsigned(value)
                } else {
                    Self::Number(value.as_f64().expect("JSON number"))
                }
            }
            Value::String(value) => Self::String(value),
            Value::Array(values) => Self::List(values.into_iter().map(Into::into).collect()),
            Value::Object(values) => Self::Record(
                values
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            ),
        }
    }
}
impl From<crate::lua_boundary::LuaDatum> for Datum {
    fn from(value: crate::lua_boundary::LuaDatum) -> Self {
        use crate::lua_boundary::{LuaDatum, LuaScalar};
        match value {
            LuaDatum::Null => Self::Null,
            LuaDatum::Scalar(LuaScalar::Boolean(value)) => Self::Boolean(value),
            LuaDatum::Scalar(LuaScalar::Integer(value)) => Self::Integer(value),
            LuaDatum::Scalar(LuaScalar::Number(value)) => Self::Number(value),
            LuaDatum::Scalar(LuaScalar::String(value)) => Self::String(value),
            LuaDatum::List(values) => Self::List(values.into_iter().map(Into::into).collect()),
            LuaDatum::Record(values) => Self::Record(
                values
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            ),
        }
    }
}
impl From<Datum> for serde_json::Value {
    fn from(value: Datum) -> Self {
        match value {
            Datum::Null => Self::Null,
            Datum::Boolean(value) => value.into(),
            Datum::Integer(value) => value.into(),
            Datum::Unsigned(value) => value.into(),
            Datum::Number(value) => value.into(),
            Datum::String(value) => value.into(),
            Datum::List(values) => Self::Array(values.into_iter().map(Into::into).collect()),
            Datum::Record(values) => Self::Object(
                values
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            ),
        }
    }
}
impl Datum {
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Integer(value) => Some(*value as f64),
            Self::Unsigned(value) => Some(*value as f64),
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn positive_integer(&self) -> Option<u64> {
        match self {
            Self::Integer(value) => u64::try_from(*value).ok(),
            Self::Unsigned(value) => Some(*value),
            Self::Number(value)
                if *value >= 1. && *value < u64::MAX as f64 && value.fract() == 0. =>
            {
                Some(*value as u64)
            }
            _ => None,
        }
        .filter(|value| *value > 0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Scalar {
    pub kind: LiteralKind,
    pub value: Datum,
}
impl From<&crate::lua_boundary::ScalarSyntax> for Scalar {
    fn from(syntax: &crate::lua_boundary::ScalarSyntax) -> Self {
        use crate::lua_boundary::ScalarKind;
        let kind = match syntax.kind {
            ScalarKind::Nil => LiteralKind::Null,
            ScalarKind::Boolean => LiteralKind::Boolean,
            ScalarKind::Number => LiteralKind::Number,
            ScalarKind::String => LiteralKind::String,
        };
        Self {
            kind,
            value: syntax.value.clone().map(Datum::from).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Argument {
    Input(usize),
    Dimension(usize),
    Scalar(Scalar),
    Table(BTreeMap<TableKey, Argument>),
}
impl Argument {
    pub(crate) const NULL: Self = Self::Scalar(Scalar {
        kind: LiteralKind::Null,
        value: Datum::Null,
    });

    pub(crate) fn input(&self) -> Option<usize> {
        match self {
            Self::Input(index) => Some(*index),
            _ => None,
        }
    }

    pub(crate) fn scalar(&self) -> Option<&Scalar> {
        match self {
            Self::Scalar(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn value(&self) -> Option<&Datum> {
        self.scalar().map(|scalar| &scalar.value)
    }

    pub(crate) fn table(&self) -> Option<&BTreeMap<TableKey, Self>> {
        match self {
            Self::Table(entries) => Some(entries),
            _ => None,
        }
    }

    pub(crate) fn option(&self, key: &str) -> Option<&Self> {
        self.table()?.get(&TableKey::Name(key.into()))
    }

    pub(crate) fn is_null(&self) -> bool {
        matches!(
            self,
            Self::Scalar(Scalar {
                kind: LiteralKind::Null,
                ..
            })
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum TableKey {
    Index(usize),
    Name(String),
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Component {
    pub name: Option<String>,
    pub value: Argument,
}

macro_rules! methods {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub(crate) enum Method {
            $($variant,)+
            RemovedApply,
        }
        impl Method {
            pub(crate) fn from_name(value: &str) -> Option<Self> {
                match value {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                }
            }
            pub(crate) fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                    Self::RemovedApply => "call",
                }
            }
        }
    }
}

methods! {
    Sum => "sum", Avg => "avg", Min => "min", Max => "max", Count => "count", Uniq => "uniq",
    Cube => "cube", Is => "is", IsNot => "is_not", Parameter => "parameter",
    At => "at", Asof => "asof", Inverse => "inverse", RowNumber => "row_number", Lag => "lag",
    Top => "top", Case => "case", Literal => "literal", AsType => "as_type", Filter => "filter",
    Contains => "contains", Coalesce => "coalesce", Choose => "choose", Eq => "eq", Ne => "ne",
    Lt => "lt", Lte => "lte", Gt => "gt", Gte => "gte", And => "and_", Or => "or_", Not => "not_",
    Round => "round", Lower => "lower", Upper => "upper", Floor => "floor", Ceil => "ceil",
    Abs => "abs", Substring => "substring", RegexpLike => "regexp_like", SplitPart => "split_part",
    Strip => "strip", ToString => "to_string", ToNumber => "to_number", ToBoolean => "to_boolean",
    ToDatetime => "to_datetime", ToDate => "to_date", ToTime => "to_time", ToSecond => "to_second",
    ToMinute => "to_minute", ToHour => "to_hour", ToDay => "to_day", ToWeek => "to_week",
    ToMonth => "to_month", ToQuarter => "to_quarter", ToYear => "to_year",
    ToTimezone => "to_timezone", Diff => "diff", InSeconds => "in_seconds", InMonths => "in_months",
}

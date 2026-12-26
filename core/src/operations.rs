//! Canonical builtin method descriptors. Lua binds implementations to these names.
use crate::formula::Operator;
use crate::history::Kind as HistoryKind;
use crate::read_model::{MethodDescription, MethodKind, MethodSignature};
use crate::semantic_plan::basic::Operation;
use std::collections::BTreeMap;
const GROUPS: &[(&str, bool, &[&str])] = &[
    (
        "typeql.symbol",
        false,
        &[
            Method::Parameter.name(),
            Method::AsType.name(),
            Method::Literal.name(),
            Method::Is.name(),
            Method::IsNot.name(),
        ],
    ),
    (
        "typeql.comparable",
        false,
        &[Method::Eq.name(), Method::Ne.name()],
    ),
    (
        "typeql.ordered",
        false,
        &[
            Method::Lt.name(),
            Method::Lte.name(),
            Method::Gt.name(),
            Method::Gte.name(),
            Method::Min.name(),
            Method::Max.name(),
        ],
    ),
    ("typeql.nullable", false, &[Method::Coalesce.name()]),
    (
        "typeql.boolean",
        true,
        &[
            Method::And.name(),
            Method::Or.name(),
            Method::Not.name(),
            Method::Choose.name(),
            Method::ToString.name(),
            Method::ToNumber.name(),
        ],
    ),
    (
        "typeql.number",
        true,
        &[
            Method::ToString.name(),
            Method::ToDatetime.name(),
            Method::Round.name(),
            Method::Floor.name(),
            Method::Ceil.name(),
            Method::Abs.name(),
        ],
    ),
    (
        "typeql.string",
        true,
        &[
            Method::Lower.name(),
            Method::Upper.name(),
            Method::Strip.name(),
            Method::Substring.name(),
            Method::RegexpLike.name(),
            Method::Contains.name(),
            Method::SplitPart.name(),
            Method::ToNumber.name(),
            Method::ToBoolean.name(),
            Method::ToDate.name(),
            Method::ToDatetime.name(),
            Method::ToTime.name(),
        ],
    ),
    (
        "typeql.datetime",
        true,
        &[
            Method::ToString.name(),
            Method::ToTimezone.name(),
            Method::ToSecond.name(),
            Method::ToMinute.name(),
            Method::ToHour.name(),
            Method::ToDay.name(),
            Method::ToWeek.name(),
            Method::ToDate.name(),
            Method::ToTime.name(),
            Method::ToMonth.name(),
            Method::ToQuarter.name(),
            Method::ToYear.name(),
            Method::Diff.name(),
            Method::Lag.name(),
        ],
    ),
    (
        "typeql.date",
        true,
        &[
            Method::ToString.name(),
            Method::ToDay.name(),
            Method::ToWeek.name(),
            Method::ToMonth.name(),
            Method::ToQuarter.name(),
            Method::ToYear.name(),
            Method::ToDatetime.name(),
            Method::Diff.name(),
            Method::Lag.name(),
        ],
    ),
    (
        "typeql.time",
        true,
        &[Method::ToString.name(), Method::ToHour.name()],
    ),
    ("typeql.month", true, &[]),
    ("typeql.second", true, &[]),
    ("typeql.minute", true, &[]),
    ("typeql.hour", true, &[]),
    ("typeql.day", true, &[]),
    ("typeql.week", true, &[]),
    ("typeql.quarter", true, &[]),
    ("typeql.year", true, &[Method::ToNumber.name()]),
    (
        "typeql.aggregate_any",
        false,
        &[Method::Count.name(), Method::Uniq.name(), Method::First.name()],
    ),
    (
        "typeql.aggregate_number",
        false,
        &[Method::Sum.name(), Method::Avg.name()],
    ),
    (
        "typeql.aggregate_boolean",
        false,
        &[Method::Sum.name(), Method::Min.name(), Method::Max.name()],
    ),
    ("typeql.invertible", false, &[Method::Inverse.name()]),
    ("typeql.dimension", false, &[Method::Top.name()]),
    (
        "typeql.window",
        false,
        &[Method::Lag.name(), Method::RowNumber.name()],
    ),
    ("typeql.record", false, &[Method::Count.name(), Method::First.name()]),
    ("typeql.row_transform", false, &[Method::Filter.name()]),
];
pub(crate) struct Methods<'a> {
    pub(crate) groups: &'a [String],
    pub(crate) shape: crate::model::MetricShape,
    pub(crate) storage: crate::storage_kind::StorageKind,
    pub(crate) dimension: bool,
    pub(crate) declare: bool,
    pub(crate) history: Option<HistoryKind>,
    pub(crate) temporal: Option<crate::temporal::Kind>,
}

#[derive(Clone, Copy)]
struct MethodGroup {
    name: &'static str,
    specific: bool,
    methods: &'static [&'static str],
}

impl Methods<'_> {
    fn groups(&self) -> impl Iterator<Item = MethodGroup> + '_ {
        use crate::model::MetricShape::*;
        self.groups.iter().filter_map(|group| {
            let &(name, specific, methods) = GROUPS.iter().find(|g| g.0 == group)?;
            let applicable = match name {
                "typeql.symbol" => true,
                "typeql.record" | "typeql.row_transform" => self.shape == Row,
                _ => self.shape == Scalar,
            };
            applicable.then_some(MethodGroup {
                name,
                specific,
                methods,
            })
        })
    }

    fn common(&self) -> impl Iterator<Item = Method> + '_ {
        use Method::*;
        let methods: &[Method] = if self.dimension {
            &[
                WithNamespace,
                RequireStorage,
                MaterializedAs,
                Defined,
                Is,
                IsNot,
                Case,
            ]
        } else {
            &[WithNamespace, Defined, Image, At, Asof, Is, IsNot]
        };
        // A slice can select its latest states, but only the complete
        // history can bind the incoming stream of all versions and deletions.
        let history: &[Method] = match self.history {
            Some(HistoryKind::History) => &[Changes, Current, Known],
            Some(HistoryKind::Filtered) => &[Current],
            _ => &[],
        };
        methods
            .iter()
            .chain(history)
            .copied()
            .chain(self.declare.then_some(Declare))
    }

    fn temporal(&self) -> &'static [&'static str] {
        let temporal: &[&str] = match self.temporal {
            Some(crate::temporal::Kind::Instant) => {
                const {
                    &[
                        Method::ToSecond.name(),
                        Method::ToMinute.name(),
                        Method::ToHour.name(),
                        Method::ToDay.name(),
                        Method::ToWeek.name(),
                        Method::ToMonth.name(),
                        Method::ToQuarter.name(),
                        Method::ToYear.name(),
                        Method::ToDatetime.name(),
                        Method::ToDate.name(),
                    ]
                }
            }
            Some(crate::temporal::Kind::Duration) => const { &[Method::InSeconds.name()] },
            _ => &[],
        };
        temporal
    }

    fn null_choice(&self) -> bool {
        self.shape == crate::model::MetricShape::Scalar
            && self.storage == crate::storage_kind::StorageKind::Null
    }

    pub(crate) fn describe(&self) -> (Vec<MethodDescription>, Vec<MethodDescription>) {
        let method = |name: &str, kind, group: &str, binding: bool| MethodDescription {
            name: name.into(),
            kind,
            capability: group.into(),
            capabilities: vec![group.into()],
            binding: binding.then(|| group.into()),
            description: None,
            signature: None,
        };
        let mut descriptors = BTreeMap::new();
        for MethodGroup {
            name: group,
            specific,
            methods,
        } in self.groups()
        {
            for &name in methods {
                let (entry, is_specific) = descriptors
                    .entry(name)
                    .or_insert_with(|| (method(name, MethodKind::Function, group, true), specific));
                if !entry
                    .capabilities
                    .iter()
                    .any(|capability| capability == group)
                {
                    entry.capabilities.push(group.into());
                }
                if specific {
                    *is_specific = true;
                    entry.capability = group.into();
                    entry.binding = Some(group.into());
                }
            }
        }
        if self.null_choice() {
            let name = Method::Choose.name();
            descriptors.insert(
                name,
                (
                    method(name, MethodKind::Function, "typeql.boolean", true),
                    true,
                ),
            );
        }
        if self.shape == crate::model::MetricShape::Scalar {
            let names: &[&str] = match self.storage {
                crate::storage_kind::StorageKind::Number => &["+", "-", "*", "/", "unary -"],
                crate::storage_kind::StorageKind::String => &[".."],
                _ => &[],
            };
            for &name in names {
                descriptors.insert(
                    name,
                    (
                        method(name, MethodKind::Operator, "typeql.operator", false),
                        false,
                    ),
                );
            }
        }
        for builtin in self.common() {
            let name = builtin.name();
            descriptors.entry(name).or_insert_with(|| {
                (
                    method(name, MethodKind::Function, "typeql.dimensions", false),
                    false,
                )
            });
        }
        for &name in self.temporal() {
            descriptors.entry(name).or_insert_with(|| {
                let mut entry = method(name, MethodKind::Function, "typeql.temporal", false);
                entry.description = Some("Preserves temporal precision.".into());
                (entry, true)
            });
        }
        let mut functions = Vec::new();
        let mut common = Vec::new();
        for (name, (mut entry, specific)) in descriptors {
            let signature = Method::from_name(name)
                .and_then(Method::display_signature)
                .map(|(result, min, max)| {
                    // Method arity excludes the receiver passed to the scalar call.
                    (
                        result,
                        min.saturating_sub(1),
                        if max == usize::MAX {
                            max
                        } else {
                            max.saturating_sub(1)
                        },
                    )
                });
            entry.signature = signature.map(|(result, min, max)| MethodSignature {
                result: result.into(),
                min_arguments: min,
                max_arguments: (max != usize::MAX).then_some(max),
            });
            if specific {
                functions.push(entry);
            } else {
                common.push(entry);
            }
        }
        (functions, common)
    }
}

/// Classifies the evaluator and lowering of every executable built-in method.
pub(crate) enum Evaluation {
    Aggregate,
    Membership,
    Parameter,
    Apply,
    Lookup,
    Identity,
    Window,
    Top,
    Case,
    Construction,
    /// `expr:with_inverse(f)` and its symbolic argument (semantics §5.4).
    Inverse,
    Basic(BasicMethod),
}
pub(crate) enum BasicMethod {
    Special,
    Operation(Operation),
    Contains,
    ToString,
    ToNumber,
}

type Signature = (&'static str, usize, usize);

#[derive(Clone, Copy)]
enum ResultKind {
    Expression,
    Dimension,
    Receiver,
}

#[derive(Clone, Copy)]
struct Construction {
    result: ResultKind,
    adapter: bool,
}

impl Construction {
    const EXPRESSION: Self = Self::call(ResultKind::Expression);

    const fn call(result: ResultKind) -> Self {
        Self {
            result,
            adapter: false,
        }
    }

    const fn adapter(result: ResultKind) -> Self {
        Self {
            result,
            adapter: true,
        }
    }
}

/// Describe native construction using static SDK capabilities only.
pub fn builtin_method_construction(
    name: &str,
    receiver_is_dimension: bool,
) -> (Option<&'static str>, bool) {
    let Some(method) = Method::from_name(name) else {
        // Unknown names still travel in ordinary call declarations for Rust diagnostics.
        return (None, false);
    };
    let construction = method.construction();
    let dimension = match construction.result {
        ResultKind::Expression => false,
        ResultKind::Dimension => true,
        ResultKind::Receiver => receiver_is_dimension,
    };
    (construction.adapter.then(|| method.name()), dimension)
}

/// A call of a plan expression as SQL reads it: the one table that names
/// the calls the engine writes into plans (`Expr::call`).
#[derive(Clone, Copy)]
pub(crate) enum SqlCall<'a> {
    Scalar(ScalarCall),
    /// The start of the `unit` period of a moment (in UTC with `utc`).
    Period {
        unit: &'a str,
        utc: bool,
    },
    /// The number of `unit` boundaries between two moments.
    DateDiff(&'a str),
}

impl<'a> SqlCall<'a> {
    pub(crate) fn from_name(name: &'a str) -> Option<Self> {
        if let Some(call) = ScalarCall::from_name(name) {
            return Some(Self::Scalar(call));
        }
        if let Some(unit) = name.strip_prefix("utc_period_") {
            return Some(Self::Period { unit, utc: true });
        }
        if let Some(unit) = name.strip_prefix("period_") {
            return Some(Self::Period { unit, utc: false });
        }
        name.strip_prefix("datediff_").map(Self::DateDiff)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ScalarOp {
    Function,
    /// A checked conversion using the named operation.
    Conversion,
    /// A number shown as text.
    NumberText,
    /// The text of a value (of a mixed carrier).
    Text,
    /// Whether a key is Unit.
    IsUnit,
    /// A value with a dynamic carrier.
    Variant,
    /// The name of the physical type of a value.
    TypeName,
    /// Whether a value is a product.
    IsProduct,
    Cast(crate::scalar::ScalarKind),
    Parse(crate::sets::TextParser),
    TryText(crate::sets::TextParser),
    ConvertTimezone,
    Tuple,
    FactKey,
    UtcDate,
    UtcWeek,
    AddSeconds,
    AddMonths,
    ElapsedSeconds,
}

macro_rules! builtins {
    (
        methods { $($method:ident => $name:literal, $evaluation:expr, $display:expr $(, $construction:expr)?;)* }
        scalar { $($scalar:ident => $call:expr, $result:literal, $min:expr, $max:expr, $op:expr;)* }
    ) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub(crate) enum Method { $(#[serde(rename = $name)] $method,)* }
        impl Method {
            pub(crate) fn from_name(name: &str) -> Option<Self> {
                if name == "id" || name.starts_with('@') { return None; }
                match name {
                    $($name => Some(Self::$method),)*
                    _ => None,
                }
            }
            pub(crate) const fn name(self) -> &'static str {
                match self {
                    $(Self::$method => $name,)*
                }
            }
            pub(crate) fn evaluator(self) -> Evaluation {
                match self {
                    $(Self::$method => $evaluation,)*
                }
            }
            fn construction(self) -> Construction {
                match self {
                    $(Self::$method => builtins!(@construction $($construction)?),)*
                }
            }
            fn display_signature(self) -> Option<Signature> {
                match self {
                    $(Self::$method => $display,)*
                }
            }
        }

        #[derive(Clone, Copy)]
        pub(crate) enum ScalarCall { $($scalar,)* }
        impl ScalarCall {
            pub(crate) fn from_name(name: &str) -> Option<Self> {
                const CALLS: &[(ScalarCall, &str)] = &[$((ScalarCall::$scalar, $call),)*];
                CALLS.iter().find_map(|(call, spelling)| (*spelling == name).then_some(*call))
            }
            pub(crate) fn signature(self) -> (&'static str, &'static str, usize, usize) {
                match self {
                    $(Self::$scalar => ($call, $result, $min, $max),)*
                }
            }
            pub(crate) fn operation(self) -> ScalarOp {
                match self {
                    $(Self::$scalar => $op,)*
                }
            }
        }
    };
    (@construction) => { Construction::EXPRESSION };
    (@construction $construction:expr) => { $construction };
}

use BasicMethod::{Operation as Direct, Special};
use Evaluation::Basic;
use Operator as O;

builtins! {
    methods {
        Sum => "sum", Evaluation::Aggregate, None;
        Avg => "avg", Evaluation::Aggregate, None;
        Min => "min", Evaluation::Aggregate, None;
        Max => "max", Evaluation::Aggregate, None;
        Count => "count", Evaluation::Aggregate, None;
        Uniq => "uniq", Evaluation::Aggregate, None;
        Is => "is", Evaluation::Membership, Some(("Bool", 1, usize::MAX));
        IsNot => "is_not", Evaluation::Membership, Some(("Bool", 1, usize::MAX));
        Parameter => "parameter", Evaluation::Parameter, None;
        At => "at", Evaluation::Apply, None;
        Asof => "asof", Evaluation::Lookup, None;
        Inverse => "inverse", Evaluation::Lookup, None;
        WithInverse => "with_inverse", Evaluation::Inverse, None, Construction::adapter(ResultKind::Expression);
        InverseValue => "inverse_value", Evaluation::Inverse, None, Construction::adapter(ResultKind::Expression);
        RowNumber => "row_number", Evaluation::Window, None;
        Lag => "lag", Evaluation::Window, None;
        Top => "top", Evaluation::Top, None;
        Case => "case", Evaluation::Case, None;
        Literal => "literal", Basic(Special), None;
        AsType => "as_type", Basic(Special), None;
        Filter => "filter", Basic(Special), Some(("receiver", 2, 2)), Construction::call(ResultKind::Receiver);
        Defined => "defined", Evaluation::Construction, Some(("dimension", 1, 1)), Construction::call(ResultKind::Dimension);
        Image => "image", Evaluation::Construction, Some(("dimension", 1, 2)), Construction::adapter(ResultKind::Dimension);
        Declare => "declare", Evaluation::Construction, Some(("metric", 3, 4)), Construction::adapter(ResultKind::Expression);
        WithNamespace => "with_namespace", Evaluation::Construction, Some(("receiver", 2, 2)), Construction::adapter(ResultKind::Receiver);
        RequireStorage => "require_storage", Evaluation::Construction, Some(("receiver", 1, 2)), Construction::adapter(ResultKind::Receiver);

        Changes => "changes", Evaluation::Construction, Some(("source", 2, 2)), Construction::adapter(ResultKind::Expression);
        MaterializedAs => "materialized_as", Evaluation::Construction, Some(("source", 2, 2)), Construction::adapter(ResultKind::Expression);
        Contains => "contains", Basic(BasicMethod::Contains), Some(ScalarCall::Contains.arity());
        Coalesce => "coalesce", Basic(Direct(Operation::Coalesce)), None;
        Choose => "choose", Basic(Direct(Operation::Choose)), None;
        Eq => "eq", Basic(Direct(Operation::Compare(O::Equal))), None;
        Ne => "ne", Basic(Direct(Operation::Compare(O::NotEqual))), None;
        Lt => "lt", Basic(Direct(Operation::Compare(O::Less))), None;
        Lte => "lte", Basic(Direct(Operation::Compare(O::LessEqual))), None;
        Gt => "gt", Basic(Direct(Operation::Compare(O::Greater))), None;
        Gte => "gte", Basic(Direct(Operation::Compare(O::GreaterEqual))), None;
        And => "and_", Basic(Direct(Operation::Boolean(O::And))), None;
        Or => "or_", Basic(Direct(Operation::Boolean(O::Or))), None;
        Not => "not_", Basic(Direct(Operation::Unary(O::Not))), None;
        Round => "round", Basic(Direct(Operation::Call(ScalarCall::Round))), Some(ScalarCall::Round.arity());
        Lower => "lower", Basic(Direct(Operation::Call(ScalarCall::Lower))), Some(ScalarCall::Lower.arity());
        Upper => "upper", Basic(Direct(Operation::Call(ScalarCall::Upper))), Some(ScalarCall::Upper.arity());
        Floor => "floor", Basic(Direct(Operation::Call(ScalarCall::Floor))), Some(ScalarCall::Floor.arity());
        Ceil => "ceil", Basic(Direct(Operation::Call(ScalarCall::Ceil))), Some(ScalarCall::Ceil.arity());
        Abs => "abs", Basic(Direct(Operation::Call(ScalarCall::Abs))), Some(ScalarCall::Abs.arity());
        Substring => "substring", Basic(Direct(Operation::Call(ScalarCall::Substring))), Some(ScalarCall::Substring.arity());
        RegexpLike => "regexp_like", Basic(Direct(Operation::Call(ScalarCall::RegexpLike))), Some(ScalarCall::RegexpLike.arity());
        SplitPart => "split_part", Basic(Direct(Operation::Call(ScalarCall::SplitPart))), Some(ScalarCall::SplitPart.arity());
        Strip => "strip", Basic(Direct(Operation::Call(ScalarCall::Trim))), None;
        ToString => "to_string", Basic(BasicMethod::ToString), None;
        ToNumber => "to_number", Basic(BasicMethod::ToNumber), Some(ScalarCall::ToNumber.arity());
        ToBoolean => "to_boolean", Basic(Direct(Operation::Call(ScalarCall::CastBoolean))), None;
        ToDatetime => "to_datetime", Basic(Special), None;
        ToDate => "to_date", Basic(Special), Some(ScalarCall::ToDate.arity());
        ToTime => "to_time", Basic(Special), Some(ScalarCall::ToTime.arity());
        ToSecond => "to_second", Basic(Special), None;
        ToMinute => "to_minute", Basic(Special), None;
        ToHour => "to_hour", Basic(Special), None;
        ToDay => "to_day", Basic(Special), None;
        ToWeek => "to_week", Basic(Special), None;
        ToMonth => "to_month", Basic(Special), None;
        ToQuarter => "to_quarter", Basic(Special), None;
        ToYear => "to_year", Basic(Special), None;
        ToTimezone => "to_timezone", Basic(Special), None;
        Diff => "diff", Basic(Special), None;
        InSeconds => "in_seconds", Basic(Special), None;
        InMonths => "in_months", Basic(Special), None;
        Known => "known", Evaluation::Construction, Some(("dimension", 1, 1)), Construction::adapter(ResultKind::Dimension);
        Current => "current", Evaluation::Construction, Some(("dimension", 1, 1)), Construction::adapter(ResultKind::Dimension);
        Guarantee => "guarantee", Evaluation::Construction, Some(("metric", 2, 2));
        Id => "id", Evaluation::Identity, None;
        IdType => "@id.type", Evaluation::Identity, None;
        KeyTuple => "@id.key", Evaluation::Identity, None;
        KeyPick => "@id.pick", Evaluation::Identity, None;
        KeyOrEmpty => "@id.optional", Evaluation::Identity, None;
        First => "first", Evaluation::Aggregate, None;
    }
    scalar {
        Round => "round", "Number", 1, 2, ScalarOp::Function;
        Lower => "lower", "String", 1, 1, ScalarOp::Function;
        Upper => "upper", "String", 1, 1, ScalarOp::Function;
        Trim => "trim", "String", 1, 1, ScalarOp::Function;
        Floor => "floor", "Number", 1, 1, ScalarOp::Function;
        Ceil => "ceil", "Number", 1, 1, ScalarOp::Function;
        Abs => "abs", "Number", 1, 1, ScalarOp::Function;
        Substring => "substring", "String", 2, 3, ScalarOp::Function;
        RegexpLike => "regexp_like", "Bool", 2, 3, ScalarOp::Function;
        SplitPart => "split_part", "String", 3, 3, ScalarOp::Function;
        Contains => "contains", "Bool", 2, 2, ScalarOp::Function;
        CastString => "cast_string", "String", 1, 1, ScalarOp::Cast(crate::scalar::ScalarKind::Text);
        NumberText => "number_text", "String", 1, 1, ScalarOp::NumberText;
        ToVarchar => "to_varchar", "String", 1, 2, ScalarOp::Text;
        ToNumber => "to_number", "Number", 1, 2, ScalarOp::Parse(crate::sets::TextParser::Number);
        YearNumber => "year_number", "Number", 1, 1, ScalarOp::Function;
        CastNumber => "cast_number", "Number", 1, 1, ScalarOp::Cast(crate::scalar::ScalarKind::Decimal);
        CastBoolean => "cast_boolean", "Bool", 1, 1, ScalarOp::Cast(crate::scalar::ScalarKind::Bool);
        ParseBoolean => "parse_boolean", "Bool", 1, 1, ScalarOp::Parse(crate::sets::TextParser::Bool);
        CastDate => "cast_date", "Date", 1, 1, ScalarOp::Cast(crate::scalar::ScalarKind::Date);
        CastTime => "cast_time", "TimeOfDay", 1, 1, ScalarOp::Cast(crate::scalar::ScalarKind::Time);
        CastTimestamp => "cast_timestamp", "Time", 1, 1, ScalarOp::Cast(crate::scalar::ScalarKind::Timestamp);
        ToDate => "to_date", "Date", 1, 2, ScalarOp::Parse(crate::sets::TextParser::Date);
        TryDateText => "try_date_text", "Date", 1, 1, ScalarOp::TryText(crate::sets::TextParser::Date);
        TryTimeText => "try_time_text", "TimeOfDay", 1, 1, ScalarOp::TryText(crate::sets::TextParser::TimeOfDay);
        TryTimestampText => "try_timestamp_text", "Time", 1, 1, ScalarOp::TryText(crate::sets::TextParser::Time);
        TryBooleanText => "try_boolean_text", "Bool", 1, 1, ScalarOp::TryText(crate::sets::TextParser::Bool);
        ToTime => "to_time", "TimeOfDay", 1, 2, ScalarOp::Parse(crate::sets::TextParser::TimeOfDay);
        ToDouble => "to_double", "Number", 1, 1, ScalarOp::Conversion;
        ToTimestampTz => "to_timestamp_tz", "Time", 1, 1, ScalarOp::Conversion;
        IsUnitKey => "is_unit_key", "Bool", 1, 1, ScalarOp::IsUnit;
        ToVariant => "to_variant", "", 1, 1, ScalarOp::Variant;
        TypeOf => "typeof", "String", 1, 1, ScalarOp::TypeName;
        IsArray => "is_array", "Bool", 1, 1, ScalarOp::IsProduct;
        Mod => "mod", "Number", 2, 2, ScalarOp::Function;
        Hour => "hour", "Number", 1, 1, ScalarOp::Function;
        ToTimestamp => "to_timestamp", "Time", 1, 2, ScalarOp::Parse(crate::sets::TextParser::Time);
        ConvertTimezone => "convert_timezone", "Time", 2, 2, ScalarOp::ConvertTimezone;
        Tuple => "tuple", "", 1, usize::MAX, ScalarOp::Tuple;
        FactKey => crate::model::FACT_KEY, "", 1, 1, ScalarOp::FactKey;
        UtcDate => "utc_date", "Time", 1, 1, ScalarOp::UtcDate;
        UtcWeek => "utc_week", "Time", 1, 1, ScalarOp::UtcWeek;
        AddSeconds => "add_elapsed_seconds", "Time", 2, 2, ScalarOp::AddSeconds;
        AddMonths => "add_calendar_months", "Time", 2, 2, ScalarOp::AddMonths;
        ElapsedSeconds => "elapsed_seconds", "Number", 2, 2, ScalarOp::ElapsedSeconds;
        IsInteger => "is_integer", "Bool", 1, 1, ScalarOp::Function;
    }
}

impl ScalarCall {
    fn arity(self) -> Signature {
        let (_, carrier, minimum, maximum) = self.signature();
        (carrier, minimum, maximum)
    }
}

#[cfg(test)]
#[test]
fn integer_test_is_internal_to_membership() {
    assert!(matches!(
        ScalarCall::from_name("is_integer"),
        Some(ScalarCall::IsInteger)
    ));
    assert!(Method::from_name("is_integer").is_none());
}

#[cfg(test)]
#[test]
fn dimension_completions_offer_defined_and_exclude_removed_methods() {
    let groups = ["typeql.symbol".into(), "typeql.row_transform".into()];
    let (specific, common) = Methods {
        groups: &groups,
        shape: crate::model::MetricShape::Row,
        storage: crate::storage_kind::StorageKind::Number,
        dimension: true,
        declare: false,
        history: None,
        temporal: None,
    }
    .describe();
    let names: Vec<_> = specific
        .iter()
        .chain(&common)
        .map(|method| method.name.as_str())
        .collect();
    assert!(!names.contains(&"id"), "id is a reserved field in {names:?}");
    assert!(names.contains(&"defined"), "missing defined in {names:?}");
    assert!(!names.contains(&"changes"), "unexpected changes in {names:?}");
    assert!(
        !names.contains(&"current"),
        "unexpected current in {names:?}"
    );
    assert!(
        names.contains(&"require_storage"),
        "missing require_storage in {names:?}"
    );
    assert!(!names.contains(&"from"), "unexpected from in {names:?}");
    assert!(Method::from_name("from").is_none());
    assert!(!names.contains(&"doc"), "unexpected doc in {names:?}");
    assert!(!names.contains(&"rename"), "unexpected rename in {names:?}");
}

#[cfg(test)]
#[test]
fn history_completion_describes_current_as_a_no_argument_dimension_method() {
    let (_, common) = Methods {
        groups: &[],
        shape: crate::model::MetricShape::Row,
        storage: crate::storage_kind::StorageKind::Record,
        dimension: true,
        declare: false,
        history: Some(HistoryKind::History),
        temporal: None,
    }
    .describe();
    let current = common
        .iter()
        .find(|method| method.name == "current")
        .unwrap();
    let signature = current.signature.as_ref().unwrap();
    assert_eq!(signature.result, "dimension");
    assert_eq!(signature.min_arguments, 0);
    assert_eq!(signature.max_arguments, Some(0));
    assert_eq!(
        builtin_method_construction("current", true),
        (Some("current"), true)
    );
}

#[cfg(test)]
#[test]
fn case_is_described_only_for_dimensions() {
    let groups = ["typeql.symbol".into()];
    for dimension in [true, false] {
        let (specific, common) = Methods {
            groups: &groups,
            shape: crate::model::MetricShape::Scalar,
            storage: crate::storage_kind::StorageKind::Number,
            dimension,
            declare: false,
            history: None,
            temporal: None,
        }
        .describe();
        assert_eq!(
            specific
                .iter()
                .chain(&common)
                .any(|method| method.name == "case"),
            dimension
        );
    }
}

//! Scalar operations at the Snowflake boundary.
use super::Sql;
use crate::formula::{Operator, Window};
use crate::model::PhysicalType as P;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum Literal {
    Boolean(bool),
    Integer(i128),
    Decimal(u64),
    Text(String),
}

impl Literal {
    pub(in crate::sql) fn physical(&self) -> P {
        match self {
            Self::Boolean(_) => P::Bool,
            Self::Integer(_) => P::Int,
            Self::Decimal(_) => P::Decimal,
            Self::Text(_) => P::Text,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum Call {
    Abs,
    ArraySize,
    Avg,
    Ceil,
    Contains,
    ConvertTimezone,
    Count,
    DateAdd,
    DateDiff,
    DateTrunc,
    DayOfWeekIso,
    Floor,
    Get,
    Grouping,
    Hour,
    IsArray,
    Length,
    Lower,
    Ltrim,
    Max,
    Mod,
    Min,
    NullIf,
    RegexpLike,
    Repeat,
    Replace,
    Round,
    Rtrim,
    SplitPart,
    Substr,
    Substring,
    Sum,
    ToChar,
    Trim,
    Typeof,
    Upper,
}

impl Call {
    pub(in crate::sql) fn physical(self, args: &[Sql]) -> P {
        match self {
            Self::ArraySize
            | Self::Count
            | Self::DateDiff
            | Self::DayOfWeekIso
            | Self::Grouping
            | Self::Hour
            | Self::Length => P::Int,
            Self::Avg | Self::Mod => P::Decimal,
            Self::Contains | Self::IsArray | Self::RegexpLike => P::Bool,
            Self::ConvertTimezone | Self::DateAdd | Self::DateTrunc => P::Timestamp,
            Self::Get => P::Variant,
            Self::Lower
            | Self::Ltrim
            | Self::Repeat
            | Self::Replace
            | Self::Rtrim
            | Self::SplitPart
            | Self::Substr
            | Self::Substring
            | Self::ToChar
            | Self::Trim
            | Self::Typeof
            | Self::Upper => P::Text,
            Self::Abs
            | Self::Ceil
            | Self::Floor
            | Self::Max
            | Self::Min
            | Self::NullIf
            | Self::Round
            | Self::Sum => args[0].physical(),
        }
    }
}

impl Call {
    pub(in crate::sql) fn aggregate(aggregate: crate::formula::Aggregate) -> Self {
        use crate::formula::Aggregate;
        match aggregate {
            Aggregate::Sum => Self::Sum,
            Aggregate::Avg => Self::Avg,
            Aggregate::Min => Self::Min,
            Aggregate::Max => Self::Max,
            Aggregate::Count | Aggregate::Uniq => Self::Count,
        }
    }

    pub(in crate::sql) fn from_semantic(name: &str) -> Option<Self> {
        Some(match name {
            "abs" => Self::Abs,
            "ceil" => Self::Ceil,
            "contains" => Self::Contains,
            "floor" => Self::Floor,
            "hour" => Self::Hour,
            "lower" => Self::Lower,
            "mod" => Self::Mod,
            "regexp_like" => Self::RegexpLike,
            "round" => Self::Round,
            "split_part" => Self::SplitPart,
            "substring" => Self::Substring,
            "trim" => Self::Trim,
            "upper" => Self::Upper,
            _ => return None,
        })
    }
}

impl Call {
    pub(in crate::sql) fn nullable(self, args: &[Sql]) -> bool {
        match self {
            Self::Count | Self::Grouping => false,
            Self::Avg | Self::Min | Self::Max | Self::Sum | Self::Get | Self::NullIf => true,
            _ => args.iter().any(Sql::nullable),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum Unary {
    Not,
    Negative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum Binary {
    Operator(Operator),
    NullSafe,
    Like,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum NativeOp {
    Call(Call),
    DistinctCount,
    CountRows,
    Parenthesized,
    Unary {
        op: Unary,
        wrapped: bool,
    },
    Binary {
        op: Binary,
        wrapped: bool,
    },
    // The conjunction/disjunction represents predicates with the same
    // operation, including lists produced by component-wise lowering.
    Predicates {
        and: bool,
        wrapped: bool,
    },
    In {
        wrapped: bool,
    },
    IsNull {
        negated: bool,
        wrapped: bool,
    },
    Case {
        simple: bool,
        fallback: bool,
    },
    Coalesce,
    Window {
        name: Option<Window>,
        arguments: usize,
        partition: usize,
        running: bool,
    },
    Order {
        ascending: bool,
        nulls_last: bool,
    },
    Cast(super::super::scalar::Cast),
}

impl NativeOp {
    pub(in crate::sql) fn may_raise(self) -> bool {
        match self {
            Self::Cast(cast) => cast.may_raise(),
            _ => false,
        }
    }

    pub(in crate::sql) fn physical(self, args: &[Sql]) -> P {
        match self {
            Self::Call(function) => function.physical(args),
            Self::Cast(cast) => cast.target(),
            Self::DistinctCount
            | Self::CountRows
            | Self::Window {
                name: Some(Window::RowNumber),
                ..
            } => P::Int,
            Self::Unary {
                op: Unary::Negative,
                ..
            }
            | Self::Parenthesized
            | Self::Window { .. }
            | Self::Order { .. } => args[0].physical(),
            Self::Binary {
                op: Binary::Operator(op),
                ..
            } => match op {
                Operator::Add | Operator::Subtract | Operator::Multiply | Operator::Modulo => {
                    args[0].physical().common(args[1].physical())
                }
                Operator::Divide => P::Decimal,
                Operator::Concat => P::Text,
                _ => P::Bool,
            },
            Self::Case { simple, fallback } => {
                let mut results = args[usize::from(simple)..].iter().skip(1).step_by(2);
                let kind = if fallback {
                    results
                        .next()
                        .map(Sql::physical)
                        .into_iter()
                        .chain(
                            args.last()
                                .filter(|arg| !arg.is_literal_null())
                                .map(Sql::physical),
                        )
                        .chain(results.map(Sql::physical))
                        .reduce(P::common)
                } else {
                    results.map(Sql::physical).reduce(P::common)
                };
                kind.unwrap_or(P::Text)
            }
            Self::Coalesce => args
                .iter()
                .filter(|arg| !arg.is_literal_null())
                .map(Sql::physical)
                .reduce(P::common)
                .unwrap_or(P::Text),
            _ => P::Bool,
        }
    }

    pub(in crate::sql) fn nullable(self, args: &[Sql]) -> bool {
        match self {
            Self::Call(function) => function.nullable(args),
            Self::IsNull { .. }
            | Self::DistinctCount
            | Self::CountRows
            | Self::Binary {
                op: Binary::NullSafe,
                ..
            }
            | Self::Window {
                name: Some(Window::RowNumber),
                ..
            } => false,
            Self::Coalesce => args.iter().all(Sql::nullable),
            Self::Case { simple, fallback } => {
                !fallback
                    || args.last().is_some_and(Sql::nullable)
                    || args[usize::from(simple)..]
                        .iter()
                        .skip(1)
                        .step_by(2)
                        .any(Sql::nullable)
            }
            Self::Cast(cast) => cast.nullable(args),
            Self::Window {
                name: Some(Window::Lag),
                ..
            } => true,
            Self::Window { name: None, .. } => args[0].nullable(),
            _ => args.iter().any(Sql::nullable),
        }
    }
}

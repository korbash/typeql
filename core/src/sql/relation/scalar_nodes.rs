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
    /// Whether SQL compares this literal exactly: two such literals of one
    /// kind are equal in SQL exactly when they are equal as nodes. A decimal
    /// is not (`0.0 = -0.0`, and `1 = 1.0` across kinds).
    pub(in crate::sql) fn exact(&self) -> bool {
        matches!(self, Self::Integer(_) | Self::Boolean(_) | Self::Text(_))
    }

    /// `self = other` in SQL when the literals alone decide it: both
    /// exactly compared and of one kind. The one owner of deciding an
    /// equality of literals.
    pub(in crate::sql) fn sql_equal(&self, other: &Self) -> Option<bool> {
        (self.exact() && std::mem::discriminant(self) == std::mem::discriminant(other))
            .then(|| self == other)
    }

    /// The SQL order of two literals when the literals alone decide it:
    /// integers and booleans. Text order depends on the collation.
    pub(in crate::sql) fn sql_order(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => Some(a.cmp(b)),
            (Self::Boolean(a), Self::Boolean(b)) => Some(a.cmp(b)),
            _ => None,
        }
    }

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
pub(in crate::sql) enum FormatMask {
    Date,
    Timestamp,
    Time,
}
impl FormatMask {
    pub(in crate::sql) fn text(self) -> &'static str {
        match self {
            Self::Date => "YYYY-MM-DD",
            Self::Timestamp => "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM",
            Self::Time => "HH24:MI:SS.FF9",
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
    Document(crate::sql::document::Op),
    Grouping,
    Hour,
    Year,
    IsArray,
    Length,
    Lower,
    Max,
    Mod,
    Min,
    NullIf,
    RegexpLike,
    Round,
    SplitPart,
    Substr,
    Substring,
    Sum,
    ToCharFixed(FormatMask),
    /// Escape display text as one JSON string, preserving SQL NULL.
    JsonQuote,
    Trim,
    Typeof,
    Upper,
    /// Strict test on a number. Membership maps its NULL result to false.
    IsInteger,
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
            | Self::Year
            | Self::Length => P::Int,
            Self::Avg | Self::Mod => P::Decimal,
            Self::Contains | Self::IsArray | Self::IsInteger | Self::RegexpLike => P::Bool,
            Self::ConvertTimezone | Self::DateAdd | Self::DateTrunc => P::Timestamp,
            Self::Get => P::Variant,
            Self::Document(op) => op.physical(),
            Self::Lower
            | Self::SplitPart
            | Self::Substr
            | Self::Substring
            | Self::ToCharFixed(_)
            | Self::JsonQuote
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
            "is_integer" => Self::IsInteger,
            "year_number" => Self::Year,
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
            Self::Document(crate::sql::document::Op::Kind | crate::sql::document::Op::Pack { .. }) => false,
            Self::Document(_) => true,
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
    /// Division by a nonzero literal: nothing to test.
    NonzeroDivision,
    /// Division by a divisor its type promises nonzero: total in SQL
    /// (`a / NULLIF(b, 0)`, so a row that is not a fact cannot make the
    /// query fail), and without `NULL` where the promise holds, as
    /// `CastMode::Proven` for a parse.
    PromisedDivision,
    NullSafe,
    /// Two refresh endpoints are interchangeable in subsequent formulas.
    /// Never use this stronger test for a join or for language equality.
    SameObservation,
}

impl Binary {
    pub(in crate::sql) fn may_raise(self, args: &[Sql]) -> bool {
        // Placement does not account for numeric overflow. A raw divisor
        // that is known nonzero (by type or literal) cannot reject a row.
        matches!(self, Self::Operator(Operator::Divide | Operator::Modulo))
            && !args.get(1).is_some_and(Sql::nonzero_literal)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum NativeOp {
    Call(Call),
    /// One observation followed by the order terms of its complete fact key.
    OrderedAggregate(Call),
    DistinctCount,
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
    pub(in crate::sql) fn may_raise(self, args: &[Sql]) -> bool {
        match self {
            Self::Cast(cast) => cast.formatted_may_raise(args.len()),
            // The built-in UTC normalization cannot reject a valid temporal
            // carrier. Other zones or text values still require a guard.
            Self::Call(Call::ConvertTimezone)
                if matches!(args, [zone, time]
                    if matches!(zone.constant(), Some(Literal::Text(zone)) if zone == "UTC")
                        && matches!(time.physical(), P::Date | P::Timestamp)) => false,
            Self::Binary { op, .. } => op.may_raise(args),
            Self::Call(call) | Self::OrderedAggregate(call) => match call {
                // Typed numeric ABS preserves the range of Snowflake NUMBER
                // (symmetric +/- 10^p-1) and floating point values.
                // These constant date/time masks are valid for their typed operands.
                Call::ToCharFixed(_) => false,
                // Document reads handle missing paths and malformed text
                // without raising, including outside a row inverse.
                Call::Document(op) => matches!(op, crate::sql::document::Op::Pack { .. }),
                Call::Abs
                | Call::SplitPart
                // Emitted with a supported constant part on DATE/TIMESTAMP;
                // unsupported TIME/date-part combinations are never emitted.
                | Call::DateTrunc
                | Call::DateDiff
                | Call::ArraySize
                | Call::Contains
                | Call::Count
                | Call::DayOfWeekIso
                | Call::Get
                | Call::Grouping
                | Call::Hour
                | Call::Year
                | Call::IsArray
                | Call::IsInteger
                | Call::Length
                | Call::Lower
                | Call::Max
                | Call::Min
                | Call::NullIf
                | Call::Substr
                | Call::Substring
                | Call::JsonQuote
                | Call::Trim
                | Call::Typeof
                | Call::Upper => false,
                Call::Floor | Call::Ceil | Call::Round => false,
                Call::Mod => Binary::Operator(Operator::Modulo).may_raise(args),
                // An unclassified operation is fallible; new calls cannot be
                // moved across evaluation guards without an explicit decision.
                _ => true,
            },
            Self::DistinctCount
            | Self::Parenthesized
            | Self::Predicates { .. }
            | Self::In { .. }
            | Self::IsNull { .. }
            | Self::Case { .. }
            | Self::Coalesce
            | Self::Window { .. }
            | Self::Order { .. } => false,
            Self::Unary { .. } => false,
        }
    }

    pub(in crate::sql) fn physical(self, args: &[Sql]) -> P {
        match self {
            Self::Call(function) | Self::OrderedAggregate(function) => function.physical(args),
            Self::Cast(cast) => cast.target(),
            Self::DistinctCount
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
            Self::Binary { op: Binary::NonzeroDivision | Binary::PromisedDivision, .. } => P::Decimal,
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
                let results = args[usize::from(simple)..].iter().skip(1).step_by(2);
                let kind = results
                    .chain(args.last().filter(|_| fallback))
                    .filter(|arg| !arg.is_literal_null())
                    .map(Sql::physical)
                    .reduce(P::common);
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
            Self::Call(function) | Self::OrderedAggregate(function) => function.nullable(args),
            Self::IsNull { .. }
            | Self::DistinctCount
            | Self::Binary {
                op: Binary::NullSafe | Binary::SameObservation,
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

//! Scalar carriers shared by column binding, projection and dialect lowering.
use super::relation::FormatMask;
use super::{Call, Guard, NativeOp, Result, ScalarCall, Sql, SqlSyntax, StorageKind};
use crate::formula::Operator;
pub(crate) use crate::model::PhysicalType;
use crate::semantic_plan::{dates::Unit, identity::BuiltinKind, Type};
use crate::sets::{Node, Predicate};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Conversion {
    Exact,
    Lossy,
    Fallible,
    Unsupported,
}

pub(crate) enum LogicalScalar<'a> {
    Type(&'a Type),
    Declared(StorageKind),
}

impl<'a> From<&'a Type> for LogicalScalar<'a> {
    fn from(value: &'a Type) -> Self {
        Self::Type(value)
    }
}

impl From<StorageKind> for LogicalScalar<'_> {
    fn from(value: StorageKind) -> Self {
        Self::Declared(value)
    }
}

impl PhysicalType {
    pub(crate) fn logical<'a>(value: impl Into<LogicalScalar<'a>>) -> Result<Self> {
        let kind = match value.into() {
            LogicalScalar::Declared(kind) => kind,
            LogicalScalar::Type(dtype) => {
                let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
                let kind = dtype.storage_kind()?;
                if kind == StorageKind::Number {
                    let integer =
                        Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
                    if dtype.subtype(&integer)? {
                        return Ok(Self::Int);
                    }
                }
                if kind == StorageKind::DateTime && date_only(&dtype) {
                    return Ok(Self::Date);
                }
                kind
            }
        };
        Ok(match kind {
            StorageKind::Boolean => Self::Bool,
            StorageKind::Number => Self::Decimal,
            StorageKind::String | StorageKind::Null => Self::Text,
            StorageKind::Date => Self::Date,
            StorageKind::DateTime => Self::Timestamp,
            StorageKind::Time => Self::Time,
            StorageKind::Any => Self::Variant,
            _ => return Err(format!("no SQL type for {kind}").into()),
        })
    }

    pub(crate) fn projection(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Int => "integer",
            Self::Decimal => "number",
            Self::Double => "double",
            Self::Text => "string",
            Self::Date => "date",
            Self::Timestamp => "datetime",
            Self::Time => "time",
            Self::Variant => "any",
        }
    }

    pub(super) fn variant_tag(self) -> &'static str {
        match self {
            Self::Int => "INTEGER",
            Self::Text => "VARCHAR",
            _ => self.name(),
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Bool => "BOOLEAN",
            Self::Int => "NUMBER(38,0)",
            Self::Decimal => "DECFLOAT",
            Self::Double => "DOUBLE",
            Self::Text => "VARCHAR",
            Self::Date => "DATE",
            Self::Timestamp => "TIMESTAMP_TZ",
            Self::Time => "TIME",
            Self::Variant => "VARIANT",
        }
    }

    pub(super) fn conversion(self, target: Self) -> Conversion {
        use Conversion::*;
        use PhysicalType::*;
        match (self, target) {
            (a, b) if a == b => Exact,
            (_, Variant) | (Int, Decimal) | (Date, Timestamp) | (Bool, Int | Decimal) => Exact,
            (Int | Decimal, Double) | (Decimal, Int) | (Timestamp, Date | Time) => Lossy,
            (Int | Decimal | Double | Bool | Date | Timestamp | Time | Variant, Text) => Exact,
            (Text | Variant, _) | (Double, Decimal | Int) | (Int | Decimal | Double, Bool) => {
                Fallible
            }
            _ => Unsupported,
        }
    }

    pub(super) fn common(self, other: Self) -> Self {
        match (self, other) {
            (left, right) if left == right => left,
            (Self::Int, Self::Decimal) | (Self::Decimal, Self::Int) => Self::Decimal,
            (Self::Date, Self::Timestamp) | (Self::Timestamp, Self::Date) => Self::Timestamp,
            _ => Self::Variant,
        }
    }
}

/// Conversion proofs belong to the operation that consumes them.
enum CastPolicy<'a> {
    Exact,
    Guarded(&'a Guard),
    Try,
    Checked,
    Explicit,
    /// The logical result has already been narrowed to Integer. The decimal
    /// operand is only its SQL carrier, for example FLOOR on a Decimal input.
    RefinedInteger(Option<&'a Guard>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum CastMode {
    Checked,
    GuardedChecked,
    Try,
    /// A parse the type promises: total in SQL (printed as `TRY`, so a row
    /// that is not a fact cannot make the query fail), and without `NULL`
    /// on facts, where the promise holds.
    Proven,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum CastFlavor {
    Standard,
    Decimal,
    Double,
    Date,
    Time,
    Timestamp,
    Text,
    Variant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) struct Cast {
    source: PhysicalType,
    target: PhysicalType,
    mode: CastMode,
    flavor: CastFlavor,
    refine_integer: bool,
    permits_loss: bool,
}

impl Cast {
    pub(in crate::sql) fn flavor(self) -> CastFlavor {
        self.flavor
    }

    pub(in crate::sql) fn mode(self) -> CastMode {
        self.mode
    }

    pub(in crate::sql) fn target(self) -> PhysicalType {
        self.target
    }

    pub(in crate::sql) fn source(self) -> PhysicalType {
        self.source
    }

    fn new(source: PhysicalType, target: PhysicalType, mode: CastMode) -> Self {
        Self {
            source,
            target,
            mode,
            flavor: CastFlavor::Standard,
            refine_integer: false,
            permits_loss: false,
        }
    }

    pub(super) fn refines_integer(self) -> bool {
        self.refine_integer
    }

    /// Whether SQL evaluates the conversion without failing on any input.
    pub(in crate::sql) fn total(self) -> bool {
        matches!(self.mode, CastMode::Try | CastMode::Proven)
    }

    pub(in crate::sql) fn nullable(self, args: &[Sql]) -> bool {
        args.iter().any(Sql::nullable)
            || matches!(self.mode, CastMode::GuardedChecked | CastMode::Try)
    }

    pub(in crate::sql) fn formatted_may_raise(self, argument_count: usize) -> bool {
        self.may_raise()
            || (argument_count > 1 && self.flavor == CastFlavor::Text && !self.total())
    }

    pub(in crate::sql) fn may_raise(self) -> bool {
        // Extracting the civil date or clock time of a valid timestamp
        // loses information, but does not reject the input.
        !self.total()
            && !matches!((self.source, self.target),
                (PhysicalType::Timestamp, PhysicalType::Date | PhysicalType::Time))
            && (may_reject(self.source, self.target)
                || self.flavor == CastFlavor::Timestamp && self.source != PhysicalType::Timestamp)
    }
}

fn require_conversion<T>(
    source: PhysicalType,
    target: PhysicalType,
    proof: Option<T>,
) -> Result<T> {
    proof.ok_or_else(|| {
        format!(
            "no checked SQL conversion from {} to {}",
            source.name(),
            target.name()
        )
        .into()
    })
}

pub(super) fn may_reject(source: PhysicalType, target: PhysicalType) -> bool {
    source.conversion(target) != Conversion::Exact
}

fn convert(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
    policy: CastPolicy<'_>,
) -> Result<Sql> {
    if source == target {
        return Ok(value.clone());
    }
    if value.is_literal_null() {
        return Ok(typed_null(target));
    }
    let conversion = source.conversion(target);
    let permits_loss = matches!(policy, CastPolicy::Explicit);
    let proof = match (conversion, policy) {
        (Conversion::Exact, _)
        | (Conversion::Fallible, CastPolicy::Checked)
        | (Conversion::Lossy, CastPolicy::Explicit) => Some((CastMode::Checked, None, false)),
        (Conversion::Fallible, CastPolicy::Try) => Some((CastMode::Try, None, false)),
        (Conversion::Fallible, CastPolicy::Guarded(guard)) => {
            Some((CastMode::GuardedChecked, Some(guard), false))
        }
        (Conversion::Lossy, CastPolicy::RefinedInteger(guard))
            if source == PhysicalType::Decimal && target == PhysicalType::Int =>
        {
            let mode = if guard.is_some() {
                CastMode::GuardedChecked
            } else {
                CastMode::Checked
            };
            Some((mode, guard, true))
        }
        _ => None,
    };
    let (mode, proof, refine_integer) = require_conversion(source, target, proof)?;
    let op = if target == PhysicalType::Variant {
        super::ValueOp::Variant
    } else {
        super::ValueOp::Cast(Cast {
            refine_integer,
            permits_loss,
            ..Cast::new(source, target, mode)
        })
    };
    Ok(Sql::value(
        op,
        [value.clone()]
            .into_iter()
            .chain(proof.map(Guard::condition)),
    ))
}

pub(crate) fn validate_public_cast(
    receiver: &Type,
    function: ScalarCall,
    types: &crate::temporal::Types,
) -> Result<()> {
    let SqlSyntax::Cast(target) = function.syntax() else {
        return Ok(());
    };
    let nonnull = receiver.without_null(types.require("Null")?)?;
    if nonnull.is_empty()? {
        return Ok(());
    }
    let source = PhysicalType::logical(&nonnull)?;
    let supported = source.conversion(target) != Conversion::Unsupported;
    require_conversion(source, target, supported.then_some(()))
}

pub(super) fn typed_null(target: PhysicalType) -> Sql {
    Sql::value(super::ValueOp::TypedNull(target), [])
}

pub(super) fn guarded(condition: Sql) -> Guard {
    Guard(super::GuardTest::Condition(condition))
}

fn cast_scalar(value: &Sql, source: PhysicalType, target: PhysicalType, mode: CastMode) -> Sql {
    Sql::native(
        super::relation::NativeOp::Cast(Cast::new(source, target, mode)),
        [value.clone()],
    )
}

fn cast_function(
    flavor: CastFlavor,
    target: PhysicalType,
    mode: CastMode,
    args: impl IntoIterator<Item = Sql>,
) -> Sql {
    let mut args = args.into_iter().peekable();
    let source = args.peek().expect("conversion has an input").physical();
    Sql::native(
        super::relation::NativeOp::Cast(Cast {
            flavor,
            ..Cast::new(source, target, mode)
        }),
        args,
    )
}

fn checked_function(
    flavor: CastFlavor,
    target: PhysicalType,
    args: impl IntoIterator<Item = Sql>,
) -> Sql {
    cast_function(flavor, target, CastMode::Checked, args)
}

pub(super) fn named_physical_conversion(name: &str, args: &[Sql]) -> Option<Sql> {
    let (flavor, target) = match name {
        "to_double" => (CastFlavor::Double, PhysicalType::Double),
        "to_timestamp_tz" => (CastFlavor::Timestamp, PhysicalType::Timestamp),
        _ => return None,
    };
    Some(checked_function(flavor, target, args.iter().cloned()))
}

pub(super) fn render_text(value: &Sql) -> Sql {
    checked_function(CastFlavor::Text, PhysicalType::Text, [value.clone()])
}

pub(super) fn render_variant(value: &Sql) -> Sql {
    checked_function(CastFlavor::Variant, PhysicalType::Variant, [value.clone()])
}

fn datetime_function(args: impl IntoIterator<Item = Sql>) -> Sql {
    checked_function(CastFlavor::Timestamp, PhysicalType::Timestamp, args)
}

pub(super) fn widen(value: &Sql, source: PhysicalType, target: PhysicalType) -> Result<Sql> {
    convert(value, source, target, CastPolicy::Exact)
}

pub(super) fn recover(value: &Sql, source: PhysicalType, target: PhysicalType) -> Result<Sql> {
    convert(value, source, target, CastPolicy::Checked)
}

pub(super) fn model_cast(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
    guard: Option<&Guard>,
) -> Result<Sql> {
    let target = if source == PhysicalType::Bool && target == PhysicalType::Decimal {
        PhysicalType::Int
    } else {
        target
    };
    let policy = match source.conversion(target) {
        Conversion::Lossy => CastPolicy::Explicit,
        _ => guard.map_or(CastPolicy::Checked, CastPolicy::Guarded),
    };
    convert(value, source, target, policy)
}

pub(super) fn refine(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
    guard: Option<&Guard>,
) -> Result<Sql> {
    let policy = if source == PhysicalType::Decimal && target == PhysicalType::Int {
        CastPolicy::RefinedInteger(guard)
    } else {
        guard.map_or(CastPolicy::Checked, CastPolicy::Guarded)
    };
    convert(value, source, target, policy)
}

pub(super) fn selected_payload(value: &Sql, target: PhysicalType, condition: Sql) -> Result<Sql> {
    let source = PhysicalType::Variant;
    let guard = guarded(condition.clone());
    let payload = convert(value, source, target, CastPolicy::Guarded(&guard))?;
    Ok(if source.conversion(target) == Conversion::Exact {
        Sql::case([(condition, payload)], Sql::null())
    } else {
        payload
    })
}

pub(super) fn apply_cast(value: &Sql, source: PhysicalType, mut op: Cast) -> Result<Sql> {
    let supported = match source.conversion(op.target) {
        Conversion::Unsupported => false,
        Conversion::Lossy => {
            (op.permits_loss && source == op.source)
                || (op.refine_integer
                    && (source, op.target) == (PhysicalType::Decimal, PhysicalType::Int))
        }
        Conversion::Exact | Conversion::Fallible => true,
    };
    require_conversion(source, op.target, supported.then_some(()))?;
    op.source = source;
    Ok(Sql::native(
        super::relation::NativeOp::Cast(op),
        [value.clone()],
    ))
}

pub(super) fn widen_payload(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
) -> Result<Sql> {
    require_conversion(
        source,
        target,
        (source.conversion(target) == Conversion::Exact).then_some(()),
    )?;
    Ok(cast_scalar(value, source, target, CastMode::Checked))
}

/// The normalizer has selected a scalar child of a typed product.
pub(super) fn tagged_payload(value: &Sql, target: PhysicalType) -> Sql {
    cast_scalar(
        value,
        PhysicalType::Variant,
        target,
        CastMode::GuardedChecked,
    )
}

pub(super) fn product_cast(target: PhysicalType) -> Cast {
    Cast::new(PhysicalType::Variant, target, CastMode::Checked)
}

fn date_only(dtype: &Type) -> bool {
    match dtype.logical_node() {
        Some(Node::Literal { primitive, .. }) => date_only(primitive),
        Some(Node::Union { parts }) => parts.iter().all(date_only),
        Some(Node::Intersection { parts }) => parts.iter().any(date_only),
        _ => matches!(
            dtype.predicate(),
            Some(Predicate::Temporal {
                unit: Some(Unit::Day | Unit::Week | Unit::Month | Unit::Quarter | Unit::Year),
                ..
            })
        ),
    }
}

pub(super) fn timestamp_literal(utc: &str) -> Sql {
    datetime_function([Sql::text(utc)])
}

pub(super) fn timestamp_text(value: &Sql, format: Option<&Sql>, mode: CastMode) -> Sql {
    let contains = |text: &Sql, probe| Sql::call(Call::Contains, [text.clone(), Sql::text(probe)]);
    let timestamp = |value: Sql, format| cast_function(
        CastFlavor::Timestamp, PhysicalType::Timestamp, mode, [value].into_iter().chain(format),
    );
    let suffix = |value: &Sql, text| binary(Operator::Concat, value, Sql::text(text));
    if let Some(format) = format {
        let has_offset = contains(&Sql::call(Call::Upper, [format.clone()]), "TZH");
        return Sql::case(
            [(has_offset, timestamp(value.clone(), Some(format.clone())))],
            timestamp(suffix(value, " +00:00"), Some(suffix(format, " TZH:TZM"))),
        );
    }
    let value = Sql::call(Call::Trim, [value.clone()]);
    let time = Sql::call(Call::Substr, [value.clone(), Sql::int(11)]);
    let last = Sql::call(
        Call::Upper,
        [Sql::call(Call::Substr, [value.clone(), Sql::int(-1)])],
    );
    let has_offset = Sql::predicates(
        false,
        true,
        [
            binary(Operator::Equal, last, Sql::text("Z")),
            contains(&time, "+"),
            contains(&time, "-"),
        ],
    );
    let input = Sql::case(
        [
            (has_offset, value.clone()),
            (
                binary(Operator::Equal, length(&value), Sql::int(10)),
                suffix(&value, " 00:00:00+00:00"),
            ),
        ],
        suffix(&value, "+00:00"),
    );
    timestamp(input, None)
}

pub(super) fn in_utc(value: &Sql) -> Sql {
    Sql::call(Call::ConvertTimezone, [Sql::text("UTC"), value.clone()])
}

pub(super) fn utc_date(value: &Sql) -> Sql {
    let date = Sql::call(Call::ToCharFixed(FormatMask::Date), [value.clone()]);
    datetime_function([binary(
        Operator::Concat,
        date,
        Sql::text(" 00:00:00 +00:00"),
    )])
}

pub(super) fn utc_week(value: &Sql) -> Result<Sql> {
    use PhysicalType::*;
    let utc = in_utc(value);
    let offset = binary(
        Operator::Subtract,
        Sql::int(1),
        Sql::call(Call::DayOfWeekIso, [utc.clone()]),
    );
    let start = Sql::call(Call::DateTrunc, [Sql::text("day"), utc]);
    let date = Sql::call(Call::DateAdd, [Sql::text("day"), offset, start]);
    convert(&date, Timestamp, Date, CastPolicy::Explicit)
}

pub(super) fn period(unit: &str, value: Sql) -> Result<Sql> {
    use PhysicalType::*;
    let truncated = Sql::call(Call::DateTrunc, [Sql::text(unit), value]);
    if matches!(unit, "year" | "quarter" | "month" | "week" | "day") {
        convert(&truncated, Timestamp, Date, CastPolicy::Explicit)
    } else {
        Ok(truncated)
    }
}

pub(super) fn add_seconds(value: &Sql, seconds: &Sql, date: bool) -> Result<Sql> {
    use PhysicalType::*;
    let utc = if date {
        widen(value, Date, Timestamp)?
    } else {
        in_utc(value)
    };
    let nanos = Sql::binary(Operator::Multiply, seconds, Sql::int(1_000_000_000), true);
    let nanos = convert(&nanos, Decimal, Int, CastPolicy::Explicit)?;
    Ok(Sql::call(
        Call::DateAdd,
        [Sql::text("nanosecond"), nanos, utc],
    ))
}

fn binary(operator: Operator, left: impl Into<Sql>, right: impl Into<Sql>) -> Sql {
    Sql::binary(operator, left, right, false)
}

/// JSON encoding belongs to scalar lowering, after the typed carrier is known.
/// Use ordinary scalar operations so both dialects share escaping and formatting.
pub(super) fn json_scalar(text: &Sql, physical: PhysicalType) -> Sql {
    match physical {
        PhysicalType::Int | PhysicalType::Decimal | PhysicalType::Double | PhysicalType::Bool => {
            text.clone()
        }
        _ => Sql::call(Call::ToJson, [render_variant(text)]),
    }
}

fn length(value: &Sql) -> Sql {
    Sql::call(Call::Length, [value.clone()])
}
/// Database-native display for a payload whose physical type is already known.
pub(super) fn display(value: &Sql, physical: PhysicalType, mask: u8) -> Sql {
    use PhysicalType::*;
    match physical {
        Int | Decimal | Double => render_text(value),
        Text => value.clone(),
        Bool => Sql::native_case(
            None,
            [
                (
                    Sql::native(
                        NativeOp::IsNull {
                            negated: false,
                            wrapped: false,
                        },
                        [value.clone()],
                    ),
                    Sql::null(),
                ),
                (value.clone(), Sql::text("true")),
            ],
            Some(Sql::text("false")),
        ),
        Date => Sql::call(Call::ToCharFixed(FormatMask::Date), [value.clone()]),
        Timestamp if mask & 2 != 0 => {
            Sql::call(Call::ToCharFixed(FormatMask::Timestamp), [in_utc(value)])
        }
        Timestamp => display(
            &cast_scalar(value, Timestamp, Date, CastMode::Checked),
            Date,
            mask,
        ),
        Time => Sql::call(Call::ToCharFixed(FormatMask::Time), [value.clone()]),
        Variant => render_text(value),
    }
}

pub(super) fn date_literal(value: &Sql, datum: &crate::datum::Datum) -> Option<Sql> {
    let text = datum.as_str().filter(|text| text.len() == 10)?;
    crate::temporal::timestamp_parts(text)?;
    Some(cast_scalar(
        value,
        PhysicalType::Text,
        PhysicalType::Date,
        CastMode::Checked,
    ))
}

pub(super) fn decimal_literal(value: &Sql) -> Sql {
    checked_function(CastFlavor::Decimal, PhysicalType::Decimal, [value.clone()])
}

pub(super) fn decimal_dividend(value: &Sql) -> Sql {
    cast_scalar(
        value,
        PhysicalType::Decimal,
        PhysicalType::Decimal,
        CastMode::Checked,
    )
}

pub(super) fn temporal_fill(target: PhysicalType, value: &'static str) -> Sql {
    cast_scalar(
        &Sql::text(value),
        PhysicalType::Text,
        target,
        CastMode::Checked,
    )
}

pub(super) fn try_text(value: &Sql, parser: crate::sets::TextParser) -> Result<Sql> {
    use crate::sets::TextParser;
    use super::relation::{Binary, Call, FormatMask};
    Ok(match parser {
        TextParser::Date => {
            let parsed = cast_function(CastFlavor::Date, PhysicalType::Date, CastMode::Try,
                [value.clone(), Sql::text("YYYY-MM-DD")]);
            let canonical = Sql::call(Call::ToCharFixed(FormatMask::Date), [parsed.clone()]);
            Sql::case([(Sql::compare(Binary::Operator(Operator::Equal), canonical, value, false), parsed)], Sql::null())
        }
        TextParser::Time => timestamp_text(value, None, CastMode::Try),
        TextParser::TimeOfDay => cast_function(
            CastFlavor::Time, PhysicalType::Time, CastMode::Try, [value.clone()],
        ),
        TextParser::Bool => cast_scalar(value, PhysicalType::Text, PhysicalType::Bool, CastMode::Try),
        TextParser::Number | TextParser::Integer => {
            return Err(crate::CoreError::Internal("numeric text uses its own SQL conversion".into()));
        }
    })
}

fn parse_number(value: &Sql, format: Option<&Sql>, mode: CastMode) -> Result<Sql> {
    if mode != CastMode::Try {
        return Ok(cast_function(CastFlavor::Decimal, PhysicalType::Decimal, mode, [value.clone()]));
    }
    if let Some(format) = format {
        Ok(cast_function(
            CastFlavor::Decimal,
            PhysicalType::Decimal,
            CastMode::Try,
            [value.clone(), format.clone()],
        ))
    } else {
        convert(
            value,
            PhysicalType::Text,
            PhysicalType::Decimal,
            CastPolicy::Try,
        )
    }
}

pub(super) fn parse_text(
    value: &Sql,
    format: Option<&Sql>,
    parser: crate::sets::TextParser,
    mode: CastMode,
) -> Result<Sql> {
    use crate::sets::TextParser;
    let args = || [value.clone()].into_iter().chain(format.cloned());
    Ok(match parser {
        TextParser::Number => parse_number(value, format, mode)?,
        TextParser::Date => cast_function(CastFlavor::Date, PhysicalType::Date, mode, args()),
        TextParser::TimeOfDay => cast_function(CastFlavor::Time, PhysicalType::Time, mode, args()),
        TextParser::Time => timestamp_text(value, format, mode),
        TextParser::Bool => cast_scalar(value, PhysicalType::Text, PhysicalType::Bool, mode),
        TextParser::Integer => return Err(crate::CoreError::Internal("integer text has no scalar parser".into())),
    })
}

#[cfg(test)]
#[path = "scalar/tests.rs"]
mod tests;

//! Temporal scalar decoding and typing. Saved and initial construction both
//! consume this owned plan; transport tables are decoded before typed operands.
use super::{basic::Input, Expr};
use crate::formula::ExpressionKind;
use crate::formula::{Expression, Metadata, Operator};
use crate::storage::cell_operation::{Argument, Datum, Method};
use crate::storage_kind::StorageKind as Kind;
type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Unit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Quarter,
    Year,
}
impl Unit {
    pub(crate) fn parse(unit: &str) -> Result<Self> {
        Ok(match unit {
            "second" => Self::Second,
            "minute" => Self::Minute,
            "hour" => Self::Hour,
            "day" => Self::Day,
            "week" => Self::Week,
            "month" => Self::Month,
            "quarter" => Self::Quarter,
            "year" => Self::Year,
            _ => return Err(format!("unsupported date difference unit {unit}").into()),
        })
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Second => "second",
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Quarter => "quarter",
            Self::Year => "year",
        }
    }
    pub(crate) fn rounding(method: Method) -> Option<Self> {
        Some(match method {
            Method::ToSecond => Self::Second,
            Method::ToMinute => Self::Minute,
            Method::ToHour => Self::Hour,
            Method::ToDay | Method::ToDate => Self::Day,
            Method::ToWeek => Self::Week,
            Method::ToMonth => Self::Month,
            Method::ToQuarter => Self::Quarter,
            Method::ToYear => Self::Year,
            _ => return None,
        })
    }

    pub(crate) fn method(self) -> Method {
        match self {
            Self::Second => Method::ToSecond,
            Self::Minute => Method::ToMinute,
            Self::Hour => Method::ToHour,
            Self::Day => Method::ToDay,
            Self::Week => Method::ToWeek,
            Self::Month => Method::ToMonth,
            Self::Quarter => Method::ToQuarter,
            Self::Year => Method::ToYear,
        }
    }

    pub(crate) fn dimension(self) -> &'static str {
        match self {
            Self::Second => "Second",
            Self::Minute => "Minute",
            Self::Hour => "Hour",
            Self::Day => "Day",
            Self::Week => "Week",
            Self::Month => "Month",
            Self::Quarter => "Quarter",
            Self::Year => "Year",
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) enum Operation {
    Convert { method: Method, formatted: bool },
    Epoch { milliseconds: bool },
    Round(Unit),
    Timezone,
    Diff(Unit),
    Count { calendar: bool },
}
/// Lower validated temporal options while retaining only expression operands.
pub(crate) fn decode(
    method: Method,
    kind: Kind,
    args: &mut Vec<Argument>,
) -> Result<Option<Operation>> {
    let arity = |count: usize, min: usize, max: usize| -> Result<()> {
        if (min..=max).contains(&count) {
            Ok(())
        } else {
            Err(format!(
                "{} expects {min}..={max} arguments, got {count}",
                method.name()
            )
            .into())
        }
    };
    let operation = match method {
        Method::ToDatetime | Method::ToDate | Method::ToTime => {
            arity(args.len(), 0, 1)?;
            if let Some(options) = args.first() {
                let accepted = if method == Method::ToDatetime && kind == Kind::Number {
                    &["unit"]
                } else {
                    &["format"]
                };
                // One spelling: options are always named in a table.
                if options.table().is_none() && !options.is_null() {
                    let shown = match options.scalar() {
                        Some(Datum::String(text)) => format!("'{text}'"),
                        Some(value) => value.to_string(),
                        None => "...".into(),
                    };
                    let name = method.name();
                    return Err(format!(
                        "{name} options must be a table; use {name}{{{} = {shown}}}",
                        accepted[0]
                    )
                    .into());
                }
                options.validate_option_names(accepted, method.name())?;
            }
            if kind == Kind::Null {
                args.clear();
                Operation::Convert {
                    method,
                    formatted: false,
                }
            } else if kind == Kind::String {
                let format = args
                    .first()
                    .and_then(|arg| arg.option("format"))
                    .filter(|value| !value.is_null())
                    .cloned();
                *args = format.into_iter().collect();
                Operation::Convert {
                    method,
                    formatted: !args.is_empty(),
                }
            } else if method == Method::ToDatetime && kind == Kind::Number {
                let option = args
                    .first()
                    .ok_or("to_datetime requires unit = 'second' or 'millisecond'")?;
                let unit = option.option("unit").and_then(Argument::value);
                let milliseconds = match unit.and_then(Datum::as_str) {
                    Some("second") => false,
                    Some("millisecond") => true,
                    _ => return Err("to_datetime unit must be 'second' or 'millisecond'".into()),
                };
                args.clear();
                Operation::Epoch { milliseconds }
            } else {
                arity(args.len(), 0, 0)?;
                Operation::Convert {
                    method,
                    formatted: false,
                }
            }
        }
        Method::Diff => {
            arity(args.len(), 1, 2)?;
            let unit = match args.get(1) {
                None => "day",
                Some(value)
                    if value
                        .scalar()
                        .is_some_and(|scalar| scalar.as_str().is_some()) =>
                {
                    value
                        .value()
                        .and_then(Datum::as_str)
                        .ok_or("diff unit must be a string")?
                }
                Some(value) if value.table().is_some() => {
                    value.validate_option_names(&["unit"], "diff")?;
                    value
                        .option("unit")
                        .and_then(Argument::value)
                        .and_then(Datum::as_str)
                        .unwrap_or("day")
                }
                _ => return Err("diff options must be a unit string or table".into()),
            };
            let unit = Unit::parse(unit)?;
            args.truncate(1);
            Operation::Diff(unit)
        }
        Method::ToTimezone => {
            arity(args.len(), 1, 1)?;
            Operation::Timezone
        }
        Method::InSeconds | Method::InMonths => {
            arity(args.len(), 0, 0)?;
            Operation::Count {
                calendar: method == Method::InMonths,
            }
        }
        method => {
            let Some(unit) = Unit::rounding(method) else {
                return Ok(None);
            };
            arity(args.len(), 0, 0)?;
            Operation::Round(unit)
        }
    };
    Ok(Some(operation))
}
pub(crate) struct Plan {
    pub call: Option<String>,
    pub returns: super::Type,
    pub milliseconds: bool,
}
impl Plan {
    pub fn expression(&self, receiver: &Input, args: &[Input]) -> Expr {
        let leaf = |input: &Input| input.value.expression.clone();
        let mut a = leaf(receiver);
        if self.milliseconds {
            a = Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Binary {
                    operator: Operator::Divide,
                    left: a,
                    right: Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Literal { value: 1000.into() },
                    })),
                },
            }));
        }
        match &self.call {
            None => a,
            Some(name) => Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Call {
                    name: name.clone(),
                    arguments: std::iter::once(a).chain(args.iter().map(leaf)).collect(),
                },
            })),
        }
    }
}
fn instant(kind: Kind) -> bool {
    matches!(kind, Kind::DateTime | Kind::Date)
}
pub(crate) fn plan(
    operation: &Operation,
    receiver: &Input,
    args: &[Input],
    types: &crate::temporal::Types,
) -> Result<Plan> {
    let kind = receiver.value.dtype.storage_kind()?;
    for arg in args {
        crate::metrics::require_scalar(arg.value.shape, "temporal argument")?;
    }
    if kind == Kind::Null {
        return Ok(Plan {
            call: None,
            returns: types.require("Null")?.clone(),
            milliseconds: false,
        });
    }
    let mut milliseconds = false;
    let (call, returns) = match operation {
        Operation::Round(unit) => {
            // TimeOfDay has a numeric hour extractor; moments round to Hour.
            if matches!(unit, Unit::Hour) && kind == Kind::Time {
                (Some("hour".into()), types.require("Number")?.clone())
            } else {
                let method = unit.method();
                let p = crate::temporal::method(&receiver.value.value_type, method, types)?
                    .ok_or_else(|| {
                        crate::CoreError::Invalid(format!(
                            "{} requires a temporal metric",
                            method.name()
                        ))
                    })?;
                (p.call, p.returns)
            }
        }
        Operation::Count { calendar } => {
            let method = if *calendar {
                Method::InMonths
            } else {
                Method::InSeconds
            };
            let name = method.name();
            let p = crate::temporal::method(&receiver.value.value_type, method, types)?
                .ok_or_else(|| {
                    crate::CoreError::Invalid(format!(
                        "{name} requires a {} duration",
                        if *calendar { "calendar" } else { "fixed" }
                    ))
                })?;
            (None, p.returns)
        }
        Operation::Epoch {
            milliseconds: scale,
        } => {
            if kind != Kind::Number {
                return Err("to_datetime epoch requires a numeric metric".into());
            }
            milliseconds = *scale;
            (
                Some("to_timestamp_tz".into()),
                types.require("Time")?.clone(),
            )
        }
        Operation::Timezone => {
            if !instant(kind) && kind != Kind::Null {
                return Err("to_timezone expects a temporal metric".into());
            }
            let zone = args.first().ok_or("to_timezone expects a timezone name")?;
            let zone_kind = zone.value.dtype.storage_kind()?;
            if !matches!(zone_kind, Kind::String | Kind::Null)
                || zone.literal_value.as_str().is_some_and(str::is_empty)
            {
                return Err("to_timezone expects a non-empty timezone name".into());
            }
            (
                Some("convert_timezone".into()),
                types.require("Time")?.clone(),
            )
        }
        Operation::Diff(unit) => {
            if !instant(kind) && kind != Kind::Time && kind != Kind::Null {
                return Err("diff receiver expects a temporal metric".into());
            }
            let arg = args.first().ok_or("diff start is missing")?;
            let kind = arg.value.dtype.storage_kind()?;
            if !instant(kind) && kind != Kind::Time && kind != Kind::Null {
                return Err("diff start expects a temporal metric".into());
            }
            (
                Some(format!("datediff_{}", unit.name())),
                types.require("Number")?.clone(),
            )
        }
        Operation::Convert { method, formatted } => {
            if let Some(p) = crate::temporal::method(&receiver.value.value_type, *method, types)? {
                (p.call, p.returns)
            } else {
                let (call, result) = match (method, kind) {
                    (Method::ToDatetime, Kind::String) => ("to_timestamp", "Time"),
                    (Method::ToDate, Kind::String) => ("to_date", "Date"),
                    (Method::ToTime, Kind::String) => ("to_time", "TimeOfDay"),
                    (Method::ToDatetime, Kind::Null) => ("cast_timestamp", "Time"),
                    (Method::ToDate, Kind::Null) => ("cast_date", "Date"),
                    (Method::ToTime, kind)
                        if instant(kind) || kind == Kind::Time || kind == Kind::Null =>
                    {
                        ("cast_time", "TimeOfDay")
                    }
                    _ => return Err(format!("{} does not accept {kind}", method.name()).into()),
                };
                if *formatted {
                    let arg = args.first().ok_or("format is missing")?;
                    if !matches!(arg.value.dtype.storage_kind()?, Kind::String | Kind::Null) {
                        return Err("temporal format must be a string".into());
                    }
                }
                (Some(call.into()), types.require(result)?.clone())
            }
        }
    };
    let returns = if kind == Kind::Null
        || args.iter().any(|a| {
            a.value
                .dtype
                .storage_kind()
                .is_ok_and(|value| value == Kind::Null)
        }) {
        types.require("Null")?.clone()
    } else {
        returns
    };
    Ok(Plan {
        call,
        returns,
        milliseconds,
    })
}

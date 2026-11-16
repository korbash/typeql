//! Temporal scalar decoding and typing. Saved and initial construction both
//! consume this owned plan; transport tables are decoded before typed operands.
use super::{basic::Input, Expr, SourceKey};
use crate::{
    formula::{Expression, Metadata, Operator},
    temporal::Builtins,
};
use serde_json::Value;
type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone, Copy, Debug)]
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
    fn parse(unit: &str) -> Result<Self> {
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
    fn name(self) -> &'static str {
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
}
#[derive(Clone, Debug)]
pub(crate) enum Operation {
    Convert { method: String, formatted: bool },
    Epoch { milliseconds: bool },
    Round(Unit),
    Timezone,
    Diff(Unit),
    Count { calendar: bool },
}
pub(crate) fn is_method(name: &str) -> bool {
    matches!(
        name,
        "to_datetime"
            | "to_date"
            | "to_time"
            | "to_second"
            | "to_minute"
            | "to_hour"
            | "to_day"
            | "to_week"
            | "to_month"
            | "to_quarter"
            | "to_year"
            | "to_timezone"
            | "diff"
            | "in_seconds"
            | "in_months"
    )
}
/// Decode method options once, retaining only expression operands. Options stay
/// in the containing CellFormula, so every literal and cell remains in CellId.
pub(crate) fn decode(name: &str, kind: &str, args: &mut Vec<Value>) -> Result<Operation> {
    let arity = |count: usize, min: usize, max: usize| -> Result<()> {
        if (min..=max).contains(&count) {
            Ok(())
        } else {
            Err(format!("{name} expects {min}..={max} arguments, got {count}").into())
        }
    };
    Ok(match name {
        "to_datetime" | "to_date" | "to_time" => {
            arity(args.len(), 0, 1)?;
            if kind == "null" {
                args.clear();
                Operation::Convert {
                    method: name.into(),
                    formatted: false,
                }
            } else if kind == "string" {
                let format = args
                    .first()
                    .and_then(|a| a["entries"].get("s:format"))
                    .filter(|v| v["kind"] != "nil")
                    .cloned();
                *args = format.into_iter().collect();
                Operation::Convert {
                    method: name.into(),
                    formatted: !args.is_empty(),
                }
            } else if name == "to_datetime" && kind == "number" {
                let option = args
                    .first()
                    .ok_or("to_datetime requires unit = 'second' or 'millisecond'")?;
                let unit = if option["kind"] == "table" {
                    &option["entries"]["s:unit"]["value"]
                } else {
                    &option["value"]
                };
                let milliseconds = match unit.as_str() {
                    Some("second") => false,
                    Some("millisecond") => true,
                    _ => return Err("to_datetime unit must be 'second' or 'millisecond'".into()),
                };
                args.clear();
                Operation::Epoch { milliseconds }
            } else {
                arity(args.len(), 0, 0)?;
                Operation::Convert {
                    method: name.into(),
                    formatted: false,
                }
            }
        }
        "diff" => {
            arity(args.len(), 1, 2)?;
            let unit = match args.get(1) {
                None => "day",
                Some(v) if v["kind"] == "string" => {
                    v["value"].as_str().ok_or("diff unit must be a string")?
                }
                Some(v) if v["kind"] == "table" => {
                    v["entries"]["s:unit"]["value"].as_str().unwrap_or("day")
                }
                _ => return Err("diff options must be a unit string or table".into()),
            };
            let unit = Unit::parse(unit)?;
            args.truncate(1);
            Operation::Diff(unit)
        }
        "to_timezone" => {
            arity(args.len(), 1, 1)?;
            Operation::Timezone
        }
        "in_seconds" | "in_months" => {
            arity(args.len(), 0, 0)?;
            Operation::Count {
                calendar: name == "in_months",
            }
        }
        _ => {
            arity(args.len(), 0, 0)?;
            Operation::Round(Unit::parse(
                name.strip_prefix("to_").ok_or("unknown temporal method")?,
            )?)
        }
    })
}
pub(crate) struct Plan {
    pub call: Option<String>,
    pub returns: String,
    pub milliseconds: bool,
}
impl Plan {
    pub fn expression<I: Clone, P, S, F, K: SourceKey, G>(
        &self,
        receiver: &Input<I, S, K, G>,
        args: &[Input<I, S, K, G>],
        formula: bool,
    ) -> Expr<I, P, F> {
        let leaf = |v: &Input<I, S, K, G>| {
            Expr::Input(if formula {
                v.value.formula.clone()
            } else {
                v.value.expression.clone()
            })
        };
        let mut a = leaf(receiver);
        if self.milliseconds {
            a = Expr::Node(Box::new(Expression::Binary {
                meta: Metadata::default(),
                operator: Operator::Divide,
                left: a,
                right: Expr::Node(Box::new(Expression::Literal {
                    meta: Metadata::default(),
                    value: serde_json::json!(1000),
                })),
            }));
        }
        match &self.call {
            None => a,
            Some(name) => Expr::Node(Box::new(Expression::Call {
                meta: Metadata::default(),
                name: name.clone(),
                arguments: std::iter::once(a).chain(args.iter().map(leaf)).collect(),
            })),
        }
    }
}
fn instant(kind: &str) -> bool {
    matches!(kind, "datetime" | "date" | "month" | "year")
}
pub(crate) fn plan<I, S, K: SourceKey, G>(
    sets: &mut crate::sets::Engine,
    operation: &Operation,
    receiver: &Input<I, S, K, G>,
    args: &[Input<I, S, K, G>],
    types: &impl Builtins,
) -> Result<Plan> {
    let kind = crate::semantics::storage_kind(sets, &receiver.value.dtype)?;
    for arg in args {
        crate::metrics::require_scalar(arg.value.shape, "temporal argument")?;
    }
    if kind == "null" {
        return Ok(Plan {
            call: None,
            returns: types.get("Null")?.into(),
            milliseconds: false,
        });
    }
    let mut milliseconds = false;
    let (call, returns) = match operation {
        Operation::Round(unit) => {
            // TimeOfDay has a numeric hour extractor; moments round to Hour.
            if matches!(unit, Unit::Hour) && kind == "time" {
                (Some("hour".into()), types.get("Number")?.into())
            } else {
                let method = format!("to_{}", unit.name());
                let p =
                    crate::temporal::method(sets, &receiver.value.temporal_type, &method, types)?
                        .ok_or_else(|| {
                        crate::CoreError::Invalid(format!("{method} requires a temporal metric"))
                    })?;
                (p.call, p.returns)
            }
        }
        Operation::Count { calendar } => {
            let name = if *calendar { "in_months" } else { "in_seconds" };
            let p = crate::temporal::method(sets, &receiver.value.temporal_type, name, types)?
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
            if kind != "number" {
                return Err("to_datetime epoch requires a numeric metric".into());
            }
            milliseconds = *scale;
            (Some("to_timestamp_tz".into()), types.get("Time")?.into())
        }
        Operation::Timezone => {
            if !instant(&kind) && kind != "null" {
                return Err("to_timezone expects a temporal metric".into());
            }
            let zone = args.first().ok_or("to_timezone expects a timezone name")?;
            let zone_kind = crate::semantics::storage_kind(sets, &zone.value.dtype)?;
            if !matches!(zone_kind.as_str(), "string" | "null")
                || zone.literal_value.as_str().is_some_and(str::is_empty)
            {
                return Err("to_timezone expects a non-empty timezone name".into());
            }
            (Some("convert_timezone".into()), types.get("Time")?.into())
        }
        Operation::Diff(unit) => {
            if !instant(&kind) && kind != "time" && kind != "null" {
                return Err("diff receiver expects a temporal metric".into());
            }
            let arg = args.first().ok_or("diff start is missing")?;
            let kind = crate::semantics::storage_kind(sets, &arg.value.dtype)?;
            if !instant(&kind) && kind != "time" && kind != "null" {
                return Err("diff start expects a temporal metric".into());
            }
            (
                Some(format!("datediff_{}", unit.name())),
                types.get("Number")?.into(),
            )
        }
        Operation::Convert { method, formatted } => {
            if let Some(p) =
                crate::temporal::method(sets, &receiver.value.temporal_type, method, types)?
            {
                (p.call, p.returns)
            } else {
                let (call, result) = match (method.as_str(), kind.as_str()) {
                    ("to_datetime", "string") => ("to_timestamp", "Time"),
                    ("to_date", "string") => ("to_date", "Date"),
                    ("to_time", "string") => ("to_time", "TimeOfDay"),
                    ("to_datetime", "null") => ("cast_timestamp", "Time"),
                    ("to_date", "null") => ("cast_date", "Date"),
                    ("to_time", kind) if instant(kind) || kind == "time" || kind == "null" => {
                        ("cast_time", "TimeOfDay")
                    }
                    _ => return Err(format!("{method} does not accept {kind}").into()),
                };
                if *formatted {
                    let arg = args.first().ok_or("format is missing")?;
                    if !matches!(
                        crate::semantics::storage_kind(sets, &arg.value.dtype)?.as_str(),
                        "string" | "null"
                    ) {
                        return Err("temporal format must be a string".into());
                    }
                }
                (Some(call.into()), types.get(result)?.into())
            }
        }
    };
    let returns = if kind == "null"
        || args.iter().any(|a| {
            crate::semantics::storage_kind(sets, &a.value.dtype).is_ok_and(|v| v == "null")
        }) {
        types.get("Null")?.into()
    } else {
        returns
    };
    Ok(Plan {
        call,
        returns,
        milliseconds,
    })
}

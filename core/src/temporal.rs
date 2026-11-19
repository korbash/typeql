//! UTC validation and temporal operator typing.
use crate::{semantic_plan::Type, sets::TypeWire};
use serde::Serialize;
use serde_json::{json, Value};

const INSTANTS: &[&str] = &[
    "Year", "Quarter", "Month", "Week", "Day", "Hour", "Minute", "Second", "Time",
];
const DURATIONS: &[&str] = &["Weeks", "Days", "Hours", "Minutes", "Seconds", "Duration"];
const CALENDAR: &[&str] = &["Years", "Quarters", "Months", "CalendarDuration"];
#[derive(Clone, Serialize)]
pub(crate) struct Info {
    pub kind: &'static str,
    #[serde(rename = "type")]
    dtype: Type,
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
}

pub(crate) type Types = std::collections::BTreeMap<String, Type>;

pub(crate) trait Builtins {
    fn require(&self, name: &str) -> Result<&Type, crate::CoreError>;
}

impl Builtins for Types {
    fn require(&self, name: &str) -> Result<&Type, crate::CoreError> {
        self.get(name)
            .ok_or_else(|| format!("missing built-in dimension {name}").into())
    }
}

pub(crate) fn decode_builtins(wire: &TypeWire, request: &Value) -> Result<Types, crate::CoreError> {
    request["builtins"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, key)| {
            Ok((
                name.clone(),
                wire.dtype(key.as_str().ok_or("invalid built-in type reference")?)?,
            ))
        })
        .collect()
}
fn clean(t: &Type, request: &Types) -> Result<Type, crate::CoreError> {
    t.without_null(request.require("Null")?)
}
pub(crate) fn info(t: &Type, request: &Types) -> Result<Option<Info>, crate::CoreError> {
    let t = clean(t, request)?;
    if t.is_empty()? {
        return Ok(None);
    }
    for (kind, names) in [
        ("instant", INSTANTS),
        ("duration", DURATIONS),
        ("calendar", CALENDAR),
    ] {
        if !t.subtype(request.require(names.last().unwrap())?)? {
            continue;
        }
        for name in names {
            let key = request.require(name)?;
            if t.subtype(key)? {
                let n = key.node();
                return Ok(Some(Info {
                    kind,
                    dtype: key.clone(),
                    name: (*name).into(),
                    unit: n.unit.clone(),
                    step: n.step,
                }));
            }
        }
    }
    Ok(None)
}
fn common(a: &Type, b: &Type, names: &[&str], request: &Types) -> Result<Type, crate::CoreError> {
    for name in names {
        let key = request.require(name)?;
        if a.subtype(key)? && b.subtype(key)? {
            return Ok(key.clone());
        }
    }
    Err("no common temporal type".into())
}
fn nullable(
    t: &Type,
    a: &Type,
    b: Option<&Type>,
    request: &Types,
) -> Result<Type, crate::CoreError> {
    let null = request.require("Null")?;
    if !a.disjoint(null)? || b.map(|b| b.disjoint(null)).transpose()? == Some(false) {
        t.union(null)
    } else {
        Ok(t.clone())
    }
}
pub(crate) fn duration_value(dtype: &Type, value: &Value) -> Result<f64, crate::CoreError> {
    let count = value
        .as_f64()
        .filter(|v| v.is_finite() && v.fract() == 0.)
        .ok_or("duration count must be a finite integer")?;
    let step = dtype.node().step.ok_or("unknown duration unit")?;
    Ok(count * step)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum BinaryAction {
    Ordinary,
    Elapsed,
    Add {
        calendar_months: bool,
        negate: bool,
        date_result: bool,
    },
}
#[derive(Clone, Debug)]
pub(crate) struct BinaryPlan {
    pub action: BinaryAction,
    pub swap: bool,
    pub returns: Type,
}
impl BinaryPlan {
    fn transport(self) -> Result<Value, crate::CoreError> {
        let mut value = match self.action {
            BinaryAction::Ordinary => json!({"action":"binary"}),
            BinaryAction::Elapsed => json!({"action":"elapsed"}),
            BinaryAction::Add {
                calendar_months,
                negate,
                date_result,
            } => {
                json!({"action":"add","call":if calendar_months {"add_calendar_months"} else {"add_elapsed_seconds"},"negate":negate,"date_result":date_result})
            }
        };
        value["swap"] = json!(self.swap);
        value["type"] = json!(self.returns.wire_key()?);
        Ok(value)
    }
}
/// One temporal binary semantic body for call and saved-input adapters.
pub(crate) fn binary(
    op: &str,
    a: &Type,
    b: &Type,
    request: &Types,
) -> Result<Option<BinaryPlan>, crate::CoreError> {
    let (mut ai, mut bi) = (info(a, request)?, info(b, request)?);
    if ai.is_none() && bi.is_none() {
        return Ok(None);
    }
    let swap = op == "+"
        && bi.as_ref().is_some_and(|i| i.kind == "instant")
        && ai.as_ref().is_some_and(|i| i.kind != "instant")
        || op == "*" && ai.is_none() && bi.is_some();
    let (a, b) = if swap {
        std::mem::swap(&mut ai, &mut bi);
        (b, a)
    } else {
        (a, b)
    };
    let finish = |action: BinaryAction, t: &Type| -> Result<Option<BinaryPlan>, crate::CoreError> {
        Ok(Some(BinaryPlan {
            action,
            swap,
            returns: nullable(t, a, Some(b), request)?,
        }))
    };
    if let Some(ref ai) = ai {
        if ai.kind == "instant" {
            if let Some(ref bi) = bi {
                if bi.kind == "instant" && op == "-" {
                    let bound = common(&ai.dtype, &bi.dtype, &INSTANTS[3..], request)?;
                    let step = bound.node().step;
                    let mut target = request.require("Duration")?.to_owned();
                    for name in DURATIONS {
                        let dtype = request.require(name)?;
                        let n = dtype.node();
                        if step.zip(n.step).is_some_and(|(a, b)| a % b == 0.) {
                            target = dtype.clone();
                            break;
                        }
                    }
                    return finish(BinaryAction::Elapsed, &target);
                }
            }
            let bi = bi
                .as_ref()
                .filter(|i| i.kind != "instant" && matches!(op, "+" | "-"))
                .ok_or("a timestamp accepts a duration; timestamp + timestamp is undefined")?;
            let mut target = request.require("Time")?.to_owned();
            if bi.kind == "duration" {
                for name in INSTANTS {
                    let dtype = request.require(name)?;
                    let n = dtype.node();
                    if n.step.zip(bi.step).is_some_and(|(a, b)| b % a == 0.)
                        && ai.dtype.subtype(dtype)?
                    {
                        target = dtype.clone();
                        break;
                    }
                }
            } else if ai.name == "Year" && bi.name == "Years" {
                target = request.require("Year")?.clone();
            } else if ai.dtype.subtype(request.require("Quarter")?)?
                && bi.dtype.subtype(request.require("Quarters")?)?
            {
                target = request.require("Quarter")?.clone();
            } else if ai.dtype.subtype(request.require("Month")?)? {
                target = request.require("Month")?.clone();
            } else {
                target = common(&ai.dtype, request.require("Day")?, INSTANTS, request)?;
            }
            let date_result = target.subtype(request.require("Day")?)?;
            return finish(
                BinaryAction::Add {
                    calendar_months: bi.kind == "calendar",
                    negate: op == "-",
                    date_result,
                },
                &target,
            );
        }
    }
    if let (Some(ref ai), Some(ref bi)) = (&ai, &bi) {
        if ai.kind == bi.kind && ai.kind != "instant" && op == "/" {
            return finish(BinaryAction::Ordinary, request.require("Number")?);
        }
        if ai.kind == bi.kind && matches!(op, "+" | "-") {
            let t = common(
                &ai.dtype,
                &bi.dtype,
                if ai.kind == "duration" {
                    DURATIONS
                } else {
                    CALENDAR
                },
                request,
            )?;
            return finish(BinaryAction::Ordinary, &t);
        }
    }
    if let Some(ref ai) = ai {
        if ai.kind != "instant" && bi.is_none() && matches!(op, "*" | "/") {
            if !b.subtype(request.require("Number")?)? {
                return Err("duration scale must be numeric".into());
            }
            let t = if op == "*" && b.subtype(request.require("Integer")?)? {
                &ai.dtype
            } else {
                request.require("Duration")?
            };
            if ai.kind == "calendar" && t == request.require("Duration")? {
                return Err("calendar duration requires an integer multiplier".into());
            }
            return finish(BinaryAction::Ordinary, t);
        }
    }
    Err(format!("incompatible temporal operands for {op}").into())
}
#[derive(Clone, Debug)]
pub(crate) struct MethodPlan {
    pub call: Option<String>,
    pub returns: Type,
}
/// UTC precision and duration-unit rules shared with owned scalar calls.
pub(crate) fn method(
    input: &Type,
    key: &str,
    types: &Types,
) -> Result<Option<MethodPlan>, crate::CoreError> {
    let Some(i) = info(input, types)? else {
        return Ok(None);
    };
    let target = key
        .strip_prefix("to_")
        .map(|v| if v == "date" { "day" } else { v });
    if let Some(unit) = target {
        let mut chars = unit.chars();
        let name = chars
            .next()
            .map(|v| v.to_uppercase().to_string() + chars.as_str())
            .unwrap_or_default();
        if i.kind == "instant" && INSTANTS[..INSTANTS.len() - 1].contains(&name.as_str()) {
            let target = types.require(&name)?;
            let current = clean(input, types)?;
            return Ok(Some(if current.subtype(target)? {
                MethodPlan {
                    call: None,
                    returns: input.clone(),
                }
            } else {
                MethodPlan {
                    call: Some(if unit == "week" {
                        "utc_week".into()
                    } else {
                        format!("utc_period_{unit}")
                    }),
                    returns: nullable(target, input, None, types)?,
                }
            }));
        }
    }
    if i.kind == "instant" && key == "to_datetime" {
        return Ok(Some(MethodPlan {
            call: None,
            returns: input.clone(),
        }));
    }
    let result = match (key, i.kind) {
        ("in_seconds", "duration") => Some(if i.step.is_some() {
            "Integer"
        } else {
            "Number"
        }),
        ("in_months", "calendar") => Some("Integer"),
        _ => None,
    };
    result
        .map(|name| {
            Ok(MethodPlan {
                call: None,
                returns: types.require(name)?.clone(),
            })
        })
        .transpose()
}

pub(crate) fn analyze(wire: &TypeWire, request: &Value) -> Result<Value, crate::CoreError> {
    let a = wire.dtype(request["left"].as_str().unwrap_or("0"))?;
    let types = decode_builtins(wire, request)?;
    match request["method"].as_str().unwrap_or("") {
        "temporal_info" => Ok(match info(&a, &types)? {
            Some(info) => {
                json!({"kind":info.kind,"type":info.dtype.wire_key()?,"name":info.name,"unit":info.unit,"step":info.step})
            }
            None => Value::Null,
        }),
        "temporal_accepts" => Ok(json!(accepts_literal(&a, &request["value"], &types)?)),
        "temporal_operation" => {
            let result = operation(
                request["name"].as_str().unwrap_or(""),
                &a,
                &wire.dtype(request["raw_type"].as_str().unwrap_or("0"))?,
                &types,
            )?;
            Ok(json!(result.as_ref().map(Type::wire_key).transpose()?))
        }
        "temporal_binary" => {
            let b = wire.dtype(request["right"].as_str().unwrap_or("0"))?;
            Ok(
                binary(request["operator"].as_str().unwrap_or(""), &a, &b, &types)?
                    .map(BinaryPlan::transport)
                    .transpose()?
                    .unwrap_or(Value::Null),
            )
        }
        method => Err(format!("unknown temporal operation {method}").into()),
    }
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    if request["method"] == "instant_cast" && request["kind"].is_null() {
        let dtype = request["dtype"]
            .as_str()
            .ok_or("missing instant source type")?;
        let kind = crate::sets::with_wire(|sets| crate::semantics::storage_kind(sets, dtype))?;
        let mut request = request.clone();
        request["kind"] = json!(kind);
        return evaluate(&request);
    }
    let value = request["value"].as_str().unwrap_or("");
    let parts = timestamp_parts(value);
    match request["method"].as_str().unwrap_or("") {
        "instant_cast" => Ok(json!(if matches!(
            request["kind"].as_str(),
            Some("date" | "month" | "year")
        ) {
            "utc_date"
        } else {
            "cast"
        })),
        "parts" => Ok(match parts {
            Some(p) => {
                json!({"year":p.year,"month":p.month,"day":p.day,"hour":p.hour,"minute":p.minute,"second":p.second,"fraction":p.fraction})
            }
            None => Value::Null,
        }),
        "normalize" => {
            let p = parts.ok_or("invalid UTC timestamp")?;
            let fraction = value
                .find('.')
                .map(|i| {
                    value[i..]
                        .trim_end_matches('Z')
                        .trim_end_matches("+00:00")
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                })
                .unwrap_or("");
            Ok(json!(format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}Z",
                p.year, p.month, p.day, p.hour, p.minute, p.second
            )))
        }
        _ => Err("unknown timestamp operation".into()),
    }
}

/// Public unary typing preserves the existing temporal input dimension.
pub(crate) fn is_temporal(t: &Type, types: &Types) -> Result<bool, crate::CoreError> {
    Ok(info(t, types)?.is_some())
}

/// Existing literal validation shared with typed membership adapters.
pub(crate) fn accepts_literal(
    t: &Type,
    value: &Value,
    types: &Types,
) -> Result<Option<bool>, crate::CoreError> {
    let Some(i) = info(t, types)? else {
        return Ok(None);
    };
    let mut n = i.dtype.node().into_owned();
    n.temporal = i.kind.into();
    Ok(Some(crate::sets::accepts(&n, value)))
}

/// Existing temporal operation typing shared by the transport and owned kernels.
pub(crate) fn operation(
    name: &str,
    input: &Type,
    raw: &Type,
    types: &Types,
) -> Result<Option<Type>, crate::CoreError> {
    let Some(i) = info(input, types)? else {
        return Ok(None);
    };
    if name == "sum" && i.kind != "instant" {
        return Ok(Some(input.clone()));
    }
    if name == "avg" && i.kind == "duration" {
        return Ok(Some(types.require("Duration")?.clone()));
    }
    if matches!(name, "min" | "max" | "lag") {
        let null = raw.intersection(types.require("Null")?)?;
        let value = clean(input, types)?;
        return Ok(Some(value.union(&null)?));
    }
    Ok(None)
}

#[derive(Debug)]
pub(crate) struct Timestamp {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub fraction: f64,
}
pub(crate) fn timestamp_parts(value: &str) -> Option<Timestamp> {
    let bytes = value.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let parse = |a: usize, b: usize| -> Option<i64> {
        let s = value.get(a..b)?;
        if !s.bytes().all(|v| v.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    };
    let (year, month, day) = (parse(0, 4)?, parse(5, 7)?, parse(8, 10)?);
    let (mut hour, mut minute, mut second, mut fraction) = (0, 0, 0, 0.);
    if bytes.len() > 10 {
        let tail = value
            .strip_suffix('Z')
            .or_else(|| value.strip_suffix("+00:00"))
            .unwrap_or(value);
        let b = tail.as_bytes();
        if b.len() < 19 || !matches!(b[10], b'T' | b' ') || b[13] != b':' || b[16] != b':' {
            return None;
        }
        hour = parse(11, 13)?;
        minute = parse(14, 16)?;
        second = parse(17, 19)?;
        if b.len() > 19 {
            let s = tail.get(19..)?;
            if s.len() > 10
                || !s.starts_with('.')
                || s.len() == 1
                || !s[1..].bytes().all(|v| v.is_ascii_digit())
            {
                return None;
            }
            fraction = format!("0{s}").parse().ok()?;
        }
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if year < 1
        || !(1..=12).contains(&month)
        || day < 1
        || day > days[month as usize - 1]
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    Some(Timestamp {
        year,
        month,
        day,
        hour,
        minute,
        second,
        fraction,
    })
}

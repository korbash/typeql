//! UTC validation and temporal operator typing.
use crate::{
    semantic_plan::{dates::Unit, Type},
    storage::cell_operation::{Datum, Method},
};

const INSTANTS: &[&str] = &[
    "Year", "Quarter", "Month", "Week", "Day", "Hour", "Minute", "Second", "Time",
];
const DURATIONS: &[&str] = &["Weeks", "Days", "Hours", "Minutes", "Seconds", "Duration"];
const CALENDAR: &[&str] = &["Years", "Quarters", "Months", "CalendarDuration"];
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Instant,
    Duration,
    Calendar,
}

#[derive(Clone)]
pub(crate) struct Info {
    pub kind: Kind,
    dtype: Type,
    name: String,
    pub unit: Option<Unit>,
    pub step: Option<f64>,
}

#[derive(Clone, Default)]
pub(crate) struct Types(std::collections::BTreeMap<String, Type>);

impl Types {
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &Type)> {
        self.0.iter()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &Type> {
        self.0.values()
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Type> {
        self.0.get(name)
    }

    pub(crate) fn insert(&mut self, name: String, dtype: Type) {
        self.0.insert(name, dtype);
    }

    pub(crate) fn require(&self, name: &str) -> Result<&Type, crate::CoreError> {
        self.get(name)
            .ok_or_else(|| format!("missing built-in dimension {name}").into())
    }
}

impl FromIterator<(String, Type)> for Types {
    fn from_iter<T: IntoIterator<Item = (String, Type)>>(entries: T) -> Self {
        Self(entries.into_iter().collect())
    }
}

#[cfg(test)]
impl std::ops::Index<&str> for Types {
    type Output = Type;

    fn index(&self, name: &str) -> &Type {
        &self.0[name]
    }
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
        (Kind::Instant, INSTANTS),
        (Kind::Duration, DURATIONS),
        (Kind::Calendar, CALENDAR),
    ] {
        if !t.subtype(request.require(names.last().unwrap())?)? {
            continue;
        }
        for name in names {
            let key = request.require(name)?;
            if t.subtype(key)? {
                let (unit, step) = match key.predicate() {
                    Some(crate::sets::Predicate::Temporal { unit, step, .. }) => (unit, step),
                    _ => (None, None),
                };
                return Ok(Some(Info {
                    kind,
                    dtype: key.clone(),
                    name: (*name).into(),
                    unit,
                    step,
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
fn step_of(dtype: &Type) -> Option<f64> {
    match dtype.predicate() {
        Some(crate::sets::Predicate::Temporal { step, .. }) => step,
        _ => None,
    }
}

pub(crate) fn duration_value(dtype: &Type, value: &Datum) -> Result<f64, crate::CoreError> {
    let count = value
        .as_f64()
        .filter(|v| v.is_finite() && v.fract() == 0.)
        .ok_or("duration count must be a finite integer")?;
    let step = step_of(dtype).ok_or("unknown duration unit")?;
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
        && bi.as_ref().is_some_and(|i| i.kind == Kind::Instant)
        && ai.as_ref().is_some_and(|i| i.kind != Kind::Instant)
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
        if ai.kind == Kind::Instant {
            if let Some(ref bi) = bi {
                if bi.kind == Kind::Instant && op == "-" {
                    let bound = common(&ai.dtype, &bi.dtype, &INSTANTS[3..], request)?;
                    let step = step_of(&bound);
                    let mut target = request.require("Duration")?.to_owned();
                    for name in DURATIONS {
                        let dtype = request.require(name)?;
                        if step.zip(step_of(dtype)).is_some_and(|(a, b)| a % b == 0.) {
                            target = dtype.clone();
                            break;
                        }
                    }
                    return finish(BinaryAction::Elapsed, &target);
                }
            }
            let bi = bi
                .as_ref()
                .filter(|i| i.kind != Kind::Instant && matches!(op, "+" | "-"))
                .ok_or("a timestamp accepts a duration; timestamp + timestamp is undefined")?;
            let mut target = request.require("Time")?.to_owned();
            if bi.kind == Kind::Duration {
                for name in INSTANTS {
                    let dtype = request.require(name)?;
                    if step_of(dtype)
                        .zip(bi.step)
                        .is_some_and(|(a, b)| b % a == 0.)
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
                    calendar_months: bi.kind == Kind::Calendar,
                    negate: op == "-",
                    date_result,
                },
                &target,
            );
        }
    }
    if let (Some(ref ai), Some(ref bi)) = (&ai, &bi) {
        if ai.kind == bi.kind && ai.kind != Kind::Instant && op == "/" {
            return finish(BinaryAction::Ordinary, request.require("Number")?);
        }
        if ai.kind == bi.kind && matches!(op, "+" | "-") {
            let t = common(
                &ai.dtype,
                &bi.dtype,
                if ai.kind == Kind::Duration {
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
        if ai.kind != Kind::Instant && bi.is_none() && matches!(op, "*" | "/") {
            if !b.subtype(request.require("Number")?)? {
                return Err("duration scale must be numeric".into());
            }
            let t = if op == "*" && b.subtype(request.require("Integer")?)? {
                &ai.dtype
            } else {
                request.require("Duration")?
            };
            if ai.kind == Kind::Calendar && t == request.require("Duration")? {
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
    method: Method,
    types: &Types,
) -> Result<Option<MethodPlan>, crate::CoreError> {
    let Some(i) = info(input, types)? else {
        return Ok(None);
    };
    if let Some(unit) = Unit::rounding(method).filter(|_| i.kind == Kind::Instant) {
        let target = types.require(unit.dimension())?;
        let current = clean(input, types)?;
        return Ok(Some(if current.subtype(target)? {
            MethodPlan {
                call: None,
                returns: input.clone(),
            }
        } else {
            let call = if matches!(unit, Unit::Week) {
                "utc_week".into()
            } else {
                format!("utc_period_{}", unit.name())
            };
            MethodPlan {
                call: Some(call),
                returns: nullable(target, input, None, types)?,
            }
        }));
    }
    if i.kind == Kind::Instant && method == Method::ToDatetime {
        return Ok(Some(MethodPlan {
            call: None,
            returns: input.clone(),
        }));
    }
    let result = match (method, i.kind) {
        (Method::InSeconds, Kind::Duration) => Some(if i.step.is_some() {
            "Integer"
        } else {
            "Number"
        }),
        (Method::InMonths, Kind::Calendar) => Some("Integer"),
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

pub(crate) fn normalize_timestamp(value: &str) -> Option<String> {
    let p = timestamp_parts(value)?;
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
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}Z",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    ))
}

/// Public unary typing preserves the existing temporal input dimension.
pub(crate) fn is_temporal(t: &Type, types: &Types) -> Result<bool, crate::CoreError> {
    Ok(info(t, types)?.is_some())
}

/// Existing literal validation shared with typed membership adapters.
pub(crate) fn accepts_literal(
    t: &Type,
    value: &Datum,
    types: &Types,
) -> Result<Option<bool>, crate::CoreError> {
    let Some(i) = info(t, types)? else {
        return Ok(None);
    };
    let predicate = crate::sets::Predicate::Temporal {
        kind: i.kind,
        unit: i.unit,
        step: i.step,
    };
    Ok(Some(crate::sets::accepts(
        predicate,
        value.as_f64(),
        value.as_str(),
    )))
}

/// Existing temporal operation typing shared by the transport and owned kernels.
pub(crate) fn operation(
    method: Method,
    input: &Type,
    raw: &Type,
    types: &Types,
) -> Result<Option<Type>, crate::CoreError> {
    let Some(i) = info(input, types)? else {
        return Ok(None);
    };
    if method == Method::Sum && i.kind != Kind::Instant {
        return Ok(Some(input.clone()));
    }
    if method == Method::Avg && i.kind == Kind::Duration {
        return Ok(Some(types.require("Duration")?.clone()));
    }
    if matches!(method, Method::Min | Method::Max) {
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

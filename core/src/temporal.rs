//! UTC validation and temporal operator typing.
use crate::{
    semantic_plan::{dates::Unit, Type, TypeId},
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
pub(crate) struct Types {
    entries: std::collections::BTreeMap<String, Type>,
    identity: std::sync::Arc<std::sync::OnceLock<TypeId>>,
}

impl Types {
    /// Builtins are an implicit input to both evaluation and physical planning.
    /// Clones of the same index share the digest until one is edited.
    pub(crate) fn identity(&self) -> TypeId {
        *self.identity.get_or_init(|| {
            TypeId::of(
                &self
                    .iter()
                    .map(|(name, ty)| (name, ty.identity()))
                    .collect::<Vec<_>>(),
            )
        })
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &Type)> {
        self.entries.iter()
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Type> {
        self.entries.get(name)
    }

    pub(crate) fn insert(&mut self, name: String, dtype: Type) {
        std::sync::Arc::make_mut(&mut self.identity).take();
        self.entries.insert(name, dtype);
    }

    pub(crate) fn require(&self, name: &str) -> Result<&Type, crate::CoreError> {
        self.get(name)
            .ok_or_else(|| format!("missing built-in dimension {name}").into())
    }
}

impl FromIterator<(String, Type)> for Types {
    fn from_iter<T: IntoIterator<Item = (String, Type)>>(entries: T) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            identity: Default::default(),
        }
    }
}

#[cfg(test)]
impl std::ops::Index<&str> for Types {
    type Output = Type;

    fn index(&self, name: &str) -> &Type {
        &self.entries[name]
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

pub(crate) fn utc_instant(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
    let bytes = value.as_bytes();
    if bytes.len() < 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    if bytes.len() > 10
        && (bytes.len() < 19
            || !matches!(bytes[10], b'T' | b' ')
            || bytes[13] != b':'
            || bytes[16] != b':')
    {
        return None;
    }
    if let Some(fraction) = value.get(19..).and_then(|tail| tail.strip_prefix('.')) {
        if fraction.bytes().take_while(u8::is_ascii_digit).count() > 9 {
            return None;
        }
    }
    let stamp = DateTime::parse_from_rfc3339(value)
        .map(|stamp| stamp.with_timezone(&Utc))
        .or_else(|_| {
            NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
                .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f"))
                .or_else(|_| {
                    NaiveDate::parse_from_str(value, "%Y-%m-%d")
                        .map(|date| date.and_hms_opt(0, 0, 0).unwrap())
                })
                .map(|stamp| stamp.and_utc())
        })
        .ok()?;
    ((1..=9999).contains(&stamp.year()) && stamp.nanosecond() < 1_000_000_000).then_some(stamp)
}

pub(crate) fn normalize_timestamp(value: &str) -> Option<String> {
    use chrono::Timelike;
    let stamp = utc_instant(value)?;
    let date = stamp.format("%Y-%m-%dT%H:%M:%S");
    if stamp.nanosecond() == 0 {
        return Some(format!("{date}Z"));
    }
    let fraction = format!("{:09}", stamp.nanosecond());
    Some(format!("{date}.{}Z", fraction.trim_end_matches('0')))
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
    use chrono::{Datelike, Timelike};
    let stamp = utc_instant(value)?;
    Some(Timestamp {
        year: i64::from(stamp.year()),
        month: i64::from(stamp.month()),
        day: i64::from(stamp.day()),
        hour: i64::from(stamp.hour()),
        minute: i64::from(stamp.minute()),
        second: i64::from(stamp.second()),
        fraction: f64::from(stamp.nanosecond()) / 1_000_000_000.,
    })
}

//! UTC validation and temporal operator typing.
use crate::sets::{timestamp_parts, Engine};
use serde::Serialize;
use serde_json::{json, Value};

const INSTANTS: &[&str] = &[
    "Year", "Quarter", "Month", "Week", "Day", "Hour", "Minute", "Second", "Time",
];
const DURATIONS: &[&str] = &["Weeks", "Days", "Hours", "Minutes", "Seconds", "Duration"];
const CALENDAR: &[&str] = &["Years", "Quarters", "Months", "CalendarDuration"];
#[derive(Clone, Serialize)]
struct Info {
    kind: &'static str,
    #[serde(rename = "type")]
    dtype: String,
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    unit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    step: Option<f64>,
}
fn builtin<'a>(request: &'a Value, name: &str) -> Result<&'a str, crate::CoreError> {
    request["builtins"][name]
        .as_str()
        .ok_or_else(|| crate::CoreError::Invalid(format!("missing built-in dimension {name}")))
}
fn clean(engine: &mut Engine, t: &str, request: &Value) -> Result<String, crate::CoreError> {
    let not = engine.negate(builtin(request, "Null")?)?;
    engine.combine("intersection", t, &not)
}
fn info(engine: &mut Engine, t: &str, request: &Value) -> Result<Option<Info>, crate::CoreError> {
    let t = clean(engine, t, request)?;
    if engine.is_empty(&t)? {
        return Ok(None);
    }
    for (kind, names) in [
        ("instant", INSTANTS),
        ("duration", DURATIONS),
        ("calendar", CALENDAR),
    ] {
        if !engine.subtype(&t, builtin(request, names.last().unwrap())?)? {
            continue;
        }
        for name in names {
            let key = builtin(request, name)?;
            if engine.subtype(&t, key)? {
                let n = engine.node(key)?;
                return Ok(Some(Info {
                    kind,
                    dtype: key.into(),
                    name: (*name).into(),
                    unit: n.unit.clone(),
                    step: n.step,
                }));
            }
        }
    }
    Ok(None)
}
fn common(
    engine: &mut Engine,
    a: &str,
    b: &str,
    names: &[&str],
    request: &Value,
) -> Result<String, crate::CoreError> {
    for name in names {
        let key = builtin(request, name)?;
        if engine.subtype(a, key)? && engine.subtype(b, key)? {
            return Ok(key.into());
        }
    }
    Err("no common temporal type".into())
}
fn nullable(
    engine: &mut Engine,
    t: &str,
    a: &str,
    b: Option<&str>,
    request: &Value,
) -> Result<String, crate::CoreError> {
    let null = builtin(request, "Null")?;
    if !engine.disjoint(a, null)? || b.is_some_and(|b| engine.disjoint(b, null).is_ok_and(|v| !v)) {
        engine.combine("union", t, null)
    } else {
        Ok(t.into())
    }
}
fn plan(
    engine: &mut Engine,
    mut value: Value,
    t: &str,
    a: &str,
    b: Option<&str>,
    request: &Value,
) -> Result<Value, crate::CoreError> {
    value["type"] = json!(nullable(engine, t, a, b, request)?);
    Ok(value)
}

pub(crate) fn analyze(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let a = request["left"].as_str().unwrap_or("0");
    let b = request["right"].as_str().unwrap_or("0");
    match request["method"].as_str().unwrap_or("") {
        "temporal_info" => Ok(json!(info(engine, a, request)?)),
        "temporal_accepts" => {
            let Some(i) = info(engine, a, request)? else {
                return Ok(Value::Null);
            };
            let mut n = (*engine.node(&i.dtype)?).clone();
            n.temporal = i.kind.into();
            engine.accepts(&n, &request["value"]).map(|v| json!(v))
        }
        "temporal_duration" => {
            let count = request["value"]
                .as_f64()
                .filter(|v| v.is_finite() && v.fract() == 0.)
                .ok_or("duration count must be a finite integer")?;
            let name = request["name"].as_str().unwrap_or("");
            let key = builtin(request, name)?;
            let step = engine.node(key)?.step.ok_or("unknown duration unit")?;
            Ok(json!({"type":key,"value":count*step}))
        }
        "temporal_method" => {
            let Some(i) = info(engine, a, request)? else {
                return Ok(Value::Null);
            };
            let key = request["name"].as_str().unwrap_or("");
            let unit = key
                .strip_prefix("to_")
                .map(|v| if v == "date" { "day" } else { v });
            if let Some(unit) = unit {
                let mut chars = unit.chars();
                let name = chars
                    .next()
                    .map(|v| v.to_uppercase().to_string() + chars.as_str())
                    .unwrap_or_default();
                if i.kind == "instant" && INSTANTS.contains(&name.as_str()) {
                    let target = builtin(request, &name)?;
                    let current = clean(engine, a, request)?;
                    if engine.subtype(&current, target)? {
                        return Ok(json!({"action":"identity"}));
                    }
                    return plan(
                        engine,
                        json!({"action":"round","call":if unit=="week"{"utc_week".into()}else{format!("utc_period_{unit}")}}),
                        target,
                        a,
                        None,
                        request,
                    );
                }
            }
            if i.kind == "instant" && key == "to_datetime" {
                return Ok(json!({"action":"identity"}));
            }
            if key == "in_seconds" && i.kind == "duration" {
                return plan(
                    engine,
                    json!({"action":"cast"}),
                    builtin(
                        request,
                        if i.step.is_some() {
                            "Integer"
                        } else {
                            "Number"
                        },
                    )?,
                    a,
                    None,
                    request,
                );
            }
            if key == "in_months" && i.kind == "calendar" {
                return plan(
                    engine,
                    json!({"action":"cast"}),
                    builtin(request, "Integer")?,
                    a,
                    None,
                    request,
                );
            }
            Ok(Value::Null)
        }
        "temporal_operation" => {
            let Some(i) = info(engine, a, request)? else {
                return Ok(Value::Null);
            };
            let key = request["name"].as_str().unwrap_or("");
            if key == "sum" && i.kind != "instant" {
                return Ok(json!(a));
            }
            if key == "avg" && i.kind == "duration" {
                return Ok(json!(builtin(request, "Duration")?));
            }
            if matches!(key, "min" | "max" | "lag") {
                let raw = request["raw_type"].as_str().unwrap_or("0");
                let null = engine.combine("intersection", raw, builtin(request, "Null")?)?;
                let clean = clean(engine, a, request)?;
                return Ok(json!(engine.combine("union", &clean, &null)?));
            }
            Ok(Value::Null)
        }
        "temporal_binary" => {
            let op = request["operator"].as_str().unwrap_or("");
            let (mut ai, mut bi) = (info(engine, a, request)?, info(engine, b, request)?);
            if ai.is_none() && bi.is_none() {
                return Ok(Value::Null);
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
            let finish = |engine: &mut Engine, mut value: Value, t: &str| {
                value["swap"] = json!(swap);
                plan(engine, value, t, a, Some(b), request)
            };
            if let Some(ref ai) = ai {
                if ai.kind == "instant" {
                    if let Some(ref bi) = bi {
                        if bi.kind == "instant" && op == "-" {
                            let bound =
                                common(engine, &ai.dtype, &bi.dtype, &INSTANTS[3..], request)?;
                            let step = engine.node(&bound)?.step;
                            let mut target = builtin(request, "Duration")?.to_owned();
                            for name in DURATIONS {
                                let n = engine.node(builtin(request, name)?)?;
                                if step.zip(n.step).is_some_and(|(a, b)| a % b == 0.) {
                                    target = n.key.clone();
                                    break;
                                }
                            }
                            return finish(engine, json!({"action":"elapsed"}), &target);
                        }
                    }
                    let bi = bi
                        .as_ref()
                        .filter(|i| i.kind != "instant" && matches!(op, "+" | "-"))
                        .ok_or(
                            "a timestamp accepts a duration; timestamp + timestamp is undefined",
                        )?;
                    let mut target = builtin(request, "Time")?.to_owned();
                    if bi.kind == "duration" {
                        for name in INSTANTS {
                            let n = engine.node(builtin(request, name)?)?;
                            if n.step.zip(bi.step).is_some_and(|(a, b)| b % a == 0.)
                                && engine.subtype(&ai.dtype, &n.key)?
                            {
                                target = n.key.clone();
                                break;
                            }
                        }
                    } else if ai.name == "Year" && bi.name == "Years" {
                        target = builtin(request, "Year")?.into();
                    } else if engine.subtype(&ai.dtype, builtin(request, "Quarter")?)?
                        && engine.subtype(&bi.dtype, builtin(request, "Quarters")?)?
                    {
                        target = builtin(request, "Quarter")?.into();
                    } else if engine.subtype(&ai.dtype, builtin(request, "Month")?)? {
                        target = builtin(request, "Month")?.into();
                    } else {
                        target = common(
                            engine,
                            &ai.dtype,
                            builtin(request, "Day")?,
                            INSTANTS,
                            request,
                        )?;
                    }
                    let date_result = engine.subtype(&target, builtin(request, "Day")?)?;
                    return finish(
                        engine,
                        json!({"action":"add","call":if bi.kind=="calendar"{"add_calendar_months"}else{"add_elapsed_seconds"},"negate":op=="-","date_result":date_result}),
                        &target,
                    );
                }
            }
            if let (Some(ref ai), Some(ref bi)) = (&ai, &bi) {
                if ai.kind == bi.kind && ai.kind != "instant" && op == "/" {
                    return finish(
                        engine,
                        json!({"action":"binary"}),
                        builtin(request, "Number")?,
                    );
                }
                if ai.kind == bi.kind && matches!(op, "+" | "-") {
                    let t = common(
                        engine,
                        &ai.dtype,
                        &bi.dtype,
                        if ai.kind == "duration" {
                            DURATIONS
                        } else {
                            CALENDAR
                        },
                        request,
                    )?;
                    return finish(engine, json!({"action":"binary"}), &t);
                }
            }
            if let Some(ref ai) = ai {
                if ai.kind != "instant" && bi.is_none() && matches!(op, "*" | "/") {
                    if !engine.subtype(b, builtin(request, "Number")?)? {
                        return Err("duration scale must be numeric".into());
                    }
                    let t = if op == "*" && engine.subtype(b, builtin(request, "Integer")?)? {
                        ai.dtype.as_str()
                    } else {
                        builtin(request, "Duration")?
                    };
                    if ai.kind == "calendar" && t == builtin(request, "Duration")? {
                        return Err("calendar duration requires an integer multiplier".into());
                    }
                    return finish(engine, json!({"action":"binary"}), t);
                }
            }
            Err(format!("incompatible temporal operands for {op}").into())
        }
        method => Err(format!("unknown temporal operation {method}").into()),
    }
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    if request["method"] == "instant_cast" && request["kind"].is_null() {
        let dtype = request["dtype"]
            .as_str()
            .ok_or("missing instant source type")?;
        let kind = crate::context::with_sets(|sets| crate::semantics::storage_kind(sets, dtype))?;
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

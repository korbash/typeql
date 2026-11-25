//! Test-only Snowflake subset adapter. Unknown syntax/functions fail at execution;
//! this is not a production compiler or a substitute for live Snowflake checks.
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, SecondsFormat, Timelike, Utc};
use rusqlite::{
    functions::FunctionFlags,
    types::{Value as Cell, ValueRef},
    Connection,
};
use serde_json::{json, Value as Json};
use sqlparser::{ast::*, dialect::SnowflakeDialect, parser::Parser};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
};

fn expr(sql: &str) -> Expr {
    Parser::new(&SnowflakeDialect {})
        .try_with_sql(sql)
        .unwrap()
        .parse_expr()
        .unwrap()
}
fn args(f: &Function) -> Vec<Expr> {
    let FunctionArguments::List(list) = &f.args else {
        panic!("unsupported function arguments: {f}")
    };
    list.args
        .iter()
        .map(|a| match a {
            FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => e.clone(),
            _ => panic!("unsupported argument {a}"),
        })
        .collect()
}
fn placeholders<T: Visit>(tree: &T) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let _ = visit_expressions(tree, |e| {
        if let Expr::Value(v) = e {
            if let Value::Placeholder(p) = &v.value {
                found.insert(p.trim_start_matches(':').to_owned());
            }
        }
        ControlFlow::<()>::Continue(())
    });
    found
}
struct Validate {
    withs: usize,
}
impl Visitor for Validate {
    type Break = ();
    fn pre_visit_query(&mut self, q: &Query) -> ControlFlow<()> {
        if let Some(with) = &q.with {
            self.withs += 1;
            assert!(self.withs <= 1, "nested WITH");
            let names: BTreeSet<_> = with
                .cte_tables
                .iter()
                .map(|c| c.alias.name.to_string())
                .collect();
            assert_eq!(names.len(), with.cte_tables.len(), "duplicate CTE");
            let mut seen = BTreeSet::new();
            for c in &with.cte_tables {
                let _ = visit_relations(&c.query, |name| {
                    let name = name.to_string();
                    assert!(
                        !names.contains(&name) || seen.contains(&name),
                        "forward CTE reference: {name}"
                    );
                    ControlFlow::<()>::Continue(())
                });
                seen.insert(c.alias.name.to_string());
            }
        }
        ControlFlow::Continue(())
    }
    fn pre_visit_table_factor(&mut self, t: &TableFactor) -> ControlFlow<()> {
        assert!(!matches!(t, TableFactor::Derived { .. }), "derived table");
        ControlFlow::Continue(())
    }
}
struct Translate;
/// Snowflake sorts nulls last in ascending and first in descending order
/// unless the order names it; SQLite does the opposite.
fn snowflake_null_order(order: &mut [OrderByExpr]) {
    for item in order {
        if item.options.nulls_first.is_none() {
            item.options.nulls_first = Some(matches!(item.options.sort, Some(OrderBySort::Desc)));
        }
    }
}
impl VisitorMut for Translate {
    type Break = ();
    fn pre_visit_table_factor(&mut self, table: &mut TableFactor) -> ControlFlow<()> {
        if let TableFactor::TableFunction {
            expr: Expr::Function(flatten),
            alias,
        } = table
        {
            if flatten.name.to_string().eq_ignore_ascii_case("FLATTEN") {
                let FunctionArguments::List(arguments) = &flatten.args else {
                    panic!("unsupported FLATTEN arguments");
                };
                assert_eq!(arguments.args.len(), 1, "unsupported FLATTEN options");
                let argument = match &arguments.args[0] {
                    FunctionArg::Named {
                        name,
                        arg: FunctionArgExpr::Expr(input),
                        ..
                    } if name.value.eq_ignore_ascii_case("INPUT") => input,
                    _ => panic!("expected FLATTEN INPUT"),
                };
                let Expr::Function(parse) = argument else {
                    panic!("expected PARSE_JSON input")
                };
                assert!(parse.name.to_string().eq_ignore_ascii_case("PARSE_JSON"));
                let inputs = args(parse);
                assert_eq!(inputs.len(), 1);
                let mut parsed = Parser::parse_sql(
                    &SnowflakeDialect {},
                    &format!("SELECT value FROM json_each({})", inputs[0]),
                )
                .unwrap();
                let Statement::Query(query) = parsed.remove(0) else {
                    unreachable!()
                };
                let SetExpr::Select(mut select) = *query.body else {
                    unreachable!()
                };
                let mut replacement = select.from.remove(0).relation;
                if let TableFactor::Table { alias: target, .. } = &mut replacement {
                    *target = alias.clone();
                }
                *table = replacement;
            }
        }
        ControlFlow::Continue(())
    }
    fn post_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        if let Some(OrderBy {
            kind: OrderByKind::Expressions(order),
            ..
        }) = &mut query.order_by
        {
            snowflake_null_order(order);
        }
        ControlFlow::Continue(())
    }
    fn post_visit_expr(&mut self, e: &mut Expr) -> ControlFlow<()> {
        match e {
            Expr::Cast {
                expr: inner,
                data_type,
                kind,
                ..
            } => {
                *kind = CastKind::Cast;
                if data_type.to_string().starts_with("TIMESTAMP") {
                    *e = expr(&format!("TO_TIMESTAMP_TZ({inner})"));
                } else if data_type.to_string() == "DATE" {
                    *e = expr(&format!("TO_DATE({inner})"));
                } else if matches!(inner.as_ref(), Expr::Function(call) if call.name.to_string().eq_ignore_ascii_case("GET"))
                {
                    match data_type.to_string().replace(' ', "").as_str() {
                        "DOUBLE" => *e = expr(&format!("TO_DOUBLE({inner})")),
                        "NUMBER(38,0)" | "INTEGER" => {
                            *e = expr(&format!("TYPEQL_VARIANT_INTEGER({inner})"))
                        }
                        _ => {}
                    }
                }
            }
            Expr::BinaryOp {
                left,
                op: BinaryOperator::Divide,
                right,
            } => {
                // Snowflake rejects the whole query on a zero divisor; SQLite
                // would silently return NULL.
                **left = expr(&format!("(1.0 * {left})"));
                **right = expr(&format!("TYPEQL_DIVISOR({right})"));
            }
            Expr::Function(f) if f.over.is_some() => {
                if let Some(WindowType::WindowSpec(spec)) = &mut f.over {
                    snowflake_null_order(&mut spec.order_by);
                }
            }
            Expr::Function(f) if f.name.to_string().eq_ignore_ascii_case("CONTAINS") => {
                let a = args(f);
                assert_eq!(a.len(), 2);
                *e = expr(&format!("(INSTR({}, {}) > 0)", a[0], a[1]));
            }
            Expr::Function(f) if f.name.to_string().eq_ignore_ascii_case("COUNT_IF") => {
                let a = args(f);
                assert_eq!(a.len(), 1);
                let suffix = f
                    .over
                    .as_ref()
                    .map(|o| format!(" OVER {o}"))
                    .unwrap_or_default();
                *e = expr(&format!(
                    "SUM(CASE WHEN {} THEN 1 ELSE 0 END){suffix}",
                    a[0]
                ));
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}
pub fn translate(sql: &str, parameters: &Json, bindings: &Json) -> String {
    let statements = Parser::parse_sql(&SnowflakeDialect {}, sql)
        .unwrap_or_else(|e| panic!("Snowflake parse: {e}"));
    assert_eq!(statements.len(), 1);
    assert!(matches!(statements[0], Statement::Query(_)));
    let _ = statements.visit(&mut Validate { withs: 0 });
    let declared: BTreeSet<String> = parameters
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(placeholders(&statements), declared, "parameter contract");
    let bound = typeql_lsp::web::bind_sql(&json!({"sql":sql,"parameters":parameters}), bindings)
        .unwrap_or_else(|e| panic!("fixture bindings: {e}"));
    let mut statements = Parser::parse_sql(&SnowflakeDialect {}, &bound).unwrap();
    let _ = VisitMut::visit(&mut statements, &mut Translate);
    statements[0].to_string()
}
fn json_cell(v: ValueRef<'_>) -> Json {
    match v {
        ValueRef::Null => Json::Null,
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(n) => json!(n),
        ValueRef::Text(s) => json!(std::str::from_utf8(s).unwrap()),
        ValueRef::Blob(b) => serde_json::from_slice(b).unwrap(),
    }
}
fn cell(v: &Json) -> Cell {
    match v {
        Json::Null => Cell::Null,
        Json::Bool(b) => Cell::Integer(i64::from(*b)),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Cell::Integer(i)
            } else {
                Cell::Real(n.as_f64().unwrap())
            }
        }
        Json::String(s) => Cell::Text(s.clone()),
        _ => Cell::Blob(serde_json::to_vec(v).unwrap()),
    }
}
fn parse(s: &str) -> Result<DateTime<FixedOffset>, String> {
    DateTime::parse_from_rfc3339(s)
        .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%#z"))
        .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %:z"))
        .or_else(|_| {
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().fixed_offset())
        })
        .map_err(|e| e.to_string())
}
fn stamp(d: DateTime<FixedOffset>) -> Json {
    json!(d.to_rfc3339_opts(SecondsFormat::AutoSi, true))
}
fn scalar(name: &str, a: &[Json]) -> Result<Json, String> {
    if name != "ARRAY_CONSTRUCT" && a.iter().any(Json::is_null) {
        return Ok(Json::Null);
    }
    let text = |i: usize| {
        a[i].as_str()
            .or_else(|| {
                a[i]["__snowflake_scalar"]
                    .as_str()
                    .and_then(|_| a[i]["text"].as_str())
            })
            .ok_or_else(|| format!("{name}: expected string"))
    };
    let date = |i: usize| parse(text(i)?);
    let result = match name {
        "ARRAY_CONSTRUCT" => Json::Array(a.to_vec()),
        "GET" => a[0]
            .as_array()
            .ok_or("GET expects array")?
            .get(a[1].as_u64().ok_or("GET index")? as usize)
            .cloned()
            .unwrap_or(Json::Null),
        "TO_VARIANT" => a[0].clone(),
        "IS_ARRAY" => json!(a[0].is_array()),
        "TYPEOF" => json!(match &a[0] {
            Json::Bool(_) => "BOOLEAN",
            Json::Number(value) if value.is_f64() => "DOUBLE",
            Json::Number(_) => "INTEGER",
            Json::String(_) => "VARCHAR",
            Json::Array(_) => "ARRAY",
            Json::Object(value) => value
                .get("__snowflake_scalar")
                .and_then(Json::as_str)
                .unwrap_or("OBJECT"),
            Json::Null => "NULL",
        }),
        "SPLIT_PART" => {
            let index = a[2].as_u64().ok_or("SPLIT_PART expects a positive index")?;
            json!(text(0)?
                .split(text(1)?)
                .nth(index.saturating_sub(1) as usize)
                .unwrap_or(""))
        }
        "REPEAT" => {
            json!(text(0)?.repeat(a[1].as_i64().ok_or("REPEAT expects a count")?.max(0) as usize))
        }
        "TO_JSON" => Json::String(a[0].to_string()),
        "PARSE_JSON" => serde_json::from_str(text(0)?).map_err(|e| e.to_string())?,
        "FLOOR" => json!(a[0].as_f64().ok_or("FLOOR value")?.floor()),
        "TYPEQL_DIVISOR" if a[0].as_f64() == Some(0.0) => return Err("Division by zero".into()),
        "TYPEQL_DIVISOR" => a[0].clone(),
        "TO_DOUBLE" if a[0].is_null() => Json::Null,
        "TYPEQL_VARIANT_INTEGER" if a[0].is_null() => Json::Null,
        "TYPEQL_VARIANT_INTEGER" => {
            let value = a[0]
                .as_i64()
                .or_else(|| a[0].as_str()?.parse().ok())
                .ok_or_else(|| format!("cannot convert VARIANT {} to INTEGER", a[0]))?;
            json!(value)
        }
        "TO_DOUBLE" => {
            // JSON and SQLite do not share Snowflake's nonfinite FLOAT
            // values. Preserve the sentinel spellings for these comparisons.
            if matches!(a[0].as_str(), Some("NaN" | "inf" | "-inf")) {
                a[0].clone()
            } else {
                json!(a[0]
                    .as_f64()
                    .or_else(|| a[0].as_str()?.parse().ok())
                    .ok_or_else(|| format!("TO_DOUBLE cannot convert {}", a[0]))?)
            }
        }
        "TO_NUMBER" if a[1] == 38 && a[2] == 0 => {
            let digits = text(0)?;
            if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("NUMBER(38,0) fixture coefficient must contain only digits".into());
            }
            let digits = digits.trim_start_matches('0');
            if digits.len() > 38 {
                return Err("NUMBER(38,0) fixture coefficient exceeds 38 digits".into());
            }
            // The only consumer is TO_VARCHAR, so keep all 38 digits outside
            // SQLite's 64-bit integer and floating-point conversions.
            json!(if digits.is_empty() { "0" } else { digits })
        }
        "TO_TIMESTAMP_TZ" => stamp(date(0)?.with_timezone(&Utc).fixed_offset()),
        "TO_DATE" => stamp(
            date(0)?
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .fixed_offset(),
        ),
        "TO_VARCHAR" | "TO_CHAR" => {
            if a.len() == 2 {
                match text(1)? {
                    "YYYY-MM-DD" => json!(date(0)?.format("%Y-%m-%d").to_string()),
                    "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM" => {
                        json!(date(0)?.to_rfc3339_opts(SecondsFormat::Nanos, false))
                    }
                    "TME" => json!(format!(
                        "{:E}",
                        a[0].as_f64().ok_or("TME expects a number")?
                    )),
                    f => return Err(format!("unsupported format {f}")),
                }
            } else {
                json!(text(0)
                    .map(str::to_owned)
                    .unwrap_or_else(|_| a[0].to_string()))
            }
        }
        "CONVERT_TIMEZONE" => {
            let d = date(1)?;
            let offset = match text(0)? {
                "UTC" => 0,
                "Europe/Moscow" if d.year() >= 2015 => 3 * 3600,
                zone => return Err(format!("unsupported fixture timezone {zone}")),
            };
            stamp(d.with_timezone(&FixedOffset::east_opt(offset).unwrap()))
        }
        "DAYOFWEEKISO" => json!(date(0)?.weekday().number_from_monday()),
        "DATE_TRUNC" => {
            let unit = text(0)?;
            let mut d = date(1)?.with_nanosecond(0).unwrap();
            if unit != "second" {
                d = d.with_second(0).unwrap();
            }
            if !["second", "minute"].contains(&unit) {
                d = d.with_minute(0).unwrap();
            }
            if !["second", "minute", "hour"].contains(&unit) {
                d = d.with_hour(0).unwrap();
            }
            if ["month", "quarter", "year"].contains(&unit) {
                d = d.with_day(1).unwrap();
            }
            match unit {
                "second" | "minute" | "hour" | "day" | "month" => {}
                "week" => d -= Duration::days(d.weekday().num_days_from_monday() as i64),
                "quarter" => d = d.with_month(1 + 3 * ((d.month() - 1) / 3)).unwrap(),
                "year" => d = d.with_month(1).unwrap(),
                _ => return Err(format!("unsupported trunc {unit}")),
            };
            stamp(d)
        }
        "DATEADD" => {
            let unit = text(0)?;
            let n = a[1].as_f64().ok_or("DATEADD count")?;
            let d = date(2)?;
            if unit == "month" {
                let index = d.year() * 12 + d.month0() as i32 + n as i32;
                let year = index.div_euclid(12);
                let month = index.rem_euclid(12) as u32 + 1;
                let mut day = d.day();
                let target = loop {
                    if let Some(x) = NaiveDate::from_ymd_opt(year, month, day) {
                        break x;
                    }
                    day -= 1;
                };
                stamp(
                    target
                        .and_time(d.time())
                        .and_local_timezone(*d.offset())
                        .unwrap(),
                )
            } else {
                let factor = match unit {
                    "nanosecond" => 1.0,
                    "second" => 1e9,
                    "minute" => 60e9,
                    "hour" => 3600e9,
                    "day" => 86400e9,
                    _ => return Err(format!("unsupported dateadd {unit}")),
                };
                stamp(d + Duration::nanoseconds((n * factor).round() as i64))
            }
        }
        "DATEDIFF" => {
            let delta = date(2)? - date(1)?;
            match text(0)? {
                "nanosecond" => json!(delta.num_nanoseconds().ok_or("date overflow")?),
                "second" => json!(date(2)?.timestamp() - date(1)?.timestamp()),
                "day" => json!(delta.num_days()),
                u => return Err(format!("unsupported datediff {u}")),
            }
        }
        _ => return Err(format!("unknown fixture function {name}")),
    };
    Ok(result)
}
fn register(db: &Connection) {
    for (name, arity) in [
        ("ARRAY_CONSTRUCT", -1),
        ("GET", 2),
        ("FLOOR", 1),
        ("TYPEQL_DIVISOR", 1),
        ("TO_VARIANT", 1),
        ("IS_ARRAY", 1),
        ("TYPEOF", 1),
        ("SPLIT_PART", 3),
        ("REPEAT", 2),
        ("TO_JSON", 1),
        ("PARSE_JSON", 1),
        ("TO_DOUBLE", 1),
        ("TYPEQL_VARIANT_INTEGER", 1),
        ("TO_NUMBER", 3),
        ("TO_TIMESTAMP_TZ", 1),
        ("TO_DATE", 1),
        ("TO_VARCHAR", -1),
        ("TO_CHAR", 2),
        ("CONVERT_TIMEZONE", 2),
        ("DAYOFWEEKISO", 1),
        ("DATE_TRUNC", 2),
        ("DATEADD", 3),
        ("DATEDIFF", 3),
    ] {
        db.create_scalar_function(
            name,
            arity,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            move |ctx| {
                let a: Vec<_> = (0..ctx.len()).map(|i| json_cell(ctx.get_raw(i))).collect();
                let value =
                    scalar(name, &a).map_err(|e| rusqlite::Error::UserFunctionError(e.into()))?;
                // Keep VARIANT scalars distinguishable from ordinary strings/numbers.
                Ok(if name == "TO_VARIANT" && !value.is_null() {
                    Cell::Blob(serde_json::to_vec(&value).unwrap())
                } else {
                    cell(&value)
                })
            },
        )
        .unwrap();
    }
}
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}
fn normalize(v: &Json, dates: bool) -> Json {
    match v {
        Json::Bool(b) => json!(if *b { 1.0 } else { 0.0 }),
        // Large integer results must compare exactly: rounding through f64
        // would make distinct integer identities compare equal.
        Json::Number(n)
            if n.as_i64().is_some_and(|i| i.unsigned_abs() >= (1 << 53))
                || n.as_u64().is_some_and(|i| i >= (1 << 53)) =>
        {
            v.clone()
        }
        Json::Number(n) => json!((n.as_f64().unwrap() * 1e9).round() / 1e9),
        Json::String(s) if dates && s.len() >= 10 && parse(s).is_ok() => json!(&s[..10]),
        Json::Array(a) => Json::Array(a.iter().map(|v| normalize(v, dates)).collect()),
        Json::Object(o) => Json::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), normalize(v, dates)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        _ => v.clone(),
    }
}
fn bag(rows: &[Json], dates: bool) -> BTreeMap<String, usize> {
    let mut result = BTreeMap::new();
    for row in rows {
        *result.entry(normalize(row, dates).to_string()).or_default() += 1;
    }
    result
}
/// Size and join profile of generated SQL. VARIANT joins are equality joins
/// and `IN` semi-joins on array-valued fact or read-row identities.
pub fn sql_metrics(sql: &str) -> BTreeMap<&'static str, usize> {
    let joins = sql
        .lines()
        .filter(|line| line.trim_start().starts_with("LEFT JOIN"))
        .filter(|line| {
            line.split_once(" ON ").is_some_and(|(_, on)| {
                on.contains("\"__typeql_fact_identity\"")
                    || on.contains("\"__typeql_read_identity\"")
            })
        })
        .count();
    let semi = sql.matches("IN (SELECT \"__value\" FROM").count();
    BTreeMap::from([
        ("bytes", sql.len()),
        ("max_line", sql.lines().map(str::len).max().unwrap_or(0)),
        ("fact_joins", joins),
        ("semi_joins", semi),
        ("variant_joins", joins + semi),
        ("windows", sql.matches(" OVER (").count()),
        // A row number over all stored columns synthesizing a read identity.
        // Row keys replace it (semantics §5.4); formula windows stay.
        (
            "service_windows",
            sql.matches("ROW_NUMBER() OVER (PARTITION BY ARRAY_CONSTRUCT(")
                .count(),
        ),
        (
            "unions",
            sql.lines().filter(|line| line.trim() == "UNION").count(),
        ),
        (
            "union_alls",
            sql.lines()
                .filter(|line| line.trim() == "UNION ALL")
                .count(),
        ),
    ])
}
fn check_shape(query: &Json, sql: &str) {
    let name = &query["name"];
    let shape = &query["shape"];
    let metrics = sql_metrics(sql);
    println!(
        "sql-metrics {} {}",
        name.as_str().unwrap_or_default(),
        metrics
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    if let Some(limit) = shape["max_bytes"].as_u64() {
        assert!(
            sql.len() as u64 <= limit,
            "{name}: SQL has {} bytes, limit {limit}\n{sql}",
            sql.len()
        );
    }
    for (metric, expected) in shape["metrics"].as_object().into_iter().flatten() {
        let actual = metrics
            .get(metric.as_str())
            .unwrap_or_else(|| panic!("{name}: unknown SQL metric {metric}"));
        assert_eq!(
            Some(*actual as u64),
            expected.as_u64(),
            "{name}: SQL metric {metric}\n{sql}"
        );
    }
    for (fragment, expected) in shape["counts"].as_object().into_iter().flatten() {
        assert_eq!(
            Some(sql.matches(fragment.as_str()).count() as u64),
            expected.as_u64(),
            "{name}: occurrences of {fragment:?}\n{sql}"
        );
    }
    for property in ["contains", "excludes"] {
        for fragment in shape[property].as_array().into_iter().flatten() {
            let fragment = fragment.as_str().expect("SQL fragment must be text");
            assert_eq!(
                sql.contains(fragment),
                property == "contains",
                "{name}: {property} {fragment:?}\n{sql}"
            );
        }
    }
    if let Some(fields) = shape["fields"].as_object() {
        for (pointer, expected) in fields {
            assert_eq!(query.pointer(pointer), Some(expected), "{name}: {pointer}");
        }
    }
    if let Some(names) = shape["columns"].as_array() {
        let actual: Vec<_> = list(&query["inspection"]["columns"])
            .iter()
            .map(|col| col["name"].clone())
            .collect();
        assert_eq!(&actual, names, "{name}: visible columns");
    }
    if let Some(names) = shape["parameter_names"].as_array() {
        let actual: Vec<_> = list(&query["parameters"])
            .iter()
            .map(|param| param["name"].clone())
            .collect();
        assert_eq!(&actual, names, "{name}: SQL parameters");
    }
    if let Some(text) = shape["dimension_type_contains"].as_str() {
        assert!(
            query["inspection"]["dimension"]["type"]["name"]
                .as_str()
                .unwrap()
                .contains(text),
            "{name}: dimension type"
        );
    }
    if let Some(columns) = shape["column_types"].as_object() {
        for (column, expected) in columns {
            let actual = list(&query["inspection"]["columns"])
                .iter()
                .find(|col| col["name"] == *column)
                .expect("expected visible column");
            if let Some(dtype) = expected.get("type") {
                assert_eq!(&actual["type"]["name"], dtype, "{name}: type of {column}");
            }
            if let Some(nullable) = expected.get("nullable") {
                assert_eq!(
                    &actual["nullable"], nullable,
                    "{name}: nullability of {column}"
                );
            }
        }
    }
}

pub fn check(group: &Json, dates: bool) -> usize {
    let db = Connection::open_in_memory().unwrap();
    register(&db);
    let mut schemas = BTreeSet::new();
    for t in list(&group["tables"]) {
        let schema = t["database"].as_str().unwrap();
        if schemas.insert(schema) && schema != "main" {
            db.execute_batch(&format!("ATTACH DATABASE ':memory:' AS {}", quote(schema)))
                .unwrap();
        }
        let target = format!("{}.{}", quote(schema), quote(t["name"].as_str().unwrap()));
        let fields = t["fields"].as_array().unwrap();
        let columns: Vec<_> = fields
            .iter()
            .map(|f| {
                format!(
                    "{} {}",
                    quote(f["name"].as_str().unwrap()),
                    match f["kind"].as_str().unwrap() {
                        "number" => "REAL",
                        "integer" => "INTEGER",
                        "string" | "date" | "datetime" | "time" => "TEXT",
                        "boolean" => "INTEGER",
                        "any" => "",
                        other => panic!("unknown kind {other}"),
                    }
                )
            })
            .collect();
        db.execute_batch(&format!("CREATE TABLE {target} ({})", columns.join(",")))
            .unwrap();
        for row in list(&t["rows"]) {
            let row = row.as_object().unwrap();
            let names: Vec<_> = row.keys().map(|s| quote(s)).collect();
            let values: Vec<_> = row
                .iter()
                .map(|(name, v)| {
                    let kind = fields.iter().find(|f| f["name"] == *name).unwrap()["kind"]
                        .as_str()
                        .unwrap();
                    if matches!(kind, "datetime" | "date") && !v.is_null() {
                        cell(&stamp(
                            parse(v.as_str().unwrap())
                                .unwrap()
                                .with_timezone(&Utc)
                                .fixed_offset(),
                        ))
                    } else {
                        cell(v)
                    }
                })
                .collect();
            db.execute(
                &format!(
                    "INSERT INTO {target} ({}) VALUES ({})",
                    names.join(","),
                    vec!["?"; names.len()].join(",")
                ),
                rusqlite::params_from_iter(values),
            )
            .unwrap();
        }
    }
    let queries = list(&group["queries"]);
    for q in queries {
        if let Some(expected) = q["expected_compile_error"].as_str() {
            let error = q["compile_error"]
                .as_str()
                .expect("expected saved SQL compilation to fail");
            assert!(error.contains(expected), "{}: {error}", q["name"]);
            continue;
        }
        let compiled = q["sql"].as_str().expect("missing fixture SQL");
        // Generated SQL joins CTEs; it has no subqueries in conditions.
        for subquery in ["IN (SELECT", "EXISTS ("] {
            assert!(
                !compiled.contains(subquery),
                "{}: generated SQL contains {subquery:?}\n{compiled}",
                q["name"]
            );
        }
        if q["shape"].is_object() {
            check_shape(q, compiled);
            if q.get("expected").is_none() && q.get("expected_error").is_none() {
                continue;
            }
        }
        let sql = translate(compiled, &q["parameters"], &group["bindings"]);
        let mut statement = db
            .prepare(&sql)
            .unwrap_or_else(|e| panic!("{}: {e}", q["name"]));
        if let Some(expected) = q["expected_error"].as_str() {
            let result = statement.query([]).and_then(|mut cursor| {
                while cursor.next()?.is_some() {}
                Ok(())
            });
            let error = result.expect_err("expected the query to reject inconsistent facts");
            assert!(
                error.to_string().contains(expected),
                "{}: {error}",
                q["name"]
            );
            continue;
        }
        let columns: Vec<_> = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let named = q["expected"]
            .as_array()
            .and_then(|r| r.first())
            .is_some_and(Json::is_object);
        let mut cursor = statement.query([]).unwrap();
        let mut rows = vec![];
        while let Some(row) = cursor
            .next()
            .unwrap_or_else(|e| panic!("{}: {e}", q["name"]))
        {
            let values: Vec<_> = (0..columns.len())
                .map(|i| match row.get_ref(i).unwrap() {
                    ValueRef::Blob(b) => json!(std::str::from_utf8(b).unwrap()),
                    v => json_cell(v),
                })
                .collect();
            rows.push(if named {
                Json::Object(columns.iter().cloned().zip(values).collect())
            } else {
                Json::Array(values)
            });
        }
        if let Some(expected) = q.get("expected") {
            assert_eq!(
                bag(&rows, dates),
                bag(list(expected), dates),
                "{}",
                q["name"]
            );
        }
    }
    list(&group["queries"]).len()
}

fn list(value: &Json) -> &[Json] {
    if let Some(values) = value.as_array() {
        values
    } else {
        assert!(
            value.as_object().is_some_and(|o| o.is_empty()),
            "expected fixture array: {value}"
        );
        &[]
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_values_keep_sql_null_and_quote_semantics() {
        let group = json!({"tables":[],"bindings":{"threshold":10,"selected":["x","y"]},"queries":[{"name":"bindings","parameters":[{"name":"threshold","value_type":"Number","role":"value"},{"name":"selected","encoding":"json_array","role":"set"}],
            "sql":"WITH \"r\" AS (SELECT 1 AS \"one\"), \"s\" AS (SELECT DISTINCT VALUE AS \"__value\" FROM TABLE(FLATTEN(INPUT => PARSE_JSON(:selected)))) SELECT 'a''b', :threshold / 4, CASE WHEN NULL IS NULL THEN NULL ELSE (\"n\".\"__value\" IS NOT NULL) END, CASE WHEN 'x' IS NULL THEN NULL ELSE (\"m\".\"__value\" IS NOT NULL) END FROM \"r\" LEFT JOIN \"s\" AS \"n\" ON NULL = \"n\".\"__value\" LEFT JOIN \"s\" AS \"m\" ON 'x' = \"m\".\"__value\"",
            "expected":[["a'b",2.5,null,true]]}]});
        assert_eq!(check(&group, false), 1);
    }
    #[test]
    fn bindings_support_arbitrary_names_typed_sets_and_empty_sets() {
        let group = json!({"tables":[],"bindings":{"factor":3,"enabled":false,"text":"O'Reilly","at":"2026-03-04T12:00:00Z","ids":[2,4],"none":[]},
            "queries":[{"name":"union","parameters":[{"name":"factor","value_type":"Number"},{"name":"enabled","value_type":"Boolean"},{"name":"text","value_type":"String"},{"name":"at","value_type":"DateTime"},{"name":"ids","encoding":"json_array"},{"name":"none","encoding":"json_array"}],
            "sql":"WITH \"r\" AS (SELECT 1 AS \"one\"), \"i\" AS (SELECT DISTINCT CAST(value AS DOUBLE) AS \"__value\" FROM TABLE(FLATTEN(INPUT => PARSE_JSON(:ids)))), \"e\" AS (SELECT DISTINCT VALUE AS \"__value\" FROM TABLE(FLATTEN(INPUT => PARSE_JSON(:none)))) SELECT :factor * 2, :enabled, :text, :at, (\"a\".\"__value\" IS NOT NULL), (\"b\".\"__value\" IS NOT NULL) FROM \"r\" LEFT JOIN \"i\" AS \"a\" ON 2 = \"a\".\"__value\" LEFT JOIN \"e\" AS \"b\" ON 2 = \"b\".\"__value\"",
            "expected":[[6,false,"O'Reilly","2026-03-04T12:00:00Z",true,false]]}]});
        assert_eq!(check(&group, false), 1);
    }

    #[test]
    fn sql_metrics_profile_variant_joins_windows_and_unions() {
        let sql = "WITH \"a\" AS (SELECT 1 AS \"x\", COUNT(*) OVER (PARTITION BY 1) AS \"c\"\nUNION\nSELECT 2, 1\nUNION ALL\nSELECT 3, 1)\nSELECT \"q\".\"x\"\nFROM \"a\" AS \"q\"\nLEFT JOIN \"a\" AS \"j\" ON \"q\".\"__typeql_fact_identity\" = \"j\".\"__typeql_fact_identity\"\nLEFT JOIN \"a\" AS \"k\" ON \"q\".\"x\" = \"k\".\"x\"\nWHERE \"q\".\"x\" IN (SELECT \"__value\" FROM \"a\")";
        let metrics = sql_metrics(sql);
        let expected = BTreeMap::from([
            ("bytes", sql.len()),
            ("max_line", 83),
            ("fact_joins", 1),
            ("semi_joins", 1),
            ("variant_joins", 2),
            ("windows", 1),
            ("service_windows", 0),
            ("unions", 1),
            ("union_alls", 1),
        ]);
        assert_eq!(metrics, expected);
        let numbered = "SELECT ROW_NUMBER() OVER (PARTITION BY ARRAY_CONSTRUCT(\"t\".\"x\") ORDER BY NULL) FROM \"t\"";
        assert_eq!(sql_metrics(numbered)["service_windows"], 1);
        let query = json!({"name":"q","shape":{"max_bytes":sql.len(),"metrics":{"variant_joins":2},"counts":{"UNION":2}}});
        check_shape(&query, sql);
    }

    #[test]
    #[should_panic(expected = "SQL metric windows")]
    fn sql_metrics_mismatch_fails() {
        check_shape(
            &json!({"name":"q","shape":{"metrics":{"windows":0}}}),
            "SELECT ROW_NUMBER() OVER (ORDER BY 1)",
        );
    }

    #[test]
    #[should_panic(expected = "limit 3")]
    fn sql_size_limit_fails() {
        check_shape(&json!({"name":"q","shape":{"max_bytes":3}}), "SELECT 1");
    }

    #[test]
    #[should_panic(expected = "fixture bindings")]
    fn declared_parameter_without_a_value_fails() {
        translate(
            "SELECT :threshold",
            &json!([{"name":"threshold","value_type":"Number"}]),
            &json!({}),
        );
    }

    #[test]
    #[should_panic(expected = "parameter contract")]
    fn undeclared_binding_fails() {
        translate("SELECT :threshold", &json!([]), &json!({"threshold":10}));
    }

    #[test]
    #[should_panic(expected = "forward CTE reference")]
    fn forward_cte_reference_fails() {
        translate(
            "WITH a AS (SELECT * FROM b), b AS (SELECT 1) SELECT * FROM a",
            &json!([]),
            &json!({}),
        );
    }

    fn run(sql: &str) -> Result<Vec<Json>, String> {
        let db = Connection::open_in_memory().unwrap();
        register(&db);
        let sql = translate(sql, &json!([]), &json!({}));
        let mut statement = db.prepare(&sql).map_err(|e| e.to_string())?;
        let width = statement.column_count();
        let mut cursor = statement.query([]).map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next().map_err(|e| e.to_string())? {
            rows.push(Json::Array(
                (0..width)
                    .map(|i| json_cell(row.get_ref(i).unwrap()))
                    .collect(),
            ));
        }
        Ok(rows)
    }

    #[test]
    fn raw_division_by_zero_fails_like_snowflake() {
        assert_eq!(
            run("SELECT 1 / 0").unwrap_err(),
            "Division by zero".to_string()
        );
        assert_eq!(
            run("SELECT 1 / NULLIF(0, 0), 3 / 2").unwrap(),
            vec![json!([null, 1.5])]
        );
    }

    #[test]
    fn default_null_order_matches_snowflake() {
        let rows = run("WITH \"t\" AS (SELECT NULL AS \"x\" UNION ALL SELECT 1 AS \"x\") SELECT \"x\", ROW_NUMBER() OVER (ORDER BY \"x\"), ROW_NUMBER() OVER (ORDER BY \"x\" DESC) FROM \"t\" ORDER BY \"x\"").unwrap();
        assert_eq!(rows, vec![json!([1, 1, 2]), json!([null, 2, 1])]);
    }

    #[test]
    fn calendar_boundary_and_unknown_timezone() {
        assert_eq!(
            scalar(
                "DATEADD",
                &[json!("month"), json!(1), json!("2026-01-31T23:30:00Z")]
            )
            .unwrap(),
            json!("2026-02-28T23:30:00Z")
        );
        assert_eq!(
            scalar(
                "CONVERT_TIMEZONE",
                &[json!("Europe/Moscow"), json!("2026-01-31T23:30:00Z")]
            )
            .unwrap(),
            json!("2026-02-01T02:30:00+03:00")
        );
        assert!(scalar(
            "CONVERT_TIMEZONE",
            &[json!("Unknown/Zone"), json!("2026-01-31T23:30:00Z")]
        )
        .is_err());
    }
}

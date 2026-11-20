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
fn expand_cube(body: &mut SetExpr) {
    match body {
        SetExpr::SetOperation { left, right, .. } => {
            expand_cube(left);
            expand_cube(right);
        }
        SetExpr::Select(select) => {
            let GroupByExpr::Expressions(groups, modifiers) = &select.group_by else {
                return;
            };
            assert!(modifiers.is_empty());
            let mut fixed = vec![];
            let mut cube = vec![];
            for e in groups {
                if let Expr::Cube(sets) = e {
                    for set in sets {
                        assert_eq!(set.len(), 1, "compound cube unsupported");
                        cube.push(set[0].clone());
                    }
                } else {
                    fixed.push(e.clone());
                }
            }
            if cube.is_empty() {
                return;
            }
            assert!(cube.len() < 8);
            let mut branches = vec![];
            for mask in 0..(1 << cube.len()) {
                let mut branch = select.clone();
                let selected: Vec<_> = fixed
                    .iter()
                    .cloned()
                    .chain(
                        cube.iter()
                            .enumerate()
                            .filter(|(i, _)| mask & (1 << i) != 0)
                            .map(|(_, e)| e.clone()),
                    )
                    .collect();
                branch.group_by = GroupByExpr::Expressions(selected, vec![]);
                // GROUPING must be replaced before nulling rolled-up keys.
                let _ = visit_expressions_mut(&mut branch.projection, |e| {
                    if let Expr::Function(f) = e {
                        if f.name.to_string().eq_ignore_ascii_case("GROUPING") {
                            let mut bits = 0;
                            for key in args(f) {
                                let i = cube
                                    .iter()
                                    .position(|e| same_expr(e, &key))
                                    .unwrap_or_else(|| {
                                        panic!(
                                            "GROUPING key {key} outside cube: {}",
                                            cube.iter()
                                                .map(ToString::to_string)
                                                .collect::<Vec<_>>()
                                                .join(", ")
                                        )
                                    });
                                bits = bits * 2 + usize::from(mask & (1 << i) == 0);
                            }
                            *e = expr(&bits.to_string());
                        }
                    }
                    ControlFlow::<()>::Continue(())
                });
                // Only projected keys/window partitions are rolled up; aggregate inputs retain rows.
                struct Rollup<'a> {
                    cube: &'a [Expr],
                    mask: usize,
                    aggregate_depth: usize,
                }
                impl VisitorMut for Rollup<'_> {
                    type Break = ();
                    fn pre_visit_expr(&mut self, e: &mut Expr) -> ControlFlow<()> {
                        if let Expr::Function(f) = e {
                            if ["SUM", "COUNT", "COUNT_IF", "AVG", "MIN", "MAX"]
                                .contains(&f.name.to_string().to_uppercase().as_str())
                            {
                                if self.aggregate_depth == 0 {
                                    let _ = VisitMut::visit(&mut f.over, self);
                                }
                                self.aggregate_depth += 1;
                            }
                        }
                        if self.aggregate_depth == 0
                            && self
                                .cube
                                .iter()
                                .enumerate()
                                .any(|(i, k)| self.mask & (1 << i) == 0 && same_expr(k, e))
                        {
                            *e = expr("NULL");
                        }
                        ControlFlow::Continue(())
                    }
                    fn post_visit_expr(&mut self, e: &mut Expr) -> ControlFlow<()> {
                        if let Expr::Function(f) = e {
                            if ["SUM", "COUNT", "COUNT_IF", "AVG", "MIN", "MAX"]
                                .contains(&f.name.to_string().to_uppercase().as_str())
                            {
                                self.aggregate_depth -= 1;
                            }
                        }
                        ControlFlow::Continue(())
                    }
                }
                let _ = VisitMut::visit(
                    &mut branch.projection,
                    &mut Rollup {
                        cube: &cube,
                        mask,
                        aggregate_depth: 0,
                    },
                );
                branches.push(SetExpr::Select(branch));
            }
            let mut combined = branches.remove(0);
            for right in branches {
                combined = SetExpr::SetOperation {
                    left: Box::new(combined),
                    op: SetOperator::Union,
                    set_quantifier: SetQuantifier::All,
                    right: Box::new(right),
                };
            }
            *body = combined;
        }
        _ => {}
    }
}
struct Translate;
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
    fn post_visit_query(&mut self, q: &mut Query) -> ControlFlow<()> {
        expand_cube(&mut q.body);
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
                }
            }
            Expr::BinaryOp {
                left,
                op: BinaryOperator::Divide,
                ..
            } => {
                **left = expr(&format!("(1.0 * {left})"));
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
    if !matches!(name, "ARRAY_CONSTRUCT" | "ARRAY_CONSTRUCT_COMPACT") && a.iter().any(Json::is_null)
    {
        return Ok(Json::Null);
    }
    let text = |i: usize| {
        a[i].as_str()
            .ok_or_else(|| format!("{name}: expected string"))
    };
    let date = |i: usize| parse(text(i)?);
    let result = match name {
        "ARRAY_CONSTRUCT" => Json::Array(a.to_vec()),
        "ARRAY_CONSTRUCT_COMPACT" => {
            Json::Array(a.iter().filter(|v| !v.is_null()).cloned().collect())
        }
        "GET" => a[0]
            .as_array()
            .ok_or("GET expects array")?
            .get(a[1].as_u64().ok_or("GET index")? as usize)
            .cloned()
            .unwrap_or(Json::Null),
        "TO_VARIANT" => a[0].clone(),
        "TO_JSON" => Json::String(a[0].to_string()),
        "PARSE_JSON" => serde_json::from_str(text(0)?).map_err(|e| e.to_string())?,
        "FLOOR" => json!(a[0].as_f64().ok_or("FLOOR value")?.floor()),
        "TO_DOUBLE" => json!(a[0]
            .as_f64()
            .or_else(|| a[0].as_str()?.parse().ok())
            .ok_or_else(|| format!("TO_DOUBLE cannot convert {}", a[0]))?),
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
                    f => return Err(format!("unsupported format {f}")),
                }
            } else {
                json!(a[0]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| a[0].to_string()))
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
        ("ARRAY_CONSTRUCT_COMPACT", -1),
        ("GET", 2),
        ("FLOOR", 1),
        ("TO_VARIANT", 1),
        ("TO_JSON", 1),
        ("PARSE_JSON", 1),
        ("TO_DOUBLE", 1),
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
fn check_shape(query: &Json, sql: &str) {
    let name = &query["name"];
    let shape = &query["shape"];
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
        if q["shape"].is_object() {
            check_shape(q, compiled);
            if let Some(other) = q["shape"]["different_cube_schema"].as_str() {
                let other = queries
                    .iter()
                    .find(|query| query["name"] == other)
                    .expect("missing comparison cube");
                let first = q["grouping"]["cube"]["schema"]
                    .as_str()
                    .expect("missing cube schema");
                let second = other["grouping"]["cube"]["schema"]
                    .as_str()
                    .expect("missing comparison cube schema");
                assert_ne!(first, second);
            }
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
fn same_expr(left: &Expr, right: &Expr) -> bool {
    fn canonical(value: &Expr) -> Expr {
        let mut value = value.clone();
        let _ = visit_expressions_mut(&mut value, |e| {
            if let Expr::Nested(inner) = e {
                *e = *inner.clone();
            }
            ControlFlow::<()>::Continue(())
        });
        value
    }
    canonical(left) == canonical(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_preserves_null_groups_totals_and_window_partitions() {
        let group = json!({"tables":[{"database":"fixture","name":"sales",
            "fields":[{"name":"day","kind":"number"},{"name":"country","kind":"string"},{"name":"amount","kind":"number"}],
            "rows":[{"day":1,"country":"A","amount":1},{"day":1,"country":null,"amount":2},
                    {"day":2,"country":"A","amount":3},{"day":2,"country":null,"amount":4}]}],
            "queries":[{"name":"cube_windows","parameters":[],"sql":
                "SELECT day, country, SUM(amount), GROUPING((country)), SUM(amount) - LAG(SUM(amount)) OVER (PARTITION BY country, GROUPING(country) ORDER BY day) FROM fixture.sales GROUP BY day, CUBE(country)",
                "expected":[[1,"A",1,0,null],[1,null,2,0,null],[2,"A",3,0,2],[2,null,4,0,2],
                            [1,null,3,1,null],[2,null,7,1,4]]}]});
        assert_eq!(check(&group, false), 1);
    }
    #[test]
    fn parameter_values_keep_sql_null_and_quote_semantics() {
        let group = json!({"tables":[],"bindings":{"threshold":10,"selected":["x","y"]},"queries":[{"name":"bindings","parameters":[{"name":"threshold","value_type":"Number","role":"value"},{"name":"selected","encoding":"json_array","role":"set"}],
            "sql":"SELECT 'a''b', :threshold / 4, NULL IN (SELECT VALUE FROM TABLE(FLATTEN(INPUT => PARSE_JSON(:selected)))), 'x' IN (SELECT VALUE FROM TABLE(FLATTEN(INPUT => PARSE_JSON(:selected))))",
            "expected":[["a'b",2.5,null,true]]}]});
        assert_eq!(check(&group, false), 1);
    }
    #[test]
    fn bindings_support_arbitrary_names_typed_sets_and_empty_sets() {
        let group = json!({"tables":[],"bindings":{"factor":3,"enabled":false,"text":"O'Reilly","at":"2026-03-04T12:00:00Z","ids":[2,4],"none":[]},
            "queries":[{"name":"union","parameters":[{"name":"factor","value_type":"Number"},{"name":"enabled","value_type":"Boolean"},{"name":"text","value_type":"String"},{"name":"at","value_type":"DateTime"},{"name":"ids","encoding":"json_array"},{"name":"none","encoding":"json_array"}],
            "sql":"SELECT :factor * 2, :enabled, :text, :at, 2 IN (SELECT CAST(value AS DOUBLE) FROM TABLE(FLATTEN(INPUT => PARSE_JSON(:ids)))), 2 IN (SELECT VALUE FROM TABLE(FLATTEN(INPUT => PARSE_JSON(:none))))",
            "expected":[[6,false,"O'Reilly","2026-03-04T12:00:00Z",true,false]]}]});
        assert_eq!(check(&group, false), 1);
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

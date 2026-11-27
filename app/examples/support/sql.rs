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

/// SQLite accepts a column from an arbitrary row of a group. Snowflake
/// requires every reference to be grouped or underneath an aggregate.
pub fn validate_grouped_projections(sql: &str) {
    struct Queries;
    impl Visitor for Queries {
        type Break = ();

        fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
            fn check(body: &SetExpr) {
                match body {
                    SetExpr::Select(select) => {
                        let GroupByExpr::Expressions(keys, _) = &select.group_by else {
                            return;
                        };
                        if keys.is_empty() {
                            return;
                        }
                        let terms = keys
                            .iter()
                            .flat_map(|key| match key {
                                Expr::GroupingSets(sets) => {
                                    sets.iter().flatten().cloned().collect()
                                }
                                key => vec![key.clone()],
                            })
                            .collect::<Vec<_>>();
                        struct Columns<'a> {
                            keys: &'a [Expr],
                            skip: usize,
                        }
                        impl Visitor for Columns<'_> {
                            type Break = ();
                            fn pre_visit_expr(&mut self, value: &Expr) -> ControlFlow<()> {
                                let aggregate = matches!(value, Expr::Function(call) if call.over.is_none()
                                    && matches!(call.name.to_string().to_ascii_uppercase().as_str(),
                                        "AVG" | "COUNT" | "MIN" | "MAX" | "SUM" | "COUNT_IF"
                                        | "ANY_VALUE"));
                                if self.skip > 0 || aggregate || self.keys.contains(value) {
                                    self.skip += 1;
                                } else {
                                    assert!(
                                        !matches!(
                                            value,
                                            Expr::Identifier(_) | Expr::CompoundIdentifier(_)
                                        ),
                                        "ungrouped SQL column {value}"
                                    );
                                }
                                ControlFlow::Continue(())
                            }
                            fn post_visit_expr(&mut self, _: &Expr) -> ControlFlow<()> {
                                self.skip = self.skip.saturating_sub(1);
                                ControlFlow::Continue(())
                            }
                        }
                        for item in &select.projection {
                            let value = match item {
                                SelectItem::UnnamedExpr(value)
                                | SelectItem::ExprWithAlias { expr: value, .. } => value,
                                _ => panic!("wildcard in grouped SQL"),
                            };
                            let _ = value.visit(&mut Columns {
                                keys: &terms,
                                skip: 0,
                            });
                        }
                    }
                    SetExpr::SetOperation { left, right, .. } => {
                        check(left);
                        check(right);
                    }
                    _ => {}
                }
            }
            check(&query.body);
            ControlFlow::Continue(())
        }
    }
    let statements =
        Parser::parse_sql(&SnowflakeDialect {}, sql).expect("grouping validation parse");
    let _ = statements.visit(&mut Queries);
}
impl Visitor for Validate {
    type Break = ();
    fn pre_visit_expr(&mut self, expression: &Expr) -> ControlFlow<()> {
        assert!(
            !matches!(
                expression,
                Expr::IsTrue(_)
                    | Expr::IsNotTrue(_)
                    | Expr::IsFalse(_)
                    | Expr::IsNotFalse(_)
                    | Expr::IsUnknown(_)
                    | Expr::IsNotUnknown(_)
            ),
            "unsupported Snowflake truth predicate: {expression}"
        );
        ControlFlow::Continue(())
    }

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
fn sqlite_grouping_sets(body: &mut SetExpr) {
    let select = match body {
        SetExpr::SetOperation { left, right, .. } => {
            sqlite_grouping_sets(left);
            sqlite_grouping_sets(right);
            return;
        }
        SetExpr::Select(select) => select,
        _ => return,
    };
    let GroupByExpr::Expressions(keys, modifiers) = &select.group_by else {
        return;
    };
    let [Expr::GroupingSets(sets)] = keys.as_slice() else {
        return;
    };
    assert!(modifiers.is_empty(), "unexpected GROUPING SETS modifier");

    let mut levels = sets.iter().map(|keys| {
        struct Mask<'a>(&'a [Expr]);
        impl VisitorMut for Mask<'_> {
            type Break = ();
            fn pre_visit_expr(&mut self, value: &mut Expr) -> ControlFlow<()> {
                if let Expr::Function(call) = value {
                    if call.name.to_string().eq_ignore_ascii_case("GROUPING") {
                        let mask = args(call).iter().fold(0u64, |mask, key| {
                            mask * 2 + u64::from(!self.0.contains(key))
                        });
                        *value = expr(&mask.to_string());
                    }
                }
                ControlFlow::Continue(())
            }
        }
        let mut level = select.clone();
        level.group_by = GroupByExpr::Expressions(keys.clone(), Vec::new());
        let _ = VisitMut::visit(&mut level, &mut Mask(keys));
        SetExpr::Select(level)
    });
    let first = levels.next().expect("GROUPING SETS must have a level");
    *body = levels.fold(first, |left, right| SetExpr::SetOperation {
        op: SetOperator::Union,
        set_quantifier: SetQuantifier::All,
        left: Box::new(left),
        right: Box::new(right),
    });
}

impl VisitorMut for Translate {
    type Break = ();
    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        sqlite_grouping_sets(&mut query.body);
        ControlFlow::Continue(())
    }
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
                } else if data_type.to_string() == "DECFLOAT" {
                    *e = expr(&format!("TO_DECFLOAT({inner})"));
                } else if data_type.to_string().replace(' ', "") == "NUMBER(38,0)" {
                    *e = expr(&format!("TYPEQL_VARIANT_INTEGER({inner})"));
                } else if matches!(data_type.to_string().as_str(), "DOUBLE" | "FLOAT") {
                    *e = expr(&format!("TO_DOUBLE({inner})"));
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
                op: op @ (BinaryOperator::And | BinaryOperator::Or),
                right,
            } => {
                // A SQL predicate is not an evaluation barrier. A function
                // call makes SQLite evaluate both sides before combining them.
                let name = if *op == BinaryOperator::And {
                    "TYPEQL_STRICT_AND"
                } else {
                    "TYPEQL_STRICT_OR"
                };
                *e = expr(&format!("{name}({left}, {right})"));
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
            Expr::Function(f)
                if f.name.to_string().eq_ignore_ascii_case("COUNT")
                    && matches!(&f.args, FunctionArguments::List(arguments)
                    if arguments.duplicate_treatment == Some(DuplicateTreatment::Distinct)
                        && arguments.args.len() > 1) =>
            {
                // SQLite supports one DISTINCT aggregate argument. Serialize
                // the already typed, non-null SQL columns for this test dialect.
                let args = args(f)
                    .into_iter()
                    .map(|arg| arg.to_string())
                    .collect::<Vec<_>>();
                let null = args
                    .iter()
                    .map(|arg| format!("({arg}) IS NULL"))
                    .collect::<Vec<_>>();
                *e = expr(&format!(
                    "COUNT(DISTINCT CASE WHEN {} THEN NULL ELSE ARRAY_CONSTRUCT({}) END)",
                    null.join(" OR "),
                    args.join(", ")
                ));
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
fn validated_query(sql: &str) -> Vec<Statement> {
    let statements = Parser::parse_sql(&SnowflakeDialect {}, sql)
        .unwrap_or_else(|e| panic!("Snowflake parse: {e}"));
    assert_eq!(statements.len(), 1);
    assert!(matches!(statements[0], Statement::Query(_)));
    let _ = statements.visit(&mut Validate { withs: 0 });
    statements
}

pub fn translate(sql: &str, parameters: &Json, bindings: &Json) -> String {
    let statements = validated_query(sql);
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
    json!({
        "__snowflake_scalar": "TIMESTAMP_TZ",
        "text": d.to_rfc3339_opts(SecondsFormat::Nanos, true),
    })
}
fn decimal_parts(text: &str) -> Option<(bool, String, i32)> {
    let (coefficient, exponent) = match text.split_once(['e', 'E']) {
        Some((coefficient, exponent)) => (coefficient, exponent.parse::<i32>().ok()?),
        None => (text, 0),
    };
    let negative = coefficient.starts_with('-');
    let coefficient = coefficient.trim_start_matches(['+', '-']);
    let fractional = coefficient
        .split_once('.')
        .map_or(0, |(_, tail)| tail.len());
    let digits = coefficient.replace('.', "");
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let significant = digits.trim_matches('0');
    if significant.is_empty() {
        return Some((false, "0".into(), 0));
    }
    let zeros = digits.len() - digits.trim_end_matches('0').len();
    let exponent = exponent
        .checked_sub(i32::try_from(fractional).ok()?)?
        .checked_add(i32::try_from(zeros).ok()?)?;
    Some((negative, significant.into(), exponent))
}

fn sqlite_decimal(text: &str) -> Option<Json> {
    let text = text.trim();
    if let Ok(value) = text.parse::<i64>() {
        return Some(json!(value));
    }
    let parts = decimal_parts(text)?;
    let number = text
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())?;
    let number = json!(number);
    if decimal_parts(&number.to_string()).as_ref() == Some(&parts) {
        Some(number)
    } else {
        Some(json!({"__snowflake_scalar":"DECFLOAT", "text":text}))
    }
}

fn scalar(name: &str, a: &[Json]) -> Result<Json, String> {
    if matches!(name, "TYPEQL_STRICT_AND" | "TYPEQL_STRICT_OR") {
        let truth = |value: &Json| {
            if value.is_null() {
                Ok(None)
            } else {
                value
                    .as_bool()
                    .or_else(|| value.as_i64().map(|number| number != 0))
                    .map(Some)
                    .ok_or("Boolean predicate has a non-Boolean operand")
            }
        };
        let and = name == "TYPEQL_STRICT_AND";
        let law = match (truth(&a[0])?, truth(&a[1])?) {
            (Some(value), _) | (_, Some(value)) if value != and => Some(value),
            (Some(_), Some(_)) => Some(and),
            _ => None,
        };
        return Ok(json!(law));
    }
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
        "ARRAY_SIZE" => json!(a[0].as_array().map(Vec::len)),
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
        "TO_DECFLOAT" | "TRY_TO_DECFLOAT" => {
            if a[0].is_number() {
                a[0].clone()
            } else if let Some(number) = a[0].as_bool() {
                json!(i64::from(number))
            } else {
                match text(0).ok().and_then(sqlite_decimal) {
                    Some(value) => value,
                    None if name == "TRY_TO_DECFLOAT" => Json::Null,
                    None => return Err(format!("TO_DECFLOAT cannot convert {}", a[0])),
                }
            }
        }
        "TYPEQL_VARIANT_INTEGER" if a[0].is_null() => Json::Null,
        "TYPEQL_VARIANT_INTEGER" => {
            let value = a[0]
                .as_i64()
                .or_else(|| a[0].as_str()?.parse().ok())
                .or_else(|| {
                    let value = a[0].as_f64()?;
                    let limit = (1_u64 << 63) as f64;
                    (value.fract() == 0.0 && (-limit..limit).contains(&value))
                        .then_some(value as i64)
                })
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
        "TO_TIMESTAMP_TZ" if a.len() == 2 && a[1] == 9 => {
            let epoch = a[0]
                .as_i64()
                .map(i128::from)
                .or_else(|| a[0].as_str()?.parse().ok())
                .ok_or("timestamp expects an exact epoch")?;
            let secs = i64::try_from(epoch.div_euclid(1_000_000_000)).map_err(|e| e.to_string())?;
            let nanos = epoch.rem_euclid(1_000_000_000) as u32;
            stamp(
                DateTime::from_timestamp(secs, nanos)
                    .ok_or("epoch is outside the timestamp range")?
                    .fixed_offset(),
            )
        }
        "TO_TIMESTAMP_TZ" => stamp(date(0)?.with_timezone(&Utc).fixed_offset()),
        "DATE_PART" if text(0)?.eq_ignore_ascii_case("epoch_nanosecond") => {
            let timestamp = date(1)?;
            let epoch = i128::from(timestamp.timestamp()) * 1_000_000_000
                + i128::from(timestamp.timestamp_subsec_nanos());
            i64::try_from(epoch).map_or_else(|_| json!(epoch.to_string()), |epoch| json!(epoch))
        }
        "TO_DATE" => {
            json!({"__snowflake_scalar": "DATE", "text": date(0)?.date_naive().to_string()})
        }
        "TO_VARCHAR" | "TO_CHAR" => {
            if a.len() == 2 {
                match text(1)? {
                    "YYYY-MM-DD" => json!(date(0)?.format("%Y-%m-%d").to_string()),
                    "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM" => {
                        json!(date(0)?.to_rfc3339_opts(SecondsFormat::Nanos, false))
                    }
                    r#"YYYY-MM-DD"T"HH24:MI:SS.FF9"Z""# => json!(date(0)?
                        .with_timezone(&Utc)
                        .to_rfc3339_opts(SecondsFormat::Nanos, true)),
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
        ("TYPEQL_STRICT_AND", 2),
        ("TYPEQL_STRICT_OR", 2),
        ("TO_VARIANT", 1),
        ("IS_ARRAY", 1),
        ("ARRAY_SIZE", 1),
        ("TYPEOF", 1),
        ("SPLIT_PART", 3),
        ("REPEAT", 2),
        ("TO_JSON", 1),
        ("PARSE_JSON", 1),
        ("TO_DOUBLE", 1),
        ("TO_DECFLOAT", 1),
        ("TRY_TO_DECFLOAT", -1),
        ("TYPEQL_VARIANT_INTEGER", 1),
        ("TO_NUMBER", 3),
        ("TO_TIMESTAMP_TZ", -1),
        ("DATE_PART", 2),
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
#[derive(Default)]
pub struct Profile {
    joins: usize,
    shapes: BTreeMap<String, usize>,
    ctes: usize,
    casts: usize,
    type_checks: usize,
    lookup_key_widths: BTreeMap<usize, usize>,
    computed_join_keys: usize,
    arrays: usize,
    table_reads: BTreeMap<String, usize>,
    fact_joins: usize,
    semi_joins: usize,
    windows: usize,
    service_windows: usize,
    unions: usize,
    union_alls: usize,
}

fn column_equalities(predicate: &Expr) -> bool {
    let column =
        |operand: &Expr| matches!(operand, Expr::Identifier(_) | Expr::CompoundIdentifier(_));
    match predicate {
        Expr::Nested(inner) => column_equalities(inner),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => column_equalities(left) && column_equalities(right),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Eq,
            right,
        }
        | Expr::IsNotDistinctFrom(left, right) => column(left) && column(right),
        _ => false,
    }
}

fn equality_width(predicate: &Expr) -> usize {
    match predicate {
        Expr::Nested(inner) => equality_width(inner),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => equality_width(left) + equality_width(right),
        Expr::BinaryOp {
            op: BinaryOperator::Eq,
            ..
        }
        | Expr::IsNotDistinctFrom(..) => 1,
        _ => 0,
    }
}

impl Profile {
    pub fn table_reads(&self) -> &BTreeMap<String, usize> {
        &self.table_reads
    }

    pub fn occurrences(&self, key: &str) -> usize {
        if key == "join:fact" {
            return self.fact_joins;
        }
        if let Some(table) = key.strip_prefix("table:") {
            self.table_reads.get(table)
        } else {
            self.shapes.get(key)
        }
        .copied()
        .unwrap_or_default()
    }

    fn count(&mut self, prefix: &str, name: &str) {
        *self.shapes.entry(format!("{prefix}:{name}")).or_default() += 1;
    }

    fn filter(&mut self, select: &Select, predicate: &Expr) {
        for from in &select.from {
            let TableFactor::Table { name, .. } = &from.relation else {
                continue;
            };
            if name.0.len() == 1 {
                continue;
            }
            let _ = visit_expressions(predicate, |node| {
                if let Expr::BinaryOp { left, op, right } = node {
                    if let Expr::CompoundIdentifier(parts) = left.as_ref() {
                        if let Some(column) = parts.last() {
                            self.count("read_predicate", &format!("{name}:{}:{op}", column.value));
                            if let Expr::Function(function) = right.as_ref() {
                                self.count(
                                    "read_predicate",
                                    &format!("{name}:{}:{op}:{}", column.value, function.name),
                                );
                            }
                        }
                    }
                }
                ControlFlow::<()>::Continue(())
            });
        }
        let mut parameters = BTreeSet::new();
        let mut literals = BTreeSet::new();
        let mut cases = 0;
        let _ = visit_expressions(predicate, |node| {
            match node {
                Expr::Value(value) => match &value.value {
                    Value::Placeholder(value) => {
                        parameters.insert(value.to_owned());
                    }
                    Value::SingleQuotedString(value) => {
                        literals.insert(value.to_owned());
                    }
                    _ => {}
                },
                Expr::Case { .. } => cases += 1,
                _ => {}
            }
            ControlFlow::<()>::Continue(())
        });
        for parameter in &parameters {
            for literal in &literals {
                self.count("filter_literal", &format!("{parameter}:{literal}"));
            }
            if parameters.len() > 1 {
                self.count("shared_filter_parameter", parameter);
            }
        }
        for literal in literals {
            self.count("filter", &literal);
            if cases > 0 {
                self.count("filter_with_case", &literal);
            }
        }
    }

    fn set(&mut self, relation: &SetExpr) {
        match relation {
            SetExpr::Select(select) => {
                if let Some(predicate) = &select.selection {
                    self.count("clause", "where");
                    self.filter(select, predicate);
                }
                if matches!(&select.group_by, GroupByExpr::Expressions(expressions, _) if !expressions.is_empty())
                {
                    self.count("clause", "group_by");
                    if matches!(&select.group_by, GroupByExpr::Expressions(expressions, _) if expressions.iter().any(|expr| matches!(expr, Expr::GroupingSets(_))))
                    {
                        self.count("clause", "grouping_sets");
                    }
                }
                if select.distinct.is_some() {
                    self.count("clause", "distinct");
                }
                for item in &select.projection {
                    if let SelectItem::ExprWithAlias { alias, expr } = item {
                        self.count("alias", &alias.value);
                        if let Expr::CompoundIdentifier(parts) = expr {
                            if let Some(column) = parts.last() {
                                self.count("projection", &column.value);
                            }
                        }
                    }
                }
                for join in select.from.iter().flat_map(|from| &from.joins) {
                    self.joins += 1;
                    self.count("join", "all");
                    match join.join_operator {
                        JoinOperator::Left(_) | JoinOperator::LeftOuter(_) => {
                            self.count("join", "left")
                        }
                        JoinOperator::Inner(_) | JoinOperator::Join(_) => {
                            self.count("join", "inner")
                        }
                        JoinOperator::CrossJoin(_) => self.count("join", "cross"),
                        _ => {}
                    }
                    let constraint = match &join.join_operator {
                        JoinOperator::Join(constraint)
                        | JoinOperator::Inner(constraint)
                        | JoinOperator::Left(constraint)
                        | JoinOperator::LeftOuter(constraint) => constraint,
                        _ => continue,
                    };
                    let JoinConstraint::On(predicate) = constraint else {
                        continue;
                    };
                    self.computed_join_keys += usize::from(!column_equalities(predicate));
                    let width = equality_width(predicate);
                    if width > 0 {
                        *self.lookup_key_widths.entry(width).or_default() += 1;
                    }
                    let fact = visit_expressions(predicate, |expr| {
                        let column = match expr {
                            Expr::CompoundIdentifier(parts) => parts.last(),
                            Expr::Identifier(name) => Some(name),
                            _ => None,
                        };
                        if column.is_some_and(|name| {
                            matches!(
                                name.value.as_str(),
                                "__typeql_fact_identity" | "__typeql_read_identity"
                            ) || name.value.starts_with("__typeql_fact_identity_")
                                || name.value.starts_with("__typeql_read_identity_")
                        }) {
                            ControlFlow::Break(())
                        } else {
                            ControlFlow::Continue(())
                        }
                    });
                    self.fact_joins += usize::from(fact.is_break());
                }
            }
            SetExpr::SetOperation {
                op,
                set_quantifier,
                left,
                right,
            } => {
                if *op == SetOperator::Union {
                    self.count("set", "union");
                    match set_quantifier {
                        SetQuantifier::All => {
                            self.union_alls += 1;
                            self.count("set", "union_all");
                            let mut branch = right.as_ref();
                            while let SetExpr::SetOperation { right, .. } = branch {
                                branch = right;
                            }
                            if matches!(branch, SetExpr::Select(select) if select.from.iter().any(|from| !from.joins.is_empty()))
                            {
                                self.count("join", "final_union_part");
                            }
                        }
                        _ => self.unions += 1,
                    }
                }
                self.set(left);
                self.set(right);
            }
            _ => {}
        }
    }
}

impl Visitor for Profile {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        if let Some(with) = &query.with {
            self.ctes += with.cte_tables.len();
            for cte in &with.cte_tables {
                if cte.alias.name.value.ends_with("_members") {
                    self.count("stage", "members");
                }
                if cte.alias.name.value.ends_with("_candidates") {
                    self.count("stage", "candidates");
                }
            }
        }
        if let Some(order) = &query.order_by {
            if let OrderByKind::Expressions(terms) = &order.kind {
                for term in terms {
                    if term.options.sort == Some(OrderBySort::Asc)
                        && term.options.nulls_first == Some(false)
                    {
                        self.count("ordering", "asc_nulls_last");
                    }
                }
            }
        }
        self.set(&query.body);
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        match expr {
            Expr::Identifier(column) => self.count("column", &column.value),
            Expr::CompoundIdentifier(columns) => {
                if let Some(column) = columns.last() {
                    self.count("column", &column.value);
                }
            }
            Expr::Cast {
                expr, data_type, ..
            } => {
                self.count("cast", &data_type.to_string());
                if let Expr::Function(function) = expr.as_ref() {
                    self.count("cast_input", &format!("{data_type}:{}", function.name));
                }
                if matches!(expr.as_ref(), Expr::Value(value) if value.value == Value::Null) {
                    self.count("cast_null", &data_type.to_string());
                }
            }
            Expr::Function(function) => {
                let name = function.name.to_string().to_ascii_uppercase();
                self.count("function", &name);
                if matches!(
                    name.as_str(),
                    "GET" | "LAG" | "ARRAY_CONSTRUCT" | "DATE_PART" | "DATEADD"
                ) {
                    let operands = args(function);
                    match (name.as_str(), operands.as_slice()) {
                        ("GET", [Expr::Function(first), ..])
                            if first.name.to_string() == "ARRAY_CONSTRUCT" =>
                        {
                            self.count("function", "GET_ARRAY")
                        }
                        ("DATE_PART", [Expr::Value(value), ..]) => {
                            if let Value::SingleQuotedString(part) = &value.value {
                                self.count("date_part", part);
                            }
                        }
                        ("DATEADD", [Expr::Value(unit), offset, ..]) => {
                            if let Value::SingleQuotedString(unit) = &unit.value {
                                self.count("date_add", &format!("{unit}:{offset}"));
                            }
                        }
                        ("LAG", [_, offset]) if function.over.is_some() => {
                            self.count("lag_offset", &offset.to_string())
                        }
                        ("ARRAY_CONSTRUCT", [Expr::Identifier(column), ..])
                            if column.value.starts_with("read_") =>
                        {
                            self.count("function", "PACK_READ")
                        }
                        _ => {}
                    }
                }
                if function.over.is_some() {
                    self.count("window", &name);
                }
                if let Some(WindowType::WindowSpec(spec)) = &function.over {
                    if !spec.partition_by.is_empty() {
                        self.count("clause", "partition_by");
                        self.count("partition", &name);
                    }
                    for term in &spec.order_by {
                        if term.options.sort == Some(OrderBySort::Asc)
                            && term.options.nulls_first == Some(false)
                        {
                            self.count("ordering", "asc_nulls_last");
                        }
                    }
                }
                if let ("COUNT", FunctionArguments::List(list)) = (name.as_str(), &function.args) {
                    if list.duplicate_treatment == Some(DuplicateTreatment::Distinct) {
                        self.count("function", "COUNT_DISTINCT");
                    }
                    if matches!(&list.args[..], [FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Value(value)))]
                        if matches!(&value.value, Value::Number(text, _) if text == "1"))
                    {
                        self.count("function", "COUNT_ONE");
                    }
                }
            }
            Expr::IsNull(_) => self.count("predicate", "is_null"),
            Expr::IsNotNull(operand) => {
                self.count("predicate", "is_not_null");
                if let Expr::CompoundIdentifier(parts) = operand.as_ref() {
                    if let Some(column) = parts.last() {
                        self.count("not_null_column", &column.value);
                    }
                }
            }
            Expr::Case { .. } => self.count("expression", "case"),
            Expr::Trim { .. } => self.count("function", "TRIM"),
            Expr::Value(value) => match &value.value {
                Value::SingleQuotedString(value)
                    if value.contains("TypeQL one_of: conflicting") =>
                {
                    self.count("diagnostic", "one_of");
                }
                Value::Boolean(value) => {
                    self.count("literal", if *value { "true" } else { "false" })
                }
                Value::Null => self.count("literal", "null"),
                Value::SingleQuotedString(value) => self.count("string", value),
                _ => {}
            },
            Expr::BinaryOp { op, right, .. } => {
                // The SQL parser accepts the same literal syntax on both
                // sides of the manifest assertion.
                let right = match right.as_ref() {
                    Expr::Nested(inner) => inner.as_ref(),
                    other => other,
                };
                self.count("operator", &op.to_string());
                if matches!(right, Expr::Value(_) | Expr::Function(_)) {
                    self.count("rhs", &format!("{op} {right}"));
                }
            }
            _ => {}
        }
        match expr {
            Expr::InSubquery { .. } => self.semi_joins += 1,
            Expr::Exists { .. } => self.count("predicate", "exists"),
            Expr::Cast { .. } => self.casts += 1,
            Expr::Function(function)
                if function.name.to_string().eq_ignore_ascii_case("TYPEOF") =>
            {
                self.type_checks += 1;
            }
            Expr::Function(function)
                if matches!(
                    function.name.to_string().to_ascii_uppercase().as_str(),
                    "TO_BINARY"
                        | "TO_BOOLEAN"
                        | "TO_CHAR"
                        | "TO_DATE"
                        | "TO_DECFLOAT"
                        | "TO_DOUBLE"
                        | "TO_NUMBER"
                        | "TO_TIME"
                        | "TO_TIMESTAMP_TZ"
                        | "TO_VARIANT"
                        | "TO_VARCHAR"
                        | "TRY_TO_DECFLOAT"
                        | "TRY_TO_DOUBLE"
                        | "TRY_TO_NUMBER"
                ) =>
            {
                self.casts += 1;
            }
            Expr::Function(function) if function.over.is_some() => {
                self.windows += 1;
                if function.name.to_string().eq_ignore_ascii_case("ROW_NUMBER")
                    && matches!(&function.over, Some(WindowType::WindowSpec(spec)) if spec.partition_by.first().is_some_and(
                        |key| matches!(key, Expr::Function(function) if function.name.to_string().eq_ignore_ascii_case("ARRAY_CONSTRUCT"))
                    ))
                {
                    self.service_windows += 1;
                    self.count("window", "service");
                }
            }
            Expr::Function(function)
                if function
                    .name
                    .to_string()
                    .eq_ignore_ascii_case("ARRAY_CONSTRUCT") =>
            {
                self.arrays += 1;
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_relation(&mut self, name: &ObjectName) -> ControlFlow<()> {
        if name.0.len() > 1 {
            *self.table_reads.entry(name.to_string()).or_default() += 1;
        }
        ControlFlow::Continue(())
    }
}

pub fn profile(sql: &str) -> Profile {
    let mut profile = Profile::default();
    let statements = Parser::parse_sql(&SnowflakeDialect {}, sql).expect("SQL profile parse");
    let _ = statements.visit(&mut profile);
    profile
}

/// Count constructor sites that supply a relational key, including keys
/// carried by a CTE column. A constructor shared by consumers counts once.
struct KeyArrays<'a> {
    ctes: BTreeMap<&'a str, &'a SetExpr>,
    visited: BTreeSet<(*const SetExpr, String)>,
    arrays: BTreeSet<*const Expr>,
}

impl<'a> KeyArrays<'a> {
    fn scope(&self, select: &'a Select) -> BTreeMap<&'a str, &'a SetExpr> {
        select
            .from
            .iter()
            .flat_map(|table| {
                std::iter::once(&table.relation)
                    .chain(table.joins.iter().map(|join| &join.relation))
            })
            .filter_map(|table| {
                let TableFactor::Table { name, alias, .. } = table else {
                    return None;
                };
                let [name] = name.0.as_slice() else {
                    return None;
                };
                let name = name.as_ident()?.value.as_str();
                let alias = alias
                    .as_ref()
                    .map_or(name, |alias| alias.name.value.as_str());
                Some((alias, *self.ctes.get(name)?))
            })
            .collect()
    }

    fn expression<T: Visit>(&mut self, key: &T, scope: &BTreeMap<&str, &'a SetExpr>) {
        let _ = visit_expressions(key, |node| {
            match node {
                Expr::Function(function)
                    if function
                        .name
                        .to_string()
                        .eq_ignore_ascii_case("ARRAY_CONSTRUCT") =>
                {
                    self.arrays.insert(node);
                }
                Expr::CompoundIdentifier(parts) if parts.len() == 2 => {
                    if let Some(source) = scope.get(parts[0].value.as_str()) {
                        self.column(source, &parts[1].value);
                    }
                }
                Expr::Identifier(column) if scope.len() == 1 => {
                    self.column(scope.values().next().unwrap(), &column.value);
                }
                _ => {}
            }
            ControlFlow::<()>::Continue(())
        });
    }

    fn column(&mut self, body: &'a SetExpr, column: &str) {
        if !self.visited.insert((body, column.to_owned())) {
            return;
        }
        match body {
            SetExpr::Select(select) => {
                let scope = self.scope(select);
                for item in &select.projection {
                    match item {
                        SelectItem::ExprWithAlias { expr, alias } if alias.value == column => {
                            self.expression(expr, &scope);
                        }
                        SelectItem::UnnamedExpr(expr @ Expr::CompoundIdentifier(parts))
                            if parts.last().is_some_and(|last| last.value == column) =>
                        {
                            self.expression(expr, &scope);
                        }
                        SelectItem::UnnamedExpr(expr @ Expr::Identifier(name))
                            if name.value == column =>
                        {
                            self.expression(expr, &scope);
                        }
                        SelectItem::QualifiedWildcard(
                            SelectItemQualifiedWildcardKind::ObjectName(name),
                            _,
                        ) => {
                            if let [alias] = name.0.as_slice() {
                                if let Some(target) = alias
                                    .as_ident()
                                    .and_then(|alias| scope.get(alias.value.as_str()))
                                {
                                    self.column(target, column);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            SetExpr::SetOperation { left, right, .. } => {
                self.column(left, column);
                self.column(right, column);
            }
            SetExpr::Query(query) => self.column(&query.body, column),
            _ => {}
        }
    }

    fn set(&mut self, body: &'a SetExpr, distinct: bool) {
        match body {
            SetExpr::Select(select) => {
                let scope = self.scope(select);
                if distinct || select.distinct.is_some() {
                    self.expression(&select.projection, &scope);
                }
                for table in &select.from {
                    for join in &table.joins {
                        let on = match &join.join_operator {
                            JoinOperator::Join(JoinConstraint::On(on))
                            | JoinOperator::Inner(JoinConstraint::On(on))
                            | JoinOperator::Left(JoinConstraint::On(on))
                            | JoinOperator::LeftOuter(JoinConstraint::On(on)) => on,
                            _ => continue,
                        };
                        self.expression(on, &scope);
                    }
                }
                if let GroupByExpr::Expressions(keys, _) = &select.group_by {
                    self.expression(keys, &scope);
                }
                let _ = visit_expressions(select, |node| {
                    if let Expr::Function(function) = node {
                        if let Some(WindowType::WindowSpec(window)) = &function.over {
                            self.expression(&window.partition_by, &scope);
                            self.expression(&window.order_by, &scope);
                        }
                        if let FunctionArguments::List(args) = &function.args {
                            if args.duplicate_treatment == Some(DuplicateTreatment::Distinct) {
                                self.expression(&args.args, &scope);
                            }
                        }
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
            SetExpr::SetOperation {
                left,
                right,
                set_quantifier,
                ..
            } => {
                let distinct = distinct || *set_quantifier != SetQuantifier::All;
                self.set(left, distinct);
                self.set(right, distinct);
            }
            SetExpr::Query(query) => self.set(&query.body, distinct),
            _ => {}
        }
    }
}

fn array_key_count(statements: &[Statement]) -> usize {
    let mut count = 0;
    for statement in statements {
        let Statement::Query(query) = statement else {
            continue;
        };
        let ctes: BTreeMap<_, _> = query
            .with
            .iter()
            .flat_map(|with| &with.cte_tables)
            .map(|cte| (cte.alias.name.value.as_str(), cte.query.body.as_ref()))
            .collect();
        let mut keys = KeyArrays {
            ctes: ctes.clone(),
            visited: BTreeSet::new(),
            arrays: BTreeSet::new(),
        };
        for input in ctes.values() {
            keys.set(input, false);
        }
        keys.set(&query.body, false);
        count += keys.arrays.len();
    }
    count
}

/// Shape measurements for migrations, with separately reported physical reads.
#[allow(dead_code)]
pub fn query_profile(sql: &str) -> Json {
    let statements = Parser::parse_sql(&SnowflakeDialect {}, sql).expect("SQL profile parse");
    let mut profile = Profile::default();
    let _ = statements.visit(&mut profile);
    json!({
        "bytes": sql.len(),
        "joins": profile.joins,
        "ctes": profile.ctes,
        "casts": profile.casts,
        "type_checks": profile.type_checks,
        "lookup_key_widths": profile.lookup_key_widths,
        "computed_join_keys": profile.computed_join_keys,
        "array_values": profile.arrays,
        "array_keys": array_key_count(&statements),
        "table_reads": profile.table_reads,
    })
}

/// Size and structural profile of compiled SQL.
pub fn sql_metrics(sql: &str) -> BTreeMap<&'static str, usize> {
    profile_metrics(sql, &profile(sql))
}

fn profile_metrics(sql: &str, profile: &Profile) -> BTreeMap<&'static str, usize> {
    BTreeMap::from([
        ("bytes", sql.len()),
        ("joins", profile.joins),
        ("ctes", profile.ctes),
        ("casts", profile.casts),
        ("type_checks", profile.type_checks),
        ("reads", profile.table_reads.values().sum()),
        ("array_values", profile.arrays),
        ("max_line", sql.lines().map(str::len).max().unwrap_or(0)),
        ("computed_join_keys", profile.computed_join_keys),
        ("fact_joins", profile.fact_joins),
        ("semi_joins", profile.semi_joins),
        ("variant_joins", profile.fact_joins + profile.semi_joins),
        ("windows", profile.windows),
        ("service_windows", profile.service_windows),
        ("unions", profile.unions),
        ("union_alls", profile.union_alls),
    ])
}

fn numeric_literal(expression: &Expr) -> Option<&str> {
    match expression {
        Expr::Nested(inner) | Expr::Cast { expr: inner, .. } => numeric_literal(inner),
        Expr::Value(value) => match &value.value {
            Value::Number(text, _) | Value::SingleQuotedString(text) => Some(text),
            _ => None,
        },
        _ => None,
    }
}

fn check_expression_shape(name: &Json, shape: &Json, sql: &str) {
    if shape["numeric_operations"].is_null() && shape["output_functions"].is_null() {
        return;
    }
    let statements = validated_query(sql);
    for operation in shape["numeric_operations"].as_array().into_iter().flatten() {
        let operator = operation["operator"].as_str().expect("SQL operator name");
        let right = operation["right"].as_str().expect("SQL numeric literal");
        let literal = decimal_parts(right).expect("valid SQL numeric literal");
        let found = visit_expressions(&statements, |expression| {
            if let Expr::BinaryOp { op, right, .. } = expression {
                if op.to_string() == operator
                    && numeric_literal(right).and_then(decimal_parts).as_ref() == Some(&literal)
                {
                    return ControlFlow::Break(());
                }
            }
            ControlFlow::Continue(())
        });
        assert!(
            found.is_break(),
            "{name}: missing operation {operator} {right}\n{sql}"
        );
    }
    if let Some(functions) = shape["output_functions"].as_object() {
        let Statement::Query(query) = &statements[0] else {
            unreachable!()
        };
        let SetExpr::Select(select) = query.body.as_ref() else {
            panic!("{name}: expected a SELECT for output function checks");
        };
        for (column, expected) in functions {
            let found = select.projection.iter().any(|item| {
                matches!(item,
                    SelectItem::ExprWithAlias { expr: Expr::Function(call), alias }
                        if &alias.value == column && Some(call.name.to_string().as_str()) == expected.as_str()
                )
            });
            assert!(
                found,
                "{name}: {column} is not produced by {expected}\n{sql}"
            );
        }
    }
}

#[cfg(test)]
fn check_shape(query: &Json, sql: &str) {
    check_profile(query, sql, &profile(sql));
}

fn check_profile(query: &Json, sql: &str, parsed: &Profile) {
    let name = &query["name"];
    let shape = &query["shape"];
    check_expression_shape(name, shape, sql);
    let metrics = profile_metrics(sql, parsed);
    println!(
        "sql-metrics {} {}",
        name.as_str().unwrap_or_default(),
        metrics
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    println!(
        "sql-table-reads {} {}",
        name.as_str().unwrap_or_default(),
        json!(parsed.table_reads())
    );
    for (key, expected) in shape["structure"].as_object().into_iter().flatten() {
        let actual = parsed.occurrences(key) as u64;
        if let Some(minimum) = expected["min"].as_u64() {
            assert!(
                actual >= minimum,
                "{name}: {key} has {actual}, expected at least {minimum}\n{sql}"
            );
        } else {
            assert_eq!(Some(actual), expected.as_u64(), "{name}: {key}\n{sql}");
        }
    }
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
                    if v.is_null() {
                        return Cell::Null;
                    }
                    match kind {
                        "datetime" => cell(&stamp(
                            parse(v.as_str().unwrap())
                                .unwrap()
                                .with_timezone(&Utc)
                                .fixed_offset(),
                        )),
                        "date" => cell(&json!({
                            "__snowflake_scalar": "DATE",
                            "text": parse(v.as_str().unwrap()).unwrap().date_naive().to_string(),
                        })),
                        _ => cell(v),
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
            println!(
                "sql-metrics {} expected_compile_error",
                q["name"].as_str().unwrap_or_default()
            );
            continue;
        }
        let compiled = q["sql"].as_str().expect("missing fixture SQL");
        let parsed = profile(compiled);
        if q.get("selector").is_some() {
            assert_eq!(
                parsed.computed_join_keys, 0,
                "{}: computed JOIN key",
                q["name"]
            );
            assert_eq!(parsed.arrays, 0, "{}: packed internal value", q["name"]);
            validate_grouped_projections(compiled);
        }
        // Generated SQL joins CTEs; it has no subqueries in conditions.
        assert_eq!(
            parsed.semi_joins + parsed.occurrences("predicate:exists"),
            0,
            "{}: generated SQL contains a conditional subquery\n{compiled}",
            q["name"]
        );
        check_profile(q, compiled, &parsed);
        if q["shape"].is_object() {
            if q.get("expected").is_none() && q.get("expected_error").is_none() {
                validated_query(compiled);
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
                    ValueRef::Blob(b) => {
                        let value = json_cell(ValueRef::Blob(b));
                        match value["__snowflake_scalar"].as_str() {
                            Some("DATE" | "DECFLOAT") => value["text"].clone(),
                            Some("TIMESTAMP_TZ") => json!(parse(value["text"].as_str().unwrap())
                                .unwrap()
                                .to_rfc3339_opts(SecondsFormat::AutoSi, true)),
                            _ => json!(std::str::from_utf8(b).unwrap()),
                        }
                    }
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
            ("joins", 2),
            ("ctes", 1),
            ("casts", 0),
            ("type_checks", 0),
            ("reads", 0),
            ("array_values", 0),
            ("computed_join_keys", 0),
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
        let query = json!({"name":"q","shape":{"max_bytes":sql.len(),"metrics":{"variant_joins":2},"structure":{"set:union":2,"join:left":2,"clause:where":1}}});
        check_shape(&query, sql);
    }

    #[test]
    fn profile_distinguishes_array_keys_from_array_values() {
        let sql = "WITH p AS (SELECT ARRAY_CONSTRUCT(1) AS k, ARRAY_CONSTRUCT(2) AS v),
                         q AS (SELECT p.* FROM p)
                   SELECT q.v FROM q LEFT JOIN p AS j ON q.k = j.k";
        let profile = query_profile(sql);
        assert_eq!(profile["array_values"], 2);
        assert_eq!(profile["array_keys"], 1);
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
    fn conjunction_does_not_guard_a_fallible_predicate() {
        for sql in [
            "SELECT 1 WHERE FALSE AND TO_DOUBLE('bad') > 0",
            "WITH p AS (SELECT 1 AS k) SELECT p.k FROM p LEFT JOIN p AS q
             ON FALSE AND TO_DOUBLE('bad') > q.k",
        ] {
            assert_eq!(run(sql).unwrap_err(), "TO_DOUBLE cannot convert \"bad\"");
        }
        assert_eq!(
            run(
                "SELECT FALSE AND NULL, TRUE OR NULL, TRUE AND NULL, FALSE OR NULL,
                        CASE WHEN FALSE THEN TO_DOUBLE('bad') ELSE 1 END"
            )
            .unwrap(),
            vec![json!([0, 1, null, null, 1])]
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
            json!({"__snowflake_scalar":"TIMESTAMP_TZ","text":"2026-02-28T23:30:00.000000000Z"})
        );
        assert_eq!(
            scalar(
                "CONVERT_TIMEZONE",
                &[json!("Europe/Moscow"), json!("2026-01-31T23:30:00Z")]
            )
            .unwrap(),
            json!({"__snowflake_scalar":"TIMESTAMP_TZ","text":"2026-02-01T02:30:00.000000000+03:00"})
        );
        assert_eq!(
            scalar(
                "CONVERT_TIMEZONE",
                &[json!("Unknown/Zone"), json!("2026-01-31T23:30:00Z")]
            )
            .unwrap_err(),
            "unsupported fixture timezone Unknown/Zone"
        );
    }
}

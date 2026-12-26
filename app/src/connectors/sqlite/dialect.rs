//! SQLite execution of the verified Snowflake subset for local summaries.
//! Development probes use this same translator and scalar implementations.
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

#[path = "decimal.rs"]
mod decimal;
pub(crate) use decimal::decimal_parts;

// Every recursive syntactic descent consumes input. The already budgeted
// SQL byte length is an upper bound; the parser's stack growth protection
// remains enabled. Its default depth 50 rejects valid depth-20 arithmetic.
pub(crate) fn parse_sql(sql: &str) -> Result<Vec<Statement>, sqlparser::parser::ParserError> {
    Parser::new(&SnowflakeDialect {})
        .with_recursion_limit(sql.len().saturating_add(1))
        .try_with_sql(sql)?
        .parse_statements()
}
fn expr(sql: &str) -> Expr {
    Parser::new(&SnowflakeDialect {})
        .with_recursion_limit(sql.len().saturating_add(1))
        .try_with_sql(sql)
        .unwrap()
        .parse_expr()
        .unwrap()
}
pub(crate) fn args(f: &Function) -> Vec<Expr> {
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
pub(crate) fn placeholders<T: Visit>(tree: &T) -> BTreeSet<String> {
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
    expression_depth: usize,
}

impl Visitor for Validate {
    type Break = &'static str;
    fn pre_visit_expr(&mut self, expression: &Expr) -> ControlFlow<Self::Break> {
        match expression {
            Expr::Subquery(_) | Expr::Exists { .. } | Expr::InSubquery { .. } => {
                return ControlFlow::Break("unverified Snowflake expression subquery")
            }
            Expr::IsTrue(_)
            | Expr::IsNotTrue(_)
            | Expr::IsFalse(_)
            | Expr::IsNotFalse(_)
            | Expr::IsUnknown(_)
            | Expr::IsNotUnknown(_) => {
                return ControlFlow::Break("unsupported Snowflake truth predicate")
            }
            _ => {}
        }
        self.expression_depth += 1;
        ControlFlow::Continue(())
    }

    fn post_visit_expr(&mut self, _: &Expr) -> ControlFlow<Self::Break> {
        self.expression_depth -= 1;
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, table: &TableFactor) -> ControlFlow<Self::Break> {
        if matches!(table, TableFactor::Derived { .. }) {
            return ControlFlow::Break("derived table is outside the verified Snowflake subset");
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, q: &Query) -> ControlFlow<Self::Break> {
        if self.expression_depth != 0 {
            return ControlFlow::Break("unverified Snowflake expression subquery");
        }
        if let Some(with) = &q.with {
            self.withs += 1;
            if self.withs > 1 {
                return ControlFlow::Break("nested WITH");
            }
            let names: BTreeSet<_> = with
                .cte_tables
                .iter()
                .map(|c| c.alias.name.to_string())
                .collect();
            if names.len() != with.cte_tables.len() {
                return ControlFlow::Break("duplicate CTE");
            }
            let mut seen = BTreeSet::new();
            for c in &with.cte_tables {
                visit_relations(&c.query, |name| {
                    let name = name.to_string();
                    if names.contains(&name) && !seen.contains(&name) {
                        return ControlFlow::Break("forward CTE reference");
                    }
                    ControlFlow::Continue(())
                })?;
                seen.insert(c.alias.name.to_string());
            }
        }
        ControlFlow::Continue(())
    }
}
pub(crate) struct Translate;

/// Snowflake reads an earlier select-list alias by its bare name in later
/// items and in WHERE (a lateral column alias). SQLite has no such
/// reference. Emulate it with a chain of CTEs, one per dependency level:
/// the values WHERE reads are computed on every input row, the filter is
/// applied, and the remaining values are computed on the rows it keeps,
/// as in Snowflake. Generated SQL qualifies every input column, so a bare
/// identifier naming an alias of the same select is a lateral reference.
fn expand_lateral_aliases(query: &mut Query) {
    let mut outputs = BTreeMap::<String, Vec<String>>::new();
    if let Some(with) = &mut query.with {
        let mut expanded = Vec::with_capacity(with.cte_tables.len());
        for mut cte in with.cte_tables.drain(..) {
            if let Some((chain, body)) = lateral_chain(&cte.alias.name.value, &cte.query, &outputs) {
                for link in &chain {
                    outputs.insert(link.alias.name.value.clone(), output_names(&link.query, &outputs));
                }
                expanded.extend(chain);
                *cte.query = body;
            }
            outputs.insert(cte.alias.name.value.clone(), output_names(&cte.query, &outputs));
            expanded.push(cte);
        }
        with.cte_tables = expanded;
    }
    // The chain reads only the body, order and limit of the result.
    if let Some((chain, body)) = lateral_chain("__lateral_result", query, &outputs) {
        let with = query.with.as_mut().expect("a result with lateral aliases reads a CTE");
        with.cte_tables.extend(chain);
        query.body = body.body;
        query.order_by = body.order_by;
        query.limit_clause = body.limit_clause;
    }
}

/// The CTEs that compute the lateral aliases of `query` and the select
/// that replaces it, reading the last of them.
/// The relations a select reads, by the alias it gives them.
fn select_inputs(select: &Select) -> BTreeMap<String, String> {
    let mut inputs = BTreeMap::new();
    let mut add = |factor: &TableFactor| {
        if let TableFactor::Table { name, alias, .. } = factor {
            let relation = name.0.last().map(|part| part.to_string().trim_matches('"').to_owned()).unwrap_or_default();
            let alias = alias.as_ref().map(|alias| alias.name.value.clone()).unwrap_or_else(|| relation.clone());
            inputs.insert(alias, relation);
        }
    };
    for table in &select.from {
        add(&table.relation);
        for join in &table.joins {
            add(&join.relation);
        }
    }
    inputs
}

/// The ordered output names of a query whose inputs' outputs are known.
fn output_names(query: &Query, outputs: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut body = query.body.as_ref();
    while let SetExpr::SetOperation { left, .. } = body {
        body = left;
    }
    let SetExpr::Select(select) = body else {
        return Vec::new();
    };
    select_items(select, outputs).into_iter().flat_map(|items| items.into_iter().map(|(name, _)| name)).collect()
}

/// The named values of a select's projection: an alias, a qualified column
/// under its own name, or each output of a CTE read by `alias.*`. `None` for another
/// form, which no emulation may skip silently.
fn select_items(select: &Select, outputs: &BTreeMap<String, Vec<String>>) -> Option<Vec<(String, Expr)>> {
    let inputs = select_inputs(select);
    let mut items = Vec::new();
    for item in &select.projection {
        match item {
            SelectItem::ExprWithAlias { expr, alias } => items.push((alias.value.clone(), expr.clone())),
            SelectItem::UnnamedExpr(expr @ Expr::CompoundIdentifier(parts)) => {
                items.push((parts.last()?.value.clone(), expr.clone()))
            }
            SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(name), _) => {
                let alias = name.0.last()?.to_string().trim_matches('"').to_owned();
                for column in outputs.get(inputs.get(&alias)?)? {
                    let parts = vec![Ident::with_quote('"', alias.clone()), Ident::with_quote('"', column.clone())];
                    items.push((column.clone(), Expr::CompoundIdentifier(parts)));
                }
            }
            _ => return None,
        }
    }
    Some(items)
}

fn lateral_chain(name: &str, query: &Query, outputs: &BTreeMap<String, Vec<String>>) -> Option<(Vec<Cte>, Query)> {
    let select = match query.body.as_ref() {
        SetExpr::Select(select) => select,
        branches => {
            // The emulation covers a plain select; a branch must not need it.
            let _ = visit_expressions(branches, |value| {
                if let Expr::Identifier(ident) = value {
                    assert!(
                        ident.quote_style.is_none(),
                        "lateral column alias in a set operation: {ident}"
                    );
                }
                ControlFlow::<()>::Continue(())
            });
            return None;
        }
    };
    let Some(owned) = select_items(select, outputs) else {
        // A lateral reference is a bare name of another item; a select of
        // another form must read none, or its emulation would be skipped.
        let aliases = select
            .projection
            .iter()
            .filter_map(|item| match item {
                SelectItem::ExprWithAlias { alias, .. } => Some(alias.value.clone()),
                SelectItem::UnnamedExpr(Expr::CompoundIdentifier(parts)) => parts.last().map(|last| last.value.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let _ = visit_expressions(&select.projection, |value| {
            if let Expr::Identifier(ident) = value {
                assert!(!aliases.contains(&ident.value), "lateral alias beside an unsupported select item: {select}");
            }
            ControlFlow::<()>::Continue(())
        });
        return None;
    };
    let items = owned.iter().map(|(name, value)| (name.clone(), value)).collect::<Vec<_>>();
    let aliases = items.iter().map(|(name, _)| name.as_str()).collect::<BTreeSet<_>>();
    fn bare(value: &Expr, aliases: &BTreeSet<&str>) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let _ = visit_expressions(value, |value| {
            if let Expr::Identifier(ident) = value {
                if aliases.contains(ident.value.as_str()) {
                    found.insert(ident.value.clone());
                }
            }
            ControlFlow::<()>::Continue(())
        });
        found
    }
    let dependencies = items
        .iter()
        .map(|(name, value)| {
            let mut used = bare(value, &aliases);
            used.remove(name);
            (name.clone(), used)
        })
        .collect::<BTreeMap<_, _>>();
    let filter = select.selection.as_ref().map(|value| bare(value, &aliases)).unwrap_or_default();
    // Generated SQL reads no lateral alias in a window and none of a window.
    for (name, value) in &items {
        let mut windowed = false;
        let _ = visit_expressions(*value, |inner| {
            windowed |= matches!(inner, Expr::Function(function) if function.over.is_some());
            ControlFlow::<()>::Continue(())
        });
        assert!(
            !windowed || (dependencies[name].is_empty() && !dependencies.values().any(|used| used.contains(name))),
            "lateral column alias around a window: {name}"
        );
    }
    if filter.is_empty() && dependencies.values().all(BTreeSet::is_empty) {
        return None;
    }
    // Snowflake resolves a bare name to an input column first: a lateral
    // reference must never share its name with an output of an input.
    let inputs = select_inputs(select);
    let referenced = filter.iter().chain(dependencies.values().flatten()).collect::<BTreeSet<_>>();
    for relation in inputs.values() {
        for column in outputs.get(relation).into_iter().flatten() {
            assert!(!referenced.contains(column), "lateral alias {column} equals a column of input {relation}: {select}");
        }
    }
    assert!(
        select.distinct.is_none()
            && select.having.is_none() && select.qualify.is_none()
            && matches!(&select.group_by, GroupByExpr::Expressions(keys, _) if keys.is_empty()),
        "lateral column aliases outside a plain projection: {select}"
    );

    // Values read before the filter, then the rest.
    let mut before = BTreeSet::new();
    let mut pending = filter.iter().cloned().collect::<Vec<_>>();
    while let Some(name) = pending.pop() {
        if before.insert(name.clone()) {
            pending.extend(dependencies[&name].iter().cloned());
        }
    }
    let mut level = BTreeMap::<String, usize>::new();
    for (name, _) in &items {
        fn depth(name: &str, dependencies: &BTreeMap<String, BTreeSet<String>>, level: &mut BTreeMap<String, usize>) -> usize {
            if let Some(&known) = level.get(name) {
                return known;
            }
            let value = dependencies[name].iter().map(|next| depth(next, dependencies, level) + 1).max().unwrap_or(0);
            level.insert(name.to_owned(), value);
            value
        }
        depth(name, &dependencies, &mut level);
    }

    // Qualified input columns and other bare names are carried by name.
    let mut carried = BTreeMap::<String, String>::new();
    let mut rename = |value: &Expr| -> Expr {
        let mut value = value.clone();
        let _ = visit_expressions_mut(&mut value, |value| {
            match value {
                Expr::CompoundIdentifier(parts) => {
                    let key = Expr::CompoundIdentifier(parts.clone()).to_string();
                    let next = carried.len();
                    let name = carried.entry(key).or_insert_with(|| format!("__lateral_input_{next}")).clone();
                    *value = Expr::Identifier(Ident::with_quote('"', name));
                }
                Expr::Identifier(ident) if !aliases.contains(ident.value.as_str()) => {
                    carried.entry(ident.to_string()).or_insert_with(|| ident.value.clone());
                }
                _ => {}
            }
            ControlFlow::<()>::Continue(())
        });
        value
    };
    let values = items.iter().map(|(name, value)| (name.clone(), rename(value))).collect::<BTreeMap<_, _>>();
    let condition = select.selection.as_ref().map(&mut rename);
    let mut order = query.order_by.clone();
    if let Some(OrderBy { kind: OrderByKind::Expressions(keys), .. }) = &mut order {
        for key in keys {
            key.expr = rename(&key.expr);
        }
    }

    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let base_name = |index: usize| format!("{name}__lateral_{index}");
    let mut stages = Vec::new();
    let from = select.from.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    stages.push(format!(
        "SELECT {} FROM {from}",
        if carried.is_empty() {
            "1 AS \"__lateral_row\"".to_owned()
        } else {
            carried.iter().map(|(source, name)| format!("{source} AS {}", quote(name))).collect::<Vec<_>>().join(", ")
        }
    ));
    let add_levels = |names: Vec<&String>, stages: &mut Vec<String>| {
        let deepest = names.iter().map(|name| level[*name]).max();
        for depth in 0..=deepest.unwrap_or(0) {
            let computed = names
                .iter()
                .filter(|name| level[**name] == depth)
                .map(|name| format!("{} AS {}", values[*name], quote(name)))
                .collect::<Vec<_>>();
            if !computed.is_empty() {
                stages.push(format!("SELECT *, {} FROM {{previous}}", computed.join(", ")));
            }
        }
    };
    add_levels(items.iter().map(|(name, _)| name).filter(|name| before.contains(*name)).collect(), &mut stages);
    if let Some(condition) = condition {
        stages.push(format!("SELECT * FROM {{previous}} WHERE {condition}"));
    }
    add_levels(items.iter().map(|(name, _)| name).filter(|name| !before.contains(*name)).collect(), &mut stages);
    let mut text = Vec::new();
    for (index, stage) in stages.iter().enumerate() {
        let stage = stage.replace("{previous}", &quote(&base_name(index.saturating_sub(1))));
        text.push(format!("{} AS ({stage})", quote(&base_name(index))));
    }
    let last = quote(&base_name(stages.len() - 1));
    let outputs = items.iter().map(|(name, _)| format!("{} AS {}", quote(name), quote(name))).collect::<Vec<_>>();
    let mut final_select = format!("SELECT {} FROM {last}", outputs.join(", "));
    if let Some(order) = &order {
        final_select.push_str(&format!(" {order}"));
    }
    if let Some(limit) = &query.limit_clause {
        final_select.push_str(&format!(" {limit}"));
    }
    let mut parsed = parse_sql(&format!("WITH {} {final_select}", text.join(", "))).expect("lateral expansion");
    let Statement::Query(mut replacement) = parsed.remove(0) else { unreachable!() };
    let chain = replacement.with.take().expect("lateral CTEs").cte_tables;
    Some((chain, *replacement))
}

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
        // SQLite substitutes single-use CTE projections and can expand a
        // shared scalar DAG into an exponential tree during compilation.
        // Keep explicit evaluation sites in this test backend, including
        // ordinary arithmetic DAGs. This is not an expression guard and is
        // never printed into production Snowflake SQL.
        // Only the outer query has WITH; its CTE bodies are expanded there.
        if query.with.is_some() {
            expand_lateral_aliases(query);
        }
        if let Some(with) = &mut query.with {
            for cte in &mut with.cte_tables {
                cte.materialized = Some(CteAsMaterialized::Materialized);
            }
        }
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
                let mut parsed =
                    parse_sql(&format!("SELECT value FROM json_each({})", inputs[0])).unwrap();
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
        // Equality of TIMESTAMP_TZ values is equality of instants, whatever
        // their offsets: compare the instants where a side makes a timestamp.
        fn timestamp(value: &Expr) -> bool {
            match value {
                Expr::Nested(inner) => timestamp(inner),
                Expr::Function(call) => matches!(
                    call.name.to_string().to_ascii_uppercase().as_str(),
                    "TO_TIMESTAMP_TZ" | "TRY_TO_TIMESTAMP_TZ" | "CONVERT_TIMEZONE" | "DATEADD"
                ),
                _ => false,
            }
        }
        let instant = |value: &Expr| expr(&format!("TYPEQL_INSTANT({value})"));
        match e {
            Expr::BinaryOp { left, op: BinaryOperator::Eq | BinaryOperator::NotEq, right }
            | Expr::IsDistinctFrom(left, right)
            | Expr::IsNotDistinctFrom(left, right)
                if timestamp(left) || timestamp(right) =>
            {
                **left = instant(left);
                **right = instant(right);
            }
            Expr::InList { expr: value, list, .. } if timestamp(value) || list.iter().any(timestamp) => {
                **value = instant(value);
                for item in list.iter_mut() {
                    *item = instant(item);
                }
            }
            _ => {}
        }
        match e {
            Expr::Cast {
                expr: inner,
                data_type,
                kind,
                ..
            } => {
                let trying = *kind == CastKind::TryCast;
                *kind = CastKind::Cast;
                if data_type.to_string().starts_with("TIMESTAMP") {
                    *e = expr(&format!("TO_TIMESTAMP_TZ({inner})"));
                } else if data_type.to_string() == "DATE" {
                    *e = expr(&format!("TO_DATE({inner})"));
                } else if data_type.to_string() == "DECFLOAT" {
                    *e = expr(&format!("TO_DECFLOAT({inner})"));
                } else if data_type.to_string() == "BOOLEAN" {
                    let function = if trying { "TRY_TO_BOOLEAN" } else { "TO_BOOLEAN" };
                    *e = expr(&format!("{function}({inner})"));
                } else if data_type.to_string().replace(' ', "") == "NUMBER(38,0)" {
                    let function = if trying {
                        "TYPEQL_TRY_INTEGER"
                    } else {
                        "TYPEQL_VARIANT_INTEGER"
                    };
                    *e = expr(&format!("{function}({inner})"));
                } else if let Some((precision, scale)) = data_type
                    .to_string()
                    .replace(' ', "")
                    .strip_prefix("NUMBER(")
                    .and_then(|v| v.strip_suffix(')'))
                    .and_then(|v| v.split_once(','))
                    .map(|(p, s)| (p.to_owned(), s.to_owned()))
                {
                    *e = expr(&format!(
                        "TYPEQL_FIXED_NUMBER({inner}, {precision}, {scale})"
                    ));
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
                // Build the strict conjunction/disjunction as an AST. Reparse
                // of a growing nested call both repeats the prefix and hits
                // the parser's nesting limit on a valid flat WHERE list.
                let mut operands = Vec::new();
                for operand in [left.as_ref(), right.as_ref()] {
                    if let Expr::Function(call) = operand {
                        if call.name.to_string() == name {
                            operands.extend(args(call));
                            continue;
                        }
                    }
                    operands.push(operand.clone());
                }
                let Expr::Function(mut call) = expr(&format!("{name}()")) else {
                    unreachable!()
                };
                call.args = FunctionArguments::List(FunctionArgumentList {
                    duplicate_treatment: None,
                    args: operands
                        .into_iter()
                        .map(|operand| FunctionArg::Unnamed(FunctionArgExpr::Expr(operand)))
                        .collect(),
                    clauses: Vec::new(),
                });
                *e = Expr::Function(call);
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
pub(crate) fn validate_statements(statements: &[Statement]) -> Result<(), &'static str> {
    if !matches!(statements, [Statement::Query(_)]) {
        return Err("expected one query");
    }
    match statements[0].visit(&mut Validate {
        withs: 0,
        expression_depth: 0,
    }) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(reason) => Err(reason),
    }
}
pub(crate) fn sqlite_query(mut statements: Vec<Statement>) -> String {
    let _ = VisitMut::visit(&mut statements, &mut Translate);
    statements[0].to_string()
}

/// Counterexample and summary SQL uses the same Snowflake dialect as reads.
/// A data-test job with unbound parameters is ineligible for local execution.
#[allow(dead_code)]
pub(crate) fn prepare_data_test<'db>(
    db: &'db Connection,
    sql: &str,
) -> rusqlite::Result<rusqlite::Statement<'db>> {
    let statements = parse_sql(sql).map_err(|_| rusqlite::Error::InvalidQuery)?;
    validate_statements(&statements).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if !placeholders(&statements).is_empty() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let statement = db.prepare(&sqlite_query(statements))?;
    if !statement.readonly() || statement.parameter_count() != 0 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(statement)
}

/// A statement after the slot's views were expanded in place. Only there may
/// relation operands be queries with their own WITH.
#[cfg(test)]
pub(crate) fn prepare_inline<'db>(
    db: &'db Connection,
    sql: &str,
) -> rusqlite::Result<rusqlite::Statement<'db>> {
    let statements = parse_sql(sql).map_err(|_| rusqlite::Error::InvalidQuery)?;
    db.prepare(&sqlite_query(statements))
}

pub(crate) fn json_cell(v: ValueRef<'_>) -> Json {
    match v {
        ValueRef::Null => Json::Null,
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(n) => json!(n),
        ValueRef::Text(s) => json!(std::str::from_utf8(s).unwrap()),
        ValueRef::Blob(b) => serde_json::from_slice(b).unwrap(),
    }
}
pub(crate) fn cell(v: &Json) -> Cell {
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
pub(crate) fn parse(s: &str) -> Result<DateTime<FixedOffset>, String> {
    DateTime::parse_from_rfc3339(s)
        .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%#z"))
        .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %:z"))
        .or_else(|_| {
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().fixed_offset())
        })
        .map_err(|e| e.to_string())
}
fn parse_clock(text: &str) -> Result<chrono::NaiveTime, chrono::ParseError> {
    let text = text.trim();
    chrono::NaiveTime::parse_from_str(text, "%H:%M:%S%.f")
        .or_else(|_| chrono::NaiveTime::parse_from_str(text, "%H:%M"))
}
/// A TIMESTAMP_TZ value. SQLite compares it as text, Snowflake as the
/// instant: the UTC instant in fixed width comes first among the sorted keys,
/// so the order of two values is the order of their instants whatever their
/// offsets (equal instants with different offsets still differ as text).
pub(crate) fn stamp(d: DateTime<FixedOffset>) -> Json {
    json!({
        "__snowflake_scalar": "TIMESTAMP_TZ",
        "instant": d.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%S%.9fZ").to_string(),
        "text": d.to_rfc3339_opts(SecondsFormat::Nanos, true),
    })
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

/// Native numeric text, not TypeQL canonical formatting. Snowflake documents
/// omission of FLOAT trailing zeros and preservation of fixed-point scale:
/// https://docs.snowflake.com/en/sql-reference/data-type-conversion
/// https://docs.snowflake.com/en/sql-reference/sql-format-models
/// Its unformatted FLOAT exponent thresholds are unspecified. SQLite's shortest
/// round-trip spelling stands in for those thresholds; tests must compare the
/// parsed numeric value there, not assert a particular decimal/exponent spelling.
pub(crate) fn native_text(value: &Json) -> String {
    if let Some(text) = value.as_str().or_else(|| {
        value.get("__snowflake_scalar")?;
        value.get("text")?.as_str()
    }) {
        return text.to_owned();
    }
    if let Some(number) = value.as_number().filter(|n| n.is_f64()) {
        let text = number.to_string();
        return text.strip_suffix(".0").unwrap_or(&text).to_owned();
    }
    value.to_string()
}

pub(crate) fn scalar(name: &str, a: &[Json]) -> Result<Json, String> {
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
        let law = a.iter().try_fold(Some(and), |known, operand| {
            Ok::<_, &str>(match (known, truth(operand)?) {
                (Some(value), _) | (_, Some(value)) if value != and => Some(value),
                (Some(_), Some(_)) => Some(and),
                _ => None,
            })
        })?;
        return Ok(json!(law));
    }
    if name == "IFF" {
        return Ok(if a[0].as_bool().unwrap_or_else(|| a[0].as_i64().is_some_and(|v| v != 0)) {
            a[1].clone()
        } else {
            a[2].clone()
        });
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
        "TRY_PARSE_JSON" => serde_json::from_str(text(0)?).unwrap_or(Json::Null),
        "AS_VARCHAR" => json!(a[0].as_str()),
        "AS_BOOLEAN" => json!(a[0].as_bool()),
        "GET_PATH" => {
            // Fixed identifier roles and zero-based array positions emitted
            // by the document printer. Never parse a nested string as JSON.
            let mut node = &a[0];
            for step in text(1)?.split(['.', '[']).filter(|s| !s.is_empty()) {
                let child = match step.strip_suffix(']') {
                    Some(index) => node.get(index.parse::<usize>().map_err(|_| "GET_PATH index")?),
                    None => node.get(step),
                };
                let Some(next) = child else { return Ok(Json::Null) };
                node = next;
            }
            node.clone()
        }
        "TRY_TO_NUMBER" if a[1] == 38 && a[2] == 0 => {
            let input = native_text(&a[0]);
            let n = sqlite_decimal(&input).unwrap_or(Json::Null);
            scalar("TYPEQL_TRY_INTEGER", &[n])?
        }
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
        "TO_JSON" => Json::String(a[0].to_string()),
        "PARSE_JSON" => serde_json::from_str(text(0)?).map_err(|e| e.to_string())?,
        // Never round an exact key through binary64. A negative exponent
        // after stripping trailing zeros proves a nonzero fractional part.
        "FLOOR" | "CEIL" if a[0].is_i64() => a[0].clone(),
        "FLOOR" | "CEIL" if a[0]["__snowflake_scalar"] == "DECFLOAT" => {
            let (negative, digits, exponent) = decimal_parts(text(0)?).ok_or("invalid decimal")?;
            if exponent >= 0 {
                a[0].clone()
            } else {
                let end = digits.len().saturating_sub(exponent.unsigned_abs() as usize);
                let whole = if end == 0 {
                    0
                } else {
                    digits[..end].parse::<u64>().map_err(|_| "integer overflow")?
                };
                let away_from_zero = negative == (name == "FLOOR");
                let magnitude = i128::from(whole) + i128::from(away_from_zero);
                let rounded = if negative { -magnitude } else { magnitude };
                json!(i64::try_from(rounded).map_err(|_| "integer overflow")?)
            }
        }
        "FLOOR" => json!(a[0].as_f64().ok_or("FLOOR value")?.floor()),
        "CEIL" => json!(a[0].as_f64().ok_or("CEIL value")?.ceil()),
        "TYPEQL_DIVISOR" if a[0].as_f64() == Some(0.0) => return Err("Division by zero".into()),
        "TYPEQL_DIVISOR" => a[0].clone(),
        // Snowflake compares TIMESTAMP_TZ values as instants.
        "TYPEQL_INSTANT" => match &a[0] {
            Json::Object(value) if value.get("__snowflake_scalar") == Some(&json!("TIMESTAMP_TZ")) => {
                value.get("instant").cloned().unwrap_or(Json::Null)
            }
            other => other.clone(),
        },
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
        "TYPEQL_TRY_INTEGER" => scalar("TYPEQL_VARIANT_INTEGER", a).unwrap_or(Json::Null),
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
        "TYPEQL_FIXED_NUMBER" => {
            let input = native_text(&a[0]);
            let (negative, digits, exponent) =
                decimal_parts(&input).ok_or("NUMBER expects numeric input")?;
            let precision = a[1].as_u64().ok_or("NUMBER precision")? as usize;
            let scale = a[2].as_u64().ok_or("NUMBER scale")? as usize;
            let padding = exponent + scale as i32;
            if padding < 0 {
                return Err("fixture NUMBER conversion would require rounding".into());
            }
            let mut coefficient = digits + &"0".repeat(padding as usize);
            if coefficient.len() > precision {
                return Err("fixture NUMBER precision overflow".into());
            }
            if coefficient.len() <= scale {
                coefficient = "0".repeat(scale + 1 - coefficient.len()) + &coefficient;
            }
            if scale > 0 {
                coefficient.insert(coefficient.len() - scale, '.');
            }
            if negative {
                coefficient.insert(0, '-');
            }
            json!({"__snowflake_scalar":"NUMBER", "text":coefficient})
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
        "TRY_TO_TIMESTAMP_TZ" => date(0).ok().map_or(Json::Null, |value| {
            stamp(value.with_timezone(&Utc).fixed_offset())
        }),
        "DATE_PART" if text(0)?.eq_ignore_ascii_case("epoch_nanosecond") => {
            let timestamp = date(1)?;
            let epoch = i128::from(timestamp.timestamp()) * 1_000_000_000
                + i128::from(timestamp.timestamp_subsec_nanos());
            i64::try_from(epoch).map_or_else(|_| json!(epoch.to_string()), |epoch| json!(epoch))
        }
        "TO_DATE" => {
            json!({"__snowflake_scalar": "DATE", "text": date(0)?.date_naive().to_string()})
        }
        "TRY_TO_DATE" => date(0).ok().map_or(Json::Null, |stamp| {
            json!({"__snowflake_scalar": "DATE", "text": stamp.date_naive().to_string()})
        }),
        "TO_TIME" | "TRY_TO_TIME" => {
            match parse_clock(text(0)?) {
                Ok(time) => json!(time.format("%H:%M:%S%.f").to_string()),
                Err(_) if name == "TRY_TO_TIME" => Json::Null,
                Err(error) => return Err(error.to_string()),
            }
        }
        "TO_BOOLEAN" | "TRY_TO_BOOLEAN" => {
            let parsed = if let Some(value) = a[0].as_bool() {
                Some(value)
            } else if let Some(value) = a[0].as_f64() {
                Some(value != 0.)
            } else {
                match text(0)?.to_ascii_lowercase().as_str() {
                    "true" | "t" | "yes" | "y" | "on" | "1" => Some(true),
                    "false" | "f" | "no" | "n" | "off" | "0" => Some(false),
                    _ => None,
                }
            };
            match parsed {
                Some(value) => json!(value),
                None if name == "TRY_TO_BOOLEAN" => Json::Null,
                None => return Err("invalid Boolean text".into()),
            }
        }
        "TO_VARCHAR" | "TO_CHAR" => {
            if a.len() == 2 {
                match text(1)? {
                    "YYYY-MM-DD" => json!(date(0)?.format("%Y-%m-%d").to_string()),
                    "HH24:MI:SS.FF9" => json!(parse_clock(text(0)?)
                        .map_err(|error| error.to_string())?.format("%H:%M:%S%.9f").to_string()),
                    "YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM" => {
                        json!(date(0)?.to_rfc3339_opts(SecondsFormat::Nanos, false))
                    }
                    r#"YYYY-MM-DD"T"HH24:MI:SS.FF9"Z""# => json!(date(0)?
                        .with_timezone(&Utc)
                        .to_rfc3339_opts(SecondsFormat::Nanos, true)),
                    f => return Err(format!("unsupported format {f}")),
                }
            } else {
                json!(native_text(&a[0]))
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
        "YEAR" => json!(date(0)?.year()),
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
pub(crate) fn register(db: &Connection) {
    for (name, arity) in [
        ("ARRAY_CONSTRUCT", -1),
        ("GET", 2),
        ("GET_PATH", 2),
        ("AS_VARCHAR", 1),
        ("AS_BOOLEAN", 1),
        ("IFF", 3),
        ("TRY_PARSE_JSON", 1),
        ("SYSTEM$TYPEOF", 1),
        ("TRY_TO_NUMBER", 3),
        ("FLOOR", 1),
        ("CEIL", 1),
        ("TYPEQL_DIVISOR", 1),
        ("TYPEQL_INSTANT", 1),
        ("TYPEQL_STRICT_AND", -1),
        ("TYPEQL_STRICT_OR", -1),
        ("TO_VARIANT", 1),
        ("IS_ARRAY", 1),
        ("ARRAY_SIZE", 1),
        ("TYPEOF", 1),
        ("SPLIT_PART", 3),
        ("TO_JSON", 1),
        ("PARSE_JSON", 1),
        ("TO_DOUBLE", 1),
        ("TO_DECFLOAT", 1),
        ("TRY_TO_DECFLOAT", -1),
        ("TYPEQL_VARIANT_INTEGER", 1),
        ("TYPEQL_TRY_INTEGER", 1),
        ("TO_NUMBER", 3),
        ("TYPEQL_FIXED_NUMBER", 3),
        ("TO_TIMESTAMP_TZ", -1),
        ("TRY_TO_TIMESTAMP_TZ", -1),
        ("DATE_PART", 2),
        ("TO_DATE", 1),
        ("TRY_TO_DATE", -1),
        ("TO_TIME", -1),
        ("TRY_TO_TIME", -1),
        ("TO_BOOLEAN", 1),
        ("TRY_TO_BOOLEAN", 1),
        ("TO_VARCHAR", -1),
        ("TO_CHAR", 2),
        ("CONVERT_TIMEZONE", 2),
        ("YEAR", 1),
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
                if name == "SYSTEM$TYPEOF" {
                    // In this fixture Snowflake VARIANTs travel as blobs.
                    // SQL text can contain a document, including bad JSON.
                    let ty = match ctx.get_raw(0) {
                        ValueRef::Text(_) => "VARCHAR",
                        ValueRef::Null => "NULL",
                        _ => "VARIANT",
                    };
                    return Ok(Cell::Text(ty.into()));
                }
                let a: Vec<_> = (0..ctx.len()).map(|i| json_cell(ctx.get_raw(i))).collect();
                let value =
                    scalar(name, &a).map_err(|e| rusqlite::Error::UserFunctionError(e.into()))?;
                // SQLite has no Boolean scalar carrier. An element read
                // from VARIANT keeps its JSON kind even across CTEs.
                Ok(if (matches!(name, "TO_VARIANT" | "TRY_PARSE_JSON") && !value.is_null())
                    || (matches!(name, "GET" | "GET_PATH") && value.is_boolean())
                {
                    Cell::Blob(serde_json::to_vec(&value).unwrap())
                } else {
                    cell(&value)
                })
            },
        )
        .unwrap();
    }
}

/// A connection where a double-quoted name is only an identifier: SQLite
/// would otherwise read an unresolved one as a string literal, so a form the
/// emulation misses gives silently wrong rows instead of an error.
pub(crate) fn strict_connection() -> Connection {
    use rusqlite::config::DbConfig;
    let db = Connection::open_in_memory().unwrap();
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false).unwrap();
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false).unwrap();
    db
}

pub(crate) fn fixture_database() -> Connection {
    let db = strict_connection();
    register(&db);
    db
}


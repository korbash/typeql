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

#[path = "../../../spec/snowflake_conformance/numeric_text.rs"]
mod numeric_text;
pub(crate) use numeric_text::decimal_parts;

// Every recursive syntactic descent consumes input. The already budgeted
// SQL byte length is an upper bound; the parser's stack growth protection
// remains enabled. Its default depth 50 rejects valid depth-20 arithmetic.
fn parse_sql(sql: &str) -> Result<Vec<Statement>, sqlparser::parser::ParserError> {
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
    expression_depth: usize,
}

fn group_aggregate(value: &Expr) -> bool {
    matches!(value, Expr::Function(call) if call.over.is_none()
        && matches!(call.name.to_string().to_ascii_uppercase().as_str(),
            "AVG" | "COUNT" | "MIN" | "MAX" | "SUM" | "COUNT_IF" | "ANY_VALUE"))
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
                                let aggregate = group_aggregate(value);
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
    let statements = parse_sql(sql).expect("grouping validation parse");
    let _ = statements.visit(&mut Queries);
}
impl Visitor for Validate {
    type Break = ();
    fn pre_visit_expr(&mut self, expression: &Expr) -> ControlFlow<()> {
        assert!(
            !matches!(
                expression,
                Expr::Subquery(_) | Expr::Exists { .. } | Expr::InSubquery { .. }
            ),
            "unverified Snowflake expression subquery: {expression}"
        );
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
        self.expression_depth += 1;
        ControlFlow::Continue(())
    }

    fn post_visit_expr(&mut self, _: &Expr) -> ControlFlow<()> {
        self.expression_depth -= 1;
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, table: &TableFactor) -> ControlFlow<()> {
        assert!(
            !matches!(table, TableFactor::Derived { .. }),
            "derived table is outside the verified Snowflake subset"
        );
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, q: &Query) -> ControlFlow<()> {
        assert_eq!(
            self.expression_depth, 0,
            "unverified Snowflake expression subquery"
        );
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
}
struct Translate;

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
fn validated_query(sql: &str) -> Vec<Statement> {
    let statements = parse_sql(sql).unwrap_or_else(|e| panic!("Snowflake parse: {e}"));
    validate_statements(&statements);
    statements
}

fn validate_statements(statements: &[Statement]) {
    assert_eq!(statements.len(), 1);
    assert!(matches!(statements[0], Statement::Query(_)));
    let _ = statements[0].visit(&mut Validate {
        withs: 0,
        expression_depth: 0,
    });
}

/// Enforce the SQL forms verified against the live target before SQLite
/// translation or execution can accidentally accept a wider language.
pub fn validate_verified_query(sql: &str) {
    validated_query(sql);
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
    sqlite_query(parse_sql(&bound).unwrap())
}

fn sqlite_query(mut statements: Vec<Statement>) -> String {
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
    if !matches!(statements.as_slice(), [Statement::Query(_)])
        || !placeholders(&statements).is_empty()
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    validate_statements(&statements);
    db.prepare(&sqlite_query(statements))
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
fn parse_clock(text: &str) -> Result<chrono::NaiveTime, chrono::ParseError> {
    let text = text.trim();
    chrono::NaiveTime::parse_from_str(text, "%H:%M:%S%.f")
        .or_else(|_| chrono::NaiveTime::parse_from_str(text, "%H:%M"))
}
/// A TIMESTAMP_TZ value. SQLite compares it as text, Snowflake as the
/// instant: the UTC instant in fixed width comes first among the sorted keys,
/// so the order of two values is the order of their instants whatever their
/// offsets (equal instants with different offsets still differ as text).
fn stamp(d: DateTime<FixedOffset>) -> Json {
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
fn native_text(value: &Json) -> String {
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

// Numeric JSON text is compared only on explicitly selected test outputs.
// Keep JSON kinds and exact normalized digits outside the ordinary SQLite
// numeric tolerance (which would round a tiny nonzero number to zero).
fn numeric_json_value(value: Json) -> Json {
    match value {
        Json::Number(number) => {
            json!({"number":decimal_parts(&number.to_string()).expect("JSON number")})
        }
        Json::Bool(value) => json!({"boolean":value.to_string()}),
        Json::String(value) => json!({"string":value}),
        Json::Array(values) => {
            json!({"array":values.into_iter().map(numeric_json_value).collect::<Vec<_>>()})
        }
        Json::Object(values) => {
            json!({"object":values.into_iter().map(|(key,value)|(key,numeric_json_value(value))).collect::<serde_json::Map<_,_>>()})
        }
        Json::Null => json!({"null":true}),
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
        // An integrality check must preserve exact IDs above 2^53.
        "FLOOR" if a[0].is_i64() => a[0].clone(),
        "FLOOR" if a[0].get("__snowflake_scalar") == Some(&json!("DECFLOAT")) => {
            let s = text(0)?;
            let (_, _, exponent) = decimal_parts(s).ok_or("FLOOR decimal")?;
            if exponent >= 0 {
                a[0].clone()
            } else {
                json!(s.parse::<f64>().map_err(|_| "FLOOR decimal")?.floor())
            }
        }
        "FLOOR" => json!(a[0].as_f64().ok_or("FLOOR value")?.floor()),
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
    relation_aliases: BTreeSet<String>,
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
    pair_equalities: usize,
}

/// Equalities between two relations a select pairs with CROSS JOIN, each side
/// reading one of them: a join key available where the pairs are formed.
fn pair_equalities(select: &Select) -> usize {
    let alias = |factor: &TableFactor| match factor {
        // A relation read without an alias is qualified by its bare name.
        TableFactor::Table { name, alias, .. } => Some(alias.as_ref().map_or_else(
            || name.0.last().map(|part| part.to_string().trim_matches('"').to_owned()).unwrap_or_default(),
            |alias| alias.name.value.clone(),
        )),
        _ => None,
    };
    let mut paired = BTreeSet::new();
    for table in &select.from {
        paired.extend(alias(&table.relation));
        for join in &table.joins {
            if matches!(join.join_operator, JoinOperator::CrossJoin(_)) {
                paired.extend(alias(&join.relation));
            }
        }
    }
    if paired.len() < 2 {
        return 0;
    }
    fn relations(value: &Expr, found: &mut BTreeSet<String>) {
        let _ = visit_expressions(value, |node| {
            if let Expr::CompoundIdentifier(parts) = node {
                if parts.len() == 2 {
                    found.insert(parts[0].value.clone());
                }
            }
            ControlFlow::<()>::Continue(())
        });
    }
    fn count(predicate: &Expr, paired: &BTreeSet<String>) -> usize {
        match predicate {
            Expr::Nested(inner) => count(inner, paired),
            Expr::BinaryOp { left, op: BinaryOperator::And, right } => {
                count(left, paired) + count(right, paired)
            }
            Expr::BinaryOp { left, op: BinaryOperator::Eq, right } => {
                let (mut ours, mut theirs) = (BTreeSet::new(), BTreeSet::new());
                relations(left, &mut ours);
                relations(right, &mut theirs);
                let single = |side: &BTreeSet<String>| side.len() == 1 && side.is_subset(paired);
                usize::from(single(&ours) && single(&theirs) && ours != theirs)
            }
            _ => 0,
        }
    }
    select.selection.as_ref().map_or(0, |predicate| count(predicate, &paired))
}

/// Conjuncts of WHERE evaluated on the pairs of a product: in a select that
/// pairs relations with CROSS JOIN, or that reads such pairs (a CTE that kept
/// them without grouping). A condition on one role's rows placed before the
/// pairing is not counted; the same condition evaluated on pairs is.
/// Joins that more than one select performs on the same rows: one relation
/// joined to another by one condition, aliases replaced by the relations
/// they name (a structural comparison). Each repetition beyond the first
/// counts.
fn repeated_joins(statements: &[Statement]) -> usize {
    fn selects<'a>(set: &'a SetExpr, out: &mut Vec<&'a Select>) {
        match set {
            SetExpr::Select(select) => out.push(select),
            SetExpr::SetOperation { left, right, .. } => {
                selects(left, out);
                selects(right, out);
            }
            SetExpr::Query(query) => selects(&query.body, out),
            _ => {}
        }
    }
    let mut all = Vec::new();
    for statement in statements {
        let Statement::Query(query) = statement else { continue };
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                selects(&cte.query.body, &mut all);
            }
        }
        selects(&query.body, &mut all);
    }
    let mut seen = BTreeMap::<String, usize>::new();
    for select in all {
        let mut names = BTreeMap::new();
        let name = |factor: &TableFactor, names: &mut BTreeMap<String, String>| match factor {
            TableFactor::Table { name, alias, .. } => {
                let relation = name.to_string();
                let alias = alias.as_ref().map_or_else(|| relation.clone(), |alias| format!("\"{}\"", alias.name.value));
                names.insert(alias, relation.clone());
                Some(relation)
            }
            _ => None,
        };
        for table in &select.from {
            let Some(from) = name(&table.relation, &mut names) else { continue };
            for join in &table.joins {
                let Some(target) = name(&join.relation, &mut names) else { continue };
                let condition = match &join.join_operator {
                    JoinOperator::Inner(JoinConstraint::On(on)) | JoinOperator::Join(JoinConstraint::On(on))
                    | JoinOperator::LeftOuter(JoinConstraint::On(on)) | JoinOperator::Left(JoinConstraint::On(on)) => on.to_string(),
                    _ => continue,
                };
                let mut condition = condition;
                for (alias, relation) in &names {
                    condition = condition.replace(&format!("{alias}."), &format!("{relation}."));
                }
                *seen.entry(format!("{from}|{target}|{condition}")).or_default() += 1;
            }
        }
    }
    seen.values().map(|count| count - 1).sum()
}

/// Whether every equality conjunct compares columns (other conjuncts are
/// not keys).
fn equalities_of_columns(predicate: &Expr) -> bool {
    match predicate {
        Expr::Nested(inner) => equalities_of_columns(inner),
        Expr::BinaryOp { left, op: BinaryOperator::And, right } => equalities_of_columns(left) && equalities_of_columns(right),
        Expr::BinaryOp { op: BinaryOperator::Eq, .. } | Expr::IsNotDistinctFrom(..) => column_equalities(predicate),
        _ => true,
    }
}

/// Conjuncts of a join condition that are not equalities of two columns.
fn pair_terms(predicate: &Expr) -> usize {
    match predicate {
        Expr::Nested(inner) => pair_terms(inner),
        Expr::BinaryOp { left, op: BinaryOperator::And, right } => pair_terms(left) + pair_terms(right),
        Expr::BinaryOp { left, op: BinaryOperator::Eq, right } | Expr::IsNotDistinctFrom(left, right)
            if column_equalities(&Expr::BinaryOp { left: left.clone(), op: BinaryOperator::Eq, right: right.clone() }) => 0,
        _ => 1,
    }
}

/// Divisions whose divisor is neither a number literal nor `NULLIF(…, 0)`:
/// a zero there fails the query. A promise of a nonzero divisor is of facts,
/// and SQL may divide on rows that are not facts (docs/sql-generation.md).
fn unchecked_divisions(statements: &[Statement]) -> usize {
    fn tested(value: &Expr) -> bool {
        match value {
            Expr::Nested(inner) | Expr::UnaryOp { expr: inner, .. } => tested(inner),
            Expr::Value(_) => true,
            Expr::Function(function) => function.name.to_string().eq_ignore_ascii_case("NULLIF"),
            _ => false,
        }
    }
    // A shared value or a column read through a CTE carries its definition
    // under its name: a divisor reading a tested definition is tested.
    let mut names = BTreeSet::new();
    for statement in statements {
        let mut collect = |select: &Select| {
            for item in &select.projection {
                if let SelectItem::ExprWithAlias { expr, alias } = item {
                    if tested(expr) {
                        names.insert(alias.value.clone());
                    }
                }
            }
        };
        if let Statement::Query(query) = statement {
            fn selects<'a>(set: &'a SetExpr, out: &mut Vec<&'a Select>) {
                match set {
                    SetExpr::Select(select) => out.push(select),
                    SetExpr::SetOperation { left, right, .. } => {
                        selects(left, out);
                        selects(right, out);
                    }
                    SetExpr::Query(query) => selects(&query.body, out),
                    _ => {}
                }
            }
            let mut all = Vec::new();
            if let Some(with) = &query.with {
                for cte in &with.cte_tables {
                    selects(&cte.query.body, &mut all);
                }
            }
            selects(&query.body, &mut all);
            all.into_iter().for_each(&mut collect);
        }
    }
    let checked = |divisor: &Expr| {
        tested(divisor) || match divisor {
            Expr::Identifier(name) => names.contains(&name.value),
            Expr::CompoundIdentifier(parts) => parts.last().is_some_and(|name| names.contains(&name.value)),
            Expr::Nested(inner) => matches!(inner.as_ref(), Expr::Identifier(name) if names.contains(&name.value)),
            _ => false,
        }
    };
    let mut count = 0;
    for statement in statements {
        let _ = visit_expressions(statement, |value| {
            if let Expr::BinaryOp { op: BinaryOperator::Divide | BinaryOperator::Modulo, right, .. } = value {
                count += usize::from(!checked(right));
            }
            ControlFlow::<()>::Continue(())
        });
    }
    count
}

fn pair_conditions(statements: &[Statement]) -> usize {
    fn conjuncts(predicate: &Expr) -> usize {
        match predicate {
            Expr::Nested(inner) => conjuncts(inner),
            Expr::BinaryOp { left, op: BinaryOperator::And, right } => {
                conjuncts(left) + conjuncts(right)
            }
            _ => 1,
        }
    }
    /// The conditions on pairs in `body` and whether its rows are pairs.
    fn pairs_in(set: &SetExpr, paired: &BTreeSet<String>) -> (usize, bool) {
        match set {
            SetExpr::Select(select) => {
                let name = |factor: &TableFactor| match factor {
                    TableFactor::Table { name, .. } => Some(name.to_string()),
                    _ => None,
                };
                // A pairing condition of a product is printed in `ON` of an
                // inner join: it is evaluated on the pairs too.
                let mut pairs = false;
                let mut on = 0;
                for table in &select.from {
                    pairs |= name(&table.relation).is_some_and(|name| paired.contains(&name));
                    for join in &table.joins {
                        match &join.join_operator {
                            JoinOperator::CrossJoin(_) => pairs = true,
                            // Equalities of columns are join keys; any other
                            // conjunct of an inner join is evaluated on pairs.
                            JoinOperator::Inner(JoinConstraint::On(predicate))
                            | JoinOperator::Join(JoinConstraint::On(predicate)) => {
                                let conditions = pair_terms(predicate);
                                pairs |= conditions > 0;
                                on += conditions;
                            }
                            _ => {}
                        }
                    }
                }
                let grouped = matches!(&select.group_by, GroupByExpr::Expressions(keys, _) if !keys.is_empty())
                    || select.projection.iter().any(|item| {
                        visit_expressions(item, |value| match group_aggregate(value) {
                            true => ControlFlow::Break(()),
                            false => ControlFlow::Continue(()),
                        })
                        .is_break()
                    });
                let count = match (pairs, &select.selection) {
                    (true, Some(predicate)) => on + conjuncts(predicate),
                    (true, None) => on,
                    _ => 0,
                };
                (count, pairs && !grouped)
            }
            SetExpr::SetOperation { left, right, .. } => {
                let (left, left_pairs) = pairs_in(left, paired);
                let (right, right_pairs) = pairs_in(right, paired);
                (left + right, left_pairs || right_pairs)
            }
            SetExpr::Query(query) => query_pairs(query, &mut paired.clone()),
            _ => (0, false),
        }
    }
    fn query_pairs(query: &Query, paired: &mut BTreeSet<String>) -> (usize, bool) {
        let mut count = 0;
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                let (conditions, pairs) = pairs_in(&cte.query.body, paired);
                count += conditions;
                if pairs {
                    paired.insert(cte.alias.name.to_string());
                }
            }
        }
        let (conditions, pairs) = pairs_in(&query.body, paired);
        (count + conditions, pairs)
    }
    statements
        .iter()
        .map(|statement| match statement {
            Statement::Query(statement) => query_pairs(statement, &mut BTreeSet::new()).0,
            _ => 0,
        })
        .sum()
}

/// Whether a join condition is equalities of columns: a lookup key that
/// needs no computed column.
fn column_equalities(predicate: &Expr) -> bool {
    // A literal compared with a column is no computed key either.
    let column = |operand: &Expr| {
        matches!(operand, Expr::Identifier(_) | Expr::CompoundIdentifier(_) | Expr::Value(_))
    };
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
                self.pair_equalities += pair_equalities(select);
                if let Some(predicate) = &select.selection {
                    self.count("clause", "where");
                    self.filter(select, predicate);
                }
                if matches!(&select.group_by, GroupByExpr::Expressions(expressions, _) if !expressions.is_empty())
                {
                    self.count("stage", "aggregate");
                    self.count("clause", "group_by");
                    if matches!(&select.group_by, GroupByExpr::Expressions(expressions, _) if expressions.iter().any(|expr| matches!(expr, Expr::GroupingSets(_))))
                    {
                        self.count("clause", "grouping_sets");
                    }
                } else if select.projection.iter().any(|item| {
                    visit_expressions(item, |value| {
                        if group_aggregate(value) {
                            ControlFlow::Break(())
                        } else {
                            ControlFlow::Continue(())
                        }
                    }).is_break()
                }) {
                    self.count("stage", "aggregate");
                }
                if select.distinct.is_some() {
                    self.count("clause", "distinct");
                }
                for item in &select.projection {
                    // A column printed without `AS` keeps its own name.
                    let (alias, expr) = match item {
                        SelectItem::ExprWithAlias { alias, expr } => (alias.value.as_str(), expr),
                        SelectItem::UnnamedExpr(expr @ Expr::CompoundIdentifier(parts)) => match parts.last() {
                            Some(last) => (last.value.as_str(), expr),
                            None => continue,
                        },
                        _ => continue,
                    };
                    self.count("alias", alias);
                    if let Expr::CompoundIdentifier(parts) = expr {
                        if let Some(column) = parts.last() {
                            self.count("projection", &column.value);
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
                    // A conjunct of an inner join that is not an equality of
                    // columns is a condition of a pair (`INNER JOIN … ON` of a
                    // product), not a key; every conjunct of a left join is a key.
                    let inner = matches!(join.join_operator, JoinOperator::Inner(_) | JoinOperator::Join(_));
                    let computed = match inner {
                        true => !equalities_of_columns(predicate),
                        false => !column_equalities(predicate),
                    };
                    self.computed_join_keys += usize::from(computed);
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
                // A stage of members: the distinct values of one column, a
                // single item grouped by itself.
                if let SetExpr::Select(select) = cte.query.body.as_ref() {
                    let item = match select.projection.as_slice() {
                        [SelectItem::ExprWithAlias { expr, .. } | SelectItem::UnnamedExpr(expr)] => Some(expr),
                        _ => None,
                    };
                    if let (Some(item), GroupByExpr::Expressions(keys, _)) = (item, &select.group_by) {
                        if keys.len() == 1 && keys[0] == *item {
                            self.count("stage", "members");
                        }
                    }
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
                        // A whole row of a relation packed into an array.
                        ("ARRAY_CONSTRUCT", [Expr::Identifier(column), ..])
                            if self.relation_aliases.contains(&column.value) =>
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

pub fn expression_nodes(sql: &str) -> usize {
    let statements = parse_sql(sql).expect("SQL expression count parse");
    count_expression_nodes(&statements)
}

fn count_expression_nodes(statements: &[Statement]) -> usize {
    let mut count = 0;
    for statement in statements {
        let _ = visit_expressions(statement, |_| {
            count += 1;
            ControlFlow::<()>::Continue(())
        });
    }
    count
}

pub fn profile(sql: &str) -> Profile {
    let mut profile = Profile::default();
    let statements = parse_sql(sql).expect("SQL profile parse");
    // Relation aliases: a bare one used as a value reads a whole row.
    #[derive(Default)]
    struct Aliases(BTreeSet<String>);
    impl Visitor for Aliases {
        type Break = ();
        fn pre_visit_table_factor(&mut self, factor: &TableFactor) -> ControlFlow<()> {
            if let TableFactor::Table { name, alias, .. } = factor {
                // A relation read without an alias is named by its bare name.
                match alias {
                    Some(alias) => self.0.insert(alias.name.value.clone()),
                    None => self.0.insert(name.0.last().map(|part| part.to_string().trim_matches('"').to_owned()).unwrap_or_default()),
                };
            }
            ControlFlow::Continue(())
        }
    }
    let mut aliases = Aliases::default();
    let _ = statements.visit(&mut aliases);
    profile.relation_aliases = aliases.0;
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
    let statements = parse_sql(sql).expect("SQL profile parse");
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

/// A connection where a double-quoted name is only an identifier: SQLite
/// would otherwise read an unresolved one as a string literal, so a form the
/// emulation misses gives silently wrong rows instead of an error.
fn strict_connection() -> Connection {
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

fn seeded(tables: &Json) -> Connection {
    let db = fixture_database();
    let mut schemas = BTreeSet::new();
    for t in list(tables) {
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
    db
}

pub fn check(group: &Json, dates: bool) -> usize {
    let db = seeded(&group["tables"]);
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
        validate_verified_query(compiled);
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
        let named = q["expected"].as_array().and_then(|r| r.first()).is_some_and(Json::is_object);
        let (columns, rows) = read_rows(&mut statement, named).unwrap_or_else(|e| panic!("{}: {e}", q["name"]));
        if let Some(expected) = q.get("expected") {
            // Numeric text has a database-owned spelling. Only explicitly named
            // columns use value comparison; every other text cell stays exact.
            let normalize = |rows: &[Json]| {
                rows.iter()
                    .map(|row| {
                        let mut row = row.clone();
                        numeric_text::normalize_row(&mut row, &columns, q);
                        if let Some(numeric_json) = q["native_numeric_json_columns"].as_array() {
                            for (i, name) in columns.iter().enumerate() {
                                if !numeric_json.iter().any(|column| column.as_str() == Some(name)) {
                                    continue;
                                }
                                let cell = if named {
                                    row.get_mut(name)
                                } else {
                                    row.get_mut(i)
                                };
                                if let Some(cell) = cell.filter(|cell| !cell.is_null()) {
                                    let parsed =
                                        serde_json::from_str(cell.as_str().expect("JSON text"))
                                            .expect("valid JSON numeric display");
                                    *cell = numeric_json_value(parsed);
                                }
                            }
                        }
                        row
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                bag(&normalize(&rows), dates),
                bag(&normalize(list(expected)), dates),
                "{}",
                q["name"]
            );
        }
    }
    list(&group["queries"]).len()
}

fn read_rows(statement: &mut rusqlite::Statement<'_>, named: bool) -> rusqlite::Result<(Vec<String>, Vec<Json>)> {
    let columns: Vec<_> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut cursor = statement.query([])?;
    let mut rows = vec![];
    while let Some(row) = cursor.next()?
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
    Ok((columns, rows))
}

#[cfg(feature = "sql-check")]
pub const PROBE_SQL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(all(feature = "sql-check", target_os = "linux"))]
fn probe_thread_time() -> Option<std::time::Duration> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes one timespec to this live stack slot.
    (unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) } == 0)
        .then(|| std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
}

#[cfg(feature = "sql-check")]
fn install_probe_timeout(db: &Connection, timeout: std::time::Duration) -> rusqlite::Result<()> {
    // Preparation, stepping and the callback run synchronously on the same
    // worker. Exclude time waiting for a CPU and work done by other probes.
    let wall_start = std::time::Instant::now();
    #[cfg(target_os = "linux")]
    let cpu_start = probe_thread_time();
    // The interval controls only how often SQLite polls the clock.
    db.progress_handler(1_000, Some(move || {
        #[cfg(target_os = "linux")]
        if let Some(elapsed) = cpu_start.and_then(|start| probe_thread_time()?.checked_sub(start)) {
            return elapsed >= timeout;
        }
        wall_start.elapsed() >= timeout
    }))
}

#[cfg(feature = "sql-check")]
pub fn probe_rows(mut query: ProbeQuery, sql: &str, parameters: &Json, tables: &Json, bindings: &Json, named: bool) -> rusqlite::Result<(Vec<String>, Vec<Json>)> {
    let db = seeded(tables);
    let translated = if list(parameters).is_empty() && bindings.as_object().is_some_and(|values| values.is_empty()) {
        assert!(placeholders(&query.statements).is_empty(), "parameter contract");
        let _ = VisitMut::visit(&mut query.statements, &mut Translate);
        query.statements[0].to_string()
    } else {
        translate(sql, parameters, bindings)
    };
    install_probe_timeout(&db, PROBE_SQL_TIMEOUT)?;
    let mut statement = db.prepare(&translated)?;
    read_rows(&mut statement, named)
}

#[cfg(feature = "sql-check")]
pub struct ProbeQuery {
    statements: Vec<Statement>,
}

#[cfg(feature = "sql-check")]
impl ProbeQuery {
    pub fn parse(sql: &str) -> Self {
        Self { statements: validated_query(sql) }
    }

    pub fn metrics(&self, count_growth_nodes: bool) -> Json {
        let mut profile = Profile::default();
        let _ = self.statements.visit(&mut profile);
        let mut inline = InlineReads::default();
        let _ = self.statements.visit(&mut inline);
        profile.table_reads.extend(inline.reads);
        let mut metrics = json!({
            "joins": profile.joins,
            "reads": profile.table_reads,
            "read_count": profile.table_reads.values().sum::<usize>(),
            "aggregations": profile.occurrences("stage:aggregate"),
            "windows": profile.windows,
            "grouping_sets": profile.occurrences("clause:grouping_sets"),
            "row_deduplication": profile.occurrences("clause:distinct") + profile.unions,
            "pair_equalities": profile.pair_equalities,
            "pair_conditions": pair_conditions(&self.statements),
            "unchecked_divisions": unchecked_divisions(&self.statements),
            "union_alls": profile.union_alls,
            "repeated_joins": repeated_joins(&self.statements),
            "ctes": profile.ctes,
        });
        let readability = readability(&self.statements);
        for (key, value) in readability {
            metrics[key] = json!(value);
        }
        if count_growth_nodes {
            metrics["nodes"] = json!(count_expression_nodes(&self.statements));
        }
        metrics
    }
}

/// Read CTEs with no input relation are inline table fixtures. Keep the
/// source identity from the read name without its allocated CTE position.
#[cfg(feature = "sql-check")]
#[derive(Default)]
struct InlineReads {
    sources: BTreeMap<String, String>,
    reads: BTreeMap<String, usize>,
}

#[cfg(feature = "sql-check")]
impl Visitor for InlineReads {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                // An inline catalog read is a CTE of literal rows; its
                // identity is its content.
                fn literal(body: &SetExpr) -> bool {
                    match body {
                        SetExpr::Select(select) => select.from.is_empty(),
                        SetExpr::SetOperation { left, right, .. } => literal(left) && literal(right),
                        SetExpr::Values(_) => true,
                        _ => false,
                    }
                }
                // The planner names a catalog of rows written in the model
                // `inline` (with a numeric suffix when there are several).
                let name = cte.alias.name.value.as_str();
                let stem = match name.rsplit_once('_') {
                    Some((stem, counter)) if counter.bytes().all(|byte| byte.is_ascii_digit()) => stem,
                    _ => name,
                };
                if stem == "inline" && literal(&cte.query.body) {
                    // FNV-1a: stable across runs and toolchains.
                    let mut hash: u64 = 0xcbf29ce484222325;
                    for byte in cte.query.body.to_string().bytes() {
                        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
                    }
                    // A CTE is computed once however many selects read
                    // it, as a table read is: each definition is one read
                    // of the literal source (two CTEs with one body are two).
                    let source = format!("inline:{:012x}", hash & 0xffff_ffff_ffff);
                    *self.reads.entry(source.clone()).or_default() += 1;
                    self.sources.insert(cte.alias.name.to_string(), source);
                }
            }
        }
        ControlFlow::Continue(())
    }

}

/// Readability defects of generated SQL that a person would not write:
/// a CTE that only renames or carries columns of one other CTE, a column
/// copied unchanged through such a layer, a CASE that re-encodes a value
/// as itself (`CASE WHEN x = 'a' THEN 'a' ... END`), a CASE whose test is
/// decided by literals alone, and other operations decided by literals
/// (`'a' = 'b'`, `TRUE AND x`, `COALESCE(TRUE, x)`).
#[cfg(feature = "sql-check")]
fn readability(statements: &[Statement]) -> [(&'static str, usize); 5] {
    #[derive(Default)]
    struct Readability {
        projection_ctes: usize,
        passthrough_columns: usize,
        identity_cases: usize,
        literal_cases: usize,
        foldable_constants: usize,
    }

    fn literal(value: &Expr) -> bool {
        match value {
            Expr::Value(value) => !matches!(value.value, Value::Placeholder(_)),
            Expr::Nested(inner) | Expr::Cast { expr: inner, .. } => literal(inner),
            Expr::UnaryOp { expr, .. } => literal(expr),
            _ => false,
        }
    }

    fn boolean_literal(value: &Expr) -> bool {
        match value {
            Expr::Value(value) => matches!(value.value, Value::Boolean(_)),
            Expr::Nested(inner) => boolean_literal(inner),
            _ => false,
        }
    }

    fn null_literal(value: &Expr) -> bool {
        match value {
            Expr::Value(value) => matches!(value.value, Value::Null),
            Expr::Nested(inner) | Expr::Cast { expr: inner, .. } => null_literal(inner),
            _ => false,
        }
    }

    fn unnested(value: &Expr) -> &Expr {
        match value {
            Expr::Nested(inner) => unnested(inner),
            _ => value,
        }
    }

    fn column(value: &Expr) -> bool {
        matches!(unnested(value), Expr::Identifier(_) | Expr::CompoundIdentifier(_))
    }

    fn identity_case(operand: &Option<Box<Expr>>, conditions: &[CaseWhen], fallback: &Option<Box<Expr>>) -> bool {
        if operand.is_some() || conditions.is_empty() || fallback.as_deref().is_some_and(|value| !null_literal(value)) {
            return false;
        }
        let mut subject = None;
        conditions.iter().all(|arm| {
            let Expr::BinaryOp { left, op: BinaryOperator::Eq, right } = unnested(&arm.condition) else {
                return false;
            };
            let (value, tag) = if literal(right) { (left, right) } else { (right, left) };
            if literal(value) || !literal(tag) || unnested(tag) != unnested(&arm.result) {
                return false;
            }
            subject.get_or_insert(unnested(value)) == &unnested(value)
        })
    }

    impl Visitor for Readability {
        type Break = ();

        fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
            let Some(with) = &query.with else {
                return ControlFlow::Continue(());
            };
            let names = with.cte_tables.iter().map(|cte| cte.alias.name.value.as_str()).collect::<BTreeSet<_>>();
            for cte in &with.cte_tables {
                let SetExpr::Select(select) = cte.query.body.as_ref() else {
                    continue;
                };
                let grouped = match &select.group_by {
                    GroupByExpr::All(_) => true,
                    GroupByExpr::Expressions(keys, modifiers) => !keys.is_empty() || !modifiers.is_empty(),
                };
                let single_cte_input = matches!(select.from.as_slice(), [input]
                    if input.joins.is_empty() && matches!(&input.relation,
                        TableFactor::Table { name, args: None, .. }
                            if name.0.len() == 1 && names.contains(name.to_string().trim_matches('"'))));
                let mut windowed = false;
                let _ = select.projection.visit(&mut WindowSearch(&mut windowed));
                if !single_cte_input || grouped || windowed || select.selection.is_some()
                    || select.having.is_some() || select.qualify.is_some() || select.distinct.is_some()
                {
                    continue;
                }
                self.projection_ctes += 1;
                self.passthrough_columns += select.projection.iter().filter(|item| match item {
                    SelectItem::UnnamedExpr(value) | SelectItem::ExprWithAlias { expr: value, .. } => column(value),
                    _ => true,
                }).count();
            }
            ControlFlow::Continue(())
        }

        fn pre_visit_expr(&mut self, value: &Expr) -> ControlFlow<()> {
            match value {
                Expr::Case { operand, conditions, else_result, .. } => {
                    if identity_case(operand, conditions, else_result) {
                        self.identity_cases += 1;
                    }
                    if operand.as_deref().is_some_and(literal)
                        || conditions.iter().any(|arm| constant(&arm.condition))
                    {
                        self.literal_cases += 1;
                    }
                }
                Expr::BinaryOp { left, op, right } => {
                    let comparison = matches!(op, BinaryOperator::Eq | BinaryOperator::NotEq
                        | BinaryOperator::Lt | BinaryOperator::LtEq | BinaryOperator::Gt | BinaryOperator::GtEq);
                    let logical = matches!(op, BinaryOperator::And | BinaryOperator::Or);
                    if (comparison && literal(left) && literal(right))
                        || (logical && (boolean_literal(left) || boolean_literal(right)))
                    {
                        self.foldable_constants += 1;
                    }
                }
                Expr::UnaryOp { op: UnaryOperator::Not, expr } if boolean_literal(expr) => {
                    self.foldable_constants += 1;
                }
                Expr::Function(function) if function.name.to_string().eq_ignore_ascii_case("COALESCE") => {
                    if args(function).first().is_some_and(|first| literal(first) && !null_literal(first)) {
                        self.foldable_constants += 1;
                    }
                }
                _ => {}
            }
            ControlFlow::Continue(())
        }
    }

    /// A test made of literals only, including functions over literals.
    fn constant(value: &Expr) -> bool {
        struct Search(bool);
        impl Visitor for Search {
            type Break = ();
            fn pre_visit_expr(&mut self, value: &Expr) -> ControlFlow<()> {
                let variable = match value {
                    Expr::Identifier(_) | Expr::CompoundIdentifier(_) | Expr::Subquery(_) | Expr::Exists { .. } => true,
                    Expr::Value(value) => matches!(value.value, Value::Placeholder(_)),
                    Expr::Function(function) => function.over.is_some(),
                    _ => false,
                };
                if variable {
                    self.0 = false;
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            }
        }
        let mut search = Search(true);
        let _ = value.visit(&mut search);
        search.0
    }

    struct WindowSearch<'a>(&'a mut bool);
    impl Visitor for WindowSearch<'_> {
        type Break = ();
        fn pre_visit_expr(&mut self, value: &Expr) -> ControlFlow<()> {
            if matches!(value, Expr::Function(function) if function.over.is_some()) {
                *self.0 = true;
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        }
    }

    let mut found = Readability::default();
    for statement in statements {
        let _ = statement.visit(&mut found);
    }
    [
        ("projection_ctes", found.projection_ctes),
        ("passthrough_columns", found.passthrough_columns),
        ("identity_cases", found.identity_cases),
        ("literal_cases", found.literal_cases),
        ("foldable_constants", found.foldable_constants),
    ]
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

    #[cfg(feature = "sql-check")]
    #[test]
    fn sqlite_probe_polls_elapsed_time_and_can_run_again() -> rusqlite::Result<()> {
        let db = Connection::open_in_memory()?;
        // Finite even if the interrupt hook regresses.
        let query = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5000)
                     SELECT count(*) FROM n";
        let count = || db.query_row(query, [], |row| row.get::<_, i64>(0));
        install_probe_timeout(&db, std::time::Duration::ZERO)?;
        assert!(matches!(count(), Err(rusqlite::Error::SqliteFailure(code, _))
            if code.code == rusqlite::ErrorCode::OperationInterrupted));
        install_probe_timeout(&db, PROBE_SQL_TIMEOUT)?;
        assert_eq!(count()?, 5000);
        Ok(())
    }

    #[test]
    fn native_numeric_text_preserves_documented_rules_and_round_trips() {
        for (number, expected) in [(0.5, "0.5"), (1.5, "1.5"), (42.25, "42.25"), (42.0, "42")] {
            assert_eq!(native_text(&json!(number)), expected);
        }
        assert_eq!(
            native_text(&json!({"__snowflake_scalar":"NUMBER(10,2)","text":"42.00"})),
            "42.00"
        );
        assert_eq!(run("SELECT TO_VARCHAR(42::NUMBER(10,2)), TO_VARCHAR(42.25::NUMBER(10,2)), TO_VARCHAR(1.5::FLOAT)").unwrap(), vec![json!(["42.00","42.25","1.5"])]);
        for number in [1e-20, 1e30, 1.0 / 3.0, -0.0, 0.1 + 0.2] {
            assert_eq!(native_text(&json!(number)).parse::<f64>().unwrap(), number);
        }
    }

    #[test]
    fn numeric_json_expectations_keep_small_values_and_json_kinds() {
        let parsed = |text| numeric_json_value(serde_json::from_str(text).unwrap());
        assert_eq!(parsed("[0.0000000001,2]"), parsed("[1e-10,2]"));
        assert_ne!(parsed("[1e-10,2]"), parsed("[0,2]"));
        assert_ne!(parsed("[false,2]"), parsed("[0,2]"));
        assert_ne!(parsed("[1,2]"), parsed("[\"1\",2]"));
    }

    #[test]
    fn numeric_text_expectations_do_not_relax_other_cells_or_numeric_values() {
        let fixture = |columns: Json, expected: &str| json!({"tables":[],"queries":[{"name":"native text contract", "parameters":[], "sql":"SELECT '1e-20' AS value", "native_numeric_text_columns":columns, "expected":[[expected]]}]});
        assert_eq!(
            check(&fixture(json!(["value"]), "0.00000000000000000001"), false),
            1
        );
        assert!(std::panic::catch_unwind(|| check(
            &fixture(json!([]), "0.00000000000000000001"),
            false
        ))
        .is_err());
        assert!(
            std::panic::catch_unwind(|| check(&fixture(json!(["value"]), "2e-20"), false)).is_err()
        );
    }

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
    fn a_pair_condition_is_no_computed_key_of_an_inner_join_only() {
        let keys = |sql: &str| sql_metrics(sql)["computed_join_keys"];
        // A condition of a pair in ON of an inner join is not a key.
        assert_eq!(keys(r#"SELECT "a"."x" FROM "t" AS "a" INNER JOIN "u" AS "b" ON ("a"."s" = "b"."s") AND ("a"."at" < "b"."at")"#), 0);
        // In a left join every conjunct is a key; a non-equality is computed.
        assert_eq!(keys(r#"SELECT "a"."x" FROM "t" AS "a" LEFT JOIN "u" AS "b" ON ("a"."s" = "b"."s") AND ("a"."at" < "b"."at")"#), 1);
        // A computed equality in an inner join is still a computed key.
        assert_eq!(keys(r#"SELECT "a"."x" FROM "t" AS "a" INNER JOIN "u" AS "b" ON ("a"."s" + 1 = "b"."s")"#), 1);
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
        let db = fixture_database();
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
    fn try_integer_cast_preserves_null_on_failure_without_weakening_checked_casts() {
        assert_eq!(
            run("SELECT TRY_CAST('' AS NUMBER(38,0)), TRY_CAST('bad' AS NUMBER(38,0)), TRY_CAST('-3' AS NUMBER(38,0))").unwrap(),
            vec![json!([null, null, -3])]
        );
        assert!(run("SELECT CAST('' AS NUMBER(38,0))").is_err());
    }

    #[test]
    fn materialization_bounds_plain_arithmetic_dags_without_a_formatter() {
        struct Inline;
        impl VisitorMut for Inline {
            type Break = ();
            fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
                if let Some(with) = &mut query.with {
                    for cte in &mut with.cte_tables {
                        cte.materialized = None;
                    }
                }
                ControlFlow::Continue(())
            }
        }
        let db = strict_connection();
        let mut materialized = Vec::new();
        let mut inlined = Vec::new();
        for depth in [4, 8, 12] {
            let mut sql = String::from("WITH v0(v) AS (VALUES (1),(2))");
            for level in 1..=depth {
                sql.push_str(&format!(
                    ",v{level} AS (SELECT v+v AS v FROM v{} )",
                    level - 1
                ));
            }
            sql.push_str(&format!(" SELECT v FROM v{depth}"));
            let translated = translate(&sql, &json!([]), &json!({}));
            let opcodes = |sql: &str| {
                db.prepare(&format!("EXPLAIN {sql}"))
                    .unwrap()
                    .query_map([], |_| Ok(()))
                    .unwrap()
                    .count()
            };
            materialized.push(opcodes(&translated));
            let mut ast =
                Parser::parse_sql(&sqlparser::dialect::PostgreSqlDialect {}, &translated).unwrap();
            let _ = VisitMut::visit(&mut ast, &mut Inline);
            inlined.push(opcodes(&ast[0].to_string()));
            assert_eq!(
                run(&sql).unwrap(),
                vec![json!([1 << depth]), json!([2 << depth])]
            );
        }
        eprintln!(
            "plain arithmetic DAG opcodes: materialized={materialized:?}, inline={inlined:?}"
        );
        assert_eq!(
            materialized[2] - materialized[1],
            materialized[1] - materialized[0]
        );
        assert!(inlined[2] - inlined[1] > materialized[2] - materialized[1]);
    }

    #[test]
    fn expression_subqueries_and_derived_tables_are_rejected() {
        for sql in [
            "SELECT (SELECT 1)",
            "SELECT 1 WHERE EXISTS (SELECT 1)",
            "SELECT 1 WHERE 1 IN (SELECT 1)",
            "SELECT CASE WHEN TRUE THEN (SELECT 1) END",
            "SELECT ARRAY(SELECT 1)",
            "SELECT d.n FROM (SELECT 1 AS n) AS d",
            "WITH source AS (SELECT 1 AS n) SELECT (SELECT MAX(number.s) AS value FROM (SELECT UPPER(TO_VARCHAR(argument.value)) AS s FROM (SELECT source.n AS value) AS argument) AS number) AS result FROM source",
        ] {
            assert!(std::panic::catch_unwind(|| validate_verified_query(sql)).is_err(), "{sql}");
        }
        validate_verified_query(
            "WITH source AS (SELECT 1 AS n) SELECT CASE WHEN n = 1 THEN n END FROM source",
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
            json!({"__snowflake_scalar":"TIMESTAMP_TZ","instant":"2026-02-28T23:30:00.000000000Z","text":"2026-02-28T23:30:00.000000000Z"})
        );
        assert_eq!(
            scalar(
                "CONVERT_TIMEZONE",
                &[json!("Europe/Moscow"), json!("2026-01-31T23:30:00Z")]
            )
            .unwrap(),
            json!({"__snowflake_scalar":"TIMESTAMP_TZ","instant":"2026-01-31T23:30:00.000000000Z","text":"2026-02-01T02:30:00.000000000+03:00"})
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
    #[test]
    fn read_predicates_require_a_predicate_at_the_physical_scan() {
        let check = |body: &str| {
            profile(&format!(
                "WITH input AS ({body}) SELECT p.id FROM input p WHERE p.passed"
            ))
            .occurrences("read_predicate:fixture.events:AT:>=")
        };
        let fields = "e.id AS id, e.AT >= TO_TIMESTAMP_TZ('2026-01-01T00:00:00Z') AS passed";
        assert_eq!(check(&format!("SELECT {fields} FROM fixture.events e")), 0);
        assert_eq!(check(&format!("SELECT {fields} FROM fixture.events e WHERE e.AT >= TO_TIMESTAMP_TZ('2026-01-01T00:00:00Z')")), 1);
        assert_eq!(
            check(&format!(
                "SELECT {fields} FROM fixture.events e LEFT JOIN fixture.other o ON e.id=o.id"
            )),
            0
        );
        assert_eq!(
            check(&format!("SELECT DISTINCT {fields} FROM fixture.events e")),
            0
        );
        assert_eq!(
            check(&format!("SELECT {fields} FROM fixture.events e LIMIT 1")),
            0
        );
        assert_eq!(check("SELECT e.id AS id, ROW_NUMBER() OVER (ORDER BY e.at) >= 1 AS passed FROM fixture.events e"), 0);
    }
}

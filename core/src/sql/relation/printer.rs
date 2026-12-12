//! The Snowflake printer for relational and scalar nodes.
use super::Binary;
use super::{
    share, Call, Clause, Expression, From, JoinClause, Literal, NativeOp, Node, Query, RelationRef,
    Result, Sql, SqlId, Unary, ValueOp,
};
use crate::interrupt::{check_plan_capacity, count_work_units, planning_charge, WorkKind};
use crate::model::PhysicalType as P;
use std::collections::HashMap;
use std::fmt;
use typeql_protocol::protocol::MAX_MESSAGE_BYTES;

pub fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
pub fn qualified(value: &str) -> String {
    value.split('.').map(quote).collect::<Vec<_>>().join(".")
}
/// Indents every line of `sql` that starts outside a quoted literal or
/// identifier; text inside `'...'` and `"..."` (newlines, tabs, `\r`) is kept
/// byte for byte.
pub(in crate::sql) fn indent(sql: &str) -> String {
    let sql = sql.strip_suffix('\n').unwrap_or(sql);
    let mut result = String::with_capacity(sql.len() + 2);
    let mut quote: Option<char> = None;
    let mut escaped = false;
    result.push_str("  ");
    for c in sql.chars() {
        match quote {
            Some('\'') if escaped => escaped = false,
            Some('\'') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == '\n' => {
                result.push_str("\n  ");
                continue;
            }
            None => {}
        }
        result.push(c);
    }
    result
}

fn implicit_alias(name: &str, value: &Sql) -> bool {
    matches!(value.0.as_ref(), Expression::Column(column)
        if !column.relation.is_empty() && column.name == name)
}

impl fmt::Display for Sql {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Charge node visits, including repeated expansion of a DAG during
        // printing. Byte count is deliberately not a unit of plan work.
        crate::interrupt::planning_charge(1).map_err(|_| fmt::Error)?;
        match self.0.as_ref() {
            Expression::FlattenValue => out.write_str("value"),
            Expression::Literal(value) => value.fmt(out),
            Expression::Parameter { name, .. } => write!(out, ":{name}"),
            Expression::Native(op, parts) => op.print(parts, out),
            // A column under its own name needs no alias.
            Expression::Alias { name, value }
                if implicit_alias(name, value) =>
            {
                value.fmt(out)
            }
            Expression::Alias { name, value } => write!(out, "{value} AS {}", quote(name)),
            Expression::AllColumns(relation) => write!(out, "{}.*", quote(relation)),
            Expression::GroupAggregate(value) => value.fmt(out),
            Expression::Value(operation, parts) => print_value(*operation, parts, out),
            // A bare name reads an earlier item of the same select list.
            Expression::Column(column) if column.relation.is_empty() => {
                write!(out, "{}", quote(&column.name))
            }
            Expression::Column(column) => {
                write!(out, "{}.{}", quote(&column.relation), quote(&column.name))
            }
            // Lookups are joined before printing.
            Expression::Found(..) => Err(fmt::Error),
        }
    }
}

fn print_value(operation: ValueOp, parts: &[Sql], out: &mut fmt::Formatter<'_>) -> fmt::Result {
    match operation {
        ValueOp::Null => out.write_str("NULL"),
        ValueOp::TypedNull(target) => write!(out, "CAST(NULL AS {})", target.name()),
        ValueOp::Scalar { .. } | ValueOp::WindowResult => fmt::Display::fmt(&parts[0], out),
        // Relational normalization eliminates logical value operations.
        _ => Err(fmt::Error),
    }
}

impl fmt::Display for RelationRef {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cte(name) => out.write_str(&quote(name)),
            Self::Table(name) => out.write_str(&qualified(name)),
            Self::Flatten(input) => write!(out, "TABLE(FLATTEN(INPUT => PARSE_JSON({input})))"),
        }
    }
}

impl fmt::Display for From {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.relation.fmt(out)?;
        // A CTE read under its own name needs no alias.
        match (&self.relation, &self.alias) {
            (RelationRef::Cte(name), Some(alias)) if name == alias => {}
            (_, Some(alias)) => write!(out, " AS {}", quote(alias))?,
            (_, None) => {}
        }
        Ok(())
    }
}

impl fmt::Display for JoinClause {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cross(target) | Self::Role(target) => write!(out, "CROSS JOIN {target}"),
            Self::Equal {
                target,
                keys,
                inner,
            } => {
                let alias = target
                    .alias
                    .as_ref()
                    .expect("equality join has a named target");
                let kind = if *inner { "INNER" } else { "LEFT" };
                write!(out, "{kind} JOIN {target} ON ")?;
                for (position, key) in keys.iter().enumerate() {
                    if position != 0 {
                        out.write_str(" AND ")?;
                    }
                    let operator = if key.null_safe {
                        "IS NOT DISTINCT FROM"
                    } else {
                        "="
                    };
                    write!(
                        out,
                        "{} {operator} {}.{}",
                        key.probe,
                        quote(alias),
                        quote(&key.column)
                    )?;
                }
                Ok(())
            }
            Self::On { target, condition } => {
                write!(out, "INNER JOIN {target} ON ")?;
                print_list(out, condition, " AND ")
            }
            Self::Temporal { .. } => Err(fmt::Error),
        }
    }
}

impl fmt::Display for Clause {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (label, parts, delimiter) = match self {
            Self::Where(parts) => ("WHERE ", parts, " AND "),
            Self::Group(parts) => ("GROUP BY ", parts, ", "),
            Self::Order(parts) => ("ORDER BY ", parts, ", "),
            Self::Limit(limit) => return write!(out, "LIMIT {limit}"),
            Self::GroupingSets { keys, sizes } => {
                out.write_str("GROUP BY GROUPING SETS (")?;
                let mut offset = 0;
                for (index, count) in sizes.iter().enumerate() {
                    if index != 0 {
                        out.write_str(", ")?;
                    }
                    out.write_str("(")?;
                    print_list(out, &keys[offset..offset + count], ", ")?;
                    out.write_str(")")?;
                    offset += count;
                }
                return out.write_str(")");
            }
        };
        out.write_str(label)?;
        print_list(out, parts, delimiter)
    }
}

impl fmt::Display for Query {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.as_ref() {
            Node::Select(select) => {
                out.write_str(if select.distinct {
                    "SELECT DISTINCT"
                } else {
                    "SELECT"
                })?;
                if select.inline {
                    out.write_str(" ")?;
                    print_list(out, &select.projection, ", ")?;
                } else {
                    out.write_str("\n  ")?;
                    print_list(out, &select.projection, ",\n  ")?;
                }
                if let Some(from) = &select.from {
                    write!(out, "\nFROM {from}")?;
                }
                for join in &select.joins {
                    write!(out, "\n{join}")?;
                }
                for clause in &select.clauses {
                    let inline = select.inline
                        && select.from.is_none()
                        && matches!(clause, Clause::Where(_));
                    write!(out, "{}{clause}", if inline { " " } else { "\n" })?;
                }
            }
            Node::Union { inputs, all } => {
                for (position, input) in inputs.iter().enumerate() {
                    if position != 0 {
                        out.write_str(if *all { "\nUNION ALL\n" } else { "\nUNION\n" })?;
                    }
                    input.fmt(out)?;
                }
            }
        }
        Ok(())
    }
}

fn output_limit() -> crate::CoreError {
    crate::CoreError::Limit(crate::interrupt::sql_output_limit_message())
}

fn render_query(query: &Query, remaining: usize) -> Result<String> {
    use std::fmt::Write;
    // fmt cannot return CoreError. Keep cancellation in the local sink;
    // output byte count does not consume translation work.
    struct Output {
        text: String,
        failure: Option<crate::CoreError>,
        remaining: usize,
    }
    impl Write for Output {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            if let Err(error) = crate::interrupt::planning_charge(0) {
                self.failure = Some(error);
                return Err(fmt::Error);
            }
            let Some(remaining) = self.remaining.checked_sub(text.len()) else {
                self.failure = Some(output_limit());
                return Err(fmt::Error);
            };
            self.remaining = remaining;
            self.text.push_str(text);
            Ok(())
        }
    }
    let mut output = Output { text: String::new(), failure: None, remaining };
    write!(&mut output, "{query}").map_err(|_| {
        output
            .failure
            .take()
            .or_else(|| crate::interrupt::planning_charge(1).err())
            .unwrap_or_else(|| {
                crate::CoreError::Internal(
                    "a non-scalar operation reached the Snowflake printer".into(),
                )
            })
    })?;
    Ok(output.text)
}

impl fmt::Display for Literal {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean(value) => out.write_str(if *value { "TRUE" } else { "FALSE" }),
            Self::Integer(value) => write!(out, "{value}"),
            Self::Decimal(bits) => {
                let text = f64::from_bits(*bits).to_string();
                if text.contains('.') {
                    out.write_str(&text)
                } else {
                    write!(out, "{text}.0")
                }
            }
            Self::Text(value) => {
                if value.contains('\0') {
                    out.write_str("(")?;
                    for (i, part) in value.split('\0').enumerate() {
                        if i > 0 {
                            out.write_str(" || CHAR(0) || ")?;
                        }
                        write!(out, "'{}'", part.replace('\\', "\\\\").replace('\'', "''"))?;
                    }
                    out.write_str(")")
                } else {
                    write!(out, "'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
                }
            }
        }
    }
}

impl NativeOp {
    pub(in crate::sql) fn print(self, args: &[Sql], out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let first = || &args[0];
        match self {
            Self::Call(function) => {
                write!(out, "{}(", function_name(function))?;
                print_list(out, args, ", ")?;
                if let Call::ToCharFixed(mask) = function {
                    write!(out, ", '{}'", mask.text())?;
                }
                out.write_str(")")
            }
            Self::Parenthesized => write!(out, "({})", first()),
            Self::DistinctCount => {
                out.write_str("COUNT(DISTINCT ")?;
                print_list(out, args, ", ")?;
                out.write_str(")")
            }
            Self::Unary { op, wrapped } => wrap(out, wrapped, |out| {
                let token = match op {
                    Unary::Negative => "-",
                    Unary::Not => "NOT",
                };
                write!(out, "{token} {}", first())
            }),
            Self::Binary { op: Binary::PromisedDivision, wrapped } => wrap(out, wrapped, |out| {
                write!(out, "{} / NULLIF({}, 0)", first(), args[1])
            }),
            Self::Binary { op, wrapped, .. } => wrap(out, wrapped, |out| {
                let token = match op {
                    Binary::Operator(op) => op.as_str(),
                    Binary::NonzeroDivision | Binary::PromisedDivision => "/",
                    Binary::NullSafe => "IS NOT DISTINCT FROM",
                };
                write!(out, "{} {token} {}", first(), args[1])
            }),
            Self::Predicates { and, wrapped } => wrap(out, wrapped, |out| {
                print_list(out, args, if and { " AND " } else { " OR " })
            }),
            Self::In { wrapped } => wrap(out, wrapped, |out| {
                write!(out, "{} IN (", first())?;
                print_list(out, &args[1..], ", ")?;
                out.write_str(")")
            }),
            Self::IsNull { negated, wrapped } => wrap(out, wrapped, |out| {
                write!(
                    out,
                    "{} IS {}NULL",
                    first(),
                    if negated { "NOT " } else { "" }
                )
            }),
            Self::Case { simple, fallback } => {
                out.write_str("CASE")?;
                if simple {
                    write!(out, " {}", first())?;
                }
                let end = args.len() - usize::from(fallback);
                for arm in args[usize::from(simple)..end].chunks_exact(2) {
                    write!(out, " WHEN {} THEN {}", arm[0], arm[1])?;
                }
                if fallback {
                    write!(out, " ELSE {}", args[end])?;
                }
                out.write_str(" END")
            }
            Self::Coalesce => {
                out.write_str("COALESCE(")?;
                print_list(out, args, ", ")?;
                out.write_str(")")
            }
            Self::Window {
                name,
                arguments,
                partition,
                running,
            } => {
                let (args, clauses) = args.split_at(arguments);
                if let Some(name) = name {
                    write!(out, "{}(", name.sql())?;
                    print_list(out, args, ", ")?;
                    out.write_str(")")?;
                } else {
                    write!(out, "{}", args[0])?;
                }
                out.write_str(" OVER (")?;
                let (partition, order) = clauses.split_at(partition);
                if !partition.is_empty() {
                    out.write_str("PARTITION BY ")?;
                    print_list(out, partition, ", ")?;
                    if !order.is_empty() {
                        out.write_str(" ")?;
                    }
                }
                if !order.is_empty() {
                    out.write_str("ORDER BY ")?;
                    print_list(out, order, ", ")?;
                }
                if running {
                    out.write_str(" RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW")?;
                }
                out.write_str(")")
            }
            Self::Order {
                ascending,
                nulls_last,
            } => write!(
                out,
                "{} {}{}",
                first(),
                if ascending { "ASC" } else { "DESC" },
                if nulls_last { " NULLS LAST" } else { "" }
            ),
            Self::Cast(cast) => print_cast(cast, args, out),
        }
    }
}

pub(in crate::sql) fn print_list(
    out: &mut fmt::Formatter<'_>,
    parts: &[Sql],
    delimiter: &'static str,
) -> fmt::Result {
    for (index, part) in parts.iter().enumerate() {
        if index != 0 {
            out.write_str(delimiter)?;
        }
        write!(out, "{part}")?;
    }
    Ok(())
}

fn wrap(
    out: &mut fmt::Formatter<'_>,
    wrapped: bool,
    body: impl FnOnce(&mut fmt::Formatter<'_>) -> fmt::Result,
) -> fmt::Result {
    if wrapped {
        out.write_str("(")?;
    }
    body(out)?;
    if wrapped {
        out.write_str(")")?;
    }
    Ok(())
}

fn print_cast(
    cast: super::super::scalar::Cast,
    parts: &[Sql],
    out: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    use super::super::scalar::CastFlavor;
    let call = match cast.flavor() {
        CastFlavor::Standard => None,
        CastFlavor::Decimal if cast.total() => Some("TRY_TO_DECFLOAT"),
        CastFlavor::Decimal => Some("TO_DECFLOAT"),
        CastFlavor::Double => Some("TO_DOUBLE"),
        CastFlavor::Date if cast.total() => Some("TRY_TO_DATE"),
        CastFlavor::Date => Some("TO_DATE"),
        CastFlavor::Time if cast.total() => Some("TRY_TO_TIME"),
        CastFlavor::Time => Some("TO_TIME"),
        CastFlavor::Timestamp if cast.total() => Some("TRY_TO_TIMESTAMP_TZ"),
        CastFlavor::Timestamp => Some("TO_TIMESTAMP_TZ"),
        CastFlavor::Text => Some("TO_VARCHAR"),
        CastFlavor::Variant => Some("TO_VARIANT"),
    };
    if let Some(call) = call {
        write!(out, "{call}(")?;
        print_list(out, parts, ", ")?;
        return out.write_str(")");
    }
    let value = &parts[0];
    let name = cast.target().name();
    match (cast.source(), cast.target(), cast.mode()) {
        (P::Variant, P::Text, _) => write!(out, "TO_VARCHAR({value})"),
        (P::Date, P::Timestamp, _) => {
            write!(
                out,
                "TO_TIMESTAMP_TZ(TO_CHAR({value}, 'YYYY-MM-DD') || 'T00:00:00+00:00')"
            )
        }
        (P::Timestamp, P::Text, _) => {
            write!(
                out,
                r#"TO_CHAR(CONVERT_TIMEZONE('UTC', {value}), 'YYYY-MM-DD"T"HH24:MI:SS.FF9"Z"')"#
            )
        }
        (P::Date, P::Text, _) => write!(out, "TO_CHAR({value}, 'YYYY-MM-DD')"),
        (P::Text, P::Decimal, _) if cast.total() => write!(out, "TRY_TO_DECFLOAT({value})"),
        (_, P::Decimal, _) if cast.total() => {
            write!(out, "TRY_TO_DECFLOAT(TO_VARCHAR({value}))")
        }
        (_, P::Variant, _) => write!(out, "TO_VARIANT({value})"),
        (P::Text, _, _) if cast.total() => write!(out, "TRY_CAST({value} AS {name})"),
        (_, _, _) if cast.total() => write!(out, "TRY_CAST(TO_VARCHAR({value}) AS {name})"),
        _ => write!(out, "CAST({value} AS {name})"),
    }
}

#[cfg(test)]
pub(super) fn print_query(reversed_ctes: &[(String, Query)], query: &Query) -> Result<String> {
    let summary = preflight(reversed_ctes, query)?;
    print_validated(reversed_ctes, query, &summary)
}

pub(super) struct Summary {
    size: Expanded,
    pub(super) weight: usize,
}

/// Charge the unique DAG traversal once at finalization. Each print still
/// checks the expansion against its own budget and charges actual visits.
pub(super) fn preflight(reversed_ctes: &[(String, Query)], query: &Query) -> Result<Summary> {
    let mut walk = Walk::default();
    let mut size = Expanded::default();
    for query in reversed_ctes.iter().map(|(_, query)| query).chain(std::iter::once(query)) {
        size = size.add(expanded_query(query, &mut walk)?);
        size.check()?;
    }
    Ok(Summary { size, weight: walk.weight })
}

pub(super) fn print_validated(
    reversed_ctes: &[(String, Query)],
    query: &Query,
    summary: &Summary,
) -> Result<String> {
    let size = summary.size;
    size.check()?;
    let mut sql = String::new();
    let _phase = crate::interrupt::Phase::Printing.enter();
    if !reversed_ctes.is_empty() {
        sql.push_str("WITH\n");
        for (index, (name, input)) in reversed_ctes.iter().rev().enumerate() {
            if index > 0 {
                sql.push_str(",\n\n");
            }
            let prefix = format!("{} AS (\n", quote(name));
            let remaining = MAX_MESSAGE_BYTES.checked_sub(sql.len() + prefix.len() + 2)
                .ok_or_else(output_limit)?;
            let body = indent(&render_query(input, remaining)?);
            if body.len() > remaining {
                return Err(output_limit());
            }
            sql.push_str(&prefix);
            sql.push_str(&body);
            sql.push_str("\n)");
        }
        sql.push_str("\n\n");
    }
    let remaining = MAX_MESSAGE_BYTES.checked_sub(sql.len()).ok_or_else(output_limit)?;
    sql.push_str(&render_query(query, remaining)?);
    count_work_units(WorkKind::SqlPrintedNodes, size.nodes as u64);
    Ok(sql)
}

#[derive(Clone, Copy, Default)]
struct Expanded {
    nodes: usize,
    minimum_bytes: usize,
}

impl Expanded {
    fn add(self, other: Self) -> Self {
        Self {
            nodes: self.nodes.saturating_add(other.nodes),
            minimum_bytes: self.minimum_bytes.saturating_add(other.minimum_bytes),
        }
    }

    fn check(self) -> Result<()> {
        check_plan_capacity(self.nodes)?;
        if self.minimum_bytes > MAX_MESSAGE_BYTES {
            return Err(output_limit());
        }
        Ok(())
    }
}

#[derive(Default)]
struct Walk {
    nodes: HashMap<SqlId, Expanded>,
    queries: HashMap<usize, Expanded>,
    weight: usize,
}

/// Count repeated visits using the interned DAG, in the same units as the
/// printer's work budget. No expanded expression or text is built here.
fn expanded_query(query: &Query, walk: &mut Walk) -> Result<Expanded> {
    fn expanded(value: &Sql, walk: &mut Walk) -> Result<Expanded> {
        if let Some(&size) = walk.nodes.get(&value.1) {
            return Ok(size);
        }
        planning_charge(1)?;
        walk.weight = walk.weight.saturating_add(super::weight::scalar(value));
        // Quoting can add bytes, and render_query checks the exact length.
        let minimum_bytes = match value.0.as_ref() {
            Expression::GroupAggregate(_) | Expression::Value(ValueOp::Scalar { .. } | ValueOp::WindowResult, _) => 0,
            Expression::Column(column) if column.relation.is_empty() => column.name.len() + 2,
            Expression::Column(column) => column.relation.len() + column.name.len() + 5,
            Expression::Alias { name, value } if implicit_alias(name, value) => 0,
            Expression::Alias { name, .. } => name.len() + 6,
            Expression::Literal(Literal::Text(value)) => value.len() + 2,
            Expression::Native(NativeOp::Case { simple, fallback }, parts) => {
                let arms = (parts.len() - usize::from(*simple) - usize::from(*fallback)) / 2;
                "CASE END".len() + arms * " WHEN  THEN ".len()
            }
            Expression::Native(NativeOp::Predicates { .. }, parts) if parts.len() <= 1 => 0,
            _ => 1,
        };
        let mut size = Expanded { nodes: 1, minimum_bytes };
        for input in share::inputs(value) {
            size = size.add(expanded(input, walk)?);
        }
        size.check()?;
        walk.nodes.insert(value.1, size);
        Ok(size)
    }

    if let Some(&size) = walk.queries.get(&query.1) {
        return Ok(size);
    }
    planning_charge(1)?;
    let mut size = Expanded::default();
    walk.weight = walk.weight.saturating_add(super::weight::query(query));
    match query.0.as_ref() {
        Node::Select(select) => {
            for value in select.expressions() {
                size = size.add(expanded(value, walk)?);
            }
            for source in select.from.iter().chain(select.joins.iter().map(JoinClause::target)) {
                if let RelationRef::Flatten(value) = &source.relation {
                    size = size.add(expanded(value, walk)?);
                }
            }
        }
        Node::Union { inputs, .. } => {
            for input in inputs {
                size = size.add(expanded_query(input, walk)?);
            }
        }
    }
    walk.queries.insert(query.1, size);
    Ok(size)
}

fn function_name(function: Call) -> &'static str {
    match function {
        Call::Abs => "ABS",
        Call::ArraySize => "ARRAY_SIZE",
        Call::Avg => "AVG",
        Call::Ceil => "CEIL",
        Call::Contains => "CONTAINS",
        Call::ConvertTimezone => "CONVERT_TIMEZONE",
        Call::Count => "COUNT",
        Call::DateAdd => "DATEADD",
        Call::DateDiff => "DATEDIFF",
        Call::DateTrunc => "DATE_TRUNC",
        Call::DayOfWeekIso => "DAYOFWEEKISO",
        Call::Floor => "FLOOR",
        Call::Get => "GET",
        Call::Grouping => "GROUPING",
        Call::Hour => "HOUR",
        Call::Year => "YEAR",
        Call::IsArray => "IS_ARRAY",
        Call::Length => "LENGTH",
        Call::Lower => "LOWER",
        Call::Max => "MAX",
        Call::Mod => "MOD",
        Call::Min => "MIN",
        Call::NullIf => "NULLIF",
        Call::RegexpLike => "REGEXP_LIKE",
        Call::ToJson => "TO_JSON",
        Call::Round => "ROUND",
        Call::SplitPart => "SPLIT_PART",
        Call::Substr => "SUBSTR",
        Call::Substring => "SUBSTRING",
        Call::Sum => "SUM",
        Call::ToCharFixed(_) => "TO_CHAR",
        Call::Trim => "TRIM",
        Call::Typeof => "TYPEOF",
        Call::Upper => "UPPER",
    }
}

#[test]
fn preflight_counts_on_predicates_and_only_printed_names() {
    use super::{Operator, Select};
    let mut left = Sql::column("a", "payload", P::Int, false);
    let mut select = Select::new(vec![
        left.clone().aliased("payload"),
        Sql::column("", "previous", P::Int, false),
    ]);
    let query = select.clone().query();
    let size = expanded_query(&query, &mut Walk::default()).unwrap();
    assert_eq!(size.minimum_bytes, r#""a"."payload""previous""#.len());
    for _ in 0..40 {
        left = Sql::binary(Operator::Add, left.clone(), left, false);
    }
    let right = Sql::column("b", "key", P::Int, false);
    select.from = Some(From::aliased(RelationRef::Table("a".into()), "a"));
    select.joins.push(JoinClause::On {
        target: From::aliased(RelationRef::Table("b".into()), "b"),
        condition: vec![Sql::binary(Operator::Equal, left, right, false)],
    });
    let result = expanded_query(&select.query(), &mut Walk::default());
    assert!(matches!(result, Err(crate::CoreError::Limit(_))));
}

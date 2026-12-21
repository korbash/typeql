//! Dialect-aware printing for relational and scalar nodes.
use super::{
    share, Call, Clause, Expression, From, JoinClause, Literal, NativeOp, Node, Query, RelationRef,
    Result, Sql, SqlId, Unary, ValueOp,
};
use super::{Binary, Dialect};
use crate::interrupt::{count_work_units, planning_charge, WorkKind};
use crate::model::PhysicalType as P;
use crate::sql::RelationRead;
use std::collections::HashMap;
use std::fmt::{self, Write};
use typeql_protocol::protocol::MAX_MESSAGE_BYTES;

#[path = "printer/document.rs"]
mod document;
#[path = "printer/sqlite_time.rs"]
mod sqlite_time;

pub fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
pub fn qualified(value: &str) -> String {
    value.split('.').map(quote).collect::<Vec<_>>().join(".")
}
/// Indents every line of `sql` that starts outside a quoted literal or
/// identifier; text inside `'...'` and `"..."` (newlines, tabs, `\r`) is kept
/// byte for byte.
#[cfg(test)]
pub(in crate::sql) fn indent(sql: &str) -> String {
    indent_for(sql, Dialect::Snowflake, &mut [], 0)
}

fn indent_for(sql: &str, dialect: Dialect, reads: &mut [RelationRead], base: usize) -> String {
    let sql = sql.strip_suffix('\n').unwrap_or(sql);
    let mut result = String::with_capacity(sql.len() + 2);
    let mut quote: Option<char> = None;
    let mut escaped = false;
    result.push_str("  ");
    let mut reads = reads.iter_mut().peekable();
    for (offset, c) in sql.char_indices() {
        // Relation names are single quoted operands. Indentation is
        // inserted only outside them, including for multiline literals.
        if reads.peek().is_some_and(|r| r.start == offset) {
            let read = reads.next().unwrap();
            let shift = base + result.len() - offset;
            read.start += shift;
            read.end += shift;
        }
        match quote {
            Some('\'') if escaped => escaped = false,
            Some('\'') if dialect == Dialect::Snowflake && c == '\\' => escaped = true,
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

/// Formatting borrows the target explicitly, including recursive calls. A
/// compiled plan can be printed after leaving the compiler's interner.
trait Render {
    fn render(&self, d: Dialect, out: &mut fmt::Formatter<'_>) -> fmt::Result;
}

struct InDialect<'a, T>(Dialect, &'a T);

impl<T: Render> fmt::Display for InDialect<'_, T> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.1.render(self.0, out)
    }
}

trait ShowDialect {
    fn show<T: Render>(self, value: &T) -> InDialect<'_, T>;
}

impl ShowDialect for Dialect {
    fn show<T: Render>(self, value: &T) -> InDialect<'_, T> {
        InDialect(self, value)
    }
}

impl fmt::Display for Sql {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.render(Dialect::Snowflake, out)
    }
}

impl Render for Sql {
    fn render(&self, d: Dialect, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Charge node visits, including repeated expansion of a DAG during
        // printing. Byte count is deliberately not a unit of plan work.
        crate::interrupt::planning_charge(1).map_err(|_| fmt::Error)?;
        match self.0.as_ref() {
            Expression::FlattenValue => out.write_str("value"),
            Expression::Literal(value) => value.render(d, out),
            Expression::Parameter { name, .. } => write!(out, ":{name}"),
            Expression::Native(op, parts) => op.print(d, parts, out),
            // A column under its own name needs no alias.
            Expression::Alias { name, value } if implicit_alias(name, value) => {
                value.render(d, out)
            }
            Expression::Alias { name, value } => {
                write!(out, "{} AS {}", d.show(value), quote(name))
            }
            Expression::AllColumns(relation) => write!(out, "{}.*", quote(relation)),
            Expression::GroupAggregate(value) => value.render(d, out),
            Expression::Value(operation, parts) => print_value(d, *operation, parts, out),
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

fn print_value(
    d: Dialect,
    operation: ValueOp,
    parts: &[Sql],
    out: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    match operation {
        ValueOp::Null => out.write_str("NULL"),
        ValueOp::TypedNull(target) if d == Dialect::Sqlite => match target {
            P::Int | P::Bool => out.write_str("CAST(NULL AS INTEGER)"),
            P::Decimal | P::Double => out.write_str("CAST(NULL AS REAL)"),
            P::Text | P::Date | P::Time | P::Timestamp => out.write_str("CAST(NULL AS TEXT)"),
            P::Variant => out.write_str("NULL"),
        },
        ValueOp::TypedNull(target) => write!(out, "CAST(NULL AS {})", target.name()),
        ValueOp::Scalar { .. } | ValueOp::WindowResult => parts[0].render(d, out),
        // Relational normalization eliminates logical value operations.
        _ => Err(fmt::Error),
    }
}

impl Render for RelationRef {
    fn render(&self, d: Dialect, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cte(name) => out.write_str(&quote(name)),
            Self::Table(name) => out.write_str(&qualified(name)),
            Self::Batches(owner) => out.write_str(&qualified(&format!(
                "{owner}{}",
                typeql_protocol::refresh::BATCHES_SUFFIX
            ))),
            Self::Flatten(input) => write!(
                out,
                "TABLE(FLATTEN(INPUT => PARSE_JSON({})))",
                d.show(input)
            ),
        }
    }
}

// The relation is emitted separately so that the printer can record
// its exact position for the final binding step.
struct Constraint<'a>(&'a JoinClause);

impl Render for Constraint<'_> {
    fn render(&self, d: Dialect, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            JoinClause::Cross(_) | JoinClause::Role(_) => Ok(()),
            JoinClause::Equal { target, keys, .. } => {
                let alias = target
                    .alias
                    .as_ref()
                    .expect("equality join has a named target");
                out.write_str(" ON ")?;
                print_predicates(out, keys, true, &|out, key| {
                    let operator = if key.null_safe {
                        "IS NOT DISTINCT FROM"
                    } else {
                        "="
                    };
                    write!(
                        out,
                        "{} {operator} {}.{}",
                        d.show(&key.probe),
                        quote(alias),
                        quote(&key.column)
                    )
                })
            }
            JoinClause::On { condition, .. } => {
                out.write_str(" ON ")?;
                print_predicates(out, condition, true, &|out, part| part.render(d, out))
            }
            JoinClause::Temporal { .. } => Err(fmt::Error),
        }
    }
}

impl Render for Clause {
    fn render(&self, d: Dialect, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Where(parts) => {
                out.write_str("WHERE ")?;
                print_predicates(out, parts, true, &|out, part| part.render(d, out))
            }
            Self::Group(keys) => {
                out.write_str("GROUP BY ")?;
                print_group_keys(d, out, keys)
            }
            Self::Order(parts) => {
                out.write_str("ORDER BY ")?;
                print_list(d, out, parts, ", ")
            }
            Self::Limit(limit) => write!(out, "LIMIT {limit}"),
            Self::GroupingSets { keys, sizes } => {
                out.write_str("GROUP BY GROUPING SETS (")?;
                let mut offset = 0;
                for (index, count) in sizes.iter().enumerate() {
                    if index != 0 {
                        out.write_str(", ")?;
                    }
                    out.write_str("(")?;
                    print_group_keys(d, out, &keys[offset..offset + count])?;
                    out.write_str(")")?;
                    offset += count;
                }
                out.write_str(")")
            }
        }
    }
}

/// A folded key still forms a group only on nonempty input. Keep it as
/// an expression: a bare integer (including SQLite's 0/1 for booleans)
/// denotes a select-list position, even through parentheses or a sign.
fn print_group_keys(d: Dialect, out: &mut fmt::Formatter<'_>, keys: &[Sql]) -> fmt::Result {
    for (index, key) in keys.iter().enumerate() {
        if index != 0 {
            out.write_str(", ")?;
        }
        let mut atom = key;
        while let Expression::Value(ValueOp::Scalar { .. } | ValueOp::WindowResult, parts)
        | Expression::Native(
            NativeOp::Parenthesized
            | NativeOp::Unary {
                op: Unary::Negative,
                ..
            },
            parts,
        ) = atom.0.as_ref()
        {
            atom = &parts[0];
        }
        match (d, atom.constant()) {
            (Dialect::Sqlite, Some(Literal::Integer(_) | Literal::Boolean(_))) => {
                write!(out, "CAST({} AS INTEGER)", d.show(key))?;
            }
            (Dialect::Snowflake, Some(Literal::Integer(_))) => {
                write!(out, "CAST({} AS {})", d.show(key), P::Int.name())?;
            }
            _ => key.render(d, out)?,
        }
    }
    Ok(())
}

struct Output<'a> {
    text: String,
    failure: Option<crate::CoreError>,
    remaining: usize,
    reads: Option<&'a mut Vec<RelationRead>>,
}

impl Output<'_> {
    fn source(
        &mut self,
        d: Dialect,
        from: &From,
        columns: &mut Option<super::InputColumns<'_>>,
    ) -> fmt::Result {
        let start = self.text.len();
        write!(self, "{}", d.show(&from.relation))?;
        let alias = from.alias.as_deref();
        match &from.relation {
            RelationRef::Table(scan) | RelationRef::Batches(scan) => {
                if let (Some(reads), Some((used, whole))) = (&mut self.reads, columns) {
                    let name = alias.unwrap_or_else(|| scan.rsplit('.').next().unwrap());
                    let all = whole.contains(name) || whole.contains("") || used.contains_key("");
                    reads.push(RelationRead {
                        scan: scan.clone(),
                        batches: matches!(from.relation, RelationRef::Batches(_)),
                        columns: (!all)
                            .then(|| used.remove(name).unwrap_or_default().into_iter().collect()),
                        start,
                        end: self.text.len(),
                    });
                }
            }
            RelationRef::Cte(name) if alias == Some(name.as_str()) => return Ok(()),
            _ => {}
        }
        if let Some(alias) = alias {
            write!(self, " AS {}", quote(alias))?;
        }
        Ok(())
    }
}

impl Query {
    fn render(&self, d: Dialect, out: &mut Output<'_>) -> fmt::Result {
        match self.0.as_ref() {
            Node::Select(select) => {
                out.write_str(if select.distinct {
                    "SELECT DISTINCT"
                } else {
                    "SELECT"
                })?;
                let line = if select.inline { " " } else { "\n  " };
                out.write_str(line)?;
                for (i, value) in select.projection.iter().enumerate() {
                    if i != 0 {
                        write!(out, ",{line}")?;
                    }
                    write!(out, "{}", d.show(value))?;
                }
                let mut columns = out.reads.is_some().then(|| select.input_columns());
                if let Some(from) = &select.from {
                    out.write_str("\nFROM ")?;
                    out.source(d, from, &mut columns)?;
                }
                for join in &select.joins {
                    out.write_str(match join {
                        JoinClause::Cross(_) | JoinClause::Role(_) => "\nCROSS JOIN ",
                        JoinClause::Equal { inner: false, .. } => "\nLEFT JOIN ",
                        JoinClause::Equal { .. } | JoinClause::On { .. } => "\nINNER JOIN ",
                        JoinClause::Temporal { .. } => return Err(fmt::Error),
                    })?;
                    out.source(d, join.target(), &mut columns)?;
                    write!(out, "{}", d.show(&Constraint(join)))?;
                }
                for clause in &select.clauses {
                    let inline = select.inline
                        && select.from.is_none()
                        && matches!(clause, Clause::Where(_));
                    write!(out, "{}{}", if inline { " " } else { "\n" }, d.show(clause))?;
                }
            }
            Node::Union { inputs, all } => {
                for (position, input) in inputs.iter().enumerate() {
                    if position != 0 {
                        out.write_str(if *all { "\nUNION ALL\n" } else { "\nUNION\n" })?;
                    }
                    input.render(d, out)?;
                }
            }
        }
        Ok(())
    }
}

fn output_limit() -> crate::CoreError {
    crate::CoreError::Limit(crate::interrupt::sql_output_limit_message())
}

impl Write for Output<'_> {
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

fn render_query(
    d: Dialect,
    query: &Query,
    remaining: usize,
    reads: Option<&mut Vec<RelationRead>>,
) -> Result<String> {
    // fmt cannot return CoreError. Keep cancellation in the local sink.
    let mut output = Output {
        text: String::new(),
        failure: None,
        remaining,
        reads,
    };
    query.render(d, &mut output).map_err(|_| {
        output
            .failure
            .take()
            .or_else(|| crate::interrupt::planning_charge(1).err())
            .unwrap_or_else(|| {
                crate::CoreError::Internal("a non-scalar operation reached the SQL printer".into())
            })
    })?;
    Ok(output.text)
}

impl Render for Literal {
    fn render(&self, d: Dialect, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean(value) if d == Dialect::Sqlite => {
                out.write_str(if *value { "1" } else { "0" })
            }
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
                let escaped = |s: &str| {
                    let s = s.replace('\'', "''");
                    match d {
                        Dialect::Snowflake => s.replace('\\', "\\\\"),
                        Dialect::Sqlite => s,
                    }
                };
                if value.contains('\0') {
                    out.write_str("(")?;
                    for (i, part) in value.split('\0').enumerate() {
                        if i > 0 {
                            out.write_str(" || CHAR(0) || ")?;
                        }
                        write!(out, "'{}'", escaped(part))?;
                    }
                    out.write_str(")")
                } else {
                    write!(out, "'{}'", escaped(value))
                }
            }
        }
    }
}

impl NativeOp {
    fn print(self, d: Dialect, args: &[Sql], out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if d == Dialect::Sqlite {
            if let Some(time) = sqlite_time::operation(self, args) {
                return time.print(out);
            }
        }
        let first = || d.show(&args[0]);
        match self {
            Self::Call(Call::Document(op)) => document::print(op, d, args, out),
            Self::Call(Call::JsonQuote) => match d {
                Dialect::Snowflake => write!(out, "TO_JSON(TO_VARIANT({}))", first()),
                // Concatenation drops SQLite's JSON subtype. A string that
                // looks like a document is still text. Restore SQL NULL
                // before JsonScalar decides where JSON null is required.
                Dialect::Sqlite => write!(out, "NULLIF(JSON_QUOTE({} || ''), 'null')", first()),
            },
            Self::Call(Call::Contains) if d == Dialect::Sqlite => {
                write!(out, "(INSTR({}, {}) > 0)", first(), d.show(&args[1]))
            }
            Self::Call(Call::IsInteger) => {
                let value = first();
                if d == Dialect::Snowflake {
                    return write!(out, "({value} = FLOOR({value}))");
                }
                // SQLite's optional math extension is unnecessary. INTEGER
                // already represents every i64 exactly. Outside that range
                // every finite binary64 is integral, but a cast would clamp
                // it. Infinity minus itself gives SQL NULL.
                write!(
                    out,
                    "CASE TYPEOF({value}) WHEN 'integer' THEN 1 WHEN 'real' THEN \
                     CASE WHEN ({value}) BETWEEN {} AND {} THEN ({value}) = CAST({value} AS INTEGER) \
                     ELSE (({value}) - ({value})) IS 0 END WHEN 'null' THEN NULL ELSE 0 END",
                    i64::MIN,
                    i64::MAX,
                )
            }
            Self::OrderedAggregate(function) => {
                write!(out, "{}({}", function_name(function), first())?;
                if d == Dialect::Sqlite {
                    out.write_str(" ORDER BY ")?;
                    print_list(d, out, &args[1..], ", ")?;
                }
                out.write_str(")")
            }
            Self::Call(function) => {
                write!(out, "{}(", function_name(function))?;
                if function == Call::Grouping {
                    print_group_keys(d, out, args)?;
                } else {
                    print_list(d, out, args, ", ")?;
                }
                if let Call::ToCharFixed(mask) = function {
                    write!(out, ", '{}'", mask.text())?;
                }
                out.write_str(")")
            }
            Self::Parenthesized => write!(out, "({})", first()),
            Self::DistinctCount => {
                out.write_str("COUNT(DISTINCT ")?;
                print_list(d, out, args, ", ")?;
                out.write_str(")")
            }
            Self::Unary { op, wrapped } => wrap(out, wrapped, |out| {
                let token = match op {
                    Unary::Negative => "-",
                    Unary::Not => "NOT",
                };
                write!(out, "{token} {}", first())
            }),
            Self::Binary {
                op:
                    Binary::NonzeroDivision
                    | Binary::PromisedDivision
                    | Binary::Operator(super::Operator::Divide),
                wrapped,
            } if d == Dialect::Sqlite => wrap(out, wrapped, |out| {
                // SQLite divides two INTEGERs with truncation. Its division
                // already returns NULL for a zero divisor.
                write!(out, "CAST({} AS REAL) / {}", first(), d.show(&args[1]))
            }),
            Self::Binary {
                op: Binary::PromisedDivision,
                wrapped,
            } => wrap(out, wrapped, |out| {
                write!(out, "{} / NULLIF({}, 0)", first(), d.show(&args[1]))
            }),
            Self::Binary { op, wrapped, .. } => wrap(out, wrapped, |out| {
                let token = match op {
                    Binary::Operator(op) => op.as_str(),
                    Binary::NonzeroDivision | Binary::PromisedDivision => "/",
                    Binary::NullSafe | Binary::SameObservation => "IS NOT DISTINCT FROM",
                };
                write!(out, "{} {token} {}", first(), d.show(&args[1]))?;
                // SQLite gives 1 and 1.0 different native to_string results.
                // Compare both the exact value and the observable numeric class.
                // Casting either operand to REAL would lose wide integers.
                if op == Binary::SameObservation
                    && d == Dialect::Sqlite
                    && args[0].physical().has_numeric_classes()
                {
                    write!(
                        out,
                        " AND TYPEOF({}) = TYPEOF({})",
                        first(),
                        d.show(&args[1])
                    )?;
                }
                Ok(())
            }),
            Self::Predicates { and, wrapped } => wrap(out, wrapped, |out| {
                print_predicates(out, args, and, &|out, part| part.render(d, out))
            }),
            Self::In { wrapped } => wrap(out, wrapped, |out| {
                write!(out, "{} IN (", first())?;
                print_list(d, out, &args[1..], ", ")?;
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
                    write!(out, " WHEN {} THEN {}", d.show(&arm[0]), d.show(&arm[1]))?;
                }
                if fallback {
                    write!(out, " ELSE {}", d.show(&args[end]))?;
                }
                out.write_str(" END")
            }
            Self::Coalesce => {
                out.write_str("COALESCE(")?;
                print_list(d, out, args, ", ")?;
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
                    print_list(d, out, args, ", ")?;
                    out.write_str(")")?;
                } else {
                    write!(out, "{}", d.show(&args[0]))?;
                }
                out.write_str(" OVER (")?;
                let (partition, order) = clauses.split_at(partition);
                if !partition.is_empty() {
                    out.write_str("PARTITION BY ")?;
                    print_list(d, out, partition, ", ")?;
                    if !order.is_empty() {
                        out.write_str(" ")?;
                    }
                }
                if !order.is_empty() {
                    out.write_str("ORDER BY ")?;
                    print_list(d, out, order, ", ")?;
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
            Self::Cast(cast) => print_cast(d, cast, args, out),
        }
    }
}

/// SQL parsers associate a flat AND or OR chain to the left. Keep short
/// lists readable and bound the depth of long ones without reordering terms.
fn print_predicates<T>(
    out: &mut fmt::Formatter<'_>,
    parts: &[T],
    and: bool,
    render: &impl Fn(&mut fmt::Formatter<'_>, &T) -> fmt::Result,
) -> fmt::Result {
    const FLAT_TERMS: usize = 16;
    let separator = if and { " AND " } else { " OR " };
    if parts.len() > FLAT_TERMS {
        let (left, right) = parts.split_at(parts.len() / 2);
        wrap(out, true, |out| print_predicates(out, left, and, render))?;
        out.write_str(separator)?;
        return wrap(out, true, |out| print_predicates(out, right, and, render));
    }
    for (index, part) in parts.iter().enumerate() {
        if index != 0 {
            out.write_str(separator)?;
        }
        render(out, part)?;
    }
    Ok(())
}

fn print_list(
    d: Dialect,
    out: &mut fmt::Formatter<'_>,
    parts: &[Sql],
    delimiter: &'static str,
) -> fmt::Result {
    for (index, part) in parts.iter().enumerate() {
        if index != 0 {
            out.write_str(delimiter)?;
        }
        part.render(d, out)?;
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
    d: Dialect,
    cast: super::super::scalar::Cast,
    parts: &[Sql],
    out: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    use super::super::scalar::CastFlavor;
    if d == Dialect::Sqlite {
        let target = sqlite_cast(cast, parts).ok_or(fmt::Error)?;
        return write!(out, "CAST({} AS {target})", d.show(&parts[0]));
    }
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
        print_list(d, out, parts, ", ")?;
        return out.write_str(")");
    }
    let value = d.show(&parts[0]);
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
    let summary = preflight(reversed_ctes, query, Dialect::Snowflake)?;
    print_validated(reversed_ctes, query, &summary, None)
}

pub(super) struct Summary {
    pub(super) dialect: Dialect,
    size: Expanded,
    pub(super) weight: usize,
}

/// Charge the unique DAG traversal once at finalization. Each print still
/// checks the byte limit and counts actual visits.
pub(super) fn preflight(
    reversed_ctes: &[(String, Query)],
    query: &Query,
    dialect: Dialect,
) -> Result<Summary> {
    let mut walk = Walk {
        dialect,
        ..Walk::default()
    };
    let mut size = Expanded::default();
    for query in reversed_ctes
        .iter()
        .map(|(_, query)| query)
        .chain(std::iter::once(query))
    {
        size = size.add(expanded_query(query, &mut walk)?);
        size.check()?;
    }
    Ok(Summary {
        dialect,
        size,
        weight: walk.weight,
    })
}

pub(super) fn print_validated(
    reversed_ctes: &[(String, Query)],
    query: &Query,
    summary: &Summary,
    mut reads: Option<&mut Vec<RelationRead>>,
) -> Result<String> {
    let d = summary.dialect;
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
            let materialized = if d == Dialect::Sqlite {
                " MATERIALIZED"
            } else {
                ""
            };
            let prefix = format!("{} AS{materialized} (\n", quote(name));
            let remaining = MAX_MESSAGE_BYTES
                .checked_sub(sql.len() + prefix.len() + 2)
                .ok_or_else(output_limit)?;
            let first = reads.as_ref().map_or(0, |v| v.len());
            let body = render_query(d, input, remaining, reads.as_deref_mut())?;
            let operands = reads
                .as_deref_mut()
                .map_or(&mut [][..], |v| &mut v[first..]);
            let body = indent_for(&body, d, operands, sql.len() + prefix.len());
            if body.len() > remaining {
                return Err(output_limit());
            }
            sql.push_str(&prefix);
            sql.push_str(&body);
            sql.push_str("\n)");
        }
        sql.push_str("\n\n");
    }
    let remaining = MAX_MESSAGE_BYTES
        .checked_sub(sql.len())
        .ok_or_else(output_limit)?;
    let first = reads.as_ref().map_or(0, |v| v.len());
    let body = render_query(d, query, remaining, reads.as_deref_mut())?;
    if let Some(reads) = reads {
        for read in &mut reads[first..] {
            read.start += sql.len();
            read.end += sql.len();
        }
    }
    sql.push_str(&body);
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
        crate::interrupt::poll()?;
        if self.minimum_bytes > MAX_MESSAGE_BYTES {
            return Err(output_limit());
        }
        Ok(())
    }
}

#[derive(Default)]
struct Walk {
    dialect: Dialect,
    nodes: HashMap<SqlId, Expanded>,
    queries: HashMap<usize, Expanded>,
    weight: usize,
}

/// Count repeated visits using the interned DAG. No expanded expression or text is built here.
fn expanded_query(query: &Query, walk: &mut Walk) -> Result<Expanded> {
    fn expanded(value: &Sql, walk: &mut Walk) -> Result<Expanded> {
        if let Some(&size) = walk.nodes.get(&value.1) {
            return Ok(size);
        }
        planning_charge(1)?;
        walk.weight = walk.weight.saturating_add(super::weight::scalar(value));
        if walk.dialect == Dialect::Sqlite {
            validate_sqlite(value)?;
        }
        // Quoting can add bytes, and render_query checks the exact length.
        let minimum_bytes = match value.0.as_ref() {
            Expression::GroupAggregate(_)
            | Expression::Value(ValueOp::Scalar { .. } | ValueOp::WindowResult, _) => 0,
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
        let mut size = Expanded {
            nodes: 1,
            minimum_bytes,
        };
        let uses = match value.0.as_ref() {
            Expression::Native(NativeOp::Call(Call::Document(op)), _) => {
                use crate::sql::document::Op;
                match op {
                    Op::NumericText { integer } => match walk.dialect {
                        Dialect::Sqlite if *integer => 28,
                        Dialect::Sqlite => 13,
                        Dialect::Snowflake => 2,
                    },
                    Op::Root(Some(_)) if walk.dialect == Dialect::Snowflake => 1,
                    Op::Root(_) | Op::Kind | Op::Read(P::Date) => 3,
                    Op::Read(P::Timestamp) if walk.dialect == Dialect::Sqlite => 9,
                    Op::Read(P::Time) if walk.dialect == Dialect::Sqlite => 5,
                    Op::Read(P::Int) if walk.dialect == Dialect::Sqlite => 4,
                    _ => 1,
                }
            }
            Expression::Native(NativeOp::Call(Call::IsInteger), _) => match walk.dialect {
                Dialect::Sqlite => 6,
                Dialect::Snowflake => 2,
            },
            _ => 1,
        };
        for input in share::inputs(value) {
            let child = expanded(input, walk)?;
            for _ in 0..uses {
                size = size.add(child);
            }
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
            if walk.dialect == Dialect::Sqlite {
                validate_sqlite_select(select)?;
            }
            for value in select.expressions() {
                size = size.add(expanded(value, walk)?);
            }
            for source in select
                .from
                .iter()
                .chain(select.joins.iter().map(JoinClause::target))
            {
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

/// SQLite has no TRY_CAST. A plain CAST of arbitrary text to a number
/// silently produces 0, so that conversion is deliberately unavailable.
fn sqlite_cast(cast: super::super::scalar::Cast, args: &[Sql]) -> Option<&'static str> {
    if args.len() != 1 {
        return None;
    }
    match (cast.source(), cast.target()) {
        (P::Int | P::Bool, P::Int) => Some("INTEGER"),
        // SQLite truncates fractional values and clamps out-of-range ones.
        // Only a proven integer may use this carrier change.
        (P::Decimal, P::Int) if cast.refines_integer() => Some("INTEGER"),
        (P::Int | P::Bool | P::Decimal, P::Decimal) => Some("NUMERIC"),
        (P::Int | P::Bool | P::Decimal | P::Double, P::Double) => Some("REAL"),
        (P::Int | P::Decimal | P::Double | P::Text, P::Text) => Some("TEXT"),
        _ => None,
    }
}

fn unsupported(operation: impl fmt::Display) -> crate::CoreError {
    crate::CoreError::Invalid(format!("SQLite cannot lower {operation}"))
}

/// Check the subset SQLite can execute during the existing DAG preflight.
/// Reject unsupported operations before emitting a job to the adapter.
fn validate_sqlite(value: &Sql) -> Result<()> {
    match value.0.as_ref() {
        Expression::Literal(Literal::Integer(value)) if i64::try_from(*value).is_err() => {
            Err(unsupported("integer literal outside signed 64-bit range"))
        }
        Expression::Column(column) if column.relation.is_empty() => {
            Err(unsupported("a lateral SELECT alias"))
        }
        Expression::Parameter { name, .. }
            if name.is_empty() || !name.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric()) =>
        {
            Err(unsupported(format_args!("parameter name {name:?}")))
        }
        Expression::Native(op, parts) if sqlite_time::operation(*op, parts).is_some() => Ok(()),
        // Do not admit a function solely by spelling. SQLite folds case
        // only for ASCII, stops LENGTH and SUBSTR at NUL, and treats a
        // negative ROUND scale as zero. Each can change a grouping key.
        Expression::Native(NativeOp::OrderedAggregate(call), args)
            if !matches!(call, Call::Sum | Call::Avg) || args.len() < 2 =>
        {
            Err(unsupported(
                "ordered aggregate without a numeric reduction and order key",
            ))
        }
        Expression::Native(NativeOp::Call(call), args) => match call {
            Call::JsonQuote if matches!(args.as_slice(), [value] if value.physical() == P::Text) => Ok(()),
            // ID serialization strips the first comma from the flat list of key leaves.
            Call::Substr if matches!(args.as_slice(), [text, start]
                if text.physical() == P::Text && start.physical() == P::Int) => Ok(()),
            Call::IsInteger if matches!(args.as_slice(), [value] if matches!(value.physical(), P::Int | P::Decimal | P::Double)) => {
                Ok(())
            }
            Call::Document(_)
            | Call::Abs
            | Call::Avg
            | Call::Contains
            | Call::Count
            | Call::Max
            | Call::Min
            | Call::NullIf
            | Call::Sum
            | Call::Trim
            | Call::Typeof => Ok(()),
            _ => Err(unsupported(function_name(*call))),
        },
        Expression::Native(NativeOp::Cast(cast), parts) if sqlite_cast(*cast, parts).is_none() => {
            Err(unsupported(format_args!(
                "cast from {} to {}",
                cast.source().name(),
                cast.target().name()
            )))
        }
        Expression::Native(NativeOp::DistinctCount, parts) if parts.len() != 1 => {
            Err(unsupported("COUNT(DISTINCT ...) with multiple arguments"))
        }
        Expression::Native(
            NativeOp::Binary {
                op: Binary::Operator(super::Operator::Modulo),
                ..
            },
            parts,
        ) if parts.iter().any(|arg| arg.physical() != P::Int) => {
            Err(unsupported("non-integer modulo"))
        }
        Expression::FlattenValue => Err(unsupported("FLATTEN")),
        _ => Ok(()),
    }
}

fn validate_sqlite_select(select: &super::Select) -> Result<()> {
    if select.joins.len() >= 64 {
        return Err(unsupported("a join of more than 64 tables"));
    }
    if select
        .clauses
        .iter()
        .any(|c| matches!(c, Clause::GroupingSets { .. }))
    {
        return Err(unsupported("GROUPING SETS"));
    }
    for source in select
        .from
        .iter()
        .chain(select.joins.iter().map(JoinClause::target))
    {
        match &source.relation {
            RelationRef::Table(name) | RelationRef::Batches(name)
                if name.contains('\0')
                    || name.split('.').count() > 2
                    || name.split('.').any(str::is_empty) =>
            {
                return Err(unsupported(format_args!("table address {name:?}")));
            }
            RelationRef::Flatten(_) => return Err(unsupported("FLATTEN")),
            _ => {}
        }
    }
    Ok(())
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
        Call::Document(_) => "stored product",
        Call::Get => "GET",
        Call::Grouping => "GROUPING",
        Call::Hour => "HOUR",
        Call::Year => "YEAR",
        Call::IsArray => "IS_ARRAY",
        Call::IsInteger => "IS_INTEGER",
        Call::Length => "LENGTH",
        Call::Lower => "LOWER",
        Call::Max => "MAX",
        Call::Mod => "MOD",
        Call::Min => "MIN",
        Call::NullIf => "NULLIF",
        Call::RegexpLike => "REGEXP_LIKE",
        Call::JsonQuote => "JSON_QUOTE",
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
fn source_operands_are_scoped_per_select_including_registry_and_join_keys() {
    use super::{Operator, Select};
    let col = |key| Sql::column("s", key, P::Int, false);
    let source = RelationRef::Table("DB.A".into());
    let mut left = Select::new(vec![
        Sql::text("текст\nFROM \"DB\".\"A\"").aliased("name"),
        col("x").aliased("same"),
    ]);
    left.from = Some(From::aliased(source.clone(), "s"));
    left.joins.push(JoinClause::equal(
        RelationRef::Batches("DB.A".into()),
        "b",
        col("seq"),
        "BATCH_ID",
    ));
    let mut right = Select::new(vec![Sql::call(Call::Max, [col("y")]).aliased("same")]);
    right.from = Some(From::aliased(source.clone(), "s"));
    right.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Equal,
        col("flag"),
        Sql::int(1),
        false,
    )]));
    let ctes = vec![("two".into(), right.query()), ("one".into(), left.query())];
    let mut output = Select::new(vec![Sql::all_columns("s")]);
    output.from = Some(From::aliased(source, "s"));
    output.joins.push(JoinClause::Cross(From::aliased(
        RelationRef::Cte("two".into()),
        "t",
    )));
    let output = output.query();
    let summary = preflight(&ctes, &output, Dialect::Snowflake).unwrap();
    let mut reads = Vec::new();
    let sql = print_validated(&ctes, &output, &summary, Some(&mut reads)).unwrap();
    assert_eq!(sql, print_query(&ctes, &output).unwrap());
    assert_eq!(reads.len(), 4);
    let fields = |i: usize| {
        reads[i]
            .columns
            .as_ref()
            .unwrap()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(fields(0), ["seq", "x"]);
    assert_eq!(fields(1), ["BATCH_ID"]);
    assert_eq!(fields(2), ["flag", "y"]);
    assert_eq!(reads[3].columns, None);
    for (i, read) in reads.iter().enumerate() {
        assert_eq!(read.scan, "DB.A");
        assert_eq!(read.batches, i == 1);
        assert_eq!(
            &sql[read.start..read.end],
            if i == 1 {
                r#""DB"."A__typeql_batches""#
            } else {
                r#""DB"."A""#
            }
        );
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

#[cfg(test)]
mod dialect_tests {
    use crate::sql::relation::*;
    use crate::sql::scalar::typed_null;
    use rusqlite::{config::DbConfig, Connection};

    fn sqlite() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)
            .unwrap();
        db
    }

    fn col(alias: &str, name: &str) -> Sql {
        Sql::column(alias, name, PhysicalType::Int, true)
    }

    fn order(value: Sql) -> Sql {
        Sql::native(
            NativeOp::Order {
                ascending: true,
                nulls_last: true,
            },
            [value],
        )
    }

    #[test]
    fn long_predicate_lists_preserve_three_valued_logic_without_linear_depth() {
        let db = sqlite();
        db.execute_batch(
            "CREATE TABLE t(x INTEGER); INSERT INTO t VALUES (1), (1025), (1026), (NULL);",
        )
        .unwrap();
        let x = col("src", "x");
        let comparisons = |op| {
            (1..=1025)
                .map(|i| Sql::binary(op, x.clone(), Sql::int(i), false))
                .collect::<Vec<_>>()
        };
        let mut select = Select::new(vec![
            x.clone(),
            Sql::predicates(false, true, comparisons(Operator::Equal)).aliased("any_match"),
            Sql::predicates(true, true, comparisons(Operator::NotEqual)).aliased("no_match"),
        ]);
        select.from = Some(From::aliased(RelationRef::Table("main.t".into()), "src"));
        select.clauses.push(Clause::Order(vec![order(x.clone())]));
        // A flat chain exceeds SQLite's expression depth limit. The ANSI subset
        // here also lets us execute the Snowflake printer's output locally.
        for dialect in [Dialect::Sqlite, Dialect::Snowflake] {
            let sql = print_for(&[], &select.clone().query(), dialect).unwrap();
            let rows: Vec<(Option<i64>, Option<bool>, Option<bool>)> = db
                .prepare(&sql)
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    (Some(1), Some(true), Some(false)),
                    (Some(1025), Some(true), Some(false)),
                    (Some(1026), Some(false), Some(true)),
                    (None, None, None),
                ]
            );
            let mut filtered = Select::new(vec![x.clone()]);
            filtered.from = select.from.clone();
            filtered
                .clauses
                .push(Clause::Where(comparisons(Operator::NotEqual)));
            let sql = print_for(&[], &filtered.query(), dialect).unwrap();
            let rows = db
                .prepare(&sql)
                .unwrap()
                .query_map([], |row| row.get::<_, i64>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(rows, [1026]);
        }
    }

    #[test]
    fn dialect_controls_escaping_division_and_lateral_aliases() {
        let db = sqlite();
        db.execute_batch("CREATE TABLE t(x INTEGER); INSERT INTO t VALUES (3), (0);")
            .unwrap();
        let text = "a\\'b\n\0c";
        let x = col("src", "x");
        let half = Sql::compare(Binary::NonzeroDivision, x.clone(), Sql::int(2), true);
        let mut select = Select::new(vec![
            half.clone().aliased("half"),
            Sql::binary(Operator::Add, half, Sql::int(1), true).aliased("next"),
            Sql::text(text).aliased("payload"),
            Sql::compare(Binary::PromisedDivision, Sql::int(3), x.clone(), true).aliased("inverse"),
        ]);
        select.from = Some(From::aliased(RelationRef::Table("main.t".into()), "src"));
        select.clauses.push(Clause::Order(vec![order(x)]));
        let query = select.query();
        let snowflake = print(&[], &query).unwrap();
        assert_eq!(
            snowflake,
            print_for(&[], &query, Dialect::Snowflake).unwrap()
        );
        assert!(snowflake.contains(" / NULLIF("), "{snowflake}");
        assert!(snowflake.contains(r"a\\''b"), "{snowflake}");
        let sql = print_for(&[], &query, Dialect::Sqlite).unwrap();
        assert!(sql.contains(" AS MATERIALIZED ("), "{sql}");
        let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, f64>(0)?,
                    row.get::<_, f64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<f64>>(3)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (0., 1., text.into(), None),
                (1.5, 2.5, text.into(), Some(1.))
            ]
        );
    }

    #[test]
    fn pinned_join_keeps_null_keys_presence_and_window_order() {
        let db = sqlite();
        db.execute_batch(
            "
            CREATE TEMP TABLE ops(id INTEGER, seq INTEGER, amount INTEGER);
            INSERT INTO ops VALUES (NULL,2,20), (NULL,1,NULL), (9,3,7);
            CREATE TEMP TABLE old(id INTEGER, amount INTEGER);
            INSERT INTO old VALUES (NULL,NULL);
        ",
        )
        .unwrap();

        let mut base = Select::new(vec![
            col("d", "id"),
            col("d", "amount"),
            Sql::bool(true).aliased("present"),
        ]);
        base.from = Some(From::aliased(RelationRef::Table("temp.old".into()), "d"));
        let id = col("o", "id");
        let seq = col("o", "seq");
        let amount = col("o", "amount");
        let previous = Sql::native(
            NativeOp::Window {
                name: Some(Window::Lag),
                arguments: 1,
                partition: 1,
                running: false,
            },
            [seq.clone(), id.clone(), order(seq.clone())],
        );
        let mut select = Select::new(vec![
            previous.aliased("previous"),
            Sql::column("d", "present", PhysicalType::Bool, true).aliased("was_present"),
            Sql::compare(Binary::NullSafe, col("d", "amount"), amount.clone(), true)
                .aliased("unchanged"),
            Sql::call(Call::Typeof, [amount]).aliased("storage"),
            typed_null(PhysicalType::Int).aliased("empty"),
        ]);
        select.from = Some(From::aliased(RelationRef::Table("raw.input".into()), "o"));
        select.joins.push(JoinClause::keys(
            RelationRef::Cte("before".into()),
            "d",
            vec![JoinKey {
                probe: id,
                column: "id".into(),
                null_safe: true,
            }],
        ));
        select.clauses.push(Clause::Order(vec![order(seq)]));
        let query = select.query().map_tables(&|table| {
            assert_eq!(table, "raw.input");
            Some(RelationRef::Table("temp.ops".into()))
        });
        let sql = print_for(&[("before".into(), base.query())], &query, Dialect::Sqlite).unwrap();
        let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
        assert_eq!(
            statement.column_names(),
            ["previous", "was_present", "unchanged", "storage", "empty"]
        );
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get::<_, Option<bool>>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (None, Some(true), true, "null".into(), None),
                (Some(1), Some(true), false, "integer".into(), None),
                (None, None, false, "integer".into(), None),
            ],
            "{sql}"
        );
    }

    #[test]
    fn sqlite_reductions_use_every_role_of_the_observation_key() {
        let db = sqlite();
        db.execute_batch(
            "CREATE TABLE deals(a INTEGER, b INTEGER, x REAL);
             INSERT INTO deals VALUES (1,1,1e34),(1,2,1e17),(2,1,-1e17),
                                      (2,2,-1e34),(1,3,1.0),(NULL,1,NULL);",
        )
        .unwrap();
        let key = Sql::product([col("d", "a"), col("d", "b")]);
        let order = Sql::value(ValueOp::Order { nulls_last: true }, [key]);
        let x = Sql::column("d", "x", PhysicalType::Decimal, true);
        let mut select = Select::new(vec![
            Sql::native(
                NativeOp::OrderedAggregate(Call::Sum),
                [x.clone(), order.clone()],
            )
            .group_aggregate()
            .aliased("total"),
            Sql::native(NativeOp::OrderedAggregate(Call::Avg), [x.clone(), order])
                .group_aggregate()
                .aliased("mean"),
            Sql::call(Call::Count, [x]).group_aggregate().aliased("n"),
        ]);
        select.from = Some(From::aliased(RelationRef::Table("main.deals".into()), "d"));
        let query = select.query();
        let sql = print_for(&[], &query, Dialect::Sqlite).unwrap();
        assert_eq!(sql.matches(" ORDER BY ").count(), 2, "{sql}");
        assert_eq!(sql.matches(" ASC NULLS LAST").count(), 4, "{sql}");
        let row: (f64, f64, i64) = db
            .query_row(&sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        let expected = db
            .query_row(
                "SELECT SUM(x ORDER BY a,b),AVG(x ORDER BY a,b),COUNT(x) FROM deals",
                [],
                |r| {
                    Ok((
                        r.get::<_, f64>(0)?,
                        r.get::<_, f64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row, expected, "{sql}");
        let sql = print_for(&[], &query, Dialect::Snowflake).unwrap();
        assert!(!sql.contains("ORDER BY"), "{sql}");
    }

    #[test]
    fn constant_group_keys_are_values_after_folding() {
        let amount = col("d", "amount");
        let folded = Sql::native(NativeOp::Coalesce, [Sql::int(77), amount.clone()]);
        let signed = Sql::unary(
            Unary::Negative,
            Sql::native(NativeOp::Parenthesized, [Sql::int(7)]),
            true,
        );
        for (key, expected) in [
            (folded, 77),
            (signed, -7),
            (Sql::int(1), 1),
            (Sql::bool(true), 1),
            (Sql::bool(false), 0),
        ] {
            // A mistaken ordinal 1 would group by the aggregate itself.
            let mut select = Select::new(vec![
                Sql::call(Call::Sum, [amount.clone()])
                    .group_aggregate()
                    .aliased("total"),
                key.clone().aliased("buyer"),
            ]);
            select.from = Some(From::aliased(RelationRef::Table("main.deals".into()), "d"));
            select.clauses.push(Clause::Group(vec![key]));
            let query = select.query();
            for dialect in [Dialect::Sqlite, Dialect::Snowflake] {
                let db = sqlite();
                db.execute_batch("CREATE TABLE deals(amount INTEGER)")
                    .unwrap();
                let sql = print_for(&[], &query, dialect).unwrap();
                let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
                let mut rows = || {
                    statement
                        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
                        .unwrap()
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .unwrap()
                };
                assert!(rows().is_empty(), "{sql}");
                db.execute_batch("INSERT INTO deals VALUES (4), (4), (5)")
                    .unwrap();
                assert_eq!(rows(), [(13, expected)], "{sql}");
            }
        }
    }

    #[test]
    fn grouped_slots_preserve_null_values_and_fact_counts() {
        let db = sqlite();
        db.execute_batch(
            "CREATE TABLE deals(buyer INTEGER, amount INTEGER);
             INSERT INTO deals VALUES (7,40),(7,40),(7,100),(12,NULL),(NULL,1);",
        )
        .unwrap();
        let key = col("d", "buyer");
        let amount = col("d", "amount");
        let mut select = Select::new(vec![
            key.clone(),
            Sql::call(Call::Sum, [amount.clone()])
                .group_aggregate()
                .aliased("total"),
            Sql::value(ValueOp::Count, [amount.clone()])
                .group_aggregate()
                .aliased("observations"),
            Sql::value(ValueOp::DistinctCount, [amount.clone()])
                .group_aggregate()
                .aliased("unique"),
            Sql::call(Call::Avg, [amount.clone()])
                .group_aggregate()
                .aliased("average"),
            Sql::call(Call::Min, [amount.clone()])
                .group_aggregate()
                .aliased("smallest"),
            Sql::call(Call::Max, [amount])
                .group_aggregate()
                .aliased("largest"),
            Sql::value(ValueOp::Count, [Sql::int(1)])
                .group_aggregate()
                .aliased("facts"),
        ]);
        select.from = Some(From::aliased(RelationRef::Table("main.deals".into()), "d"));
        select.clauses = vec![
            Clause::Where(vec![key.clone().is_null(true)]),
            Clause::Group(vec![key.clone()]),
            Clause::Order(vec![order(key)]),
        ];
        let query = select.query();
        // This subset needs only ANSI operations. Run the same IR through
        // both printers and execute the two plans against the same snapshot.
        for dialect in [Dialect::Snowflake, Dialect::Sqlite] {
            let sql = print_for(&[], &query, dialect).unwrap();
            let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
            let rows = statement
                .query_map([], |row| {
                    (0..8)
                        .map(|i| row.get::<_, Option<f64>>(i))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    vec![
                        Some(7.),
                        Some(180.),
                        Some(3.),
                        Some(2.),
                        Some(60.),
                        Some(40.),
                        Some(100.),
                        Some(3.)
                    ],
                    vec![Some(12.), None, None, None, None, None, None, Some(1.)],
                ],
                "{sql}"
            );
        }
    }

    #[test]
    fn computed_keys_require_equivalent_text_operations() {
        for operation in [Call::Lower, Call::Upper, Call::Length] {
            let key = Sql::call(
                operation,
                [Sql::column("s", "name", PhysicalType::Text, false)],
            );
            let mut select = Select::new(vec![key.clone().aliased("key")]);
            select.from = Some(From::aliased(RelationRef::Table("main.items".into()), "s"));
            select.clauses.push(Clause::Group(vec![key]));
            let query = select.query();
            let err = print_for(&[], &query, Dialect::Sqlite).unwrap_err();
            assert!(err.to_string().contains(super::function_name(operation)));
            assert!(print_for(&[], &query, Dialect::Snowflake).is_ok());
        }
    }

    #[test]
    fn native_documents_in_both_union_branches_do_not_use_a_variant_case() {
        use crate::sql::document::Op;
        let branch = |table: &str| {
            let raw = Sql::column("s", "D", PhysicalType::Variant, true);
            let root = Sql::call(
                Call::Document(Op::Root(Some(crate::model::DocumentStorage::Variant))),
                [raw],
            );
            let mut select = Select::new(vec![root.aliased("doc")]);
            select.from = Some(From::aliased(RelationRef::Table(table.into()), "s"));
            select.query()
        };
        let union = Query::union(vec![branch("raw.A"), branch("raw.B")], true);
        let sql = print_for(&[], &union, Dialect::Snowflake).unwrap();
        let branches = sql.split("UNION ALL").collect::<Vec<_>>();
        assert_eq!(branches.len(), 2);
        for part in branches {
            assert!(part.contains(r#"."D" AS "doc""#), "{part}");
            for unwanted in ["SYSTEM$TYPEOF", "TRY_PARSE_JSON", "TO_VARIANT"] {
                assert!(!part.contains(unwanted), "{part}");
            }
        }
    }

    #[test]
    fn join_on_document_role_respects_each_source_format() {
        use crate::model::DocumentStorage;
        for format in [DocumentStorage::Variant, DocumentStorage::Text] {
            let raw = Sql::column("s", "D", PhysicalType::Variant, true);
            let probe = crate::sql::document::selector(
                raw,
                &["id".into()],
                PhysicalType::Text,
                Some(&crate::model::DocumentFormat::Storage(format)),
            )
            .unwrap();
            let id = Sql::column("t", "id", PhysicalType::Text, false);
            let mut select = Select::new(vec![id.aliased("id")]);
            select.from = Some(From::aliased(RelationRef::Table("raw.A".into()), "s"));
            select.joins.push(JoinClause::keys(
                RelationRef::Table("raw.B".into()),
                "t",
                vec![JoinKey {
                    probe,
                    column: "id".into(),
                    null_safe: false,
                }],
            ));
            let sql = print_for(&[], &select.query(), Dialect::Snowflake).unwrap();
            assert!(sql.contains("JOIN") && sql.contains("GET_PATH("), "{sql}");
            assert!(!sql.contains("SYSTEM$TYPEOF"), "{sql}");
            assert_eq!(
                sql.contains("TRY_PARSE_JSON("),
                format == DocumentStorage::Text,
                "{sql}"
            );
        }
    }

    #[test]
    fn numeric_string_roles_check_the_whole_decimal_in_both_profiles() {
        use crate::sql::document::Op;
        let text = Sql::parameter("v", PhysicalType::Text, true);
        let checks = [false, true]
            .map(|integer| Sql::call(Call::Document(Op::NumericText { integer }), [text.clone()]));
        let query = Select::new(checks.to_vec()).query();
        let snow = print_for(&[], &query, Dialect::Snowflake).unwrap();
        assert!(
            snow.contains("TRY_TO_DECFLOAT(") && snow.contains("FLOOR("),
            "{snow}"
        );
        let sql = print_for(&[], &query, Dialect::Sqlite).unwrap();
        let db = sqlite();
        let mut stmt = db.prepare(&sql).unwrap();
        for (text, number, integer) in [
            ("7", true, true),
            ("0.25", true, false),
            (" -3.00 ", true, true),
            ("1.20e1", true, true),
            ("2E-3", true, false),
            ("1e-500", true, false),
            ("9007199254740992.1", true, false),
            ("+01.0", true, true),
            ("-0e-80", true, true),
            (".", false, false),
            ("1e-", false, false),
            ("xyz", false, false),
            ("1foo", false, false),
            ("1e2.3", false, false),
            ("1\0x", false, false),
            ("2e+2e+2", false, false),
            ("1e500", false, false),
        ] {
            let pair: (bool, bool) = stmt
                .query_row([text], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!(pair, (number, integer), "{text}");
        }
    }

    #[test]
    fn sqlite_json_integer_checks_the_original_decimal_in_readers_and_selectors() {
        use crate::semantic_plan::{identity::BuiltinKind, Type};
        use crate::sets::Predicate;
        use crate::sql::document::{invalid, selector};

        let int = Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
        let unit = Type::named_product(&[("n".into(), int)]).unwrap();
        let data = Type::named_product(&[("unit".into(), unit)]).unwrap();
        let body = Sql::column("s", "body", PhysicalType::Text, false);
        let path = ["unit".into(), "n".into()];
        let mut select = Select::new(vec![
            invalid(body.clone(), &data, None).unwrap().aliased("bad"),
            selector(body, &path, PhysicalType::Int, None)
                .unwrap()
                .aliased("n"),
        ]);
        select.from = Some(From::aliased(RelationRef::Table("main.events".into()), "s"));
        select
            .clauses
            .push(Clause::Order(vec![order(col("s", "id"))]));
        let sql = print_for(&[], &select.query(), Dialect::Sqlite).unwrap();
        let db = sqlite();
        db.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY, body TEXT)")
            .unwrap();
        let cases = [
            ("1.00000000000000001", None),
            ("1e-500", None),
            ("-1.00000000000000001", None),
            ("1.5", None),
            ("1", Some(1)),
            ("1.0", Some(1)),
            ("0.10E+1", Some(1)),
            ("0.000123E+6", Some(123)),
            ("-1200e-2", Some(-12)),
            ("-0e-500", Some(0)),
            ("9007199254740993.0", Some(9_007_199_254_740_993)),
            ("9007199254740992.1", None),
            ("9223372036854775807", Some(i64::MAX)),
            ("9223372036854775807.0", Some(i64::MAX)),
            ("9223372036854775808", None),
            ("9.223372036854775808e18", None),
            ("-9223372036854775808", Some(i64::MIN)),
            ("-92233720368547758080e-1", Some(i64::MIN)),
            ("-9223372036854775808.01", None),
            ("-9223372036854775809", None),
            ("1e9999999999999999999999", None),
            ("1e-9999999999999999999999", None),
            (r#""1""#, None),
            ("true", None),
            ("null", None),
        ];
        for (token, _) in cases {
            let raw = format!(r#"{{"unit":{{"n":{token}}}}}"#);
            db.execute("INSERT INTO events(body) VALUES (?)", [raw])
                .unwrap();
        }
        let mut stmt = db.prepare(&sql).unwrap();
        let mut rows = stmt.query([]).unwrap();
        for (token, expected) in cases {
            let row = rows.next().unwrap().unwrap();
            let actual: (bool, Option<i64>) = (row.get(0).unwrap(), row.get(1).unwrap());
            assert_eq!(actual, (expected.is_none(), expected), "{token}");
        }
        assert!(rows.next().unwrap().is_none());
    }

    #[test]
    fn sqlite_integer_membership_checks_the_number_without_rounding() {
        use rusqlite::types::Value::{Blob, Integer, Null, Real, Text};

        let value = Sql::parameter("v", PhysicalType::Decimal, true);
        let check = Sql::call(Call::IsInteger, [value]);
        assert_eq!(check.physical(), PhysicalType::Bool);
        assert!(check.nullable());
        let membership = Sql::value(ValueOp::Coalesce, [check.clone(), Sql::bool(false)]);
        let query =
            Select::new(vec![check.aliased("strict"), membership.aliased("member")]).query();
        let snowflake = print_for(&[], &query, Dialect::Snowflake).unwrap();
        assert!(snowflake.contains("FLOOR("), "{snowflake}");
        let sql = print_for(&[], &query, Dialect::Sqlite).unwrap();
        assert!(!sql.contains("FLOOR("), "{sql}");
        let db = sqlite();
        let mut stmt = db.prepare(&sql).unwrap();
        for (v, expected) in [
            (Null, None),
            (Text("1".into()), Some(false)),
            (Blob(vec![1]), Some(false)),
            (Integer(i64::MIN), Some(true)),
            (Integer(i64::MAX), Some(true)),
            (Integer(9_007_199_254_740_993), Some(true)),
            (Real(0.0), Some(true)),
            (Real(-1.0), Some(true)),
            (Real(-0.25), Some(false)),
            (Real(f64::from_bits(1)), Some(false)),
            (Real(4_503_599_627_370_495.5), Some(false)),
            (Real(i64::MIN as f64), Some(true)),
            (Real(9_223_372_036_854_775_808.0), Some(true)),
            (Real(-1e100), Some(true)),
            (Real(f64::MAX), Some(true)),
            (Real(f64::INFINITY), Some(false)),
            (Real(f64::NEG_INFINITY), Some(false)),
        ] {
            let actual = stmt
                .query_row([&v], |row| {
                    Ok((row.get::<_, Option<bool>>(0)?, row.get::<_, bool>(1)?))
                })
                .unwrap();
            assert_eq!(
                actual,
                (expected, expected.unwrap_or(false)),
                "{v:?}: {sql}"
            );
        }
    }

    #[test]
    fn json_string_display_quotes_text_and_preserves_sql_null() {
        let text = "{\"x\":\"a\\b\"}\n\0";
        let quote = |v| crate::sql::scalar::json_scalar(&v, PhysicalType::Text);
        let query = Select::new(vec![
            quote(Sql::text(text)).aliased("doc"),
            quote(Sql::text("null")).aliased("word"),
            quote(typed_null(PhysicalType::Text)).aliased("missing"),
        ])
        .query();
        let snowflake = print_for(&[], &query, Dialect::Snowflake).unwrap();
        assert!(snowflake.contains("TO_JSON(TO_VARIANT("), "{snowflake}");
        let sql = print_for(&[], &query, Dialect::Sqlite).unwrap();
        let (doc, word, missing): (String, String, Option<String>) = sqlite()
            .query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap_or_else(|error| panic!("{error}\n{sql}"));
        assert_eq!(doc, serde_json::to_string(text).unwrap());
        assert_eq!(word, r#""null""#);
        assert_eq!(missing, None);
    }

    #[test]
    fn unsupported_sqlite_operations_fail_before_execution() {
        for (expr, name) in [
            (Sql::call(Call::Floor, [Sql::decimal(1.25)]), "FLOOR"),
            (Sql::call(Call::IsInteger, [Sql::text("1")]), "IS_INTEGER"),
            (
                Sql::call(Call::RegexpLike, [Sql::text("a"), Sql::text("a")]),
                "REGEXP_LIKE",
            ),
            (Sql::int(i128::from(i64::MAX) + 1), "64-bit"),
        ] {
            let query = Select::new(vec![expr.aliased("v")]).query();
            assert!(print_for(&[], &query, Dialect::Snowflake).is_ok());
            let err = print_for(&[], &query, Dialect::Sqlite).unwrap_err();
            assert!(
                matches!(err, crate::CoreError::Invalid(ref msg) if msg.contains("SQLite") && msg.contains(name)),
                "{err}"
            );
        }
    }
}

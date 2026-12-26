//! Dialect spelling of the fixed product codec.
use super::{Dialect, Literal, Render, ShowDialect, Sql, P};
use crate::sql::document::Op;
use std::fmt;

pub(super) fn print(op: Op, d: Dialect, args: &[Sql], out: &mut fmt::Formatter<'_>) -> fmt::Result {
    let sqlite = d == Dialect::Sqlite;
    if let Op::Pack { positional } = op {
        return pack(d, args, positional, out);
    }
    let raw = d.show(&args[0]);
    if let Op::NumericText { integer } = op {
        return numeric_text(d, &raw, integer, out);
    }
    if op == Op::Representative {
        // Used only on groups independently required to have COUNT(*) = 1.
        return if sqlite {
            write!(out, "MIN({raw})")
        } else {
            write!(out, "ANY_VALUE({raw})")
        };
    }
    if let Op::Root(storage) = op {
        use crate::model::DocumentStorage;
        // A known carrier comes from the writer's slot or the table's `json`
        // option. Only a column with neither keeps automatic detection
        // (reverse-sources.md). Snowflake may fail on SYSTEM$TYPEOF
        // comparisons in joins/unions; a declared format avoids it.
        if !sqlite {
            match storage {
                Some(DocumentStorage::Variant) => return write!(out, "{raw}"),
                Some(DocumentStorage::Text) => return write!(out, "TRY_PARSE_JSON({raw})"),
                None => {}
            }
        }
        // Only a physical text column can need parsing. Never interpret
        // a nested JSON string as another document.
        return if sqlite {
            write!(out, "CASE WHEN JSON_VALID({raw}) THEN {raw} END")
        } else {
            // A VARIANT-valued CASE over SYSTEM$TYPEOF can fail inside
            // Snowflake UNION ALL. Select only the *text input* to the
            // parser. Native values never make a round trip through text.
            // Malformed VARCHAR falls back to a string, which cannot pass
            // the object/array check or supply a document role.
            write!(out, "COALESCE(TRY_PARSE_JSON(IFF(SYSTEM$TYPEOF({raw}) LIKE 'VARCHAR%', TO_VARCHAR({raw}), NULL)), TO_VARIANT({raw}))")
        };
    }
    let Some(Literal::Text(path)) = args[1].constant() else {
        return Err(fmt::Error);
    };
    if sqlite {
        let prefix = if path.is_empty() || path.starts_with('[') {
            "$"
        } else {
            "$."
        };
        let path = Literal::Text(format!("{prefix}{path}"));
        let path = d.show(&path);
        let value = format_args!("JSON_EXTRACT({raw}, {path})");
        return match op {
            Op::Kind => write!(out, "CASE JSON_TYPE({raw}, {path}) \
                WHEN 'integer' THEN CASE WHEN TYPEOF({value}) = 'integer' THEN 'integer' ELSE 'invalid' END \
                WHEN 'real' THEN CASE WHEN ABS({value}) <= 1.7976931348623157e308 THEN 'number' ELSE 'invalid' END \
                WHEN 'true' THEN 'boolean' WHEN 'false' THEN 'boolean' WHEN 'text' THEN 'text' \
                WHEN 'object' THEN 'object' WHEN 'array' THEN 'array' ELSE 'null' END"),
            Op::Length => write!(out, "JSON_ARRAY_LENGTH({raw}, {path})"),
            Op::Read(P::Date) => write!(out, "CASE WHEN DATE({value}, '+0 days') = {value} THEN {value} END"),
            Op::Read(P::Int) => sqlite_integer(&raw, &path, out),
            // Match the fixed UTC and nanosecond text stored in SQLite.
            // Avoid rounding a fractional second in SQLite calendar functions.
            Op::Read(P::Timestamp) => write!(out, "CASE WHEN LENGTH({value}) = 30 \
                AND SUBSTR({value}, 11, 1) = 'T' AND SUBSTR({value}, 30, 1) = 'Z' \
                AND DATE(SUBSTR({value},1,10), '+0 days') = SUBSTR({value},1,10) \
                AND TIME(SUBSTR({value},12,8), '+0 seconds') = SUBSTR({value},12,8) \
                AND SUBSTR({value},20,10) GLOB '.[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]' THEN {value} END"),
            Op::Read(P::Time) => write!(out, "CASE WHEN LENGTH({value}) = 18 \
                AND TIME(SUBSTR({value},1,8), '+0 seconds') = SUBSTR({value},1,8) \
                AND SUBSTR({value},9) GLOB '.[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]' THEN {value} END"),
            Op::Read(_) => write!(out, "{value}"),
            // Reads of dates and times above accept no other spelling.
            Op::Exact(_) => out.write_str("TRUE"),
            _ => Err(fmt::Error),
        };
    }
    let value = SnowValue {
        root: &args[0],
        path,
    };
    match op {
        Op::Kind => write!(out, "CASE TYPEOF({value}) WHEN 'INTEGER' THEN 'integer' \
            WHEN 'DECIMAL' THEN 'number' WHEN 'DECFLOAT' THEN 'number' WHEN 'DOUBLE' THEN 'number' WHEN 'BOOLEAN' THEN 'boolean' \
            WHEN 'VARCHAR' THEN 'text' WHEN 'OBJECT' THEN 'object' WHEN 'ARRAY' THEN 'array' \
            WHEN 'NULL_VALUE' THEN 'null' ELSE IFF({value} IS NULL, 'null', 'invalid') END"),
        Op::Length => write!(out, "ARRAY_SIZE({value})"),
        Op::Read(P::Text) => write!(out, "AS_VARCHAR({value})"),
        Op::Read(P::Bool) => write!(out, "AS_BOOLEAN({value})"),
        Op::Read(P::Decimal) => write!(out, "TRY_TO_DECFLOAT(TO_VARCHAR({value}))"),
        Op::Read(P::Double) => write!(out, "TRY_TO_DOUBLE(TO_VARCHAR({value}))"),
        Op::Read(P::Int) => write!(out, "TRY_TO_NUMBER(TO_VARCHAR({value}), 38, 0)"),
        Op::Read(P::Date) => write!(out, "TRY_TO_DATE(AS_VARCHAR({value}), 'YYYY-MM-DD')"),
        Op::Read(P::Timestamp) => write!(out, "TRY_TO_TIMESTAMP_TZ(AS_VARCHAR({value}))"),
        Op::Read(P::Time) => write!(out, "TRY_TO_TIME(AS_VARCHAR({value}))"),
        // The conversions above also accept short fractions and offsets.
        Op::Exact(ty) => {
            const DATE: &str = "[0-9]{4}-[0-9]{2}-[0-9]{2}";
            const TIME: &str = "[0-9]{2}:[0-9]{2}:[0-9]{2}[.][0-9]{9}";
            write!(out, "COALESCE(REGEXP_LIKE(AS_VARCHAR({value}), '")?;
            match ty {
                P::Date => out.write_str(DATE)?,
                P::Time => out.write_str(TIME)?,
                P::Timestamp => write!(out, "{DATE}T{TIME}Z")?,
                _ => return Err(fmt::Error),
            }
            out.write_str("'), FALSE)")
        }
        _ => Err(fmt::Error),
    }
}

// JSON_EXTRACT rounds decimal and exponent tokens to binary64. Read
// those tokens with -> instead, and move the decimal point in text. The
// nonzero digits must fit in 19 places after removing trailing zeros.
// SQLite clamps an overflowing integer cast, so also require a canonical
// decimal round trip. Plain integers use the native signed i64 fast path.
fn sqlite_integer(
    raw: &impl fmt::Display,
    path: &impl fmt::Display,
    out: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    let value = format_args!("JSON_EXTRACT({raw}, {path})");
    write!(
        out,
        "CASE JSON_TYPE({raw}, {path}) \
         WHEN 'integer' THEN CASE WHEN TYPEOF({value}) = 'integer' THEN {value} END \
         WHEN 'real' THEN (\
           WITH token(t) AS (SELECT LOWER({raw} -> {path})), \
           parts AS (SELECT IIF(SUBSTR(t, 1, 1) = '-', '-', '') AS sign, \
               LTRIM(SUBSTR(t, 1, INSTR(t || 'e', 'e') - 1), '-') AS mantissa, \
               CAST(SUBSTR(t, INSTR(t || 'e', 'e') + 1) AS INTEGER) AS exponent FROM token), \
           digits AS (SELECT sign, RTRIM(REPLACE(mantissa, '.', ''), '0') AS d, \
               INSTR(mantissa || '.', '.') - 1 + exponent AS point FROM parts), \
           scaled AS (SELECT sign, LTRIM(d, '0') AS significant, point - LENGTH(d) AS shift FROM digits), \
           canonical AS (SELECT CASE WHEN significant = '' THEN '0' \
               WHEN shift BETWEEN 0 AND 19 - LENGTH(significant) \
               THEN sign || significant || SUBSTR('000000000000000000', 1, shift) END AS whole FROM scaled) \
           SELECT CAST(whole AS INTEGER) FROM canonical \
           WHERE CAST(CAST(whole AS INTEGER) AS TEXT) = whole COLLATE BINARY\
         ) END"
    )
}

// SQLite's CAST accepts numeric prefixes and maps non-numbers to zero.
// Check the entire decimal token before considering the magnitude. Preserve
// the decimal point and exponent for the integer test: binary64 rounds e.g.
// 9007199254740992.1 to an integer, and 1e-500 to zero.
fn numeric_text(
    d: Dialect,
    raw: &impl fmt::Display,
    integer: bool,
    out: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    if d == Dialect::Snowflake {
        let n = format_args!("TRY_TO_DECFLOAT({raw})");
        return if integer {
            write!(out, "COALESCE({n} = FLOOR({n}), FALSE)")
        } else {
            write!(out, "({n} IS NOT NULL)")
        };
    }
    let text = format_args!("LOWER(TRIM({raw}, CHAR(9,10,11,12,13,32)))");
    let split = format_args!("INSTR({text} || 'e', 'e')");
    let mantissa = format_args!("SUBSTR({text}, 1, {split} - 1)");
    let exponent = format_args!("SUBSTR({text}, {split} + 1)");
    // Require digits in the mantissa. Only a leading sign or one directly
    // after 'e' is legal. No second exponent or decimal point is allowed.
    write!(
        out,
        "(TYPEOF({raw}) = 'text' AND INSTR({raw}, CHAR(0)) = 0 \
        AND {text} NOT GLOB '*[^0-9e.+-]*' AND {text} NOT GLOB '*[^e][+-]*' \
        AND {text} NOT GLOB '*e*e*' AND {text} NOT GLOB '*.*.*' \
        AND {text} NOT GLOB '*e*.*' AND {text} NOT GLOB '*e' \
        AND {text} NOT GLOB '*e[+-]' AND {mantissa} GLOB '*[0-9]*' \
        AND ABS(CAST({text} AS REAL)) <= 1.7976931348623157e308"
    )?;
    if integer {
        let digits = format_args!("REPLACE(LTRIM({mantissa}, '+-'), '.', '')");
        let zeros = format_args!("(LENGTH({digits}) - LENGTH(RTRIM({digits}, '0')))");
        let fraction = format_args!(
            "(LENGTH({mantissa}) - INSTR({mantissa} || '.', '.') + \
            IIF(INSTR({mantissa}, '.') = 0, 1, 0))"
        );
        write!(
            out,
            " AND (RTRIM({digits}, '0') = '' OR \
            CAST({exponent} AS INTEGER) >= {fraction} - {zeros})"
        )?;
    }
    out.write_str(")")
}

struct SnowValue<'a> {
    root: &'a Sql,
    path: &'a str,
}

impl fmt::Display for SnowValue<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            return self.root.render(Dialect::Snowflake, out);
        }
        write!(out, "GET_PATH({}, ", self.root)?;
        Literal::Text(self.path.to_owned()).render(Dialect::Snowflake, out)?;
        out.write_str(")")
    }
}

fn pack(d: Dialect, args: &[Sql], positional: bool, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    let sqlite = d == Dialect::Sqlite;
    out.write_str(match (sqlite, positional) {
        (true, false) => "JSON_OBJECT(",
        (true, true) => "JSON_ARRAY(",
        (false, false) => "TO_VARIANT(OBJECT_CONSTRUCT_KEEP_NULL(",
        (false, true) => "TO_VARIANT(ARRAY_CONSTRUCT(",
    })?;
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            out.write_str(", ")?;
        }
        let value = d.show(arg);
        if !positional && i % 2 == 0 {
            write!(out, "{value}")?;
            continue;
        }
        if sqlite {
            // SQLite JSON subtypes do not survive CASE or a CTE.
            match arg.physical() {
                P::Variant => write!(out, "JSON({value})")?,
                P::Bool => write!(
                    out,
                    "JSON(CASE {value} WHEN 1 THEN 'true' WHEN 0 THEN 'false' END)"
                )?,
                _ => write!(out, "{value}")?,
            }
        } else {
            if positional {
                out.write_str("COALESCE(TO_VARIANT(")?;
            }
            match arg.physical() {
                P::Date => write!(out, "TO_CHAR({value}, 'YYYY-MM-DD')")?,
                P::Time => write!(out, "TO_CHAR({value}, 'HH24:MI:SS.FF9')")?,
                P::Timestamp => write!(
                    out,
                    r#"TO_CHAR(CONVERT_TIMEZONE('UTC', {value}), 'YYYY-MM-DD"T"HH24:MI:SS.FF9"Z"')"#
                )?,
                _ => write!(out, "{value}")?,
            }
            if positional {
                out.write_str("), PARSE_JSON('null'))")?;
            }
        }
    }
    out.write_str(if sqlite { ")" } else { "))" })
}

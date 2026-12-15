//! SQLite stores Date as YYYY-MM-DD and Timestamp as fixed-width UTC text.
//! Nine fractional digits, even at midnight, make binary order instant order.
//! Never round-trip through SQLite's millisecond calendar or floating seconds.
use super::{Call, Dialect, Literal, NativeOp, ShowDialect, Sql, P};
use crate::sql::scalar::{CastFlavor, CastMode};
use crate::temporal::utc_instant;
use std::fmt;

pub(super) enum Time<'a> {
    Literal(chrono::DateTime<chrono::Utc>),
    Identity(&'a Sql),
    Midnight(&'a Sql),
    Day(&'a Sql),
    TruncateDay(&'a Sql),
}

fn text(value: &Sql) -> Option<&str> {
    match value.constant()? {
        Literal::Text(text) => Some(text),
        _ => None,
    }
}

/// One whitelist for validation and rendering. Only a checked literal can
/// enter a temporal carrier from text. Runtime parsers remain unsupported.
pub(super) fn operation(op: NativeOp, args: &[Sql]) -> Option<Time<'_>> {
    match (op, args) {
        (NativeOp::Cast(cast), [value])
            if cast.mode() == CastMode::Checked && cast.source() == value.physical() =>
        {
            match (cast.source(), cast.target(), cast.flavor()) {
                (P::Text, P::Timestamp, CastFlavor::Timestamp | CastFlavor::Standard) => {
                    utc_instant(text(value)?).map(Time::Literal)
                }
                (P::Text, P::Date, CastFlavor::Standard) => {
                    let date = text(value)?;
                    (date.len() == 10 && utc_instant(date).is_some())
                        .then_some(Time::Identity(value))
                }
                (P::Date, P::Timestamp, CastFlavor::Standard) => Some(Time::Midnight(value)),
                (P::Timestamp, P::Date, CastFlavor::Standard) => Some(Time::Day(value)),
                _ => None,
            }
        }
        (NativeOp::Call(Call::ConvertTimezone), [zone, stamp])
            if text(zone) == Some("UTC") && stamp.physical() == P::Timestamp =>
        {
            Some(Time::Identity(stamp))
        }
        (NativeOp::Call(Call::DateTrunc), [unit, stamp])
            if text(unit) == Some("day") && stamp.physical() == P::Timestamp =>
        {
            Some(Time::TruncateDay(stamp))
        }
        _ => None,
    }
}

impl Time<'_> {
    pub(super) fn print(self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        const MIDNIGHT: &str = "T00:00:00.000000000Z";
        let d = Dialect::Sqlite;
        match self {
            Self::Literal(stamp) => write!(out, "'{}'", stamp.format("%Y-%m-%dT%H:%M:%S%.9fZ")),
            Self::Identity(value) => write!(out, "{}", d.show(value)),
            Self::Midnight(date) => write!(out, "({} || '{MIDNIGHT}')", d.show(date)),
            Self::Day(stamp) => write!(out, "SUBSTR({}, 1, 10)", d.show(stamp)),
            Self::TruncateDay(stamp) => {
                write!(out, "(SUBSTR({}, 1, 10) || '{MIDNIGHT}')", d.show(stamp))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::Operator;
    use crate::sql::relation::{print_for, Clause, From, RelationRef, Select};
    use crate::sql::scalar;
    use rusqlite::Connection;

    fn times() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE events(t TEXT);
             INSERT INTO events VALUES
               ('2026-01-02T00:00:00.110000000Z'),
               ('2026-01-02T00:00:00.000000000Z'),
               ('2026-01-02T00:00:00.100000000Z'),
               ('2026-01-01T23:59:59.999999999Z'),
               ('2026-01-02T00:00:00.000000001Z'),
               ('2026-01-03T00:00:00.000000000Z'),
               (NULL);",
        )
        .unwrap();
        db
    }

    fn stamp() -> Sql {
        Sql::column("s", "t", P::Timestamp, true)
    }

    fn events(values: Vec<Sql>) -> Select {
        let mut select = Select::new(values);
        select.from = Some(From::aliased(RelationRef::Table("main.events".into()), "s"));
        select.clauses.push(Clause::Order(vec![Sql::native(
            NativeOp::Order {
                ascending: true,
                nulls_last: true,
            },
            [stamp()],
        )]));
        select
    }

    #[test]
    fn sqlite_utc_day_preserves_the_last_nanosecond_and_nulls() {
        let day = scalar::period("day", scalar::in_utc(&stamp())).unwrap();
        let text = "2026-01-02";
        let literal = scalar::date_literal(&Sql::text(text), &text.into()).unwrap();
        let midnight = scalar::widen(&literal, P::Date, P::Timestamp).unwrap();
        assert_eq!(day.physical(), P::Date);
        assert!(day.nullable());
        assert_eq!(midnight.physical(), P::Timestamp);
        let query = events(vec![
            day.clone().aliased("day"),
            Sql::binary(Operator::Equal, day, literal, true).aliased("same_day"),
            Sql::binary(Operator::Equal, stamp(), midnight, true).aliased("midnight"),
        ])
        .query();
        let snowflake = print_for(&[], &query, Dialect::Snowflake).unwrap();
        for operation in ["CONVERT_TIMEZONE", "DATE_TRUNC", "TO_TIMESTAMP_TZ"] {
            assert!(snowflake.contains(operation), "{snowflake}");
        }
        let sql = print_for(&[], &query, Dialect::Sqlite).unwrap();
        let db = times();
        let mut stmt = db.prepare(&sql).unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<bool>>(1)?,
                    row.get::<_, Option<bool>>(2)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                (Some("2026-01-01".into()), Some(false), Some(false)),
                (Some(text.into()), Some(true), Some(true)),
                (Some(text.into()), Some(true), Some(false)),
                (Some(text.into()), Some(true), Some(false)),
                (Some(text.into()), Some(true), Some(false)),
                (Some("2026-01-03".into()), Some(false), Some(false)),
                (None, None, None),
            ],
            "{sql}"
        );
    }

    #[test]
    fn sqlite_utc_range_and_literal_precision() {
        // The planner lowers day equality to two comparisons on the raw instant.
        let compare = |op, utc| Sql::binary(op, stamp(), scalar::timestamp_literal(utc), true);
        let mut select = events(vec![
            stamp().aliased("at"),
            compare(Operator::Greater, "2026-01-02T00:00:00Z").aliased("after"),
            compare(Operator::Equal, "2026-01-02T00:00:00.1Z").aliased("tenth"),
            compare(Operator::Less, "2026-01-02T00:00:00.11Z").aliased("before"),
        ]);
        select.clauses.insert(
            0,
            Clause::Where(vec![
                compare(Operator::GreaterEqual, "2026-01-02T00:00:00+00:00"),
                compare(Operator::Less, "2026-01-02T19:00:00-05:00"),
            ]),
        );
        let sql = print_for(&[], &select.query(), Dialect::Sqlite).unwrap();
        let db = times();
        let mut stmt = db.prepare(&sql).unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                ("2026-01-02T00:00:00.000000000Z".into(), false, false, true),
                ("2026-01-02T00:00:00.000000001Z".into(), true, false, true),
                ("2026-01-02T00:00:00.100000000Z".into(), true, true, true),
                ("2026-01-02T00:00:00.110000000Z".into(), true, false, false),
            ],
            "{sql}"
        );
    }

    #[test]
    fn sqlite_utc_support_does_not_authorize_unchecked_conversions() {
        let raw = Sql::column("s", "t", P::Text, true);
        for expr in [
            scalar::recover(&raw, P::Text, P::Date).unwrap(),
            scalar::recover(&raw, P::Text, P::Timestamp).unwrap(),
            scalar::timestamp_literal("2026-02-29T00:00:00Z"),
            scalar::timestamp_literal("2026-01-02T00:00:00.1234567891Z"),
            Sql::call(Call::ConvertTimezone, [Sql::text("Europe/Moscow"), stamp()]),
            Sql::call(Call::ConvertTimezone, [raw.clone(), stamp()]),
            scalar::in_utc(&raw),
            scalar::period("hour", stamp()).unwrap(),
        ] {
            let query = events(vec![expr.aliased("result")]).query();
            let err = print_for(&[], &query, Dialect::Sqlite).unwrap_err();
            assert!(err.to_string().contains("SQLite cannot lower"), "{err}");
        }
    }
}

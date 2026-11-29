//! Guards (architecture §3.10, «Охрана»). A value that may fail is evaluated
//! only where it is needed: the builders of `case`, `coalesce` and the
//! boolean operators place such an operand in a branch of `CASE`, and give
//! the parts of it that the relational passes move out of the expression
//! (the keys of lookups, which become join keys) the condition of that
//! branch. Translation itself never depends on a guard.
use super::value::{row_may_raise, Value};
use crate::sql::relation::{Expression, Guard, GuardTest, Lookup, LookupKind};
use crate::sql::Sql;
use std::sync::Arc;

/// `value` evaluated only where `condition` holds: each lookup whose key may
/// fail looks up the key only there (null elsewhere, finding no row).
pub(super) fn guarded(value: Value, condition: &Sql) -> Value {
    value.map(|sql| guard_sql(&sql, condition))
}

pub(super) fn guard_sql(sql: &Sql, condition: &Sql) -> Sql {
    if !sql.reads_lookup() {
        return sql.clone();
    }
    sql.rewrite(&mut |node| {
        let Expression::Found(lookup, column) = node.0.as_ref() else {
            return None;
        };
        if !lookup_may_fail(lookup) {
            return None;
        }
        let lookup = lookup.map_probes(&mut |probe| guard_probe(probe, condition));
        Some(Sql::found(&lookup, &column.name, column.physical))
    })
}

/// A key computed only where `condition` holds, unless the key is already
/// selected by that very condition or cannot fail.
fn guard_probe(probe: &Sql, condition: &Sql) -> Sql {
    if !row_may_raise(probe) || probe.guarded_arm().is_some_and(|(arm, _)| arm == condition) {
        return probe.clone();
    }
    Sql::case([(condition.clone(), probe.clone())], Sql::null())
}

fn lookup_may_fail(lookup: &Arc<Lookup>) -> bool {
    match &lookup.kind {
        LookupKind::Keys { keys, .. } => keys.iter().any(|key| row_may_raise(&key.probe)),
        LookupKind::Single => false,
        LookupKind::Temporal { probe, .. } => row_may_raise(probe),
    }
}

/// The condition that a branch whose own test is `when` is selected after
/// earlier branches failed (`outer`): the earlier tests are evaluated first.
pub(super) fn branch(outer: Option<&Arc<Guard>>, when: &Sql, selected: bool) -> Arc<Guard> {
    Arc::new(Guard {
        outer: outer.cloned(),
        test: GuardTest::Branch {
            when: when.clone(),
            selected,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::{scalar, scalar::PhysicalType};

    #[test]
    fn a_fallible_lookup_probe_is_guarded_once() {
        let raw = Sql::column("r", "code", PhysicalType::Text, false);
        let probe = scalar::recover(&raw, PhysicalType::Text, PhysicalType::Decimal).unwrap();
        assert!(row_may_raise(&probe));
        let condition = raw.is_null(true);
        let guarded = guard_probe(&probe, &condition);
        assert_eq!(
            guarded.guarded_arm().map(|(test, _)| test),
            Some(&condition)
        );
        assert_eq!(guard_probe(&guarded, &condition), guarded);
    }
}

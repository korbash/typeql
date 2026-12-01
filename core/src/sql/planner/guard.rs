//! Guards (architecture §3.10, «Охрана»). A value that may fail is evaluated
//! only where it is needed: the builders of `case`, `coalesce` and the
//! boolean operators place such an operand in a branch of `CASE`, and give
//! the parts of it that the relational passes move out of the expression
//! (the keys of lookups, which become join keys) the condition of that
//! branch. Translation itself never depends on a guard.
use super::value::Value;
use crate::sql::relation::{Expression, Guard, GuardTest, Lookup, SharedKey, ValueOp};
use crate::sql::Sql;
use std::sync::Arc;

/// `value` evaluated only where `condition` holds: each lookup whose key may
/// fail looks up the key only there (null elsewhere, finding no row).
pub(super) fn guarded(value: Value, condition: &Sql) -> Value {
    let shape = match value.shape {
        super::value::Shape::Tuple(layout, parts) => super::value::Shape::Tuple(
            layout,
            parts
                .into_iter()
                .map(|part| guarded(part, condition))
                .collect(),
        ),
        super::value::Shape::Choice(arms) => super::value::Shape::Choice(
            arms.into_iter()
                .map(|(when, arm)| (guard_sql(&when, condition), guarded(arm, condition)))
                .collect(),
        ),
        shape => shape,
    };
    Value {
        sql: guard_sql(&value.sql, condition),
        shape,
    }
}

pub(super) fn guard_sql(sql: &Sql, condition: &Sql) -> Sql {
    let guard_components = sql.local_failure()
        && sql.contains(|node| matches!(
            node,
            Expression::Shared(SharedKey::Component(_), value) if value.local_failure()
        ));
    if !sql.has_fallible_lookup() && !guard_components {
        return sql.clone();
    }
    let condition = condition.clone().component(None);
    let condition = &condition;
    // A lookup used to decide the branch is already demanded before its
    // arm. Guarding that same lookup by its own witness would create a
    // second lookup, with a circular presence probe.
    fn required(
        sql: &Sql,
        lookups: &mut std::collections::HashSet<Arc<Lookup>>,
        seen: &mut std::collections::HashSet<*const Expression>,
    ) {
        if !seen.insert(Arc::as_ptr(&sql.0)) {
            return;
        }
        use crate::sql::relation::{NativeOp, ValueOp};
        match sql.0.as_ref() {
            Expression::Found(lookup, _) => {
                if lookups.insert(lookup.clone()) {
                    lookup.visit_probes(&mut |probe| required(probe, lookups, seen));
                }
            }
            Expression::Alias { value, .. } | Expression::Shared(_, value) => {
                required(value, lookups, seen)
            }
            Expression::Value(ValueOp::Case | ValueOp::Coalesce | ValueOp::LookupDemand, parts)
            | Expression::Native(NativeOp::Case { .. } | NativeOp::Coalesce, parts) => {
                // Later conditions/arms are conditional; their reads do not
                // establish demand before this branch is selected.
                if let Some(first) = parts.first() {
                    required(first, lookups, seen);
                }
            }
            Expression::Value(
                ValueOp::IsNull(_)
                | ValueOp::ShapeMatches(_)
                | ValueOp::IsUnit
                | ValueOp::IsProduct
                | ValueOp::TypeName,
                parts,
            ) if parts.first().is_some_and(|part| {
                part.physical() == crate::sql::scalar::PhysicalType::Variant
            }) =>
            {
                // Composite checks inspect presence, not tuple payloads. A
                // nullable reference's selecting witness still has to be read.
                fn presence(
                    sql: &Sql,
                    lookups: &mut std::collections::HashSet<Arc<Lookup>>,
                    seen: &mut std::collections::HashSet<*const Expression>,
                ) {
                    match sql.0.as_ref() {
                        Expression::Found(..) => required(sql, lookups, seen),
                        Expression::Alias { value, .. } | Expression::Shared(_, value) => {
                            presence(value, lookups, seen)
                        }
                        Expression::Value(ValueOp::Scalar { .. } | ValueOp::Identity(_), parts) => {
                            presence(&parts[0], lookups, seen)
                        }
                        Expression::Value(ValueOp::Case | ValueOp::Coalesce, parts)
                        | Expression::Native(NativeOp::Case { .. } | NativeOp::Coalesce, parts) => {
                            if let Some(first) = parts.first() {
                                required(first, lookups, seen);
                            }
                        }
                        _ => {} // A constructed tuple is a fact even with null fields.
                    }
                }
                presence(&parts[0], lookups, seen);
            }
            Expression::Native(_, parts) | Expression::Value(_, parts) => {
                for part in parts {
                    required(part, lookups, seen);
                }
            }
            _ => {}
        }
    }
    let needs_lookup_guard = if sql.has_fallible_lookup() {
        let mut demanded = std::collections::HashSet::new();
        required(
            condition,
            &mut demanded,
            &mut std::collections::HashSet::new(),
        );
        let mut conditional = false;
        sql.visit_lookups(&mut |lookup| {
            conditional |= lookup.has_fallible_probe() && !demanded.contains(lookup);
        });
        conditional
    } else {
        false
    };
    let sql = if guard_components {
        guard_scalar_components(sql, condition)
    } else {
        sql.clone()
    };
    if needs_lookup_guard {
        Sql::value(ValueOp::LookupDemand, [sql, condition.clone()])
    } else {
        sql
    }
}

fn guard_scalar_components(sql: &Sql, condition: &Sql) -> Sql {
    let mut demanded_components = std::collections::HashSet::new();
    condition.visit_shared(&mut std::collections::HashSet::new(), &mut |key, _| {
        if matches!(key, SharedKey::Component(_)) {
            demanded_components.insert(key);
        }
    });
    sql.rewrite_local(&mut |original, node| {
        if let (Expression::Shared(key, before), Expression::Shared(_, after)) =
            (original.0.as_ref(), node.0.as_ref())
        {
            let identity = match key {
                SharedKey::Planned(key) => Some((*key, condition.clone())),
                SharedKey::GuardedPlanned(key, previous) => Some((
                    *key,
                    Sql::case([(condition.clone(), previous.clone())], Sql::bool(false)),
                )),
                _ => None,
            };
            if let Some((key, condition)) = identity.filter(|_| before != after) {
                return Some(
                    after
                        .clone()
                        .marked(SharedKey::GuardedPlanned(key, condition)),
                );
            }
        }
        if let Expression::Shared(key @ SharedKey::Component(_), value) = node.0.as_ref() {
            // A component used to select this branch is already demanded.
            // Total components can also be evaluated before selection.
            if value.local_failure() && !demanded_components.contains(key) {
                return Some(value.clone().component(Some(condition)));
            }
        }
        None
    })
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
    fn a_component_demanded_by_the_condition_keeps_its_definition() {
        let raw = Sql::column("r", "code", PhysicalType::Text, false);
        let value = scalar::recover(&raw, PhysicalType::Text, PhysicalType::Decimal)
            .unwrap()
            .component(None);
        assert_eq!(guard_sql(&value, &value.clone().is_null(true)), value);
    }

    #[test]
    fn a_lookup_demanded_by_the_condition_keeps_its_original_probe() {
        let probe = Sql::binary(
            crate::formula::Operator::Add,
            Sql::column("r", "id", PhysicalType::Int, false),
            Sql::int(1),
            true,
        );
        let lookup = Lookup::equal(
            crate::sql::relation::RelationRef::Cte("users".into()),
            probe,
            "id",
            false,
            "q",
        );
        let witness = Sql::found(&lookup, "id", PhysicalType::Int).is_null(true);
        let name = Sql::found(&lookup, "name", PhysicalType::Text);
        assert_eq!(guard_sql(&name, &witness), name);
    }

    #[test]
    fn a_composite_lookup_witness_keeps_its_original_probe() {
        let probe = Sql::binary(
            crate::formula::Operator::Add,
            Sql::column("r", "id", PhysicalType::Int, false),
            Sql::int(1),
            true,
        );
        let lookup = Lookup::equal(
            crate::sql::relation::RelationRef::Cte("users".into()),
            probe,
            "id",
            false,
            "q",
        );
        let name = Sql::found(&lookup, "name", PhysicalType::Text);
        let found = Sql::found(&lookup, "id", PhysicalType::Int);
        let product = Sql::case(
            [(found.clone().is_null(true), Sql::product([found]))],
            Sql::null(),
        );
        assert_eq!(guard_sql(&name, &product.is_null(true)), name);
    }

    #[test]
    fn a_fallible_lookup_keeps_its_probe_and_records_the_use_condition() {
        let raw = Sql::column("r", "code", PhysicalType::Text, false);
        let probe = scalar::recover(&raw, PhysicalType::Text, PhysicalType::Decimal).unwrap();
        assert!(probe.local_failure());
        let lookup = Lookup::equal(
            crate::sql::relation::RelationRef::Cte("users".into()),
            probe,
            "id",
            false,
            "q",
        );
        let name = Sql::found(&lookup, "name", PhysicalType::Text);
        let condition = raw.is_null(true);
        assert_eq!(
            guard_sql(&name, &condition),
            Sql::value(ValueOp::LookupDemand, [name, condition.clone().component(None)])
        );
    }
}

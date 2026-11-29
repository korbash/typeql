//! Lookups as value nodes (architecture §3.10, «Соединения»): a column of
//! the row of another relation found by keys is a scalar node that names
//! the lookup. A pass over each select turns the distinct lookups it reads
//! into joins: equal lookups (relation, kind and every key) are one join.
use super::*;

/// The row of `relation` that a fact of the select finds.
#[derive(Debug)]
pub(in crate::sql) struct Lookup {
    pub(in crate::sql) relation: RelationRef,
    pub(in crate::sql) kind: LookupKind,
    /// The prefix of the alias the join gets.
    pub(in crate::sql) hint: &'static str,
}

// Alias hints affect spelling only; lookup identity is its relation and
// complete matching operation.
impl PartialEq for Lookup {
    fn eq(&self, other: &Self) -> bool {
        (self.relation.clone(), &self.kind) == (other.relation.clone(), &other.kind)
    }
}
impl Eq for Lookup {}
impl std::hash::Hash for Lookup {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&(&self.relation, &self.kind), state);
    }
}
impl PartialOrd for Lookup {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Lookup {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (&self.relation, &self.kind).cmp(&(&other.relation, &other.kind))
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum LookupKind {
    /// The row whose columns equal the keys: a left join, or an inner join
    /// where every fact has a row (a table that stores the whole set).
    Keys { keys: Vec<JoinKey>, inner: bool },
    /// The one row of a relation without keys (a total over all facts).
    Single,
    /// The observation at the latest key at or before the probe (or the
    /// earliest later one with `next`).
    Temporal { probe: Sql, next: bool },
}

impl Lookup {
    /// The row whose `column` equals `probe` (a left join; an inner join
    /// with `inner`, where every fact has a row).
    pub(in crate::sql) fn equal(
        relation: RelationRef,
        probe: Sql,
        column: &str,
        inner: bool,
        hint: &'static str,
    ) -> Arc<Self> {
        Arc::new(Self {
            relation,
            kind: LookupKind::Keys {
                keys: vec![JoinKey {
                    probe,
                    column: column.into(),
                    null_safe: false,
                }],
                inner,
            },
            hint,
        })
    }

    pub(in crate::sql) fn keys(
        relation: RelationRef,
        keys: Vec<JoinKey>,
        hint: &'static str,
    ) -> Arc<Self> {
        Arc::new(Self {
            relation,
            kind: LookupKind::Keys { keys, inner: false },
            hint,
        })
    }

    fn probes(&self) -> Vec<&Sql> {
        match &self.kind {
            LookupKind::Keys { keys, .. } => keys.iter().map(|key| &key.probe).collect(),
            LookupKind::Single => Vec::new(),
            LookupKind::Temporal { probe, .. } => vec![probe],
        }
    }

    pub(in crate::sql) fn may_raise(&self) -> bool {
        self.probes().into_iter().any(Sql::may_raise)
    }

    /// The same lookup with every key probe rewritten.
    pub(in crate::sql) fn map_probes(&self, map: &mut dyn FnMut(&Sql) -> Sql) -> Arc<Self> {
        let kind = match &self.kind {
            LookupKind::Keys { keys, inner } => LookupKind::Keys {
                keys: keys
                    .iter()
                    .map(|key| JoinKey {
                        probe: map(&key.probe),
                        column: key.column.clone(),
                        null_safe: key.null_safe,
                    })
                    .collect(),
                inner: *inner,
            },
            LookupKind::Single => LookupKind::Single,
            LookupKind::Temporal { probe, next } => LookupKind::Temporal {
                probe: map(probe),
                next: *next,
            },
        };
        Arc::new(Self {
            relation: self.relation.clone(),
            kind,
            hint: self.hint,
        })
    }

    pub(in crate::sql) fn visit_probes(&self, visit: &mut dyn FnMut(&Sql)) {
        for probe in self.probes() {
            visit(probe);
        }
    }
}

impl Sql {
    /// The column `name` of the row `lookup` finds; null where none is found.
    pub(in crate::sql) fn found(lookup: &Arc<Lookup>, name: &str, physical: PhysicalType) -> Self {
        Self::new(Expression::Found(
            lookup.clone(),
            ColumnRef {
                relation: String::new(),
                name: name.into(),
                physical,
                nullable: true,
            },
        ))
    }

    /// The lookups this value reads, innermost first.
    pub(in crate::sql) fn visit_lookups(&self, visit: &mut dyn FnMut(&Arc<Lookup>)) {
        fn walk(
            value: &Sql,
            visit: &mut dyn FnMut(&Arc<Lookup>),
            seen: &mut HashSet<*const Expression>,
        ) {
            if !seen.insert(Arc::as_ptr(&value.0)) {
                return;
            }
            match value.0.as_ref() {
                Expression::Found(lookup, _) => {
                    lookup.visit_probes(&mut |probe| walk(probe, visit, seen));
                    visit(lookup);
                }
                Expression::Alias { value, .. }
                | Expression::GroupAggregate(value)
                | Expression::Shared(_, value) => walk(value, visit, seen),
                Expression::Value(_, parts) | Expression::Native(_, parts) => {
                    for part in parts {
                        walk(part, visit, seen);
                    }
                }
                _ => {}
            }
        }
        walk(self, visit, &mut HashSet::new());
    }

    /// Whether the value reads the row of some lookup.
    pub(in crate::sql) fn reads_lookup(&self) -> bool {
        let mut found = false;
        self.visit_lookups(&mut |_| found = true);
        found
    }

    /// The value with every node rewritten bottom up by `map` (which returns
    /// `None` to keep a node), the probes of lookups included.
    pub(in crate::sql) fn rewrite(&self, map: &mut dyn FnMut(&Sql) -> Option<Sql>) -> Sql {
        fn walk(
            value: &Sql,
            map: &mut dyn FnMut(&Sql) -> Option<Sql>,
            memo: &mut HashMap<*const Expression, Sql>,
        ) -> Sql {
            let address = Arc::as_ptr(&value.0);
            if let Some(known) = memo.get(&address) {
                return known.clone();
            }
            let rebuilt = match value.0.as_ref() {
                Expression::Found(lookup, column) => {
                    let lookup = lookup.map_probes(&mut |probe| walk(probe, map, memo));
                    Sql::new(Expression::Found(lookup, column.clone()))
                }
                Expression::Alias { name, value } => walk(value, map, memo).aliased(name),
                Expression::Shared(key, value) => walk(value, map, memo).shared(*key),
                Expression::GroupAggregate(value) => walk(value, map, memo).group_aggregate(),
                Expression::Value(op, parts) => {
                    Sql::value(*op, parts.iter().map(|part| walk(part, map, memo)))
                }
                Expression::Native(op, parts) => {
                    Sql::native(*op, parts.iter().map(|part| walk(part, map, memo)))
                }
                _ => value.clone(),
            };
            let rebuilt = if rebuilt == *value {
                value.clone()
            } else {
                rebuilt
            };
            let result = map(&rebuilt).unwrap_or(rebuilt);
            memo.insert(address, result.clone());
            result
        }
        walk(self, map, &mut HashMap::new())
    }
}

/// A presence test that only restates where the value is null:
/// `CASE WHEN x IS NOT NULL THEN y END` is `y` when `y` is `x`, or when `x`
/// is a key column of the row a lookup finds and `y` a column of that row
/// (null wherever no row is found).
pub(in crate::sql) fn without_redundant_presence(value: &Sql) -> Sql {
    fn bare(value: &Sql) -> &Sql {
        match value.0.as_ref() {
            Expression::Shared(_, inner) => bare(inner),
            Expression::Value(ValueOp::Scalar { .. }, parts) => bare(&parts[0]),
            _ => value,
        }
    }
    value.rewrite(&mut |node| {
        let Expression::Value(ValueOp::Case, arms) = node.0.as_ref() else {
            return None;
        };
        let [test, then, otherwise] = arms.as_slice() else {
            return None;
        };
        if !otherwise.is_literal_null() {
            return None;
        }
        let Expression::Value(ValueOp::IsNull(true), tested) = bare(test).0.as_ref() else {
            return None;
        };
        let (tested, then_bare) = (bare(&tested[0]), bare(then));
        let redundant = tested == then_bare
            || match tested.0.as_ref() {
                Expression::Found(lookup, key) => {
                    matches!(&lookup.kind, LookupKind::Keys { keys, .. }
                        if keys.iter().any(|joined| joined.column == key.name && !joined.null_safe))
                        && null_without(then, lookup)
                }
                _ => false,
            };
        (redundant && then.physical() == node.physical()).then(|| then.clone())
    })
}

/// Whether `value` is null wherever `lookup` finds no row: a column of that
/// row, a column of a row found by a key that is null then, or a choice of
/// such values.
fn null_without(value: &Sql, lookup: &Arc<Lookup>) -> bool {
    match value.0.as_ref() {
        Expression::Shared(_, inner) | Expression::Alias { value: inner, .. } => {
            null_without(inner, lookup)
        }
        Expression::Value(ValueOp::Scalar { .. }, parts) => null_without(&parts[0], lookup),
        Expression::Value(ValueOp::Case, arms) => arms
            .iter()
            .skip(1)
            .step_by(2)
            .chain(arms.last())
            .all(|result| result.is_literal_null() || null_without(result, lookup)),
        Expression::Found(found, _) => {
            found == lookup
                || matches!(&found.kind, LookupKind::Keys { keys, .. }
                    if keys.iter().any(|key| !key.null_safe && null_without(&key.probe, lookup)))
        }
        _ => value.is_literal_null(),
    }
}

/// The select with every lookup its expressions read joined once: each
/// distinct lookup becomes a join after the joins its keys read, and its
/// columns become columns of that join.
pub(in crate::sql) fn hoist_lookups(
    mut select: Select,
    alias: &mut dyn FnMut(&str) -> String,
) -> Select {
    let mut joined = HashMap::<Arc<Lookup>, String>::new();
    let mut joins = Vec::new();
    fn resolve(
        value: &Sql,
        joined: &mut HashMap<Arc<Lookup>, String>,
        joins: &mut Vec<JoinClause>,
        alias: &mut dyn FnMut(&str) -> String,
    ) -> Sql {
        if !value.reads_lookup() {
            return value.clone();
        }
        value.rewrite(&mut |node| {
            let Expression::Found(lookup, column) = node.0.as_ref() else {
                return None;
            };
            let name = match joined.get(lookup) {
                Some(name) => name.clone(),
                None => {
                    // The probes were resolved bottom up already.
                    let name = alias(lookup.hint);
                    let target = From::aliased(lookup.relation.clone(), &name);
                    joins.push(match &lookup.kind {
                        LookupKind::Keys { keys, inner } => JoinClause::Equal {
                            target,
                            keys: keys.clone(),
                            inner: *inner,
                        },
                        LookupKind::Single => JoinClause::Cross(target),
                        LookupKind::Temporal { probe, next } => JoinClause::Temporal {
                            target,
                            probe: probe.clone(),
                            fallback: if *next {
                                crate::formula::AsofFallback::Next
                            } else {
                                crate::formula::AsofFallback::None
                            },
                        },
                    });
                    joined.insert(lookup.clone(), name.clone());
                    name
                }
            };
            Some(Sql::column(
                &name,
                &column.name,
                column.physical,
                column.nullable,
            ))
        })
    }
    select.expressions_mut(|value| {
        let simplified = without_redundant_presence(value);
        *value = resolve(&simplified, &mut joined, &mut joins, alias);
    });
    select.joins.extend(joins);
    select
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_lookups_with_different_hints_share_one_join() {
        let relation = RelationRef::Cte("target".into());
        let first = Lookup::equal(relation.clone(), Sql::int(1), "id", false, "left_");
        let second = Lookup::equal(relation, Sql::int(1), "id", false, "right_");
        let mut select = Select::new(vec![
            Sql::found(&first, "a", PhysicalType::Text),
            Sql::found(&second, "b", PhysicalType::Text),
        ]);
        select.from = Some(From::aliased(RelationRef::Cte("input".into()), "i"));
        let mut count = 0;
        let joined = hoist_lookups(select, &mut |_| {
            count += 1;
            format!("q{count}")
        });
        assert_eq!(joined.joins.len(), 1);
    }
    #[test]
    fn presence_is_removed_only_when_the_result_is_null_without_the_row() {
        let lookup = Lookup::equal(
            RelationRef::Cte("target".into()),
            Sql::int(1),
            "id",
            false,
            "q",
        );
        let key = Sql::found(&lookup, "id", PhysicalType::Int);
        let value = Sql::found(&lookup, "value", PhysicalType::Text);
        assert!(null_without(&value, &lookup));
        assert!(!null_without(&Sql::text("constant"), &lookup));
        assert_eq!(
            without_redundant_presence(&Sql::case(
                [(key.clone().is_null(true), value.clone())],
                Sql::null()
            )),
            value
        );
        let constant = Sql::case([(key.is_null(true), Sql::text("constant"))], Sql::null());
        assert_eq!(without_redundant_presence(&constant), constant);
    }
}

//! Conditions of pairs (sql-generation.md §7.2, «Условие пары»). A select
//! pairs relations with `CROSS JOIN` and states what holds for its pairs in
//! `WHERE`. A conjunct that reads the relation of an inner pairing and a
//! relation bound before it is the condition of that pairing: it moves to
//! `INNER JOIN … ON`. A conjunct of one relation stays in `WHERE`. For inner
//! joins a conjunct in `ON` and in `WHERE` select the same rows, so the rows
//! never change; the decision is made here once, after simplification, and
//! the printer only prints it.
use super::*;

pub(super) fn pair_conditions(ctes: Vec<(String, Query)>, output: Query) -> (Vec<(String, Query)>, Query) {
    let rewrite = |query: &Query| query.rewrite_selects(&mut |select| on_conditions(select).query());
    let ctes = ctes.into_iter().map(|(name, query)| {
        let query = rewrite(&query);
        (name, query)
    }).collect();
    (ctes, rewrite(&output))
}

fn on_conditions(mut select: Select) -> Select {
    let pairs = |join: &JoinClause| matches!(join, JoinClause::Cross(_) | JoinClause::Role(_));
    if !select.joins.iter().any(pairs) {
        return select;
    }
    // The position of each bound relation: FROM is 0, the n-th join is n.
    let name = |from: &From| match (&from.alias, &from.relation) {
        (Some(alias), _) => Some(alias.clone()),
        (None, RelationRef::Cte(name) | RelationRef::Table(name)) => Some(name.clone()),
        (None, RelationRef::Batches(_) | RelationRef::Flatten(_)) => None,
    };
    let positions = select.from.iter().map(|from| (from, 0))
        .chain(select.joins.iter().enumerate().map(|(index, join)| (join.target(), index + 1)))
        .filter_map(|(from, position)| Some((name(from)?, position)))
        .collect::<HashMap<_, _>>();
    let mut conditions = vec![Vec::new(); select.joins.len()];
    for clause in &mut select.clauses {
        let Clause::Where(parts) = clause else { continue };
        parts.retain(|part| {
            let mut read = Vec::new();
            let mut outer = false;
            part.visit_columns(&mut |column| match positions.get(&column.relation) {
                Some(position) => read.push(*position),
                None => outer = true,
            });
            let (Some(&first), Some(&last)) = (read.iter().min(), read.iter().max()) else { return true };
            if outer || first == last || last == 0 || !pairs(&select.joins[last - 1]) {
                return true;
            }
            conditions[last - 1].push(part.clone());
            false
        });
    }
    select.clauses.retain(|clause| !matches!(clause, Clause::Where(parts) if parts.is_empty()));
    for (join, condition) in select.joins.iter_mut().zip(conditions) {
        if condition.is_empty() {
            continue;
        }
        if let JoinClause::Cross(target) | JoinClause::Role(target) = join {
            *join = JoinClause::On { target: target.clone(), condition };
        }
    }
    select
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(relation: &str, name: &str) -> Sql {
        Sql::column(relation, name, PhysicalType::Int, false)
    }

    fn paired(conditions: Vec<Sql>) -> Select {
        let mut select = Select::new(vec![column("a", "k").aliased("k")]);
        select.from = Some(From::aliased(RelationRef::Table("t".into()), "a"));
        select.joins.push(JoinClause::Role(From::aliased(RelationRef::Table("u".into()), "b")));
        select.clauses.push(Clause::Where(conditions));
        select
    }

    #[test]
    fn a_condition_of_both_sides_is_the_condition_of_the_pairing() {
        let both = Sql::binary(Operator::Equal, column("a", "s"), column("b", "s"), false);
        let below = Sql::binary(Operator::Less, column("a", "at"), column("b", "at"), false);
        let one = Sql::binary(Operator::Equal, column("a", "k"), Sql::int(1), false);
        let select = on_conditions(paired(vec![both.clone(), one.clone(), below.clone()]));
        assert_eq!(select.joins, vec![JoinClause::On {
            target: From::aliased(RelationRef::Table("u".into()), "b"),
            condition: vec![both, below],
        }]);
        assert_eq!(select.clauses, vec![Clause::Where(vec![one])]);
    }

    #[test]
    fn a_pair_without_a_condition_of_both_sides_stays_a_cross_join() {
        let one = Sql::binary(Operator::Equal, column("b", "k"), Sql::int(1), false);
        let select = paired(vec![one]);
        assert_eq!(on_conditions(select.clone()), select);
    }
}

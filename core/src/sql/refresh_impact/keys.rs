//! The only deduplication here is of *keys*. Projection keeps a row for
//! each input fact, including facts whose observation is NULL.
use super::{Candidates, Column, Ctes, PhysicalType, Query, RelationRef};
use crate::sql::{
    relation::{Binary, Clause, From, JoinClause, JoinKey, Select, Unary},
    Sql,
};

pub(super) type Columns = Vec<Column>;

#[derive(Clone)]
pub(super) struct Key(pub Columns);

/// Old and new contributions, aligned on an injective input identity.
pub(super) enum Pair {
    Comparable {
        sides: [RelationRef; 2],
        conditions: Columns,
    },
    Complete([RelationRef; 2]),
}

fn column(alias: &str, (name, _, kind): &Column) -> Sql {
    Sql::column(alias, name, *kind, true)
}

fn different(field: &Column) -> Sql {
    let equal = Sql::compare(
        Binary::SameObservation,
        column("a", field),
        column("b", field),
        true,
    );
    Sql::unary(Unary::Not, equal, true)
}

pub(super) fn save(ctes: &mut Ctes, label: &str, query: Query) -> RelationRef {
    let name = format!("__impact_{label}_{}", ctes.len());
    ctes.push((name.clone(), query));
    RelationRef::Cte(name)
}

impl Key {
    pub fn names(&self) -> Vec<String> {
        self.0.iter().map(|(name, ..)| name.clone()).collect()
    }

    fn columns(&self, alias: &str) -> Vec<Sql> {
        self.0.iter().map(|c| column(alias, c)).collect()
    }

    fn select(&self, from: &RelationRef, alias: &str, names: &[String]) -> Select {
        let mut select = Select::new(
            self.columns(alias)
                .into_iter()
                .zip(names)
                .map(|(v, n)| v.aliased(n))
                .collect(),
        );
        select.from = Some(From::aliased(from.clone(), alias));
        select
    }

    fn join(&self, target: &Candidates, inner: bool) -> JoinClause {
        let keys = self
            .columns("a")
            .into_iter()
            .zip(&target.keys)
            .map(|(probe, name)| JoinKey {
                probe,
                column: name.clone(),
                null_safe: true,
            })
            .collect();
        JoinClause::Equal {
            target: From::aliased(target.relation.clone(), "b"),
            keys,
            inner,
        }
    }

    /// The input relation uses the keys of the physical change journal.
    /// Rename only after the caller has proved their logical correspondence.
    pub fn rename(&self, input: &Candidates) -> Query {
        let mut select = Select::new(
            self.0
                .iter()
                .zip(&input.keys)
                .map(|((name, _, kind), source)| {
                    Sql::column("a", source, *kind, true).aliased(name)
                })
                .collect(),
        );
        select.from = Some(From::aliased(input.relation.clone(), "a"));
        select.query()
    }

    /// A(r.g) includes both preimages even when r itself is immutable.
    pub fn preimage(&self, relation: &RelationRef, reference: &Key, changed: &Candidates) -> Query {
        let mut select = self.select(relation, "a", &self.names());
        select.joins.push(reference.join(changed, true));
        // A missing reference has no target fact. Scalar identities here
        // are total. A NULL tuple *component* would not justify this test.
        select.clauses.push(Clause::Where(vec![
            column("a", &reference.0[0]).is_null(true)
        ]));
        select.query()
    }

    pub fn union(&self, ctes: &mut Ctes, parts: Vec<Query>) -> Candidates {
        let relation = save(ctes, "sides", Query::union(parts, true));
        let keys = self.names();
        let mut select = self.select(&relation, "a", &keys);
        select.clauses.push(Clause::Group(self.columns("a")));
        Candidates {
            relation: save(ctes, "keys", select.query()),
            keys,
        }
    }

    pub fn merge(&self, ctes: &mut Ctes, a: &Candidates, b: &Candidates) -> Candidates {
        if a.relation == b.relation {
            return a.clone();
        }
        self.union(ctes, vec![self.rename(a), self.rename(b)])
    }
}

impl Pair {
    pub fn marked(
        ctes: &mut Ctes,
        sides: [RelationRef; 2],
        fields: &[Column],
        conditions: Columns,
    ) -> Self {
        let sides = sides.map(|side| {
            let mut select = Select::new(
                fields
                    .iter()
                    .map(|c| column("x", c).aliased(&c.0))
                    .chain([Sql::int(1).aliased("__exists")])
                    .collect(),
            );
            select.from = Some(From::aliased(side, "x"));
            save(ctes, "members", select.query())
        });
        Self::Comparable { sides, conditions }
    }

    /// Each direction emits the key of its *own* side. The outer join
    /// makes insertion and removal visible independently of nullable values.
    /// For an image also compare the group key, for a measure additionally
    /// compare its value. A fact count never depends on a measure.
    pub fn delta(
        &self,
        ctes: &mut Ctes,
        identity: &Key,
        target: &Key,
        group: Option<(&Key, bool)>,
        value: Option<&Column>,
    ) -> Candidates {
        let output = group.map_or(identity, |(key, _)| key);
        let mut predicates = Vec::new();
        if matches!(group, Some((_, true))) {
            predicates.push(column("a", &output.0[0]).is_null(true));
        }
        let (sides, conditions) = match self {
            Self::Comparable { sides, conditions } => (sides, Some(conditions)),
            Self::Complete(sides) => (sides, None),
        };
        if let Some(conditions) = conditions {
            let mut changed =
                vec![Sql::column("b", "__exists", PhysicalType::Int, true).is_null(false)];
            if let Some((key, _)) = group {
                changed.extend(key.0.iter().map(different));
            } else if value.is_none() {
                // Matching numeric keys identify one common fact. Re-evaluate
                // its stored key values if a formula can distinguish them.
                changed.extend(
                    identity
                        .0
                        .iter()
                        .filter(|c| c.2.has_numeric_classes())
                        .map(different),
                );
            }
            changed.extend(value.map(different));
            // Candidate scope includes applicability even for NULL -> NULL.
            // These columns never become target slots or journal values.
            changed.extend(conditions.iter().map(different));
            predicates.push(Sql::predicates(false, true, changed));
        }
        let sides = [0, 1].map(|i| {
            let mut select = output.select(&sides[i], "a", &target.names());
            if conditions.is_some() {
                let other = Candidates {
                    relation: sides[1 - i].clone(),
                    keys: identity.names(),
                };
                select.joins.push(identity.join(&other, false));
            }
            if !predicates.is_empty() {
                select.clauses.push(Clause::Where(predicates.clone()));
            }
            select.query()
        });
        target.union(ctes, sides.into())
    }
}

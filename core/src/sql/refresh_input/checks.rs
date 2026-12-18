//! Counterexample queries. No uniqueness, nullability or graph guarantees
//! are used as optimization facts while checking the guarantees themselves.
use super::*;

pub(super) fn count() -> Sql {
    Sql::call(Call::Count, [Sql::int(1)]).group_aggregate()
}

pub(super) fn violation(mut select: Select, problems: Vec<(Sql, Sql)>) -> Query {
    select.clauses.push(Clause::Where(vec![or(problems
        .iter()
        .map(|(bad, _)| bad.clone()))]));
    select.projection.insert(
        0,
        Sql::native_case(None, problems, None).aliased("violation"),
    );
    select.query()
}

impl Schema<'_> {
    pub(super) fn group_keys(&self, source: &str) -> Query {
        let mut output = self
            .keys()
            .map(|f| f.read("d").aliased(&f.slot))
            .collect::<Vec<_>>();
        output.push(count().aliased("copies"));
        let mut keys = read(source, "d", output);
        let group = self.keys().map(|f| f.read("d")).collect::<Vec<_>>();
        if !group.is_empty() {
            keys.clauses.push(Clause::Group(group));
        }
        keys.query()
    }

    pub(super) fn duplicates(&self) -> Query {
        let copies = col("k", "copies", P::Int);
        let mut output = vec![
            Sql::text("duplicate key").aliased("violation"),
            copies.clone(),
        ];
        output.extend(
            self.keys()
                .map(|f| f.read("k").aliased(&format!("key_{}", f.name))),
        );
        let mut select = read("keys", "k", output);
        select.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::Greater,
            copies,
            Sql::int(1),
            true,
        )]));
        select.query()
    }

    /// The adapter checks the declared input schema. SQLite additionally
    /// allows runtime storage classes different from the declared affinity.
    pub(super) fn valid_type(&self, value: Sql) -> Sql {
        if self.dialect == Dialect::Snowflake {
            return Sql::bool(true);
        }
        let kind = Sql::call(Call::Typeof, [value.clone()]);
        match value.physical() {
            P::Int => equal(kind, Sql::text("integer")),
            P::Bool => and([
                equal(kind, Sql::text("integer")),
                Sql::in_list(value, [Sql::int(0), Sql::int(1)], true),
            ]),
            P::Decimal | P::Double => and([
                Sql::in_list(kind, [Sql::text("integer"), Sql::text("real")], true),
                // SQLite stores infinity as REAL. Subtraction is exact for
                // all finite inputs, including i64::MIN, and NULL for ±Inf.
                equal(
                    Sql::binary(Operator::Subtract, &value, &value, true),
                    Sql::int(0),
                ),
            ]),
            P::Text | P::Date | P::Timestamp | P::Time => equal(kind, Sql::text("text")),
            P::Variant => equal(kind, Sql::text("text")),
        }
    }
}

//! Counterexample queries. No uniqueness, nullability or graph guarantees
//! are used as optimization facts while checking the guarantees themselves.
use super::*;

fn count() -> Sql {
    Sql::call(Call::Count, [Sql::int(1)]).group_aggregate()
}

fn violation(mut select: Select, problems: Vec<(Sql, Sql)>) -> Query {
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
    pub(super) fn counts(&self) -> Query {
        read(
            "delivery",
            "d",
            vec![
                count().aliased("rows"),
                Sql::native(NativeOp::DistinctCount, [col("d", "seq", P::Int)])
                    .group_aggregate()
                    .aliased("sequences"),
            ],
        )
        .query()
    }

    pub(super) fn sequence(&self, batch: &Batch) -> Query {
        let expected = Sql::int(batch.rows);
        let rows = col("c", "rows", P::Int);
        let sequences = col("c", "sequences", P::Int);
        violation(
            read(
                "counts",
                "c",
                vec![
                    Sql::int(batch.batch_id).aliased("batch"),
                    expected.clone().aliased("expected"),
                    rows.clone().aliased("actual"),
                    sequences.clone().aliased("sequences"),
                ],
            ),
            vec![
                (not(equal(expected.clone(), rows)), Sql::text("row count")),
                (
                    not(equal(expected, sequences)),
                    Sql::text("missing or duplicate _seq"),
                ),
            ],
        )
    }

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
    fn valid_type(&self, value: Sql) -> Sql {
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
            P::Decimal | P::Double => {
                Sql::in_list(kind, [Sql::text("integer"), Sql::text("real")], true)
            }
            P::Text | P::Date | P::Timestamp | P::Time => equal(kind, Sql::text("text")),
            P::Variant => Sql::bool(false),
        }
    }

    pub(super) fn values(&self, batch: Option<&Batch>) -> Query {
        let mut problems = Vec::new();
        let mut output = Vec::new();
        let update = if let Some(batch) = batch {
            let id = col("d", "batch", P::Int);
            let seq = col("d", "seq", P::Int);
            let op = col("d", "op", P::Text);
            output.extend([id.clone(), seq.clone(), op.clone()]);
            problems.push((not(self.valid_type(id)), Sql::text("invalid _batch_id")));
            let in_range = and([
                self.valid_type(seq.clone()),
                exists(seq.clone()),
                Sql::binary(Operator::Greater, seq.clone(), Sql::int(0), true),
                Sql::binary(Operator::LessEqual, seq, Sql::int(batch.rows), true),
            ]);
            problems.push((not(in_range), Sql::text("invalid _seq")));
            let update = equal(op.clone(), Sql::text("update"));
            let valid_op = match batch.kind {
                BatchKind::Snapshot => update.clone(),
                BatchKind::Delta => or([update.clone(), equal(op, Sql::text("delete"))]),
            };
            problems.push((not(valid_op), Sql::text("invalid _op")));
            update
        } else {
            Sql::bool(true)
        };

        for f in &self.fields {
            let value = f.read("d");
            output.push(value.clone().aliased(&format!("new_{}", f.name)));
            let active = if f.key {
                Sql::bool(true)
            } else {
                update.clone()
            };
            if !f.nullable {
                problems.push((
                    and([active.clone(), missing(value.clone())]),
                    Sql::text(format!("missing {}", f.name)),
                ));
            }
            problems.push((
                and([
                    active,
                    exists(value.clone()),
                    not(self.valid_type(value.clone())),
                ]),
                Sql::text(format!("invalid type for {}", f.name)),
            ));
            // A breaking correction still has to land on an admitted vertex,
            // even if this particular operation will be overwritten later.
            if let Some(Mutation::Graph(graph)) = self.contract.mutable.get(f.name) {
                let known = or(graph.keys().map(|v| equal(value.clone(), Sql::text(v))));
                problems.push((
                    and([update.clone(), not(known)]),
                    Sql::text(format!("unknown vertex for {}", f.name)),
                ));
            }
        }
        violation(
            read(
                if batch.is_some() {
                    "delivery"
                } else {
                    "baseline"
                },
                "d",
                output,
            ),
            problems,
        )
    }

    pub(super) fn transitions(&self, batch: &Batch) -> Result<Option<Query>> {
        // A snapshot cannot tell a continuous row from a delete followed by
        // a new presence of the same key. Via absence every admitted state
        // is reachable. The value, key and reference checks are independent.
        if self.contract.allow_delete && batch.kind == BatchKind::Snapshot {
            return Ok(None);
        }
        let was = col("p", "was", P::Bool);
        let is = col("p", "present", P::Bool);
        let mut output = vec![
            Sql::int(batch.batch_id).aliased("batch"),
            col("p", "seq", P::Int),
            was.clone().aliased("was_present"),
            is.clone().aliased("is_present"),
        ];
        let mut problems = Vec::new();
        if !self.contract.allow_delete {
            problems.push((
                and([was.clone(), not(is.clone())]),
                Sql::text("delete forbidden"),
            ));
        }
        let common = and([was, is]);
        for f in &self.fields {
            let old = col("p", &f.previous(), f.carrier);
            let new = f.read("p");
            output.push(old.clone().aliased(&format!("old_{}", f.name)));
            output.push(new.clone().aliased(&format!("new_{}", f.name)));
            if f.key {
                continue;
            }
            let changed = and([common.clone(), not(equal(old.clone(), new.clone()))]);
            match self.contract.mutable.get(f.name) {
                Some(Mutation::Any) => {}
                None => problems.push((changed, Sql::text(format!("immutable {}", f.name)))),
                Some(Mutation::Graph(graph)) => {
                    let closure;
                    let (edges, rule) = match batch.kind {
                        BatchKind::Delta => (graph, "forbidden edge"),
                        BatchKind::Snapshot => {
                            closure = reachable(graph)?;
                            (&closure, "unreachable state")
                        }
                    };
                    let allowed =
                        or(edges
                            .iter()
                            .filter(|(_, to)| !to.is_empty())
                            .map(|(from, to)| {
                                and([
                                    equal(old.clone(), Sql::text(from)),
                                    Sql::in_list(new.clone(), to.iter().map(Sql::text), true),
                                ])
                            }));
                    problems.push((
                        and([changed, not(allowed)]),
                        Sql::text(format!("{rule} for {}", f.name)),
                    ));
                }
            }
        }
        Ok((!problems.is_empty()).then(|| violation(read("pairs", "p", output), problems)))
    }
}

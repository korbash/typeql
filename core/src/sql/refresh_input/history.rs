//! A delivery contains an unordered bag of immutable states across *all*
//! of its parts. No revision, including a tombstone, overwrites another.
use super::checks::{count, violation};
use super::*;
use std::collections::BTreeSet;
use typeql_protocol::refresh::HistoryContract;

pub(crate) fn history_ingest(
    schema: &Schema<'_>,
    batch: &Batch,
    generation: &str,
) -> Result<Vec<Job>> {
    let layout = schema
        .source
        .as_ref()
        .and_then(|s| s.definition.history.as_ref())
        .ok_or("missing published history contract")?;
    relation::with_interning(|| History::new(schema, layout)?.ingest(batch, generation))
}

/// Re-check the entire staged archive after changing a definition, even
/// when the first observation under the new contract will be a snapshot.
pub(crate) fn validate_history(schema: &Schema<'_>) -> Result<Vec<Job>> {
    let layout = schema
        .source
        .as_ref()
        .and_then(|s| s.definition.history.as_ref())
        .ok_or("missing published history contract")?;
    relation::with_interning(|| {
        let history = History::new(schema, layout)?;
        let mut ctes = vec![("baseline".into(), schema.baseline(None))];
        let mut jobs = Vec::new();
        for (name, query) in [
            ("values", history.values(None)?),
            ("keys", schema.duplicates()),
        ] {
            if name == "keys" {
                ctes.push(("keys".into(), schema.group_keys("baseline")));
            }
            jobs.push(Job {
                id: format!("state_{name}"),
                role: JobRole::Check,
                sql: relation::print_for(&ctes, &query, schema.dialect)?,
            });
        }
        Ok(jobs)
    })
}

struct History<'s, 'a> {
    schema: &'s Schema<'a>,
    layout: &'s HistoryContract,
    batch_columns: BTreeSet<String>,
}

impl<'s, 'a> History<'s, 'a> {
    fn new(schema: &'s Schema<'a>, layout: &'s HistoryContract) -> Result<Self> {
        let mut batch_columns =
            BTreeSet::from([layout.generation.clone(), layout.batch_id.clone()]);
        // A second binding of either metadata projection also refers to
        // the first delivery; its incoming value belongs to the new batch.
        if let Some(source) = &schema.source {
            for (name, path) in fact_predicate::history::paths(source.store, &source.rows)? {
                if path.first().is_some_and(|head| head == "batch") {
                    batch_columns.insert(name);
                }
            }
        }
        let history = Self {
            schema,
            layout,
            batch_columns,
        };
        for name in layout.key.iter().chain([
            &layout.revision,
            &layout.generation,
            &layout.batch_id,
            &layout.version,
        ]) {
            history.field(name)?;
        }
        if layout.key.is_empty()
            || schema.keys().count() != layout.key.len() + 1
            || schema
                .keys()
                .any(|f| f.name != layout.revision && !layout.key.iter().any(|k| k == f.name))
        {
            return Err("history key must contain the complete ID and revision".into());
        }
        Ok(history)
    }

    fn field(&self, name: &str) -> Result<&Field<'a>> {
        self.schema
            .fields
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| format!("unbound history column {name}").into())
    }

    fn ids(&self) -> impl Iterator<Item = &Field<'a>> + '_ {
        let revision = self.layout.revision.as_str();
        self.schema.keys().filter(move |f| f.name != revision)
    }

    fn values(&self, delivery: Option<(&Batch, &str)>) -> Result<Query> {
        let schema = self.schema;
        let h = self.layout;
        let value = |name: &str| -> Result<Sql> { Ok(self.field(name)?.read("d")) };
        let mut output = Vec::new();
        let mut problems = Vec::new();
        if let Some((batch, generation)) = delivery {
            let id = col("d", "batch", P::Int);
            let expected = Sql::int(batch.batch_id);
            output.push(id.clone());
            problems.push((
                not(and([
                    schema.valid_type(id.clone()),
                    equal(id, expected.clone()),
                ])),
                Sql::text("invalid _batch_id"),
            ));
            problems.push((
                not(and([
                    equal(value(&h.generation)?, Sql::text(generation)),
                    equal(value(&h.batch_id)?, expected),
                ])),
                Sql::text("wrong first batch for incoming state"),
            ));
        }
        for f in &schema.fields {
            let raw = f.read("d");
            output.push(raw.clone().aliased(&format!("new_{}", f.name)));
            problems.push((
                and([exists(raw.clone()), not(schema.valid_type(raw))]),
                Sql::text(format!("invalid type for {}", f.name)),
            ));
        }
        let obligations = match &schema.source {
            Some(source) => {
                fact_predicate::history_violations(source.store, &source.rows, h, true, value)?
            }
            #[cfg(test)]
            None => fact_predicate::history::shape(h, value)?,
            #[cfg(not(test))]
            None => return Err("missing history projections".into()),
        };
        problems.extend(
            obligations
                .into_iter()
                .map(|(bad, _, msg)| (bad, Sql::text(msg))),
        );
        let rows = if delivery.is_some() {
            "delivery"
        } else {
            "baseline"
        };
        Ok(violation(read(rows, "d", output), problems))
    }

    // Repeated rows are forbidden even when the version, revision and all
    // values agree. This check must see the original bag of rows.
    fn snapshot_keys(&self) -> (Query, Query) {
        let keys = self.ids().map(|f| f.read("d")).collect::<Vec<_>>();
        let mut output = self
            .ids()
            .map(|f| f.read("d").aliased(&f.slot))
            .collect::<Vec<_>>();
        output.push(count().aliased("copies"));
        let mut groups = read("delivery", "d", output);
        groups.clauses.push(Clause::Group(keys));
        let copies = col("g", "copies", P::Int);
        let mut keys = vec![
            Sql::text("duplicate snapshot key").aliased("violation"),
            copies.clone(),
        ];
        keys.extend(
            self.ids()
                .map(|f| f.read("g").aliased(&format!("key_{}", f.name))),
        );
        let mut invalid = read("snapshot_keys", "g", keys);
        invalid.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::Greater,
            copies,
            Sql::int(1),
            true,
        )]));
        (groups.query(), invalid.query())
    }

    // A snapshot certifies a tip for every known ID, including deleted IDs.
    // Testing against every earlier revision is equivalent to testing the
    // maximum, and never needs to construct the current (live) projection.
    fn snapshot_coverage(&self) -> Result<Query> {
        let revision = self.field(&self.layout.revision)?;
        let prior = revision.read("s");
        let incoming = revision.read("d");
        let mut output = vec![
            prior.clone().aliased("prior_revision"),
            incoming.clone().aliased("snapshot_revision"),
        ];
        output.extend(
            self.ids()
                .map(|f| f.read("s").aliased(&format!("key_{}", f.name))),
        );
        let mut select = read("baseline", "s", output);
        let keys = self
            .ids()
            .map(|f| JoinKey {
                probe: f.read("s"),
                column: f.slot.clone(),
                null_safe: false,
            })
            .collect();
        select.joins.push(JoinClause::keys(
            RelationRef::Cte("delivery".into()),
            "d",
            keys,
        ));
        Ok(violation(
            select,
            vec![
                (
                    missing(col("d", "witness", P::Int)),
                    Sql::text("snapshot omits known key"),
                ),
                (
                    Sql::binary(Operator::Less, incoming, prior, true),
                    Sql::text("snapshot revision regressed"),
                ),
            ],
        ))
    }

    // Group only equivalent typed observations. Equal numbers
    // in different SQLite storage classes have different string projections.
    // Grouping on the key alone would conceal contradictory repetitions.
    fn observations(&self) -> Query {
        let mut group = Vec::new();
        let mut output = vec![Sql::int(1).aliased("witness")];
        for f in &self.schema.fields {
            let value = f.read("d");
            output.push(value.clone().aliased(&f.slot));
            if self.schema.dialect == Dialect::Sqlite && f.carrier.has_numeric_classes() {
                group.push(Sql::call(Call::Typeof, [value.clone()]));
            }
            group.push(value);
        }
        let mut select = read("delivery", "d", output);
        select.clauses.push(Clause::Group(group));
        select.query()
    }

    fn conflicts(&self, previous: &str) -> Result<Query> {
        let h = self.layout;
        let mut output = vec![Sql::text(format!(
            "{}.{}",
            self.schema.contract.input.database, self.schema.contract.input.table
        ))
        .aliased("source")];
        let mut problems = Vec::new();
        let generation = self.field(&h.generation)?.read("p");
        let first = self.field(&h.batch_id)?.read("p");
        if previous == "baseline" {
            problems.push((
                or([
                    missing(generation.clone()),
                    equal(generation.clone(), Sql::text("")),
                    missing(first.clone()),
                    Sql::binary(Operator::Less, first.clone(), Sql::int(1), true),
                    and([
                        equal(generation, self.field(&h.generation)?.read("d")),
                        Sql::binary(
                            Operator::GreaterEqual,
                            first,
                            self.field(&h.batch_id)?.read("d"),
                            true,
                        ),
                    ]),
                ]),
                Sql::text("missing first batch evidence"),
            ));
        }
        // Keep both first-batch references in the counterexample, but do
        // not treat redelivery under a different number as a value change.
        for f in &self.schema.fields {
            let prior = f.read("p");
            let new = f.read("d");
            output.push(prior.clone().aliased(&format!("old_{}", f.name)));
            output.push(new.clone().aliased(&format!("new_{}", f.name)));
            if !self.batch_columns.contains(f.name) {
                problems.push((
                    different(prior, new),
                    Sql::text(format!("revision conflict for {}", f.name)),
                ));
            }
        }
        let mut select = read("observations", "d", output);
        select.joins.push(JoinClause::Equal {
            target: From::aliased(RelationRef::Cte(previous.into()), "p"),
            keys: self
                .schema
                .keys()
                .map(|f| JoinKey {
                    probe: f.read("d"),
                    column: f.slot.clone(),
                    null_safe: false,
                })
                .collect(),
            inner: true,
        });
        Ok(violation(select, problems))
    }

    fn append(&self) -> Query {
        let values = self
            .schema
            .fields
            .iter()
            .map(|f| (f.name.to_owned(), typed_null(f.carrier), f.read("d"), false));
        let (output, _) = patch(Sql::bool(false), Sql::bool(true), values, false);
        let mut insert = read("observations", "d", output);
        insert
            .joins
            .push(self.schema.lookup("d", "baseline", "s", None));
        insert
            .clauses
            .push(Clause::Where(vec![missing(col("s", "witness", P::Int))]));
        insert.query()
    }

    fn ingest(&self, batch: &Batch, generation: &str) -> Result<Vec<Job>> {
        if batch.batch_id == 1 && batch.kind != BatchKind::Snapshot {
            return Err("history requires an initial snapshot".into());
        }
        let dialect = self.schema.dialect;
        let raw = self
            .schema
            .scan(
                dialect.stage(Stage::Delivery(batch.batch_id)),
                vec![col("r", "_batch_id", P::Int).aliased("batch")],
                None,
            )
            .query();
        let baseline = self.schema.baseline(None);
        let mut jobs = Vec::new();
        let mut add = |name: &str, role, mut ctes: Vec<(String, Query)>, query| -> Result<()> {
            ctes.insert(0, ("delivery".into(), raw.clone()));
            jobs.push(Job {
                id: format!("batch_{}_{name}", batch.batch_id),
                role,
                sql: relation::print_for(&ctes, &query, dialect)?,
            });
            Ok(())
        };

        // Stage::Delivery is this entire delivery. Filtering on _batch_id
        // here would let a misplaced row evade the count and value checks.
        let counts = read("delivery", "d", vec![count().aliased("n")]).query();
        let actual = col("c", "n", P::Int);
        let expected = Sql::int(batch.rows);
        let row_count = violation(
            read(
                "counts",
                "c",
                vec![
                    actual.clone().aliased("actual"),
                    expected.clone().aliased("expected"),
                ],
            ),
            vec![(not(equal(actual, expected)), Sql::text("row count"))],
        );
        add(
            "rows",
            JobRole::Check,
            vec![("counts".into(), counts)],
            row_count,
        )?;
        add(
            "values",
            JobRole::Check,
            vec![],
            self.values(Some((batch, generation)))?,
        )?;
        if batch.kind == BatchKind::Snapshot {
            let (groups, invalid) = self.snapshot_keys();
            add(
                "snapshot_keys",
                JobRole::Check,
                vec![("snapshot_keys".into(), groups)],
                invalid,
            )?;
        }
        let mut ctes = vec![("observations".into(), self.observations())];
        add(
            "conflicts",
            JobRole::Check,
            ctes.clone(),
            self.conflicts("observations")?,
        )?;
        ctes.push(("baseline".into(), baseline.clone()));
        add(
            "history",
            JobRole::Check,
            ctes.clone(),
            self.conflicts("baseline")?,
        )?;
        if batch.kind == BatchKind::Snapshot {
            add(
                "snapshot_coverage",
                JobRole::Check,
                vec![("baseline".into(), baseline)],
                self.snapshot_coverage()?,
            )?;
        }
        add(
            "patch",
            JobRole::Patch {
                batch: Some(batch.batch_id),
            },
            ctes,
            self.append(),
        )?;
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests;

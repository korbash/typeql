//! A delivery contains an unordered bag of immutable states across *all*
//! of its parts. No revision, including a tombstone, overwrites another.
use super::checks::{count, violation};
use super::*;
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

/// Re-check the entire staged archive after changing a definition.
pub(crate) fn validate_history(schema: &Schema<'_>) -> Result<Vec<Job>> {
    let layout = schema
        .source
        .as_ref()
        .and_then(|s| s.definition.history.as_ref())
        .ok_or("missing published history contract")?;
    relation::with_interning(|| {
        let history = History::new(schema, layout)?;
        let mut ctes = vec![("baseline".into(), schema.baseline())];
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
}

impl<'s, 'a> History<'s, 'a> {
    fn new(schema: &'s Schema<'a>, layout: &'s HistoryContract) -> Result<Self> {
        let history = Self { schema, layout };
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
                Sql::text("wrong batch for incoming state"),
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

    // The pair is the complete key. Keep two branch witnesses (0 = Deleted)
    // even when identical rows occur in a single part.
    fn repeated(&self, batch: &Batch) -> Result<(Query, Query)> {
        let version = self.version("d")?;
        let mut fields = self
            .schema
            .keys()
            .map(|f| f.read("d").aliased(&f.slot))
            .collect::<Vec<_>>();
        fields.extend([
            count().aliased("copies"),
            Sql::call(Call::Min, [version.clone()])
                .group_aggregate()
                .aliased("lo"),
            Sql::call(Call::Max, [version])
                .group_aggregate()
                .aliased("hi"),
        ]);
        let mut grouped = read("delivery", "d", fields);
        grouped.clauses.push(Clause::Group(
            self.schema.keys().map(|f| f.read("d")).collect(),
        ));
        let mut result = self.diagnostic("g");
        result.extend([
            Sql::int(batch.batch_id).aliased("old_batch"),
            col("g", "lo", P::Int).aliased("old_version"),
            Sql::int(batch.batch_id).aliased("new_batch"),
            col("g", "hi", P::Int).aliased("new_version"),
        ]);
        let mut bad = read("pairs", "g", result);
        bad.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::Greater,
            col("g", "copies", P::Int),
            Sql::int(1),
            false,
        )]));
        Ok((grouped.query(), bad.query()))
    }

    fn diagnostic(&self, alias: &str) -> Vec<Sql> {
        let input = &self.schema.contract.input;
        let mut output = vec![
            Sql::text("repeated history pair").aliased("violation"),
            Sql::text(format!("{}.{}", input.database, input.table)).aliased("source"),
        ];
        output.extend(
            self.schema
                .keys()
                .map(|f| f.read(alias).aliased(&format!("new_{}", f.name))),
        );
        output
    }

    fn version(&self, alias: &str) -> Result<Sql> {
        Ok(Sql::native(
            NativeOp::Coalesce,
            [self.field(&self.layout.version)?.read(alias), Sql::int(0)],
        ))
    }

    fn collisions(&self) -> Result<Query> {
        let batch = self.field(&self.layout.batch_id)?;
        let version = self.field(&self.layout.version)?;
        // SQLite materializes named CTEs. Join the indexed history directly.
        let mut fields = self.diagnostic("d");
        fields.extend([
            col("p", batch.name, batch.carrier).aliased("old_batch"),
            Sql::native(
                NativeOp::Coalesce,
                [col("p", version.name, version.carrier), Sql::int(0)],
            )
            .aliased("old_version"),
            batch.read("d").aliased("new_batch"),
            self.version("d")?.aliased("new_version"),
        ]);
        let mut select = read("delivery", "d", fields);
        select.joins.push(JoinClause::Equal {
            target: From::aliased(
                RelationRef::Table(self.schema.dialect.stage(Stage::Old)),
                "p",
            ),
            keys: self
                .schema
                .keys()
                .map(|f| JoinKey {
                    probe: f.read("d"),
                    column: f.name.to_owned(),
                    null_safe: false,
                })
                .collect(),
            inner: true,
        });
        Ok(select.query())
    }

    fn append(&self) -> Query {
        let values = self
            .schema
            .fields
            .iter()
            .map(|f| (f.name.to_owned(), typed_null(f.carrier), f.read("d"), false));
        let (output, _) = patch(Sql::bool(false), Sql::bool(true), values, false);
        read("delivery", "d", output).query()
    }

    fn ingest(&self, batch: &Batch, generation: &str) -> Result<Vec<Job>> {
        let dialect = self.schema.dialect;
        let raw = self
            .schema
            .scan(
                dialect.stage(Stage::Delivery(batch.batch_id)),
                vec![col("r", "_batch_id", P::Int).aliased("batch")],
            )
            .query();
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
        let (groups, invalid) = self.repeated(batch)?;
        add(
            "conflicts",
            JobRole::Check,
            vec![("pairs".into(), groups)],
            invalid,
        )?;
        add("history", JobRole::Check, vec![], self.collisions()?)?;
        add(
            "patch",
            JobRole::Patch {
                batch: Some(batch.batch_id),
            },
            vec![],
            self.append(),
        )?;
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests;

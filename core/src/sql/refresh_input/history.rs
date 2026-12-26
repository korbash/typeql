//! A delivery contains an unordered bag of immutable states. No revision,
//! including a tombstone, overwrites another.
use super::checks::{count, violation};
use super::decoder::{Decoder, Rows};
use super::*;
use crate::{model::DocumentStorage, statistics::HistoryInput};
use typeql_protocol::refresh::{
    Address, HistoryContract, PairScope, Position, SchemaProfile, BATCH_COLUMN, DELETED,
    LABEL_COLUMN, MISFIT, PROBLEM_COLUMN,
};

pub(crate) fn history_ingest(
    schema: &Schema<'_>,
    batch: &Batch,
    generation: &str,
) -> Result<Vec<Job>> {
    let definition = schema
        .source
        .as_ref()
        .ok_or("missing history input")?
        .definition;
    let layout = definition
        .history
        .as_ref()
        .ok_or("missing published history contract")?;
    relation::with_interning(|| {
        let history = History::new(schema, layout)?;
        let mut jobs = Vec::new();
        if layout.family {
            jobs.extend(history.envelope(batch, &definition.address)?);
        }
        jobs.push(history.decode(batch, generation)?);
        jobs.extend(history.accept(batch, generation, &definition.address)?);
        Ok(jobs)
    })
}

/// The input table read as the history itself. Its rows were accepted by the
/// same decoder, so a row without a branch cannot occur under this contract.
pub(crate) fn history_view(schema: &Schema<'_>, generation: &str) -> Result<String> {
    let layout = schema
        .source
        .as_ref()
        .and_then(|s| s.definition.history.as_ref())
        .ok_or("missing published history contract")?;
    relation::with_interning(|| {
        let input = schema.contract.input.scan();
        let mut ctes = Vec::new();
        let query = Decoder::new(schema, layout, input, DocumentStorage::Variant)?.rows(
            &mut ctes,
            "",
            Rows::Accepted,
            generation,
        )?;
        Ok(relation::print_for(&ctes, &query, schema.dialect)?)
    })
}

/// Every delivery of one supplier up to its position, decoded again for an
/// audit of the accepted copy.
pub(in crate::sql) fn decoded_prefix(
    ctes: &mut Vec<(String, Query)>,
    prefix: &str,
    store: &Store,
    table: &TestRelation<'_>,
    definition: &Definition,
    fields: &[(String, P)],
    input: &HistoryInput,
) -> Result<Query> {
    let source = &input.source;
    let layout = definition
        .history
        .as_ref()
        .ok_or("missing published history contract")?;
    let columns = fields
        .iter()
        .map(|(name, carrier)| Column {
            name: name.clone(),
            nullable: !definition.key.contains(name),
            physical_type: Some(*carrier),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    // The summary queries are printed by their caller.
    let schema = Schema::for_source(
        store,
        table.binding,
        table.representation,
        definition,
        &columns,
        "snowflake",
    )?;
    // The server fixture runs this SQL over a SQLite input.
    let params = match input.profile {
        SchemaProfile::Snowflake => DocumentStorage::Variant,
        SchemaProfile::Sqlite => DocumentStorage::Text,
    };
    Decoder::new(&schema, layout, source.address.scan(), params)?.rows(
        ctes,
        prefix,
        Rows::Prefix(source.version),
        &source.generation,
    )
}

/// Re-check the entire staged archive after changing a definition. When the
/// decoding itself changed, `decoded` is the accepted position of the input.
pub(crate) fn validate_history(
    schema: &Schema<'_>,
    decoded: Option<&Position>,
) -> Result<Vec<Job>> {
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
        if let Some(last) = decoded.filter(|last| last.version > 0) {
            let mut ctes = vec![("baseline".into(), schema.baseline())];
            let query = history.redecoded(&mut ctes, last)?;
            jobs.push(Job {
                id: "state_decoding".into(),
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
        for name in [&layout.generation, &layout.batch_id, &layout.version] {
            history.field(name)?;
        }
        let state = layout.key.iter().chain([&layout.revision]);
        if schema.keys().map(|f| f.name).ne(state.map(String::as_str)) {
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
            // Name the path before the checks of a state: a row without a
            // branch has no state, and all of its payload slots are NULL.
            let problem = col("d", "problem", P::Text);
            output.extend([
                Sql::text(schema.contract.input.scan()).aliased("source"),
                col("d", "label", P::Int),
                problem.clone().aliased("path"),
            ]);
            problems.push((
                exists(problem),
                Sql::text(MISFIT),
            ));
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

    /// Accepted states that the present rules read from the same input rows
    /// in another way. A revision never changes its meaning afterwards.
    /// The loader keeps published rows, so every state still has its row. A
    /// lost one is reported too, otherwise its meaning would stay unchecked.
    fn redecoded(&self, ctes: &mut Vec<(String, Query)>, last: &Position) -> Result<Query> {
        let input = self.schema.contract.input.scan();
        // A state keeps the generation under which it was accepted. States
        // of a former input are not in this one.
        let rows = Decoder::new(self.schema, self.layout, input, DocumentStorage::Variant)?.rows(
            ctes,
            "input_",
            Rows::Prefix(last.version),
            "",
        )?;
        ctes.push(("again".into(), rows));
        let mut output = vec![Sql::text(self.schema.contract.input.scan()).aliased("source")];
        output.extend(
            self.schema
                .keys()
                .map(|f| f.read("b").aliased(&format!("new_{}", f.name))),
        );
        let version = self.field(&self.layout.version)?;
        output.push(version.read("b").aliased(&format!("old_{}", version.name)));
        output.push(col("n", version.name, P::Int).aliased(&format!("new_{}", version.name)));
        let mut problems = vec![
            (
                col("n", BATCH_COLUMN, P::Int).is_null(false),
                Sql::text("accepted state is missing from the input"),
            ),
            (
                exists(col("n", PROBLEM_COLUMN, P::Text)),
                Sql::text("accepted state fits no declared format"),
            ),
        ];
        for field in &self.schema.fields {
            if field.name != self.layout.generation {
                problems.push((
                    different(field.read("b"), col("n", field.name, field.carrier)),
                    Sql::text(format!("accepted state has another value for {}", field.name)),
                ));
            }
        }
        let mut select = read("baseline", "b", output);
        select.joins.push(JoinClause::Equal {
            target: From::aliased(RelationRef::Cte("again".into()), "n"),
            keys: self
                .schema
                .keys()
                .map(|f| JoinKey {
                    probe: f.read("b"),
                    column: f.name.to_owned(),
                    null_safe: false,
                })
                .collect(),
            inner: false,
        });
        let generation = self.field(&self.layout.generation)?.read("b");
        select.clauses.push(Clause::Where(vec![equal(
            generation,
            Sql::text(last.generation.as_str()),
        )]));
        Ok(violation(select, problems))
    }

    // The pair is the complete key. Keep two branch witnesses even when
    // identical rows occur in a single delivery.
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
            Sql::int(1).aliased("pair_conflict"),
            Sql::text(input.scan()).aliased("source"),
        ];
        // A physical key component named "batch" or "version" must not
        // shadow either of the branch witnesses that follow this prefix.
        for (index, field) in self.schema.keys().enumerate() {
            let name = if index == self.layout.key.len() {
                "new_revision".into()
            } else {
                format!("key_{index}")
            };
            output.push(field.read(alias).aliased(&name));
        }
        output
    }

    fn version(&self, alias: &str) -> Result<Sql> {
        Ok(Sql::native(
            NativeOp::Coalesce,
            [
                self.field(&self.layout.version)?.read(alias),
                Sql::int(DELETED),
            ],
        ))
    }

    /// Probe the exact pair across every generation. A newer revision or
    /// a deletion can never conceal an earlier delivery of the same pair.
    fn collisions(&self, address: &Address) -> Result<Query> {
        let h = self.layout;
        let mut fields = self.diagnostic("d");
        fields.extend([
            col("p", &h.batch_id, P::Int).aliased("old_batch"),
            Sql::native(
                NativeOp::Coalesce,
                [col("p", &h.version, P::Int), Sql::int(DELETED)],
            )
            .aliased("old_version"),
            self.field(&h.batch_id)?.read("d").aliased("new_batch"),
            self.version("d")?.aliased("new_version"),
        ]);
        let mut select = read("delivery", "d", fields);
        select.joins.push(JoinClause::Equal {
            target: From::aliased(RelationRef::Table(address.scan()), "p"),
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

    /// Validate the raw bag before attempting *any* candidate, including
    /// catch-all error formats. The sealed protocol separately verifies the
    /// pair checks on the delivery actually materialized by the adapter.
    fn envelope(&self, batch: &Batch, address: &Address) -> Result<Vec<Job>> {
        let schema = self.schema;
        let input = schema.contract.input.scan();
        let decoder = Decoder::new(schema, self.layout, input.clone(), DocumentStorage::Variant)?;
        let raw = decoder.input(Rows::Batch(batch.batch_id));
        let ctes = vec![("raw".to_owned(), raw)];
        let job = |id: &str, query: Query, steps: &[(String, Query)]| -> Result<Job> {
            Ok(Job {
                id: format!("batch_{}_envelope_{id}", batch.batch_id),
                role: JobRole::Check,
                sql: relation::print_for(steps, &query, schema.dialect)?,
            })
        };
        let mut diagnostics = vec![Sql::text(input).aliased("source")];
        let mut problems = vec![(
            not(schema.valid_type(col("r", "params", P::Variant))),
            Sql::text("invalid type for params"),
        )];
        for key in schema.keys() {
            let value = key.read("r");
            diagnostics.push(value.clone().aliased(&format!("new_{}", key.name)));
            problems.push((
                not(and([exists(value.clone()), schema.valid_type(value)])),
                Sql::text(format!("invalid type for {}", key.name)),
            ));
        }
        let document = col("r", "document", P::Variant);
        problems.extend(crate::sql::document::misfit(document, None, &[])?);
        let invalid = violation(read("raw", "r", diagnostics.clone()), problems);
        let mut collision = read("raw", "r", diagnostics);
        collision.joins.push(JoinClause::Equal {
            target: From::aliased(RelationRef::Table(address.scan()), "p"),
            keys: schema
                .keys()
                .map(|field| JoinKey {
                    probe: field.read("r"),
                    column: field.name.to_owned(),
                    null_safe: false,
                })
                .collect(),
            inner: true,
        });
        collision
            .projection
            .push(Sql::text("duplicate history key and revision").aliased("violation"));
        let mut grouped = ctes.clone();
        grouped.push(("keys".into(), schema.group_keys("raw")));
        Ok(vec![
            job("row", invalid, &ctes)?,
            job("duplicates", schema.duplicates(), &grouped)?,
            job("archive", collision.query(), &ctes)?,
        ])
    }

    /// The adapter keeps this result as the delivery that later jobs read.
    fn decode(&self, batch: &Batch, generation: &str) -> Result<Job> {
        let mut ctes = Vec::new();
        let input = self.schema.contract.input.scan();
        let query = Decoder::new(self.schema, self.layout, input, DocumentStorage::Variant)?.rows(
            &mut ctes,
            "",
            Rows::Batch(batch.batch_id),
            generation,
        )?;
        Ok(Job {
            id: format!("batch_{}_decode", batch.batch_id),
            role: JobRole::Decode {
                batch: batch.batch_id,
            },
            sql: relation::print_for(&ctes, &query, self.schema.dialect)?,
        })
    }

    fn accept(&self, batch: &Batch, generation: &str, address: &Address) -> Result<Vec<Job>> {
        let dialect = self.schema.dialect;
        let raw = self
            .schema
            .scan(
                dialect.stage(Stage::Delivery(batch.batch_id)),
                vec![
                    col("r", BATCH_COLUMN, P::Int).aliased("batch"),
                    col("r", PROBLEM_COLUMN, P::Text).aliased("problem"),
                    col("r", LABEL_COLUMN, P::Int).aliased("label"),
                ],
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
                    Sql::text(self.schema.contract.input.scan()).aliased("source"),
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
            JobRole::PairCheck(PairScope::Delivery),
            vec![("pairs".into(), groups)],
            invalid,
        )?;
        add(
            "history",
            JobRole::PairCheck(PairScope::Archive),
            vec![],
            self.collisions(address)?,
        )?;
        jobs.push(Job {
            id: format!("batch_{}_patch", batch.batch_id),
            role: JobRole::Patch {
                batch: Some(batch.batch_id),
            },
            sql: relation::print_for(&[("delivery".into(), raw)], &self.append(), dialect)?,
        });
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests;

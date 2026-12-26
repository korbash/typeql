//! Decode the rows of an input table into the states of a history
//! (docs/history-input.md §4-5). Each row is given the first branch it fits.
//! A row without a branch keeps the first path that does not fit the format
//! named by its label. Adapters execute this query and never read a document.
use super::*;
use crate::{
    model::{DocumentFormat, DocumentStorage},
    sql::document,
    storage::bindings::{self, history::InputBranch},
};
use typeql_protocol::refresh::{
    HistoryContract, BATCH_COLUMN, DELETED, ERROR, LABEL_COLUMN, PARAMS_COLUMN, PROBLEM_COLUMN,
    REVISION_COLUMN, VERSION_COLUMN,
};

/// The deliveries whose rows are decoded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Rows {
    Batch(u64),
    /// Every delivery from the first up to and including this one. Deliveries
    /// are numbered from 1, rows under other numbers are never accepted.
    Prefix(u64),
    /// The input is itself the history. All of its rows were accepted.
    Accepted,
}

pub(super) struct Decoder<'s, 'a> {
    schema: &'s Schema<'a>,
    layout: &'s HistoryContract,
    input: String,
    branches: Vec<InputBranch>,
    keys: Option<&'s DocumentFormat>,
    /// The carrier of the documents in the input table.
    params: DocumentStorage,
    paths: std::collections::BTreeMap<String, Vec<String>>,
}

type Ctes = Vec<(String, Query)>;

impl<'s, 'a> Decoder<'s, 'a> {
    pub(super) fn new(
        schema: &'s Schema<'a>,
        layout: &'s HistoryContract,
        input: String,
        params: DocumentStorage,
    ) -> Result<Self> {
        let source = schema.source.as_ref().ok_or("missing history input")?;
        let (branches, keys) =
            bindings::history::decoder(source.store, source.rows.representation)?;
        Ok(Self {
            schema,
            layout,
            input,
            branches,
            keys,
            params,
            paths: fact_predicate::history::paths(source.store, &source.rows)?,
        })
    }

    /// Add the steps under `prefix` and return the decoded rows.
    pub(super) fn rows(
        &self,
        ctes: &mut Ctes,
        prefix: &str,
        rows: Rows,
        generation: &str,
    ) -> Result<Query> {
        let [input, formats, decoded] =
            ["raw", "formats", "decoded"].map(|name| format!("{prefix}{name}"));
        ctes.push((input.clone(), self.input(rows)));
        if rows == Rows::Accepted && self.branches.iter().all(|b| b.label != ERROR) {
            ctes.push((decoded.clone(), self.labelled(&input)));
        } else {
            ctes.push((formats.clone(), self.formats(&input)?));
            ctes.push((decoded.clone(), self.decoded(&formats)));
        }
        let mut output = Vec::new();
        if rows != Rows::Accepted {
            output.push(col("r", "batch", P::Int).aliased(BATCH_COLUMN));
            output.push(col("r", "problem", P::Text).aliased(PROBLEM_COLUMN));
            output.push(col("r", "label", P::Int).aliased(LABEL_COLUMN));
        }
        for field in &self.schema.fields {
            output.push(self.slot(field, generation)?.aliased(field.name));
        }
        Ok(read(&decoded, "r", output).query())
    }

    /// Columns that later steps carry unchanged. User names stay out of the
    /// intermediate relations, so none can hide a column of the decoder.
    fn carried(&self) -> Vec<(String, P)> {
        let mut carried = vec![
            ("batch".into(), P::Int),
            ("label".into(), P::Int),
            ("params".into(), P::Variant),
            ("document".into(), P::Variant),
        ];
        carried.extend(self.schema.keys().map(|f| (f.slot.clone(), f.carrier)));
        carried
    }

    fn carry(&self) -> Vec<Sql> {
        self.carried()
            .iter()
            .map(|(name, carrier)| col("r", name, *carrier).aliased(name))
            .collect()
    }

    fn input(&self, rows: Rows) -> Query {
        let params = col("r", PARAMS_COLUMN, P::Variant);
        let mut output = vec![
            col("r", BATCH_COLUMN, P::Int).aliased("batch"),
            col("r", VERSION_COLUMN, P::Int).aliased("label"),
            params.clone().aliased("params"),
            document::parsed(params, self.params).aliased("document"),
        ];
        for (index, field) in self.schema.keys().enumerate() {
            // The revision closes the key and has a fixed name in the input.
            let name = match self.layout.key.get(index) {
                Some(name) => name.as_str(),
                None => REVISION_COLUMN,
            };
            output.push(col("r", name, field.carrier).aliased(&field.slot));
        }
        let mut select = Select::new(output);
        select.from = Some(From::aliased(RelationRef::Table(self.input.clone()), "r"));
        let bounds = match rows {
            Rows::Batch(batch) => vec![(Operator::Equal, batch)],
            Rows::Prefix(last) => vec![(Operator::GreaterEqual, 1), (Operator::LessEqual, last)],
            Rows::Accepted => vec![],
        };
        if !bounds.is_empty() {
            select.clauses.push(Clause::Where(
                bounds
                    .into_iter()
                    .map(|(operator, batch)| {
                        Sql::binary(operator, col("r", BATCH_COLUMN, P::Int), Sql::int(batch), false)
                    })
                    .collect(),
            ));
        }
        select.query()
    }

    /// Whether the label of the row admits this branch at all.
    fn admits(&self, branch: &InputBranch) -> Sql {
        let label = col("r", "label", P::Int);
        if branch.label != ERROR {
            return equal(label, Sql::int(branch.label));
        }
        and([
            self.schema.valid_type(label.clone()),
            not(equal(label.clone(), Sql::int(DELETED))),
            not(equal(label, Sql::int(0))),
        ])
    }

    /// For each branch, NULL when the row fits it and otherwise its first
    /// obstacle.
    fn formats(&self, input: &str) -> Result<Query> {
        let mut output = self.carry();
        let value = col("r", "document", P::Variant);
        for (index, branch) in self.branches.iter().enumerate() {
            let mut problems = vec![(not(self.admits(branch)), Sql::text(VERSION_COLUMN))];
            problems.extend(document::misfit(value.clone(), self.keys, &branch.fields)?);
            let first = Sql::native_case(None, problems, Some(typed_null(P::Text)));
            output.push(first.aliased(&format!("problem_{index}")));
        }
        Ok(read(input, "r", output).query())
    }

    /// An accepted row fits the only branch that its label can name, so a
    /// reader of a few fields does not need the rest of the document.
    fn labelled(&self, input: &str) -> Query {
        let mut output = self.carry();
        output.push(col("r", "label", P::Int).aliased("branch"));
        read(input, "r", output).query()
    }

    fn decoded(&self, formats: &str) -> Query {
        let label = col("r", "label", P::Int);
        let problem = |index: usize| col("r", &format!("problem_{index}"), P::Text);
        let deleted = equal(label.clone(), Sql::int(DELETED));
        let mut accepted = vec![(
            and([
                deleted.clone(),
                col("r", "params", P::Variant).is_null(false),
            ]),
            Sql::int(DELETED),
        )];
        // The label names the format its loader meant. Its own obstacle says
        // more than the one of an error branch, which admits every label.
        let mut rejected = vec![(deleted, Sql::text(PARAMS_COLUMN))];
        let mut error = None;
        for (index, branch) in self.branches.iter().enumerate() {
            accepted.push((problem(index).is_null(false), Sql::int(branch.label)));
            if branch.label == ERROR {
                error = Some(problem(index));
            } else {
                rejected.push((equal(label.clone(), Sql::int(branch.label)), problem(index)));
            }
        }
        let fallback = error.unwrap_or_else(|| Sql::text(VERSION_COLUMN));
        let mut explained = accepted
            .iter()
            .map(|(fits, _)| (fits.clone(), typed_null(P::Text)))
            .collect::<Vec<_>>();
        explained.extend(rejected);
        let mut output = self.carry();
        output.push(
            Sql::native_case(None, accepted, Some(typed_null(P::Int))).aliased("branch"),
        );
        output.push(Sql::native_case(None, explained, Some(fallback)).aliased("problem"));
        read(formats, "r", output).query()
    }

    fn slot(&self, field: &Field<'_>, generation: &str) -> Result<Sql> {
        let branch = col("r", "branch", P::Int);
        if let Some(key) = self.schema.keys().find(|key| key.name == field.name) {
            return Ok(key.read("r"));
        }
        let path = self
            .paths
            .get(field.name)
            .ok_or_else(|| format!("missing history path of {}", field.name))?;
        let roles = path.iter().map(String::as_str).collect::<Vec<_>>();
        match roles.as_slice() {
            ["version"] => {
                let deleted = equal(branch.clone(), Sql::int(DELETED));
                return Ok(choose(deleted, typed_null(field.carrier), branch));
            }
            ["batch", "id"] => return Ok(col("r", "batch", field.carrier)),
            ["batch", "generation"] => return Ok(Sql::text(generation)),
            // Another physical copy of a component of the key.
            ["id", ..] | ["revision"] => {
                let (_, key) = self
                    .schema
                    .keys()
                    .map(|key| (self.paths.get(key.name), key))
                    .find(|(known, _)| *known == Some(path))
                    .ok_or_else(|| format!("missing key of {}", field.name))?;
                return Ok(key.read("r"));
            }
            _ => {}
        }
        // Branches with the same notation of this field share one read.
        let document = col("r", "document", P::Variant);
        let mut reads: Vec<(Vec<Sql>, Sql)> = Vec::new();
        for format in &self.branches {
            let Some(declared) = format.fields.iter().find(|f| f.name == path[0]) else {
                continue;
            };
            let value = document::input_value(
                document.clone(),
                self.keys,
                declared,
                &path[1..],
                field.carrier,
            )?;
            let label = Sql::int(format.label);
            match reads.iter_mut().find(|(_, known)| *known == value) {
                Some((labels, _)) => labels.push(label),
                None => reads.push((vec![label], value)),
            }
        }
        let arms = reads
            .into_iter()
            .map(|(labels, value)| (Sql::in_list(branch.clone(), labels, true), value));
        Ok(Sql::native_case(
            None,
            arms,
            Some(typed_null(field.carrier)),
        ))
    }
}

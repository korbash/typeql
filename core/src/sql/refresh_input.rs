//! Normalize one pinned delivery into a typed relation of changed endpoints.
//!
//! Every Check must succeed before its Patch is applied. In particular, a
//! rejected step still matters if later operations cancel its visible effect.
//! The executor holds the transaction, advances the staged state after each
//! patch and owns the registry, replay fingerprints and publication boundaries.
use super::relation::{
    self, Binary, Call, Clause, Dialect, From, JoinClause, JoinKey, NativeOp, Query, RelationRef,
    Select, Sql, Unary,
};
use super::{fact_predicate, refresh_integrity, typed_null, PhysicalType as P, Result};
use crate::data_tests::TestRelation;
use crate::formula::{Operator, Window};
use crate::model::Column;
use crate::refresh::{transitions::reachable, Changes, Fill, Mutation};
use crate::semantic_plan::values;
use crate::storage::{bindings::Representation, Store};
use std::collections::BTreeMap;
use typeql_protocol::refresh::{Batch, BatchKind, Definition, Job, JobRole, Stage};

mod checks;
mod history;
mod reset;
mod steps;
#[cfg(test)]
mod tests;

pub(crate) use history::{history_ingest, validate_history};
use reset::Previous;

pub(crate) fn ingest(
    schema: &Schema<'_>,
    batch: &Batch,
    reset_from: Option<&Definition>,
) -> Result<Vec<Job>> {
    relation::with_interning(|| {
        let mut jobs = Vec::new();
        jobs.extend(schema.refinements(Some(batch))?);
        // Through absence every admissible snapshot state is reachable if
        // deletes are allowed. A breaking exemption covers this batch only.
        let via_absence = schema.contract.allow_delete && batch.kind == BatchKind::Snapshot;
        let check_transitions = !batch.breaking && !via_absence;
        let previous = match reset_from.filter(|_| check_transitions) {
            Some(prior) => {
                let source = schema.source.as_ref().ok_or("missing reset definition")?;
                Previous::for_reset(prior, source.definition, schema.contract)?
            }
            None => None,
        };
        let raw = schema.raw(batch, previous.as_ref());
        let mut add =
            |name: &str, role, query: Query, mut ctes: Vec<(String, Query)>| -> Result<()> {
                ctes.insert(0, ("delivery".into(), raw.clone()));
                jobs.push(Job {
                    id: format!("batch_{}_{name}", batch.batch_id),
                    role,
                    sql: relation::print_for(&ctes, &query, schema.dialect)?,
                });
                Ok(())
            };

        // No typed contract is assumed by these readers. In particular the
        // physical rows have not yet been deduplicated or joined by key.
        add(
            "sequence",
            JobRole::Check,
            schema.sequence(batch),
            vec![("counts".into(), schema.counts())],
        )?;
        add(
            "values",
            JobRole::Check,
            schema.values(Some(batch))?,
            vec![],
        )?;
        if batch.kind == BatchKind::Snapshot {
            add(
                "keys",
                JobRole::Check,
                schema.duplicates(),
                vec![("keys".into(), schema.group_keys("delivery"))],
            )?;
        }

        if check_transitions {
            if let Some(check) = schema.transitions(batch, previous.as_ref())? {
                let ctes = schema.pairs(batch.kind, Purpose::Transitions, previous.as_ref());
                add("transitions", JobRole::Check, check, ctes)?;
            }
        }
        // A reset writes a fresh generation even when no fact has changed.
        let ctes = schema.pairs(batch.kind, Purpose::Endpoints, None);
        add(
            "patch",
            JobRole::Patch {
                batch: Some(batch.batch_id),
            },
            schema.difference(),
            ctes,
        )?;
        Ok(jobs)
    })
}

/// Validate the pinned state under the new contract without making any
/// assertions about unobserved historical transitions.
pub(crate) fn validate_state(schema: &Schema<'_>) -> Result<Vec<Job>> {
    relation::with_interning(|| {
        let mut jobs = Vec::new();
        jobs.extend(schema.refinements(None)?);
        let ctes = [
            ("baseline".into(), schema.baseline(None)),
            ("keys".into(), schema.group_keys("baseline")),
        ];
        for (name, query) in [
            ("values", schema.values(None)?),
            ("keys", schema.duplicates()),
        ] {
            jobs.push(Job {
                id: format!("state_{name}"),
                role: JobRole::Check,
                sql: relation::print_for(&ctes, &query, schema.dialect)?,
            });
        }
        Ok(jobs)
    })
}

struct Field<'a> {
    name: &'a str,
    slot: String,
    carrier: P,
    key: bool,
    nullable: bool,
}

impl Field<'_> {
    fn read(&self, alias: &str) -> Sql {
        col(alias, &self.slot, self.carrier)
    }

    fn previous(&self) -> String {
        format!("previous_{}", self.slot)
    }
}

struct Source<'a> {
    store: &'a Store,
    rows: TestRelation<'a>,
    definition: &'a Definition,
    /// Pairs of physical fields bound to the same logical value.
    duplicates: Vec<(usize, usize)>,
}

pub(crate) struct Schema<'a> {
    fields: Vec<Field<'a>>,
    contract: &'a Changes,
    dialect: Dialect,
    source: Option<Source<'a>>,
}

impl<'a> Schema<'a> {
    pub(crate) fn for_source(
        store: &'a Store,
        binding: &'a str,
        representation: &'a Representation,
        definition: &'a Definition,
        columns: &'a [Column],
        dialect: &str,
    ) -> Result<Self> {
        let Fill::Changes(contract) = &representation.fill else {
            return Err("expected ingest source".into());
        };
        let mut schema = Self::new(
            contract,
            columns,
            &definition.key,
            definition.is_scalar_key(),
            dialect,
        )?;
        let rows = TestRelation::new(store, binding, representation)?;
        if definition.history.is_some() {
            // History checks compare copies by their resolved projection
            // paths, including the complete role path of a foreign key.
            schema.source = Some(Source {
                store,
                rows,
                definition,
                duplicates: Vec::new(),
            });
            return Ok(schema);
        }
        // Compare the right sides themselves. A row key's storage
        // fingerprint also includes its role in the physical key.
        let mut fetch = store.fetch();
        let mut first = BTreeMap::new();
        let mut applications = values::StoredApplications::default();
        let mut duplicates = Vec::new();
        for equation in &rows.equations {
            let Some(name) = &equation.column else {
                continue;
            };
            let index = schema
                .fields
                .iter()
                .position(|f| f.name == name)
                .ok_or_else(|| format!("unbound input column {name}"))?;
            // Use the same direct field and tuple roles as history_key.
            // On F = D:filter(...), D.id and F.id have different stored
            // populations but must agree on every row of F.
            let target = match equation.term.direct_slot() {
                Some(slot) => slot,
                None => {
                    let stored = values::stored_key(equation.target, &mut fetch)?;
                    (applications.register(stored, &mut fetch)?, None)
                }
            };
            let prior = *first.entry(target).or_insert(index);
            if prior != index {
                duplicates.push((prior, index));
            }
        }
        schema.source = Some(Source {
            store,
            rows,
            definition,
            duplicates,
        });
        Ok(schema)
    }

    fn new(
        contract: &'a Changes,
        columns: &'a [Column],
        key: &[String],
        scalar_key: bool,
        dialect: &str,
    ) -> Result<Self> {
        let mut fields = Vec::with_capacity(columns.len());
        for (index, column) in columns.iter().enumerate() {
            let name = &column.name;
            let carrier = match column.physical_type {
                Some(physical) => physical,
                None => P::logical(column.kind)?,
            };
            if carrier == P::Variant {
                return Err(
                    format!("input column {name} has no unambiguous scalar carrier").into(),
                );
            }
            let is_key = key.contains(name);
            fields.push(Field {
                name,
                slot: format!("v{index}"),
                carrier,
                key: is_key,
                nullable: column.nullable && !(is_key && scalar_key),
            });
        }
        if fields.iter().filter(|field| field.key).count() != key.len() {
            return Err("input key does not match the stored columns".into());
        }
        Ok(Self {
            fields,
            contract,
            dialect: Dialect::try_from(dialect)?,
            source: None,
        })
    }

    // Both scalar refinements and normalization read exactly the same rows.
    // The executor maps a versioned feed into the current physical columns
    // and supplies its first-appearance timestamp before any check runs.
    fn delivery(&self, batch: &Batch) -> String {
        if batch.schema_version.is_some()
            || self
                .source
                .as_ref()
                .is_some_and(|s| s.definition.fact.is_some())
        {
            self.dialect.stage(Stage::Delivery(batch.batch_id))
        } else {
            let address = &self.contract.input;
            format!("{}.{}", address.database, address.table)
        }
    }

    fn refinements(&self, batch: Option<&Batch>) -> Result<Option<Job>> {
        let Some(source) = &self.source else {
            return Ok(None);
        };
        refresh_integrity::incoming_values(
            source.store,
            &source.rows,
            source.definition.fact.as_ref(),
            self.dialect,
            batch.map(|b| (self.delivery(b), b.batch_id)),
        )
    }

    fn keys(&self) -> impl Iterator<Item = &Field<'a>> {
        self.fields.iter().filter(|field| field.key)
    }

    fn paired<'s>(
        &'s self,
        previous: Option<&'s Previous<'s>>,
    ) -> impl Iterator<Item = &'s Field<'a>> + 's {
        self.fields
            .iter()
            .filter(move |f| previous.is_none_or(|p| p.columns.contains_key(f.name)))
    }

    fn scan(&self, table: String, mut output: Vec<Sql>, previous: Option<&Previous<'_>>) -> Select {
        // Field names cannot collide with internal roles, even when a user
        // calls a physical column "present", "sequence" or "previous_v0".
        output.push(Sql::int(1).aliased("witness"));
        output.extend(self.paired(previous).map(|f| {
            let name = previous.map_or(f.name, |p| p.columns[f.name]);
            col("r", name, f.carrier).aliased(&f.slot)
        }));
        let mut scan = Select::new(output);
        scan.from = Some(From::aliased(RelationRef::Table(table), "r"));
        scan
    }

    fn baseline(&self, previous: Option<&Previous<'_>>) -> Query {
        let stage = previous.map_or(Stage::Old, |p| Stage::Before(p.address));
        let mut scan = self.scan(self.dialect.stage(stage), vec![], previous);
        if let Some(layout) = previous {
            scan.projection.extend(layout.baseline());
        }
        scan.query()
    }

    fn raw(&self, batch: &Batch, previous: Option<&Previous<'_>>) -> Query {
        let batch_id = col("r", "_batch_id", P::Int);
        let mut scan = self.scan(
            self.delivery(batch),
            vec![
                batch_id.clone().aliased("batch"),
                col("r", "_seq", P::Int).aliased("seq"),
                col("r", "_op", P::Text).aliased("op"),
            ],
            None,
        );
        if let Some(layout) = previous {
            scan.projection.extend(layout.delivery());
        }
        scan.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::Equal,
            batch_id,
            Sql::int(batch.batch_id),
            true,
        )]));
        scan.query()
    }

    fn lookup(
        &self,
        source: &str,
        target: &str,
        alias: &str,
        layout: Option<&Previous<'_>>,
    ) -> JoinClause {
        let mut keys = self
            .paired(layout)
            .filter(|f| layout.map_or(f.key, |p| p.is_key(f.name)))
            .map(|f| JoinKey {
                probe: f.read(source),
                column: f.slot.clone(),
                null_safe: f.nullable,
            })
            .collect::<Vec<_>>();
        if let Some(layout) = layout {
            keys.extend(layout.keys(source));
        }
        if keys.is_empty() {
            // Unit has a single possible key even when either side is empty.
            keys.push(JoinKey {
                probe: Sql::int(1),
                column: "witness".into(),
                null_safe: false,
            });
        }
        JoinClause::keys(RelationRef::Cte(target.into()), alias, keys)
    }
}

fn col(alias: &str, name: &str, carrier: P) -> Sql {
    Sql::column(alias, name, carrier, true)
}

fn read(table: &str, alias: &str, outputs: Vec<Sql>) -> Select {
    let mut select = Select::new(outputs);
    select.from = Some(From::aliased(RelationRef::Cte(table.into()), alias));
    select
}

fn equal(left: Sql, right: Sql) -> Sql {
    Sql::compare(Binary::NullSafe, left, right, true)
}

fn different(old: Sql, new: Sql) -> Sql {
    not(Sql::compare(Binary::SameObservation, old, new, true))
}

fn not(value: Sql) -> Sql {
    Sql::unary(Unary::Not, value, true)
}

fn and(values: impl IntoIterator<Item = Sql>) -> Sql {
    Sql::predicates(true, true, values)
}

fn or(values: impl IntoIterator<Item = Sql>) -> Sql {
    Sql::predicates(false, true, values)
}

fn choose(condition: Sql, yes: Sql, no: Sql) -> Sql {
    Sql::native_case(None, [(condition, yes)], Some(no))
}

fn missing(value: Sql) -> Sql {
    Sql::native(
        NativeOp::IsNull {
            negated: false,
            wrapped: true,
        },
        [value],
    )
}

fn exists(value: Sql) -> Sql {
    Sql::native(
        NativeOp::IsNull {
            negated: true,
            wrapped: true,
        },
        [value],
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Transitions,
    Endpoints,
}

/// Shared endpoint projection for source and derived tables. Preserve typed
/// NULLs on absent sides. A newly introduced slot is backfilled physically
/// without reporting a logical value change on a surviving fact.
pub(super) fn patch(
    was: Sql,
    is: Sql,
    values: impl IntoIterator<Item = (String, Sql, Sql, bool)>,
    full: bool,
) -> (Vec<Sql>, Sql) {
    let membership = not(equal(was.clone(), is.clone()));
    let mut output = vec![
        was.clone().aliased("was_present"),
        is.clone().aliased("is_present"),
    ];
    let mut rewrite = full;
    let mut differences = Vec::new();
    for (name, old, new, introduced) in values {
        rewrite |= introduced;
        let changed = if introduced {
            membership.clone()
        } else {
            let different = different(old.clone(), new.clone());
            differences.push(different.clone());
            or([
                membership.clone(),
                and([was.clone(), is.clone(), different]),
            ])
        };
        let write = if full || introduced {
            is.clone()
        } else {
            and([is.clone(), changed.clone()])
        };
        let old_null = typed_null(old.physical());
        let new_null = typed_null(new.physical());
        output.push(choose(was.clone(), old, old_null).aliased(&format!("old_{name}")));
        output.push(choose(is.clone(), new, new_null).aliased(&format!("new_{name}")));
        output.push(changed.aliased(&format!("changed_{name}")));
        output.push(write.aliased(&format!("write_{name}")));
    }
    let surviving = if rewrite {
        is
    } else {
        and([was, is, or(differences)])
    };
    (output, or([membership, surviving]))
}

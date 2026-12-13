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
use super::{typed_null, PhysicalType as P, Result};
use crate::formula::{Operator, Window};
use crate::model::Column;
use crate::refresh::{transitions::reachable, Changes, Mutation};
use typeql_protocol::refresh::{Batch, BatchKind, Job, JobRole};

mod checks;
mod steps;
#[cfg(test)]
mod tests;

/// Batches are the unprocessed suffix of a single generation. A repeated
/// publication belongs to the executor's replay check, never to this suffix.
pub(crate) fn interval(previous: u64, batches: &[Batch]) -> Result<()> {
    typeql_protocol::refresh::validate_batches(previous, batches).map_err(Into::into)
}

pub(crate) fn ingest(
    contract: &Changes,
    columns: &[Column],
    key: &[String],
    batch: &Batch,
    dialect: &str,
) -> Result<Vec<Job>> {
    relation::with_interning(|| {
        let schema = Schema::new(contract, columns, key, dialect)?;
        let mut jobs = Vec::new();
        let raw = schema.raw(batch);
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
        add("values", JobRole::Check, schema.values(Some(batch)), vec![])?;
        if batch.kind == BatchKind::Snapshot {
            add(
                "keys",
                JobRole::Check,
                schema.duplicates(),
                vec![("keys".into(), schema.group_keys("delivery"))],
            )?;
        }

        if !batch.breaking {
            if let Some(check) = schema.transitions(batch)? {
                let ctes = schema.pairs(batch.kind, Purpose::Transitions);
                add("transitions", JobRole::Check, check, ctes)?;
            }
        }
        let ctes = schema.pairs(batch.kind, Purpose::Endpoints);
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

/// On tightening a contract, check the pinned state against the new vertices
/// without making any assertions about unobserved historical transitions.
pub(crate) fn validate_state(
    contract: &Changes,
    columns: &[Column],
    key: &[String],
    dialect: &str,
) -> Result<Vec<Job>> {
    relation::with_interning(|| {
        let schema = Schema::new(contract, columns, key, dialect)?;
        let ctes = [
            ("baseline".into(), schema.baseline()),
            ("keys".into(), schema.group_keys("baseline")),
        ];
        [
            ("values", schema.values(None)),
            ("keys", schema.duplicates()),
        ]
        .into_iter()
        .map(|(name, query)| {
            Ok(Job {
                id: format!("state_{name}"),
                role: JobRole::Check,
                sql: relation::print_for(&ctes, &query, schema.dialect)?,
            })
        })
        .collect()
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

struct Schema<'a> {
    fields: Vec<Field<'a>>,
    contract: &'a Changes,
    dialect: Dialect,
}

impl<'a> Schema<'a> {
    fn new(
        contract: &'a Changes,
        columns: &'a [Column],
        key: &[String],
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
                nullable: column.nullable && !(is_key && key.len() == 1),
            });
        }
        if fields.iter().filter(|field| field.key).count() != key.len() {
            return Err("input key does not match the stored columns".into());
        }
        Ok(Self {
            fields,
            contract,
            dialect: Dialect::try_from(dialect)?,
        })
    }

    fn keys(&self) -> impl Iterator<Item = &Field<'a>> {
        self.fields.iter().filter(|field| field.key)
    }

    fn scan(&self, table: String, mut output: Vec<Sql>) -> Select {
        // Field names cannot collide with internal roles, even when a user
        // calls a physical column "present", "sequence" or "previous_v0".
        output.push(Sql::int(1).aliased("witness"));
        output.extend(
            self.fields
                .iter()
                .map(|f| col("r", f.name, f.carrier).aliased(&f.slot)),
        );
        let mut scan = Select::new(output);
        scan.from = Some(From::aliased(RelationRef::Table(table), "r"));
        scan
    }

    fn baseline(&self) -> Query {
        let table = match self.dialect {
            Dialect::Sqlite => "temp._tq_old",
            Dialect::Snowflake => "_tq_old",
        };
        self.scan(table.into(), vec![]).query()
    }

    fn raw(&self, batch: &Batch) -> Query {
        let address = &self.contract.input;
        let batch_id = col("r", "_batch_id", P::Int);
        let mut scan = self.scan(
            format!("{}.{}", address.database, address.table),
            vec![
                batch_id.clone().aliased("batch"),
                col("r", "_seq", P::Int).aliased("seq"),
                col("r", "_op", P::Text).aliased("op"),
            ],
        );
        scan.clauses.push(Clause::Where(vec![Sql::binary(
            Operator::Equal,
            batch_id,
            Sql::int(batch.batch_id),
            true,
        )]));
        scan.query()
    }

    fn lookup(&self, source: &str, target: &str, alias: &str) -> JoinClause {
        let mut keys = self
            .keys()
            .map(|f| JoinKey {
                probe: f.read(source),
                column: f.slot.clone(),
                null_safe: f.nullable,
            })
            .collect::<Vec<_>>();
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
            let different = not(equal(old.clone(), new.clone()));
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

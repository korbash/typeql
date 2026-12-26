//! Validate and append immutable fact states from a pinned history delivery.
use super::relation::{
    self, Binary, Call, Clause, Dialect, From, JoinClause, JoinKey, NativeOp, Query, RelationRef,
    Select, Sql, Unary,
};
use super::{fact_predicate, typed_null, PhysicalType as P, Result};
use crate::data_tests::TestRelation;
use crate::formula::Operator;
use crate::model::Column;
use crate::refresh::{Changes, Fill};

use crate::storage::{bindings::Representation, Store};
use typeql_protocol::refresh::{Batch, Definition, Job, JobRole, Stage};

mod checks;
mod decoder;
mod history;
mod reread;
#[cfg(test)]
mod tests;

pub(super) use history::decoded_prefix;
pub(crate) use history::{history_ingest, history_view, validate_history};
pub(crate) use reread::differences;
struct Field<'a> {
    name: &'a str,
    slot: String,
    carrier: P,
}

impl Field<'_> {
    fn read(&self, alias: &str) -> Sql {
        col(alias, &self.slot, self.carrier)
    }
}

struct Source<'a> {
    store: &'a Store,
    rows: TestRelation<'a>,
    definition: &'a Definition,
}

pub(crate) struct Schema<'a> {
    fields: Vec<Field<'a>>,
    // Contract order, independent of the order of the stored columns.
    key: Vec<usize>,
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
        let mut schema = Self::new(contract, columns, &definition.key, dialect)?;
        let rows = TestRelation::new(store, binding, representation)?;
        schema.source = Some(Source {
            store,
            rows,
            definition,
        });
        Ok(schema)
    }

    fn new(
        contract: &'a Changes,
        columns: &'a [Column],
        key: &[String],
        dialect: &str,
    ) -> Result<Self> {
        let mut fields = Vec::with_capacity(columns.len());
        let mut positions = std::collections::BTreeMap::new();
        for (index, column) in columns.iter().enumerate() {
            let name = &column.name;
            if positions.insert(name.as_str(), index).is_some() {
                return Err(format!("duplicate input column {name}").into());
            }
            let carrier = match column.physical_type {
                Some(physical) => physical,
                None => P::logical(column.kind)?,
            };
            fields.push(Field {
                name,
                slot: format!("v{index}"),
                carrier,
            });
        }
        let mut indices = Vec::with_capacity(key.len());
        for name in key {
            let index = positions
                .remove(name.as_str())
                .ok_or("input key does not match the stored columns")?;
            if fields[index].carrier == P::Variant || columns[index].nullable {
                return Err(
                    format!("input key column {name} requires a non-null scalar carrier").into(),
                );
            }
            indices.push(index);
        }
        Ok(Self {
            fields,
            key: indices,
            contract,
            dialect: Dialect::try_from(dialect)?,
            source: None,
        })
    }

    fn keys(&self) -> impl Iterator<Item = &Field<'a>> {
        self.key.iter().map(|&index| &self.fields[index])
    }

    fn scan(&self, table: String, mut output: Vec<Sql>) -> Select {
        // Field names cannot collide with internal roles, even when a user
        // calls a physical column "present", "sequence" or "previous_v0".
        output.push(Sql::int(1).aliased("witness"));
        output.extend(self.fields.iter().map(|f| {
            let name = f.name;
            col("r", name, f.carrier).aliased(&f.slot)
        }));
        let mut scan = Select::new(output);
        scan.from = Some(From::aliased(RelationRef::Table(table), "r"));
        scan
    }

    fn baseline(&self) -> Query {
        self.scan(self.dialect.stage(Stage::Old), vec![]).query()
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

fn exists(value: Sql) -> Sql {
    Sql::native(
        NativeOp::IsNull {
            negated: true,
            wrapped: true,
        },
        [value],
    )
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

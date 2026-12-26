//! Per-family constraints on the post-delivery current facts.
use super::*;
use crate::{
    history::{self, Kind},
    sql::relation::{JoinClause, JoinKey},
};
use std::collections::BTreeMap;
mod delivery;
#[cfg(test)]
#[path = "tests.rs"]
mod tests;
mod witnesses;
type Column = (String, P);
struct Archive {
    address: Address,
    columns: BTreeMap<Vec<String>, Column>,
}
impl Archive {
    fn column(&self, path: &[String]) -> Result<Column> {
        self.columns.get(path).cloned().ok_or_else(|| {
            CoreError::UnavailableReference(format!(
                "{}: missing history column {}",
                physical(&self.address),
                path.join(".")
            ))
        })
    }
}
fn read(alias: &str, (name, kind): &Column) -> Sql {
    Sql::column(alias, name, *kind, true)
}

fn keys(source: &str, columns: &[Column]) -> Vec<JoinKey> {
    columns
        .iter()
        .enumerate()
        .map(|(index, column)| JoinKey {
            probe: read(source, column),
            column: format!("k{index}"),
            null_safe: false,
        })
        .collect()
}

fn group_keys(
    source: RelationRef,
    columns: &[Column],
    value: Sql,
    predicate: Option<Sql>,
) -> Query {
    let group = columns.iter().map(|c| read("s", c)).collect::<Vec<_>>();
    let mut output = group
        .iter()
        .enumerate()
        .map(|(index, column)| column.clone().aliased(&format!("k{index}")))
        .collect::<Vec<_>>();
    output.push(value);
    let mut select = Select::new(output);
    select.from = Some(From::aliased(source, "s"));
    if let Some(predicate) = predicate {
        select.clauses.push(Clause::Where(vec![predicate]));
    }
    select.clauses.push(Clause::Group(group));
    select.query()
}

fn count() -> Sql {
    Sql::call(Call::Count, [Sql::int(1)]).group_aggregate()
}

fn inverse(
    sql: Dialect,
    archive: &Archive,
    version: i64,
    name: &str,
    scope: &mut HistoryScope<'_>,
) -> Result<Job> {
    let columns = archive
        .columns
        .iter()
        .filter(|(path, _)| path.first().is_some_and(|field| field == name))
        .map(|(_, c)| c.clone())
        .collect::<Vec<_>>();
    let tag = archive.column(&["version".into()])?;
    if columns.is_empty() {
        return Err(format!("missing inverse key for {name}").into());
    }
    let mut ctes = Vec::new();
    let rows = match scope {
        HistoryScope::Archive(current) => {
            current.insert(tag.0.clone());
            current.extend(columns.iter().map(|c| c.0.clone()));
            RelationRef::Table(sql.stage(Stage::Latest(&archive.address)))
        }
        HistoryScope::Delivery(branches) => {
            let nullable = branches
                .get(&version)
                .ok_or("missing branch for unique metric")?;
            delivery::inverse_rows(&mut ctes, sql, archive, &columns, &tag, version, nullable)
        }
    };
    let group = columns.iter().map(|c| read("u", c)).collect::<Vec<_>>();
    let mut output = columns
        .iter()
        .enumerate()
        .map(|(index, c)| read("u", c).aliased(&format!("v{index}")))
        .collect::<Vec<_>>();
    output.push(count().aliased("copies"));
    let mut sums = Select::new(output);
    sums.from = Some(From::aliased(rows, "u"));
    // An inverse is total on its branch. A tuple of null components is
    // a present value there and must participate in the uniqueness test.
    sums.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Equal,
        read("u", &tag),
        Sql::int(version),
        true,
    )]));
    sums.clauses.push(Clause::Group(group));
    let mut bad = Select::new(
        columns
            .iter()
            .enumerate()
            .map(|(index, (name, carrier))| {
                Sql::column("c", &format!("v{index}"), *carrier, true).aliased(name)
            })
            .collect(),
    );
    bad.from = Some(From::aliased(RelationRef::Cte("counts".into()), "c"));
    bad.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Greater,
        Sql::column("c", "copies", P::Int, false),
        Sql::int(1),
        true,
    )]));
    ctes.push(("counts".into(), sums.query()));
    check(format!("unique_{version}_{name}"), &ctes, bad.query(), sql)
}

pub(super) fn checks(
    store: &Store,
    table: &TestRelation<'_>,
    address: Address,
    sql: Dialect,
    mut scope: HistoryScope<'_>,
) -> Result<Vec<Job>> {
    let root = table.representation.domain.cell(store)?;
    let domain = history::domain(root, &mut store.fetch())?
        .filter(|d| d.kind == Kind::History)
        .ok_or("missing staged history")?;
    let archive = Archive::new(store, table, address)?;
    let mut jobs = Vec::new();
    for (&version, fields) in &domain.branches {
        for (name, field) in fields {
            crate::interrupt::check()?;
            if matches!(store.require_result(field)?.value, Value::Metric(plan) if plan.unique) {
                jobs.push(inverse(sql, &archive, version, name, &mut scope)?);
            }
        }
    }
    if domain.contract.is_some() {
        jobs.extend(witnesses::required(store, &domain, &archive, sql)?);
    }
    Ok(jobs)
}

impl Archive {
    fn new(store: &Store, table: &TestRelation<'_>, address: Address) -> Result<Self> {
        let mut columns = BTreeMap::new();
        for (path, name) in table.history_columns(store)? {
            let carrier = P::logical(&table.columns[&name])?;
            columns.insert(path, (name, carrier));
        }
        Ok(Self { address, columns })
    }
}

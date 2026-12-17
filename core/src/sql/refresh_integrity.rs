//! Ingest validation. The adapter runs these queries inside the publication
//! transaction. Full ingestion and migrations check the staged archive.
//! A protected delivery starts from a verified prefix and checks its delta.
use super::data_tests::crosschecks;
use super::planner::refresh_reads::SourceDemand;
use super::relation::{self, Call, Clause, Dialect, From, Query, RelationRef, Select};
use super::{PhysicalType as P, Result, Sql};
use crate::data_tests::TestRelation;
use crate::formula::Operator;
use crate::refresh::Fill;
use crate::semantic_plan::{values::Value, Type};
use crate::storage::bindings::{BindingKind, Contract, Representation};
use crate::storage::{CellId, Store};
use crate::CoreError;
use std::collections::BTreeSet;
use typeql_protocol::refresh::{Address, Job, JobRole, SingleRow, Stage};

mod history;

pub(crate) enum HistoryScope<'a> {
    Archive,
    Delivery {
        batch: u64,
        lookups: &'a mut BTreeSet<(Address, Vec<String>)>,
        probes: &'a mut BTreeSet<crate::refresh::HistoryProbe>,
    },
}

fn address(rep: &Representation) -> Result<Address> {
    let (database, table) = rep.storage.table().ok_or("expected physical source")?;
    Ok(Address {
        database: database.into(),
        table: table.into(),
    })
}

fn physical(addr: &Address) -> String {
    addr.scan()
}

fn stage(sql: Dialect) -> RelationRef {
    RelationRef::Table(sql.stage(Stage::Old))
}

fn check(id: String, ctes: &crosschecks::Ctes, query: Query, sql: Dialect) -> Result<Job> {
    Ok(Job {
        id,
        role: JobRole::Check,
        sql: relation::print_for(ctes, &query, sql)?,
    })
}

/// Count rows of the post-patch state, including all-NULL observations.
pub(crate) fn single_row(rule: SingleRow, dialect: &str) -> Result<Job> {
    let sql = Dialect::try_from(dialect)?;
    relation::with_interning(|| {
        let count = Sql::call(Call::Count, [Sql::int(1)]).group_aggregate();
        let mut state = Select::new(vec![count.aliased("n")]);
        state.from = Some(From::aliased(stage(sql), "s"));
        let (operator, message) = match rule {
            SingleRow::Required => (Operator::NotEqual, "expected exactly one Unit row"),
            SingleRow::Optional => (Operator::Greater, "expected at most one Unit row"),
        };
        let rows = Sql::column("c", "n", P::Int, false);
        let mut bad = Select::new(vec![Sql::text(message).aliased("violation"), rows.clone()]);
        bad.from = Some(From::aliased(RelationRef::Cte("counts".into()), "c"));
        bad.clauses.push(Clause::Where(vec![Sql::binary(
            operator,
            rows,
            Sql::int(1),
            false,
        )]));
        check(
            "single_row".into(),
            &vec![("counts".into(), state.query())],
            bad.query(),
            sql,
        )
    })
}

struct Table<'a> {
    rows: TestRelation<'a>,
    address: Address,
}
pub(crate) fn source_integrity(
    store: &Store,
    source: &Representation,
    dialect_name: &str,
    scope: HistoryScope<'_>,
) -> Result<(Vec<Address>, Vec<Job>, BTreeSet<String>)> {
    let sql = Dialect::try_from(dialect_name)?;
    let published = store.published_bindings(BindingKind::Table)?;
    let mut tables = Vec::new();
    for (binding, record) in &published {
        let Contract::Representation(rep) = &record.contract else {
            continue;
        };
        if matches!(rep.fill, Fill::Changes(_)) {
            tables.push(Table {
                rows: TestRelation::new(store, binding, rep)?,
                address: address(rep)?,
            });
        }
    }
    relation::with_interning(|| {
        Type::with_proof_memo(|| history::checks(store, &tables, &address(source)?, sql, scope))
    })
}

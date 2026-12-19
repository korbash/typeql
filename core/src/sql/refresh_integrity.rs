//! Ingest validation. The adapter runs these queries inside the publication
//! transaction. Full ingestion and migrations check the staged archive.
//! A protected delivery starts from a verified prefix and checks its delta.
use super::data_tests::crosschecks;
use super::relation::{self, Call, Clause, Dialect, From, Query, RelationRef, Select};
use super::{PhysicalType as P, Result, Sql};
use crate::data_tests::TestRelation;
use crate::formula::Operator;
use crate::semantic_plan::{values::Value, Type};
use crate::storage::bindings::Representation;
use crate::storage::Store;
use crate::CoreError;
use std::collections::BTreeSet;
use typeql_protocol::refresh::{Address, Job, JobRole, SingleRow, Stage};

mod history;

pub(crate) struct ReaderContract<'a> {
    pub table: TestRelation<'a>,
    pub names: std::collections::BTreeMap<String, String>,
    pub narrower: BTreeSet<String>,
    pub conditions: Vec<super::fact_predicate::FactCheck>,
}

/// One counterexample query across all readers of a writer. Check only
/// after-images, except when certifying an existing archive on migration.
pub(crate) fn readers(
    store: &Store,
    readers: &[ReaderContract<'_>],
    definition: &typeql_protocol::refresh::Definition,
    dialect: &str,
    retained: bool,
) -> Result<Option<Job>> {
    let sql = Dialect::try_from(dialect)?;
    relation::with_interning(|| {
        let mut failures = Vec::new();
        for reader in readers {
            crate::interrupt::check()?;
            failures.extend(super::fact_predicate::reader_violations(
                store,
                reader,
                |name| {
                    let physical = reader.names.get(name).ok_or("missing reader input")?;
                    Ok(Sql::column(
                        "d",
                        physical,
                        P::logical(&reader.table.columns[name])?,
                        true,
                    ))
                },
            )?);
        }
        if failures.is_empty() {
            return Ok(None);
        }
        let (id, source) = if retained {
            ("retained_read_contracts", Stage::Old)
        } else {
            ("read_contracts", Stage::Changed(&definition.address))
        };
        let mut query = Select::new(vec![
            Sql::native_case(None, failures.clone(), None).aliased("violation")
        ]);
        query.from = Some(From::aliased(
            RelationRef::Table(if definition.view && definition.history.is_none() {
                definition.address.scan()
            } else {
                sql.stage(source)
            }),
            "d",
        ));
        query.clauses.push(Clause::Where(vec![Sql::predicates(
            false,
            true,
            failures.into_iter().map(|(bad, _)| bad),
        )]));
        Ok(Some(check(id.into(), &vec![], query.query(), sql)?))
    })
}

pub(crate) enum HistoryScope<'a> {
    Archive(&'a mut BTreeSet<String>),
    Delivery(&'a std::collections::BTreeMap<u64, std::collections::BTreeMap<String, bool>>),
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

pub(crate) fn source_integrity(
    store: &Store,
    binding: &str,
    source: &Representation,
    dialect: &str,
    scope: HistoryScope<'_>,
) -> Result<Vec<Job>> {
    let sql = Dialect::try_from(dialect)?;
    let table = TestRelation::new(store, binding, source)?;
    relation::with_interning(|| {
        Type::with_proof_memo(|| history::checks(store, &table, address(source)?, sql, scope))
    })
}

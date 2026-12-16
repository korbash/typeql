//! Ingest validation. The adapter runs these queries inside the publication
//! transaction. Full ingestion and migrations check the staged archive.
//! A protected delivery starts from a verified prefix and checks its delta.
use super::data_tests::{crosschecks, integrity};
use super::planner::refresh_reads::SourceDemand;
use super::relation::{self, Call, Clause, Dialect, From, Query, RelationRef, Select};
use super::{PhysicalType as P, Result, Sql};
use crate::data_tests::{untrusted_type, ReadAs, TestRelation};
use crate::formula::Operator;
use crate::refresh::Fill;
use crate::semantic_plan::{identity::BuiltinKind, values::Value, Type};
use crate::storage::bindings::{equations::Reference, BindingKind, Contract, Representation};
use crate::storage::{CellId, Store};
use crate::CoreError;
use std::collections::BTreeSet;
use typeql_protocol::refresh::{Address, Job, JobRole, SingleRow, Stage};

mod history;
mod incoming;

pub(super) use incoming::incoming_values;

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

/// Redirect only the verified physical scan, before printing. Both roles
/// of a self reference must see the same post-patch rows.
fn redirect(
    ctes: &mut crosschecks::Ctes,
    query: &mut Query,
    original: &str,
    replacement: RelationRef,
) -> Result<()> {
    let mut found = false;
    for body in ctes.iter_mut().map(|(_, body)| body).chain([query]) {
        body.visit_tables(&mut |name| found |= name == original);
        *body = body.map_tables(&|name| (name == original).then(|| replacement.clone()));
        let mut stale = false;
        body.visit_tables(&mut |name| stale |= name == original);
        if stale {
            return Err("unbound source in integrity check".into());
        }
    }
    if !found {
        return Err("integrity check did not read the pinned source".into());
    }
    Ok(())
}

fn check(id: String, ctes: &crosschecks::Ctes, query: Query, sql: Dialect) -> Result<Job> {
    Ok(Job {
        id,
        role: JobRole::Check,
        sql: relation::print_for(ctes, &query, sql)?,
    })
}

/// Count rows of the post-patch state, including all-NULL observations.
/// A breaking delivery can bypass transitions but never this invariant.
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

fn unique(column: &str, kind: P, sql: Dialect) -> Result<Job> {
    let value = Sql::column("s", column, kind, true);
    let count = Sql::call(Call::Count, [Sql::int(1)]).group_aggregate();
    let mut group = Select::new(vec![value.clone().aliased("value"), count.aliased("n")]);
    group.from = Some(From::aliased(stage(sql), "s"));
    group
        .clauses
        .push(Clause::Where(vec![value.clone().is_null(true)]));
    group.clauses.push(Clause::Group(vec![value]));
    let mut bad = Select::new(vec![Sql::column("g", "value", kind, false).aliased(column)]);
    bad.from = Some(From::aliased(RelationRef::Cte("counts".into()), "g"));
    bad.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Greater,
        Sql::column("g", "n", P::Int, false),
        Sql::int(1),
        false,
    )]));
    check(
        format!("unique_{column}"),
        &vec![("counts".into(), group.query())],
        bad.query(),
        sql,
    )
}

struct Table<'a> {
    rows: TestRelation<'a>,
    domain: CellId,
    /// Inline catalogs are immutable model inputs, without a database address.
    address: Option<Address>,
}

impl Table<'_> {
    fn managed(&self) -> bool {
        matches!(self.rows.representation.fill, Fill::Changes(_))
    }

    /// Validate a witness before redirecting self references or dropping
    /// the binding name. The SQL and discovery must use the same owner.
    fn pin(
        &self,
        ctes: &mut crosschecks::Ctes,
        query: &mut Query,
        resolve_alias: impl Fn(&str, Option<&BTreeSet<String>>) -> Result<Address>,
    ) -> Result<Option<Address>> {
        let Some(alias) = self.address.as_ref().filter(|_| !self.managed()) else {
            return Ok(self.address.clone());
        };
        let scan = physical(alias);
        let demand = SourceDemand::from_query(ctes, query);
        let columns = demand.scans.get(&scan).and_then(Option::as_ref);
        let owner = resolve_alias(&self.rows.representation.name, columns)?;
        if owner.scan() != scan {
            redirect(ctes, query, &scan, RelationRef::Table(physical(&owner)))?;
        }
        Ok(Some(owner))
    }
}

/// Each distinct selected receiver is checked independently (buyer and
/// seller are different roles). For a narrowed receiver, also require a
/// witness that its keys belong to the promised subset.
fn groups<'a>(
    store: &Store,
    actual: &'a Table<'_>,
    required_domain: Option<CellId>,
) -> Result<Vec<(CellId, Vec<Reference<'a>>)>> {
    let mut groups: Vec<(CellId, Vec<Reference<'a>>)> = Vec::new();
    for equation in &actual.rows.equations {
        let Some(reference) = equation.reference_key(store)? else {
            continue;
        };
        let mut domains = vec![reference.domain];
        if let Some((subset, _)) = reference.membership(store)? {
            if subset != reference.domain {
                domains.push(subset);
            }
        }
        for domain in domains {
            if required_domain.is_some_and(|required| domain != required) {
                continue;
            }
            let probe = Reference { ..reference };
            if let Some((_, keys)) = groups
                .iter_mut()
                .find(|(d, keys)| *d == domain && keys[0].receiver == reference.receiver)
            {
                keys.push(probe);
            } else {
                groups.push((domain, vec![probe]));
            }
        }
    }
    Ok(groups)
}

/// A stored key must resolve to exactly one row. An unmanaged witness
/// may itself violate uniqueness. Group without relying on that promise.
fn single(
    ctes: &mut crosschecks::Ctes,
    actual: &crosschecks::Rows,
    mut image: crosschecks::Rows,
) -> Result<Query> {
    let (_, kind) = image.value.as_ref().ok_or("missing key image")?;
    let value = Sql::column("g", "lookup_value", *kind, false);
    let mut keys = Select::new(vec![value.aliased("lookup_value")]);
    keys.from = Some(From::aliased(
        crosschecks::consistency::lookup(ctes, &image)?,
        "g",
    ));
    keys.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Equal,
        Sql::column("g", "multiplicity", P::Int, false),
        Sql::int(1),
        false,
    )]));
    ctes.push(("unique_keys".into(), keys.query()));
    image.source = RelationRef::Cte("unique_keys".into());
    image.value = Some(("lookup_value".into(), *kind));
    crosschecks::reference(actual, &image)
}

fn reference(
    store: &Store,
    actual: &Table<'_>,
    target: &Table<'_>,
    probes: &[Reference<'_>],
) -> Result<(crosschecks::Ctes, Query)> {
    let mut ctes = Vec::new();
    let violations = if let [probe] = probes {
        let (values, _) = crosschecks::read(
            store,
            &mut ctes,
            &actual.rows,
            None,
            Some(&probe.slot.label),
            &[],
        )?;
        let (image, _) = crosschecks::read(
            store,
            &mut ctes,
            &target.rows,
            Some(crosschecks::Projection::Image(probe.key)),
            None,
            &[],
        )?;
        single(&mut ctes, &values, image)?
    } else {
        let keys = probes
            .iter()
            .map(|probe| (probe.slot, probe.key, &target.rows))
            .collect::<Vec<_>>();
        crosschecks::consistency::violations(store, &mut ctes, &actual.rows, &keys)?
    };
    Ok((ctes, violations))
}

pub(crate) fn source_integrity(
    store: &Store,
    source: &Representation,
    dialect_name: &str,
    scope: HistoryScope<'_>,
    resolve_alias: impl Fn(&str, Option<&BTreeSet<String>>) -> Result<Address>,
) -> Result<(Vec<Address>, Vec<Job>, BTreeSet<String>)> {
    let sql = Dialect::try_from(dialect_name)?;
    let address_of_source = address(source)?;
    let source_key = sql.key(&address_of_source);
    let is_source = |a: &Address| sql.key(a) == source_key;
    let mut published = store.published_bindings(BindingKind::Table)?;
    published.extend(store.published_bindings(BindingKind::Catalog)?);
    let mut tables = Vec::new();
    for (binding, record) in &published {
        let Contract::Representation(rep) = &record.contract else {
            continue;
        };
        // Computed copies may legitimately lag their base. A check must
        // never read one as a witness to the current source cut.
        if rep.optional || matches!(rep.fill, Fill::Refresh(_)) {
            continue;
        }
        let domain = rep.domain.cell(store)?;
        tables.push(Table {
            domain: store
                .cell_dimension_domain(&domain)?
                .ok_or("missing source domain")?
                .key()?,
            rows: TestRelation::new(store, binding, rep)?,
            address: rep.storage.table().map(|(database, table)| Address {
                database: database.into(),
                table: table.into(),
            }),
        });
    }
    let staged = tables
        .iter()
        .find(|t| t.rows.representation.name == source.name)
        .ok_or("missing published ingest source")?;
    let mut reads = BTreeSet::new();
    let mut catalogs = BTreeSet::new();
    let mut jobs = Vec::new();
    relation::with_interning(|| {
        Type::with_proof_memo(|| {
            if crate::history::domain(source.domain.cell(store)?, &mut store.fetch())?
                .is_some_and(|domain| domain.kind == crate::history::Kind::History)
            {
                return history::checks(store, &tables, &address_of_source, sql, scope);
            }
            // The row key is checked by normalization. Other inverse metrics
            // can collide with unchanged rows, including in breaking batches.
            for slot in &staged.rows.equations {
                let Some(name) = &slot.column else { continue };
                if staged.rows.key.as_slice() == [name.as_str()] {
                    continue;
                }
                if matches!(store.require_result(&slot.target)?.value, Value::Metric(plan) if plan.unique)
                {
                    jobs.push(unique(name, P::logical(&staged.rows.columns[name])?, sql)?);
                }
            }
            for actual in tables.iter().filter(|t| t.managed()) {
                crate::interrupt::check()?;
                // Outbound references need their key image. For incoming
                // references, deletion or a changed alternate ID can orphan a
                // completely untouched referencing row.
                let actual_address = actual
                    .address
                    .as_ref()
                    .ok_or("expected physical ingest source")?;
                let inbound = !is_source(actual_address);
                for (domain, probes) in groups(store, actual, inbound.then_some(staged.domain))? {
                    let mut candidates = tables
                        .iter()
                        .filter(|t| {
                            t.domain == domain
                                && (!inbound || t.address.as_ref().is_some_and(is_source))
                        })
                        .collect::<Vec<_>>();
                    candidates.sort_by_key(|t| {
                        (
                            !t.address.as_ref().is_some_and(is_source),
                            !t.managed(),
                            t.address.is_some(),
                            t.rows.binding,
                        )
                    });
                    let column = probes[0].slot.display_name();
                    let id = format!(
                        "reference_{}_{}.{column}",
                        jobs.len(),
                        physical(actual_address)
                    );
                    let mut failure = None;
                    let mut selected = None;
                    let witness = |target: &Table<'_>| -> Result<_> {
                        let (mut ctes, mut query) = reference(store, actual, target, &probes)?;
                        let pin = target.pin(&mut ctes, &mut query, &resolve_alias)?;
                        redirect(
                            &mut ctes,
                            &mut query,
                            &physical(&address_of_source),
                            stage(sql),
                        )?;
                        Ok((pin, check(id.clone(), &ctes, query, sql)?))
                    };
                    for target in candidates {
                        match witness(target) {
                            Ok((pin, job)) => {
                                selected = Some((target, pin, job));
                                break;
                            }
                            Err(error) if error.invalidates_data_test() => return Err(error),
                            Err(error) => failure = Some(error),
                        }
                    }
                    let (target, pin, job) = selected.ok_or_else(|| {
                        CoreError::UnavailableReference(format!(
                            "{}.{}: no_evidence: {}",
                            actual.rows.representation.name,
                            column,
                            failure.map_or_else(
                                || "no complete reference key image".into(),
                                |e| e.to_string()
                            )
                        ))
                    })?;
                    if inbound {
                        reads.insert(actual_address.clone());
                    } else if let Some(addr) = pin {
                        if !is_source(&addr) {
                            reads.insert(addr);
                        }
                    } else {
                        catalogs.insert(target.rows.binding.to_owned());
                    }
                    jobs.push(job);
                }
            }
            Ok((reads.into_iter().collect(), jobs, catalogs))
        })
    })
}

#[cfg(test)]
mod tests;

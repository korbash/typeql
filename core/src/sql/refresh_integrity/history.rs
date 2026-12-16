//! Integrity of references into an append-only history. The reference
//! declaration selects its target and roles. No live copy or display key is
//! used as evidence for another population.
use super::*;
use crate::{
    history::{self, Domain, Kind},
    semantic_plan::evaluation::Evaluator,
    sql::{
        fact_predicate,
        planner::refresh_reads::{project, source_columns, RefreshReads},
        relation::{JoinClause, JoinKey},
    },
    storage::{
        bindings::history::key_paths,
        cell_operation::{Member, Operation},
        CellFormula, LocalCells,
    },
};
use std::collections::BTreeMap;

mod delivery;

type Column = (String, P);
type Columns = BTreeMap<Vec<String>, Column>;

struct Archive {
    domain: Domain,
    address: Address,
    rows: RelationRef,
    columns: Columns,
    slots: Vec<Column>,
    projections: BTreeMap<String, CellId>,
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

    fn key(&self, domain: &Domain) -> Result<Vec<Column>> {
        key_paths(domain)?
            .iter()
            .map(|path| self.column(path))
            .collect()
    }

    fn contains(&self, owner: &Domain, root: CellId) -> bool {
        match owner.kind {
            Kind::Branch(label) => self.domain.variants.get(&label) == Some(&owner.cell),
            Kind::History => self.domain.same_states(owner),
            _ => self.domain.cell == root,
        }
    }

    fn state_columns(&self) -> Result<Vec<(String, CellId, P)>> {
        let mut state = self.key(&self.domain)?;
        state.push(self.column(&["version".into()])?);
        state
            .into_iter()
            .map(|(name, carrier)| {
                let metric = *self
                    .projections
                    .get(&name)
                    .ok_or("missing history key projection")?;
                Ok((name, metric, carrier))
            })
            .collect()
    }

    // The logical ID on current() or key:image() belongs to that
    // population. An ID read on the parent history would cross a change
    // of grain and could supply a key from a different revision.
    fn identity_columns(
        &self,
        store: &Store,
        reference: &Domain,
        population: CellId,
        local: &mut LocalCells,
    ) -> Result<Vec<(String, CellId, P)>> {
        let mut evaluator = Evaluator::new(&store.sdk_types())?;
        let mut add = |formula| -> Result<CellId> {
            Ok(store.temporary_cell(&mut evaluator, local, formula)?.0)
        };
        let id = add(history::field(population, "id"))?;
        if reference.fields.get("id") != Some(&id) {
            return Err(CoreError::UnavailableReference(
                "no_evidence: different history ID declaration".into(),
            ));
        }
        let mut columns = Vec::new();
        for path in key_paths(reference)? {
            let (name, carrier) = self.column(&path)?;
            let mut metric = id;
            for role in path.into_iter().skip(1) {
                metric = add(history::recipe(
                    Operation::Member(Member {
                        projection: true,
                        name: Some(role),
                        ..Default::default()
                    }),
                    [metric],
                ))?;
            }
            columns.push((name, metric, carrier));
        }
        Ok(columns)
    }
}

// Enumerate the exact input or result of current() or key:image(). The general
// planner translates the filter on the original cells. Only a pinned
// managed source or a catalog can supply evidence, never a lagging copy.
fn filtered(
    store: &Store,
    mut local: LocalCells,
    root: CellId,
    mut columns: Vec<(String, CellId, P)>,
    inputs: &RefreshReads,
    ctes: &mut crosschecks::Ctes,
) -> Result<(RelationRef, SourceDemand)> {
    let mut evaluator = Evaluator::new(&store.sdk_types())?;
    for (_, metric, _) in &mut columns {
        *metric = store
            .temporary_cell(
                &mut evaluator,
                &mut local,
                CellFormula::application(root, *metric),
            )?
            .0;
    }
    let demand = source_columns(store, &local, &root, &columns, inputs)?;
    let mut selected = inputs.clone();
    selected
        .pins
        .retain(|scan, _| demand.scans.contains_key(scan));
    selected.bound_catalogs = Some(demand.catalogs.clone());
    let rows = project(store, &local, &root, &columns, &selected, None, ctes)?;
    Ok((rows, demand))
}

fn unfiltered(store: &Store, mut node: CellId) -> Result<CellId> {
    let mut fetch = store.fetch();
    while let Some((parent, _)) =
        Evaluator::filter_inputs(store.require_cell(&node)?.formula.clone(), &mut fetch)?
    {
        crate::interrupt::check()?;
        node = parent;
    }
    history::unwrapped(node, &mut fetch)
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

fn reference_keys(
    ctes: &mut crosschecks::Ctes,
    rows: RelationRef,
    key: &[Column],
    kind: Kind,
    revision: &Column,
    version: &Column,
) -> Query {
    if kind != Kind::Current {
        // A branch describes the selected revision, even if a later
        // revision of the same identity was deleted or recreated.
        let predicate = match kind {
            Kind::Branch(Some(tag)) => Some(Sql::binary(
                Operator::Equal,
                read("s", version),
                Sql::int(tag),
                true,
            )),
            Kind::Branch(None) => Some(read("s", version).is_null(false)),
            _ => None,
        };
        return group_keys(rows, key, count().aliased("n"), predicate);
    }
    // MAX is over the unfiltered archive, including Deleted. Look up
    // the selected state by all roles, then require a live observation.
    let latest = Sql::call(Call::Max, [read("s", revision)]).group_aggregate();
    ctes.push((
        "tips".into(),
        group_keys(rows.clone(), key, latest.aliased("revision"), None),
    ));
    let mut join = keys("s", key);
    join.push(JoinKey {
        probe: read("s", revision),
        column: "revision".into(),
        null_safe: false,
    });
    let group = key.iter().map(|c| read("s", c)).collect::<Vec<_>>();
    let mut output = group
        .iter()
        .enumerate()
        .map(|(index, c)| c.clone().aliased(&format!("k{index}")))
        .collect::<Vec<_>>();
    output.push(count().aliased("n"));
    let mut live = Select::new(output);
    live.from = Some(From::aliased(rows, "s"));
    live.joins.push(JoinClause::Equal {
        target: From::aliased(RelationRef::Cte("tips".into()), "t"),
        keys: join,
        inner: true,
    });
    live.clauses
        .push(Clause::Where(vec![read("s", version).is_null(true)]));
    live.clauses.push(Clause::Group(group));
    live.query()
}

fn unresolved(rows: RelationRef, state: &[Column], probe: &[Column], kind: Kind) -> Query {
    let mut output = vec![Sql::text("unresolved history reference").aliased("violation")];
    output.extend(
        state
            .iter()
            .chain(probe)
            .map(|c| read("d", c).aliased(&format!("value_{}", c.0))),
    );
    let mut select = Select::new(output);
    select.from = Some(From::aliased(rows, "d"));
    select.joins.push(JoinClause::keys(
        RelationRef::Cte("image".into()),
        "i",
        keys("d", probe),
    ));
    // No roles means a null reference. An incomplete key is never a
    // reference, even if the remaining roles happen to identify one row.
    let present = Sql::predicates(
        false,
        true,
        probe.iter().map(|c| read("d", c).is_null(true)),
    );
    let n = Sql::column("i", "n", P::Int, true);
    let invalid = if kind == Kind::Identity {
        // Several distinct revisions can witness one known key.
        n.is_null(false)
    } else {
        Sql::predicates(
            false,
            true,
            [
                n.clone().is_null(false),
                Sql::binary(Operator::NotEqual, n, Sql::int(1), true),
            ],
        )
    };
    select.clauses.push(Clause::Where(vec![present, invalid]));
    select.query()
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
        HistoryScope::Archive => archive.rows.clone(),
        HistoryScope::Delivery {
            lookups, probes, ..
        } => {
            let fields: Vec<_> = columns.iter().map(|c| c.0.clone()).collect();
            lookups.insert((archive.address.clone(), fields.clone()));
            probes.insert(crate::refresh::HistoryProbe {
                address: archive.address.clone(),
                columns: fields.clone(),
                local_fields: fields,
                changed: true,
                null_safe: true,
                version: Some(version),
            });
            delivery::inverse_rows(&mut ctes, sql, archive, &columns, &tag, version)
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
    tables: &[Table<'_>],
    staged: &Address,
    sql: Dialect,
    mut scope: HistoryScope<'_>,
) -> Result<(Vec<Address>, Vec<Job>, BTreeSet<String>)> {
    let mut archives = Vec::new();
    let mut fetch = store.fetch();
    let mut inputs =
        RefreshReads::new(sql.stage(Stage::Candidates(Some("history_reference"))), sql);
    let mut addresses = BTreeMap::new();
    for table in tables.iter().filter(|t| t.managed()) {
        let address = table.address.clone().ok_or("missing managed address")?;
        let rows = if &address == staged {
            match scope {
                HistoryScope::Archive => stage(sql),
                // This view includes the new pairs plus all earlier first
                // occurrences, including the unmaterialized prefix.
                HistoryScope::Delivery { .. } => {
                    RelationRef::Table(sql.stage(Stage::Before(staged)))
                }
            }
        } else {
            RelationRef::Table(physical(&address))
        };
        addresses.insert(physical(&address), address.clone());
        inputs.pins.insert(physical(&address), rows.clone());
        let root = table.rows.representation.domain.cell(store)?;
        let Some(domain) = history::domain(root, &mut fetch)?.filter(|d| d.kind == Kind::History)
        else {
            continue;
        };
        let mut columns = BTreeMap::new();
        let mut slots = Vec::new();
        for (name, path) in fact_predicate::history::paths(store, &table.rows)? {
            let carrier = P::logical(&table.rows.columns[&name])?;
            slots.push((name.clone(), carrier));
            columns.entry(path).or_insert((name, carrier));
        }
        archives.push(Archive {
            domain,
            address,
            rows,
            columns,
            slots,
            projections: table
                .rows
                .equations
                .iter()
                .map(|eq| (eq.label.clone(), eq.target))
                .collect(),
        });
    }
    let source = archives
        .iter()
        .find(|t| &t.address == staged)
        .ok_or("missing staged history")?;
    let mut pending = Vec::new();
    let mut jobs = Vec::new();
    let mut reads = BTreeSet::new();
    let mut catalogs = BTreeSet::new();
    for archive in &archives {
        let incoming = archive.address != source.address;
        let mut checked = BTreeSet::new();
        for (&version, fields) in &archive.domain.branches {
            for (name, field) in fields {
                crate::interrupt::check()?;
                if !incoming
                    && matches!(store.require_result(field)?.value, Value::Metric(plan) if plan.unique)
                {
                    jobs.push(inverse(sql, archive, version, name, &mut scope)?);
                }
                let Some(reference) = history::reference(*field, &mut fetch)? else {
                    continue;
                };
                if !checked.insert((name.clone(), reference.cell)) {
                    continue;
                }
                let (owner, filtered_result) = match reference.kind {
                    Kind::Identity | Kind::Current => {
                        let population = unfiltered(store, reference.cell)?;
                        let owner =
                            history::source_history(population, &mut fetch)?.ok_or_else(|| {
                                CoreError::UnavailableReference(format!(
                                    "{name}: no_evidence for history input"
                                ))
                            })?;
                        (owner, (population != reference.cell).then_some(population))
                    }
                    Kind::History | Kind::Filtered | Kind::Branch(_) => (reference.clone(), None),
                };
                // Appending never removes unfiltered identities or revisions.
                // Membership in a filtered input can change even on an
                // unchanged row when a different input of its predicate moves.
                if incoming
                    && filtered_result.is_none()
                    && owner.kind != Kind::Filtered
                    && (reference.kind != Kind::Current || !owner.same_states(&source.domain))
                {
                    continue;
                }
                let root = unfiltered(store, owner.cell)?;
                let target = archives
                    .iter()
                    .find(|t| t.contains(&owner, root))
                    .ok_or_else(|| {
                        CoreError::UnavailableReference(format!(
                            "{}.{name}: no_evidence: missing target history",
                            physical(&archive.address)
                        ))
                    })?;
                let state = archive.key(&archive.domain)?;
                let target_key = target.key(&reference)?;
                let mut probe = Vec::new();
                for (mut path, expected) in key_paths(&reference)?.into_iter().zip(&target_key) {
                    path.insert(0, name.clone());
                    let actual = archive.column(&path)?;
                    if actual.1 != expected.1 {
                        return Err(format!("{name}: incompatible reference key carriers").into());
                    }
                    probe.push(actual);
                }
                let mut ctes = Vec::new();
                let references = delivery::References {
                    archive,
                    target,
                    target_key: &target_key,
                    probe: &probe,
                    state: &state,
                    kind: reference.kind,
                };
                let (referring, candidates) = match scope {
                    HistoryScope::Archive => (archive.rows.clone(), target.rows.clone()),
                    HistoryScope::Delivery { batch, .. } => {
                        references.restrict(&mut ctes, sql, staged, batch)
                    }
                };
                let rows = if owner.kind == Kind::Filtered || filtered_result.is_some() {
                    let mut local = LocalCells::new();
                    let (root, columns) = if let Some(population) = filtered_result {
                        (
                            reference.cell,
                            target.identity_columns(store, &reference, population, &mut local)?,
                        )
                    } else {
                        (owner.cell, target.state_columns()?)
                    };
                    let mut pins = inputs.clone();
                    pins.pins.insert(physical(&target.address), candidates);
                    let (rows, demand) = filtered(store, local, root, columns, &pins, &mut ctes)
                        .map_err(|error| match error {
                            CoreError::UnavailableReference(reason) => {
                                CoreError::UnavailableReference(format!(
                                    "{}.{name}: no_evidence: {reason}",
                                    physical(&archive.address)
                                ))
                            }
                            error => error,
                        })?;
                    if incoming && !demand.scans.contains_key(&physical(staged)) {
                        continue;
                    }
                    if matches!(scope, HistoryScope::Delivery { .. }) {
                        delivery::verify_filter(store, &demand, target, &owner, &reference)
                            .map_err(|error| match error {
                                CoreError::UnavailableReference(reason) => {
                                    CoreError::UnavailableReference(format!(
                                        "{}.{name}: {reason}",
                                        physical(&archive.address)
                                    ))
                                }
                                error => error,
                            })?;
                    }
                    catalogs.extend(demand.catalogs);
                    for scan in demand.scans.keys() {
                        let address = addresses.get(scan).ok_or("unbound history filter input")?;
                        if address != staged {
                            reads.insert(address.clone());
                        }
                    }
                    rows
                } else {
                    candidates
                };
                if let HistoryScope::Delivery {
                    batch,
                    lookups,
                    probes,
                } = &mut scope
                {
                    references.probes(staged, probes);
                    if let Some(job) = references.pending(sql, staged, *batch, pending.len())? {
                        pending.push(job);
                    }
                    lookups.insert((
                        target.address.clone(),
                        target_key.iter().map(|c| c.0.clone()).collect(),
                    ));
                    // Prime the reverse index when the referring history is
                    // first populated, before the first change of its target.
                    if incoming || reference.kind == Kind::Current {
                        lookups.insert((
                            archive.address.clone(),
                            probe.iter().map(|c| c.0.clone()).collect(),
                        ));
                    }
                }
                let image = if filtered_result.is_some() {
                    // The planner has already chosen the latest revision
                    // and applied the predicate on the resulting facts.
                    group_keys(rows, &target_key, count().aliased("n"), None)
                } else {
                    let revision = target.column(&["revision".into()])?;
                    let tag = target.column(&["version".into()])?;
                    reference_keys(
                        &mut ctes,
                        rows,
                        &target_key,
                        reference.kind,
                        &revision,
                        &tag,
                    )
                };
                ctes.push(("image".into(), image));
                let query = unresolved(referring, &state, &probe, reference.kind);
                let id = format!(
                    "reference_{}_{}.{name}",
                    jobs.len(),
                    physical(&archive.address)
                );
                jobs.push(check(id, &ctes, query, sql)?);
                for input in [&archive.address, &target.address] {
                    if input != staged {
                        reads.insert(input.clone());
                    }
                }
            }
        }
    }
    // A conflicting external interval means the managed cut isn't ready.
    // Never classify that as a bad reference in the incoming delivery.
    pending.extend(jobs);
    Ok((reads.into_iter().collect(), pending, catalogs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn filtered_state_projection_uses_only_the_pinned_input() -> Result<()> {
        use crate::storage::{
            cell_operation::{Argument, Method, Operation},
            CellInput,
        };
        crate::sql::planner::refresh_reads::tests::model(|store, root, fields| {
            let mut local = LocalCells::new();
            let mut evaluator = Evaluator::new(&store.sdk_types())?;
            let mut add = |method, argument, inputs: &[CellId]| -> Result<CellId> {
                let formula = CellFormula {
                    operation: Operation::Call {
                        method,
                        arguments: vec![argument],
                    },
                    inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
                };
                Ok(store.temporary_cell(&mut evaluator, &mut local, formula)?.0)
            };
            let active = add(
                Method::Is,
                Argument::Scalar("active".into()),
                &[fields["STATUS"]],
            )?;
            let subset = add(Method::Filter, Argument::Input(1), &[root, active])?;
            let state = vec![
                ("key".into(), fields["BUYER"], P::Int),
                ("rev".into(), fields["ID"], P::Int),
                ("tag".into(), fields["STATUS"], P::Text),
            ];
            let mut inputs = RefreshReads::new("main.CHECK".into(), Dialect::Sqlite);
            inputs.pin("main.SOURCE", "main.PINNED")?;
            let mut ctes = Vec::new();
            let (rows, demand) = filtered(store, local.clone(), subset, state, &inputs, &mut ctes)?;
            assert_eq!(
                demand.scans.keys().map(String::as_str).collect::<Vec<_>>(),
                ["main.SOURCE"]
            );
            let image = reference_keys(
                &mut ctes,
                rows,
                &[("key".into(), P::Int)],
                Kind::Current,
                &("rev".into(), P::Int),
                &("tag".into(), P::Text),
            );
            let db = Connection::open_in_memory().unwrap();
            db.execute_batch(
                "CREATE TABLE PINNED(ID INTEGER, BUYER INTEGER, AMOUNT REAL, STATUS TEXT);
                 INSERT INTO PINNED VALUES (1,7,0,'active'), (2,7,0,'inactive'), (3,8,0,'inactive');",
            ).unwrap();
            let sql = relation::print_for(&ctes, &image, Dialect::Sqlite)?;
            let keys = db
                .prepare(&sql)
                .unwrap_or_else(|e| panic!("{e}\n{sql}"))
                .query_map([], |row| row.get::<_, i64>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(keys, [7]);

            // On the already chosen current facts the same predicate
            // must exclude buyer 7. The earlier active row is not a match.
            db.execute_batch(
                "CREATE VIEW LATEST AS SELECT * FROM PINNED
                    WHERE ID IN (SELECT MAX(ID) FROM PINNED GROUP BY BUYER);",
            )
            .unwrap();
            let mut projected = RefreshReads::new("main.CHECK".into(), Dialect::Sqlite);
            projected.pin("main.SOURCE", "main.LATEST")?;
            let mut ctes = Vec::new();
            let (rows, _) = filtered(
                store,
                local,
                subset,
                vec![("key".into(), fields["BUYER"], P::Int)],
                &projected,
                &mut ctes,
            )?;
            let image = group_keys(rows, &[("key".into(), P::Int)], count().aliased("n"), None);
            let sql = relation::print_for(&ctes, &image, Dialect::Sqlite)?;
            let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
            assert!(!statement.exists([]).unwrap());
            db.execute_batch("INSERT INTO PINNED VALUES (4,7,0,'active')")
                .unwrap();
            assert!(statement.exists([]).unwrap());
            Ok(())
        })
    }

    fn errors(db: &Connection, kind: Kind) -> Vec<i64> {
        errors_on(db, kind, None)
    }

    fn errors_on(db: &Connection, kind: Kind, only_revision: Option<i64>) -> Vec<i64> {
        let sql = relation::with_interning(|| {
            let revision = ("R".to_string(), P::Int);
            let version = ("V".to_string(), P::Int);
            let mut ids = vec![("TENANT".into(), P::Text), ("ID".into(), P::Int)];
            let mut probe = vec![("SHOP".into(), P::Text), ("BUYER_ID".into(), P::Int)];
            if matches!(kind, Kind::History | Kind::Branch(_) | Kind::Filtered) {
                ids.push(revision.clone());
                probe.push(("BUYER_REV".into(), P::Int));
            }
            let mut ctes = Vec::new();
            let mut rows = RelationRef::Table("USERS".into());
            if let Some(selected) = only_revision {
                let mut slice = Select::new(
                    [&ids[0], &ids[1], &revision, &version]
                        .into_iter()
                        .map(|column| read("h", column).aliased(&column.0))
                        .collect(),
                );
                slice.from = Some(From::aliased(rows, "h"));
                slice.clauses.push(Clause::Where(vec![Sql::binary(
                    Operator::Equal,
                    read("h", &revision),
                    Sql::int(selected),
                    true,
                )]));
                ctes.push(("states".into(), slice.query()));
                rows = RelationRef::Cte("states".into());
            }
            let key = reference_keys(&mut ctes, rows, &ids, kind, &revision, &version);
            ctes.push(("image".into(), key));
            let bad = unresolved(
                RelationRef::Table("DEALS".into()),
                &[("ID".into(), P::Int)],
                &probe,
                kind,
            );
            relation::print_for(&ctes, &bad, Dialect::Snowflake).unwrap();
            relation::print_for(&ctes, &bad, Dialect::Sqlite).unwrap()
        });
        let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
        let mut errors = statement
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<i64>>>()
            .unwrap();
        errors.sort();
        errors
    }

    #[test]
    fn deleted_targets_still_witness_identity_and_specific_revision() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE USERS(TENANT, ID, R, V);
             CREATE TABLE DEALS(ID, SHOP, BUYER_ID, BUYER_REV);
             INSERT INTO USERS VALUES ('A',7,1,1),('A',7,5,NULL),('B',7,1,NULL),('B',7,2,1);
             INSERT INTO DEALS VALUES (1,'A',7,1),(2,'A',7,5),(3,'B',7,5),
                (4,'B',7,2),(5,'A',99,1),(6,'A',NULL,NULL),(7,NULL,NULL,NULL);",
        )
        .unwrap();
        assert_eq!(errors(&db, Kind::Identity), [5, 6]);
        assert_eq!(errors(&db, Kind::Current), [1, 2, 5, 6]);
        assert_eq!(errors(&db, Kind::History), [3, 5, 6]);
        db.execute_batch("INSERT INTO USERS VALUES ('A',7,6,1),('B',7,3,NULL)")
            .unwrap();
        assert_eq!(errors(&db, Kind::Current), [3, 4, 5, 6]);
    }

    #[test]
    fn branches_select_exact_revisions_and_filters_precede_current_or_image() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE USERS(TENANT, ID, R, V);
             CREATE TABLE DEALS(ID, SHOP, BUYER_ID, BUYER_REV);
             INSERT INTO USERS VALUES ('A',7,1,1),('A',7,2,2),('A',7,5,NULL),
                                    ('B',7,1,1),('B',7,3,2);
             INSERT INTO DEALS VALUES (1,'A',7,1),(2,'A',7,2),(3,'A',7,5),
                                     (4,'B',7,1),(5,'B',7,3),(6,'B',7,9);",
        )
        .unwrap();
        assert_eq!(errors(&db, Kind::Branch(Some(1))), [2, 3, 5, 6]);
        assert_eq!(errors(&db, Kind::Branch(Some(2))), [1, 3, 4, 6]);
        assert_eq!(errors(&db, Kind::Branch(None)), [1, 2, 4, 5, 6]);
        assert_eq!(errors(&db, Kind::History), [6]);
        assert_eq!(errors(&db, Kind::Current), [1, 2, 3]);
        assert_eq!(errors_on(&db, Kind::Filtered, Some(1)), [2, 3, 5, 6]);
        assert!(errors_on(&db, Kind::Current, Some(1)).is_empty());
        assert_eq!(errors_on(&db, Kind::Current, Some(5)), [1, 2, 3, 4, 5, 6]);
        assert_eq!(errors_on(&db, Kind::Identity, Some(5)), [4, 5, 6]);
        db.execute_batch("INSERT INTO USERS VALUES ('B',7,5,1)")
            .unwrap();
        assert_eq!(errors_on(&db, Kind::Current, Some(5)), [1, 2, 3]);
        assert!(errors_on(&db, Kind::Identity, Some(5)).is_empty());
    }
}

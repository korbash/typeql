//! Contracts over logical populations, checked before display and
//! independently of any stored realization of the derived population.
use super::*;
use crate::sql::{ResultColumn, ResultColumnType};
use crate::storage::{CellInput, CellNameKey};
use sql::Assertion;

pub(super) struct Guarantee {
    label: String,
    id: String,
    root: CellId,
    assertion: Assertion,
    location: Option<crate::lua_boundary::DeclarationLocation>,
}

pub(super) fn declarations(store: &Store) -> Result<Vec<Guarantee>> {
    let mut contracts = Vec::new();
    let mut partitions = BTreeMap::new();
    let mut histories = BTreeSet::new();
    for (key, name) in store.cell_names()? {
        if matches!(
            key,
            CellNameKey::LocalValidation { .. } | CellNameKey::Object { .. }
        ) && name.source.is_none()
            && !key.builtin()
        {
            let root = crate::history::unwrapped(name.cell, &mut store.fetch())?;
            let cell = store.require_cell(&root)?;
            if matches!(cell.formula.operation, Operation::History)
                && matches!(key, CellNameKey::Object { .. })
                && histories.insert(root)
            {
                let mut fetch = store.fetch();
                let Some(history) = crate::history::domain(root, &mut fetch)? else { continue };
                for (role, &field) in &history.fields {
                    if crate::history::structural_role(role) { continue; }
                    // One promise of all branches is checked on the history,
                    // different ones each on the states of their own branch.
                    let promises = match crate::history::reference(field, &mut fetch)? {
                        Some(target) => vec![(None, root, field, target)],
                        None => {
                            let mut promises = vec![];
                            for (label, fields) in &history.branches {
                                let (Some(&branch), Some(&declared)) =
                                    (history.variants.get(&Some(*label)), fields.get(role)) else { continue };
                                if let Some(target) = crate::history::reference(declared, &mut fetch)? {
                                    promises.push((Some(label), branch, declared, target));
                                }
                            }
                            promises
                        }
                    };
                    for (label, states, field, target) in promises {
                        if target.kind != crate::history::Kind::Known
                            || target.cell == crate::history::unfiltered(target.cell, &mut fetch)? {
                            continue;
                        }
                        let versions = label.map(|label| format!(" в версиях {label}")).unwrap_or_default();
                        contracts.push(Guarantee {
                            label: format!("{}.{role}{versions}",key.diagnostic()),
                            id: fingerprint(&("primary_reference", states, field, target.cell))?,
                            root: states,
                            assertion: Assertion::Reference { field, target: target.cell },
                            location: name.metadata.definition().cloned(),
                        });
                    }
                }
            }
            if matches!(cell.formula.operation, Operation::OneOf)
                && matches!(cell.result.value, Value::Set { .. })
            {
                let label = if matches!(key, CellNameKey::Object { .. }) {
                    key.diagnostic()
                } else {
                    "one_of".to_owned()
                };
                partitions
                    .entry(root)
                    .or_insert((label, name.metadata.definition().cloned()));
            }
            continue;
        }
        if key.domain().is_none() {
            continue;
        }
        let Some(formula) = store.formula(&name.cell)? else {
            continue;
        };
        // A secondary reader trusts a typed key, but cannot supply its own
        // evidence. Check it against the primary population independently.
        if matches!(formula.operation, Operation::SourceField { .. }) {
            let Some(CellInput::Cell(root)) = formula.inputs.first() else { continue };
            let mut fetch = store.fetch();
            let Some(target) = crate::history::reference(name.cell, &mut fetch)? else { continue };
            if target.kind == crate::history::Kind::Known
                && target.cell == crate::history::unfiltered(target.cell, &mut fetch)?
                && crate::history::domain(*root, &mut fetch)?.is_none()
            {
                // A named Known field carries an identity-only type to avoid
                // cycles through payload declarations. For enumeration follow
                // its saved Name to the complete history in this snapshot.
                let population = match formula.inputs.last() {
                    Some(CellInput::Name(address)) => {
                        let binding = store.cell_get_name(address)?.ok_or("missing Known name")?;
                        crate::history::unwrapped(binding.cell, &mut fetch)?
                    }
                    _ => target.cell,
                };
                contracts.push(Guarantee {
                    label: key.diagnostic(),
                    id: fingerprint(&("secondary_reference", root, name.cell, population))?,
                    root: *root,
                    assertion: Assertion::Reference { field: name.cell, target: population },
                    location: name.metadata.definition().cloned(),
                });
            }
            continue;
        }
        if !matches!(formula.operation, Operation::Formula { unique: true }) {
            continue;
        }
        let Some(crate::storage::CellInput::Cell(root)) = formula.inputs.first() else {
            return Err("inverse metric without a declared population".into());
        };
        contracts.push(Guarantee {
            label: key.diagnostic(),
            id: fingerprint(&("metric_inverse", &key, name.cell))?,
            root: *root,
            assertion: Assertion::Inverse(name.cell),
            location: name.metadata.definition().cloned(),
        });
    }
    for (root, (label, location)) in partitions {
        let parts = possible_intersections(store, &root)?;
        if !parts.is_empty() {
            contracts.push(Guarantee {
                label,
                id: fingerprint(&("one_of", root))?,
                root,
                assertion: Assertion::Partition(parts),
                location,
            });
        }
    }
    Ok(contracts)
}

/// Independent roots and distinct cube levels require no SQL. In a mixed
/// union, an unrelated branch must not require storage to check the rest.
fn possible_intersections(store: &Store, root: &CellId) -> Result<Vec<usize>> {
    let cell = store.require_cell(root)?;
    let mut domains = Vec::new();
    for input in &cell.formula.inputs {
        let CellInput::Cell(input) = input else {
            continue;
        };
        let member = store.require_cell(input)?;
        domains.push(match &member.result.r#type {
            StaticType::Set(dtype) => dtype.clone(),
            // As in membership_target, an ordinary metric denotes Defined(f).
            // A parameter selects a value of its result type instead.
            StaticType::Metric(metric)
                if crate::semantic_plan::values::is_parameter(input, store.fetch())? =>
            {
                metric.result.clone()
            }
            StaticType::Metric(metric)
                if metric.result.subtype(&Type::builtin(BuiltinKind::Null))? =>
            {
                Type::empty()
            }
            StaticType::Metric(metric) => metric.domain.clone(),
            _ => return Err(CoreError::Internal("invalid one_of member".into())),
        });
    }
    let mut needed = vec![false; domains.len()];
    Type::compare_candidates(domains.iter(), |i, j| {
        if !(needed[i] && needed[j]) && !domains[i].disjoint(&domains[j])? {
            needed[i] = true;
            needed[j] = true;
        }
        Ok(true)
    })?;
    Ok(needed
        .into_iter()
        .enumerate()
        .filter_map(|(i, yes)| yes.then_some(i))
        .collect())
}

/// An inverse guarantee can span multiple nominal readers of one table.
/// Allow their row filters, but pin the physical address only once. The
/// aggregate fingerprint must change if *any* of its reader contracts changes.
/// A derived binding or an ambiguous address split cannot serve as a witness.
pub(super) fn record(
    store: &Store,
    tests: &mut Vec<DataTest>,
    mut batch: Option<&mut Batch>,
    guarantees: Vec<Guarantee>,
    by_scan: &BTreeMap<String, Vec<&Table<'_>>>,
    independent: &Arc<BTreeSet<String>>,
) -> Result<()> {
    let mut sources = BTreeMap::new();
    let mut bindings = BTreeSet::new();
    let mut readers = BTreeMap::new();
    let mut references = Arc::clone(independent);
    for group in by_scan.values() {
        let Some(first) = group.first() else {
            continue;
        };
        let address = first.rows.representation.storage.table();
        // A single ordinary reader of a stored current() can be the
        // subject of a reference check. Keep its aliases out of the
        // evidence: only primary histories can enumerate Known.
        if group.len() > 1 {
            if let Some(i) = group.iter().position(|t| t.is_base()) {
                let reader = group[i];
                if group.iter().enumerate().all(|(j, t)| {
                    t.rows.representation.storage.table() == address
                        && (i == j || matches!(t.derived, Some(CheckKind::Current)))
                }) && crate::history::domain(
                    reader.rows.representation.domain.cell(store)?, &mut store.fetch(),
                )?.is_none() {
                    Arc::make_mut(&mut references).insert(reader.rows.binding.to_owned());
                    readers.insert(reader.scan.as_str(), &group[i..=i]);
                }
            }
        }
        if !group.iter().all(|table| {
            table.is_base()
                && table.rows.representation.storage.table() == address
                && (group.len() == 1 || !table.rows.representation.row_conditions().is_empty())
        }) {
            continue;
        }
        sources.insert(first.scan.as_str(), group.as_slice());
        bindings.extend(group.iter().map(|table| table.rows.binding.to_owned()));
    }
    let inverse = Arc::new(bindings);
    readers.extend(sources.iter().map(|(&scan, &group)| (scan, group)));
    for guarantee in guarantees {
        let (base, allowed) = match guarantee.assertion {
            Assertion::Inverse(_) => (&sources, &inverse),
            Assertion::Reference { .. } if crate::history::domain(
                guarantee.root, &mut store.fetch(),
            )?.is_none() => (&readers, &references),
            Assertion::Partition(_) | Assertion::Reference { .. } => (&sources, independent),
        };
        guarantee.record(
            store,
            tests,
            batch.as_deref_mut(),
            base,
            Arc::clone(allowed),
        )?;
    }
    Ok(())
}

impl Guarantee {
    fn record(
        self,
        store: &Store,
        tests: &mut Vec<DataTest>,
        batch: Option<&mut Batch>,
        base: &BTreeMap<&str, &[&Table<'_>]>,
        allowed: Arc<BTreeSet<String>>,
    ) -> Result<()> {
        let Self {
            label,
            id,
            root,
            assertion,
            location,
        } = self;
        let mut inputs = BTreeMap::new();
        let query = sql::contract(store, &root, &assertion, allowed).and_then(|query| {
            // A standalone query can compare constants (e.g. Unit).
            // A batch job must have an independently pinned physical input.
            if query.scans.is_empty() && batch.is_some() {
                return Err(CoreError::UnavailableReference(
                    "нет физического входа пакетной проверки гарантии".into(),
                ));
            }
            for scan in &query.scans {
                match base.get(scan.as_str()).copied() {
                    Some([only]) => inputs.extend(batch::inputs(
                        store,
                        only.rows.binding,
                        only.rows.representation,
                    )?),
                    Some(group @ [first, ..]) if matches!(assertion, Assertion::Inverse(_)) => {
                        let (database, table) = first
                            .rows
                            .representation
                            .storage
                            .table()
                            .ok_or("physical table expected")?;
                        let mut contracts = group
                            .iter()
                            .map(|t| {
                                batch::input_contract(store, t.rows.binding, t.rows.representation)
                            })
                            .collect::<Result<Vec<_>>>()?;
                        contracts.sort_unstable();
                        let pin = fingerprint(&("logical_input", contracts))?;
                        inputs.insert(batch::address(database, table), pin);
                    }
                    _ => {
                        return Err(CoreError::UnavailableReference(
                            "не подтверждён вход проверки гарантии".into(),
                        ))
                    }
                }
            }
            Ok(query)
        });
        let (sql, summary, reason) = match query {
            Ok(q) => (Some(q.violations), Some(q.summary), None),
            Err(error) => (None, None, Some(error.data_test_reason()?)),
        };
        let (check, kind, unit, guarantee) = match assertion {
            Assertion::Inverse(_) => (
                "unique", CheckKind::Unique, Unit::Values,
                format!("Метрика {label} определена и инъективна на всей области объявления. Нарушение — NULL или значение, которое несут несколько фактов."),
            ),
            Assertion::Reference { .. } if crate::history::domain(root, &mut store.fetch())?.is_none() => (
                "reference", CheckKind::Reference, Unit::Rows,
                format!("Каждый непустой ключ ссылки {label} известен по первичным историям. Нарушение содержит ключ ссылки."),
            ),
            Assertion::Reference { .. } => (
                "reference", CheckKind::Reference, Unit::Rows,
                format!("Значение {label} принадлежит объявленному подмножеству известных ключей. Нарушение содержит ключ источника, ревизию и ключ ссылки."),
            ),
            Assertion::Partition(_) => (
                "partition", CheckKind::Partition, Unit::Facts,
                format!("Ветви one_of ({label}) попарно не пересекаются. Нарушение — факт в нескольких ветвях."),
            ),
        };
        if let Some(batch) = batch {
            let evidence = match sql {
                Some(sql) => Evidence::Sql {
                    sql,
                    parameters: vec![],
                },
                None => Evidence::NoEvidence {
                    reason: reason.expect("missing evidence"),
                },
            };
            return batch.comparison(
                batch::Plan::Recomputed,
                None,
                inputs,
                summary,
                Check {
                    id,
                    kind,
                    declarations: location.into_iter().collect(),
                    guarantee,
                    prerequisites: vec![],
                    unit,
                    evidence,
                },
            );
        }
        let column = |name: &str, kind| ResultColumn {
            name: name.into(),
            kind,
            nullable: false,
        };
        let result_columns = match (&sql, assertion) {
            (None, _) => vec![],
            (_, Assertion::Reference { target, .. }) => {
                let mut fetch = store.fetch();
                let source = crate::history::domain(root, &mut fetch)?;
                let linked = crate::history::reference_domain(target, &mut fetch)?.ok_or("missing target")?;
                source.into_iter().flat_map(|s| [("source_key", s.id), ("revision", s.revision)])
                    .chain([("target_key", linked.id)])
                    .map(|(name, dtype)| Ok(column(name, crate::model::PhysicalType::logical(&dtype)?.into())))
                    .collect::<Result<Vec<_>>>()?
            }
            (_, Assertion::Partition(_)) => vec![column("branches", ResultColumnType::Integer)],
            (_, Assertion::Inverse(_)) => vec![
                column("missing", ResultColumnType::Bool),
                column("occurrences", ResultColumnType::Integer),
            ],
        };
        tests.push(DataTest {
            id: format!("{check}:{label}:{id}"),
            fingerprint: id,
            check: check.into(),
            table: label.clone(),
            storage: TestStorage {
                database: String::new(),
                table: String::new(),
            },
            columns: vec![],
            subject: Some(label),
            premises: vec![],
            description: guarantee,
            origin: location.map(|p| TestOrigin {
                path: store.canonical_file_path(&p.path),
                line: p.line,
            }),
            outcome: if sql.is_some() {
                "query"
            } else {
                "no_evidence"
            }
            .into(),
            result_columns,
            reason,
            sql,
            error: None,
        });
        Ok(())
    }
}

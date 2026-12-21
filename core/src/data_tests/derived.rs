//! Recompute stored images, aggregate measures and windows. This pass never
//! publishes a storage proof. The consumer must also certify common input
//! versions and independent lineage for every multi-table job.
use super::{
    batch::{self, Batch},
    *,
};
use crate::formula::ExpressionKind;
use crate::semantic_plan::{
    source,
    values::{StageDepth, Value, ValueProperty},
    Expr,
};
use crate::sql::data_tests::derived as sql;
use crate::statistics::{Check, CheckKind, Evidence, Unit};
use crate::storage::bindings::{
    constraints::{identity, ReadConstraint},
    equations::Equation,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Follow the resolved expression, never the set of names considered during
/// overload selection. A projection of a staged population isn't a measure.
fn stage(store: &Store, metric: CellId) -> Result<Option<CheckKind>> {
    if StageDepth::derive(&metric, &mut store.fetch())?.0 == 0 {
        return Ok(None);
    }
    let mut pending = vec![metric];
    let mut seen = BTreeSet::new();
    while let Some(cell) = pending.pop() {
        crate::interrupt::check()?;
        if !seen.insert(cell) {
            continue;
        }
        let value = store.require_cell(&cell)?;
        let Value::Metric(plan) = &value.result.value else {
            continue;
        };
        if let Expr::Node(node) = &plan.expression {
            match &node.kind {
                ExpressionKind::Aggregate { .. } | ExpressionKind::First { .. } => {
                    return Ok(Some(CheckKind::Aggregate));
                }
                ExpressionKind::Window { .. } => return Ok(Some(CheckKind::Window)),
                _ => {}
            }
        }
        plan.expression.visit_inputs(&mut |input| {
            pending.push(*input);
            Ok(())
        })?;
    }
    Ok(None)
}

struct Table<'a> {
    rows: TestRelation<'a>,
    scan: String,
    derived: Option<CheckKind>,
    measures: Vec<(usize, CheckKind)>,
}

impl Table<'_> {
    fn is_base(&self) -> bool {
        self.derived.is_none() && self.measures.is_empty() && !self.rows.representation.optional
    }
}

fn declarations(
    store: &Store,
    binding: &str,
) -> Result<Vec<crate::lua_boundary::DeclarationLocation>> {
    Ok(origin(store, binding)?
        .into_iter()
        .map(|place| crate::lua_boundary::DeclarationLocation {
            path: place.path,
            line: place.line,
        })
        .collect())
}

fn record(
    store: &Store,
    batch: &mut Batch,
    table: &TestRelation<'_>,
    base: &BTreeMap<&str, &Table<'_>>,
    slot: Option<(&str, CellId)>,
    kind: CheckKind,
    comparison: Result<sql::Comparison>,
) -> Result<()> {
    let mut inputs = batch::inputs(store, table.binding, table.representation)?;
    let mut places = declarations(store, table.binding)?;
    let comparison = comparison.and_then(|query| {
        // Check the final plan too, including late reads introduced by
        // translating a lookup. An unknown scan cannot be attested.
        for scan in &query.scans {
            let input = base.get(scan.as_str()).ok_or_else(|| {
                CoreError::UnavailableReference(
                    "происхождение входа эталона не подтверждено".into(),
                )
            })?;
            inputs.extend(batch::inputs(
                store,
                input.rows.binding,
                input.rows.representation,
            )?);
            places.extend(declarations(store, input.rows.binding)?);
        }
        Ok(query)
    });
    let id = fingerprint(&("derived", kind, table.binding, slot, &inputs))?;
    let (evidence, summary, direct_subset) = match comparison {
        Ok(query) => {
            // Only a recomputation that actually scans the verified
            // histories can witness the stored image and its measures.
            if !table.representation.optional
                && !query.scans.is_empty()
                && query
                    .scans
                    .iter()
                    .all(|scan| batch.pinned.contains_key(base[scan.as_str()].rows.binding))
            {
                match slot {
                    None if kind == CheckKind::Image => {
                        let columns = table
                            .row_key
                            .parts
                            .iter()
                            .map(|part| part.column.clone())
                            .collect();
                        batch.pin_population(table, columns);
                    }
                    Some((label, _)) if kind == CheckKind::Aggregate => {
                        if let Some(checked) = batch.pinned.get_mut(table.binding) {
                            checked.slots.insert(label.into());
                        }
                    }
                    _ => {}
                }
            }
            let direct = slot.is_none()
                && kind == CheckKind::Subset
                && query.direct
                && !table.representation.optional;
            (
                Evidence::Sql {
                    sql: query.violations,
                    parameters: vec![],
                },
                Some(query.summary),
                direct.then_some(table.binding),
            )
        }
        Err(error) => (
            Evidence::NoEvidence {
                reason: format!(
                    "Не удалось независимо пересчитать данные ({})",
                    error.data_test_reason()?
                ),
            },
            None,
            None,
        ),
    };
    // A nominal source can itself store measures, which also trigger
    // this pass. It does not need a second nominal source to enumerate it.
    if slot.is_none()
        && (kind != CheckKind::Coverage
            || matches!(evidence, Evidence::Sql { .. })
            || source::for_cell(
                &table.representation.domain.cell(store)?,
                &mut store.fetch(),
            )?
            .nominal_domain()
            .is_none())
    {
        batch.coverage(store, table, batch::Role::Definition, &id, &evidence)?;
    }
    let guarantee = match slot {
        Some((name, _)) => format!("{}.{name} совпадает с пересчётом по исходным фактам на однозначно сопоставленных ключах", table.representation.name),
        None if table.representation.optional => format!("{} содержит только факты исходного множества, без повторов", table.representation.name),
        None => format!("{} содержит каждый ключ исходного множества ровно один раз и не содержит других ключей", table.representation.name),
    };
    batch.comparison(
        batch::Plan::Recomputed,
        direct_subset,
        inputs,
        summary,
        Check {
            id,
            kind,
            declarations: places,
            guarantee,
            prerequisites: vec![],
            unit: if slot.is_some() {
                Unit::Facts
            } else {
                Unit::Keys
            },
            evidence,
        },
    )
}

mod guarantee;

pub(super) fn append(store: &Store, batch: &mut Batch) -> Result<()> {
    build(store, Some(batch), &mut Vec::new())
}

pub(super) fn build(store: &Store, mut batch: Option<&mut Batch>, tests: &mut Vec<DataTest>) -> Result<()> {
    let guarantees = guarantee::declarations(store)?;
    if batch.is_none() && guarantees.is_empty() {
        return Ok(());
    }
    let published = store.published_bindings(BindingKind::Table)?;
    let mut tables = Vec::new();
    for (binding, physical) in &published {
        let Contract::Representation(rep) = &physical.contract else {
            continue;
        };
        let scan = identity(rep)?;
        let root = rep.domain.cell(store)?;
        let domain = source::for_cell(&root, &mut store.fetch())?;
        let history = crate::history::domain(root, &mut store.fetch())?;
        let derived = if let Some(history) = history {
            match history.kind {
                crate::history::Kind::History => None,
                crate::history::Kind::Identity => Some(CheckKind::Image),
                crate::history::Kind::Current => Some(CheckKind::Current),
                _ => Some(CheckKind::Subset),
            }
        } else if domain.is_image()
            || domain.is_group()
            || (domain.nominal_domain().is_some_and(Type::is_unit_carrier)
                && requires_unit(store, &root)?)
        {
            Some(CheckKind::Image)
        } else if domain.filter().is_some() {
            Some(CheckKind::Subset)
        } else {
            domain
                .nominal_domain()
                .is_none()
                .then_some(CheckKind::Coverage)
        };
        let rows = TestRelation::new(store, binding, rep)?;
        let mut measures = Vec::new();
        for (index, equation) in rows.equations.iter().enumerate() {
            if let Some(kind) = stage(store, equation.target)? {
                measures.push((index, kind));
            }
        }
        tables.push(Table {
            rows,
            scan,
            derived,
            measures,
        });
    }
    let mut by_scan = BTreeMap::<String, Vec<&Table<'_>>>::new();
    for table in &tables {
        by_scan
            .entry(table.scan.to_ascii_lowercase())
            .or_default()
            .push(table);
    }
    // Comparing a stored population with a recomputation still requires
    // independent inputs. Another alias of the same scan cannot attest it.
    let base = by_scan
        .values()
        .filter_map(|group| match group.as_slice() {
            [table] if table.is_base() => Some((table.scan.as_str(), *table)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let allowed = Arc::new(
        base.values()
            .map(|table| table.rows.binding.to_owned())
            .collect::<BTreeSet<_>>(),
    );
    if !guarantees.is_empty() {
        guarantee::record(
            store,
            tests,
            batch.as_deref_mut(),
            guarantees,
            &by_scan,
            &allowed,
        )?;
    }
    let Some(batch) = batch else { return Ok(()) };
    for table in &tables {
        if table.derived.is_none() && table.measures.is_empty() {
            continue;
        }
        let actual = &table.rows;
        let kind = table.derived.unwrap_or(CheckKind::Coverage);
        let reference = ReadConstraint::excluding(actual.representation)?;
        let key = actual.row_key.subjects(store, &actual.equations)?;
        let previous = batch.previous.clone();
        let compare = |slot: Option<&Equation>| {
            let Some(key) = &key else {
                return Err(CoreError::UnavailableReference(
                    "физический ключ не сопоставлен с ролями исходных фактов".into(),
                ));
            };
            // Matching two rows on the measure under test would make the
            // value comparison tautological. Coverage still checks the key.
            if slot.is_some_and(|equation| key.contains(&equation.term)) {
                return Err(CoreError::UnavailableReference(
                    "проверяемая мера входит в ключ сопоставления".into(),
                ));
            }
            sql::compile(store, actual, slot, allowed.clone(), &reference, &previous)
        };
        if !matches!(
            crate::history::domain(
                actual.representation.domain.cell(store)?,
                &mut store.fetch()
            )?
            .map(|h| h.kind),
            Some(crate::history::Kind::Identity | crate::history::Kind::Current)
        ) {
            record(store, batch, actual, &base, None, kind, compare(None))?;
        }
        for (index, kind) in &table.measures {
            let equation = &actual.equations[*index];
            let slot = Some((equation.label.as_str(), equation.target));
            record(
                store,
                batch,
                actual,
                &base,
                slot,
                *kind,
                compare(Some(equation)),
            )?;
        }
    }
    Ok(())
}

#[test]
fn derived_data_test_failures() -> Result<()> {
    super::failures::check_record(|store, rows, batch, error| {
        record(
            store,
            batch,
            &rows,
            &BTreeMap::new(),
            None,
            CheckKind::Image,
            Err(error),
        )
    })
}

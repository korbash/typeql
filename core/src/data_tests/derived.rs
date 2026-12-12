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
use crate::statistics::{Check, CheckKind, Counter, CounterSource, Evidence, Job, Unit};
use crate::storage::bindings::columns;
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
                ExpressionKind::Aggregate { .. } => return Ok(Some(CheckKind::Aggregate)),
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
    binding: &'a str,
    rep: &'a Representation,
    scan: String,
    derived: Option<CheckKind>,
    measures: Vec<(String, CellId, CheckKind)>,
}

impl Table<'_> {
    fn is_base(&self) -> bool {
        self.derived.is_none() && self.measures.is_empty() && !self.rep.optional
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
    table: &Table<'_>,
    base: &BTreeMap<&str, &Table<'_>>,
    slot: Option<(&str, CellId)>,
    kind: CheckKind,
    comparison: Result<sql::Comparison>,
) -> Result<()> {
    let mut inputs = batch::inputs(store, table.binding, table.rep)?;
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
            inputs.extend(batch::inputs(store, input.binding, input.rep)?);
            places.extend(declarations(store, input.binding)?);
        }
        Ok(query)
    });
    let id = fingerprint(&("derived", kind, table.binding, slot, &inputs))?;
    let evidence = match comparison {
        Ok(query) => {
            batch.add_job(Job {
                id: format!("derived-{id}"),
                sql: query.summary,
                parameters: vec![],
                inputs,
                columns: vec![Counter {
                    column: "C0".into(),
                    source: CounterSource::Violations {
                        checks: vec![id.clone()],
                    },
                }],
            });
            Evidence::Sql {
                sql: query.violations,
                parameters: vec![],
            }
        }
        Err(error) if error.invalidates_command() => return Err(error),
        Err(error) => Evidence::NoEvidence {
            reason: format!("Не удалось независимо пересчитать данные ({error})"),
        },
    };
    let guarantee = match slot {
        Some((name, _)) => format!("{}.{name} совпадает с пересчётом по исходным фактам на однозначно сопоставленных ключах", table.rep.name),
        None if table.rep.optional => format!("{} содержит только факты исходного множества, без повторов", table.rep.name),
        None => format!("{} содержит каждый ключ исходного множества ровно один раз и не содержит других ключей", table.rep.name),
    };
    batch.add_check(Check {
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
    });
    Ok(())
}

pub(super) fn append(store: &Store, batch: &mut Batch) -> Result<()> {
    let published = store.published_bindings(BindingKind::Table)?;
    let mut tables = Vec::new();
    let mut counts = BTreeMap::<String, usize>::new();
    for (binding, physical) in &published {
        let Contract::Representation(rep) = &physical.contract else {
            continue;
        };
        let Some((database, name)) = rep.storage.table() else {
            continue;
        };
        let scan = format!("{database}.{name}");
        *counts.entry(scan.to_ascii_lowercase()).or_default() += 1;
        let domain = source::for_cell(&rep.domain.cell(store)?, &mut store.fetch())?;
        let derived = if domain.is_image()
            || domain.is_group()
            || domain.nominal_domain().is_some_and(Type::is_unit_carrier)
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
        let mut measures = Vec::new();
        for (label, metric) in columns(store, &rep.selection.cell(store)?)? {
            if let Some(kind) = stage(store, metric)? {
                measures.push((label, metric, kind));
            }
        }
        tables.push(Table {
            binding,
            rep,
            scan,
            derived,
            measures,
        });
    }
    // A physical address published twice does not establish a second
    // independent input. Rebuild derived populations from nominal facts.
    let base = tables
        .iter()
        .filter(|table| table.is_base() && counts[&table.scan.to_ascii_lowercase()] == 1)
        .map(|table| (table.scan.as_str(), table))
        .collect::<BTreeMap<_, _>>();
    let allowed = Arc::new(
        base.values()
            .map(|table| table.binding.to_owned())
            .collect::<BTreeSet<_>>(),
    );
    for table in &tables {
        if table.derived.is_none() && table.measures.is_empty() {
            continue;
        }
        let actual = TestRelation::new(store, table.binding, table.rep)?;
        let kind = table.derived.unwrap_or(CheckKind::Coverage);
        let compare = |slot| sql::compile(store, &actual, slot, allowed.clone());
        record(store, batch, table, &base, None, kind, compare(None))?;
        for (label, metric, kind) in &table.measures {
            let slot = Some((label.as_str(), *metric));
            record(store, batch, table, &base, slot, *kind, compare(slot))?;
        }
    }
    Ok(())
}

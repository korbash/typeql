//! Rebuild a reference on base rows only. A table under test must not
//! participate in enumeration, key decoding, or a late translation miss.
use super::*;
use crate::sql::relation::{flat, Query};
use crate::sql::{planner, ResultColumn};
use crate::storage::{bindings::ReadKind, LocalCells};
use std::sync::Arc;

pub(super) fn restrict(eligible: &mut Vec<(String, Recovery)>, inputs: &BTreeSet<String>) {
    eligible.retain_mut(|(_, record)| {
        // No stored expression shortcuts, including stage servers. Fields of
        // a whole nominal read still supply the declared base properties.
        record.stored.clear();
        record.sources.retain(|_, binding| inputs.contains(binding));
        record
            .reads
            .retain(|read| read.kind == ReadKind::Whole && inputs.contains(&read.binding));
        record.parts.clear();
        record.discriminator = None;
        !record.reads.is_empty()
    });
}

type Input = (Vec<(String, Query)>, Query, Vec<ResultColumn>);

impl QueryRecoveries {
    pub(in crate::sql) fn reference(
        store: &Store,
        temporary: &LocalCells,
        root: &CellId,
        columns: &[(String, Option<CellId>)],
        inputs: Arc<BTreeSet<String>>,
    ) -> Core<Input> {
        struct Reset<'a>(&'a Store, Option<QueryRecoveries>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.query_recoveries.replace(self.1.take());
            }
        }
        let query = Self {
            reference_inputs: Some(inputs),
            ..Self::default()
        };
        let _reset = Reset(store, store.query_recoveries.replace(Some(query)));
        loop {
            let result = attempt(store, temporary, root, columns);
            if matches!(
                result,
                Err(Failure::NoStorage { .. } | Failure::Unsupported(..))
            ) && store
                .query_recoveries
                .borrow_mut()
                .as_mut()
                .unwrap()
                .retry(false)
            {
                crate::interrupt::planning_charge(1)?;
                continue;
            }
            return result.map_err(Failure::into_error);
        }
    }
}

fn attempt(
    store: &Store,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[(String, Option<CellId>)],
) -> Result<Input> {
    // Do not push reader restrictions through an independently checked
    // window. Read its entire population and keep its order and frame.
    // These are scalar projections with no display bindings.
    let formulas = crate::dimension_display::DisplayFormulas::default();
    let conditions = Default::default();
    let decisions = Default::default();
    let mut plan = planner::planner(store, temporary, &formulas, &conditions, &decisions, None)?;
    let (mut output, result_columns) = plan.display(root, columns, &[], None, None)?;
    let ctes = plan.finish(&mut output)?;
    if !plan.parameters.is_empty() {
        return planner::unsupported("a reference requiring values of query parameters");
    }
    let roles = planner::output_roles(&mut plan);
    let (ctes, output) = flat::normalize(&ctes, &output, &roles, &plan.layouts)?;
    Ok((ctes, output, result_columns))
}

#[test]
fn reference_requires_an_independent_enumerator_and_never_uses_saved_measures() {
    use crate::storage::bindings::{BindingCell, RecoveryRead, RecoveryRole, StoredFormula};
    let slot = BindingCell::named("record", "target");
    let mut record = Recovery {
        role: RecoveryRole::Automatic,
        target: slot.clone(),
        target_selection: slot.clone(),
        target_view: Default::default(),
        identity: "id".into(),
        fact_value: vec![],
        reads: vec![],
        parts: vec![],
        discriminator: None,
        sources: BTreeMap::new(),
        tables: vec![],
        lookups: vec![],
        stored: vec![],
    };
    for (name, kind) in [
        ("tested", ReadKind::Whole),
        ("copy", ReadKind::Whole),
        ("optional", ReadKind::Optional),
        ("base", ReadKind::Whole),
    ] {
        record.sources.insert(name.into(), name.into());
        record.stored.push(StoredFormula {
            formula: CellId::fixture("amount_sum"),
            table: name.into(),
            slot: "total".into(),
            kind,
            subject: String::new(),
            read: Some(record.reads.len()),
            cell: Some(slot.clone()),
            rule: String::new(),
            field: None,
        });
        record.reads.push(RecoveryRead {
            source: name.into(),
            binding: name.into(),
            kind,
            population: slot.clone(),
            fields: vec![],
        });
    }
    let mut eligible = vec![("events".to_owned(), record)];
    restrict(
        &mut eligible,
        &BTreeSet::from(["optional".into(), "base".into()]),
    );
    let selected = &eligible[0].1;
    assert_eq!(selected.reads.len(), 1);
    assert_eq!(selected.reads[0].binding, "base");
    assert!(selected.stored.is_empty());
    restrict(&mut eligible, &BTreeSet::new());
    assert!(eligible.is_empty());
}

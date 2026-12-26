//! Rebuild a reference on base rows only. A table under test must not
//! participate in enumeration, key decoding, or a late translation miss.
use super::*;
use crate::sql::data_tests::derived::Assertion;
use crate::sql::relation::{flat, Query};
use crate::sql::{
    planner::{self, Untrusted},
    ResultColumn,
};
use crate::storage::{
    bindings::{constraints::ReadConstraint, ReadKind},
    LocalCells,
};
use std::sync::Arc;

pub(super) fn restrict(eligible: &mut Vec<(String, Recovery)>, inputs: &BTreeSet<String>) {
    eligible.retain_mut(|(_, record)| {
        // No stored expression shortcuts, including stage servers. Fields of
        // a whole nominal read still supply the declared base properties.
        record.stored.clear();
        // A saved inverse proof may itself carry an excluded recovery.
        // Resolve its target under the same restriction when decoding a key.
        record.lookups.clear();
        record
            .reads
            .retain(|read| read.kind == ReadKind::Whole && inputs.contains(&read.binding));
        record.parts.clear();
        record.discriminator = None;
        let kept = record
            .reads
            .iter()
            .map(|read| &read.binding)
            .collect::<BTreeSet<_>>();
        record.sources.retain(|_, binding| kept.contains(&*binding));
        record.enumerators().next().is_some()
    });
}

type Input = (Vec<(String, Query)>, Query, Vec<ResultColumn>);

#[derive(Clone, Copy)]
enum Projection<'a> {
    Display(&'a [(String, Option<CellId>)]),
    Contract(&'a Assertion),
}

impl QueryRecoveries {
    pub(in crate::sql) fn contract(
        store: &Store, root: &CellId, assertion: &Assertion, inputs: Arc<BTreeSet<String>>,
    ) -> Core<(Vec<(String, Query)>, Query)> {
        let (stages, query, _) = Self::plan_reference(
            store, &LocalCells::default(), root, Projection::Contract(assertion), inputs, None
        )?;
        Ok((stages, query))
    }

    /// Also applies to implementation reads reached directly, without
    /// selecting another group (for example during inverse decoding).
    pub(in crate::sql) fn permits_reference(&self, binding: &str) -> bool {
        self.reference_inputs
            .as_ref()
            .is_none_or(|inputs| inputs.contains(binding))
    }

    /// A physical comparison uses the same planning path as a recomputation,
    /// with the additional restriction that all columns (including the key)
    /// come from this one publication, with the supplied untrusted types.
    pub(in crate::sql) fn pinned(
        store: &Store,
        temporary: &LocalCells,
        root: &CellId,
        columns: &[(String, Option<CellId>)],
        pin: &Untrusted,
    ) -> Core<Input> {
        let inputs = Arc::new(BTreeSet::from([pin.binding.clone()]));
        let result = Self::plan_reference(store, temporary, root, Projection::Display(columns), inputs, Some(pin))?;
        // Inline reads are checked by binding before lowering. Still verify
        // all SQL scans: even a deferred physical lookup is prohibited there.
        if !pin.verify(&result.0, &result.1)? && !matches!(pin.scan, ReadConstraint::Catalog) {
            return Err(crate::CoreError::UnavailableReference(
                "в плане сравнения отсутствует физический вход".into(),
            ));
        }
        Ok(result)
    }

    pub(in crate::sql) fn reference(
        store: &Store,
        temporary: &LocalCells,
        root: &CellId,
        columns: &[(String, Option<CellId>)],
        inputs: Arc<BTreeSet<String>>,
    ) -> Core<Input> {
        Self::plan_reference(store, temporary, root, Projection::Display(columns), inputs, None)
    }

    fn plan_reference(
        store: &Store,
        temporary: &LocalCells,
        root: &CellId,
        columns: Projection<'_>,
        inputs: Arc<BTreeSet<String>>,
        pin: Option<&Untrusted>,
    ) -> Core<Input> {
        let mut context = Attempt::direct(store);
        context.recoveries.get_mut().reference_inputs = Some(inputs);
        loop {
            let result = attempt(&context, temporary, root, columns, pin);
            if let Err(error @ (Failure::NoStorage { .. } | Failure::Unsupported(..))) = &result {
                let query = context.recoveries.get_mut();
                let place = query.place(error);
                if query.retry(false, place.as_deref()) {
                    crate::interrupt::planning_charge(1)?;
                    continue;
                }
            }
            let query = context.recoveries.get_mut();
            return result.map_err(|error| match error {
                error @ (Failure::NoStorage { .. } | Failure::Unsupported(..)) => {
                    query.exhausted(error).into_error()
                }
                error => error.into_error(),
            });
        }
    }
}

fn attempt(
    context: &Attempt<'_>,
    temporary: &LocalCells,
    root: &CellId,
    columns: Projection<'_>,
    pin: Option<&Untrusted>,
) -> Result<Input> {
    // Do not push reader restrictions through an independently checked
    // window. Read its entire population and keep its order and frame.
    // These are scalar projections with no display bindings.
    let conditions = Default::default();
    let decisions = Default::default();
    let mut plan = planner::planner(context, temporary, &conditions, &decisions, None)?;
    plan.untrusted = pin;
    let (mut output, result_columns) = match columns {
        Projection::Display(columns) => plan.display(root, columns, &[], None)?,
        Projection::Contract(Assertion::Inverse(metric)) => (plan.inverse_contract(root, metric)?, vec![]),
        Projection::Contract(Assertion::Reference { field, target }) =>
            (plan.history_reference_contract(root, field, target)?, vec![]),
        Projection::Contract(Assertion::Partition(parts)) => (plan.partition_contract(root, parts)?, vec![]),
    };
    if let Some(pin) = pin {
        if matches!(pin.scan, ReadConstraint::Catalog) && !plan.reads.reads_catalog(&pin.binding) {
            return Err(crate::CoreError::UnavailableReference(
                "в плане сравнения отсутствует выбранный каталог".into(),
            )
            .into());
        }
    }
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
    let inverse = crate::storage::bindings::KeyLookup {
        key: CellId::fixture("buyer_id"),
        table: "tested".into(),
        recovery: record.clone(),
        declaration: None,
    };
    record.lookups.push(inverse);
    let mut eligible = vec![("events".to_owned(), record)];
    restrict(
        &mut eligible,
        &BTreeSet::from(["optional".into(), "base".into()]),
    );
    let selected = &eligible[0].1;
    assert_eq!(selected.reads.len(), 1);
    assert_eq!(selected.reads[0].binding, "base");
    assert!(selected.stored.is_empty());
    assert!(selected.lookups.is_empty());
    assert_eq!(selected.sources.len(), 1);
    restrict(&mut eligible, &BTreeSet::new());
    assert!(eligible.is_empty());
}

#[test]
fn late_key_reads_cannot_escape_the_reference_or_reuse_another_attempt() {
    let reference = QueryRecoveries {
        reference_inputs: Some(Arc::new(BTreeSet::from(["base".into()]))),
        ..Default::default()
    };
    assert!(reference.permits_reference("base"));
    assert!(!reference.permits_reference("derived"));
    assert!(!reference.permits_reference("copy"));
    assert!(QueryRecoveries::default().permits_reference("derived"));
}

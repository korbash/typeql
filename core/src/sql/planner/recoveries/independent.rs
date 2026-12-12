//! Rebuild a reference on base rows only. A table under test must not
//! participate in enumeration, key decoding, or a late translation miss.
use super::*;
use crate::semantic_plan::subject::Term;
use crate::sql::relation::{flat, Query};
use crate::sql::{
    planner::{self, Untrusted},
    ResultColumn,
};
use crate::storage::bindings::equations::Equation;
use crate::storage::{bindings::ReadKind, LocalCells};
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

impl QueryRecoveries {
    /// Also applies to implementation reads reached directly, without
    /// selecting another group (for example during inverse decoding).
    pub(in crate::sql) fn permits_reference(&self, binding: &str) -> bool {
        self.reference_inputs
            .as_ref()
            .is_none_or(|inputs| inputs.contains(binding))
    }

    /// Resolve a scalar at a reference site, with an explicit set of
    /// eligible enumerators. Only the exact receiver and declaration domain
    /// determine which metrics to project. Both must be recoverable on the
    /// same occurrence of the target row, including when contract promises
    /// fail. Let the lowering report an unavailable row recipe and continue
    /// with the next probe. Independent enumerators are separate witnesses.
    pub(crate) fn reference_value<T: Copy, Q>(
        store: &Store,
        place: &[Equation],
        wanted: &Equation,
        inputs: impl IntoIterator<Item = (CellId, T)>,
        mut lower: impl FnMut(Option<&Equation>, Option<(T, CellId, CellId)>) -> Core<Q>,
    ) -> Core<Vec<(Option<T>, Q)>> {
        let mut unavailable = None;
        for direct in place.iter().filter(|slot| slot.term == wanted.term) {
            match lower(Some(direct), None) {
                Ok(plan) => return Ok(vec![(None, plan)]),
                Err(error) if error.invalidates_data_test() => return Err(error),
                Err(error) => unavailable = Some(error),
            }
        }
        // A row-local expression can be reconstructed without an equal
        // physical slot. The row solver decides which operations it supports.
        if !matches!(wanted.term, Term::Apply { .. } | Term::Leaf(_)) {
            match lower(None, None) {
                Ok(plan) => return Ok(vec![(None, plan)]),
                Err(error) if error.invalidates_data_test() => return Err(error),
                // Unrelated publications need no claim about one another.
                Err(_) => (),
            }
        }
        let mut probes = Vec::new();
        if matches!(wanted.term, Term::Apply { .. }) {
            for probe in place {
                if let Some(reference) = probe.reference_key(store)? {
                    if let Some((key, value)) = reference.projected(&wanted.term) {
                        probes.push((probe, reference.domain, key, value));
                    }
                }
            }
        }
        let mut plans = Vec::new();
        if !probes.is_empty() {
            for (domain, input) in inputs {
                for &(probe, target, key, value) in &probes {
                    if domain != target {
                        continue;
                    }
                    crate::interrupt::check()?;
                    match lower(Some(probe), Some((input, key, value))) {
                        Ok(plan) => {
                            plans.push((Some(input), plan));
                            break;
                        }
                        Err(error) if error.invalidates_data_test() => return Err(error),
                        Err(error) => unavailable = Some(error),
                    }
                }
            }
        }
        if plans.is_empty() {
            if let Some(error) = unavailable {
                return Err(error);
            }
            if matches!(wanted.term, Term::Apply { .. }) && wanted.reference_key(store)?.is_none() {
                return Err(crate::CoreError::UnavailableReference(
                    "нет независимой ссылки и полного источника выбранного значения".into(),
                ));
            }
        }
        Ok(plans)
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
        let result = Self::plan_reference(store, temporary, root, columns, inputs, Some(pin))?;
        if !pin.verify(&result.0, &result.1)? {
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
        Self::plan_reference(store, temporary, root, columns, inputs, None)
    }

    fn plan_reference(
        store: &Store,
        temporary: &LocalCells,
        root: &CellId,
        columns: &[(String, Option<CellId>)],
        inputs: Arc<BTreeSet<String>>,
        pin: Option<&Untrusted>,
    ) -> Core<Input> {
        let mut context = Attempt::direct(store);
        context.recoveries.get_mut().reference_inputs = Some(inputs);
        loop {
            let result = attempt(&context, temporary, root, columns, pin);
            if matches!(
                result,
                Err(Failure::NoStorage { .. } | Failure::Unsupported(..))
            ) && context.recoveries.get_mut().retry(false)
            {
                crate::interrupt::planning_charge(1)?;
                continue;
            }
            return result.map_err(Failure::into_error);
        }
    }
}

fn attempt(
    context: &Attempt<'_>,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[(String, Option<CellId>)],
    pin: Option<&Untrusted>,
) -> Result<Input> {
    // Do not push reader restrictions through an independently checked
    // window. Read its entire population and keep its order and frame.
    // These are scalar projections with no display bindings.
    let formulas = crate::dimension_display::DisplayFormulas::default();
    let conditions = Default::default();
    let decisions = Default::default();
    let mut plan = planner::planner(context, temporary, &formulas, &conditions, &decisions, None)?;
    plan.untrusted = pin;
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

#[test]
fn a_failed_projection_does_not_hide_an_equivalent_recoverable_slot() {
    use crate::semantic_plan::{identity::BuiltinKind, subject::Term, Type};
    let store = Store::memory().unwrap();
    let metric = CellId::fixture("metric");
    let slot = |label: &str| Equation {
        label: label.into(),
        target: metric,
        term: Term::Leaf(metric),
        expression: None,
        columns: BTreeSet::from([label.to_owned()]),
        result: Type::builtin(BuiltinKind::String),
        column: Some(label.into()),
    };
    let place = [slot("first"), slot("second")];
    let plans = QueryRecoveries::reference_value(
        &store,
        &place,
        &slot("copy"),
        std::iter::empty::<(CellId, ())>(),
        |input, _| {
            let input = input.expect("a direct slot");
            if input.label == "first" {
                return Err(crate::CoreError::UnavailableReference(
                    "unsupported carrier".into(),
                ));
            }
            Ok(input.label.clone())
        },
    )
    .unwrap();
    assert_eq!(plans, vec![(None, "second".to_owned())]);
}

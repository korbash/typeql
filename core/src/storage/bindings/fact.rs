//! External facts are identified by their logical declarations. Interpret the
//! same equations at publication and when reading a saved refresh definition.
use super::Operation;
use crate::{
    semantic_plan::{
        domains::Domain,
        evaluation::{current_fact_input, when_fields},
        identity::BuiltinKind,
        subject::{self, Term},
        values::{StaticType, Value},
        Type,
    },
    storage::{CellId, CellInput, ReadCells},
};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, crate::CoreError>;

/// A direct value of the current fact. A relation with a field of the
/// same name refers to another fact and retains its application in the term.
pub(crate) fn direct_field(metric: CellId, fetch: &mut dyn ReadCells) -> Result<Option<CellId>> {
    let Term::Leaf(field) = subject::term(&metric, fetch)? else {
        return Ok(None);
    };
    field_origin(metric, field, fetch)
}

/// A leaf identifies an equivalent computation, not necessarily a saved
/// cell. In particular a role on a filtered product can have the synthetic
/// identity of a prepared projection. Follow only real expression inputs
/// and use the normalized leaf solely to confirm the declaration.
fn field_origin(
    mut metric: CellId,
    leaf: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<CellId>> {
    loop {
        crate::interrupt::check()?;
        let cell = fetch.cell(&metric)?;
        let next = match &cell.formula.operation {
            Operation::SourceField { .. } => return Ok((metric == leaf).then_some(metric)),
            Operation::NamedValue { .. } | Operation::Refine(_) => {
                subject::cells(&cell.formula).first().copied()
            }
            Operation::Member(member) if member.projection => None,
            Operation::Member(_) | Operation::Formula { unique: false } => {
                crate::semantic_plan::application::direct_set_metric(&cell.result.value, fetch)?
            }
            _ => None,
        };
        let Some(next) = next else { return Ok(None) };
        metric = next;
    }
}

/// A reference may be represented by the total injective key of its target.
/// The presence obligation belongs to the relation on this row.
pub(crate) fn conditional_field(
    metric: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<CellId>> {
    Ok(conditional_binding(metric, fetch)?.map(|binding| binding.field))
}

/// For a direct property its declaration also types the stored value. For
/// a reference the declaration owns the condition, but its key types the column.
pub(crate) struct PropertyBinding {
    pub(crate) field: CellId,
    pub(super) carrier: CellId,
}

pub(super) fn conditional_binding(
    metric: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<PropertyBinding>> {
    let binding = match subject::term(&metric, fetch)? {
        Term::Leaf(leaf) => {
            let Some(field) = field_origin(metric, leaf, fetch)? else {
                return Ok(None);
            };
            if fetch.cell(&field)?.formula.source_when().is_none() {
                return Ok(None);
            }
            PropertyBinding {
                field,
                carrier: field,
            }
        }
        Term::Apply {
            selected,
            receiver,
            domain: Some(_),
            ..
        } => {
            let Term::Leaf(leaf) = receiver.as_ref() else {
                return Ok(None);
            };
            let Some(path) = crate::recoverability::application_paths(metric, fetch)?.next() else {
                return Ok(None);
            };
            if path.path() != [selected] {
                return Ok(None);
            }
            let Some(field) = field_origin(path.receiver, *leaf, fetch)? else {
                return Ok(None);
            };
            if (fetch.cell(&field)?.formula.source_when().is_none())
                || crate::invertibility::invertibility(&selected, fetch)?.is_none()
            {
                return Ok(None);
            }
            // An injective key on a strict subset can omit a present
            // reference. Its NULL would be indistinguishable from absence.
            let Some(result) = fetch.cell(&field)?.formula.source_declared_type() else {
                return Ok(None);
            };
            let Some(target) = Domain::dimension_cell(&result, fetch)? else {
                return Ok(None);
            };
            let Some(key) = Domain::metric_cell(&selected, fetch)? else {
                return Ok(None);
            };
            let nonnull = target
                .upper()
                .without_null(&Type::builtin(BuiltinKind::Null))?;
            if !key.covers(&target.nonnull(nonnull))? {
                return Ok(None);
            }
            PropertyBinding {
                field,
                carrier: selected,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(binding))
}

pub(crate) fn owner_key(writer: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    let checked = fetch.cell(&writer)?;
    if matches!(checked.result.value, Value::Error(_)) {
        return Ok(writer);
    }
    let [_, CellInput::Cell(domain), ..] = checked.formula.inputs.as_slice() else {
        return Err("missing changes writer domain".into());
    };
    super::history::owner(
        &crate::history::domain(*domain, fetch)?.ok_or("changes requires a complete history")?,
    )
}
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Read {
    /// Applicability checks on one row stop at a relation.
    Row,
    /// The value of an equation on an already selected fact.
    Value,
    /// Membership or enumeration also observes the filters of the source.
    Population,
}

// The same cell can be read both as a value and as a population. In
// particular, reading a stable ID on a filter does not test the filter.
type Visited = BTreeSet<(CellId, Read)>;

fn row_fields(
    root: CellId,
    seen: &mut Visited,
    read: Read,
    fetch: &mut dyn ReadCells,
    mut visit: impl FnMut(CellId, &str, Option<CellId>),
) -> Result<()> {
    let mut pending = vec![(root, read)];
    while let Some((id, read)) = pending.pop() {
        crate::interrupt::check()?;
        if !seen.insert((id, read)) {
            continue;
        }
        let cell = fetch.cell(&id)?;
        if let Operation::SourceField { key, .. } = &cell.formula.operation {
            let predicate = cell.formula.source_when();
            visit(id, &key.name, predicate);
            pending.extend(predicate.map(|predicate| (predicate, read)));
            continue;
        }
        if read == Read::Population {
            // Follow the completed population, including chained filters,
            // defined sets and images, without walking lookup candidates.
            cell.result.value.visit_inputs(&mut |input| {
                pending.push((*input, Read::Population));
                Ok(())
            })?;
            continue;
        }
        if !matches!(cell.result.r#type, StaticType::Metric(_)) {
            continue;
        }
        if read == Read::Row {
            use crate::operations::Evaluation;
            match &cell.formula.operation {
                Operation::Member(_) => {
                    if let Some((receiver, _)) = subject::member_inputs(&cell.formula, fetch)? {
                        if matches!(fetch.cell(&receiver)?.result.r#type, StaticType::Metric(_)) {
                            pending.push((receiver, read));
                            continue;
                        }
                    }
                }
                // A stored measure is a result, not a row of its source.
                Operation::Call { method, .. }
                    if matches!(
                        method.evaluator(),
                        Evaluation::Aggregate | Evaluation::Lookup | Evaluation::Window
                    ) =>
                {
                    continue
                }
                _ => {}
            }
        }
        // A membership target, a measured population or a guarded
        // application can observe a subset. Its receiver on this row
        // remains a plain value, just like a direct read on that subset.
        let population_inputs = read == Read::Value
            && match cell.formula.operation {
                Operation::Call { .. } => true,
                Operation::Member(_) => {
                    crate::semantic_plan::application::direct_set_metric(&cell.result.value, fetch)?
                        .is_none()
                }
                _ => false,
            };
        for input in subject::cells(&cell.formula) {
            let access = if population_inputs && !current_fact_input(&cell.formula, &input) {
                Read::Population
            } else {
                read
            };
            pending.push((input, access));
        }
    }
    Ok(())
}

enum FieldCoverage {
    Full,
    Partial,
    Disjoint,
}

fn field_coverage(
    field: CellId,
    domain: &Domain,
    fetch: &mut dyn ReadCells,
) -> Result<FieldCoverage> {
    let owner = Domain::metric_cell(&field, fetch)?.ok_or("missing conditional property domain")?;
    Ok(if owner.covers(domain)? {
        FieldCoverage::Full
    } else if owner.disjoint(domain)? {
        FieldCoverage::Disjoint
    } else {
        FieldCoverage::Partial
    })
}

#[derive(Default)]
pub(crate) struct RowWhenFields {
    /// A guarded read needs both a membership witness and its predicate.
    pub partial: BTreeSet<CellId>,
    /// The declaration covers the row, even if its value needs recovery.
    pub covered: BTreeSet<CellId>,
}

pub(crate) fn row_when_fields(
    metric: CellId,
    domain: &Domain,
    fetch: &mut dyn ReadCells,
) -> Result<RowWhenFields> {
    let mut candidates = Vec::new();
    row_fields(
        metric,
        &mut BTreeSet::new(),
        Read::Row,
        fetch,
        |id, _, predicate| {
            if predicate.is_some() {
                candidates.push(id);
            }
        },
    )?;
    let mut result = RowWhenFields::default();
    for field in candidates {
        match field_coverage(field, domain, fetch)? {
            FieldCoverage::Full => result.covered.insert(field),
            FieldCoverage::Partial => result.partial.insert(field),
            FieldCoverage::Disjoint => continue,
        };
    }
    Ok(result)
}

/// Validate predicates against the actual, selected declarations. Names
/// alone would accept a different namespace or a field of a related row.
/// Return the direct predicate arguments for evaluation of catalog rows.
pub(crate) fn validate_when_bindings(
    kind: &str,
    domain: &Domain,
    members: &[(String, CellId)],
    fetch: &mut dyn ReadCells,
) -> Result<BTreeSet<CellId>> {
    let mut bound = BTreeSet::new();
    let mut required = BTreeMap::new();
    let mut observed = BTreeSet::new();
    let mut conditional = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (column, metric) in members {
        if let Some(field) = direct_field(*metric, fetch)? {
            bound.insert(field);
        }
        if let Some(field) = conditional_field(*metric, fetch)? {
            observed.insert(field);
            let predicate = fetch
                .cell(&field)?
                .formula
                .source_when()
                .expect("conditional field");
            for argument in when_fields(predicate, fetch)? {
                required.insert(argument, column);
            }
        }
        row_fields(
            *metric,
            &mut seen,
            Read::Row,
            fetch,
            |id, name, predicate| {
                if predicate.is_some() {
                    conditional.insert(id, (name.to_owned(), column));
                }
            },
        )?;
    }
    for (field, (name, column)) in conditional {
        match field_coverage(field, domain, fetch)? {
            FieldCoverage::Partial => return Err(format!(
                "{kind} column {column} cannot check when for {name} outside its declaration domain, restrict the input to that domain"
            ).into()),
            FieldCoverage::Full if !observed.contains(&field) => {
                return Err(format!("{kind} column {column} cannot check when for {name}, add a direct binding of {name}").into());
            }
            _ => {}
        }
    }
    for (argument, column) in &required {
        if !bound.contains(argument) {
            let field = fetch.cell(argument)?;
            let Operation::SourceField { key, .. } = &field.formula.operation else {
                unreachable!()
            };
            return Err(format!(
                "{kind} column {column} requires a direct binding of {} for when",
                crate::semantic_plan::identity::metric_label(&key.name)
            )
            .into());
        }
    }
    Ok(required.into_keys().collect())
}

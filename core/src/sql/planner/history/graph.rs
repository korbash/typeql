//! Read the immutable source inputs behind aliases. An input population
//! carries its own filters. Its static carrier does not identify a slice.
use super::Current;
use crate::semantic_plan::values::{Source, Value};
use crate::storage::{cell_operation::Operation, CellFormula, CellId, CellInput, ReadCells};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, crate::CoreError>;

fn known(domain: &crate::semantic_plan::Type) -> bool {
    use crate::semantic_plan::{identity::BaseIdentity, Type};
    matches!(domain, Type::Base(BaseIdentity::Declared(root)) if crate::history::key_family(root).is_some())
}

/// A set whose every fact is given by a typed key alone: the keys known from
/// all sources, or the image of all keys of one history. A reference to it
/// already carries the key, so its identity needs no row of the target.
pub(in crate::sql::planner) fn carries_key(
    source: &crate::semantic_plan::source::ResolvedSource,
    fetch: &mut dyn ReadCells,
) -> Result<bool> {
    match source.nominal_domain() {
        Some(domain) => Ok(known(domain)),
        None => Ok(crate::history::complete_key_image(source, fetch)?),
    }
}

pub(in crate::sql::planner) fn derived(formula: &CellFormula) -> bool {
    matches!(formula.operation, Operation::Current | Operation::History | Operation::FamilyHistory(_) | Operation::KnownKeys)
}

/// Sets whose rows follow from their declaration once the address of a
/// recipe is all that is left of it.
pub(in crate::sql::planner) fn declares_rows(formula: &CellFormula) -> bool {
    derived(formula) || matches!(formula.operation, Operation::HistoryBranch(_))
}

pub(in crate::sql::planner) fn can_compute(
    mut id: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<bool> {
    loop {
        let cell = fetch.source_cell(&id)?;
        match cell.result.value {
            Value::Set {
                source: Some(Source::Input(next)),
                ..
            } => id = next,
            _ => return Ok(derived(&cell.formula)),
        }
        crate::interrupt::planning_charge(1)?;
    }
}

pub(in crate::sql::planner) fn current(formula: &CellFormula) -> Option<Current> {
    use CellInput::Cell;
    match (&formula.operation, formula.inputs.as_slice()) {
        (
            Operation::Current,
            [Cell(input), Cell(key), Cell(revision), Cell(version), Cell(id), ..],
        ) => Some(Current {
            input: *input,
            key: *key,
            revision: *revision,
            version: *version,
            id: *id,
        }),
        _ => None,
    }
}

pub(super) fn projection(formula: &CellFormula) -> Option<CellId> {
    match (&formula.operation, formula.inputs.first()) {
        (Operation::HistoryProjection(_), Some(CellInput::Cell(owner))) => Some(*owner),
        _ => None,
    }
}

/// A computed projection only demands the corresponding input fields.
/// Restrict this walk to the operation, independently of visible aliases.
pub(in crate::sql::planner) fn inputs(
    formula: &CellFormula,
    fetch: &mut dyn ReadCells,
) -> Result<Vec<CellId>> {
    let Some(owner) = projection(formula) else {
        return Ok(Vec::new());
    };
    let Operation::HistoryProjection(name) = &formula.operation else {
        return Ok(Vec::new());
    };
    let cell = fetch.source_cell(&owner)?;
    if matches!(cell.formula.operation, Operation::KnownKeys) && matches!(name.as_str(), "latest" | "version") {
        let input = crate::history::source_history(owner, fetch)?.ok_or("missing history")?;
        if name == "version" {
            let known = crate::history::domain(owner, fetch)?.ok_or("missing known keys")?;
            return Ok(vec![known.fields["latest"], input.fields["version"]]);
        }
        return Ok(vec![input.fields["key"], input.fields["revision"]]);
    }
    if let Some(current) = current(&cell.formula) {
        return Ok(fields(current.input, fetch)?
            .get(name)
            .copied()
            .into_iter()
            .collect());
    }
    if matches!(cell.formula.operation, Operation::History | Operation::FamilyHistory(_)) && name != "version" {
        let role = if name == "key" { "id" } else { name };
        return Ok(variants(&cell.formula, fetch)?
            .into_iter()
            .filter_map(|(_, _, fields)| fields.get(role).copied())
            .collect());
    }
    Ok(Vec::new())
}

pub(super) fn batch_field(
    formula: &CellFormula,
    fetch: &mut dyn ReadCells,
) -> Result<Option<String>> {
    let Some(owner) = projection(formula) else {
        return Ok(None);
    };
    let Operation::HistoryProjection(name) = &formula.operation else {
        return Ok(None);
    };
    Ok(matches!(
        fetch.source_cell(&owner)?.formula.operation,
        Operation::HistoryBatch
    )
    .then(|| name.clone()))
}

pub(super) fn identity(id: CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    Ok(crate::history::domain(id, fetch)?
        .is_some_and(|domain| matches!(domain.kind, crate::history::Kind::Identity | crate::history::Kind::Known)))
}

pub(super) fn fields(id: CellId, fetch: &mut dyn ReadCells) -> Result<BTreeMap<String, CellId>> {
    Ok(crate::history::domain(id, fetch)?
        .ok_or_else(|| crate::CoreError::Internal("missing state projections".into()))?
        .fields)
}

/// Only complete primary histories and their declared fields can introduce
/// keys. Never follow a reference to look for further evidence. Resolve
/// publications in the same saved graph as the query, deduplicating aliases.
pub(in crate::sql::planner) fn evidence(
    formula: &CellFormula,
    store: &crate::storage::Store,
    fetch: &mut dyn ReadCells,
) -> Result<Option<BTreeMap<CellId, Vec<CellId>>>> {
    if !matches!(formula.operation, Operation::KnownKeys) {
        return Ok(None);
    }
    let own = crate::history::source_history(formula.id()?, fetch)?.ok_or("missing history")?;
    let root = crate::history::role(&own.family, "key");
    let mut inputs = BTreeMap::from([(own.cell, vec![own.fields["key"]])]);
    // Family Known lists every witness history as a direct input. Read
    // exactly those contracts from this snapshot, including references
    // between different objects of the same family. Fields sharing a
    // name across versions are a single guarded projection.
    if own.contract.is_some() {
        let header = fetch.source_cell(&own.cell)?.formula.inputs.first().cloned()
            .ok_or("missing family header")?;
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else { continue };
            crate::interrupt::planning_charge(1)?;
            let history = fetch.source_cell(cell)?;
            let Operation::FamilyHistory(contract) = &history.formula.operation else {
                return Err("unexpected family evidence input".into());
            };
            let source = crate::history::domain(*cell, fetch)?.ok_or("missing witness history")?;
            for field in &contract.fields {
                if field.versions.is_empty()
                    || !field.target.is_some_and(|slot| history.formula.inputs.get(slot) == Some(&header))
                {
                    continue;
                }
                let id = *source.fields.get(&field.name).ok_or("missing witness field")?;
                let fields = inputs.entry(*cell).or_default();
                if !fields.contains(&id) { fields.push(id); }
            }
        }
        return Ok(Some(inputs));
    }
    let mut visited = std::collections::BTreeSet::new();
    for (_, object) in store.saved_object_cells() {
        crate::interrupt::planning_charge(1)?;
        let cell = crate::history::unwrapped(object, fetch)?;
        if !visited.insert(cell) || !matches!(fetch.source_cell(&cell)?.formula.operation, Operation::History) {
            continue;
        }
        let Some(history) = crate::history::domain(cell, fetch)? else { continue };
        for (role, field) in &history.fields {
            if crate::history::structural_role(role) { continue; }
            let node = fetch.cell(field)?;
            let crate::semantic_plan::values::StaticType::Metric(metric) = &node.result.r#type else { continue };
            let nonnull = metric.result.without_null(&crate::semantic_plan::Type::builtin(
                crate::semantic_plan::identity::BuiltinKind::Null,
            ))?;
            if nonnull.nominal_roots().is_some_and(|roots| roots.contains(&root)) {
                inputs.entry(cell).or_default().push(*field);
            }
        }
    }
    Ok(Some(inputs))
}

pub(super) fn variants(
    formula: &CellFormula,
    fetch: &mut dyn ReadCells,
) -> Result<Vec<(Option<i64>, CellId, BTreeMap<String, CellId>)>> {
    let mut domain = crate::history::domain(formula.id()?, fetch)?
        .ok_or_else(|| crate::CoreError::Internal("missing state variants".into()))?;
    let mut projections = Vec::new();
    for (tag, branch) in domain.variants {
        let mut fields = fields(branch, fetch)?;
        if let Some(payload) = tag.and_then(|tag| domain.branches.remove(&tag)) {
            fields.extend(payload);
        }
        projections.push((tag, branch, fields));
    }
    Ok(projections)
}

//! Read the immutable source inputs behind aliases. An input population
//! carries its own filters. Its static carrier does not identify a slice.
use super::Current;
use crate::semantic_plan::values::{Source, Value};
use crate::storage::{cell_operation::Operation, CellFormula, CellId, CellInput, ReadCells};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, crate::CoreError>;

pub(in crate::sql::planner) fn derived(formula: &CellFormula) -> bool {
    matches!(formula.operation, Operation::Current | Operation::History)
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
    if let Some(current) = current(&cell.formula) {
        return Ok(fields(current.input, fetch)?
            .get(name)
            .copied()
            .into_iter()
            .collect());
    }
    if matches!(cell.formula.operation, Operation::History) && name != "version" {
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
        .is_some_and(|domain| matches!(domain.kind, crate::history::Kind::Identity)))
}

pub(super) fn fields(id: CellId, fetch: &mut dyn ReadCells) -> Result<BTreeMap<String, CellId>> {
    Ok(crate::history::domain(id, fetch)?
        .ok_or_else(|| crate::CoreError::Internal("missing state projections".into()))?
        .fields)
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

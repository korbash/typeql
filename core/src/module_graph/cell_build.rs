//! Formula cell results.
use super::*;
#[cfg(test)]
pub(super) fn hash(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
/// The retained composition has one constructor for ordinary declaration
/// publication and memo restoration. Only current Names supply metric members.
pub(super) fn compose_current_names(
    scope: &CellId,
    constraints: impl IntoIterator<Item = CellId>,
) -> Result<CellId> {
    let mut inputs = Vec::new();
    let mut names = Vec::new();
    for (name, binding) in
        crate::context::with(|c| c.store.cell_namespace_members(&scope.to_string().into()))?
    {
        let Some((_, name)) = name.member() else {
            continue;
        };
        if matches!(
            crate::context::with(|c| c.store.require_result(&binding.cell))?.r#type,
            crate::semantic_plan::values::StaticType::Metric(_)
                | crate::semantic_plan::values::StaticType::Error
        ) {
            names.push(name.to_owned());
            inputs.push(crate::storage::CellInput::Cell(binding.cell));
        }
    }
    inputs.extend(constraints.into_iter().map(crate::storage::CellInput::Cell));
    complete(CellFormula {
        operation: Operation::Composition(names),
        inputs,
    })
}
pub(super) fn complete(formula: CellFormula) -> Result<CellId> {
    let id = formula.id()?;
    if crate::context::with(|c| c.store.cell(&id).is_some()) {
        return Ok(id);
    }
    let mut evaluator = cell_evaluator()?;
    let result = evaluator.evaluate(&formula, crate::storage::CURRENT_CELLS)?;
    crate::context::with(|c| c.store.save_cell(formula, result))
}
/// A constructor publishes its own result directly. Restoring a transport
/// reference does not compute a cell and cannot create a diagnostic from an
/// obsolete facade. Structural helper cells inherit the enclosing constructor's
/// source metadata when their Error reaches that result.
pub(super) fn complete_at(
    formula: CellFormula,
    location: &DeclarationLocation,
    related: Vec<RelatedLocation>,
    name: &str,
) -> Result<CellId> {
    let scope = if matches!(
        formula.operation,
        Operation::Formula { .. } | Operation::LiftLiteral
    ) {
        formula
            .inputs
            .first()
            .and_then(|input| {
                if let crate::storage::CellInput::Cell(cell) = input {
                    Some(cell.to_string())
                } else {
                    None
                }
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    complete_at_subject(
        formula,
        location,
        related,
        crate::storage::DiagnosticSubject::Site {
            scope,
            name: name.into(),
        },
    )
}

pub(super) fn complete_at_subject(
    formula: CellFormula,
    location: &DeclarationLocation,
    related: Vec<RelatedLocation>,
    subject: crate::storage::DiagnosticSubject,
) -> Result<CellId> {
    let selection = formula.operation.is_lookup().then(|| formula.clone());
    let cell = complete(formula)?;
    let mut diagnostic = DiagnosticSite::from(location.clone());
    diagnostic.related = related;
    if let Some(formula) = selection {
        if matches!(
            formula.operation.condition(),
            Some(crate::semantic_plan::evaluation::SelectionCondition::RejectedNameConflict { .. })
        ) {
            let mut evaluator = cell_evaluator()?;
            let (_, chosen) = evaluator.select_with_names(
                &formula,
                |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
                crate::storage::CURRENT_CELLS,
            )?;
            let mut related = Vec::new();
            let labels = crate::context::with(|c| {
                c.store
                    .metric_diagnostic_labels(chosen.iter().map(|(key, cell)| (key, cell)))
            })?;
            for ((key, cell), label) in chosen.iter().zip(labels) {
                for binding in crate::context::with(|c| c.store.cell_get_name(&key))?
                    .into_iter()
                    .filter(|binding| &binding.cell == cell)
                {
                    related.extend(binding.metadata.related(Some(label.clone())));
                }
            }
            diagnostic.related = related;
        }
    }
    crate::context::with(|c| {
        c.store
            .cell_publish_error_subject_at(&cell, diagnostic, None, subject)
    })?;
    Ok(cell)
}
pub(crate) fn cell_evaluator() -> Result<crate::semantic_plan::evaluation::Evaluator> {
    crate::context::with(|c| crate::semantic_plan::evaluation::Evaluator::new(&c.store.sdk_types()))
        .map(|evaluator| {
            evaluator.with_name_index(
                |key, root| crate::context::with(|c| c.store.nominal_selection_bindings(key, root)),
                |key| crate::context::with(|c| c.store.metric_validation_bindings(key)),
            )
        })
}
#[cfg(test)]
pub(super) fn cell_type_hash(cell: &CellId) -> Result<String> {
    Ok(crate::context::with(|c| c.store.require_result(cell))?.type_hash)
}
#[cfg(test)]
pub(super) fn shape_type_hash(formula: &CellFormula) -> Result<String> {
    let inputs = formula
        .inputs
        .iter()
        .filter_map(|input| match input {
            crate::storage::CellInput::Cell(id) => Some(id),
            crate::storage::CellInput::Name(_) => None,
        })
        .map(cell_type_hash)
        .collect::<Result<Vec<_>>>()?;
    hash(&(&formula.operation, inputs))
}
pub(super) fn type_cell_for(
    dtype: &crate::semantic_plan::Type,
    finish: &mut impl FnMut(CellFormula) -> Result<CellId>,
) -> Result<CellId> {
    type_cell(dtype, finish, &mut std::collections::HashMap::new())
}

fn type_cell(
    dtype: &crate::semantic_plan::Type,
    finish: &mut impl FnMut(CellFormula) -> Result<CellId>,
    memo: &mut std::collections::HashMap<crate::semantic_plan::TypeId, CellId>,
) -> Result<CellId> {
    use crate::{semantic_plan::Type, storage::CellInput};

    let mut inputs = Vec::new();
    let key = dtype.identity();
    if let Some(cell) = memo.get(&key) {
        return Ok(*cell);
    }
    use cell_operation::SetRecipe;
    let recipe = match dtype {
        Type::Base(identity) => SetRecipe::Base(identity.clone()),
        Type::OpaqueSubset {
            declaration,
            parent,
            ..
        } => {
            inputs.push(CellInput::Cell(type_cell(parent, finish, memo)?));
            SetRecipe::Subset(declaration.clone())
        }
        Type::Set(_) if dtype.explicit_tuple_arity().is_some() => SetRecipe::Structural(dtype.clone()),
        Type::Set(node) => {
            let syntax = node.as_ref().clone().try_map_refs(|child| {
                inputs.push(CellInput::Cell(type_cell(&child, finish, memo)?));
                Ok(inputs.len() - 1)
            })?;
            SetRecipe::Node(syntax)
        }
        _ => return Err("missing structural set type".into()),
    };
    let cell = finish(CellFormula {
        operation: Operation::Set(recipe),
        inputs,
    })?;
    memo.insert(key, cell);
    Ok(cell)
}

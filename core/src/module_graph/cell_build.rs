//! Formula cell results.
use super::*;
#[cfg(test)]
pub(super) fn hash(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::canonical::key(value)?)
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
    complete_with(formula, None)
}

/// Constructors and the saved wave complete the same selected formula.
pub(super) fn complete_with(
    formula: CellFormula,
    evaluator: Option<&mut crate::semantic_plan::evaluation::Evaluator>,
) -> Result<CellId> {
    complete_if(formula, evaluator, |_| true)?
        .ok_or_else(|| CoreError::Internal("unconditional cell was rejected".into()))
}

/// A speculative refinement is an ordinary formula. Test its completed
/// result before publishing, so a rejected candidate leaves no graph entry.
pub(super) fn complete_if(
    formula: CellFormula,
    evaluator: Option<&mut crate::semantic_plan::evaluation::Evaluator>,
    keep: impl FnOnce(&crate::semantic_plan::values::Completed) -> bool,
) -> Result<Option<CellId>> {
    let id = formula.id()?;
    let session = crate::context::current();
    let store = &session.store;
    if let Some(cell) = store.cell(&id) {
        crate::interrupt::observe_cells(|trace| trace.hit());
        return Ok(keep(&cell.result).then_some(id));
    }
    let mut fresh;
    let evaluator = match evaluator {
        Some(existing) => existing,
        None => {
            fresh = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
            &mut fresh
        }
    };
    let result = crate::cell_evaluation::evaluate(evaluator, &formula, store.fetch())?;
    if !keep(&result) {
        crate::interrupt::count_work(crate::interrupt::WorkKind::TemporaryEvaluations);
        return Ok(None);
    }
    let reader = store.save_cell(formula, result)?;
    crate::interrupt::observe_cells(|trace| trace.evaluated(store.definition_id(reader)));
    Ok(Some(reader))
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
    let cell = complete(formula)?;
    let mut diagnostic = DiagnosticSite::from(location.clone());
    diagnostic.related = related;
    // The conflict condition already records the exact names. Resolve their
    // current declaration and import sites once, in cell_publish_error.
    crate::context::with(|c| {
        c.store
            .cell_publish_error_subject_at(&cell, diagnostic, None, subject)
    })?;
    Ok(cell)
}
pub(super) fn cell_evaluator() -> Result<crate::semantic_plan::evaluation::Evaluator> {
    crate::context::with(|c| crate::semantic_plan::evaluation::Evaluator::new(&c.store.sdk_types()))
}

/// Only Lua declarations share DFS visits with a draft. An interrupted search
/// drops its incomplete visits with the evaluator instead of reusing them.
pub(super) fn select_declaration(
    formula: &CellFormula,
) -> Result<crate::semantic_plan::evaluation::Selection> {
    crate::context::with(|c| {
        let store = &c.store;
        let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
        store.swap_draft_visits(evaluator.cycle_visits());
        let selected = evaluator.select_decision(formula, store.names(), store.fetch())?;
        store.swap_draft_visits(evaluator.cycle_visits());
        Ok(selected)
    })
}
#[cfg(test)]
pub(super) fn cell_type_hash(cell: &CellId) -> Result<String> {
    Ok(crate::context::with(|c| c.store.require_result(cell))?.type_id().hex())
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
pub(crate) fn type_cell_for(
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
    use crate::{semantic_plan::{Subset, Type}, storage::CellInput};

    let mut inputs = Vec::new();
    let key = dtype.identity();
    if let Some(cell) = memo.get(&key) {
        return Ok(*cell);
    }
    use cell_operation::SetRecipe;
    let recipe = match dtype {
        Type::Base(identity) => SetRecipe::Base(identity.clone()),
        Type::OpaqueSubset(subset) => {
            let Subset { declaration, parent, family, .. } = subset.as_ref();
            inputs.push(CellInput::Cell(type_cell(parent, finish, memo)?));
            match family {
                Some(family) => SetRecipe::FamilyMember {
                    family: family.clone(),
                    declaration: declaration.clone(),
                },
                None => SetRecipe::Subset(declaration.clone()),
            }
        }
        Type::Set(_) if dtype.has_position_roles() => SetRecipe::Structural(dtype.clone()),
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

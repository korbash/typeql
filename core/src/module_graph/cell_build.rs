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
            crate::context::with(|c| c.store.cell_result_required(&binding.cell))?.r#type,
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
    let id = crate::context::with(|c| c.store.cell_put(&formula))?;
    if crate::context::with(|c| c.store.cell_has_result(&id))? {
        return Ok(id);
    }
    let mut evaluator = cell_evaluator()?;
    // Branch narrowing reads the same immutable inputs under many assumption
    // sets: decode each once per evaluation.
    let mut decoded = std::collections::HashMap::new();
    let result = evaluator.evaluate(&formula, |input| {
        if let Some(found) = decoded.get(input) {
            return Ok(Clone::clone(found));
        }
        let found = crate::context::with(|c| {
            Ok::<_, crate::CoreError>((
                c.store
                    .cell_formula(input)?
                    .ok_or("missing immutable input formula")?,
                c.store.cell_result_required(input)?,
            ))
        })?;
        decoded.insert(*input, found.clone());
        Ok(found)
    })?;
    crate::context::with(|c| c.store.cell_complete(&id, &result))?;
    Ok(id)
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
                |id| {
                    crate::context::with(|c| {
                        Ok((
                            c.store.cell_formula(id)?.ok_or("missing ambiguity input")?,
                            c.store.cell_result_required(id)?,
                        ))
                    })
                },
            )?;
            let mut related = Vec::new();
            for (key, cell) in chosen {
                for binding in crate::context::with(|c| c.store.cell_get_name(&key))?
                    .into_iter()
                    .filter(|binding| binding.cell == cell)
                {
                    related.extend(binding.metadata.related(Some(key.to_string())));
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
thread_local! {
    /// Builtin types of the current semantic command. Every cell evaluation needs
    /// them; reading them from the @sdk names each time made a build of N
    /// declarations pay N times for them (review 8, 4.5).
    static SDK_TYPES: std::cell::RefCell<Option<crate::temporal::Types>> =
        const { std::cell::RefCell::new(None) };
}
/// Builtins were registered, or a new command starts.
pub(crate) fn forget_sdk_types() {
    SDK_TYPES.with(|types| types.borrow_mut().take());
}
pub(crate) fn cell_evaluator() -> Result<crate::semantic_plan::evaluation::Evaluator> {
    let evaluator = |types| {
        crate::semantic_plan::evaluation::Evaluator::new(types).map(|evaluator| {
            evaluator.with_input_formula(|cell| {
                crate::context::with(|context| context.store.cell_formula(cell))
            })
        })
    };
    if let Some(types) = SDK_TYPES.with(|types| types.borrow().clone()) {
        return evaluator(&types);
    }
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::StaticType,
        Type,
    };
    let mut types = [
        BuiltinKind::String,
        BuiltinKind::Number,
        BuiltinKind::Bool,
        BuiltinKind::Null,
        BuiltinKind::Unit,
        BuiltinKind::Time,
        BuiltinKind::TimeOfDay,
        BuiltinKind::Duration,
        BuiltinKind::CalendarDuration,
        BuiltinKind::Record,
    ]
    .into_iter()
    .map(|kind| {
        (
            kind.name().to_owned(),
            Type::Base(BaseIdentity::Builtin(kind)),
        )
    })
    .collect::<crate::temporal::Types>();
    for (name, binding) in crate::context::with(|c| c.store.cell_namespace_members(&"@sdk".into()))?
    {
        if let StaticType::Set(dtype) =
            crate::context::with(|c| c.store.cell_result_required(&binding.cell))?.r#type
        {
            types.insert(name.member().expect("builtin member").1.into(), dtype);
        }
    }
    SDK_TYPES.with(|cached| *cached.borrow_mut() = Some(types.clone()));
    evaluator(&types)
}
#[cfg(test)]
pub(super) fn cell_type_hash(cell: &CellId) -> Result<String> {
    Ok(crate::context::with(|c| c.store.cell_result_required(cell))?.type_hash)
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
    use crate::{semantic_plan::Type, storage::CellInput};

    let mut inputs = Vec::new();
    use cell_operation::SetRecipe;
    let recipe = match dtype {
        Type::Base(identity) => SetRecipe::Base(identity.clone()),
        Type::OpaqueSubset {
            declaration,
            parent,
        } => {
            inputs.push(CellInput::Cell(type_cell_for(parent, finish)?));
            SetRecipe::Subset(declaration.clone())
        }
        Type::Set(node) => {
            let syntax = node.as_ref().clone().try_map_refs(|child| {
                inputs.push(CellInput::Cell(type_cell_for(&child, finish)?));
                Ok(inputs.len() - 1)
            })?;
            SetRecipe::Node(syntax)
        }
        _ => return Err("missing structural set type".into()),
    };
    finish(CellFormula {
        operation: Operation::Set(recipe),
        inputs,
    })
}

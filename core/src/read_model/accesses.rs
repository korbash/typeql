//! Presentation of an executed member. Syntax cannot replace a failed,
//! ambiguous or unrepresentable read with another successful selection.
use super::*;
use crate::storage::{cell_operation::Operation, CellId};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceAccess {
    pub(super) source_hash: String,
    pub(super) field: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) receiver: bool,
}

impl SourceAccess {
    pub fn at(source: &str, offset: usize) -> Option<Self> {
        let tokens = typeql_protocol::lua::Tokens::parse(source)?;
        Some(Self {
            field: tokens.token_at_start(offset)?,
            source_hash: tokens.hash,
            receiver: false,
        })
    }

    pub fn receiver_at(source: &str, offset: usize) -> Option<Self> {
        Some(Self {
            receiver: true,
            ..Self::at(source, offset)?
        })
    }
}

/// A local image can acquire several fields on one line. The executed
/// member identifies the exact descriptor visible at this read.
pub(super) fn receiver_view(
    store: &Store,
    request: &ExpressionRead,
    cell: CellId,
) -> Result<Option<ExpressionView>, CoreError> {
    let application = store.require_cell(&store.before_refinement(cell)?)?;
    let (Operation::Member(member) | Operation::PiecewiseMember(member)) =
        &application.formula.operation
    else {
        return Ok(None);
    };
    if member.scope.as_ref().is_some_and(|scope| scope.qualified) {
        return Ok(None);
    }
    let Some(receiver) = crate::semantic_plan::subject::member_receiver(&application.formula)
    else {
        return Ok(None);
    };
    let types = TypePresentation::current(store.names(), &request.path)?;
    metrics::metric_packet(
        store,
        &types,
        receiver,
        &request.expression,
        &request.path,
        None,
    )
}

pub(super) fn prepared_view(
    store: &Store,
    types: &TypePresentation<'_>,
    path: &str,
    name: &str,
    descriptor: &crate::storage::CellName,
) -> Result<Option<ExpressionView>, CoreError> {
    let built = store.require_cell(&descriptor.cell)?;
    let Some((_, mut fields)) = crate::storage::cell_operation::prepared_fields(&built.formula)
    else {
        return Ok(None);
    };
    let Some((_, field)) = fields.find(|(label, _)| *label == name) else {
        return Ok(None);
    };
    let binding = prepared_binding(store, field, name, &descriptor.metadata)?;
    metrics::metric_packet(store, types, field, name, path, Some(&binding))
}

fn prepared_binding(
    store: &Store,
    selected: &CellId,
    name: &str,
    origin: &NameMetadata,
) -> Result<BindingView, CoreError> {
    let mut binding = metrics::selection_binding(store, None, selected, name, None)?;
    binding.definition = origin.definition().cloned();
    binding.description = origin.doc().map(str::to_owned);
    Ok(binding)
}

pub(super) fn member_view(
    store: &Store,
    path: &str,
    cell: &CellId,
) -> Result<Option<ExpressionView>, CoreError> {
    use crate::semantic_plan::{subject::member_inputs, values::Value};
    let built = store.require_cell(cell)?;
    if let Value::Error(cause) = &built.result.value {
        return Err(cause.clone().into());
    }
    let application = store.require_cell(&store.before_refinement(*cell)?)?;
    let (Operation::Member(member) | Operation::PiecewiseMember(member)) =
        &application.formula.operation
    else {
        return Ok(None);
    };
    let Some(name) = member.name.as_deref() else {
        return Ok(None);
    };
    let mut binding = None;
    if let Some((receiver, selected)) = member_inputs(&application.formula, &mut store.fetch())? {
        if let Some((key, declaration)) =
            store.selected_member_name(&application.formula, &selected)?
        {
            binding = Some(binding_descriptor(
                store,
                &key,
                &selected,
                name,
                &declaration.metadata,
                member
                    .scope
                    .as_ref()
                    .is_some_and(|s| !s.qualified)
                    .then_some(path),
            ));
        } else if !member.scope.as_ref().is_some_and(|scope| scope.qualified) {
            if let Some(origin) = store.prepared_member_origin(receiver, selected, name)? {
                binding = Some(prepared_binding(store, &selected, name, &origin)?);
            }
        }
    }
    // Keep the result (including partial coverage and nullable intermediates)
    // of this exact application. The hover's list of child metrics, if any,
    // describes that result without resolving the hovered member again.
    let types = TypePresentation::current(store.names(), path)?;
    let scope = crate::lua_boundary::DisplayScope {
        path: Some(path.into()),
        ..Default::default()
    };
    let mut children = crate::dimension_display::select(store, cell, &scope)?;
    if let crate::dimensions::Ranking::Entries(entries) = &mut children.response {
        // A conflict on a possible next step is not an error on this step.
        // Omit that child without picking any of its alternatives.
        entries.retain(|_, entry| entry.best.len() == 1);
    }
    metrics::metric_view(
        store,
        &types,
        cell,
        &built.result,
        &mut store.fetch(),
        name,
        binding.as_ref(),
        &children,
        Some(path),
        false,
    )
}

//! Request-local projection of a dimension. The returned set is the row source;
//! scope selects columns, and never enters its CellId or changes its source.
use crate::read_model::{Applicability, BindingView, DisplayRequest, DisplayTarget, PresentedType};
use crate::semantic_plan::{
    values::{Completed, SetPlan, Source, StaticType, Value as OwnedValue},
    Expr, Type,
};
use crate::{
    lua_boundary::DisplayScope,
    storage::{
        cell_operation::{AccessScope, Interface, Member, Operation},
        CellFormula, CellId, CellInput, CellNameKey, Store,
    },
    CoreError, Engine,
};
use serde::{Deserialize, Serialize};
mod formulas;
pub(crate) use formulas::{DisplayFormula, DisplayFormulas};
type Result<T> = std::result::Result<T, CoreError>;

#[derive(Deserialize, Serialize)]
pub struct Projection {
    version: u64,
    kind: ProjectionKind,
    dimension: ProjectedDimension,
    scope: DisplayScope,
    pub(crate) columns: Vec<ProjectedColumn>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum ProjectionKind {
    Dimension,
}

#[derive(Deserialize, Serialize)]
struct ProjectedDimension {
    cell: CellId,
    r#type: PresentedType,
    plan: SetPlan,
    source: Option<Source>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ProjectedColumn {
    pub(crate) name: String,
    pub(crate) cell: CellId,
    pub(crate) r#type: PresentedType,
    pub(crate) nullable: bool,
    pub(crate) applicability: Applicability,
    pub(crate) binding: BindingView,
    expression: Expr,
    value: ColumnType,
    #[serde(skip)]
    application: Option<(CellFormula, Completed)>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", content = "type", rename_all = "lowercase")]
enum ColumnType {
    Reference(Type),
    Scalar(Type),
}

pub(crate) fn read(store: &Store, engine: &Engine, request: DisplayRequest) -> Result<Projection> {
    let mut scope = request
        .scope
        .map_or_else(DisplayScope::default, |scope| DisplayScope {
            path: scope.path,
            namespace: scope.namespace,
            views: scope.views,
        });
    let cell = match request.selector {
        DisplayTarget::Name { saved: address } => {
            address.validate().map_err(CoreError::Invalid)?;
            let key = crate::read_model::saved_name_key(&address)?;
            let candidate = store
                .cell_get_name(&key)?
                .filter(|candidate| candidate.cell.to_string() == address.cell)
                .ok_or("saved dimension name changed; open its current name")?;
            if scope.path.is_none() {
                return Err("dimension display requires the request file scope".into());
            }
            candidate.cell
        }
        DisplayTarget::File { path } => returned_dimension(store, &path, &mut scope)?,
    };
    project(store, engine, &cell, &scope)
}
pub(crate) fn returned_dimension(
    store: &Store,
    path: &str,
    scope: &mut DisplayScope,
) -> Result<CellId> {
    let Some((value, view)) = store.module_return(path)? else {
        // A failed module returns nothing; its own cause explains why.
        let module = store.module_namespace(path);
        return Err(match store.module_failure_cause(&module)? {
            Some(cause) => cause.into(),
            None => CoreError::Read(crate::ReadFailure::NoReturnedDimension),
        });
    };
    if scope.path.is_none() {
        scope.path = Some(path.into());
    }
    if scope.namespace.is_none() {
        if let Some(view) = view {
            scope.namespace = view.namespace.public().map(str::to_owned);
            scope.views = Some(view.views);
        }
    }
    Ok(match value {
        CellInput::Name(key) => {
            let Some(name) = store.cell_get_name(&key)? else {
                return Err(CoreError::Read(crate::ReadFailure::MissingReturnedName {
                    location: store.returned_view_location(path)?,
                }));
            };
            name.cell
        }
        CellInput::Cell(cell) => cell,
    })
}

pub(crate) fn compile(
    store: &Store,
    engine: &Engine,
    request: DisplayRequest,
) -> Result<CompiledProjection> {
    let returned_place = match &request.selector {
        DisplayTarget::File { path } => Some(store.returned_view_location(path)?),
        _ => None,
    };
    let location = returned_place.as_ref().and_then(|place| store.diagnostic_place(place));
    crate::interrupt::with_planning_budget(|| {
        let display = read(store, engine, request)?;
        compile_projection(store, display, location.clone())
    })
    .map_err(|mut error| {
        if crate::interrupt::exhausted(&error) {
            if let (CoreError::Limit(message), Some(location)) = (&error, &location) {
                return CoreError::LocatedLimit {
                    message: message.clone(),
                    location: location.clone(),
                };
            }
        }
        if let CoreError::Read(crate::ReadFailure::SqlPlannerDefect {
            message,
            location: place @ None,
        }) = &mut error
        {
            if let Some(location) = &location {
                message.push_str(&format!(" ({location})"));
            }
            *place = returned_place;
        }
        error
    })
}

/// A check prepares the saved returned view through the ordinary compiler.
/// The result is deliberately transient: neither SQL nor a readiness bit is
/// part of the immutable semantic graph.
pub(crate) fn check_returned(
    store: &Store,
    engine: &Engine,
    path: &str,
    diagnosed: &std::collections::BTreeSet<CellId>,
) -> Result<Option<crate::CellDiagnostic>> {
    // A failed module has no current view; its saved cause owns the syntax
    // range. Preparing a view would replace that range with a return fallback.
    if store
        .module_failure_cause(&store.module_namespace(path))?
        .is_some()
    {
        return Ok(None);
    }
    if store.module_return(path)?.is_none() {
        return Ok(None);
    }
    let mut scope = DisplayScope::default();
    let root = match returned_dimension(store, path, &mut scope) {
        Ok(root) => root,
        Err(CoreError::Read(crate::ReadFailure::MissingReturnedName { location })) => {
            return Ok(Some(crate::CellDiagnostic {
                site: crate::storage::DiagnosticSite::from(location),
                message: crate::ReadFailure::MISSING_RETURNED_NAME.into(),
            }));
        }
        Err(error) => return Err(error),
    };
    let has_origin = |cell: &CellId| -> Result<bool> {
        Ok(diagnosed.contains(cell) || store.cell_inherits_reported_error(cell, diagnosed)?)
    };
    if matches!(store.require_result(&root)?.value, OwnedValue::Error(_)) && has_origin(&root)? {
        return Ok(None);
    }
    // A selected failed declaration already owns its diagnostic. Preparing
    // a display of it must not manufacture a second failure at `return`.
    if !diagnosed.is_empty() && matches!(store.require_result(&root)?.r#type, StaticType::Set(_)) {
        // This is a diagnostic-origin check, not a second selection pass for
        // valid views. Selection belongs to translation's allowance.
        let selection = crate::interrupt::with_planning_budget(|| select(store, &root, &scope))?;
        let mut reported_failure = false;
        let mut unreported_failure = false;
        for entry in selection
            .response
            .entries()
            .into_iter()
            .flatten()
            .map(|(_, entry)| entry)
        {
            for best in &entry.best {
                let (_, metric) = &selection.candidates[best.id - 1];
                if matches!(store.require_result(metric)?.value, OwnedValue::Error(_)) {
                    if has_origin(metric)? {
                        reported_failure = true;
                    } else {
                        unreported_failure = true;
                    }
                }
            }
        }
        if reported_failure && !unreported_failure {
            return Ok(None);
        }
    }
    let request = DisplayRequest {
        selector: DisplayTarget::File { path: path.into() },
        scope: None,
    };
    match compile(store, engine, request) {
        Ok(_) => Ok(None),
        Err(CoreError::Semantic(cause)) => {
            // A selected failed metric retains its declaration site. Equal
            // messages at different declarations are independent causes.
            let selection = select(store, &root, &scope)?;
            let mut location = store.returned_view_location(path)?;
            for (name, entry) in selection.response.entries().into_iter().flatten() {
                if let [best] = entry.best.as_slice() {
                    let (key, cell) = &selection.candidates[best.id - 1];
                    if matches!(store.require_result(cell)?.value, OwnedValue::Error(ref error) if error == &cause)
                    {
                        if let Some(place) = crate::read_model::selection_binding(
                            store,
                            key.as_ref(),
                            cell,
                            name,
                            Some(path),
                        )?
                        .definition
                        {
                            location = place;
                        }
                        break;
                    }
                }
            }
            Ok(Some(crate::CellDiagnostic {
                site: crate::storage::DiagnosticSite::from(location),
                message: cause.to_string(),
            }))
        }
        Err(error) if error.invalidates_command() && !crate::interrupt::exhausted(&error) => {
            Err(error)
        }
        Err(error) => {
            let location = match &error {
                CoreError::Read(
                    crate::ReadFailure::SqlLowering { location: Some(place), .. }
                    | crate::ReadFailure::SqlPlannerDefect { location: Some(place), .. },
                ) => place.clone(),
                _ => store.returned_view_location(path)?,
            };
            let mut site = crate::storage::DiagnosticSite::from(location);
            if matches!(error, CoreError::Read(crate::ReadFailure::SqlPlannerDefect { .. })) {
                site.code = Some(crate::storage::DiagnosticCode::SqlPlannerDefect);
            }
            let message = match error {
                CoreError::LocatedLimit { message, .. } => message,
                error => error.to_string(),
            };
            Ok(Some(crate::CellDiagnostic {
                site,
                message,
            }))
        }
    }
}
#[derive(Deserialize, Serialize)]
pub struct CompiledProjection {
    #[serde(flatten)]
    pub query: crate::sql::CompiledQuery,
    pub version: u64,
    pub inspection: Projection,
}

fn compile_projection(
    store: &Store,
    mut display: Projection,
    returned_location: Option<String>,
) -> Result<CompiledProjection> {
    let columns: Vec<_> = display
        .columns
        .iter_mut()
        .map(|column| (column.name.clone(), column.application.take()))
        .collect();
    // Where each column is declared, for an error of the query.
    let places = display
        .columns
        .iter()
        .map(|column| -> Result<_> {
            let definition = match &column.binding.definition {
                Some(place) => Some(place.clone()),
                None => match display.scope.path.as_deref() {
                    Some(path) => store.prepared_field_definition(
                        path,
                        &display.dimension.cell,
                        &column.cell,
                        &column.name,
                    )?,
                    None => None,
                },
            };
            Ok(definition.filter(|place| store.diagnostic_place(place).is_some()))
        })
        .collect::<Result<Vec<_>>>()?;
    let definition = match display.scope.path.as_deref() {
        Some(path) => store.displayed_dimension_definition(path, &display.dimension.cell)?,
        None => None,
    };
    let domain = store.cell_dimension_domain(&display.dimension.cell)?;
    let population_name = match domain
        .as_ref()
        .and_then(|domain| domain.image_input_type())
        .cloned()
    {
        Some(input) => format!(
            "image of {}",
            crate::read_model::TypePresentation::active(
                display.scope.path.as_deref().unwrap_or("")
            )?
            .with_definitions(store, &input)?
            .name
        ),
        None if domain.as_ref().is_some_and(|domain| domain.is_image()) => "image".to_owned(),
        None => display.dimension.r#type.name.clone(),
    };
    let population_place = definition
        .and_then(|place| store.diagnostic_place(&place))
        .map(|place| crate::sql::planner::DisplayedPopulation {
            name: population_name,
            definition: place.clone(),
            location: returned_location.unwrap_or(place),
        });
    let formulas =
        DisplayFormulas::prepare(store, &display.dimension.cell, &columns, display.scope.path.as_deref());
    let query = crate::sql::planner::compile(
        store,
        &display.dimension.cell,
        &columns,
        formulas,
        &places,
        population_place.as_ref(),
        display.scope.path.as_deref(),
    )?;
    Ok(CompiledProjection {
        query,
        version: display.version,
        inspection: display,
    })
}

pub(crate) fn project(
    store: &Store,
    engine: &Engine,
    cell: &CellId,
    scope: &DisplayScope,
) -> Result<Projection> {
    let completed = store.require_result(cell)?;
    if let OwnedValue::Error(cause) = &completed.value {
        return Err(CoreError::Semantic(cause.clone()));
    }
    let (OwnedValue::Set { plan, source }, StaticType::Set(dtype)) =
        (&completed.value, &completed.r#type)
    else {
        return Err("display expects a dimension".into());
    };
    let selection = select(store, cell, scope)?;
    let presentation = crate::read_model::TypePresentation::current(
        engine,
        store,
        scope.path.as_deref().unwrap_or(""),
    )?;
    let mut evaluator = crate::module_graph::cell_evaluator()?;
    let mut columns = Vec::new();
    for (name, entry) in selection.response.entries().into_iter().flatten() {
        let best = &entry.best;
        if best.is_empty() {
            continue;
        }
        if best.len() != 1 {
            return Err(crate::read_model::metric_ambiguity(
                store,
                &selection.candidates,
                best,
                name,
                scope.path.as_deref(),
                crate::AmbiguityContext::DimensionDisplay,
            )?);
        }
        let index = best[0].id - 1;
        let (key, metric) = selection
            .candidates
            .get(index)
            .ok_or("missing selected display metric")?;
        let application = CellFormula {
            operation: Operation::Member(Member::default()),
            inputs: vec![
                CellInput::Cell(cell.clone()),
                CellInput::Cell(metric.clone()),
            ],
        };
        let selected = evaluator.evaluate(&application, store.fetch())?;
        if let OwnedValue::Error(cause) = &selected.value {
            return Err(CoreError::Semantic(cause.clone()));
        }
        let (OwnedValue::Metric(metric_plan), StaticType::Metric(metric_type)) =
            (&selected.value, &selected.r#type)
        else {
            return Err("display column has no metric plan".into());
        };
        let nullable = !entry.full || metric_plan.properties.nullable;
        let result = presentation.owned(engine, store, &metric_type.result)?;
        columns.push(ProjectedColumn {
            name: name.clone(),
            cell: metric.clone(),
            r#type: result,
            nullable,
            applicability: if entry.full {
                Applicability::Full
            } else {
                Applicability::Partial
            },
            binding: crate::read_model::selection_binding(
                store,
                key.as_ref(),
                metric,
                name,
                scope.path.as_deref(),
            )?,
            expression: metric_plan.expression.clone(),
            value: if reference_type(&metric_type.result) {
                ColumnType::Reference(metric_type.result.clone())
            } else {
                ColumnType::Scalar(metric_type.result.clone())
            },
            application: Some((application, selected)),
        });
    }
    if columns.is_empty() {
        let domain = store
            .cell_dimension_domain(cell)?
            .ok_or("missing display domain")?;
        if (domain.is_image() && !dtype.has_product_type())
            || store.cell_display_value(&domain)?.is_some()
            || store.cell_display_value_for_type(dtype)?.is_some()
        {
            columns.push(ProjectedColumn {
                name: "_value".into(),
                cell: *cell,
                r#type: presentation.owned(engine, store, dtype)?,
                nullable: false,
                applicability: Applicability::Full,
                binding: BindingView {
                    cell: cell.to_string(),
                    namespace: String::new(),
                    domain: None,
                    exported_name: "_value".into(),
                    effective_name: "_value".into(),
                    imported_in: None,
                    definition: None,
                    description: None,
                },
                expression: Expr::Input(*cell),
                application: None,
                value: if reference_type(dtype) {
                    ColumnType::Reference(dtype.clone())
                } else {
                    ColumnType::Scalar(dtype.clone())
                },
            });
        }
    }
    Ok(Projection {
        version: 1,
        kind: ProjectionKind::Dimension,
        scope: scope.clone(),
        columns,
        dimension: ProjectedDimension {
            cell: cell.clone(),
            r#type: presentation.owned(engine, store, dtype)?,
            plan: plan.clone(),
            source: source.clone(),
        },
    })
}

fn reference_type(dtype: &Type) -> bool {
    use crate::semantic_plan::identity::BaseIdentity;
    match dtype {
        Type::Base(BaseIdentity::Declared(_)) | Type::OpaqueSubset { .. } => true,
        Type::Set(node) => match node.as_ref() {
            crate::sets::Node::Product { .. } => true,
            crate::sets::Node::Union { parts } | crate::sets::Node::Intersection { parts } => {
                parts.iter().any(reference_type)
            }
            crate::sets::Node::Refinement { parent, .. } | crate::sets::Node::Negate { parent } => {
                reference_type(parent)
            }
            crate::sets::Node::Literal { primitive, .. } => reference_type(primitive),
            crate::sets::Node::Empty | crate::sets::Node::Any => false,
        },
        _ => false,
    }
}

/// The ordinary member/completion selector, with an ephemeral qualified Scope.
/// No cells, Names, native metric views or second catalogue are written here.
pub(crate) fn select(
    store: &Store,
    cell: &CellId,
    scope: &DisplayScope,
) -> Result<crate::semantic_plan::evaluation::Selection> {
    let key = file_scope_key(store, scope.path.as_deref());
    let qualified = scope
        .namespace
        .as_deref()
        .map(|namespace| -> Result<_> {
            let scope = crate::scope::FileScope {
                imports: vec![crate::scope::Import {
                    namespace: namespace.into(),
                    views: scope.views.clone().unwrap_or_default(),
                }],
            };
            let formula = CellFormula {
                operation: Operation::Scope(scope.clone()),
                inputs: vec![],
            };
            Ok((
                formula.id()?,
                formula,
                Completed::new(OwnedValue::Scope(scope), StaticType::Scope)?,
            ))
        })
        .transpose()?;
    let mut inputs = vec![CellInput::Cell(cell.clone())];
    if let Some((id, ..)) = &qualified {
        inputs.push(CellInput::Cell(id.clone()));
    }
    let formula = CellFormula {
        operation: Operation::Interface(Interface::new(AccessScope {
            key,
            qualified: qualified.is_some(),
        })),
        inputs,
    };
    let local = qualified
        .into_iter()
        .map(|(id, formula, result)| (id, crate::storage::GraphCell::new(formula, result)))
        .collect();
    crate::module_graph::cell_evaluator()?.select_decision(
        &formula,
        |key| store.cell_selector_bindings(key),
        crate::storage::CellOverlay {
            store,
            local: &local,
        },
    )
}

fn file_scope_key(store: &Store, path: Option<&str>) -> CellNameKey {
    CellNameKey::FileScope(store.canonical_file_path(path.unwrap_or("")))
}

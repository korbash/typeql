//! Request-local projection of a dimension. The returned set is the row source;
//! scope selects columns, and never enters its CellId or changes its source.
use crate::read_model::{Applicability, BindingView, DisplayRequest, DisplayTarget, PresentedType};
use crate::semantic_plan::{
    values::{SetPlan, Source, StaticType, Value as OwnedValue},
    Expr, Type,
};
use crate::{
    lua_boundary::DisplayScope,
    storage::{
        cell_operation::{AccessScope, Interface, Operation},
        CellFormula, CellId, CellInput, DeclarationLocation, LocalCells, ReturnedView,
        Store,
    },
    sql::planner::PlanCache,
    CoreError,
};
use serde::{Deserialize, Serialize};
type Result<T> = std::result::Result<T, CoreError>;

#[derive(Deserialize, Serialize)]
pub struct Projection {
    version: u64,
    kind: ProjectionKind,
    dimension: ProjectedDimension,
    scope: DisplayScope,
    pub(crate) columns: Vec<ProjectedColumn>,
    #[serde(skip)]
    local: LocalCells,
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
    application: Option<CellId>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", content = "type", rename_all = "lowercase")]
enum ColumnType {
    Reference(Type),
    Scalar(Type),
}

pub(crate) fn read(store: &Store, plans: &PlanCache, request: DisplayRequest) -> Result<Projection> {
    let (cell, scope, _) = resolve_target(store, request)?;
    project(store, plans, &cell, &scope)
}

fn resolve_target(
    store: &Store,
    request: DisplayRequest,
) -> Result<(CellId, DisplayScope, Option<ReturnedView>)> {
    let mut scope = request
        .scope
        .map_or_else(DisplayScope::default, |scope| DisplayScope {
            path: scope.path,
            namespace: scope.namespace,
            views: scope.views,
        });
    match request.selector {
        DisplayTarget::Name { saved: address } => {
            address.validate().map_err(CoreError::Invalid)?;
            let key = crate::read_model::saved_name_key(&address)?;
            let candidate = store
                .published_name(&key)?
                .filter(|candidate| store.definition_id(candidate.cell).to_string() == address.cell)
                .ok_or("saved dimension name changed; open its current name")?;
            if scope.path.is_none() {
                return Err("dimension display requires the request file scope".into());
            }
            Ok((candidate.cell, scope, None))
        }
        DisplayTarget::Declaration { declaration } => {
            declaration.validate().map_err(CoreError::Invalid)?;
            let key = crate::read_model::saved_name_key(&declaration)?;
            let candidate = store.published_name(&key)?
                .filter(|candidate| store.definition_id(candidate.cell).to_string() == declaration.cell)
                .ok_or("Сохранённое имя удалено или изменено. Откройте актуальное объявление.")?;
            let path = &candidate.metadata.definition()
                .ok_or("Нет файла объявления для показа данных")?.path;
            scope = DisplayScope { path: Some(path.clone()), ..Default::default() };
            let Some(domain) = key.domain() else {
                return Ok((candidate.cell, scope, None));
            };
            // A metric is a column on its exact declaration receiver. Its
            // domain key identifies a population recipe, not a row-source cell.
            let formula = store.formula(&candidate.cell)?.ok_or("Missing metric formula")?;
            let root = crate::semantic_plan::domains::Domain::declaration_cell(&formula)
                .ok_or("Нет области объявления для показа метрики")?;
            if store.cell_dimension_domain(&root)?.map(|d| d.key()).transpose()?.as_ref() != Some(domain) {
                return Err("Область метрики изменилась".into());
            }
            scope.namespace = Some(declaration.namespace);
            scope.views = Some(vec![crate::scope::View {
                only: Some([declaration.name.clone()].into()),
                ..Default::default()
            }]);
            let selected = select(store, &root, &scope)?;
            let mut members =
                selected.members(store, Some(path), crate::AmbiguityContext::DimensionDisplay);
            let member = members
                .next()
                .transpose()?
                .ok_or("Метрика недоступна на области объявления")?;
            if !member.parts.is_empty()
                || member.cell != &candidate.cell
                || members.next().is_some()
            {
                return Err("Не удалось однозначно выбрать объявленную метрику".into());
            }
            Ok((root, scope, None))
        }
        DisplayTarget::File { path } => {
            let (cell, returned) = returned_dimension(store, &path, &mut scope)?;
            Ok((cell, scope, Some(returned)))
        }
    }
}

pub(crate) fn returned_dimension(
    store: &Store,
    path: &str,
    scope: &mut DisplayScope,
) -> Result<(CellId, ReturnedView)> {
    let returned = store
        .module_return(path)?
        .ok_or(CoreError::Read(crate::ReadFailure::NoReturnedDimension))?;
    let root = resolve_returned(store, &returned, scope)?;
    Ok((root, returned))
}

fn resolve_returned(
    store: &Store,
    returned: &ReturnedView,
    scope: &mut DisplayScope,
) -> Result<CellId> {
    if scope.path.is_none() {
        scope.path = Some(returned.path.clone());
    }
    if scope.namespace.is_none() {
        if let Some(view) = &returned.view {
            scope.namespace = Some(view.namespace.as_str().to_owned());
            scope.views = Some(view.views.clone());
        }
    }
    Ok(match &returned.input {
        CellInput::Name(key) => {
            let Some(name) = store.cell_get_name(key)? else {
                // A returned `ns.NAME` is read here, when the view is shown:
                // the file builds no formula that would read it earlier.
                let message = match key {
                    crate::storage::CellNameKey::Object { .. } => {
                        format!("no namespace export {key}")
                    }
                    _ => crate::ReadFailure::MISSING_RETURNED_NAME.into(),
                };
                return Err(CoreError::Read(crate::ReadFailure::MissingReturnedName {
                    location: returned.location(),
                    message,
                }));
            };
            name.cell
        }
        CellInput::Cell(cell) => *cell,
    })
}

pub(crate) fn compile(
    store: &Store,
    plans: &PlanCache,
    request: DisplayRequest,
    options: Option<crate::sql::planner::Planning<'_>>,
) -> Result<CompiledProjection> {
    let max_lag = request.max_lag;
    let (root, scope, returned) = resolve_target(store, request)?;
    let place = returned.map(|view| view.location());
    compile_resolved(store, plans, &root, &scope, place, max_lag, options)
}

fn compile_resolved(
    store: &Store,
    plans: &PlanCache,
    root: &CellId,
    scope: &DisplayScope,
    returned_place: Option<DeclarationLocation>,
    max_lag: Option<u64>,
    options: Option<crate::sql::planner::Planning<'_>>,
) -> Result<CompiledProjection> {
    let _phase = crate::interrupt::Phase::Projection.enter();
    let location = returned_place
        .as_ref()
        .and_then(|place| store.diagnostic_place(place));
    crate::interrupt::with_planning_work(|| {
        Type::with_proof_memo(|| {
            let display = project(store, plans, root, scope)?;
            compile_projection(
                store,
                plans,
                max_lag,
                options,
                display,
                location.clone(),
            )
        })
    })
    .map_err(|mut error| {
        if crate::interrupt::sql_output_too_large(&error) {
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
/// A published reader can reuse a validated physical plan. The semantic
/// graph stores neither SQL text nor a readiness bit.
pub(crate) fn check_returned(
    store: &Store,
    plans: &PlanCache,
    returned: &ReturnedView,
    diagnosed: &std::collections::BTreeSet<CellId>,
) -> Result<Option<crate::CellDiagnostic>> {
    // A failed module has no current view; its saved cause owns the syntax
    // range. Preparing a view would replace that range with a return fallback.
    if !diagnosed.is_empty() && store.module_failure_cause(&returned.module)?.is_some() {
        return Ok(None);
    }
    let mut scope = DisplayScope::default();
    let root = match resolve_returned(store, returned, &mut scope) {
        Ok(root) => root,
        Err(CoreError::Read(crate::ReadFailure::MissingReturnedName { location, message })) => {
            return Ok(Some(crate::CellDiagnostic {
                site: crate::storage::DiagnosticSite::from(location),
                message,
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
        let selection = crate::interrupt::with_planning_work(|| select(store, &root, &scope))?;
        let mut reported_failure = false;
        let mut unreported_failure = false;
        for entry in selection
            .response
            .entries()
            .into_iter()
            .flatten()
            .map(|(_, entry)| entry)
        {
            for id in entry.best.iter().flat_map(|best| best.ids()) {
                let (_, metric) = &selection.candidates[id - 1];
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
    let place = returned.location();
    match compile_resolved(store, plans, &root, &scope, Some(place.clone()), None, None) {
        Ok(_) => Ok(None),
        Err(CoreError::Semantic(cause)) => {
            // A selected failed metric retains its declaration site. Equal
            // messages at different declarations are independent causes.
            let selection = select(store, &root, &scope)?;
            let mut location = place;
            'members: for (name, entry) in selection.response.entries().into_iter().flatten() {
                let [best] = entry.best.as_slice() else {
                    continue;
                };
                for id in best.ids() {
                    let (key, cell) = &selection.candidates[id - 1];
                    if matches!(store.require_result(cell)?.value, OwnedValue::Error(ref error) if error == &cause)
                    {
                        if let Some(place) = crate::read_model::selection_binding(
                            store,
                            key.as_ref(),
                            cell,
                            name,
                            Some(&returned.path),
                        )?
                        .definition
                        {
                            location = place;
                        }
                        break 'members;
                    }
                }
            }
            Ok(Some(crate::CellDiagnostic {
                site: crate::storage::DiagnosticSite::from(location),
                message: cause.to_string(),
            }))
        }
        Err(error) if error.invalidates_command() && !crate::interrupt::sql_output_too_large(&error) => {
            Err(error)
        }
        Err(error) => {
            let location = match &error {
                CoreError::Read(
                    crate::ReadFailure::SqlLowering { location: Some(place), .. }
                    | crate::ReadFailure::SqlPlannerDefect { location: Some(place), .. },
                ) => place.clone(),
                _ => place,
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
    plans: &PlanCache,
    max_lag: Option<u64>,
    options: Option<crate::sql::planner::Planning<'_>>,
    mut display: Projection,
    returned_location: Option<String>,
) -> Result<CompiledProjection> {
    let columns: Vec<_> = display
        .columns
        .iter()
        .map(|column| (column.name.clone(), column.application))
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
            crate::read_model::TypePresentation::current(
                store.names(),
                display.scope.path.as_deref().unwrap_or(""),
            )?
            .with_definitions(&input)?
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
    let query = crate::sql::planner::compile(
        store,
        plans,
        max_lag,
        options,
        crate::sql::planner::View {
            root: &display.dimension.cell,
            columns: &columns,
            places: &places,
            population_place: population_place.as_ref(),
            diagnostic_path: display.scope.path.as_deref(),
        },
        std::mem::take(&mut display.local),
    )?;
    Ok(CompiledProjection {
        query,
        version: store.read_revision(),
        inspection: display,
    })
}

pub(crate) fn project(
    store: &Store,
    plans: &PlanCache,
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
        store.names(),
        scope.path.as_deref().unwrap_or(""),
    )?;
    let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
    let mut local = LocalCells::new();
    let mut columns = Vec::new();
    for member in selection.members(
        store,
        scope.path.as_deref(),
        crate::AmbiguityContext::DimensionDisplay,
    ) {
        let member = member?;
        let application = member.application(*cell);
        let (id, application) =
            plans.projection_cell(store, &mut evaluator, &mut local, application)?;
        let selected = &application.result;
        if let OwnedValue::Error(cause) = &selected.value {
            return Err(CoreError::Semantic(cause.clone()));
        }
        let (OwnedValue::Metric(metric_plan), StaticType::Metric(metric_type)) =
            (&selected.value, &selected.r#type)
        else {
            return Err("display column has no metric plan".into());
        };
        let result = presentation.with_definitions(&metric_type.result)?;
        // A combined read has no single declaration address to navigate to.
        // Use its application identity, never an arbitrary branch as owner.
        let (key, selected) = if member.parts.is_empty() {
            (member.key, member.cell)
        } else {
            (None, &id)
        };
        columns.push(ProjectedColumn {
            name: member.name.into(),
            cell: *selected,
            r#type: result,
            nullable: metric_plan.properties.nullable,
            applicability: member.applicability,
            binding: crate::read_model::selection_binding(
                store,
                key,
                selected,
                member.name,
                scope.path.as_deref(),
            )?,
            expression: metric_plan.expression.clone(),
            value: if reference_type(&metric_type.result) {
                ColumnType::Reference(metric_type.result.clone())
            } else {
                ColumnType::Scalar(metric_type.result.clone())
            },
            application: Some(id),
        });
    }
    if columns.is_empty() {
        // Use the ordinary identity operation, including its type and plan
        // cache entry. An image of IDs already carries the requested value.
        let ready = dtype
            .product_layout(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))?
            .is_some_and(|fields| crate::semantic_plan::identity::is_system_id(&fields));
        let (application, result, expression) = if ready {
            (None, dtype.clone(), Expr::Input(*cell))
        } else {
            let formula = CellFormula {
                operation: Operation::Call {
                    method: crate::operations::Method::Id,
                    arguments: vec![],
                },
                inputs: vec![CellInput::Cell(*cell)],
            };
            let (id, value) = plans.projection_cell(store, &mut evaluator, &mut local, formula)?;
            if let OwnedValue::Error(cause) = &value.result.value {
                return Err(CoreError::Semantic(cause.clone()));
            }
            let (OwnedValue::Metric(plan), StaticType::Metric(metric)) =
                (&value.result.value, &value.result.r#type)
            else {
                return Err("system ID has no metric plan".into());
            };
            (Some(id), metric.result.clone(), plan.expression.clone())
        };
        columns.push(ProjectedColumn {
            name: "id".into(),
            cell: *cell,
            r#type: presentation.with_definitions(&result)?,
            nullable: false,
            applicability: Applicability::Full,
            binding: BindingView {
                cell: store.definition_id(*cell).to_string(),
                namespace: String::new(),
                domain: None,
                exported_name: "id".into(),
                effective_name: "id".into(),
                imported_in: None,
                definition: None,
                description: None,
            },
            expression,
            application,
            value: ColumnType::Reference(result),
        });
    }
    Ok(Projection {
        version: 1,
        kind: ProjectionKind::Dimension,
        scope: scope.clone(),
        columns,
        local,
        dimension: ProjectedDimension {
            cell: cell.clone(),
            r#type: presentation.with_definitions(dtype)?,
            plan: plan.clone(),
            source: source.clone(),
        },
    })
}

fn reference_type(dtype: &Type) -> bool {
    use crate::semantic_plan::identity::BaseIdentity;
    match dtype {
        Type::Base(BaseIdentity::Declared(_)) | Type::OpaqueSubset(_) => true,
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
    let key = store.names().file_scope_key(scope.path.as_deref().unwrap_or(""));
    let context = scope.namespace.as_ref().map(|namespace| crate::scope::FileScope {
        imports: vec![crate::scope::Import {
            namespace: namespace.into(),
            views: scope.views.clone().unwrap_or_default(),
        }],
    });
    let formula = CellFormula {
        operation: Operation::Interface(Interface::new(AccessScope {
            key,
            qualified: context.is_some(),
        })),
        inputs: vec![CellInput::Cell(*cell)],
    };
    crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?.select_in_scope(
        &formula,
        context.as_ref(),
        store.names(),
        store.fetch(),
    )
}


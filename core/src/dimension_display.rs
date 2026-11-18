//! Request-local projection of a dimension. The returned set is the row source;
//! scope selects columns, and never enters its CellId or changes its source.
use crate::semantic_plan::{
    values::{Completed, StaticType, Value as OwnedValue},
    Type,
};
use crate::{
    storage::{CellFormula, CellId, CellInput, CellNameKey, Store},
    CoreError, Engine,
};
use serde_json::{json, Value};
type Result<T> = std::result::Result<T, CoreError>;

pub(crate) fn read(store: &Store, engine: &Engine, request: &Value) -> Result<Value> {
    let selector = &request["selector"];
    let mut scope = request["scope"].clone();
    let cell = if let Some(saved) = selector.get("saved") {
        let address =
            typeql_protocol::protocol::SavedAddress::parse(saved).map_err(CoreError::Invalid)?;
        let candidates = store.cell_candidates(&address.namespace, &address.name)?;
        if candidates.len() != 1 || candidates[0].cell.0 != address.cell {
            return Err("saved dimension name changed; open its current name".into());
        }
        if !scope["path"].is_string() {
            return Err("dimension display requires the request file scope".into());
        }
        candidates[0].cell.clone()
    } else {
        let path = selector["path"]
            .as_str()
            .ok_or("dimension display requires a saved file")?;
        let (value, view) = store
            .module_return(path)?
            .ok_or("saved file has no returned dimension")?;
        if !scope["path"].is_string() {
            scope = json!({"path":path});
        }
        if !scope["namespace"].is_string() {
            if let Some(view) = view {
                scope["namespace"] = json!(view.namespace);
                scope["views"] = json!(view.views);
            }
        }
        match value {
            CellInput::Name(key) => {
                store
                    .cell_name(&key.namespace, &key.storage_name())?
                    .ok_or("returned dimension name no longer exists")?
                    .cell
            }
            CellInput::Cell(cell) => cell,
        }
    };
    project(store, engine, &cell, &scope)
}
pub(crate) fn compile(store:&Store,engine:&Engine,request:&Value)->Result<Value> {
    let display=read(store,engine,request).map_err(|error|CoreError::Invalid(format!("SQL: {error}")))?;
    compile_projection(store,display)
}
pub(crate) fn compile_projection(store:&Store,display:Value)->Result<Value> {
    let cell=CellId(display["dimension"]["cell"].as_str().ok_or("display lost its dimension identity")?.into());
    let columns=display["columns"].as_array().ok_or("display lost its selected columns")?.iter().map(|column|Ok((column["name"].as_str().ok_or("display column has no name")?.into(),CellId(column["cell"].as_str().ok_or("display column has no metric")?.into())))).collect::<Result<Vec<_>>>()?;
    let graph=crate::semantic_plan::presentation::dimension(store,&cell,columns)?;
    let mut compiled=crate::sql::compile_graph(graph)?;compiled["version"]=json!(1);compiled["inspection"]=display;Ok(compiled)
}

pub(crate) fn project(
    store: &Store,
    engine: &Engine,
    cell: &CellId,
    scope: &Value,
) -> Result<Value> {
    let completed = store.cell_result_required(cell)?;
    if let OwnedValue::Error(cause) = &completed.value {
        return Err(cause.clone().into());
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
        scope["path"].as_str().unwrap_or(""),
    )?;
    let mut evaluator = crate::module_graph::cell_evaluator()?;
    let mut columns = Vec::new();
    for name in selection.response["value"]["names"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let entry = &selection.response["value"]["entries"][name];
        let best = entry["best"]
            .as_array()
            .ok_or("display selection has no candidates")?;
        if best.is_empty() {
            continue;
        }
        if best.len() != 1 {
            let conflicts = best
                .iter()
                .filter_map(|candidate| candidate["id"].as_u64())
                .filter_map(|id| selection.candidates.get(id as usize - 1))
                .map(|(key, cell)| {
                    let binding = store
                        .cell_candidates(&key.namespace, &key.storage_name())?
                        .into_iter()
                        .find(|binding| binding.cell == *cell)
                        .ok_or("missing conflicting display binding")?;
                    Ok(crate::read_model::binding_descriptor(
                        key,
                        cell,
                        &json!(name),
                        &binding.metadata,
                        scope["path"].as_str(),
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            return Err(format!(
                "ambiguous metric {name} in dimension display: {}",
                json!(conflicts)
            )
            .into());
        }
        let index = best[0]["id"].as_u64().ok_or("missing selected metric id")? as usize - 1;
        let (key, metric) = selection
            .candidates
            .get(index)
            .ok_or("missing selected display metric")?;
        let application = CellFormula {
            operation: "member".into(),
            inputs: vec![
                CellInput::Cell(cell.clone()),
                CellInput::Cell(metric.clone()),
            ],
            literals: json!({}),
        };
        let selected = evaluator.evaluate(
            &application,
            |id| {
                Ok((
                    store
                        .cell_formula(id)?
                        .ok_or("missing display application input")?,
                    store.cell_result_required(id)?,
                ))
            },
            crate::semantics::binary_type,
        )?;
        if let OwnedValue::Error(cause) = &selected.value {
            return Err(cause.clone().into());
        }
        let (OwnedValue::Metric(metric_plan), StaticType::Metric(metric_type)) =
            (&selected.value, &selected.r#type)
        else {
            return Err("display column has no metric plan".into());
        };
        let binding = store
            .cell_candidates(&key.namespace, &key.storage_name())?
            .into_iter()
            .find(|binding| binding.cell == *metric)
            .ok_or("missing display binding")?;
        let nullable = entry["full"] != true || metric_plan.properties.nullable;
        let result = presentation.owned(engine, store, &metric_type.result)?;
        columns.push(json!({"name":name,"cell":metric.0,"type":result,"nullable":nullable,
            "applicability":if entry["full"]==true{"full"}else{"partial"},
            "binding":crate::read_model::binding_descriptor(key,metric,&json!(name),&binding.metadata,scope["path"].as_str()),
            "expression":metric_plan.expression,"value":{"kind":if reference_type(&metric_type.result){"reference"}else{"scalar"},"type":metric_type.result}}));
    }
    Ok(
        json!({"version":1,"kind":"dimension","dimension":{"cell":cell.0,"type":presentation.owned(engine,store,dtype)?,"plan":plan,"source":source},"scope":scope,"columns":columns}),
    )
}

fn reference_type(dtype: &Type) -> bool {
    use crate::semantic_plan::identity::BaseIdentity;
    match dtype {
        Type::Base(BaseIdentity::Declared(_)) | Type::OpaqueSubset { .. } => true,
        Type::Set(node) => {
            if matches!(node.tag.as_str(), "product" | "cube") {
                return true;
            }
            let mut found = false;
            let _ = node.as_ref().clone().try_map_refs(|child, _| {
                found |= reference_type(&child);
                Ok::<_, CoreError>(())
            });
            found
        }
        _ => false,
    }
}

/// The ordinary member/completion selector, with an ephemeral qualified Scope.
/// No cells, Names, native metric views or second catalogue are written here.
pub(crate) fn select(
    store: &Store,
    cell: &CellId,
    scope: &Value,
) -> Result<crate::semantic_plan::saved::Selection> {
    let key = CellNameKey {
        domain: None,
        namespace: crate::scope::FILE_SCOPES.into(),
        name: store.canonical_file_path(scope["path"].as_str().unwrap_or("")),
    };
    let qualified = scope["namespace"]
        .as_str()
        .map(|namespace| -> Result<_> {
            let scope = crate::scope::FileScope {
                imports: vec![crate::scope::Import {
                    namespace: namespace.into(),
                    views: serde_json::from_value(
                        scope.get("views").cloned().unwrap_or_else(|| json!([])),
                    )
                    .map_err(|e| CoreError::Invalid(e.to_string()))?,
                }],
            };
            let formula = CellFormula {
                operation: "scope".into(),
                inputs: vec![],
                literals: json!(scope),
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
        operation: "lookup-read".into(),
        inputs,
        literals: json!({"lookup":{"method":"interface","file_scope":key,"qualified":qualified.is_some()}}),
    };
    crate::module_graph::cell_evaluator()?.select_decision(
        &formula,
        |key| store.cell_selector_bindings(key),
        |cell| {
            if let Some((id, formula, value)) = &qualified {
                if cell == id {
                    return Ok((formula.clone(), value.clone()));
                }
            }
            Ok((
                store.cell_formula(cell)?.ok_or("missing display input")?,
                store.cell_result_required(cell)?,
            ))
        },
    )
}

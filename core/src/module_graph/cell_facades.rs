//! Formula cell results and native facade metadata.
use super::*;
#[cfg(test)]
pub(super) fn hash(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(crate::storage::canonical_key(value)?)
    ))
}
pub(super) fn text<'a>(value: &'a Value) -> Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| "missing graph reference".into())
}
pub(super) fn storage(key: &str) -> Result<Value> {
    Ok(crate::set_requests::evaluate(&json!({"method":"storage","left":key}))?["value"].clone())
}
/// The retained composition has one constructor for ordinary declaration
/// publication and memo restoration. Only current Names supply metric members.
pub(super) fn compose_current_names(scope: &str, constraints: impl IntoIterator<Item=CellId>) -> Result<CellId> {
    let mut inputs=Vec::new();let mut names=Vec::new();
    for (name,binding) in crate::context::with(|c|c.store.cell_members(scope))? {
        if name=="*" {continue;}
        if matches!(crate::context::with(|c|c.store.cell_result_required(&binding.cell))?.r#type,crate::semantic_plan::values::StaticType::Metric(_)|crate::semantic_plan::values::StaticType::Error) {
            names.push(name);inputs.push(crate::storage::CellInput::Cell(binding.cell));
        }
    }
    inputs.extend(constraints.into_iter().map(crate::storage::CellInput::Cell));
    complete(CellFormula{operation:"composition".into(),inputs,literals:json!(names)})
}
pub(super) fn complete(formula: CellFormula) -> Result<CellId> {
    let id = crate::context::with(|c| c.store.cell_put(&formula))?;
    if crate::context::with(|c| c.store.cell_result(&id))?.is_some() { return Ok(id); }
    let mut evaluator=cell_evaluator()?;
    let result=evaluator.evaluate(&formula,|input| crate::context::with(|c|Ok((
        c.store.cell_formula(input)?.ok_or("missing immutable input formula")?,c.store.cell_result_required(input)?))))?;
    crate::context::with(|c|c.store.cell_complete(&id,&result))?;
    Ok(id)
}
/// A constructor publishes its own result directly. Restoring a transport
/// reference does not compute a cell and cannot create a diagnostic from an
/// obsolete facade. Structural helper cells inherit the enclosing constructor's
/// source metadata when their Error reaches that result.
pub(super) fn complete_at(
    formula: CellFormula, location: &Value, related: &Value, owner: Option<&str>, name: &str,
) -> Result<CellId> {
    let scope=if formula.operation=="formula" {formula.inputs.first().and_then(|input|if let crate::storage::CellInput::Cell(cell)=input {Some(cell.0.clone())}else{None}).unwrap_or_default()}else{String::new()};
    let selection=matches!(formula.operation.as_str(),"member"|"lookup-read").then(||formula.clone());
    let cell=complete(formula)?;
    let mut metadata=json!({"diagnostic":location,"related":related});
    if let Some(formula)=selection {
        if matches!(crate::context::with(|c|c.store.cell_result_required(&cell))?.value,crate::semantic_plan::values::Value::Error(ref cause) if cause.starts_with("ambiguous metric")) {
            let mut evaluator=cell_evaluator()?;
            let (_,chosen)=evaluator.select_with_names(&formula,
                |key|crate::context::with(|c|c.store.cell_selector_bindings(key)),
                |id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing ambiguity input")?,c.store.cell_result_required(id)?))))?;
            let mut related=Vec::new();
            for (key,cell) in chosen {
                for binding in crate::context::with(|c|c.store.cell_candidates(&key.namespace,&key.storage_name()))?.into_iter().filter(|binding|binding.cell==cell) {
                    if binding.metadata["definition"].is_object() {let mut place=binding.metadata["definition"].clone();place["name"]=json!(format!("{}.{}",key.namespace,key.name));related.push(place);}
                }
            }
            metadata["related"]=json!(related);
        }
    }
    if let Some(module)=owner {metadata["declared_by"]=json!(module);}
    crate::context::with(|c|c.store.cell_publish_error(&cell,&metadata,&scope,name))?;
    Ok(cell)
}
pub(crate) fn cell_evaluator()->Result<crate::semantic_plan::saved::Evaluator> {
    use crate::semantic_plan::{identity::{BaseIdentity, BuiltinKind}, values::StaticType, Type};
    let mut types = [BuiltinKind::String,BuiltinKind::Number,BuiltinKind::Bool,BuiltinKind::Null,
        BuiltinKind::Unit,BuiltinKind::Time,BuiltinKind::TimeOfDay,BuiltinKind::Duration,
        BuiltinKind::CalendarDuration,BuiltinKind::Record,BuiltinKind::Pair].into_iter()
        .map(|kind|(kind.name().to_owned(),Type::Base(BaseIdentity::Builtin(kind))))
        .collect::<BTreeMap<_,_>>();
    for (name,binding) in crate::context::with(|c|c.store.cell_members("@sdk"))? {
        if let StaticType::Set(dtype)=crate::context::with(|c|c.store.cell_result_required(&binding.cell))?.r#type {
            types.insert(name,dtype);
        }
    }
    crate::semantic_plan::saved::Evaluator::new(&types)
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
    hash(&(&formula.operation, inputs, &formula.literals))
}
pub(super) fn type_cell(key: &str, named: &BTreeMap<String, CellId>) -> Result<CellId> {
    type_cell_with(key, named, &mut complete)
}
/// Compute the same canonical formula identity without publishing any cells.
pub(super) fn type_cell_id(key: &str, named: &BTreeMap<String, CellId>) -> Result<CellId> {
    type_cell_with(key, named, &mut |formula| formula.id())
}
fn type_cell_with(
    key: &str,
    named: &BTreeMap<String, CellId>,
    finish: &mut impl FnMut(CellFormula) -> Result<CellId>,
) -> Result<CellId> {
    if let Some(cell) = named.get(key) {
        return Ok(cell.clone());
    }
    let dtype = crate::sets::with_wire(|wire| wire.dtype(key))?;
    type_cell_for(&dtype, finish)
}

pub(super) fn type_cell_for(
    dtype: &crate::semantic_plan::Type,
    finish: &mut impl FnMut(CellFormula) -> Result<CellId>,
) -> Result<CellId> {
    use crate::{semantic_plan::Type, storage::CellInput};

    let mut inputs = Vec::new();
    let literals = match dtype {
        Type::Base(identity) => json!({"base_identity":identity}),
        Type::OpaqueSubset { declaration, parent } => {
            inputs.push(CellInput::Cell(type_cell_for(parent, finish)?));
            json!({"declaration":declaration})
        }
        Type::Set(node) => {
            let syntax = node.as_ref().clone().try_map_refs(|child, _| match child {
                Type::Absent => Ok(None),
                child => {
                    inputs.push(CellInput::Cell(type_cell_for(&child, finish)?));
                    Ok(Some(inputs.len() - 1))
                }
            })?;
            json!(syntax)
        }
        Type::Cube(_) | Type::CubeLevel(_) => json!({"structural":dtype}),
        _ => return Err("missing structural set type".into()),
    };
    finish(CellFormula { operation: "set".into(), inputs, literals })
}


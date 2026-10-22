//! SQL and navigation metadata for canonical set dimensions.
//! Inclusion, intersections and narrowing use the set engine exclusively.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Dimension<T = String> {
    pub(crate) id: usize,
    pub(crate) key: T,
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) base: Option<usize>,
    #[serde(default)]
    pub(crate) properties: Vec<String>,
}
type Nodes = crate::storage::ObjectMap<usize, Dimension>;
fn get(nodes: &Nodes, id: usize) -> Result<Dimension, crate::CoreError> {
    nodes
        .get(&id)?
        .ok_or_else(|| crate::CoreError::Invalid(format!("unknown dimension metadata {id}")))
}
fn chain(nodes: &Nodes, id: usize) -> Result<Vec<usize>, crate::CoreError> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut at = Some(id);
    while let Some(id) = at {
        if !seen.insert(id) {
            return Err("cyclic dimension metadata".into());
        }
        out.push(id);
        at = get(nodes, id)?.base;
    }
    Ok(out)
}
fn related(nodes: &Nodes, a: usize, b: usize) -> Result<bool, crate::CoreError> {
    let a = get(nodes, a)?;
    let b = get(nodes, b)?;
    crate::context::with_sets(|engine| {
        Ok(engine.subtype(&a.key, &b.key)? || engine.subtype(&b.key, &a.key)?)
    })
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    crate::context::with(|context| {
        let cell = &context.types;
        let mut nodes = cell.borrow_mut();
        for node in request["nodes"].as_array().into_iter().flatten() {
            let node: Dimension = serde_json::from_value(node.clone()).map_err(|e| {
                crate::CoreError::Invalid(format!("invalid dimension metadata: {e}"))
            })?;
            nodes.insert(node.id, node)?;
        }
        let id = |name: &str| {
            request[name]
                .as_u64()
                .map(|v| v as usize)
                .ok_or_else(|| crate::CoreError::Invalid(format!("missing dimension {name}")))
        };
        match request["method"].as_str().unwrap_or("") {
            "sync" => Ok(json!(true)),
            "is_a" | "subtype" => {
                let a = get(&nodes, id("left")?)?;
                let b = get(&nodes, id("right")?)?;
                crate::context::with_sets(|engine| Ok(json!(engine.subtype(&a.key, &b.key)?)))
            }
            "cast" => {
                let a = get(&nodes, id("left")?)?;
                let b = get(&nodes, id("right")?)?;
                if a.kind != "null" && a.kind != "any" && b.kind != "any" && a.kind != b.kind {
                    return Err(format!("cannot refine {} to {}", a.name, b.name).into());
                }
                Ok(json!(true))
            }
            "relation_key" => {
                if request["same_project"] != true {
                    return Err(
                        "computed relation metrics must belong to the same TypeQL project".into(),
                    );
                }
                let (a, b) = (id("left")?, id("right")?);
                if !related(&nodes, a, b)? {
                    return Err(format!(
                        "computed relation key {} is incompatible with dimension {}",
                        get(&nodes, b)?.name,
                        get(&nodes, a)?.name
                    )
                    .into());
                }
                Ok(json!(true))
            }
            "property" => {
                let name = request["name"].as_str().unwrap_or("");
                let mut found = None;
                for owner in chain(&nodes, id("left")?)? {
                    if get(&nodes, owner)?.properties.iter().any(|v| v == name) {
                        found = Some(owner);
                        break;
                    }
                }
                Ok(json!(found))
            }
            "property_names" => {
                let mut names = BTreeSet::new();
                for owner in chain(&nodes, id("left")?)? {
                    names.extend(get(&nodes, owner)?.properties.iter().cloned());
                }
                Ok(json!(names))
            }
            method => Err(format!("unknown dimension metadata operation {method}").into()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storage_representation_does_not_create_semantic_inheritance() {
        crate::set_requests::evaluate(&json!({"method":"storage","left":"domain", "nodes":[
            {"key":"domain","tag":"atom","name":"Account","storage":"number"},
            {"key":"numeric","tag":"atom","name":"Number","primitive":"number"}
        ]}))
        .unwrap();
        let result = evaluate(&json!({"method":"is_a","left":101,"right":102,"nodes":[
            {"id":101,"key":"domain","name":"Account","kind":"number"},
            {"id":102,"key":"numeric","name":"Number","kind":"number"}
        ]}))
        .unwrap();
        assert_eq!(result, json!(false));
        assert_eq!(
            evaluate(&json!({"method":"cast","left":101,"right":102})).unwrap(),
            json!(true)
        );
    }
}

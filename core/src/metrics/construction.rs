//! Typed validation shared by the graph executor and the legacy query decoder.
use super::*;
use crate::catalog::MetricShape;
use serde_json::Map;
type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) fn same_source(left: &Value, right: &Value) -> bool {
    source(left) == source(right)
}
pub(crate) fn relation_key(left: &str, right: &str, same_project: bool) -> Result<()> {
    if !same_project {
        return Err("computed relation metrics must belong to the same TypeQL project".into());
    }
    crate::context::with_sets(|sets| {
        if !sets.subtype(left, right)? && !sets.subtype(right, left)? {
            return Err(format!(
                "computed relation key {right} is incompatible with dimension {left}"
            )
            .into());
        }
        Ok(())
    })
}
pub(crate) struct IdentityField {
    pub unique: bool,
    pub key: Value,
}
pub(crate) fn unique_identity(
    name: &str,
    shape: MetricShape,
    fields: &[IdentityField],
) -> Result<usize> {
    if shape != MetricShape::Row {
        return Err(format!("{name} expects a row model").into());
    }
    let mut selected = None;
    let mut key = Value::Null;
    for (index, field) in fields.iter().enumerate() {
        if !field.unique {
            continue;
        }
        if selected.is_some() && key != field.key {
            return Err(format!("{name} model has more than one unique identity field").into());
        }
        if selected.is_none() {
            selected = Some(index + 1);
            key = field.key.clone()
        }
    }
    selected.ok_or_else(|| format!("{name} model needs one unique identity field").into())
}
pub(crate) struct GroupKeyName {
    pub name: String,
    pub index: f64,
}
pub(crate) fn group_keys(
    source: &Value,
    dimensions: &[Value],
    entries: &[GroupKeyName],
    fields: &Map<String, Value>,
    mut names: Map<String, Value>,
) -> Result<Map<String, Value>> {
    if source["tag"] != "group" {
        return Err("keys requires an aggregated result".into());
    }
    let dimension_keys = crate::arena::keys(dimensions)?;
    for entry in entries {
        let name = &entry.name;
        let mut chars = name.chars();
        if !chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err("invalid group key name".into());
        }
        let index = Some(entry.index)
            .filter(|i| i.fract() == 0. && *i >= 1. && *i <= dimensions.len() as f64)
            .ok_or("group key index out of range")? as u64;
        if let Some(position) = name
            .strip_prefix('_')
            .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        {
            if position.parse::<u64>().ok() != Some(index) {
                return Err(format!("reserved positional group key {name}").into());
            }
        }
        if let Some(field) = fields.get(name).filter(|v| !v.is_null()) {
            if crate::arena::keys(std::slice::from_ref(field))?[0]
                != dimension_keys[index as usize - 1]
            {
                return Err(format!("group key conflicts with result field {name}").into());
            }
        }
        if names.get(name).is_some_and(|v| v != &json!(index)) {
            return Err(format!("group key name already bound: {name}").into());
        }
        names.insert(name.clone(), json!(index));
    }
    Ok(names)
}
pub(crate) fn group_dimension(source: &Value, dimensions: &[Value], key: &Value) -> bool {
    source["tag"] == "group"
        && dimensions
            .iter()
            .any(|v| &v["key"] == key || &v["inner_key"] == key)
}
#[derive(PartialEq)]
pub(crate) enum Alignment {
    Source,
    Children,
}
pub(crate) fn align(
    left: &Value,
    right: &Value,
    shape: MetricShape,
    expression_tag: Option<&str>,
    group_dimension: bool,
) -> Result<Alignment> {
    if same_source(left, right) {
        return Ok(Alignment::Source);
    }
    if shape == MetricShape::Scalar {
        if left["tag"] == "unit" || expression_tag == Some("parameter") || group_dimension {
            return Ok(Alignment::Source);
        }
        return Err(format!(
            "result metric source mismatch: {} vs {}",
            source(left),
            source(right)
        )
        .into());
    }
    Ok(Alignment::Children)
}

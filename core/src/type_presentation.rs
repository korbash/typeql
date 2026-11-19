//! Exact type presentation over an explicit inventory of visible aliases.
use crate::{
    semantic_plan::{identity::BuiltinKind, Type},
    sets::TypeWire,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Deserialize)]
pub(crate) struct Alias<T = Type> {
    #[serde(rename = "type")]
    pub(crate) dtype: T,
    pub(crate) name: String,
    #[serde(skip)]
    pub(crate) index: usize,
}
#[derive(Clone, Serialize)]
pub(crate) struct Form {
    #[serde(rename = "type", serialize_with = "wire_type")]
    dtype: Type,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) alias_index: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    named: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parts: Option<Vec<Rc<Form>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    field_names: Option<Vec<String>>,
}
impl Form {
    fn leaf(dtype: &Type, name: String) -> Self {
        Self {
            dtype: dtype.clone(),
            name,
            alias_index: None,
            named: false,
            tag: None,
            parts: None,
            field_names: None,
        }
    }
    fn alias(alias: &Alias) -> Self {
        let mut form = Self::leaf(&alias.dtype, alias.name.clone());
        form.named = true;
        form.alias_index = Some(alias.index);
        form
    }
    fn joined(dtype: &Type, tag: &str, mut parts: Vec<Rc<Form>>) -> Self {
        parts.sort_by(|a, b| a.name.cmp(&b.name));
        let name = parts
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(if tag == "union" { " | " } else { " & " });
        let mut form = Self::leaf(dtype, name);
        form.tag = Some(tag.into());
        form.parts = Some(parts);
        form
    }
}
fn equal(a: &Type, b: &Type) -> Result<bool, crate::CoreError> {
    Ok(a == b || a.subtype(b)? && b.subtype(a)?)
}
fn cover(
    dtype: &Type,
    remaining: Vec<bool>,
    choices: &[(Vec<usize>, Rc<Form>)],
    memo: &mut HashMap<Vec<bool>, Vec<Rc<Form>>>,
) -> Vec<Rc<Form>> {
    if let Some(v) = memo.get(&remaining) {
        return v.clone();
    }
    let Some(first) = remaining.iter().position(|v| *v) else {
        return Vec::new();
    };
    let mut best: Option<(Vec<Rc<Form>>, String)> = None;
    for (indices, form) in choices {
        if !indices.contains(&first) {
            continue;
        }
        let mut next = remaining.clone();
        for i in indices {
            next[*i] = false;
        }
        let mut candidate = vec![form.clone()];
        candidate.extend(cover(dtype, next, choices, memo));
        let name = Form::joined(dtype, "union", candidate.clone()).name;
        if best
            .as_ref()
            .is_none_or(|(v, n)| (candidate.len(), name.len(), &name) < (v.len(), n.len(), n))
        {
            best = Some((candidate, name));
        }
    }
    let result = best.expect("each union part has a presentation").0;
    memo.insert(remaining, result.clone());
    result
}
fn render(
    dtype: &Type,
    aliases: &[Alias],
    boolean: &Type,
    names: &HashMap<Type, String>,
    memo: &mut HashMap<Type, Rc<Form>>,
    declared_names: bool,
) -> Result<Rc<Form>, crate::CoreError> {
    if let Some(form) = memo.get(dtype) {
        return Ok(form.clone());
    }
    let mut form = render_uncached(dtype, aliases, boolean, names, memo, declared_names)?;
    if declared_names && form.alias_index.is_none() {
        if let Some(name) = names.get(dtype) {
            form.name = name.clone();
        }
    }
    let form = Rc::new(form);
    memo.insert(dtype.clone(), form.clone());
    Ok(form)
}
fn render_uncached(
    dtype: &Type,
    aliases: &[Alias],
    boolean: &Type,
    names: &HashMap<Type, String>,
    memo: &mut HashMap<Type, Rc<Form>>,
    declared_names: bool,
) -> Result<Form, crate::CoreError> {
    for alias in aliases {
        if equal(dtype, &alias.dtype)? {
            return Ok(Form::alias(alias));
        }
    }
    let n = dtype.node();
    if equal(dtype, boolean)? {
        return Ok(Form::leaf(dtype, "false | true".into()));
    }
    match n.tag.as_str() {
        "cube-level" => Ok(Form::leaf(dtype, "CubeLevel".into())),
        "refinement" if n.predicate == "cube-roles" => Ok(Form::leaf(dtype, "CubeLevel".into())),
        "cube" => {
            let mut labels = Vec::new();
            for (axis, optional) in n.fields.iter().zip(n.schema.bytes()) {
                let part = render(&axis.dtype, aliases, boolean, names, memo, declared_names)?;
                labels.push(format!(
                    "{}: {}{}",
                    axis.name,
                    part.name,
                    if optional == b'1' { "?" } else { "" }
                ));
            }
            Ok(Form::leaf(dtype, format!("CubeRow({})", labels.join(", "))))
        }
        "union" => {
            let mut choices = Vec::new();
            let mut covered = HashSet::new();
            for (i, part) in n.parts.iter().enumerate() {
                choices.push((
                    vec![i],
                    render(part, aliases, boolean, names, memo, declared_names)?,
                ));
            }
            for alias in aliases {
                let mut indices = Vec::new();
                let mut parts = Type::empty();
                for (i, part) in n.parts.iter().enumerate() {
                    if part.subtype(&alias.dtype)? {
                        indices.push(i);
                        parts = parts.union(part)?;
                    }
                }
                if indices.len() > 1 && !covered.contains(&indices) && equal(&parts, &alias.dtype)?
                {
                    covered.insert(indices.clone());
                    choices.push((indices, Rc::new(Form::alias(alias))));
                }
            }
            Ok(Form::joined(
                dtype,
                "union",
                cover(
                    dtype,
                    vec![true; n.parts.len()],
                    &choices,
                    &mut HashMap::new(),
                ),
            ))
        }
        "intersection" => {
            let parts = n
                .parts
                .iter()
                .map(|p| render(p, aliases, boolean, names, memo, declared_names))
                .collect::<Result<_, _>>()?;
            Ok(Form::joined(dtype, "intersection", parts))
        }
        "product" => {
            let mut form = Form::leaf(dtype, String::new());
            form.tag = Some("product".into());
            if !n.fields.is_empty() {
                let mut parts = Vec::new();
                let mut labels = Vec::new();
                let mut field_names = Vec::new();
                for field in &n.fields {
                    let part = render(&field.dtype, aliases, boolean, names, memo, declared_names)?;
                    labels.push(format!("{}: {}", field.name, part.name));
                    field_names.push(field.name.clone());
                    parts.push(part);
                }
                form.name = format!("{{ {} }}", labels.join(", "));
                form.parts = Some(parts);
                form.field_names = Some(field_names);
            } else {
                let left = render(&n.left, aliases, boolean, names, memo, declared_names)?;
                let right = render(&n.right, aliases, boolean, names, memo, declared_names)?;
                let component = |f: &Form| {
                    if matches!(f.tag.as_deref(), Some("union" | "intersection")) {
                        format!("({})", f.name)
                    } else {
                        f.name.clone()
                    }
                };
                form.name = format!("({} × {})", component(&left), component(&right));
                form.parts = Some(vec![left, right]);
            }
            Ok(form)
        }
        "not" => {
            let part = render(&n.parent, aliases, boolean, names, memo, declared_names)?;
            let mut form = Form::leaf(dtype, format!("~({})", part.name));
            form.tag = Some("not".into());
            form.parts = Some(vec![part]);
            Ok(form)
        }
        _ => Ok(Form::leaf(
            dtype,
            if let Some(name) = names.get(dtype) {
                name.clone()
            } else if !n.name.is_empty() {
                n.name.clone()
            } else if n.tag == "literal" {
                match &n.value {
                    Value::String(s) => json!(s).to_string(),
                    Value::Null => "nil".into(),
                    v => v.to_string(),
                }
            } else {
                default_name(dtype)?
            },
        )),
    }
}

fn wire_type<S: serde::Serializer>(dtype: &Type, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&dtype.wire_key().map_err(serde::ser::Error::custom)?)
}

fn default_name(dtype: &Type) -> Result<String, crate::CoreError> {
    if let Type::OpaqueSubset { declaration, .. } = dtype {
        return Ok(declaration.name.clone());
    }
    let node = dtype.node();
    Ok(match node.tag.as_str() {
        "empty" => "Empty".into(),
        "any" => "Any".into(),
        "refinement" if node.predicate == "integer" => "Integer".into(),
        "refinement" if node.temporal == "instant" && !node.unit.is_empty() => {
            let mut chars = node.unit.chars();
            chars.next().unwrap().to_uppercase().to_string() + chars.as_str()
        }
        "refinement" => match (node.temporal.as_str(), node.step) {
            ("duration", Some(1.)) => "Seconds".into(),
            ("duration", Some(60.)) => "Minutes".into(),
            ("duration", Some(3600.)) => "Hours".into(),
            ("duration", Some(86400.)) => "Days".into(),
            ("duration", Some(604800.)) => "Weeks".into(),
            ("calendar", Some(1.)) => "Months".into(),
            ("calendar", Some(3.)) => "Quarters".into(),
            ("calendar", Some(12.)) => "Years".into(),
            _ => dtype.wire_key()?,
        },
        _ => dtype.wire_key()?,
    })
}

pub(crate) fn owned(dtype: &Type, aliases: &[Alias]) -> Result<Rc<Form>, crate::CoreError> {
    render(
        dtype,
        aliases,
        &Type::builtin(BuiltinKind::Bool),
        &HashMap::new(),
        &mut HashMap::new(),
        false,
    )
}

pub(crate) fn sort_aliases(aliases: &mut [Alias]) {
    aliases.sort_by(|a, b| a.name.len().cmp(&b.name.len()).then(a.name.cmp(&b.name)));
}

fn decode_names(wire: &TypeWire, names: &Value) -> Result<HashMap<Type, String>, crate::CoreError> {
    names
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, name)| name.as_str().map(|name| (key, name)))
        .map(|(key, name)| Ok((wire.dtype(key)?, name.into())))
        .collect()
}

pub(crate) fn source_name(
    wire: &TypeWire,
    dtype: &str,
    boolean: &str,
    names: &Value,
) -> Result<String, crate::CoreError> {
    Ok(render(
        &wire.dtype(dtype)?,
        &[],
        &wire.dtype(boolean)?,
        &decode_names(wire, names)?,
        &mut HashMap::new(),
        true,
    )?
    .name
    .clone())
}

pub(crate) fn evaluate(wire: &TypeWire, request: &Value) -> Result<Value, crate::CoreError> {
    let inputs: Vec<Alias<String>> = serde_json::from_value(request["aliases"].clone())
        .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
    let mut aliases = inputs
        .into_iter()
        .enumerate()
        .map(|(index, alias)| {
            Ok(Alias {
                dtype: wire.dtype(&alias.dtype)?,
                name: alias.name,
                index: index + 1,
            })
        })
        .collect::<Result<Vec<_>, crate::CoreError>>()?;
    sort_aliases(&mut aliases);
    let boolean = wire.dtype(request["bool"].as_str().ok_or("missing Boolean type")?)?;
    let names = decode_names(wire, &request["names"])?;
    let mut memo = HashMap::new();
    let mut form = |key: &str| {
        let dtype = wire.dtype(key)?;
        serde_json::to_value(render(
            &dtype, &aliases, &boolean, &names, &mut memo, false,
        )?)
        .map_err(|e| crate::CoreError::Invalid(e.to_string()))
    };
    if let Some(types) = request["type_keys"].as_array() {
        let mut forms = serde_json::Map::new();
        for key in types {
            let key = key.as_str().ok_or("invalid display type")?;
            forms.insert(key.into(), form(key)?);
        }
        return Ok(Value::Object(forms));
    }
    form(request["left"].as_str().ok_or("missing display type")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_composite_names_preserve_explorer_parts() {
        let a = Type::builtin(BuiltinKind::Number);
        let b = Type::builtin(BuiltinKind::String);
        let union = a.union(&b).unwrap();
        let names = HashMap::from([(union.clone(), "Either".into())]);
        let form = render(
            &union,
            &[],
            &Type::empty(),
            &names,
            &mut HashMap::new(),
            true,
        )
        .unwrap();
        assert_eq!(form.name, "Either");
        assert_eq!(form.tag.as_deref(), Some("union"));
        assert_eq!(form.parts.as_ref().unwrap().len(), 2);
        let form = render(
            &union,
            &[],
            &Type::empty(),
            &names,
            &mut HashMap::new(),
            false,
        )
        .unwrap();
        assert_eq!(form.name, "Number | String");
    }
}

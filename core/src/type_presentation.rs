//! Exact type presentation over an explicit inventory of visible aliases.
use crate::sets::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Deserialize)]
struct Alias {
    #[serde(rename = "type")]
    dtype: String,
    name: String,
    #[serde(skip)]
    index: usize,
}
#[derive(Clone, Serialize)]
struct Form {
    #[serde(rename = "type")]
    dtype: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    alias_index: Option<usize>,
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
    fn leaf(dtype: &str, name: String) -> Self {
        Self {
            dtype: dtype.into(),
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
    fn joined(dtype: &str, tag: &str, mut parts: Vec<Rc<Form>>) -> Self {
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
fn equal(engine: &mut Engine, a: &str, b: &str) -> Result<bool, crate::CoreError> {
    Ok(a == b || engine.subtype(a, b)? && engine.subtype(b, a)?)
}
fn cover(
    dtype: &str,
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
    engine: &mut Engine,
    dtype: &str,
    aliases: &[Alias],
    boolean: &str,
    names: &Value,
    memo: &mut HashMap<String, Rc<Form>>,
    declared_names: bool,
) -> Result<Rc<Form>, crate::CoreError> {
    if let Some(form) = memo.get(dtype) {
        return Ok(form.clone());
    }
    let mut form = render_uncached(engine, dtype, aliases, boolean, names, memo, declared_names)?;
    if declared_names && form.alias_index.is_none() {
        if let Some(name) = names[dtype].as_str() {
            form.name = name.into();
        }
    }
    let form = Rc::new(form);
    memo.insert(dtype.into(), form.clone());
    Ok(form)
}
fn render_uncached(
    engine: &mut Engine,
    dtype: &str,
    aliases: &[Alias],
    boolean: &str,
    names: &Value,
    memo: &mut HashMap<String, Rc<Form>>,
    declared_names: bool,
) -> Result<Form, crate::CoreError> {
    for alias in aliases {
        if equal(engine, dtype, &alias.dtype)? {
            return Ok(Form::alias(alias));
        }
    }
    let n = engine.node(dtype)?;
    if equal(engine, dtype, boolean)? {
        return Ok(Form::leaf(dtype, "false | true".into()));
    }
    match n.tag.as_str() {
        "cube-level" => Ok(Form::leaf(dtype, "CubeLevel".into())),
        "refinement" if n.predicate == "cube-roles" => {
            Ok(Form::leaf(dtype, "CubeLevel".into()))
        }
        "cube" => {
            let mut labels = Vec::new();
            for (axis, optional) in n.fields.iter().zip(n.schema.bytes()) {
                let part = render(engine, &axis.dtype, aliases, boolean, names, memo, declared_names)?;
                labels.push(format!("{}: {}{}", axis.name, part.name, if optional == b'1' { "?" } else { "" }));
            }
            Ok(Form::leaf(dtype, format!("CubeRow({})", labels.join(", "))))
        }
        "union" => {
            let mut choices = Vec::new();
            let mut covered = HashSet::new();
            for (i, part) in n.parts.iter().enumerate() {
                choices.push((
                    vec![i],
                    render(engine, part, aliases, boolean, names, memo, declared_names)?,
                ));
            }
            for alias in aliases {
                let mut indices = Vec::new();
                let mut parts = "0".to_owned();
                for (i, part) in n.parts.iter().enumerate() {
                    if engine.subtype(part, &alias.dtype)? {
                        indices.push(i);
                        parts = engine.combine("union", &parts, part)?;
                    }
                }
                if indices.len() > 1
                    && !covered.contains(&indices)
                    && equal(engine, &parts, &alias.dtype)?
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
                .map(|p| render(engine, p, aliases, boolean, names, memo, declared_names))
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
                    let part = render(
                        engine,
                        &field.dtype,
                        aliases,
                        boolean,
                        names,
                        memo,
                        declared_names,
                    )?;
                    labels.push(format!("{}: {}", field.name, part.name));
                    field_names.push(field.name.clone());
                    parts.push(part);
                }
                form.name = format!("{{ {} }}", labels.join(", "));
                form.parts = Some(parts);
                form.field_names = Some(field_names);
            } else {
                let left = render(
                    engine,
                    &n.left,
                    aliases,
                    boolean,
                    names,
                    memo,
                    declared_names,
                )?;
                let right = render(
                    engine,
                    &n.right,
                    aliases,
                    boolean,
                    names,
                    memo,
                    declared_names,
                )?;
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
            let part = render(
                engine,
                &n.parent,
                aliases,
                boolean,
                names,
                memo,
                declared_names,
            )?;
            let mut form = Form::leaf(dtype, format!("~({})", part.name));
            form.tag = Some("not".into());
            form.parts = Some(vec![part]);
            Ok(form)
        }
        _ => Ok(Form::leaf(
            dtype,
            if let Some(name) = names[dtype].as_str() {
                name.into()
            } else if !n.name.is_empty() {
                n.name.clone()
            } else if n.tag == "literal" {
                match &n.value {
                    Value::String(s) => json!(s).to_string(),
                    Value::Null => "nil".into(),
                    v => v.to_string(),
                }
            } else {
                dtype.into()
            },
        )),
    }
}
pub(crate) fn evaluate(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    engine.with_scratch(|engine| evaluate_inner(engine, request))
}
pub(crate) fn source_name(
    engine: &mut Engine,
    dtype: &str,
    boolean: &str,
    names: &Value,
) -> Result<String, crate::CoreError> {
    engine.with_scratch(|engine| {
        Ok(render(
            engine,
            dtype,
            &[],
            boolean,
            names,
            &mut HashMap::new(),
            true,
        )?
        .name
        .clone())
    })
}
fn evaluate_inner(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let mut aliases: Vec<Alias> = serde_json::from_value(request["aliases"].clone())
        .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
    for (i, a) in aliases.iter_mut().enumerate() {
        a.index = i + 1;
    }
    aliases.sort_by(|a, b| {
        a.name.len().cmp(&b.name.len())
            .then(a.name.cmp(&b.name))
    });
    let mut memo = HashMap::new();
    if let Some(types) = request["type_keys"].as_array() {
        let mut forms = serde_json::Map::new();
        for t in types {
            let t = t.as_str().ok_or("invalid display type")?;
            forms.insert(
                t.into(),
                serde_json::to_value(render(
                    engine,
                    t,
                    &aliases,
                    request["bool"].as_str().ok_or("missing Boolean type")?,
                    &request["names"],
                    &mut memo,
                    false,
                )?)
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?,
            );
        }
        return Ok(Value::Object(forms));
    }
    serde_json::to_value(render(
        engine,
        request["left"].as_str().ok_or("missing display type")?,
        &aliases,
        request["bool"].as_str().ok_or("missing Boolean type")?,
        &request["names"],
        &mut memo,
        false,
    )?)
    .map_err(|e| crate::CoreError::Invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_composite_names_preserve_explorer_parts() {
        let mut engine = Engine::default();
        for (key, tag) in [
            ("0", "empty"),
            ("1", "any"),
            ("a1000", "atom"),
            ("a1001", "atom"),
        ] {
            engine
                .insert(crate::sets::Node::syntax(key.into(), tag))
                .unwrap();
        }
        let union = engine.combine("union", "a1000", "a1001").unwrap();
        let names = json!({(union.clone()):"Either"});
        let form = render(
            &mut engine,
            &union,
            &[],
            "0",
            &names,
            &mut HashMap::new(),
            true,
        )
        .unwrap();
        assert_eq!(form.name, "Either");
        assert_eq!(form.tag.as_deref(), Some("union"));
        assert_eq!(form.parts.as_ref().unwrap().len(), 2);
        let visible = evaluate(
            &mut engine,
            &json!({"left":union,"bool":"0","aliases":[],"names":names}),
        )
        .unwrap();
        assert_eq!(visible["name"], "a1000 | a1001");
    }
}

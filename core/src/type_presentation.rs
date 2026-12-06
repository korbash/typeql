//! Exact type presentation over an explicit inventory of visible aliases.
use crate::semantic_plan::{identity::BuiltinKind, Type};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone)]
pub(crate) struct Alias {
    pub(crate) dtype: Type,
    pub(crate) name: String,
    pub(crate) index: usize,
}
pub(crate) struct Form {
    pub(crate) name: String,
    pub(crate) alias_index: Option<usize>,
    tag: Option<String>,
    parts: Option<Vec<Rc<Form>>>,
}
impl Form {
    fn leaf(name: String) -> Self {
        Self {
            name,
            alias_index: None,
            tag: None,
            parts: None,
        }
    }
    fn alias(alias: &Alias) -> Self {
        let mut form = Self::leaf(alias.name.clone());
        form.alias_index = Some(alias.index);
        form
    }
    fn joined(tag: &str, mut parts: Vec<Rc<Form>>) -> Self {
        parts.sort_by(|a, b| a.name.cmp(&b.name));
        let name = parts
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(if tag == "union" { " | " } else { " & " });
        let mut form = Self::leaf(name);
        form.tag = Some(tag.into());
        form.parts = Some(parts);
        form
    }
}
fn equal(a: &Type, b: &Type) -> Result<bool, crate::CoreError> {
    Ok(a == b || a.subtype(b)? && b.subtype(a)?)
}
fn cover(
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
        candidate.extend(cover(next, choices, memo));
        let name = Form::joined("union", candidate.clone()).name;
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
    if equal(dtype, boolean)? {
        return Ok(Form::leaf("Bool".into()));
    }
    use crate::sets::Node;
    match dtype.expanded_set_node() {
        Some(Node::Union { parts }) => {
            let mut choices = Vec::new();
            let mut covered = HashSet::new();
            for (i, part) in parts.iter().enumerate() {
                choices.push((
                    vec![i],
                    render(part, aliases, boolean, names, memo, declared_names)?,
                ));
            }
            for alias in aliases {
                let mut indices = Vec::new();
                let mut covered_type = Type::empty();
                for (i, part) in parts.iter().enumerate() {
                    if part.subtype(&alias.dtype)? {
                        indices.push(i);
                        covered_type = covered_type.union(part)?;
                    }
                }
                if indices.len() > 1
                    && !covered.contains(&indices)
                    && equal(&covered_type, &alias.dtype)?
                {
                    covered.insert(indices.clone());
                    choices.push((indices, Rc::new(Form::alias(alias))));
                }
            }
            Ok(Form::joined(
                "union",
                cover(vec![true; parts.len()], &choices, &mut HashMap::new()),
            ))
        }
        Some(Node::Intersection { parts }) => {
            let parts = parts
                .iter()
                .map(|p| render(p, aliases, boolean, names, memo, declared_names))
                .collect::<Result<_, _>>()?;
            Ok(Form::joined("intersection", parts))
        }
        Some(Node::Product {
            left,
            right,
            fields,
        }) => {
            let mut form = Form::leaf(String::new());
            form.tag = Some("product".into());
            if dtype.has_position_roles() {
                let parts = fields.iter()
                    .map(|field| render(&field.dtype, aliases, boolean, names, memo, declared_names))
                    .collect::<Result<Vec<_>, _>>()?;
                let names = parts.iter().map(|part| {
                    if matches!(part.tag.as_deref(), Some("union" | "intersection")) {
                        format!("({})", part.name)
                    } else {
                        part.name.clone()
                    }
                }).collect::<Vec<_>>();
                form.name = format!("({})", names.join(" × "));
                form.parts = Some(parts);
            } else if !fields.is_empty() {
                let mut parts = Vec::new();
                let mut labels = Vec::new();
                for field in fields {
                    let part = render(&field.dtype, aliases, boolean, names, memo, declared_names)?;
                    labels.push(format!("{}: {}", field.name, part.name));
                    parts.push(part);
                }
                form.name = format!("{{ {} }}", labels.join(", "));
                form.parts = Some(parts);
            } else {
                let left = render(left, aliases, boolean, names, memo, declared_names)?;
                let right = render(right, aliases, boolean, names, memo, declared_names)?;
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
        Some(Node::Negate { parent }) => {
            let part = render(parent, aliases, boolean, names, memo, declared_names)?;
            let mut form = Form::leaf(format!("~({})", part.name));
            form.tag = Some("not".into());
            form.parts = Some(vec![part]);
            Ok(form)
        }
        _ => Ok(Form::leaf(if let Some(name) = names.get(dtype) {
            name.clone()
        } else if let Some(name) = dtype.base_name() {
            name.into()
        } else if let Some(Node::Literal { primitive, value }) = dtype.expanded_set_node() {
            match value {
                // An instant is shown in its canonical form, not as a string:
                // a midnight UTC instant as its calendar day.
                crate::datum::Datum::String(s)
                    if *primitive.carrier() == Type::builtin(BuiltinKind::Time) =>
                {
                    s.strip_suffix("T00:00:00Z").unwrap_or(s).to_owned()
                }
                crate::datum::Datum::String(s) => json!(s).to_string(),
                crate::datum::Datum::Null => "nil".into(),
                v => v.to_string(),
            }
        } else {
            default_name(dtype)?
        })),
    }
}

fn default_name(dtype: &Type) -> Result<String, crate::CoreError> {
    if let Type::OpaqueSubset { declaration, .. } = dtype {
        return Ok(declaration.name.clone());
    }
    use crate::{
        sets::{Node, Predicate},
        temporal::Kind,
    };
    Ok(match dtype.expanded_set_node() {
        Some(Node::Empty) => "Empty".into(),
        Some(Node::Any) => "Any".into(),
        Some(Node::Refinement {
            predicate: Predicate::Integer,
            ..
        }) => "Integer".into(),
        Some(Node::Refinement { predicate: Predicate::NonZero, .. }) => "NonZeroNumber".into(),
        Some(Node::Refinement { predicate: Predicate::Text(parser), .. }) => {
            format!("String({})", parser.target())
        }
        Some(Node::Refinement {
            predicate:
                Predicate::Temporal {
                    kind: Kind::Instant,
                    unit: Some(unit),
                    ..
                },
            ..
        }) => unit.dimension().into(),
        Some(Node::Refinement {
            predicate: Predicate::Temporal { kind, step, .. },
            ..
        }) => match (kind, step) {
            (Kind::Duration, Some(1.)) => "Seconds".into(),
            (Kind::Duration, Some(60.)) => "Minutes".into(),
            (Kind::Duration, Some(3600.)) => "Hours".into(),
            (Kind::Duration, Some(86400.)) => "Days".into(),
            (Kind::Duration, Some(604800.)) => "Weeks".into(),
            (Kind::Calendar, Some(1.)) => "Months".into(),
            (Kind::Calendar, Some(3.)) => "Quarters".into(),
            (Kind::Calendar, Some(12.)) => "Years".into(),
            _ => crate::explorer::type_ids::encode(dtype)?,
        },
        _ => crate::explorer::type_ids::encode(dtype)?,
    })
}

/// The name of a type as the subject of a diagnostic: its presentation (`Day`,
/// `Code`, `Unit`), or the carrier's name instead of an opaque type id.
pub(crate) fn subject_name(dtype: &Type) -> Result<String, crate::CoreError> {
    let name = owned(dtype, &[])?.name.clone();
    if name != crate::explorer::type_ids::encode(dtype)? {
        return Ok(name);
    }
    Ok(dtype.carrier().base_name().unwrap_or("type").into())
}

/// A diagnostic name in which every declared base and subset carries its
/// namespace, as in `shop.User | Null`.
pub(crate) fn qualified(dtype: &Type) -> Result<String, crate::CoreError> {
    fn collect(dtype: &Type, names: &mut HashMap<Type, String>) {
        use crate::semantic_plan::identity::BaseIdentity;
        use crate::sets::Node;
        match dtype {
            Type::Base(BaseIdentity::Declared(key)) => {
                names.insert(dtype.clone(), format!("{}.{}", key.namespace, key.name));
            }
            Type::OpaqueSubset {
                declaration,
                parent,
                ..
            } => {
                names.insert(
                    dtype.clone(),
                    format!("{}.{}", declaration.namespace, declaration.name),
                );
                collect(parent, names);
            }
            Type::Set(node) => match node.as_ref() {
                Node::Union { parts } | Node::Intersection { parts } => {
                    parts.iter().for_each(|part| collect(part, names))
                }
                Node::Product {
                    left,
                    right,
                    fields,
                } => {
                    if fields.is_empty() {
                        collect(left, names);
                        collect(right, names);
                    } else {
                        fields.iter().for_each(|field| collect(&field.dtype, names));
                    }
                }
                Node::Literal { primitive, .. } => collect(primitive, names),
                Node::Refinement { parent, .. } | Node::Negate { parent } => collect(parent, names),
                Node::Empty | Node::Any => {}
            },
            _ => {}
        }
    }
    let mut names = HashMap::new();
    collect(dtype, &mut names);
    Ok(render(
        dtype,
        &[],
        &Type::builtin(BuiltinKind::Bool),
        &names,
        &mut HashMap::new(),
        true,
    )?
    .name
    .clone())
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

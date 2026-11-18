//! Coverage and domain specificity shared by all metric consumers.
use crate::set_ops::{nonnull, product};
use crate::sets::{Component, Engine, Node};
use crate::semantic_plan::domains::{Domain, DomainView};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Serialize)]
pub(crate) struct Access {
    #[serde(rename = "type")]
    pub(crate) dtype: String,
    pub(crate) projection: Vec<String>,
    pub(crate) complete: bool,
}
pub(crate) fn accessible(
    engine: &mut Engine,
    t: &str,
    null: &str,
) -> Result<Vec<Access>, crate::CoreError> {
    let node = engine.node(t)?;
    let mut result = vec![Access {
        dtype: nonnull(engine, t, null)?,
        projection: Vec::new(),
        complete: true,
    }];
    if node.tag == "product" {
        let fields = if node.fields.is_empty() {
            vec![
                Component {
                    name: "left".into(),
                    dtype: node.left.clone(),
                    path: vec!["left".into()],
                },
                Component {
                    name: "right".into(),
                    dtype: node.right.clone(),
                    path: vec!["right".into()],
                },
            ]
        } else {
            node.fields.clone()
        };
        for field in fields {
            for part in accessible(engine, &field.dtype, null)? {
                let mut projection = vec![field.name.clone()];
                projection.extend(part.projection);
                result.push(Access {
                    dtype: part.dtype,
                    projection,
                    complete: part.complete,
                });
            }
        }
    } else if node.tag == "union" {
        let mut paths: BTreeMap<Vec<String>, (Access, usize)> = BTreeMap::new();
        for branch in &node.parts {
            for part in accessible(engine, branch, null)? {
                if part.projection.is_empty() {
                    continue;
                }
                let entry = paths.entry(part.projection.clone()).or_insert((
                    Access {
                        dtype: "0".into(),
                        projection: part.projection.clone(),
                        complete: true,
                    },
                    0,
                ));
                entry.0.dtype = engine.combine("union", &entry.0.dtype, &part.dtype)?;
                entry.0.complete &= part.complete;
                entry.1 += 1;
            }
        }
        for (_, (mut part, count)) in paths {
            part.complete &= count == node.parts.len();
            result.push(part);
        }
    }
    Ok(result)
}
pub(crate) fn relation(
    engine: &mut Engine,
    a: &str,
    b: &str,
) -> Result<Option<&'static str>, crate::CoreError> {
    Ok(if engine.subtype(a, b)? {
        Some(if engine.subtype(b, a)? {
            "same"
        } else {
            "broader"
        })
    } else if engine.subtype(b, a)? {
        Some("narrower")
    } else if !engine.disjoint(a, b)? {
        Some("overlapping")
    } else {
        None
    })
}

#[derive(Clone, Deserialize)]
struct Declaration {
    id: usize,
    domain: String,
    name: String,
    #[serde(default)]
    result: String,
    #[serde(default)]
    identity: bool,
    #[serde(default)]
    result_local: bool,
    #[serde(default)]
    semantic_id: String,
    eligible: bool,
    #[serde(default)]
    canonical: bool,
    #[serde(default)]
    visibility: Option<Value>,
}
#[derive(Clone, Serialize)]
struct Candidate {
    id: usize,
    path: Vec<String>,
    result_local: bool,
    aliases: Vec<usize>,
}
fn selected_candidates(
    engine: &mut Engine, declarations: &[Declaration], receiver: &DomainView<'_>, wanted: Option<&str>,
    domains: &HashMap<usize, DomainView<'_>>,
) -> Result<(Vec<Candidate>, bool), crate::CoreError> {
    // Alias identity is structural; independent equal-domain declarations compete.
    let mut unique: Vec<&Declaration> = Vec::new();
    let mut aliases: BTreeMap<usize,Vec<usize>> = BTreeMap::new();
    let mut ordered=declarations.iter().filter(|d|d.eligible && wanted.is_none_or(|name|d.name==name)).collect::<Vec<_>>();
    // Only identical aliases prefer the original object; independent declarations
    // receive no namespace or origin priority.
    ordered.sort_by_key(|declaration|!declaration.canonical);
    for declaration in ordered {
        if let Some(first)=unique.iter().find(|first| !declaration.semantic_id.is_empty() && first.semantic_id==declaration.semantic_id) {
            aliases.entry(first.id).or_default().push(declaration.id);
        } else {unique.push(declaration);}
    }
    let mut applicable=Vec::new();
    for declaration in unique {
        let domain = &domains[&declaration.id];
        if !domain.disjoint(engine, receiver)? {
            applicable.push((declaration, domain.covers(engine, receiver)?));
        }
    }
    let full=applicable.iter().any(|(_,full)|*full);
    if full {applicable.retain(|(_,full)|*full);}
    let candidate = |d: &Declaration| Candidate { id: d.id, path: Vec::new(),
        result_local: d.result_local, aliases: aliases.get(&d.id).cloned().unwrap_or_default() };
    let mut best=Vec::new();
    for (declaration,_) in &applicable {
        let mut most_specific=true;
        for (other,_) in &applicable {
            most_specific &= domains[&other.id].covers(engine, &domains[&declaration.id])?;
        }
        if most_specific {best.push(candidate(declaration));}
    }
    // No common minimum is an ambiguity, never an empty/missing name.
    if best.is_empty() {best=applicable.iter().map(|(d,_)|candidate(d)).collect();}
    Ok((best,full))
}
pub(crate) fn resolve_exact(engine: &mut Engine, request: &Value, receiver: &Domain, domains: &[Domain]) -> Result<Value, crate::CoreError> {
    let value = resolve(engine, request, Some((receiver, domains)))?;
    Ok(json!({"nodes":exported(engine,&value,&request["known"])?,"value":value}))
}
fn resolve(engine: &mut Engine, request: &Value, exact: Option<(&Domain, &[Domain])>) -> Result<Value, crate::CoreError> {
    let mut declarations: Vec<Declaration> =
        serde_json::from_value(request["declarations"].clone())
            .map_err(|e| crate::CoreError::Invalid(format!("invalid declaration catalog: {e}")))?;
    for declaration in &mut declarations {
        if let Some(visibility) = &declaration.visibility {
            declaration.eligible &= crate::metrics::visible(visibility);
        }
    }
    let (receiver, domains) = if let Some(exact) = exact {
        let (receiver, domains) = exact;
        (receiver.in_engine(engine)?, domains.iter().map(|domain| domain.in_engine(engine)).collect::<Result<Vec<_>, _>>()?)
    } else {
        let key = nonnull(engine,request["left"].as_str().unwrap_or("0"),request["null"].as_str().unwrap_or(""))?;
        let domains = declarations.iter().map(|declaration| DomainView::from_set(declaration.domain.clone())).collect();
        (DomainView::from_set(key), domains)
    };
    let domains = declarations.iter().map(|d| d.id).zip(domains).collect::<HashMap<_, _>>();
    let by_id: HashMap<_, _> = declarations.iter().map(|d| (d.id, d)).collect();
    if request["method"] != "catalog" && request["method"] != "interface" {
        let (values, full) =
            selected_candidates(engine, &declarations, &receiver, request["name"].as_str(), &domains)?;
        let best = values;
        return Ok(json!({"candidates":best,"full":full}));
    }
    let mut names = std::collections::BTreeSet::new();
    let mut public = std::collections::BTreeSet::new();
    for d in &declarations {
        public.insert(d.name.clone());
        names.insert(d.name.clone());
    }
    let mut entries = BTreeMap::new();
    for name in names {
        let (values, full) = selected_candidates(engine, &declarations, &receiver, Some(&name), &domains)?;
        let best = values.clone();
        let mut entry = json!({"candidates":values,"best":best,"full":full});
        if request["method"] == "interface" && best.len() == 1 && !by_id[&best[0].id].result.is_empty() {
            let declaration = by_id[&best[0].id];
            let field = &request["receiver_fields"][&name];
            let mut result = declaration.result.clone();
            if !declaration.identity {
                if let Some(inferred) = field["returns"].as_str() {
                    if engine.subtype(inferred, &result)? {
                        result = inferred.to_owned();
                    }
                }
            }
            if !full
                || !engine.disjoint(
                    request["left"].as_str().unwrap_or("0"),
                    request["null"].as_str().unwrap_or(""),
                )?
            {
                result =
                    engine.combine("union", &result, request["null"].as_str().unwrap_or(""))?;
            }
            entry["result"] = json!(result);
        }
        entries.insert(name, entry);
    }
    Ok(json!({"names":public,"entries":entries}))
}
fn exported(
    engine: &Engine,
    value: &Value,
    known: &Value,
) -> Result<Vec<std::rc::Rc<Node>>, crate::CoreError> {
    fn node(
        engine: &Engine,
        key: &str,
        seen: &mut HashSet<String>,
        result: &mut Vec<std::rc::Rc<Node>>,
    ) -> Result<(), crate::CoreError> {
        if !engine.nodes.contains_key(key)? || !seen.insert(key.into()) {
            return Ok(());
        }
        let n = engine.node(key)?;
        for child in [&n.parent, &n.left, &n.right, &n.primitive]
            .into_iter()
            .chain(n.parts.iter())
            .chain(n.fields.iter().map(|v| &v.dtype))
        {
            node(engine, child, seen, result)?;
        }
        result.push(n);
        Ok(())
    }
    fn visit(
        engine: &Engine,
        value: &Value,
        seen: &mut HashSet<String>,
        result: &mut Vec<std::rc::Rc<Node>>,
    ) -> Result<(), crate::CoreError> {
        match value {
            Value::String(key) => node(engine, key, seen, result)?,
            Value::Array(values) => {
                for value in values {
                    visit(engine, value, seen, result)?
                }
            }
            Value::Object(values) => {
                for value in values.values() {
                    visit(engine, value, seen, result)?
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut result = Vec::new();
    let mut seen: HashSet<String> = known
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    visit(engine, value, &mut seen, &mut result)?;
    Ok(result)
}
fn without_null(engine: &mut Engine, t: &str, null: &str) -> Result<String, crate::CoreError> {
    let node = engine.node(t)?;
    if node.tag == "union" {
        let mut result = "0".to_owned();
        for child in &node.parts {
            let part = without_null(engine, child, null)?;
            result = engine.combine("union", &result, &part)?;
        }
        Ok(result)
    } else if engine.subtype(t, null)? {
        Ok("0".into())
    } else {
        nonnull(engine, t, null)
    }
}
fn group_branches(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let sources = request["sources"]
        .as_array()
        .ok_or("missing grouping sources")?;
    let mut at = request["source"].as_u64().unwrap_or(0) as usize;
    let mut visited = HashSet::new();
    loop {
        if at == 0 {
            return Ok(Value::Null);
        }
        if !visited.insert(at) {
            return Err("cyclic grouping source".into());
        }
        let source = sources.get(at - 1).ok_or("unknown grouping source")?;
        if source["tag"] == "project" || source["tag"] == "filter" {
            at = source["input"].as_u64().unwrap_or(0) as usize;
            continue;
        }
        if source["tag"] != "group" {
            return Ok(Value::Null);
        }
        break;
    }
    let mut branches: Vec<(Vec<String>, BTreeMap<String, usize>)> =
        vec![(Vec::new(), BTreeMap::new())];
    let mut seen = HashSet::new();
    let mut index = 0;
    for key in sources[at - 1]["dimensions"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let identity = key["id"].as_str().unwrap_or("");
        if !seen.insert(identity) {
            continue;
        }
        index += 1;
        let part = without_null(
            engine,
            key["type"].as_str().unwrap_or("0"),
            request["null"].as_str().unwrap_or(""),
        )?;
        let cube = key["tag"] == "cube";
        let mut next = Vec::new();
        for (keys, flags) in branches {
            let mut included = keys.clone();
            included.push(part.clone());
            let mut included_flags = flags.clone();
            if cube {
                included_flags.insert(format!("__typeql_grouping_{index}"), 0);
            }
            next.push((included, included_flags));
            if cube {
                let mut flags = flags;
                flags.insert(format!("__typeql_grouping_{index}"), 1);
                next.push((keys, flags));
            }
        }
        branches = next;
    }
    let mut result = Vec::new();
    for (keys, flags) in branches {
        let mut dtype = None;
        for part in &keys {
            dtype = Some(if let Some(left) = dtype {
                let left: String = left;
                if left == "0" || part == "0" {
                    "0".into()
                } else {
                    let mut n = Node::syntax(format!("p({left},{part})"), "product");
                    n.left = left;
                    n.right = part.clone();
                    n.base_union =
                        engine.node(&n.left)?.base_union && engine.node(&n.right)?.base_union;
                    engine.insert(n)?
                }
            } else {
                part.clone()
            });
        }
        result.push(json!({"type":dtype.unwrap_or_else(||request["unit"].as_str().unwrap_or("0").into()),"keys":keys,"flags":flags}));
    }
    Ok(json!(result))
}
pub(crate) fn evaluate(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let a = request["left"].as_str().unwrap_or("0");
    let b = request["right"].as_str().unwrap_or("0");
    let null = request["null"].as_str().unwrap_or("");
    let value = match request["method"].as_str().unwrap_or("") {
        "restore" => {
            engine.node(a)?;
            json!({"type":a})
        }
        "union" | "intersection" | "negate" | "carrier" | "product" | "nonnull" => {
            let method = request["method"].as_str().unwrap();
            let key = match method {
                "union" | "intersection" => engine.combine(method, a, b)?,
                "negate" => engine.negate(a)?,
                "carrier" => engine.carrier(a)?,
                "nonnull" => nonnull(engine, a, null)?,
                "product" => product(engine, a, b)?,
                _ => unreachable!(),
            };
            json!({"type":key,"reference":if key==a{"left"}else if request["right"].is_string()&&key==b{"right"}else{"new"}})
        }
        "display_form" => crate::type_presentation::evaluate(engine, request)?,
        "accessible" => json!(accessible(engine, a, null)?),
        "related" => {
            let direct = relation(engine, a, b)?;
            let mut access = Vec::new();
            let mut projected = None;
            for part in accessible(engine, a, null)? {
                if part.projection.is_empty() || engine.disjoint(&part.dtype, b)? {
                    continue;
                }
                let r = if engine.subtype(b, &part.dtype)? {
                    "narrower"
                } else if engine.subtype(&part.dtype, b)? {
                    "broader"
                } else {
                    "overlapping"
                };
                access.push(json!({"projection":part.projection,"complete":part.complete,"type":part.dtype,"relation":r}));
                if projected.is_none()
                    || r == "narrower"
                    || projected == Some("overlapping") && r == "broader"
                {
                    projected = Some(r);
                }
            }
            let result = if direct == Some("same") {
                direct
            } else if projected == Some("narrower") {
                projected
            } else {
                direct.or(projected)
            };
            if direct == Some("same") || direct == Some("broader") {
                access.clear();
            }
            json!({"relation":result,"access":access})
        }
        "candidates" | "resolve" | "catalog" | "interface" => resolve(engine, request, None)?,
        "group_branches" => group_branches(engine, request)?,
        "configure_storage" | "storage" | "scalar_result"
        | "refine_metrics" | "merge_metric" | "finite_values" | "literal" | "fact_equal" | "operation_type" | "binary_type" | "named_path"
        | "component" | "defined_type" | "aligned_type" | "group_key_type"
        | "identity_reference" | "cast_type" | "public_union" | "named_product" => {
            crate::semantics::evaluate(engine, request)?
        }
        "description" | "matrix" | "inspection" | "nearest" | "lattice" | "graph_nodes" => {
            crate::inspection::evaluate(engine, request)?
        }
        method if method.starts_with("temporal_") => crate::temporal::analyze(engine, request)?,
        "contains_literal" | "accepts_literal" => {
            crate::membership::analyze(engine, request)?
        }
        method => return Err(format!("unknown set operation {method}").into()),
    };
    Ok(json!({"nodes":exported(engine,&value,&request["known"])?,"value":value}))
}

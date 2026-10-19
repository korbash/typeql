//! Applicability, product projections, narrowing and declaration precedence.
use crate::sets::{Component, Engine, Node};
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
fn nonnull(engine: &mut Engine, t: &str, null: &str) -> Result<String, String> {
    if engine.disjoint(t, null)? {
        return Ok(t.into());
    }
    if engine.subtype(t, null)? {
        return Ok("0".into());
    }
    let n = engine.node(t)?;
    if n.tag == "union" {
        let mut result = "0".to_owned();
        for part in &n.parts {
            let part = nonnull(engine, &part, null)?;
            result = engine.combine("union", &result, &part)?;
        }
        return Ok(result);
    }
    let not = engine.negate(null)?;
    engine.combine("intersection", t, &not)
}
pub(crate) fn accessible(engine: &mut Engine, t: &str, null: &str) -> Result<Vec<Access>, String> {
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
) -> Result<Option<&'static str>, String> {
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
    namespace: String,
    #[serde(default)]
    export_path: String,
    #[serde(default)]
    result_local: bool,
    #[serde(default)]
    rank: f64,
    #[serde(default)]
    namespace_rank: usize,
    #[serde(default)]
    semantic_id: String,
    eligible: bool,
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
    engine: &mut Engine,
    declarations: &[Declaration],
    parts: &[Access],
    wanted: Option<&str>,
) -> Result<(Vec<Candidate>, bool), String> {
    let qualified = wanted.and_then(|v| v.split_once('.'));
    let export = qualified
        .filter(|(_, member)| member.contains('.'))
        .map(|_| format!("namespaces.{}", wanted.unwrap()));
    let mut full = Vec::new();
    let mut partial = Vec::new();
    for part in parts {
        for declaration in declarations {
            if !declaration.eligible {
                continue;
            }
            if let Some(name) = wanted {
                let matches = if let Some(ref path) = export {
                    &declaration.export_path == path
                } else {
                    declaration.name == qualified.map(|(_, m)| m).unwrap_or(name)
                        && qualified.is_none_or(|(n, _)| n == declaration.namespace)
                };
                if !matches {
                    continue;
                }
            }
            if engine.disjoint(&part.dtype, &declaration.domain)? {
                continue;
            }
            let candidate = Candidate {
                id: declaration.id,
                path: part.projection.clone(),
                result_local: declaration.result_local,
                aliases: Vec::new(),
            };
            if part.complete && engine.subtype(&part.dtype, &declaration.domain)? {
                full.push(candidate);
            } else {
                partial.push(candidate);
            }
        }
    }
    let complete = !full.is_empty();
    Ok((if complete { full } else { partial }, complete))
}
fn winners(
    engine: &mut Engine,
    values: &[Candidate],
    declarations: &HashMap<usize, &Declaration>,
    selected: bool,
) -> Result<Vec<Candidate>, String> {
    let mut best = Vec::new();
    for (index, a) in values.iter().enumerate() {
        let ad = declarations[&a.id];
        let mut dominated = false;
        for (other, b) in values.iter().enumerate() {
            if index == other || a.path != b.path {
                continue;
            }
            let bd = declarations[&b.id];
            if engine.subtype(&bd.domain, &ad.domain)?
                && (!engine.subtype(&ad.domain, &bd.domain)?
                    || b.result_local && !a.result_local
                    || b.result_local == a.result_local && bd.rank > ad.rank)
            {
                dominated = true;
                break;
            }
        }
        if !dominated {
            best.push(a.clone());
        }
    }
    if best.len() > 1 && selected {
        best.sort_by_key(|c| declarations[&c.id].namespace_rank);
        let mut seen: HashMap<(String, Vec<String>), usize> = HashMap::new();
        let mut unique: Vec<Candidate> = Vec::new();
        for candidate in best {
            let key = (
                declarations[&candidate.id].semantic_id.clone(),
                candidate.path.clone(),
            );
            if let Some(&index) = seen.get(&key) {
                unique[index].aliases.push(candidate.id);
            } else {
                seen.insert(key, unique.len());
                unique.push(candidate);
            }
        }
        best = unique;
    }
    Ok(best)
}
fn resolve(engine: &mut Engine, request: &Value) -> Result<Value, String> {
    let mut declarations: Vec<Declaration> =
        serde_json::from_value(request["declarations"].clone())
            .map_err(|e| format!("invalid declaration catalog: {e}"))?;
    for declaration in &mut declarations {
        if let Some(visibility) = &declaration.visibility {
            declaration.eligible &= crate::metrics::visible(visibility);
        }
    }
    let parts = accessible(
        engine,
        request["left"].as_str().unwrap_or("0"),
        request["null"].as_str().unwrap_or(""),
    )?;
    let by_id: HashMap<_, _> = declarations.iter().map(|d| (d.id, d)).collect();
    let selected = request["selected_namespaces"] == true;
    if request["method"] != "catalog" && request["method"] != "interface" {
        let (values, full) =
            selected_candidates(engine, &declarations, &parts, request["name"].as_str())?;
        let best = if request["method"] == "candidates" {
            values
        } else {
            winners(engine, &values, &by_id, selected)?
        };
        return Ok(json!({"candidates":best,"full":full}));
    }
    let mut names = std::collections::BTreeSet::new();
    let mut public = std::collections::BTreeSet::new();
    for d in &declarations {
        public.insert(d.name.clone());
        names.insert(d.name.clone());
        if !d.namespace.is_empty() {
            names.insert(format!("{}.{}", d.namespace, d.name));
        }
        if !d.export_path.is_empty() {
            names.insert(d.export_path.trim_start_matches("namespaces.").to_owned());
        }
    }
    let mut entries = BTreeMap::new();
    for name in names {
        let (values, full) = selected_candidates(engine, &declarations, &parts, Some(&name))?;
        let best = winners(engine, &values, &by_id, selected)?;
        let mut entry = json!({"candidates":values,"best":best,"full":full});
        if request["method"] == "interface" && best.len() == 1 {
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
    if selected {
        let mut conflicts = std::collections::BTreeSet::new();
        public.retain(|name| {
            let entry = &entries[name];
            if entry["best"].as_array().is_some_and(|v| v.len() > 1) {
                for c in entry["candidates"].as_array().into_iter().flatten() {
                    let d = by_id[&(c["id"].as_u64().unwrap() as usize)];
                    if !d.namespace.is_empty() {
                        conflicts.insert(format!("{}.{}", d.namespace, name));
                    }
                }
                false
            } else {
                true
            }
        });
        for name in conflicts {
            let entry = &entries[&name];
            if entry["best"].as_array().is_none_or(|v| v.len() <= 1) {
                public.insert(name);
            } else {
                let mut qualified = false;
                for c in entry["candidates"].as_array().into_iter().flatten() {
                    let d = by_id[&(c["id"].as_u64().unwrap() as usize)];
                    if !d.export_path.is_empty() {
                        public.insert(d.export_path.trim_start_matches("namespaces.").into());
                        qualified = true;
                    }
                }
                if !qualified {
                    public.insert(name);
                }
            }
        }
    }
    Ok(json!({"names":public,"entries":entries}))
}
fn exported(
    engine: &Engine,
    value: &Value,
    known: &Value,
) -> Result<Vec<std::rc::Rc<Node>>, String> {
    fn node(
        engine: &Engine,
        key: &str,
        seen: &mut HashSet<String>,
        result: &mut Vec<std::rc::Rc<Node>>,
    ) -> Result<(), String> {
        if !engine.nodes.contains_key(key) || !seen.insert(key.into()) {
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
    ) -> Result<(), String> {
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
fn without_null(engine: &mut Engine, t: &str, null: &str) -> Result<String, String> {
    let node = engine.node(t)?;
    if node.tag == "union" {
        let mut result = "0".to_owned();
        for child in &node.parts {
            let part = without_null(engine, &child, null)?;
            result = engine.combine("union", &result, &part)?;
        }
        Ok(result)
    } else if engine.subtype(t, null)? {
        Ok("0".into())
    } else {
        nonnull(engine, t, null)
    }
}
fn group_branches(engine: &mut Engine, request: &Value) -> Result<Value, String> {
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
                    engine.insert(n)
                }
            } else {
                part.clone()
            });
        }
        result.push(json!({"type":dtype.unwrap_or_else(||request["unit"].as_str().unwrap_or("0").into()),"keys":keys,"flags":flags}));
    }
    Ok(json!(result))
}
pub(crate) fn evaluate(engine: &mut Engine, request: &Value) -> Result<Value, String> {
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
                "product" => {
                    if a == "0" || b == "0" {
                        "0".into()
                    } else {
                        let mut n = Node::syntax(format!("p({a},{b})"), "product");
                        n.left = a.into();
                        n.right = b.into();
                        n.base_union = engine.node(a)?.base_union && engine.node(b)?.base_union;
                        engine.insert(n)
                    }
                }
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
        "candidates" | "resolve" | "catalog" | "interface" => resolve(engine, request)?,
        "group_branches" => group_branches(engine, request)?,
        "configure_storage" | "sum_fields" | "row_union_schema" | "storage" | "scalar_result"
        | "refine_metrics" | "merge_metric" | "finite_values" | "literal" | "application"
        | "application_result" | "fact_equal" | "operation_type" | "binary_type" | "named_path"
        | "component" | "catalog_validate" | "defined_type" | "aligned_type" | "group_key_type"
        | "identity_reference" | "cast_type" | "public_union" | "named_product" => {
            crate::semantics::evaluate(engine, request)?
        }
        "description" | "matrix" | "inspection" | "nearest" | "lattice" | "graph_nodes" => {
            crate::inspection::evaluate(engine, request)?
        }
        method if method.starts_with("temporal_") => crate::temporal::analyze(engine, request)?,
        "contains_literal" | "accepts_literal" | "membership" => {
            crate::membership::analyze(engine, request)?
        }
        method => return Err(format!("unknown set operation {method}")),
    };
    Ok(json!({"nodes":exported(engine,&value,&request["known"])?,"value":value}))
}

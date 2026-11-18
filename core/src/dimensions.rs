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

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Declaration {
    pub(crate) id: usize,
    pub(crate) domain: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) namespace: Option<String>,
    #[serde(default)]
    pub(crate) result: String,
    #[serde(default)]
    pub(crate) identity: bool,
    #[serde(default)]
    pub(crate) result_local: bool,
    #[serde(default)]
    pub(crate) semantic_id: String,
    pub(crate) eligible: bool,
    #[serde(default)]
    pub(crate) canonical: bool,
    #[serde(default)]
    pub(crate) visibility: Option<Value>,
}
#[derive(Clone, Serialize)]
pub(crate) struct Candidate {
    pub(crate) id: usize,
    pub(crate) path: Vec<String>,
    pub(crate) result_local: bool,
    pub(crate) aliases: Vec<usize>,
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
#[derive(Clone, Copy)]
pub(crate) enum RankMode {
    Resolve,
    Catalog,
    Interface,
}

impl RankMode {
    pub(crate) fn from_method(method: &str) -> Self {
        match method {
            "catalog" => Self::Catalog,
            "interface" => Self::Interface,
            _ => Self::Resolve,
        }
    }
}

pub(crate) struct RankRequest<'a> {
    pub(crate) mode: RankMode,
    pub(crate) receiver_type: &'a str,
    pub(crate) null: &'a str,
    pub(crate) name: Option<&'a str>,
}

#[derive(Serialize)]
pub(crate) struct RankedEntry {
    candidates: Vec<Candidate>,
    pub(crate) best: Vec<Candidate>,
    pub(crate) full: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) result: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Ranking {
    Lookup { candidates: Vec<Candidate>, full: bool },
    Entries { names: Vec<String>, entries: BTreeMap<String, RankedEntry> },
}

impl Ranking {
    pub(crate) fn entries(&self) -> Option<&BTreeMap<String, RankedEntry>> {
        match self { Self::Entries { entries, .. } => Some(entries), _ => None }
    }
}

#[derive(Serialize)]
pub(crate) struct RankResult {
    nodes: Vec<std::rc::Rc<Node>>,
    pub(crate) value: Ranking,
}

impl RankResult {
    pub(crate) fn empty() -> Self {
        Self { nodes: Vec::new(), value: Ranking::Lookup { candidates: Vec::new(), full: false } }
    }
}

pub(crate) fn resolve_exact(
    engine: &mut Engine,
    request: RankRequest<'_>,
    declarations: &[Declaration],
    receiver: &Domain,
    domains: &[Domain],
) -> Result<RankResult, crate::CoreError> {
    let receiver = receiver.in_engine(engine)?;
    let domains = domains.iter().map(|domain| domain.in_engine(engine)).collect::<Result<Vec<_>, _>>()?;
    let value = rank(engine, request, declarations, &receiver, domains, &BTreeMap::new())?;
    // Only result types can add set nodes during ranking.
    let mut nodes = Vec::new();
    let mut seen = HashSet::new();
    let keys = value.entries().into_iter().flat_map(|entries| entries.values()).filter_map(|entry| entry.result.as_deref());
    for key in keys { export_node(engine, key, &mut seen, &mut nodes)?; }
    Ok(RankResult { nodes, value })
}

fn resolve_wire(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let mut declarations: Vec<Declaration> = serde_json::from_value(request["declarations"].clone())
        .map_err(|error| crate::CoreError::Invalid(format!("invalid declaration catalog: {error}")))?;
    for declaration in &mut declarations {
        if let Some(visibility) = declaration.visibility.take() {
            declaration.eligible &= crate::metrics::visible(&visibility);
        }
    }
    let request_type = request["left"].as_str().unwrap_or("0");
    let null = request["null"].as_str().unwrap_or("");
    let receiver = DomainView::from_set(nonnull(engine, request_type, null)?);
    let domains = declarations.iter().map(|declaration| DomainView::from_set(declaration.domain.clone())).collect();
    let fields = request["receiver_fields"].as_object().into_iter().flatten()
        .filter_map(|(name, field)| field["returns"].as_str().map(|dtype| (name.clone(), dtype.to_owned()))).collect();
    let result = rank(engine, RankRequest {
        mode: RankMode::from_method(request["method"].as_str().unwrap_or("resolve")),
        receiver_type: request_type, null, name: request["name"].as_str(),
    }, &declarations, &receiver, domains, &fields)?;
    Ok(json!(result))
}

fn rank(
    engine: &mut Engine,
    request: RankRequest<'_>,
    declarations: &[Declaration],
    receiver: &DomainView<'_>,
    domains: Vec<DomainView<'_>>,
    fields: &BTreeMap<String, String>,
) -> Result<Ranking, crate::CoreError> {
    let domains = declarations.iter().map(|declaration| declaration.id).zip(domains).collect::<HashMap<_, _>>();
    if matches!(request.mode, RankMode::Resolve) {
        let (candidates, full) = selected_candidates(engine, declarations, receiver, request.name, &domains)?;
        return Ok(Ranking::Lookup { candidates, full });
    }
    let by_id: HashMap<_, _> = declarations.iter().map(|declaration| (declaration.id, declaration)).collect();
    let names = declarations.iter().map(|declaration| declaration.name.clone()).collect::<std::collections::BTreeSet<_>>();
    let mut entries = BTreeMap::new();
    for name in &names {
        let (best, full) = selected_candidates(engine, declarations, receiver, Some(name), &domains)?;
        let mut entry = RankedEntry { candidates: best.clone(), best, full, result: None };
        if matches!(request.mode, RankMode::Interface) && entry.best.len() == 1 {
            let declaration = by_id[&entry.best[0].id];
            if !declaration.result.is_empty() {
                let mut result = declaration.result.clone();
                if !declaration.identity {
                    if let Some(inferred) = fields.get(name) {
                        if engine.subtype(inferred, &result)? { result = inferred.clone(); }
                    }
                }
                if !full || !engine.disjoint(request.receiver_type, request.null)? {
                    result = engine.combine("union", &result, request.null)?;
                }
                entry.result = Some(result);
            }
        }
        entries.insert(name.clone(), entry);
    }
    Ok(Ranking::Entries { names: names.into_iter().collect(), entries })
}

fn export_node(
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
        export_node(engine, child, seen, result)?;
    }
    result.push(n);
    Ok(())
}

fn exported(
    engine: &Engine,
    value: &Value,
    known: &Value,
) -> Result<Vec<std::rc::Rc<Node>>, crate::CoreError> {
    fn visit(
        engine: &Engine,
        value: &Value,
        seen: &mut HashSet<String>,
        result: &mut Vec<std::rc::Rc<Node>>,
    ) -> Result<(), crate::CoreError> {
        match value {
            Value::String(key) => export_node(engine, key, seen, result)?,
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
    let mut keys = Vec::new();
    let mut seen = HashSet::new();
    for key in sources[at - 1]["dimensions"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let identity = key["id"].as_str().unwrap_or("");
        if !seen.insert(identity) {
            continue;
        }
        keys.push(without_null(
            engine,
            key["type"].as_str().unwrap_or("0"),
            request["null"].as_str().unwrap_or(""),
        )?);
    }
    let mut keys_iter = keys.iter();
    let mut dtype = keys_iter.next().cloned().unwrap_or_else(|| request["unit"].as_str().unwrap_or("0").into());
    for axis in keys_iter {
        dtype = crate::set_ops::product(engine, &dtype, axis)?;
    }
    Ok(json!([{"type":dtype,"keys":keys,"flags":{}}]))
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
        "candidates" | "resolve" | "catalog" | "interface" => resolve_wire(engine, request)?,
        "group_branches" => group_branches(engine, request)?,
        "configure_storage" | "storage" | "scalar_result"
        | "refine_metrics" | "merge_metric" | "finite_values" | "literal" | "fact_equal" | "operation_type" | "binary_type" | "named_path"
        | "component" | "defined_type" | "aligned_type"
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

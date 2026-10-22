//! Global applicability and inspection are computed from declaration identities.
//! Visibility never changes the global matrix; local resolution receives only
//! the declarations exposed by the adapter at the actual Lua call site.
use crate::{dimensions::accessible, sets::Engine};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(crate) fn evaluate(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    engine.with_scratch(|engine| evaluate_inner(engine, request))
}
fn evaluate_inner(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let dtype = request["left"].as_str().unwrap_or("0");
    let null = request["null"].as_str().unwrap_or("");
    let method = request["method"].as_str().unwrap_or("");
    if method == "description" {
        return description(engine, request);
    }
    if method == "graph_nodes" {
        return graph_nodes(engine, request);
    }
    if method == "lattice" {
        let nodes = request["dimensions"]
            .as_array()
            .ok_or("missing dimensions")?;
        // Outgoing/incoming bitsets make the intermediate-node test wordwise.
        // Each relation is evaluated once; reverse inclusion shares the result.
        let words = nodes.len().div_ceil(64);
        let mut outgoing = vec![vec![0u64; words]; nodes.len()];
        let mut incoming = vec![vec![0u64; words]; nodes.len()];
        for a in 0..nodes.len() {
            for b in a + 1..nodes.len() {
                let (left, right) = (key(&nodes[a])?, key(&nodes[b])?);
                let ab = engine.subtype(left, right)?;
                let ba = engine.subtype(right, left)?;
                let edge = if ab && !ba {
                    Some((a, b))
                } else if ba && !ab {
                    Some((b, a))
                } else {
                    None
                };
                if let Some((from, to)) = edge {
                    outgoing[from][to / 64] |= 1 << (to % 64);
                    incoming[to][from / 64] |= 1 << (from % 64);
                }
            }
        }
        let mut edges = Vec::new();
        for a in 0..nodes.len() {
            for b in 0..nodes.len() {
                if outgoing[a][b / 64] & (1 << (b % 64)) != 0
                    && !outgoing[a]
                        .iter()
                        .zip(&incoming[b])
                        .any(|(out, input)| out & input != 0)
                {
                    edges.push(json!({"source":nodes[a]["id"],"target":nodes[b]["id"]}));
                }
            }
        }
        return Ok(json!(edges));
    }
    if method == "nearest" {
        let nodes = request["dimensions"]
            .as_array()
            .ok_or("missing dimensions")?;
        let mut answer = Vec::new();
        for target in request["targets"].as_array().into_iter().flatten() {
            let t = key(target)?;
            let broader = target["relation"] == "broader";
            let mut anchors = vec![dtype.to_owned()];
            for part in accessible(engine, dtype, null)? {
                if part.projection.is_empty() || engine.disjoint(&part.dtype, t)? {
                    continue;
                }
                let relation = if engine.subtype(t, &part.dtype)? {
                    "narrower"
                } else if engine.subtype(&part.dtype, t)? {
                    "broader"
                } else {
                    "overlapping"
                };
                if target["relation"] == relation {
                    anchors.push(part.dtype);
                }
            }
            let mut nearest = false;
            for anchor in anchors {
                let contains = if broader {
                    engine.subtype(&anchor, t)?
                } else {
                    engine.subtype(t, &anchor)?
                };
                if !contains {
                    continue;
                }
                let mut intermediate = false;
                for other in nodes {
                    let other = key(other)?;
                    if equal(engine, &anchor, other)? || equal(engine, t, other)? {
                        continue;
                    }
                    if if broader {
                        engine.subtype(&anchor, other)? && engine.subtype(other, t)?
                    } else {
                        engine.subtype(t, other)? && engine.subtype(other, &anchor)?
                    } {
                        intermediate = true;
                        break;
                    }
                }
                if !intermediate {
                    nearest = true;
                    break;
                }
            }
            answer.push(json!({"id":target["id"],"nearest":nearest}));
        }
        return Ok(json!(answer));
    }
    let parts = accessible(engine, dtype, null)?;
    let receiver_nullable = !engine.disjoint(dtype, null)?;
    let selected: HashMap<_, _> = request["selected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["name"].as_str().map(|name| (name, v)))
        .collect();
    let mut formulas = HashMap::new();
    for entry in request["selected"].as_array().into_iter().flatten() {
        if entry["error"].as_bool().unwrap_or(false) {
            continue;
        }
        if let Some(id) = entry["semantic_id"].as_str() {
            let path = strings(&entry["projection"]);
            formulas.insert((id.to_owned(), path.clone()), entry);
            if !path.is_empty() {
                formulas.insert((format!("{id}|projection={}", path.join(".")), path), entry);
            }
        }
    }
    let mut answer = Vec::new();
    for declaration in request["declarations"].as_array().into_iter().flatten() {
        if declaration["eligible"] == false
            || declaration
                .get("visibility")
                .is_some_and(|v| !crate::metrics::visible(v))
        {
            continue;
        }
        let domain = declaration["domain"]
            .as_str()
            .ok_or("missing declaration domain")?;
        let result = declaration["result"]
            .as_str()
            .ok_or("missing declaration result")?;
        let mut rows = Vec::new();
        let mut codomain = "0".to_owned();
        for part in &parts {
            if engine.disjoint(&part.dtype, domain)? {
                continue;
            }
            let full = part.complete && engine.subtype(&part.dtype, domain)?;
            let relation = if !full {
                "partial"
            } else if part.projection.is_empty() && equal(engine, &part.dtype, domain)? {
                "direct"
            } else {
                "inherited"
            };
            let result = if full && !receiver_nullable {
                result.to_owned()
            } else {
                engine.combine("union", result, null)?
            };
            codomain = engine.combine("union", &codomain, &result)?;
            let base = declaration["semantic_id"].as_str().unwrap_or("");
            let semantic_id = if part.projection.is_empty() {
                base.to_owned()
            } else {
                format!("{base}|projection={}", part.projection.join("."))
            };
            let formula = formulas.get(&(semantic_id.clone(), part.projection.clone()));
            let chosen = formula.copied().or_else(|| {
                declaration["name"]
                    .as_str()
                    .and_then(|n| selected.get(n).copied())
            });
            let status = if declaration["visible"] == false {
                "available"
            } else if chosen.is_some_and(|v| v["error"] == true) {
                "ambiguous"
            } else if formula.is_some() {
                "selected"
            } else {
                "shadowed"
            };
            rows.push(json!({"id":declaration["id"],"name":declaration["name"],"path":part.projection,"domain":domain,"result":result,"full":full,"relation":relation,"semantic_id":semantic_id,"status":status,"selected_name":chosen.map(|v|v["name"].clone()),"full_shadow":!full&&chosen.is_some_and(|v|v["applicability"]=="full"),"rank":declaration["rank"],"export_path":declaration["export_path"]}));
        }
        if method == "matrix" {
            answer.push(json!({"id":declaration["id"],"name":declaration["name"],"result":if rows.is_empty(){null}else{&codomain},"applicable":!rows.is_empty(),"projections":rows}));
        } else {
            answer.extend(rows);
        }
    }
    if method == "inspection" {
        answer.sort_by(|a, b| {
            let order = |v: &Value| match v["relation"].as_str() {
                Some("direct") => 0,
                Some("inherited") => 1,
                _ => 2,
            };
            order(a)
                .cmp(&order(b))
                .then_with(|| {
                    b["rank"]
                        .as_f64()
                        .unwrap_or(0.)
                        .total_cmp(&a["rank"].as_f64().unwrap_or(0.))
                })
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
                .then_with(|| {
                    format!(
                        "{}{}",
                        a["export_path"].as_str().unwrap_or(""),
                        strings(&a["path"]).join(".")
                    )
                    .cmp(&format!(
                        "{}{}",
                        b["export_path"].as_str().unwrap_or(""),
                        strings(&b["path"]).join(".")
                    ))
                })
        });
    }
    Ok(json!(answer))
}
fn key(value: &Value) -> Result<&str, crate::CoreError> {
    value["type"]
        .as_str()
        .ok_or_else(|| "missing dimension type".into())
}
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn equal(engine: &mut Engine, a: &str, b: &str) -> Result<bool, crate::CoreError> {
    Ok(engine.subtype(a, b)? && engine.subtype(b, a)?)
}

// Canonicalize equal aliases and close set structure before drawing graph cards.
fn graph_nodes(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let roots = request["roots"].as_array().ok_or("missing graph roots")?;
    let paths = &request["paths"];
    let mut nodes = Vec::<Value>::new();
    let mut mapping = serde_json::Map::new();
    // Probe only this graph's closure. An engine may contain several projects
    // or prior editor requests; unrelated nominal types must not grow the index.
    let mut atoms = Vec::new();
    let mut pending: Vec<_> = roots
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let mut visited = std::collections::HashSet::new();
    while let Some(key) = pending.pop() {
        if !visited.insert(key.clone()) {
            continue;
        }
        let node = engine.node(&key)?;
        if node.tag == "atom" {
            atoms.push(key);
        }
        if engine.nodes.contains_key(&node.primitive)? {
            pending.push(node.primitive.clone());
        }
        pending.extend(
            [node.parent.clone(), node.left.clone(), node.right.clone()]
                .into_iter()
                .filter(|s| !s.is_empty()),
        );
        pending.extend(node.parts.clone());
        pending.extend(node.fields.clone().into_iter().map(|f| f.dtype));
    }
    atoms.sort();
    let mut buckets: HashMap<Option<String>, Vec<usize>> = HashMap::new();
    fn add(
        engine: &mut Engine,
        original: &str,
        paths: &Value,
        nodes: &mut Vec<Value>,
        mapping: &mut serde_json::Map<String, Value>,
        atoms: &[String],
        buckets: &mut HashMap<Option<String>, Vec<usize>>,
    ) -> Result<(), crate::CoreError> {
        if mapping.contains_key(original) {
            return Ok(());
        }
        let mut t = original.to_owned();
        while !paths[&t].is_string() && engine.node(&t)?.tag == "union" {
            let mut equivalent = None;
            for part in engine.node(&t)?.parts.clone() {
                if equal(engine, &t, &part)? {
                    equivalent = Some(part);
                    break;
                }
            }
            if let Some(part) = equivalent {
                t = part;
            } else {
                break;
            }
        }
        if let Some(id) = mapping.get(&t).cloned() {
            mapping.insert(original.into(), id);
            return Ok(());
        }
        let mut discriminator = None;
        for atom in atoms {
            if !engine.disjoint(&t, atom)? {
                discriminator = Some(atom.clone());
                break;
            }
        }
        for index in buckets.get(&discriminator).into_iter().flatten() {
            let node = &nodes[*index];
            if equal(engine, &t, node["type"].as_str().unwrap())? {
                mapping.insert(original.into(), node["id"].clone());
                mapping.insert(t, node["id"].clone());
                return Ok(());
            }
        }
        let id = paths[&t]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("type:{}", nodes.len() + 1));
        mapping.insert(original.into(), json!(id));
        mapping.insert(t.clone(), json!(id));
        buckets.entry(discriminator).or_default().push(nodes.len());
        nodes.push(json!({"id":id,"type":t,"path":paths[&t]}));
        Ok(())
    }
    for root in roots {
        add(
            engine,
            root.as_str().ok_or("invalid graph root")?,
            paths,
            &mut nodes,
            &mut mapping,
            &atoms,
            &mut buckets,
        )?;
    }
    let mut index = 0;
    while index < nodes.len() {
        let n = engine.node(nodes[index]["type"].as_str().unwrap())?;
        let parts = match n.tag.as_str() {
            "union" | "intersection" => n.parts.clone(),
            "product" => {
                if n.fields.is_empty() {
                    vec![n.left.clone(), n.right.clone()]
                } else {
                    n.fields.clone().into_iter().map(|f| f.dtype).collect()
                }
            }
            "refinement" | "not" => vec![n.parent.clone()],
            "literal" => vec![n.primitive.clone()],
            _ => Vec::new(),
        };
        for part in parts {
            add(
                engine,
                &part,
                paths,
                &mut nodes,
                &mut mapping,
                &atoms,
                &mut buckets,
            )?;
        }
        index += 1;
    }
    Ok(json!({"nodes":nodes,"mapping":mapping}))
}

// One semantic pass over an inspection: aliases, nullability, formulas and all
// candidate relationships. Lua supplies handles and lexical/source metadata.
fn description(engine: &mut Engine, request: &Value) -> Result<Value, crate::CoreError> {
    let root = request["left"].as_str().ok_or("missing description root")?;
    let null = request["null"].as_str().ok_or("missing null type")?;
    let parts = accessible(engine, root, null)?;
    let mut related = Vec::new();
    for item in request["dimensions"].as_array().into_iter().flatten() {
        let target = key(item)?;
        let direct = crate::dimensions::relation(engine, root, target)?;
        let mut access = Vec::new();
        let mut projected = None;
        for part in &parts {
            if part.projection.is_empty() || engine.disjoint(&part.dtype, target)? {
                continue;
            }
            let r = if engine.subtype(target, &part.dtype)? {
                "narrower"
            } else if engine.subtype(&part.dtype, target)? {
                "broader"
            } else {
                "overlapping"
            };
            access.push(json!({"projection":part.projection,"applicability":if part.complete && engine.subtype(&part.dtype,target)? {"full"} else {"partial"}}));
            if projected.is_none()
                || r == "narrower"
                || projected == Some("overlapping") && r == "broader"
            {
                projected = Some(r);
            }
        }
        let relation = if direct == Some("same") {
            direct
        } else if projected == Some("narrower") {
            projected
        } else {
            direct.or(projected)
        };
        if matches!(direct, Some("same" | "broader")) {
            access.clear();
        }
        if let Some(relation) = relation {
            related.push(json!({"id":item["id"],"relation":relation,"access":access}));
        }
    }
    let mut presentation = request.clone();
    let mut form_keys = request["type_keys"].as_array().cloned().unwrap_or_default();
    for row in &related {
        if let Some(item) = request["dimensions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["id"] == row["id"])
        {
            if !form_keys.contains(&item["type"]) {
                form_keys.push(item["type"].clone());
            }
        }
    }
    presentation["type_keys"] = json!(form_keys);
    let forms = crate::type_presentation::evaluate(engine, &presentation)?;
    let mut nullable = serde_json::Map::new();
    for target in request["type_keys"].as_array().into_iter().flatten() {
        let t = target.as_str().ok_or("invalid description type")?;
        nullable.insert(t.into(), json!(!engine.disjoint(t, null)?));
    }
    let mut formulas = serde_json::Map::new();
    for expression in request["expressions"].as_array().into_iter().flatten() {
        let id = expression
            .as_u64()
            .ok_or("invalid description expression")?;
        if let Ok(formula) = crate::presentation::evaluate(
            &json!({"method":"formula","expression":id,"labels":request["labels"]}),
        ) {
            formulas.insert(id.to_string(), formula);
        }
    }
    Ok(json!({"related":related,"forms":forms,"nullable":nullable,"formulas":formulas}))
}

#[cfg(test)]
mod warmup_tests {
    use super::*;
    #[test]
    fn graph_index_ignores_unrelated_projects_and_storage_primitive_names() {
        let mut engine = Engine::default();
        let mut atom = crate::sets::Node::syntax("a".into(), "atom");
        atom.primitive = "number".into();
        engine.insert(atom).unwrap();
        let request = json!({"roots":["a"],"paths":{"a":"base.A"}});
        let expected = graph_nodes(&mut engine, &request).unwrap();
        for i in 0..100 {
            engine
                .insert(crate::sets::Node::syntax(format!("other{i}"), "atom"))
                .unwrap();
        }
        assert_eq!(graph_nodes(&mut engine, &request).unwrap(), expected);
        assert_eq!(expected["nodes"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn bitset_lattice_crosses_word_boundaries_and_retains_only_immediate_edges() {
        let mut engine = Engine::default();
        let mut dimensions = Vec::new();
        let mut previous = "0".to_owned();
        engine
            .insert(crate::sets::Node::syntax(previous.clone(), "empty"))
            .unwrap();
        for i in 0..70 {
            let atom = engine
                .insert(crate::sets::Node::syntax(format!("a{i}"), "atom"))
                .unwrap();
            previous = engine.combine("union", &previous, &atom).unwrap();
            dimensions.push(json!({"id":i,"type":previous}));
        }
        let edges = evaluate(
            &mut engine,
            &json!({"method":"lattice","dimensions":dimensions}),
        )
        .unwrap();
        assert_eq!(edges.as_array().unwrap().len(), 69);
        for (i, edge) in edges.as_array().unwrap().iter().enumerate() {
            assert_eq!(edge, &json!({"source":i,"target":i+1}));
        }
    }
}

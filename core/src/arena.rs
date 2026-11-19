//! Persistent formula storage. Lua keeps opaque IDs and runtime declaration
//! references; closed graphs are materialized and transformed here.
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

use crate::formula::{CHILDREN, LISTS, SOURCES};
pub(crate) struct Arena {
    store: std::rc::Rc<crate::storage::Store>,
    nodes: crate::storage::ObjectMap<usize, crate::formula::Expression>,
    keys: HashMap<usize, String>,
}
fn id(v: &Value) -> Result<usize, crate::CoreError> {
    v.as_u64()
        .map(|v| v as usize)
        .ok_or(crate::CoreError::Invalid("invalid formula handle".into()))
}

fn source_refs(
    source: &mut Value,
    f: &mut impl FnMut(usize) -> Result<usize, crate::CoreError>,
) -> Result<(), crate::CoreError> {
    if let Some(values) = source.get_mut("dimensions").and_then(Value::as_array_mut) {
        for v in values {
            *v = json!(f(id(v)?)?);
        }
    }
    if let Some(n) = source["dimension_filter"].as_u64() {
        source["dimension_filter"] = json!(f(n as usize)?);
    }
    if !source["input"].is_null() {
        source_refs(&mut source["input"], f)?;
    }
    for key in ["alternatives", "branches"] {
        if let Some(alternatives) = source.get_mut(key).and_then(Value::as_array_mut) {
            for source in alternatives {
                source_refs(source, f)?;
            }
        }
    }
    Ok(())
}
fn source_handles(source: &Value, plans: &mut BTreeSet<u64>, runtime: &mut BTreeSet<u64>) {
    if let Some(id) = source["_runtime"].as_u64() {
        runtime.insert(id);
    }
    if source["tag"] == "plan" {
        if let Some(id) = source["id"].as_u64() {
            plans.insert(id);
        }
    }
    if !source["input"].is_null() {
        source_handles(&source["input"], plans, runtime);
    }
    for key in ["alternatives", "branches"] {
        for source in source[key].as_array().into_iter().flatten() {
            source_handles(source, plans, runtime);
        }
    }
}
fn persistent(
    node: &crate::formula::Expression,
    catalog: &crate::catalog::Catalog,
) -> Result<crate::formula::Expression, crate::CoreError> {
    persisted(node, catalog, true)
}
fn persisted(
    node: &crate::formula::Expression,
    catalog: &crate::catalog::Catalog,
    strict: bool,
) -> Result<crate::formula::Expression, crate::CoreError> {
    use crate::formula::{Expression as E, FormulaSource as S};
    let mut node = node.clone();
    let close = |source: &mut S| -> Result<(), crate::CoreError> {
        let id = match source {
            S::Runtime { _runtime } => match catalog.sources.runtime_id(*_runtime) {
                Ok(id) => id,
                Err(error) if strict => return Err(error),
                Err(_) => return Ok(()),
            },
            S::Data(data) => catalog.sources.snapshot(data)?,
            S::Stored { .. } => return Ok(()),
        };
        *source = S::Stored { source_id: id };
        Ok(())
    };
    match &mut node {
        E::InQuery {
            candidate_source, ..
        } => close(candidate_source)?,
        E::MetricRelation { value_source, .. } => close(value_source)?,
        E::Aggregate {
            metric_source: Some(source),
            ..
        }
        | E::Top {
            input_source: Some(source),
            ..
        } => close(source)?,
        _ => (),
    }
    let meta = node.meta_mut();
    if let Some(S::Runtime { _runtime }) = &meta.source_type {
        if let Some(plan) = catalog.runtime_targets.get(_runtime) {
            meta.target_plan = Some(*plan as usize);
        }
        // Source occurrence handles describe the current Lua syntax environment.
        // The durable semantic target is a plan ID; occurrences stay in bindings.
        meta.source_type = None;
    }
    Ok(node)
}
fn transport(
    node: &crate::formula::Expression,
    catalog: &crate::catalog::Catalog,
) -> Result<Value, crate::CoreError> {
    let mut value = node.to_value();
    for key in SOURCES {
        if let Some(id) = value[*key]["source_id"].as_u64() {
            value[*key] = catalog.sources.expand(id)?;
        }
    }
    Ok(value)
}
impl Arena {
    pub(crate) fn new(store: std::rc::Rc<crate::storage::Store>) -> Self {
        Self {
            nodes: crate::storage::ObjectMap::new(
                std::rc::Rc::clone(&store),
                crate::storage::Role::Expression,
            ),
            store,
            keys: HashMap::new(),
        }
    }
    pub(crate) fn flush(&mut self) -> Result<(), crate::CoreError> {
        crate::context::with(|c| {
            let catalog = c.catalog.borrow();
            self.nodes.flush_with_key(|id, node| {
                let node = persistent(node, &catalog)?;
                let key =
                    crate::storage::canonical_key(&(crate::storage::Role::Expression, &node))?;
                self.store.bind_formula(&key, *id as u64)?;
                Ok(node)
            })
        })
    }
    pub(crate) fn clear_decoded(&mut self) {
        self.nodes.clear_decoded();
        self.keys.clear();
    }
    fn next_id(&self) -> Result<usize, crate::CoreError> {
        Ok(self.store.next_id()? as usize)
    }
    pub(crate) fn insert_view(&mut self, id: usize, node: crate::formula::Expression) -> Result<(),crate::CoreError> {
        node.validate()?; self.nodes.insert_ephemeral(id,node); Ok(())
    }
    pub(crate) fn get(&self, n: usize) -> Result<crate::formula::Expression, crate::CoreError> {
        self.nodes
            .get(&n)?
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown formula handle {n}")))
    }
    fn add(&mut self, node: crate::formula::Expression) -> Result<usize, crate::CoreError> {
        let id = crate::allocate()? as usize;
        self.nodes.insert(id, node)?;
        Ok(id)
    }
    fn intern(&mut self, mut node: Value) -> Result<usize, crate::CoreError> {
        if let Some(n) = node.as_u64() {
            self.get(n as usize)?;
            return Ok(n as usize);
        }
        if !node["tag"].is_string() {
            return Err("formula requires a tag".into());
        }
        for key in CHILDREN.iter().copied().chain(["value"]) {
            if key == "value" && node["tag"] == "literal" {
                continue;
            }
            if node[key].is_object() {
                node[key] = json!(self.intern(node[key].clone())?);
            }
        }
        for key in LISTS {
            if let Some(values) = node.get_mut(*key).and_then(Value::as_array_mut) {
                for value in values {
                    if value.is_object() {
                        *value = json!(self.intern(value.clone())?);
                    }
                }
            }
        }
        for (list, keys) in [
            ("branches", &["when", "then_value"][..]),
            ("named_fields", &["value"][..]),
        ] {
            for item in node
                .get_mut(list)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                for key in keys {
                    if item[*key].is_object() {
                        item[*key] = json!(self.intern(item[*key].clone())?);
                    }
                }
            }
        }
        let node = crate::formula::Expression::from_value(node)?;
        self.intern_typed(node)
    }
    /// Register a complete typed node; only literals/transport use Value.
    pub(crate) fn intern_typed(
        &mut self,
        mut node: crate::formula::Expression,
    ) -> Result<usize, crate::CoreError> {
        node.validate()?;
        node.map_links(true, &mut |n, _| {
            self.get(n)?;
            Ok(n)
        })?;
        let key = crate::context::with(|c| {
            let node = match c.catalog.try_borrow() {
                Ok(catalog) => persisted(&node, &catalog, false)?,
                Err(_) => node.clone(),
            };
            crate::storage::canonical_key(&(crate::storage::Role::Expression, node))
        })?;
        if let Some(id) = self.store.find_formula(&key)? {
            self.get(id as usize)?;
            return Ok(id as usize);
        }
        let id = match self.store.formula_identity(&key)? {
            Some(id) => {
                self.nodes.insert(id as usize, node)?;
                id as usize
            }
            None => self.add(node)?,
        };
        self.store.bind_formula(&key, id as u64)?;
        Ok(id)
    }
    fn reachable(&self, roots: &[usize]) -> Result<BTreeSet<usize>, crate::CoreError> {
        let mut seen = BTreeSet::new();
        let mut todo = roots.to_vec();
        while let Some(n) = todo.pop() {
            if seen.insert(n) {
                let mut node = self.get(n)?.clone();
                node.map_links(true, &mut |v, _| {
                    todo.push(v);
                    Ok(v)
                })?;
            }
        }
        Ok(seen)
    }
}
pub(crate) fn stats() -> Result<Value, crate::CoreError> {
    crate::context::with(|c| {
        let a = c.arena.borrow();
        Ok(json!({"nodes":a.nodes.len()?,"keys":a.keys.len()}))
    })
}
pub(crate) fn keys(roots: &[Value]) -> Result<Vec<Value>, crate::CoreError> {
    let ids = roots.iter().map(id).collect::<Result<Vec<_>, _>>()?;
    Ok(crate::arena_transform::registered_keys(&ids)?
        .into_iter()
        .map(Value::String)
        .collect())
}

pub(crate) fn node(id: usize) -> Result<Value, crate::CoreError> {
    crate::context::with(|c| transport(&c.arena.borrow().get(id)?, &c.catalog.borrow()))
}
pub(crate) fn typed(id: usize) -> Result<crate::formula::Expression, crate::CoreError> {
    crate::context::with(|c| c.arena.borrow().get(id))
}
pub(crate) fn put(node: Value) -> Result<usize, crate::CoreError> {
    crate::context::with(|c| c.arena.borrow_mut().intern(node))
}
pub(crate) fn put_described(node: Value) -> Result<Value, crate::CoreError> {
    let id = put(node)?;
    Ok(json!({"id":id,"node":self::node(id)?}))
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    crate::context::with(|context| {
        if request["source_updates"].is_array() {
            context
                .catalog
                .borrow_mut()
                .sources
                .update(&request["source_updates"])?;
        }
        let cell = &context.arena;
        let mut arena = cell.borrow_mut();
        match request["method"].as_str().unwrap_or("") {
            "schema" => Ok(json!({"children":CHILDREN,"lists":LISTS,"sources":SOURCES})),
            "put" => {
                let id = arena.intern(request["node"].clone())?;
                if request["describe"] == true {
                    Ok(
                        json!({"id":id,"node":transport(&arena.get(id)?,&context.catalog.borrow())?}),
                    )
                } else {
                    Ok(json!(id))
                }
            }
            "get" => {
                let node = arena.get(id(&request["id"])?)?;
                if let Some(field) = request["field"].as_str() {
                    let mut value = node.to_value()[field].clone();
                    if request["source_refs"] != true && SOURCES.contains(&field) {
                        if let Some(id) = value["source_id"].as_u64() {
                            value = context.catalog.borrow().sources.expand(id)?;
                        }
                    }
                    Ok(value)
                } else {
                    transport(&node, &context.catalog.borrow())
                }
            }
            "references" => {
                let roots: Vec<usize> =
                    serde_json::from_value(request["roots"].clone()).map_err(|e| {
                        crate::CoreError::Invalid(format!("invalid formula roots: {e}"))
                    })?;
                let mut plans = BTreeSet::new();
                let mut runtime = BTreeSet::new();
                for n in arena.reachable(&roots)? {
                    let node = arena.get(n)?.to_value();
                    for key in ["plan", "target_plan"] {
                        if let Some(n) = node[key].as_u64() {
                            plans.insert(n);
                        }
                    }
                    for key in SOURCES.iter().copied().chain(["source_type"]) {
                        source_handles(&node[key], &mut plans, &mut runtime);
                    }
                }
                Ok(json!({"plans":plans,"runtime":runtime}))
            }
            method => Err(format!("unknown formula arena operation {method}").into()),
        }
    })
}
fn graph_refs(
    graph: &mut Value,
    f: &mut impl FnMut(usize) -> Result<usize, crate::CoreError>,
) -> Result<(), crate::CoreError> {
    for key in ["expression_roots", "expression_handles"] {
        if let Some(roots) = graph.get_mut(key).and_then(Value::as_array_mut) {
            for root in roots {
                *root = json!(f(id(root)?)?);
            }
        }
    }
    if let Some(entries) = graph.get_mut("entries").and_then(Value::as_array_mut) {
        for entry in entries {
            entry["expression"] = json!(f(id(&entry["expression"])?)?);
        }
    }
    if let Some(plans) = graph.get_mut("plans").and_then(Value::as_array_mut) {
        for plan in plans {
            if let Some(schema) = plan.get_mut("schema").and_then(Value::as_array_mut) {
                for field in schema {
                    for key in ["expression", "formula"] {
                        if let Some(n) = field[key].as_u64() {
                            field[key] = json!(f(n as usize)?);
                        }
                    }
                }
            }
            if let Some(conditions) = plan.get_mut("conditions").and_then(Value::as_array_mut) {
                for c in conditions {
                    *c = json!(f(id(c)?)?);
                }
            }
            if !plan["result_source"].is_null() {
                source_refs(&mut plan["result_source"], f)?;
            }
        }
    }
    if let Some(roots) = graph.get_mut("roots").and_then(Value::as_array_mut) {
        for root in roots {
            source_refs(&mut root["source"], f)?;
            if let Some(fields) = root.get_mut("fields").and_then(Value::as_array_mut) {
                for field in fields {
                    for key in ["expression", "formula"] {
                        if let Some(n) = field[key].as_u64() {
                            field[key] = json!(f(n as usize)?);
                        }
                    }
                }
            }
        }
    }
    source_refs(&mut graph["source"], f)
}
/// Close registered plans, formulas and runtime declarations without adapter callbacks.
pub fn capture(graph: &Value) -> Result<Value, crate::CoreError> {
    crate::context::with(|context| {
        crate::diagnostics::add(&context.stats.arena_captures, 1);
        if context.stats.transform_depth.get() > 0 {
            crate::diagnostics::add(&context.stats.transform_captures, 1);
        }
        let arena = context.arena.borrow();
        let catalog = context.catalog.borrow();
        let mut graph = graph.clone();
        let shallow = graph["shallow_plans"] == true;
        let mut pending = Vec::new();
        graph_refs(&mut graph, &mut |n| {
            pending.push(n);
            Ok(n)
        })?;
        let mut plans = std::collections::BTreeMap::new();
        for plan in graph["plans"].as_array().into_iter().flatten() {
            plans.insert(plan["id"].as_u64().ok_or("invalid plan ID")?, plan.clone());
        }
        let mut plan_ids = BTreeSet::new();
        for n in graph["plan_ids"].as_array().into_iter().flatten() {
            plan_ids.insert(n.as_u64().ok_or("invalid plan ID")?);
        }
        if let Some(n) = graph["row_plan"].as_u64() {
            plan_ids.insert(n);
        }
        for root in graph["roots"].as_array().into_iter().flatten() {
            if let Some(n) = root["plan"].as_u64() {
                plan_ids.insert(n);
            }
            source_handles(&root["source"], &mut plan_ids, &mut BTreeSet::new());
        }
        source_handles(&graph["source"], &mut plan_ids, &mut BTreeSet::new());
        let mut expressions = serde_json::Map::new();
        let mut sources = serde_json::Map::new();
        let mut visited_plans = BTreeSet::new();
        loop {
            while let Some(n) = pending.pop() {
                if expressions.contains_key(&n.to_string()) {
                    continue;
                }
                let mut typed = arena.get(n)?.clone();
                typed.map_links(true, &mut |id, _| {
                    pending.push(id);
                    Ok(id)
                })?;
                let mut node = transport(&typed, &catalog)?;
                for key in SOURCES {
                    if let Some(source) = node.get_mut(*key) {
                        source_refs(source, &mut |id| {
                            pending.push(id);
                            Ok(id)
                        })?;
                    }
                }
                for key in ["plan", "target_plan"] {
                    if let Some(id) = node[key].as_u64() {
                        plan_ids.insert(id);
                    }
                }
                for key in SOURCES {
                    if let Some(id) = node[*key]["_runtime"].as_u64() {
                        let runtime_key = id.to_string();
                        if !sources.contains_key(&runtime_key) {
                            let mut source = if let Some(source) =
                                graph["runtime_sources"].get(&runtime_key)
                            {
                                source.clone()
                            } else {
                                catalog
                                        .sources
                                        .runtime(id)
                                        .map_err(|error| match error {
                                            crate::CoreError::Invalid(_) => crate::CoreError::Invalid(format!("missing formula source declaration: formula {n}, slot {key}, runtime {id}")),
                                            control => control,
                                        })?
                            };
                            source_refs(&mut source, &mut |id| {
                                pending.push(id);
                                Ok(id)
                            })?;
                            source_handles(&source, &mut plan_ids, &mut BTreeSet::new());
                            sources.insert(runtime_key, source);
                        }
                        node[*key] = sources[&id.to_string()].clone();
                    } else {
                        source_handles(&node[*key], &mut plan_ids, &mut BTreeSet::new());
                    }
                }
                if let Some(id) = node["source_type"]["_runtime"].as_u64() {
                    let target = graph["runtime_targets"]
                        .get(id.to_string())
                        .and_then(Value::as_u64)
                        .or_else(|| catalog.runtime_targets.get(&id).copied());
                    if let Some(target) = target {
                        node["target_plan"] = json!(target);
                        plan_ids.insert(target);
                    }
                }
                expressions.insert(n.to_string(), node);
            }
            if shallow {
                break;
            }
            let next: Vec<_> = plan_ids.difference(&visited_plans).copied().collect();
            if next.is_empty() {
                break;
            }
            for id in next {
                visited_plans.insert(id);
                let plan = if let Some(plan) = plans.get(&id) {
                    plan.clone()
                } else {
                    serde_json::to_value(catalog.plans.get(&id)?.ok_or_else(|| {
                        crate::CoreError::Invalid(format!("unknown registered plan {id}"))
                    })?)
                    .map_err(|e| crate::CoreError::Invalid(e.to_string()))?
                };
                for key in ["input", "left", "right"] {
                    if let Some(id) = plan[key].as_u64() {
                        plan_ids.insert(id);
                    }
                }
                for id in plan["branches"].as_array().into_iter().flatten() {
                    plan_ids.insert(id.as_u64().ok_or("invalid branch plan")?);
                }
                source_handles(&plan["result_source"], &mut plan_ids, &mut BTreeSet::new());
                let mut part = json!({"plans":[plan.clone()]});
                graph_refs(&mut part, &mut |id| {
                    pending.push(id);
                    Ok(id)
                })?;
                plans.insert(id, plan);
            }
        }
        graph["plans"] = json!(plans.into_values().collect::<Vec<_>>());
        graph["expressions"] =
            json!({"nodes":expressions,"next":arena.next_id()?,"global_ids":true});
        Ok(graph)
    })
}
pub fn finish(mut result: Value) -> Result<Value, crate::CoreError> {
    if !result["expressions"]["nodes"].is_object() {
        return Ok(result);
    }
    crate::context::with(|context| {
        let mut arena = context.arena.borrow_mut();
        let nodes = result["expressions"]["nodes"].as_object().unwrap();
        let mut ordered: Vec<_> = nodes
            .iter()
            .map(|(id, node)| {
                Ok((
                    id.parse::<usize>()
                        .map_err(|e| crate::CoreError::Invalid(e.to_string()))?,
                    node,
                ))
            })
            .collect::<Result<_, crate::CoreError>>()?;
        ordered.sort_by_key(|(id, _)| *id);
        let mut remapped = HashMap::new();
        for (id, node) in &ordered {
            if arena.nodes.contains_key(id)? {
                continue;
            }
            if *id == 0 || *id >= arena.next_id()? {
                return Err("formula ID was not reserved by this command".into());
            }
            // Transforms return a complete typed node. An origin is provenance,
            // not permission to merge fields from a different formula variant.
            let mut original = (*node).clone();
            original.as_object_mut().unwrap().remove("origin");
            let mut typed = crate::formula::Expression::from_value(original)?;
            typed.map_links(true, &mut |child, _| {
                Ok(remapped.get(&child).copied().unwrap_or(child))
            })?;
            let key = crate::storage::canonical_key(&(
                crate::storage::Role::Expression,
                persisted(&typed, &context.catalog.borrow(), false)?,
            ))?;
            if let Some(existing) = arena.store.find_formula(&key)? {
                remapped.insert(*id, existing as usize);
            } else {
                let target = arena.store.formula_identity(&key)?.unwrap_or(*id as u64) as usize;
                arena.store.bind_formula(&key, target as u64)?;
                arena.nodes.insert(target, typed)?;
                if target != *id {
                    remapped.insert(*id, target);
                }
            }
        }
        result.as_object_mut().unwrap().remove("expressions");
        for value in result
            .get_mut("values")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(id) = value.as_u64().and_then(|id| remapped.get(&(id as usize))) {
                *value = json!(id);
            }
        }
        for field in result
            .get_mut("fields")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(id) = field["expression"]
                .as_u64()
                .and_then(|id| remapped.get(&(id as usize)))
            {
                field["expression"] = json!(id);
            }
        }
        Ok(result)
    })
}

#[cfg(test)]
#[path = "arena_transform_tests.rs"]
mod transform_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch;
    fn put(node: Value) -> Value {
        evaluate(&json!({"method":"put","node":node})).unwrap()
    }
    #[test]
    fn identical_nodes_share_handles_and_queries_keep_sparse_ids() {
        let context = std::rc::Rc::new(crate::context::CoreContext::default());
        crate::context::enter(context, || {
            let first = put(json!({"tag":"literal","value":7}));
            assert_eq!(first, put(json!({"tag":"literal","value":7})));
            let unused = put(json!({"tag":"literal","value":8}));
            let field = put(json!({"tag":"field","plan":11,"name":"amount"}));
            let graph = json!({"arena":true,"shallow_plans":true,"version":1,"source":{"tag":"unit"},"expression_roots":[field]});
            let closed = capture(&graph).unwrap();
            assert_eq!(closed["expression_roots"][0], field);
            assert!(closed["expressions"]["nodes"]
                .get(unused.as_u64().unwrap().to_string())
                .is_none());
            let transformed=crate::dispatch(json!({"operation":"expressions","method":"rebase","graph":graph,"from":11,"to":12})).unwrap();
            assert!(transformed["values"][0].as_u64().unwrap() > field.as_u64().unwrap());
            assert_eq!(
                evaluate(&json!({"method":"get","id":field})).unwrap()["plan"],
                11
            );
        });
    }
    #[test]
    fn compile_closes_persistent_formulas_without_lua_nodes() {
        let literal = put(json!({"tag":"literal","value":7}));
        let graph=capture(&json!({
            "arena":true,"version":1,"plans":[{"id":771,"tag":"values","name":"seed","schema":[{"name":"seed","kind":"number"}],"rows":[{"seed":1}]}],
            "entries":[{"name":"answer","expression":literal}],"source":{"tag":"plan","id":771}
        })).unwrap();
        let result = crate::sql::compile_graph(serde_json::from_value(graph).unwrap()).unwrap();
        assert!(result["sql"].as_str().unwrap().contains("7 AS \"answer\""));
    }
    #[test]
    fn transformations_return_handles_and_keep_original_nodes_immutable() {
        let original = put(json!({"tag":"field","plan":11,"name":"amount"}));
        let result=dispatch(json!({"operation":"expressions","method":"rebase","from":11,"to":12,
            "graph":{"arena":true,"shallow_plans":true,"version":1,"plans":[],"source":{"tag":"unit"},"expression_roots":[original]}
        })).unwrap();
        let changed = evaluate(&json!({"method":"get","id":result["values"][0]})).unwrap();
        assert_eq!(changed["plan"], json!(12));
        assert_eq!(
            evaluate(&json!({"method":"get","id":original})).unwrap()["plan"],
            json!(11)
        );
        assert!(result.get("expressions").is_none());
    }
    #[test]
    fn registered_plans_close_transitively_and_include_current_schemas() {
        let context = std::rc::Rc::new(crate::context::CoreContext::default());
        crate::context::enter(context, || {
            let input = put(json!({"tag":"field","plan":901,"name":"amount"}));
            let extra = put(json!({"tag":"literal","value":""}));
            crate::catalog::register_plans(serde_json::from_value(json!([
                {"id":901,"tag":"values","schema":[{"name":"amount","kind":"number"}],"rows":[{"amount":7}]},
                {"id":902,"tag":"project","input":901,"schema":[{"name":"renamed","kind":"number","expression":input,"formula":input},{"name":"extra","kind":"string","expression":extra,"formula":extra}]},
                {"id":903,"tag":"filter","input":902,"schema":[{"name":"renamed","kind":"number"}]}
            ])).unwrap()).unwrap();
            crate::catalog::register_plans(serde_json::from_value(json!([
                {"id":903,"tag":"filter","input":902,"schema":[{"name":"renamed","kind":"number"},{"name":"extra","kind":"string"}]}
            ])).unwrap()).unwrap();
            let field = put(json!({"tag":"field","plan":903,"name":"renamed"}));
            let graph=capture(&json!({"arena":true,"version":1,"source":{"tag":"plan","id":903},"entries":[{"name":"renamed","expression":field}]})).unwrap();
            assert_eq!(graph["plans"].as_array().unwrap().len(), 3);
            assert_eq!(graph["plans"][2]["input"], 902);
            assert_eq!(graph["plans"][2]["schema"].as_array().unwrap().len(), 2);
            assert!(graph["expressions"]["nodes"]
                .get(input.to_string())
                .is_some());
            assert!(crate::sql::compile_graph(serde_json::from_value(graph).unwrap()).unwrap()["sql"]
                .as_str()
                .unwrap()
                .contains("renamed"));
        });
    }
    #[test]
    fn registered_runtime_targets_close_their_plan_without_lua_discovery() {
        let context = std::rc::Rc::new(crate::context::CoreContext::default());
        crate::context::enter(context, || {
            let receiver = put(json!({"tag":"literal","value":"id"}));
            crate::catalog::register_plans(
                serde_json::from_value(json!([{"id":904,"tag":"model","schema":[]}])).unwrap(),
            )
            .unwrap();
            crate::catalog::evaluate(&json!({"method":"target","runtime":905,"plan":904})).unwrap();
            let property = put(
                json!({"tag":"property","name":"amount","parent":receiver,"source_type":{"_runtime":905}}),
            );
            let graph=capture(&json!({"arena":true,"version":1,"source":{"tag":"unit"},"expression_roots":[property]})).unwrap();
            assert_eq!(
                graph["expressions"]["nodes"][property.to_string()]["target_plan"],
                904
            );
            assert_eq!(graph["plans"][0]["id"], 904);
        });
    }
    #[test]
    fn runtime_sources_are_closed_and_missing_declarations_are_rejected() {
        let literal = put(json!({"tag":"literal","value":false}));
        let query = put(
            json!({"tag":"in_query","value":literal,"candidate":literal,"candidate_source":{"_runtime":29}}),
        );
        let graph = json!({"arena":true,"version":1,"plans":[],"source":{"tag":"unit"},"expression_roots":[query],
            "runtime_sources":{"29":{"tag":"group","input":{"tag":"unit"},"dimensions":[literal]}}});
        let closed = capture(&graph).unwrap();
        assert_eq!(
            closed["expressions"]["nodes"][query.as_u64().unwrap().to_string()]["candidate_source"]
                ["dimensions"],
            json!([literal])
        );
        let mut missing = graph;
        missing.as_object_mut().unwrap().remove("runtime_sources");
        assert!(capture(&missing)
            .unwrap_err()
            .to_string()
            .contains("missing formula source"));
    }
}

//! Interpret formulas over declared source alternatives and branch conditions.
//! Unknown facts retain their declared types; only reachable values contribute.
use crate::{
    catalog::{Metric, Plan},
    sets::Engine,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct World {
    choices: BTreeMap<usize, usize>,
    fields: BTreeMap<(usize, String), String>,
    facts: BTreeMap<usize, String>,
}
fn worlds(
    plan: usize,
    plans: &crate::storage::ObjectMap<u64, Plan>,
    world: World,
    depth: usize,
) -> Vec<World> {
    if depth > 64 {
        return vec![world];
    }
    let Some(p) = plans.get(&(plan as u64)) else {
        return vec![world];
    };
    if !p.variants.is_empty() {
        return p
            .variants
            .iter()
            .map(|variant| {
                let mut w = world.clone();
                for (name, dtype) in variant {
                    w.fields.insert((plan, name.clone()), dtype.clone());
                }
                w
            })
            .collect();
    }
    if p.tag == "union" {
        return p
            .branches
            .iter()
            .enumerate()
            .flat_map(|(i, branch)| {
                let mut w = world.clone();
                w.choices.insert(plan, i);
                worlds(*branch, plans, w, depth + 1)
            })
            .collect();
    }
    // Grouped values describe whole groups, not individual input alternatives.
    if matches!(p.tag.as_str(), "project" | "filter") {
        if let Some(input) = p.input {
            return worlds(input, plans, world, depth + 1);
        }
    }
    vec![world]
}
struct Analysis<'a> {
    e: &'a mut Engine,
    null: &'a str,
    builtins: &'a Value,
    plans: &'a crate::storage::ObjectMap<u64, Plan>,
    types: HashMap<usize, String>,
    guards: HashMap<usize, [Vec<(usize, String, bool)>; 2]>,
    cache: HashMap<(usize, World), String>,
}
impl Analysis<'_> {
    fn clean(&mut self, t: &str) -> Result<String> {
        Ok(crate::dimensions::evaluate(
            self.e,
            &json!({"method":"nonnull","left":t,"null":self.null}),
        )?["value"]["type"]
            .as_str()
            .ok_or("missing nonnull type")?
            .into())
    }
    fn union(&mut self, a: &str, b: &str) -> Result<String> {
        self.e.combine("union", a, b)
    }
    // A nominal as_type changes a value's meaning while preserving its
    // formula and nullability. Source alternatives narrow its presence, not
    // the identity of the explicitly selected target dimension.
    fn narrow(&mut self, value: &str, declared: &str) -> Result<String> {
        if self.e.subtype(value, declared)? {
            return Ok(value.into());
        }
        if self.e.subtype(declared, value)? {
            return Ok(declared.into());
        }
        let actual = self.clean(value)?;
        let target = self.clean(declared)?;
        if !self.e.is_empty(&actual)?
            && !self.e.is_empty(&target)?
            && self.e.disjoint(&actual, &target)?
        {
            return if self.e.disjoint(value, self.null)? {
                Ok(target)
            } else {
                self.union(&target, self.null)
            };
        }
        self.e.combine("intersection", value, declared)
    }
    fn product(&mut self, left: &str, right: &str) -> Result<String> {
        Ok(crate::dimensions::evaluate(
            self.e,
            &json!({"method":"product", "left":left, "right":right, "null":self.null}),
        )?["value"]["type"]
            .as_str()
            .ok_or("missing product type")?
            .into())
    }
    // Comparisons operate on stored values. Different nominal dimensions can
    // use the same string IDs, so their set disjointness cannot prove that a
    // SQL comparison is false.
    fn physical(&mut self, dtype: &str) -> Result<String> {
        let n = self.e.node(dtype)?;
        match n.tag.as_str() {
            "literal" => self.literal(&n.value),
            "union" | "intersection" => {
                let mut out = if n.tag == "union" { "0" } else { "1" }.to_owned();
                for part in &n.parts {
                    let t = self.physical(&part)?;
                    out = self.e.combine(&n.tag, &out, &t)?;
                }
                Ok(out)
            }
            "not" => {
                let parent = self.e.node(&n.parent)?;
                if parent.tag == "atom"
                    && !self
                        .builtins
                        .as_object()
                        .is_some_and(|b| b.values().any(|v| v.as_str() == Some(n.parent.as_str())))
                {
                    return Ok("1".into());
                }
                let t = self.physical(&n.parent)?;
                if t == "1" {
                    Ok("1".into())
                } else {
                    self.e.negate(&t)
                }
            }
            "refinement" => {
                let parent = self.physical(&n.parent)?;
                if parent == n.parent && (!n.predicate.is_empty() || !n.temporal.is_empty()) {
                    Ok(dtype.into())
                } else {
                    Ok(parent)
                }
            }
            "atom" => {
                if !n.singleton.is_null() {
                    return self.literal(&n.singleton);
                }
                if self
                    .builtins
                    .as_object()
                    .is_some_and(|b| b.values().any(|v| v.as_str() == Some(dtype)))
                {
                    return Ok(dtype.into());
                }
                let carrier = match crate::semantics::storage_kind(self.e, dtype)?.as_str() {
                    "string" => "String",
                    "number" => "Number",
                    "boolean" => "Bool",
                    "datetime" => "Time",
                    "date" => "Day",
                    "null" => "Null",
                    _ => return Ok("1".into()),
                };
                Ok(self.builtins[carrier].as_str().unwrap_or("1").into())
            }
            "product" => Ok("1".into()),
            _ => Ok(dtype.into()),
        }
    }
    fn literal(&mut self, value: &Value) -> Result<String> {
        let carrier = match value {
            Value::Null => return Ok(self.null.into()),
            Value::Bool(_) => "Bool",
            Value::Number(_) => "Number",
            Value::String(_) => "String",
            _ => return Ok("1".into()),
        };
        crate::membership::literal(
            self.e,
            value,
            self.builtins[carrier].as_str().unwrap_or("1"),
        )
    }
    fn field(&mut self, plan: usize, name: &str, w: &World, depth: usize) -> Result<String> {
        if let Some(t) = w.fields.get(&(plan, name.into())) {
            return Ok(t.clone());
        }
        let Some(p) = self.plans.get(&(plan as u64)).cloned() else {
            return Ok("1".into());
        };
        if p.tag == "union" {
            let branches: Vec<_> = if let Some(i) = w.choices.get(&plan) {
                p.branches.get(*i).copied().into_iter().collect()
            } else {
                p.branches
            };
            let mut t = "0".to_owned();
            for branch in branches {
                let v = self.field(branch, name, w, depth + 1)?;
                t = self.union(&t, &v)?;
            }
            return Ok(t);
        }
        let Some(c) = p.schema.iter().find(|c| c.name == name) else {
            return Ok(self.null.into());
        };
        if let Some(id) = c.formula.or(c.expression) {
            let n = crate::arena::node(id)?;
            if !(n["tag"] == "field" && n["plan"] == plan && n["name"] == name) {
                return self.eval(id, w, depth + 1);
            }
        }
        let mut t = c.type_key.clone().unwrap_or_else(|| "1".into());
        if c.nullable {
            t = self.union(&t, self.null)?;
        }
        Ok(t)
    }
    fn assume(&mut self, id: usize, truth: bool, w: &mut World, depth: usize) -> Result<()> {
        if let Some(branches) = self.guards.get(&id).cloned() {
            for (value, target, preserve_null) in &branches[usize::from(truth)] {
                let actual = self.eval(*value, w, depth + 1)?;
                let mut narrowed = self.e.combine("intersection", &actual, target)?;
                if *preserve_null && !self.e.disjoint(&actual, self.null)? {
                    narrowed = self.union(&narrowed, self.null)?;
                }
                w.facts.insert(*value, narrowed);
            }
        }
        let n = crate::arena::node(id)?;
        let child = |key: &str| n[key].as_u64().unwrap_or(0) as usize;
        match n["tag"].as_str().unwrap_or("") {
            "null_check" => {
                let id = child("value");
                let t = self.eval(id, w, depth + 1)?;
                let t = if truth == (n["negated"] == true) {
                    self.clean(&t)?
                } else {
                    self.null.into()
                };
                w.facts.insert(id, t);
            }
            "boolean" if n["operator"] == "AND" && truth || n["operator"] == "OR" && !truth => {
                self.assume(child("left"), truth, w, depth + 1)?;
                self.assume(child("right"), truth, w, depth + 1)?;
            }
            "unary" if n["operator"] == "NOT" => {
                self.assume(child("operand"), !truth, w, depth + 1)?
            }
            "compare" => {
                let left = child("left");
                let right = child("right");
                let a = self.eval(left, w, depth + 1)?;
                let b = self.eval(right, w, depth + 1)?;
                if truth {
                    w.facts.insert(left, self.clean(&a)?);
                    w.facts.insert(right, self.clean(&b)?);
                    if n["operator"] == "=" && !self.e.disjoint(&a, &b)? {
                        let t = self.e.combine("intersection", &a, &b)?;
                        w.facts.insert(left, t);
                    }
                }
                if n["operator"] == "=" && !truth && self.e.node(&b)?.tag == "literal" {
                    let not_b = self.e.negate(&b)?;
                    w.facts
                        .insert(left, self.e.combine("intersection", &a, &not_b)?);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn truth(&mut self, t: &str, value: bool) -> Result<bool> {
        let literal = self.literal(&json!(value))?;
        Ok(!self.e.disjoint(t, &literal)?)
    }
    fn eval(&mut self, id: usize, w: &World, depth: usize) -> Result<String> {
        let key = (id, w.clone());
        if let Some(t) = self.cache.get(&key) {
            return Ok(t.clone());
        }
        let t = self.eval_uncached(id, w, depth)?;
        self.cache.insert(key, t.clone());
        Ok(t)
    }
    fn eval_uncached(&mut self, id: usize, w: &World, depth: usize) -> Result<String> {
        if let Some(t) = w.facts.get(&id) {
            return Ok(t.clone());
        }
        let fallback = self.types.get(&id).cloned().unwrap_or_else(|| "1".into());
        if depth > 100 {
            return Ok(fallback);
        }
        let n = crate::arena::node(id)?;
        let child = |key: &str| n[key].as_u64().unwrap_or(0) as usize;
        match n["tag"].as_str().unwrap_or("") {
            "literal" => {
                let declared = self.clean(&fallback)?;
                let node = self.e.node(&declared)?;
                if node.tag == "atom" {
                    if !node.singleton.is_null() && node.singleton == n["value"] {
                        return Ok(declared);
                    }
                    return crate::membership::literal(self.e, &n["value"], &declared);
                }
                self.literal(&n["value"])
            }
            "null" => Ok(self.null.into()),
            "field" => {
                let t = self.field(
                    child("plan"),
                    n["name"].as_str().unwrap_or(""),
                    w,
                    depth + 1,
                )?;
                // A filtered view can narrow a field while retaining its formula.
                self.narrow(&t, &fallback)
            }
            "null_check" => {
                let t = self.eval(child("value"), w, depth + 1)?;
                let yes = !self.e.disjoint(&t, self.null)?;
                let nonnull = self.clean(&t)?;
                let no = !self.e.is_empty(&nonnull)?;
                let mut out = "0".to_owned();
                for (possible, value) in [(yes, n["negated"] != true), (no, n["negated"] == true)] {
                    if possible {
                        let v = self.literal(&json!(value))?;
                        out = self.union(&out, &v)?;
                    }
                }
                Ok(out)
            }
            "compare" => {
                let a = self.eval(child("left"), w, depth + 1)?;
                let b = self.eval(child("right"), w, depth + 1)?;
                let ac = self.clean(&a)?;
                let bc = self.clean(&b)?;
                let mut out = "0".to_owned();
                if !self.e.is_empty(&ac)? && !self.e.is_empty(&bc)? {
                    let pa = self.physical(&ac)?;
                    let pb = self.physical(&bc)?;
                    let disjoint = self.e.disjoint(&pa, &pb)?;
                    let same = self.e.subtype(&pa, &pb)?
                        && self.e.subtype(&pb, &pa)?
                        && (self.e.node(&pa)?.tag == "literal"
                            || self.e.node(&pb)?.tag == "literal");
                    out = if (n["operator"] == "=" && disjoint) || (n["operator"] == "<>" && same) {
                        self.literal(&json!(false))?
                    } else if (n["operator"] == "=" && same) || (n["operator"] == "<>" && disjoint)
                    {
                        self.literal(&json!(true))?
                    } else {
                        self.builtins["Bool"].as_str().unwrap_or("1").into()
                    };
                }
                if !self.e.disjoint(&a, self.null)? || !self.e.disjoint(&b, self.null)? {
                    out = self.union(&out, self.null)?;
                }
                Ok(out)
            }
            "boolean" => {
                let a = self.eval(child("left"), w, depth + 1)?;
                let b = self.eval(child("right"), w, depth + 1)?;
                let mut out = "0".to_owned();
                for av in [Some(false), Some(true), None] {
                    for bv in [Some(false), Some(true), None] {
                        let at = self.literal(&json!(av))?;
                        let bt = self.literal(&json!(bv))?;
                        if self.e.disjoint(&a, &at)? || self.e.disjoint(&b, &bt)? {
                            continue;
                        }
                        let v = if n["operator"] == "AND" {
                            match (av, bv) {
                                (Some(false), _) | (_, Some(false)) => Some(false),
                                (Some(true), Some(true)) => Some(true),
                                _ => None,
                            }
                        } else {
                            match (av, bv) {
                                (Some(true), _) | (_, Some(true)) => Some(true),
                                (Some(false), Some(false)) => Some(false),
                                _ => None,
                            }
                        };
                        let t = self.literal(&json!(v))?;
                        out = self.union(&out, &t)?;
                    }
                }
                Ok(out)
            }
            "unary" if n["operator"] == "NOT" => {
                let input = self.eval(child("operand"), w, depth + 1)?;
                let mut out = "0".to_owned();
                for v in [false, true] {
                    if self.truth(&input, v)? {
                        let t = self.literal(&json!(!v))?;
                        out = self.union(&out, &t)?;
                    }
                }
                if !self.e.disjoint(&input, self.null)? {
                    out = self.union(&out, self.null)?;
                }
                Ok(out)
            }
            "case" => {
                let mut remaining = w.clone();
                let mut out = "0".to_owned();
                let mut default = true;
                for branch in n["branches"].as_array().into_iter().flatten() {
                    let condition = branch["when"].as_u64().unwrap() as usize;
                    let t = self.eval(condition, &remaining, depth + 1)?;
                    if self.truth(&t, true)? {
                        let mut yes = remaining.clone();
                        self.assume(condition, true, &mut yes, depth + 1)?;
                        let v = self.eval(
                            branch["then_value"].as_u64().unwrap() as usize,
                            &yes,
                            depth + 1,
                        )?;
                        out = self.union(&out, &v)?;
                    }
                    if !self.truth(&t, false)? && self.e.disjoint(&t, self.null)? {
                        default = false;
                        break;
                    }
                    // CASE ELSE includes UNKNOWN; false-only refinements are valid
                    // only when the condition itself cannot be NULL.
                    if self.e.disjoint(&t, self.null)? {
                        self.assume(condition, false, &mut remaining, depth + 1)?;
                    }
                }
                if default {
                    let v = self.eval(child("default"), &remaining, depth + 1)?;
                    out = self.union(&out, &v)?;
                }
                Ok(out)
            }
            "coalesce" => {
                let mut out = "0".to_owned();
                let mut missing = true;
                for arg in n["arguments"].as_array().into_iter().flatten() {
                    if !missing {
                        break;
                    }
                    let t = self.eval(arg.as_u64().unwrap() as usize, w, depth + 1)?;
                    let clean = self.clean(&t)?;
                    out = self.union(&out, &clean)?;
                    missing = !self.e.disjoint(&t, self.null)?;
                }
                if missing {
                    out = self.union(&out, self.null)?;
                }
                Ok(out)
            }
            "call" => {
                let name = n["name"].as_str().unwrap_or("");
                let args: Vec<_> = n["arguments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                    .map(|i| i as usize)
                    .collect();
                if name.starts_with("tuple_left_") || name.starts_with("tuple_right_") {
                    let t = self.eval(args[0], w, depth + 1)?;
                    let side = if name.starts_with("tuple_left_") {
                        "left"
                    } else {
                        "right"
                    };
                    let t = crate::semantics::evaluate(
                        self.e,
                        &json!({"method":"component","left":t,"name":side,"internal":true,"null":self.null}),
                    )?;
                    return self.narrow(t.as_str().unwrap_or(&fallback), &fallback);
                }
                if name == "tuple" {
                    let mut product = "1".to_owned();
                    if let Some(fields) = n["named_fields"].as_array() {
                        let mut inferred = Vec::new();
                        for field in fields {
                            let dtype =
                                self.eval(field["value"].as_u64().unwrap() as usize, w, depth + 1)?;
                            product = if inferred.is_empty() {
                                dtype.clone()
                            } else {
                                self.product(&product, &dtype)?
                            };
                            inferred.push(json!({"name":field["name"], "type":dtype}));
                        }
                        return Ok(crate::semantics::evaluate(self.e, &json!({"method":"named_product", "left":product, "fields":inferred, "null":self.null}))?["type"].as_str().unwrap_or(&fallback).into());
                    }
                    for (i, arg) in args.iter().enumerate() {
                        let dtype = self.eval(*arg, w, depth + 1)?;
                        product = if i == 0 {
                            dtype
                        } else {
                            self.product(&product, &dtype)?
                        };
                    }
                    return Ok(product);
                }
                let mut nullable = false;
                for arg in args {
                    let t = self.eval(arg, w, depth + 1)?;
                    nullable |= !self.e.disjoint(&t, self.null)?;
                }
                let mut t = self.clean(&fallback)?;
                if nullable {
                    t = self.union(&t, self.null)?;
                }
                Ok(t)
            }
            "binary" => {
                let a = self.eval(child("left"), w, depth + 1)?;
                let b = self.eval(child("right"), w, depth + 1)?;
                let mut t = self.clean(&fallback)?;
                if !self.e.disjoint(&a, self.null)? || !self.e.disjoint(&b, self.null)? {
                    t = self.union(&t, self.null)?;
                }
                Ok(t)
            }
            _ => Ok(fallback),
        }
    }
}
pub(crate) fn result(
    id: usize,
    fallback: &str,
    parents: &[crate::metric_operation::Operand],
    source: crate::sources::Id,
    semantics: &Value,
) -> Result<String> {
    let mut types = HashMap::new();
    let mut metrics = Vec::new();
    fn collect(
        m: std::rc::Rc<Metric>,
        types: &mut HashMap<usize, String>,
        seen: &mut HashSet<u64>,
        metrics: &mut Vec<std::rc::Rc<Metric>>,
    ) -> Result<()> {
        if !seen.insert(m.id) {
            return Ok(());
        }
        for id in &m.parents {
            collect(crate::catalog::metric_data(*id)?, types, seen, metrics)?;
        }
        if let Some(id) = m.formula.or(m.expression) {
            types.insert(id, m.returns.clone());
        }
        metrics.push(m);
        Ok(())
    }
    let mut seen = HashSet::new();
    for p in parents {
        if let Some(id) = p.id {
            collect(
                crate::catalog::metric_data(id)?,
                &mut types,
                &mut seen,
                &mut metrics,
            )?;
        }
    }
    types.insert(id, fallback.into());
    let expressions: Vec<_> = types.keys().copied().collect();
    let keys = crate::arena::keys(&expressions.iter().map(|id| json!(id)).collect::<Vec<_>>())?;
    let mut by_key = HashMap::<String, Vec<usize>>::new();
    for (id, key) in expressions.into_iter().zip(keys) {
        by_key
            .entry(key.as_str().ok_or("missing inference value key")?.into())
            .or_default()
            .push(id);
    }
    let mut guards = HashMap::<usize, [Vec<(usize, String, bool)>; 2]>::new();
    for metric in metrics {
        let Some(id) = metric.formula.or(metric.expression) else {
            continue;
        };
        for (branch, constraints) in [
            (0, &metric.false_refinements),
            (1, &metric.true_refinements),
        ] {
            for constraint in constraints {
                for value in by_key.get(&constraint.target).into_iter().flatten() {
                    guards.entry(id).or_default()[branch].push((
                        *value,
                        constraint.subtype.clone(),
                        constraint.preserve_null,
                    ));
                }
            }
        }
    }
    crate::context::with(|c| {
        let catalog = c.catalog.borrow();
        let mut source_id = source;
        let mut seen = HashSet::new();
        let plan = loop {
            if !seen.insert(source_id) {
                return Err("cyclic inference source".to_owned());
            }
            let record = catalog.sources.get(source_id)?;
            if record.data.tag != "group" {
                if let Some(input) = record.input {
                    source_id = input;
                    continue;
                }
            }
            break record.data.id;
        };
        let scenarios = plan
            .map(|p| worlds(p as usize, &catalog.plans, World::default(), 0))
            .unwrap_or_else(|| vec![World::default()]);
        crate::sets::with_engine(|e| {
            let mut a = Analysis {
                e,
                null: semantics["null"].as_str().ok_or("missing Null")?,
                builtins: &semantics["builtins"],
                plans: &catalog.plans,
                types,
                guards,
                cache: HashMap::new(),
            };
            let mut out = "0".to_owned();
            for w in scenarios {
                let t = a.eval(id, &w, 0)?;
                out = a.union(&out, &t)?;
            }
            Ok(out)
        })
    })
}

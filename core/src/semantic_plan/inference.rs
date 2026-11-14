//! Interpret formulas over declared source alternatives and branch conditions.
//! Unknown facts retain their declared types; only reachable values contribute.
use crate::formula::{Expression as E, Operator as O};
use crate::sets::Engine;
use crate::temporal::Builtins;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
type Result<T> = std::result::Result<T, crate::CoreError>;
/// Indices are local to this analysis. They never identify stored cells.
pub(crate) type Node = E<usize, usize, ()>;
#[derive(Clone, Default)]
pub(crate) struct Field {
    pub name: String,
    pub dtype: Option<String>,
    pub nullable: bool,
    pub formula: Option<usize>,
}
#[derive(Clone, Default)]
pub(crate) struct Plan {
    pub tag: String,
    pub variants: Vec<BTreeMap<String, String>>,
    pub branches: Vec<usize>,
    pub input: Option<usize>,
    pub schema: Vec<Field>,
}
pub(crate) type GuardBranches = [Vec<(usize, String, bool)>; 2];
/// Typed read-only input boundary. No catalog, Arena, bindings or JSON replay.
pub(crate) trait Provider {
    fn node(&self, id: usize) -> Result<Option<Node>>;
    fn alias(&self, _id: usize) -> Option<usize> {
        None
    }
    fn dtype(&self, id: usize) -> Option<&str>;
    fn guards(&self, id: usize) -> GuardBranches;
    fn plan(&self, id: usize) -> Result<Option<Plan>>;
}
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct World {
    choices: BTreeMap<usize, usize>,
    fields: BTreeMap<(usize, String), String>,
    facts: BTreeMap<usize, String>,
}
fn worlds(plan: usize, provider: &impl Provider, world: World, depth: usize) -> Result<Vec<World>> {
    if depth > 64 {
        return Ok(vec![world]);
    }
    let Some(p) = provider.plan(plan)? else {
        return Ok(vec![world]);
    };
    if !p.variants.is_empty() {
        return Ok(p
            .variants
            .iter()
            .map(|variant| {
                let mut w = world.clone();
                for (name, dtype) in variant {
                    w.fields.insert((plan, name.clone()), dtype.clone());
                }
                w
            })
            .collect());
    }
    if p.tag == "union" {
        let mut result = Vec::new();
        for (i, branch) in p.branches.iter().enumerate() {
            let mut w = world.clone();
            w.choices.insert(plan, i);
            result.extend(worlds(*branch, provider, w, depth + 1)?);
        }
        return Ok(result);
    }
    // Grouped values describe whole groups, not individual input alternatives.
    if matches!(p.tag.as_str(), "project" | "filter") {
        if let Some(input) = p.input {
            return worlds(input, provider, world, depth + 1);
        }
    }
    Ok(vec![world])
}
struct Analysis<'a, P> {
    e: &'a mut Engine,
    null: &'a str,
    builtins: &'a crate::temporal::Types,
    provider: &'a P,
    cache: HashMap<(usize, World), String>,
}
impl<P: Provider> Analysis<'_, P> {
    fn clean(&mut self, t: &str) -> Result<String> {
        crate::set_ops::nonnull(self.e, t, self.null)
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
        crate::set_ops::product(self.e, left, right)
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
                    let t = self.physical(part)?;
                    out = self.e.combine(&n.tag, &out, &t)?;
                }
                Ok(out)
            }
            "not" => {
                let parent = self.e.node(&n.parent)?;
                if parent.tag == "atom" && !self.builtins.0.values().any(|v| v == &n.parent) {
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
                if self.builtins.0.values().any(|v| v == dtype) {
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
                Ok(self.builtins.get(carrier)?.into())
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
        crate::membership::literal(self.e, value, self.builtins.get(carrier)?)
    }
    fn field(&mut self, plan: usize, name: &str, w: &World, depth: usize) -> Result<String> {
        if let Some(t) = w.fields.get(&(plan, name.into())) {
            return Ok(t.clone());
        }
        let Some(p) = self.provider.plan(plan)? else {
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
        if let Some(id) = c.formula {
            let n = self.provider.node(id)?;
            if !matches!(&n, Some(E::Field { plan: p, name: n, .. }) if *p == plan && n == name) {
                return self.eval(id, w, depth + 1);
            }
        }
        let mut t = c.dtype.clone().unwrap_or_else(|| "1".into());
        if c.nullable {
            t = self.union(&t, self.null)?;
        }
        Ok(t)
    }
    fn assume(&mut self, id: usize, truth: bool, w: &mut World, depth: usize) -> Result<()> {
        {
            let branches = self.provider.guards(id);
            for (value, target, preserve_null) in &branches[usize::from(truth)] {
                let actual = self.eval(*value, w, depth + 1)?;
                let mut narrowed = self.e.combine("intersection", &actual, target)?;
                if *preserve_null && !self.e.disjoint(&actual, self.null)? {
                    narrowed = self.union(&narrowed, self.null)?;
                }
                w.facts.insert(*value, narrowed);
            }
        }
        if let Some(alias) = self.provider.alias(id) {
            return self.assume(alias, truth, w, depth + 1);
        }
        let Some(n) = self.provider.node(id)? else {
            return Ok(());
        };
        match &n {
            E::NullCheck { value, meta, .. } => {
                let id = *value;
                let t = self.eval(id, w, depth + 1)?;
                let t = if truth == (meta.negated.unwrap_or(false)) {
                    self.clean(&t)?
                } else {
                    self.null.into()
                };
                w.facts.insert(id, t);
            }
            E::Boolean {
                left,
                right,
                operator,
                ..
            } if (*operator == O::And && truth) || (*operator == O::Or && !truth) => {
                self.assume(*left, truth, w, depth + 1)?;
                self.assume(*right, truth, w, depth + 1)?;
            }
            E::Unary {
                operand,
                operator: O::Not,
                ..
            } => self.assume(*operand, !truth, w, depth + 1)?,
            E::Compare {
                left,
                right,
                operator,
                ..
            } => {
                let left = *left;
                let right = *right;
                let a = self.eval(left, w, depth + 1)?;
                let b = self.eval(right, w, depth + 1)?;
                if truth {
                    w.facts.insert(left, self.clean(&a)?);
                    w.facts.insert(right, self.clean(&b)?);
                    if *operator == O::Equal && !self.e.disjoint(&a, &b)? {
                        let t = self.e.combine("intersection", &a, &b)?;
                        w.facts.insert(left, t);
                    }
                }
                if *operator == O::Equal && !truth && self.e.node(&b)?.tag == "literal" {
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
        let fallback = self.provider.dtype(id).unwrap_or("1").to_owned();
        if depth > 100 {
            return Ok(fallback);
        }
        if let Some(alias) = self.provider.alias(id) {
            let t = self.eval(alias, w, depth + 1)?;
            return self.narrow(&t, &fallback);
        }
        let Some(n) = self.provider.node(id)? else {
            return Ok(fallback);
        };
        match &n {
            E::Literal { value, .. } => {
                let declared = self.clean(&fallback)?;
                let node = self.e.node(&declared)?;
                if node.tag == "atom" {
                    if !node.singleton.is_null() && node.singleton == *value {
                        return Ok(declared);
                    }
                    return crate::membership::literal(self.e, value, &declared);
                }
                self.literal(value)
            }
            E::Null { .. } => Ok(self.null.into()),
            E::Field { plan, name, .. } => {
                let t = self.field(*plan, name.as_str(), w, depth + 1)?;
                // A filtered view can narrow a field while retaining its formula.
                self.narrow(&t, &fallback)
            }
            E::NullCheck { value, meta, .. } => {
                let t = self.eval(*value, w, depth + 1)?;
                let yes = !self.e.disjoint(&t, self.null)?;
                let nonnull = self.clean(&t)?;
                let no = !self.e.is_empty(&nonnull)?;
                let mut out = "0".to_owned();
                for (possible, value) in [
                    (yes, !meta.negated.unwrap_or(false)),
                    (no, meta.negated.unwrap_or(false)),
                ] {
                    if possible {
                        let v = self.literal(&json!(value))?;
                        out = self.union(&out, &v)?;
                    }
                }
                Ok(out)
            }
            E::Compare {
                left,
                right,
                operator,
                ..
            } => {
                let a = self.eval(*left, w, depth + 1)?;
                let b = self.eval(*right, w, depth + 1)?;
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
                    out = if (*operator == O::Equal && disjoint)
                        || (*operator == O::NotEqual && same)
                    {
                        self.literal(&json!(false))?
                    } else if (*operator == O::Equal && same)
                        || (*operator == O::NotEqual && disjoint)
                    {
                        self.literal(&json!(true))?
                    } else {
                        self.builtins.get("Bool")?.into()
                    };
                }
                if !self.e.disjoint(&a, self.null)? || !self.e.disjoint(&b, self.null)? {
                    out = self.union(&out, self.null)?;
                }
                Ok(out)
            }
            E::Boolean {
                left,
                right,
                operator,
                ..
            } => {
                let a = self.eval(*left, w, depth + 1)?;
                let b = self.eval(*right, w, depth + 1)?;
                let mut out = "0".to_owned();
                for av in [Some(false), Some(true), None] {
                    for bv in [Some(false), Some(true), None] {
                        let at = self.literal(&json!(av))?;
                        let bt = self.literal(&json!(bv))?;
                        if self.e.disjoint(&a, &at)? || self.e.disjoint(&b, &bt)? {
                            continue;
                        }
                        let v = if *operator == O::And {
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
            E::Unary {
                operand,
                operator: O::Not,
                ..
            } => {
                let input = self.eval(*operand, w, depth + 1)?;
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
            E::Case {
                branches,
                default: default_value,
                ..
            } => {
                let mut remaining = w.clone();
                let mut out = "0".to_owned();
                let mut default = true;
                for branch in branches {
                    let condition = branch.when;
                    let t = self.eval(condition, &remaining, depth + 1)?;
                    if self.truth(&t, true)? {
                        let mut yes = remaining.clone();
                        self.assume(condition, true, &mut yes, depth + 1)?;
                        let v = self.eval(branch.then_value, &yes, depth + 1)?;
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
                    let v = self.eval(*default_value, &remaining, depth + 1)?;
                    out = self.union(&out, &v)?;
                }
                Ok(out)
            }
            E::Coalesce { arguments, .. } => {
                let mut out = "0".to_owned();
                let mut missing = true;
                for arg in arguments {
                    if !missing {
                        break;
                    }
                    let t = self.eval(*arg, w, depth + 1)?;
                    let clean = self.clean(&t)?;
                    out = self.union(&out, &clean)?;
                    missing = !self.e.disjoint(&t, self.null)?;
                }
                if missing {
                    out = self.union(&out, self.null)?;
                }
                Ok(out)
            }
            E::Call {
                name,
                arguments: args,
                meta,
                ..
            } => {
                let name = name.as_str();
                if name.starts_with("tuple_left_") || name.starts_with("tuple_right_") {
                    let t = self.eval(
                        *args
                            .first()
                            .ok_or("tuple projection requires an argument")?,
                        w,
                        depth + 1,
                    )?;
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
                    if let Some(fields) = &meta.named_fields {
                        let mut inferred = Vec::new();
                        for field in fields {
                            let dtype = self.eval(field.value, w, depth + 1)?;
                            product = if inferred.is_empty() {
                                dtype.clone()
                            } else {
                                self.product(&product, &dtype)?
                            };
                            inferred.push(json!({"name":field.name, "type":dtype}));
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
                    let t = self.eval(*arg, w, depth + 1)?;
                    nullable |= !self.e.disjoint(&t, self.null)?;
                }
                let mut t = self.clean(&fallback)?;
                if nullable {
                    t = self.union(&t, self.null)?;
                }
                Ok(t)
            }
            E::Binary { left, right, .. } => {
                let a = self.eval(*left, w, depth + 1)?;
                let b = self.eval(*right, w, depth + 1)?;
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
    e: &mut Engine,
    id: usize,
    provider: &impl Provider,
    source_plan: Option<usize>,
    builtins: &crate::temporal::Types,
) -> Result<String> {
    let null = builtins.get("Null")?;
    let scenarios = source_plan
        .map(|p| worlds(p, provider, World::default(), 0))
        .transpose()?
        .unwrap_or_else(|| vec![World::default()]);
    let mut analysis = Analysis {
        e,
        null,
        builtins,
        provider,
        cache: HashMap::new(),
    };
    let mut out = "0".to_owned();
    for world in scenarios {
        let t = analysis.eval(id, &world, 0)?;
        out = analysis.union(&out, &t)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::Metadata;
    #[derive(Default)]
    struct Inputs {
        nodes: HashMap<usize, Node>,
        types: HashMap<usize, String>,
        plans: HashMap<usize, Plan>,
        guards: HashMap<usize, GuardBranches>,
    }
    impl Provider for Inputs {
        fn node(&self, id: usize) -> Result<Option<Node>> {
            Ok(self.nodes.get(&id).cloned())
        }
        fn dtype(&self, id: usize) -> Option<&str> {
            self.types.get(&id).map(String::as_str)
        }
        fn guards(&self, id: usize) -> GuardBranches {
            self.guards.get(&id).cloned().unwrap_or_default()
        }
        fn plan(&self, id: usize) -> Result<Option<Plan>> {
            Ok(self.plans.get(&id).cloned())
        }
    }
    fn setup() -> (Engine, crate::temporal::Types) {
        let mut e = Engine::default();
        for node in json!([
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"string","tag":"atom","name":"String","primitive":"string"},
            {"key":"bool","tag":"atom","name":"Bool","primitive":"boolean"},
            {"key":"null","tag":"atom","name":"Null","primitive":"null"}
        ])
        .as_array()
        .unwrap()
        {
            e.insert(serde_json::from_value(node.clone()).unwrap())
                .unwrap();
        }
        (
            e,
            crate::temporal::Types(BTreeMap::from([
                ("Number".into(), "number".into()),
                ("String".into(), "string".into()),
                ("Bool".into(), "bool".into()),
                ("Null".into(), "null".into()),
            ])),
        )
    }
    fn literal(value: Value) -> Node {
        E::Literal {
            meta: Metadata::default(),
            value,
        }
    }
    fn coalesce(arguments: Vec<usize>) -> Node {
        E::Coalesce {
            meta: Metadata::default(),
            arguments,
        }
    }
    fn equivalent(e: &mut Engine, a: &str, b: &str) {
        assert!(
            e.subtype(a, b).unwrap() && e.subtype(b, a).unwrap(),
            "{a} != {b}"
        );
    }
    #[test]
    fn ordered_fallback_keeps_false_zero_empty_string_and_only_reachable_types() {
        let (mut e, types) = setup();
        for value in [json!(false), json!(0), json!("")] {
            for shift in [0, 500] {
                let i = |n: usize| n + shift;
                let inputs = Inputs {
                    nodes: HashMap::from([
                        (i(0), literal(Value::Null)),
                        (i(1), literal(value.clone())),
                        (i(2), literal(json!("unreachable"))),
                        (i(3), coalesce(vec![i(0), i(1), i(2)])),
                    ]),
                    ..Default::default()
                };
                let actual = result(&mut e, i(3), &inputs, None, &types).unwrap();
                let carrier = types
                    .get(if value.is_boolean() {
                        "Bool"
                    } else if value.is_number() {
                        "Number"
                    } else {
                        "String"
                    })
                    .unwrap();
                let expected = crate::membership::literal(&mut e, &value, carrier).unwrap();
                equivalent(&mut e, &actual, &expected);
            }
        }
        let inputs = Inputs {
            nodes: HashMap::from([(0, literal(Value::Null)), (1, coalesce(vec![0, 0]))]),
            ..Default::default()
        };
        let actual = result(&mut e, 1, &inputs, None, &types).unwrap();
        equivalent(&mut e, &actual, "null");
    }
    #[test]
    fn declared_source_worlds_preserve_correlated_missing_fields() {
        let (mut e, types) = setup();
        let optional = e.combine("union", "number", "null").unwrap();
        let mut inputs = Inputs::default();
        for (id, name) in [(0, "left"), (1, "right")] {
            inputs.nodes.insert(
                id,
                E::Field {
                    meta: Metadata::default(),
                    plan: 7,
                    name: name.into(),
                },
            );
            inputs.types.insert(id, optional.clone());
        }
        inputs.nodes.insert(2, coalesce(vec![0, 1]));
        inputs.plans.insert(
            7,
            Plan {
                variants: vec![
                    BTreeMap::from([
                        ("left".into(), "number".into()),
                        ("right".into(), "null".into()),
                    ]),
                    BTreeMap::from([
                        ("left".into(), "null".into()),
                        ("right".into(), "number".into()),
                    ]),
                ],
                ..Default::default()
            },
        );
        let actual = result(&mut e, 2, &inputs, Some(7), &types).unwrap();
        equivalent(&mut e, &actual, "number");
        // The same field contracts without the declared correlation retain Null.
        inputs.plans.clear();
        let actual = result(&mut e, 2, &inputs, None, &types).unwrap();
        equivalent(&mut e, &actual, &optional);
    }
    #[test]
    fn existing_case_guard_assumptions_and_unknown_default_feed_coalesce() {
        let (mut e, types) = setup();
        let optional = e.combine("union", "number", "null").unwrap();
        let mut inputs = Inputs::default();
        inputs.types.insert(0, optional.clone());
        inputs.nodes.insert(
            1,
            E::NullCheck {
                meta: Metadata {
                    negated: Some(true),
                    ..Default::default()
                },
                value: 0,
            },
        );
        inputs.nodes.insert(2, literal(json!(0)));
        inputs.nodes.insert(
            3,
            E::Case {
                meta: Metadata::default(),
                branches: vec![crate::formula::Branch {
                    when: 1,
                    then_value: 0,
                }],
                default: 2,
            },
        );
        inputs.nodes.insert(4, coalesce(vec![3, 0]));
        let actual = result(&mut e, 4, &inputs, None, &types).unwrap();
        equivalent(&mut e, &actual, "number");
        // A nullable condition leaves the ELSE reachable, including its Null.
        inputs
            .types
            .insert(1, e.combine("union", "bool", "null").unwrap());
        inputs.nodes.remove(&1);
        inputs.nodes.insert(
            3,
            E::Case {
                meta: Metadata::default(),
                branches: vec![crate::formula::Branch {
                    when: 1,
                    then_value: 2,
                }],
                default: 0,
            },
        );
        let actual = result(&mut e, 4, &inputs, None, &types).unwrap();
        equivalent(&mut e, &actual, &optional);
    }
}

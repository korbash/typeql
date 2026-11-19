//! Interpret formulas over declared source alternatives and branch conditions.
//! Unknown facts retain their declared types; only reachable values contribute.
use crate::formula::{Expression as E, Operator as O};
use crate::semantic_plan::Type;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
type Result<T> = std::result::Result<T, crate::CoreError>;
/// Indices are local to this analysis. They never identify stored cells.
pub(crate) type Node = E<usize, usize, ()>;
#[derive(Clone, Default)]
pub(crate) struct Field {
    pub name: String,
    pub dtype: Option<Type>,
    pub nullable: bool,
    pub formula: Option<usize>,
}
#[derive(Clone, Default)]
pub(crate) struct Plan {
    pub tag: String,
    pub branches: Vec<usize>,
    pub input: Option<usize>,
    pub schema: Vec<Field>,
}
pub(crate) type GuardBranches = [Vec<(usize, Type, bool)>; 2];
/// Typed read-only input boundary. No catalog, Arena, bindings or JSON replay.
pub(crate) trait Provider {
    fn node(&self, id: usize) -> Result<Option<Node>>;
    fn alias(&self, _id: usize) -> Option<usize> {
        None
    }
    fn dtype(&self, id: usize) -> Option<&Type>;
    fn guards(&self, id: usize) -> GuardBranches;
    fn plan(&self, id: usize) -> Result<Option<Plan>>;
}
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct World {
    choices: BTreeMap<usize, usize>,
    fields: BTreeMap<(usize, String), Type>,
    facts: BTreeMap<usize, Type>,
}
fn worlds(plan: usize, provider: &impl Provider, world: World, depth: usize) -> Result<Vec<World>> {
    if depth > 64 {
        return Ok(vec![world]);
    }
    let Some(p) = provider.plan(plan)? else {
        return Ok(vec![world]);
    };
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
    null: &'a Type,
    builtins: &'a BTreeMap<String, Type>,
    provider: &'a P,
    cache: HashMap<(usize, World), Type>,
}
impl<P: Provider> Analysis<'_, P> {
    fn builtin(&self, name: &str) -> Result<&Type> {
        self.builtins
            .get(name)
            .ok_or_else(|| format!("missing builtin dimension {name}").into())
    }
    fn clean(&mut self, t: &Type) -> Result<Type> {
        t.without_null(self.null)
    }
    fn union(&mut self, a: &Type, b: &Type) -> Result<Type> {
        a.union(b)
    }
    // A nominal as_type changes a value's meaning while preserving its
    // formula and nullability. Source alternatives narrow its presence, not
    // the identity of the explicitly selected target dimension.
    fn narrow(&mut self, value: &Type, declared: &Type) -> Result<Type> {
        if value.subtype(declared)? {
            return Ok(value.clone());
        }
        if declared.subtype(value)? {
            return Ok(declared.clone());
        }
        let actual = self.clean(value)?;
        let target = self.clean(declared)?;
        if !actual.is_empty()? && !target.is_empty()? && actual.disjoint(&target)? {
            return if value.disjoint(self.null)? {
                Ok(target)
            } else {
                self.union(&target, self.null)
            };
        }
        value.intersection(declared)
    }
    fn product(&mut self, left: &Type, right: &Type) -> Result<Type> {
        Ok(left.product(right))
    }
    // Comparisons operate on stored values. Different nominal dimensions can
    // use the same string IDs, so their set disjointness cannot prove that a
    // SQL comparison is false.
    fn physical(&mut self, dtype: &Type) -> Result<Type> {
        let n = dtype.node();
        match n.tag.as_str() {
            "literal" => self.literal(&n.value),
            "union" | "intersection" => {
                let mut out = if n.tag == "union" {
                    Type::empty()
                } else {
                    Type::any()
                };
                for part in &n.parts {
                    let t = self.physical(part)?;
                    out = if n.tag == "union" {
                        out.union(&t)?
                    } else {
                        out.intersection(&t)?
                    };
                }
                Ok(out)
            }
            "not" => {
                let parent = n.parent.node();
                if parent.tag == "atom" && !self.builtins.values().any(|v| v == &n.parent) {
                    return Ok(Type::any());
                }
                let t = self.physical(&n.parent)?;
                if t.tag() == "any" {
                    Ok(Type::any())
                } else {
                    Ok(t.negate())
                }
            }
            "refinement" => {
                let parent = self.physical(&n.parent)?;
                if parent == n.parent && (!n.predicate.is_empty() || !n.temporal.is_empty()) {
                    Ok(dtype.clone())
                } else {
                    Ok(parent)
                }
            }
            "atom" => {
                if !n.singleton.is_null() {
                    return self.literal(&n.singleton);
                }
                if self.builtins.values().any(|v| v == dtype) {
                    return Ok(dtype.clone());
                }
                let carrier = match dtype.storage_kind()?.as_str() {
                    "string" => "String",
                    "number" => "Number",
                    "boolean" => "Bool",
                    "datetime" => "Time",
                    "date" => "Day",
                    "null" => "Null",
                    _ => return Ok(Type::any()),
                };
                Ok(self.builtin(carrier)?.clone())
            }
            "product" => Ok(Type::any()),
            _ => Ok(dtype.clone()),
        }
    }
    fn literal(&mut self, value: &Value) -> Result<Type> {
        let carrier = match value {
            Value::Null => return Ok(self.null.clone()),
            Value::Bool(_) => "Bool",
            Value::Number(_) => "Number",
            Value::String(_) => "String",
            _ => return Ok(Type::any()),
        };
        self.builtin(carrier)?.literal(value)
    }
    fn field(&mut self, plan: usize, name: &str, w: &World, depth: usize) -> Result<Type> {
        if let Some(t) = w.fields.get(&(plan, name.into())) {
            return Ok(t.clone());
        }
        let Some(p) = self.provider.plan(plan)? else {
            return Ok(Type::any());
        };
        if p.tag == "union" {
            let branches: Vec<_> = if let Some(i) = w.choices.get(&plan) {
                p.branches.get(*i).copied().into_iter().collect()
            } else {
                p.branches
            };
            let mut t = Type::empty();
            for branch in branches {
                let v = self.field(branch, name, w, depth + 1)?;
                t = self.union(&t, &v)?;
            }
            return Ok(t);
        }
        let Some(c) = p.schema.iter().find(|c| c.name == name) else {
            return Ok(self.null.clone());
        };
        if let Some(id) = c.formula {
            let n = self.provider.node(id)?;
            if !matches!(&n, Some(E::Field { plan: p, name: n, .. }) if *p == plan && n == name) {
                return self.eval(id, w, depth + 1);
            }
        }
        let mut t = c.dtype.clone().unwrap_or_else(|| Type::any());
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
                let mut narrowed = actual.intersection(target)?;
                if *preserve_null && !actual.disjoint(self.null)? {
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
                    self.null.clone()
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
                    if *operator == O::Equal && !a.disjoint(&b)? {
                        let t = a.intersection(&b)?;
                        w.facts.insert(left, t);
                    }
                }
                if *operator == O::Equal && !truth && b.node().tag == "literal" {
                    let not_b = b.negate();
                    w.facts.insert(left, a.intersection(&not_b)?);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn truth(&mut self, t: &Type, value: bool) -> Result<bool> {
        let literal = self.literal(&json!(value))?;
        Ok(!t.disjoint(&literal)?)
    }
    fn eval(&mut self, id: usize, w: &World, depth: usize) -> Result<Type> {
        let key = (id, w.clone());
        if let Some(t) = self.cache.get(&key) {
            return Ok(t.clone());
        }
        let t = self.eval_uncached(id, w, depth)?;
        self.cache.insert(key, t.clone());
        Ok(t)
    }
    fn eval_uncached(&mut self, id: usize, w: &World, depth: usize) -> Result<Type> {
        if let Some(t) = w.facts.get(&id) {
            return Ok(t.clone());
        }
        let fallback = self.provider.dtype(id).cloned().unwrap_or_else(Type::any);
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
                let node = declared.node();
                if node.tag == "atom" {
                    if !node.singleton.is_null() && node.singleton == *value {
                        return Ok(declared);
                    }
                    return declared.literal(value);
                }
                self.literal(value)
            }
            E::Null { .. } => Ok(self.null.clone()),
            E::Field { plan, name, .. } => {
                let t = self.field(*plan, name.as_str(), w, depth + 1)?;
                // A filtered view can narrow a field while retaining its formula.
                self.narrow(&t, &fallback)
            }
            E::NullCheck { value, meta, .. } => {
                let t = self.eval(*value, w, depth + 1)?;
                let yes = !t.disjoint(self.null)?;
                let nonnull = self.clean(&t)?;
                let no = !nonnull.is_empty()?;
                let mut out = Type::empty();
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
                let mut out = Type::empty();
                if !ac.is_empty()? && !bc.is_empty()? {
                    let pa = self.physical(&ac)?;
                    let pb = self.physical(&bc)?;
                    let disjoint = pa.disjoint(&pb)?;
                    let same = pa.subtype(&pb)?
                        && pb.subtype(&pa)?
                        && (pa.node().tag == "literal" || pb.node().tag == "literal");
                    out = if (*operator == O::Equal && disjoint)
                        || (*operator == O::NotEqual && same)
                    {
                        self.literal(&json!(false))?
                    } else if (*operator == O::Equal && same)
                        || (*operator == O::NotEqual && disjoint)
                    {
                        self.literal(&json!(true))?
                    } else {
                        self.builtin("Bool")?.clone()
                    };
                }
                if !a.disjoint(self.null)? || !b.disjoint(self.null)? {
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
                let mut out = Type::empty();
                for av in [Some(false), Some(true), None] {
                    for bv in [Some(false), Some(true), None] {
                        let at = self.literal(&json!(av))?;
                        let bt = self.literal(&json!(bv))?;
                        if a.disjoint(&at)? || b.disjoint(&bt)? {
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
                let mut out = Type::empty();
                for v in [false, true] {
                    if self.truth(&input, v)? {
                        let t = self.literal(&json!(!v))?;
                        out = self.union(&out, &t)?;
                    }
                }
                if !input.disjoint(self.null)? {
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
                let mut out = Type::empty();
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
                    if !self.truth(&t, false)? && t.disjoint(self.null)? {
                        default = false;
                        break;
                    }
                    // CASE ELSE includes UNKNOWN; false-only refinements are valid
                    // only when the condition itself cannot be NULL.
                    if t.disjoint(self.null)? {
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
                let mut out = Type::empty();
                let mut missing = true;
                for arg in arguments {
                    if !missing {
                        break;
                    }
                    let t = self.eval(*arg, w, depth + 1)?;
                    let clean = self.clean(&t)?;
                    out = self.union(&out, &clean)?;
                    missing = !t.disjoint(self.null)?;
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
                    let t = t.component(side, true, self.null)?;
                    return self.narrow(t.as_ref().unwrap_or(&fallback), &fallback);
                }
                if name == "tuple" {
                    let mut product = Type::any();
                    if let Some(fields) = &meta.named_fields {
                        let mut inferred = Vec::new();
                        for field in fields {
                            let dtype = self.eval(field.value, w, depth + 1)?;
                            product = if inferred.is_empty() {
                                dtype.clone()
                            } else {
                                self.product(&product, &dtype)?
                            };
                            inferred.push((field.name.clone(), dtype));
                        }
                        return product.named_product(&inferred);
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
                    nullable |= !t.disjoint(self.null)?;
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
                if !a.disjoint(self.null)? || !b.disjoint(self.null)? {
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
    provider: &impl Provider,
    source_plan: Option<usize>,
    builtins: &BTreeMap<String, Type>,
) -> Result<Type> {
    let null = builtins.get("Null").ok_or("missing Null type")?;
    let scenarios = source_plan
        .map(|p| worlds(p, provider, World::default(), 0))
        .transpose()?
        .unwrap_or_else(|| vec![World::default()]);
    let mut analysis = Analysis {
        null,
        builtins,
        provider,
        cache: HashMap::new(),
    };
    let mut out = Type::empty();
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
        types: HashMap<usize, Type>,
        plans: HashMap<usize, Plan>,
        guards: HashMap<usize, GuardBranches>,
    }
    impl Provider for Inputs {
        fn node(&self, id: usize) -> Result<Option<Node>> {
            Ok(self.nodes.get(&id).cloned())
        }
        fn dtype(&self, id: usize) -> Option<&Type> {
            self.types.get(&id)
        }
        fn guards(&self, id: usize) -> GuardBranches {
            self.guards.get(&id).cloned().unwrap_or_default()
        }
        fn plan(&self, id: usize) -> Result<Option<Plan>> {
            Ok(self.plans.get(&id).cloned())
        }
    }
    fn setup() -> BTreeMap<String, Type> {
        use crate::semantic_plan::identity::BuiltinKind::*;
        [Number, String, Bool, Null]
            .into_iter()
            .map(|kind| (kind.name().into(), Type::builtin(kind)))
            .collect()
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
    fn equivalent(a: &Type, b: &Type) {
        assert!(
            a.subtype(b).unwrap() && b.subtype(a).unwrap(),
            "{a:?} != {b:?}"
        );
    }
    #[test]
    fn ordered_fallback_keeps_false_zero_empty_string_and_only_reachable_types() {
        let types = setup();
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
                let actual = result(i(3), &inputs, None, &types).unwrap();
                let carrier = types
                    .get(if value.is_boolean() {
                        "Bool"
                    } else if value.is_number() {
                        "Number"
                    } else {
                        "String"
                    })
                    .unwrap();
                let expected = carrier.literal(&value).unwrap();
                equivalent(&actual, &expected);
            }
        }
        let inputs = Inputs {
            nodes: HashMap::from([(0, literal(Value::Null)), (1, coalesce(vec![0, 0]))]),
            ..Default::default()
        };
        let actual = result(1, &inputs, None, &types).unwrap();
        equivalent(&actual, &types["Null"]);
    }
    #[test]
    fn existing_case_guard_assumptions_and_unknown_default_feed_coalesce() {
        let types = setup();
        let optional = types["Number"].union(&types["Null"]).unwrap();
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
        let actual = result(4, &inputs, None, &types).unwrap();
        equivalent(&actual, &types["Number"]);
        // A nullable condition leaves the ELSE reachable, including its Null.
        inputs
            .types
            .insert(1, types["Bool"].union(&types["Null"]).unwrap());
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
        let actual = result(4, &inputs, None, &types).unwrap();
        equivalent(&actual, &optional);
    }
}

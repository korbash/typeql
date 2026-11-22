//! Infer scalar formula types using the conditions of reachable branches.
//! Unknown facts retain their declared types; only reachable values contribute.
use crate::datum::Datum;
use crate::formula::ExpressionKind;
use crate::formula::{Expression as E, Operator as O};
use crate::semantic_plan::Type;
use std::collections::{BTreeMap, HashMap};
type Result<T> = std::result::Result<T, crate::CoreError>;
/// Indices are local to this analysis. They never identify stored cells.
pub(crate) type Node = E<usize, usize, ()>;
#[derive(Default)]
pub(super) struct Inputs {
    pub(super) nodes: HashMap<usize, Node>,
    pub(super) aliases: HashMap<usize, usize>,
    pub(super) types: HashMap<usize, Type>,
}
type Assumptions = BTreeMap<usize, Type>;

struct Analysis<'a> {
    null: &'a Type,
    builtins: &'a crate::temporal::Types,
    inputs: &'a Inputs,
    cache: HashMap<(usize, Assumptions), Type>,
}
impl Analysis<'_> {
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
    // Physical types can show that two carriers differ. Equal carriers alone
    // cannot prove equality across nominal fact domains.
    fn physical(&mut self, dtype: &Type) -> Result<Type> {
        use crate::sets::Node as Set;
        if let Some(parent) = dtype.refinement_parent() {
            let physical = self.physical(parent)?;
            return Ok(if &physical == parent && dtype.predicate().is_some() {
                dtype.clone()
            } else {
                physical
            });
        }
        if dtype.is_unit_carrier() {
            return Ok(self.builtin("Unit")?.clone());
        }
        match dtype.set_node() {
            Some(Set::Literal { value, .. }) => self.literal(value),
            Some(node @ (Set::Union { parts } | Set::Intersection { parts })) => {
                let union = matches!(node, Set::Union { .. });
                let mut out = if union { Type::empty() } else { Type::any() };
                for part in parts {
                    let t = self.physical(part)?;
                    out = if union {
                        out.union(&t)?
                    } else {
                        out.intersection(&t)?
                    };
                }
                Ok(out)
            }
            Some(Set::Negate { parent }) => {
                if matches!(parent, Type::Base(_))
                    && !self.builtins.values().any(|value| value == parent)
                {
                    return Ok(Type::any());
                }
                let t = self.physical(parent)?;
                Ok(if t == Type::any() {
                    Type::any()
                } else {
                    t.negate()
                })
            }
            Some(Set::Product { .. }) => Ok(Type::any()),
            None if matches!(dtype, Type::Base(_)) => {
                if let Some(singleton) = dtype.singleton() {
                    return self.literal(&singleton);
                }
                if self.builtins.values().any(|v| v == dtype) {
                    return Ok(dtype.clone());
                }
                use crate::storage_kind::StorageKind as Kind;
                let carrier = match dtype.storage_kind()? {
                    Kind::String => "String",
                    Kind::Number => "Number",
                    Kind::Boolean => "Bool",
                    Kind::DateTime => "Time",
                    Kind::Date => "Day",
                    Kind::Null => "Null",
                    _ => return Ok(Type::any()),
                };
                Ok(self.builtin(carrier)?.clone())
            }
            _ => Ok(dtype.clone()),
        }
    }
    fn literal(&mut self, value: &Datum) -> Result<Type> {
        let carrier = match value {
            Datum::Null => return Ok(self.null.clone()),
            Datum::Boolean(_) => "Bool",
            Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_) => "Number",
            Datum::String(_) => "String",
            _ => return Ok(Type::any()),
        };
        self.builtin(carrier)?.literal(value)
    }
    fn assume(&mut self, id: usize, truth: bool, w: &mut Assumptions, depth: usize) -> Result<()> {
        if let Some(alias) = self.inputs.aliases.get(&id).copied() {
            return self.assume(alias, truth, w, depth + 1);
        }
        let Some(n) = self.inputs.nodes.get(&id).cloned() else {
            return Ok(());
        };
        match &n {
            E {
                meta,
                kind: ExpressionKind::NullCheck { value, .. },
            } => {
                let id = *value;
                let t = self.eval(id, w, depth + 1)?;
                let t = if truth == (meta.negated) {
                    self.clean(&t)?
                } else {
                    self.null.clone()
                };
                w.insert(id, t);
            }
            E {
                kind:
                    ExpressionKind::Boolean {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            } if (*operator == O::And && truth) || (*operator == O::Or && !truth) => {
                self.assume(*left, truth, w, depth + 1)?;
                self.assume(*right, truth, w, depth + 1)?;
            }
            E {
                kind:
                    ExpressionKind::Unary {
                        operand,
                        operator: O::Not,
                        ..
                    },
                ..
            } => self.assume(*operand, !truth, w, depth + 1)?,
            E {
                kind:
                    ExpressionKind::Compare {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            } => {
                let left = *left;
                let right = *right;
                let a = self.eval(left, w, depth + 1)?;
                let b = self.eval(right, w, depth + 1)?;
                if truth {
                    w.insert(left, self.clean(&a)?);
                    w.insert(right, self.clean(&b)?);
                    if *operator == O::Equal && !a.disjoint(&b)? {
                        let t = a.intersection(&b)?;
                        w.insert(left, t);
                    }
                }
                if *operator == O::Equal
                    && !truth
                    && matches!(b.set_node(), Some(crate::sets::Node::Literal { .. }))
                {
                    let not_b = b.negate();
                    w.insert(left, a.intersection(&not_b)?);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn truth(&mut self, t: &Type, value: bool) -> Result<bool> {
        let literal = self.literal(&Datum::Boolean(value))?;
        Ok(!t.disjoint(&literal)?)
    }
    fn eval(&mut self, id: usize, w: &Assumptions, depth: usize) -> Result<Type> {
        let key = (id, w.clone());
        if let Some(t) = self.cache.get(&key) {
            return Ok(t.clone());
        }
        let t = self.eval_uncached(id, w, depth)?;
        self.cache.insert(key, t.clone());
        Ok(t)
    }
    fn eval_uncached(&mut self, id: usize, w: &Assumptions, depth: usize) -> Result<Type> {
        if let Some(t) = w.get(&id) {
            return Ok(t.clone());
        }
        let fallback = self
            .inputs
            .types
            .get(&id)
            .cloned()
            .unwrap_or_else(Type::any);
        if depth > 100 {
            return Ok(fallback);
        }
        if let Some(alias) = self.inputs.aliases.get(&id).copied() {
            let t = self.eval(alias, w, depth + 1)?;
            return self.narrow(&t, &fallback);
        }
        let Some(n) = self.inputs.nodes.get(&id).cloned() else {
            return Ok(fallback);
        };
        match &n {
            E {
                kind: ExpressionKind::Literal { value, .. },
                ..
            } => {
                let declared = self.clean(&fallback)?;
                if matches!(declared, Type::Base(_)) {
                    if declared.singleton().as_ref() == Some(value) {
                        return Ok(declared);
                    }
                    return declared.literal(value);
                }
                self.literal(value)
            }
            E {
                kind: ExpressionKind::Null { .. },
                ..
            } => Ok(self.null.clone()),
            E {
                kind: ExpressionKind::Unit {},
                ..
            } => Ok(self.builtin("Unit")?.clone()),
            E {
                meta,
                kind: ExpressionKind::NullCheck { value, .. },
            } => {
                let t = self.eval(*value, w, depth + 1)?;
                let yes = !t.disjoint(self.null)?;
                let nonnull = self.clean(&t)?;
                let no = !nonnull.is_empty()?;
                let mut out = Type::empty();
                for (possible, value) in [(yes, !meta.negated), (no, meta.negated)] {
                    if possible {
                        let v = self.literal(&Datum::Boolean(value))?;
                        out = self.union(&out, &v)?;
                    }
                }
                Ok(out)
            }
            E {
                kind:
                    ExpressionKind::Compare {
                        left,
                        right,
                        operator,
                        ..
                    },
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
                        && (matches!(pa.set_node(), Some(crate::sets::Node::Literal { .. }))
                            || matches!(pb.set_node(), Some(crate::sets::Node::Literal { .. })))
                        && !ac.disjoint(&bc)?;
                    out = if (*operator == O::Equal && disjoint)
                        || (*operator == O::NotEqual && same)
                    {
                        self.literal(&Datum::Boolean(false))?
                    } else if (*operator == O::Equal && same)
                        || (*operator == O::NotEqual && disjoint)
                    {
                        self.literal(&Datum::Boolean(true))?
                    } else {
                        self.builtin("Bool")?.clone()
                    };
                }
                if !a.disjoint(self.null)? || !b.disjoint(self.null)? {
                    out = self.union(&out, self.null)?;
                }
                Ok(out)
            }
            E {
                kind:
                    ExpressionKind::Boolean {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            } => {
                let a = self.eval(*left, w, depth + 1)?;
                let b = self.eval(*right, w, depth + 1)?;
                let mut out = Type::empty();
                for av in [Some(false), Some(true), None] {
                    for bv in [Some(false), Some(true), None] {
                        let at = self.literal(&av.into())?;
                        let bt = self.literal(&bv.into())?;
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
                        let t = self.literal(&v.into())?;
                        out = self.union(&out, &t)?;
                    }
                }
                Ok(out)
            }
            E {
                kind:
                    ExpressionKind::Unary {
                        operand,
                        operator: O::Not,
                        ..
                    },
                ..
            } => {
                let input = self.eval(*operand, w, depth + 1)?;
                let mut out = Type::empty();
                for v in [false, true] {
                    if self.truth(&input, v)? {
                        let t = self.literal(&Datum::Boolean(!v))?;
                        out = self.union(&out, &t)?;
                    }
                }
                if !input.disjoint(self.null)? {
                    out = self.union(&out, self.null)?;
                }
                Ok(out)
            }
            E {
                kind:
                    ExpressionKind::Case {
                        branches,
                        default: default_value,
                        ..
                    },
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
            E {
                kind: ExpressionKind::Coalesce { arguments, .. },
                ..
            } => {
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
            E {
                meta,
                kind:
                    ExpressionKind::Call {
                        name,
                        arguments: args,
                        ..
                    },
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
            E {
                kind: ExpressionKind::Binary { left, right, .. },
                ..
            } => {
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

pub(super) fn result(
    id: usize,
    inputs: &Inputs,
    builtins: &crate::temporal::Types,
) -> Result<Type> {
    let null = builtins.get("Null").ok_or("missing Null type")?;
    let mut analysis = Analysis {
        null,
        builtins,
        inputs,
        cache: HashMap::new(),
    };
    analysis.eval(id, &Assumptions::new(), 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::Metadata;
    use serde_json::{json, Value};
    fn setup() -> crate::temporal::Types {
        use crate::semantic_plan::identity::BuiltinKind::*;
        [Number, String, Bool, Null]
            .into_iter()
            .map(|kind| (kind.name().into(), Type::builtin(kind)))
            .collect()
    }
    fn literal(value: Value) -> Node {
        E {
            meta: Metadata::default(),
            kind: ExpressionKind::Literal {
                value: value.into(),
            },
        }
    }
    fn coalesce(arguments: Vec<usize>) -> Node {
        E {
            meta: Metadata::default(),
            kind: ExpressionKind::Coalesce { arguments },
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
                let actual = result(i(3), &inputs, &types).unwrap();
                let carrier = types
                    .get(if value.is_boolean() {
                        "Bool"
                    } else if value.is_number() {
                        "Number"
                    } else {
                        "String"
                    })
                    .unwrap();
                let expected = carrier.literal(&value.clone().into()).unwrap();
                equivalent(&actual, &expected);
            }
        }
        let inputs = Inputs {
            nodes: HashMap::from([(0, literal(Value::Null)), (1, coalesce(vec![0, 0]))]),
            ..Default::default()
        };
        let actual = result(1, &inputs, &types).unwrap();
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
            E {
                meta: Metadata {
                    negated: true,
                    ..Default::default()
                },
                kind: ExpressionKind::NullCheck { value: 0 },
            },
        );
        inputs.nodes.insert(2, literal(json!(0)));
        inputs.nodes.insert(
            3,
            E {
                meta: Metadata::default(),
                kind: ExpressionKind::Case {
                    branches: vec![crate::formula::Branch {
                        when: 1,
                        then_value: 0,
                    }],
                    default: 2,
                },
            },
        );
        inputs.nodes.insert(4, coalesce(vec![3, 0]));
        let actual = result(4, &inputs, &types).unwrap();
        equivalent(&actual, &types["Number"]);
        // A nullable condition leaves the ELSE reachable, including its Null.
        inputs
            .types
            .insert(1, types["Bool"].union(&types["Null"]).unwrap());
        inputs.nodes.remove(&1);
        inputs.nodes.insert(
            3,
            E {
                meta: Metadata::default(),
                kind: ExpressionKind::Case {
                    branches: vec![crate::formula::Branch {
                        when: 1,
                        then_value: 2,
                    }],
                    default: 0,
                },
            },
        );
        let actual = result(4, &inputs, &types).unwrap();
        equivalent(&actual, &optional);
    }
}

//! SDK type descriptors and transport. The owned type handles set operations.
use crate::semantic_plan::Type;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct Node<T = String> {
    #[serde(default)]
    pub(crate) key: String,
    pub(crate) tag: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) namespace: String,
    #[serde(default)]
    pub(crate) parts: Vec<T>,
    #[serde(default)]
    pub(crate) parent: T,
    #[serde(default)]
    pub(crate) left: T,
    #[serde(default)]
    pub(crate) right: T,
    #[serde(default)]
    pub(crate) primitive: T,
    #[serde(default)]
    pub(crate) schema: String,
    #[serde(default)]
    pub(crate) storage: String,
    #[serde(default)]
    pub(crate) value: Value,
    #[serde(default)]
    pub(crate) singleton: Value,
    #[serde(default)]
    pub(crate) temporal: String,
    #[serde(default)]
    pub(crate) unit: String,
    pub(crate) step: Option<f64>,
    #[serde(default)]
    pub(crate) predicate: String,
    #[serde(default)]
    pub(crate) fields: Vec<Component<T>>,
    #[serde(default)]
    pub(crate) base_union: bool,
}
#[derive(Clone, Debug, PartialEq, Hash, Deserialize, Serialize)]
pub(crate) struct Component<T = String> {
    pub name: String,
    #[serde(rename = "type")]
    pub dtype: T,
    #[serde(default)]
    pub path: Vec<String>,
}
impl<T> Node<T> {
    pub(crate) fn try_map_refs<U>(
        self,
        mut map: impl FnMut(T, &str) -> Result<U>,
    ) -> Result<Node<U>> {
        Ok(Node {
            key: self.key,
            tag: self.tag,
            name: self.name,
            namespace: self.namespace,
            parts: self
                .parts
                .into_iter()
                .map(|p| map(p, "parts"))
                .collect::<Result<Vec<_>>>()?,
            parent: map(self.parent, "parent")?,
            left: map(self.left, "left")?,
            right: map(self.right, "right")?,
            primitive: map(self.primitive, "primitive")?,
            schema: self.schema,
            storage: self.storage,
            value: self.value,
            singleton: self.singleton,
            temporal: self.temporal,
            unit: self.unit,
            step: self.step,
            predicate: self.predicate,
            fields: self
                .fields
                .into_iter()
                .map(|f| {
                    Ok(Component {
                        name: f.name,
                        dtype: map(f.dtype, "field")?,
                        path: f.path,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
            base_union: self.base_union,
        })
    }
}
impl<T: Default> Node<T> {
    pub(crate) fn syntax(key: String, tag: &str) -> Self {
        Self {
            key,
            tag: tag.into(),
            name: String::new(),
            namespace: String::new(),
            parts: Vec::new(),
            parent: T::default(),
            left: T::default(),
            right: T::default(),
            primitive: T::default(),
            schema: String::new(),
            storage: String::new(),
            value: Value::Null,
            singleton: Value::Null,
            temporal: String::new(),
            unit: String::new(),
            step: None,
            predicate: String::new(),
            fields: Vec::new(),
            base_union: false,
        }
    }
}

type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct WireValue(Type, Display);
impl WireValue {
    pub(crate) fn decode(key: &str) -> Result<Self> {
        let (dtype, display) = TypeWire::decode(key)?;
        Ok(Self(dtype, display))
    }

    pub(crate) fn encode(self) -> Result<String> {
        TypeWire::present(&self.0, &self.1.name, &self.1.storage)
    }
}

/// SDK presentation metadata travels with the returned type. It does not
/// participate in type equality, name resolution, or model storage.
#[derive(Default, Deserialize, Serialize)]
struct Display {
    name: String,
    storage: String,
}

#[derive(Default)]
pub(crate) struct TypeWire;

pub(crate) fn with_wire<T>(f: impl FnOnce(&mut TypeWire) -> Result<T>) -> Result<T> {
    f(&mut TypeWire)
}

impl TypeWire {
    pub(crate) fn dtype(&self, key: &str) -> Result<Type> {
        Ok(Self::decode(key)?.0)
    }

    fn decode(key: &str) -> Result<(Type, Display)> {
        use crate::semantic_plan::identity::{unhex, BaseIdentity};
        let display = Display::default();
        match key {
            "0" => Ok((Type::empty(), display)),
            "1" => Ok((Type::any(), display)),
            "" => Ok((Type::Absent, display)),
            _ if key.starts_with("base:") => {
                Ok((Type::Base(BaseIdentity::from_key(key)?), display))
            }
            _ => {
                let packed = key
                    .strip_prefix("set:")
                    .ok_or_else(|| format!("unknown set reference {key}"))?;
                let bytes = unhex(packed)?;
                rmp_serde::from_slice(&bytes).map_err(|error| {
                    crate::CoreError::Invalid(format!("invalid set reference: {error}"))
                })
            }
        }
    }

    pub(crate) fn encode(dtype: &Type) -> Result<String> {
        Self::present(dtype, "", "")
    }

    pub(crate) fn present(dtype: &Type, name: &str, storage: &str) -> Result<String> {
        use crate::semantic_plan::identity::hex;
        if name.is_empty() && storage.is_empty() {
            match dtype {
                Type::Absent => return Ok(String::new()),
                Type::Base(identity) => return identity.key(),
                _ if dtype.tag() == "empty" => return Ok("0".into()),
                _ if dtype.tag() == "any" => return Ok("1".into()),
                _ => {}
            }
        }
        Ok(format!(
            "set:{}",
            hex(&rmp_serde::to_vec(&(
                dtype,
                Display {
                    name: name.into(),
                    storage: storage.into()
                },
            ))
            .map_err(|e| crate::CoreError::Internal(e.to_string()))?)
        ))
    }

    pub(crate) fn storage_kind(&self, key: &str) -> Result<String> {
        let (dtype, display) = Self::decode(key)?;
        if dtype == Type::Absent {
            return Err("missing set reference".into());
        }
        if display.storage.is_empty() {
            dtype.storage_kind()
        } else {
            Ok(display.storage)
        }
    }

    pub(crate) fn node(&self, key: &str) -> Result<Rc<Node>> {
        let (dtype, display) = Self::decode(key)?;
        if dtype == Type::Absent {
            return Err("missing set reference".into());
        }
        let mut node = dtype
            .node()
            .into_owned()
            .try_map_refs(|child, _| match child {
                Type::Storage(tag) => Ok(tag),
                child => Self::encode(&child),
            })?;
        node.key = key.into();
        if !display.name.is_empty() {
            node.name = display.name;
        }
        if !display.storage.is_empty() {
            node.storage = display.storage;
        }
        Ok(Rc::new(node))
    }

    pub(crate) fn combine(&mut self, operation: &str, left: &str, right: &str) -> Result<String> {
        let a = self.dtype(left)?;
        let b = self.dtype(right)?;
        let answer = match operation {
            "union" => a.union(&b)?,
            "intersection" => a.intersection(&b)?,
            _ => return Err("unknown set operation".into()),
        };
        if answer == a {
            Ok(left.into())
        } else if answer == b {
            Ok(right.into())
        } else {
            Self::encode(&answer)
        }
    }

    pub(crate) fn negate(&mut self, key: &str) -> Result<String> {
        Self::encode(&self.dtype(key)?.negate())
    }

    pub(crate) fn carrier(&self, key: &str) -> Result<String> {
        let dtype = self.dtype(key)?;
        if &dtype == dtype.carrier() {
            return Ok(key.into());
        }
        Self::encode(dtype.carrier())
    }

    pub(crate) fn is_empty(&self, key: &str) -> Result<bool> {
        self.dtype(key)?.is_empty()
    }

    pub(crate) fn accepts(&self, node: &Node, value: &Value) -> Result<bool> {
        Ok(accepts(node, value))
    }

    pub(crate) fn subtype(&self, a: &str, b: &str) -> Result<bool> {
        self.dtype(a)?.subtype(&self.dtype(b)?)
    }

    pub(crate) fn disjoint(&self, a: &str, b: &str) -> Result<bool> {
        self.dtype(a)?.disjoint(&self.dtype(b)?)
    }
}

pub(crate) fn accepts<T>(n: &Node<T>, value: &Value) -> bool {
    if n.predicate == "integer" {
        return value
            .as_f64()
            .is_some_and(|v| v.is_finite() && v.fract() == 0.);
    }
    if n.temporal == "duration" || n.temporal == "calendar" {
        return value
            .as_f64()
            .is_some_and(|v| v.is_finite() && n.step.is_none_or(|step| v % step == 0.));
    }
    if n.temporal == "instant" {
        let Some(value) = value.as_str() else {
            return false;
        };
        let Some(p) = crate::temporal::timestamp_parts(value) else {
            return false;
        };
        if n.unit.is_empty() {
            return true;
        }
        if p.fraction != 0. {
            return false;
        }
        if n.unit == "second" {
            return true;
        }
        if p.second != 0 {
            return false;
        }
        if n.unit == "minute" {
            return true;
        }
        if p.minute != 0 {
            return false;
        }
        if n.unit == "hour" {
            return true;
        }
        if p.hour != 0 {
            return false;
        }
        if n.unit == "day" {
            return true;
        }
        if n.unit == "week" {
            let shifts = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
            let y = p.year - if p.month < 3 { 1 } else { 0 };
            return (y + y / 4 - y / 100 + y / 400 + shifts[p.month as usize - 1] + p.day) % 7 == 1;
        }
        if p.day != 1 {
            return false;
        }
        return n.unit == "month"
            || n.unit == "quarter" && (p.month - 1) % 3 == 0
            || n.unit == "year" && p.month == 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::identity::BuiltinKind;

    #[test]
    fn inclusion_distinguishes_nominal_carriers_and_product_roles() {
        let nominal = |name: &str| Type::Base(crate::semantic_plan::identity::BaseIdentity::Declared(
            crate::semantic_plan::identity::NominalDeclKey { namespace: "proofs".into(), name: name.into() }
        ));
        let (a, b, c) = (nominal("A"), nominal("B"), nominal("C"));
        let ab = a.union(&b).unwrap();
        let bc = b.union(&c).unwrap();
        let ac = a.union(&c).unwrap();
        let equal = |left: &Type, right: &Type| left.subtype(right).unwrap() && right.subtype(left).unwrap();
        assert!(equal(&ab.intersection(&bc).unwrap(), &b));
        assert!(equal(&a.union(&a).unwrap(), &a));
        assert!(a.disjoint(&b).unwrap());
        assert!(a.subtype(&ab).unwrap());
        assert!(!Type::any().subtype(&ab.union(&c).unwrap()).unwrap());
        assert!(a.product(&b).subtype(&ac.product(&bc)).unwrap());
        assert!(!a.product(&b).subtype(&a).unwrap());
        assert!(a.product(&b).disjoint(&b.product(&a)).unwrap());
        assert!(equal(&ab.product(&c).intersection(&a.product(&c).negate()).unwrap(), &b.product(&c)));
        assert!(a.intersection(&a.negate()).unwrap().is_empty().unwrap());
        let boolean = Type::builtin(BuiltinKind::Bool);
        let true_type = boolean.literal(&serde_json::json!(true)).unwrap();
        let false_type = boolean.literal(&serde_json::json!(false)).unwrap();
        assert!(equal(&true_type.union(&false_type).unwrap(), &boolean));
        assert!(equal(&boolean.intersection(&true_type.negate()).unwrap(), &false_type));
        let null = Type::builtin(BuiltinKind::Null);
        let unit = Type::builtin(BuiltinKind::Unit);
        assert!(!unit.subtype(&boolean.union(&null).unwrap()).unwrap());
        let number = Type::builtin(BuiltinKind::Number);
        let string = Type::builtin(BuiltinKind::String);
        let named = |value: &Type| value.product(&string).named_product(&[
            ("amount".into(),value.clone()),
            ("currency".into(),string.clone()),
        ]).unwrap();
        let money = named(&number);
        let partial = named(&number.union(&null).unwrap());
        assert!(money.subtype(&partial).unwrap());
        assert!(!partial.subtype(&money).unwrap());
        assert!(equal(&partial.intersection(&money.negate()).unwrap(), &named(&null)));
    }

    #[test]
    fn product_shortcuts_match_semantic_subtyping() {
        let a = Type::builtin(BuiltinKind::String);
        let b = Type::builtin(BuiltinKind::Number);
        let union = a.union(&b).unwrap();
        let product = |left: &Type, right: &Type, schema: &str| {
            let mut node = Type::syntax("product");
            node.left = left.clone();
            node.right = right.clone();
            node.schema = schema.into();
            Type::from(node)
        };
        let empty = Type::empty();
        let mut roots = vec![
            empty.clone(),
            Type::any(),
            a.clone(),
            b.clone(),
            union.clone(),
        ];
        for (left, right, schema) in [
            (&a, &a, ""),
            (&union, &a, ""),
            (&empty, &a, ""),
            (&a, &a, "named"),
            (&empty, &b, "named"),
        ] {
            roots.push(product(left, right, schema));
        }
        for a in &roots {
            for b in &roots {
                assert_eq!(
                    a.subtype(b).unwrap(),
                    a.intersection(&b.negate()).unwrap().is_empty().unwrap()
                );
                assert_eq!(
                    a.disjoint(b).unwrap(),
                    a.intersection(b).unwrap().is_empty().unwrap()
                );
            }
        }
    }
}

impl<T: std::hash::Hash> std::hash::Hash for Node<T> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        // The finite step participates in equality. Omitting it from the
        // request-local hash permits collisions without changing equality.
        self.key.hash(h);
        self.tag.hash(h);
        self.name.hash(h);
        self.namespace.hash(h);
        self.parts.hash(h);
        self.parent.hash(h);
        self.left.hash(h);
        self.right.hash(h);
        self.primitive.hash(h);
        self.schema.hash(h);
        self.storage.hash(h);
        self.value.hash(h);
        self.singleton.hash(h);
        self.temporal.hash(h);
        self.unit.hash(h);
        self.predicate.hash(h);
        self.fields.hash(h);
        self.base_union.hash(h);
    }
}

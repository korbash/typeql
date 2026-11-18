//! Set algebra and literal predicates. The adapter supplies syntax nodes; all
//! emptiness, inclusion and overlap decisions are made here.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
type TypeId = usize;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Node<T = String> {
    #[serde(default, skip_serializing_if = "String::is_empty")]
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
#[derive(Clone, Debug, Deserialize, Serialize)]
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
        mut map: impl FnMut(T, &str) -> Result<U, crate::CoreError>,
    ) -> Result<Node<U>, crate::CoreError> {
        Ok(Node {
            key: self.key,
            tag: self.tag,
            name: self.name,
            namespace: self.namespace,
            parts: self
                .parts
                .into_iter()
                .map(|p| map(p, "parts"))
                .collect::<Result<Vec<_>, _>>()?,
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
                .collect::<Result<Vec<_>, crate::CoreError>>()?,
            base_union: self.base_union,
        })
    }
}
impl Node {
    pub(crate) fn syntax(key: String, tag: &str) -> Self {
        Self {
            key,
            tag: tag.into(),
            name: String::new(),
            namespace: String::new(),
            parts: Vec::new(),
            parent: String::new(),
            left: String::new(),
            right: String::new(),
            primitive: String::new(),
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
pub(crate) struct Engine {
    store: Rc<crate::storage::Store>,
    pub(crate) nodes: crate::storage::ObjectMap<String, Rc<Node>>,
    relation_hits: std::cell::Cell<u64>,
    relation_misses: std::cell::Cell<u64>,
    dnf_terms: std::cell::Cell<u64>,
    empty: crate::storage::ObjectMap<TypeId, bool>,
    subtypes: crate::storage::ObjectMap<(TypeId, TypeId), bool>,
    disjoint: crate::storage::ObjectMap<(TypeId, TypeId), bool>,
    scratch: bool,
}
impl Default for Engine {
    fn default() -> Self {
        Self::new(crate::storage::Store::memory().expect("set store"))
    }
}
type Term = Vec<(String, bool)>;
impl Engine {
    pub(crate) fn new(store: Rc<crate::storage::Store>) -> Self {
        use crate::storage::{ObjectMap, Role};
        Self {
            store: Rc::clone(&store),
            nodes: ObjectMap::new(Rc::clone(&store), Role::Set),
            empty: ObjectMap::new(Rc::clone(&store), Role::EmptyFact),
            subtypes: ObjectMap::new(Rc::clone(&store), Role::SubtypeFact),
            disjoint: ObjectMap::new(store, Role::DisjointFact),
            relation_hits: Default::default(),
            relation_misses: Default::default(),
            dnf_terms: Default::default(),
            scratch: false,
        }
    }
    pub(crate) fn flush(&mut self) -> Result<(), crate::CoreError> {
        self.nodes.flush()?;
        self.empty.flush()?;
        self.subtypes.flush()?;
        self.disjoint.flush()
    }
    pub(crate) fn clear_decoded(&mut self) {
        self.scratch = false;
        self.nodes.clear_decoded();
        self.empty.clear_decoded();
        self.subtypes.clear_decoded();
        self.disjoint.clear_decoded();
    }
    pub(crate) fn node(&self, key: &str) -> Result<Rc<Node>, crate::CoreError> {
        self.nodes
            .get(key)?
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown set node {key}")))
    }
    pub(crate) fn insert(&mut self, mut node: Node) -> Result<String, crate::CoreError> {
        if !node.namespace.is_empty() {
            node.namespace = self.store.module_namespace(&node.namespace);
        }
        let key = node.key.clone();
        if !self.nodes.contains_key(&key)? {
            if self.scratch {
                self.nodes.insert_ephemeral(key.clone(), Rc::new(node));
            } else {
                self.nodes.insert(key.clone(), Rc::new(node))?;
            }
        }
        if !self.scratch {
            self.nodes.promote(&key)?;
        }
        Ok(key)
    }
    /// Lattice proofs are command-local scratch, not a precomputed persistent
    /// relation matrix. Only types that escape in a semantic result are promoted.
    pub(crate) fn with_scratch<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, crate::CoreError>,
    ) -> Result<T, crate::CoreError> {
        let previous = std::mem::replace(&mut self.scratch, true);
        let result = f(self);
        self.scratch = previous;
        result
    }
    pub(crate) fn promote_value(&mut self, value: &Value) -> Result<(), crate::CoreError> {
        if !self.nodes.has_ephemeral() {
            return Ok(());
        }
        let mut roots = Vec::new();
        fn collect(value: &Value, roots: &mut Vec<String>) {
            match value {
                Value::String(key) => roots.push(key.clone()),
                Value::Array(values) => {
                    for v in values {
                        collect(v, roots)
                    }
                }
                Value::Object(values) => {
                    for (key, v) in values {
                        roots.push(key.clone());
                        collect(v, roots)
                    }
                }
                _ => (),
            }
        }
        collect(value, &mut roots);
        while let Some(key) = roots.pop() {
            let Some(node) = self.nodes.cached(key.as_str()).cloned() else {
                continue;
            };
            if !self.nodes.promote(&key)? {
                continue;
            }
            roots.extend(
                [
                    node.parent.clone(),
                    node.left.clone(),
                    node.right.clone(),
                    node.primitive.clone(),
                ]
                .into_iter()
                .filter(|key| !key.is_empty()),
            );
            roots.extend(node.parts.iter().cloned());
            roots.extend(node.fields.iter().map(|field| field.dtype.clone()));
        }
        Ok(())
    }
    fn type_id(&self, key: &str) -> Result<TypeId, crate::CoreError> {
        self.nodes
            .object_id(key)?
            .map(|id| id as usize)
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown set node {key}")))
    }
    pub(crate) fn stats(&self) -> Result<Value, crate::CoreError> {
        Ok(
            json!({"nodes":self.nodes.len()?,"empty_cache":self.empty.len()?,"subtype_cache":self.subtypes.len()?,"disjoint_cache":self.disjoint.len()?,"relation_key_bytes":2*std::mem::size_of::<TypeId>(),"relation_hits":self.relation_hits.get(),"relation_misses":self.relation_misses.get(),"dnf_terms":self.dnf_terms.get()}),
        )
    }
    pub(crate) fn combine(
        &mut self,
        tag: &str,
        a: &str,
        b: &str,
    ) -> Result<String, crate::CoreError> {
        if a == b {
            return Ok(a.into());
        }
        if tag == "union" {
            if a == "0" {
                return Ok(b.into());
            }
            if b == "0" {
                return Ok(a.into());
            }
            if a == "1" || b == "1" {
                return Ok("1".into());
            }
        } else {
            if a == "0" || b == "0" {
                return Ok("0".into());
            }
            if a == "1" {
                return Ok(b.into());
            }
            if b == "1" {
                return Ok(a.into());
            }
        }
        let mut parts = Vec::new();
        for v in [a, b] {
            let n = self.node(v)?;
            if n.tag == tag {
                parts.extend(n.parts.iter().cloned());
            } else {
                parts.push(v.into());
            }
        }
        parts.sort();
        parts.dedup();
        let key = format!("{tag}({})", parts.join(","));
        let mut n = Node::syntax(key, tag);
        n.base_union = tag == "union";
        for part in &parts {
            if !self.node(part)?.base_union {
                n.base_union = false;
                break;
            }
        }
        n.parts = parts;
        self.insert(n)
    }
    pub(crate) fn negate(&mut self, key: &str) -> Result<String, crate::CoreError> {
        let n = self.node(key)?;
        if key == "0" {
            return Ok("1".into());
        }
        if key == "1" {
            return Ok("0".into());
        }
        if n.tag == "not" {
            return Ok(n.parent.clone());
        }
        let mut n = Node::syntax(format!("!{key}"), "not");
        n.parent = key.into();
        self.insert(n)
    }
    pub(crate) fn carrier(&self, key: &str) -> Result<String, crate::CoreError> {
        let mut key = key.to_string();
        let mut seen = HashSet::new();
        while seen.insert(key.clone()) {
            let n = self.node(&key)?;
            if n.tag != "refinement" {
                return Ok(key);
            }
            key = n.parent.clone();
        }
        Err("cyclic refinement parent".into())
    }
    pub(crate) fn ancestor(&self, a: &str, b: &str) -> Result<bool, crate::CoreError> {
        let mut key = a.to_string();
        let mut seen = HashSet::new();
        while seen.insert(key.clone()) {
            if key == b {
                return Ok(true);
            }
            let n = self.node(&key)?;
            if n.tag != "refinement" {
                return Ok(false);
            }
            key = n.parent.clone();
        }
        Err("cyclic refinement parent".into())
    }
    fn dnf(&self, key: &str, neg: bool) -> Result<Vec<Term>, crate::CoreError> {
        let terms = self.dnf_inner(key, neg)?;
        self.dnf_terms
            .set(self.dnf_terms.get() + terms.len() as u64);
        Ok(terms)
    }
    fn dnf_inner(&self, key: &str, neg: bool) -> Result<Vec<Term>, crate::CoreError> {
        let n = self.node(key)?;
        match n.tag.as_str() {
            "not" => self.dnf(&n.parent, !neg),
            "empty" => Ok(if neg { vec![vec![]] } else { vec![] }),
            "any" => Ok(if neg { vec![] } else { vec![vec![]] }),
            "refinement" => {
                let mut terms = self.dnf(&n.parent, neg)?;
                if neg {
                    terms.push(vec![(key.into(), true)]);
                } else {
                    for term in &mut terms {
                        term.push((key.into(), false));
                    }
                }
                Ok(terms)
            }
            "union" | "intersection" => {
                let union = (n.tag == "union") != neg;
                let mut out = if union { Vec::new() } else { vec![Vec::new()] };
                for part in &n.parts {
                    let terms = self.dnf(part, neg)?;
                    if union {
                        out.extend(terms);
                    } else {
                        let mut next = Vec::new();
                        for a in &out {
                            for b in &terms {
                                let mut term = a.clone();
                                term.extend(b.iter().cloned());
                                next.push(term);
                            }
                        }
                        out = next;
                    }
                }
                Ok(out)
            }
            _ => Ok(vec![vec![(key.into(), neg)]]),
        }
    }
    pub(crate) fn is_empty(&mut self, key: &str) -> Result<bool, crate::CoreError> {
        let id = self.type_id(key)?;
        if let Some(v) = self.empty.get(&id)? {
            return Ok(v);
        }
        let mut answer = true;
        for term in self.dnf(key, false)? {
            if self.nonempty(term)? {
                answer = false;
                break;
            }
        }
        if self.scratch {
            self.empty.insert_ephemeral(id, answer);
        } else {
            self.empty.insert(id, answer)?;
        }
        Ok(answer)
    }
    fn nonempty(&mut self, term: Term) -> Result<bool, crate::CoreError> {
        let (mut pos, mut neg) = (BTreeMap::new(), BTreeMap::new());
        for (key, is_neg) in term {
            let (own, other) = if is_neg {
                (&mut neg, &pos)
            } else {
                (&mut pos, &neg)
            };
            if other.contains_key(&key) {
                return Ok(false);
            }
            own.insert(key.clone(), self.node(&key)?);
        }
        let (mut atom, mut literal, mut product): (
            Option<String>,
            Option<Rc<Node>>,
            Option<String>,
        ) = (None, None, None);
        let (mut left, mut right) = ("1".to_string(), "1".to_string());
        for (key, n) in &pos {
            match n.tag.as_str() {
                "refinement" => {}
                "product" => {
                    if atom.is_some() || literal.is_some() {
                        return Ok(false);
                    }
                    if product.as_ref().is_some_and(|v| v != &n.schema) {
                        return Ok(false);
                    }
                    product = Some(n.schema.clone());
                    left = self.combine("intersection", &left, &n.left)?;
                    right = self.combine("intersection", &right, &n.right)?;
                }
                _ => {
                    if product.is_some() {
                        return Ok(false);
                    }
                    if n.tag == "cube" {
                        for (axis, rolled) in n.fields.iter().zip(n.schema.bytes()) {
                            if rolled == b'0' && self.is_empty(&axis.dtype)? {
                                return Ok(false);
                            }
                        }
                    }
                    let kind = self.carrier(if n.tag == "literal" {
                        &n.primitive
                    } else {
                        key
                    })?;
                    if atom.as_ref().is_some_and(|v| v != &kind) {
                        return Ok(false);
                    }
                    atom = Some(kind);
                    if n.tag == "literal" {
                        if literal.as_ref().is_some_and(|v| v.key != n.key) {
                            return Ok(false);
                        }
                        literal = Some(n.clone());
                    }
                }
            }
        }
        if let Some(schema) = product {
            let mut rectangles = vec![(left, right)];
            for n in neg.values() {
                if n.tag == "product" && n.schema == schema {
                    let mut next = Vec::new();
                    let nl = self.negate(&n.left)?;
                    let nr = self.negate(&n.right)?;
                    for (l, r) in rectangles {
                        next.push((self.combine("intersection", &l, &nl)?, r.clone()));
                        next.push((l, self.combine("intersection", &r, &nr)?));
                    }
                    rectangles = next;
                }
            }
            for (l, r) in rectangles {
                if !self.is_empty(&l)? && !self.is_empty(&r)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        if atom.as_ref().is_some_and(|a| neg.contains_key(a)) {
            return Ok(false);
        }
        if let Some(lit) = literal {
            let a = atom.as_ref().ok_or("literal has no carrier")?;
            let n = self.node(a)?;
            if !n.singleton.is_null() && lit.value != n.singleton {
                return Ok(false);
            }
            for n in pos.values() {
                if !self.accepts(n, &lit.value)? {
                    return Ok(false);
                }
            }
            for n in neg.values() {
                if n.tag == "refinement"
                    && self.carrier(&n.key)? == *a
                    && self.has_predicate(n)
                    && self.accepts(n, &lit.value)?
                {
                    return Ok(false);
                }
            }
            return Ok(!neg.contains_key(&lit.key));
        }
        if let Some(atom) = atom {
            let n = self.node(&atom)?;
            if !n.singleton.is_null() {
                return Ok(!neg
                    .values()
                    .any(|v| v.tag == "literal" && v.primitive == atom && v.value == n.singleton));
            }
            if n.primitive == "boolean" {
                let mut excluded = HashSet::new();
                for n in neg.values() {
                    if n.tag == "literal" && self.carrier(&n.primitive)? == atom {
                        if let Some(v) = n.value.as_bool() {
                            excluded.insert(v);
                        }
                    }
                }
                return Ok(excluded.len() != 2);
            }
        }
        Ok(true)
    }
    fn has_predicate(&self, n: &Node) -> bool {
        !n.predicate.is_empty() || !n.temporal.is_empty()
    }
    pub(crate) fn accepts(&self, n: &Node, value: &Value) -> Result<bool, crate::CoreError> {
        if n.predicate == "integer" {
            return Ok(value
                .as_f64()
                .is_some_and(|v| v.is_finite() && v.fract() == 0.));
        }
        if n.temporal == "duration" || n.temporal == "calendar" {
            return Ok(value
                .as_f64()
                .is_some_and(|v| v.is_finite() && n.step.is_none_or(|step| v % step == 0.)));
        }
        if n.temporal == "instant" {
            let Some(value) = value.as_str() else {
                return Ok(false);
            };
            let Some(p) = timestamp_parts(value) else {
                return Ok(false);
            };
            if n.unit.is_empty() {
                return Ok(true);
            }
            if p.fraction != 0. {
                return Ok(false);
            }
            if n.unit == "second" {
                return Ok(true);
            }
            if p.second != 0 {
                return Ok(false);
            }
            if n.unit == "minute" {
                return Ok(true);
            }
            if p.minute != 0 {
                return Ok(false);
            }
            if n.unit == "hour" {
                return Ok(true);
            }
            if p.hour != 0 {
                return Ok(false);
            }
            if n.unit == "day" {
                return Ok(true);
            }
            if n.unit == "week" {
                let shifts = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
                let y = p.year - if p.month < 3 { 1 } else { 0 };
                return Ok(
                    (y + y / 4 - y / 100 + y / 400 + shifts[p.month as usize - 1] + p.day) % 7 == 1,
                );
            }
            if p.day != 1 {
                return Ok(false);
            }
            return Ok(n.unit == "month"
                || n.unit == "quarter" && (p.month - 1) % 3 == 0
                || n.unit == "year" && p.month == 1);
        }
        Ok(true)
    }
    pub(crate) fn subtype(&mut self, a: &str, b: &str) -> Result<bool, crate::CoreError> {
        let key = (self.type_id(a)?, self.type_id(b)?);
        if let Some(v) = self.subtypes.get(&key)? {
            self.relation_hits.set(self.relation_hits.get() + 1);
            return Ok(v);
        }
        self.relation_misses.set(self.relation_misses.get() + 1);
        let (sa, sb) = (self.node(a)?, self.node(b)?);
        let result = if a == b || sa.tag == "empty" || sb.tag == "any" {
            true
        } else if sa.tag == "product" && sb.tag == "product" {
            self.is_empty(a)?
                || sa.schema == sb.schema
                    && self.subtype(&sa.left, &sb.left)?
                    && self.subtype(&sa.right, &sb.right)?
        } else if sa.tag == "union" {
            let mut result = true;
            for part in &sa.parts {
                if !self.subtype(part, b)? {
                    result = false;
                    break;
                }
            }
            result
        } else if sb.tag == "intersection" {
            let mut result = true;
            for part in &sb.parts {
                if !self.subtype(a, part)? {
                    result = false;
                    break;
                }
            }
            result
        } else if matches!(sa.tag.as_str(), "atom" | "refinement")
            && matches!(sb.tag.as_str(), "atom" | "refinement")
        {
            if self.ancestor(a, b)? {
                true
            } else if self.node(&self.carrier(a)?)?.tag == "atom" {
                false
            } else {
                let not = self.negate(b)?;
                let intersection = self.combine("intersection", a, &not)?;
                self.is_empty(&intersection)?
            }
        } else {
            let not = self.negate(b)?;
            let intersection = self.combine("intersection", a, &not)?;
            self.is_empty(&intersection)?
        };
        if self.scratch {
            self.subtypes.insert_ephemeral(key, result);
        } else {
            self.subtypes.insert(key, result)?;
        }
        Ok(result)
    }
    pub(crate) fn disjoint(&mut self, a: &str, b: &str) -> Result<bool, crate::CoreError> {
        let key = (self.type_id(a)?, self.type_id(b)?);
        if let Some(v) = self.disjoint.get(&key)? {
            self.relation_hits.set(self.relation_hits.get() + 1);
            return Ok(v);
        }
        self.relation_misses.set(self.relation_misses.get() + 1);
        let (sa, sb) = (self.node(a)?, self.node(b)?);
        let result = if sa.tag == "product" && sb.tag == "product" {
            sa.schema != sb.schema
                || self.disjoint(&sa.left, &sb.left)?
                || self.disjoint(&sa.right, &sb.right)?
        } else if sa.tag == "union" {
            let mut result = true;
            for part in &sa.parts {
                if !self.disjoint(part, b)? {
                    result = false;
                    break;
                }
            }
            result
        } else if sb.tag == "union" {
            self.disjoint(b, a)?
        } else if matches!(sa.tag.as_str(), "atom" | "refinement")
            && matches!(sb.tag.as_str(), "atom" | "refinement")
        {
            let ca = self.carrier(a)?;
            let cb = self.carrier(b)?;
            if self.node(&ca)?.tag == "atom" && self.node(&cb)?.tag == "atom" {
                ca != cb
            } else {
                let i = self.combine("intersection", a, b)?;
                self.is_empty(&i)?
            }
        } else {
            let i = self.combine("intersection", a, b)?;
            self.is_empty(&i)?
        };
        if self.scratch {
            self.disjoint.insert_ephemeral(key, result);
        } else {
            self.disjoint.insert(key, result)?;
        }
        Ok(result)
    }
}
#[derive(Debug)]
pub(crate) struct Timestamp {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub fraction: f64,
}
pub(crate) fn timestamp_parts(value: &str) -> Option<Timestamp> {
    let bytes = value.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let parse = |a: usize, b: usize| -> Option<i64> {
        let s = value.get(a..b)?;
        if !s.bytes().all(|v| v.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    };
    let (year, month, day) = (parse(0, 4)?, parse(5, 7)?, parse(8, 10)?);
    let (mut hour, mut minute, mut second, mut fraction) = (0, 0, 0, 0.);
    if bytes.len() > 10 {
        let tail = value
            .strip_suffix('Z')
            .or_else(|| value.strip_suffix("+00:00"))
            .unwrap_or(value);
        let b = tail.as_bytes();
        if b.len() < 19 || !matches!(b[10], b'T' | b' ') || b[13] != b':' || b[16] != b':' {
            return None;
        }
        hour = parse(11, 13)?;
        minute = parse(14, 16)?;
        second = parse(17, 19)?;
        if b.len() > 19 {
            let s = tail.get(19..)?;
            if s.len() > 10
                || !s.starts_with('.')
                || s.len() == 1
                || !s[1..].bytes().all(|v| v.is_ascii_digit())
            {
                return None;
            }
            fraction = format!("0{s}").parse().ok()?;
        }
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if year < 1
        || !(1..=12).contains(&month)
        || day < 1
        || day > days[month as usize - 1]
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    Some(Timestamp {
        year,
        month,
        day,
        hour,
        minute,
        second,
        fraction,
    })
}

#[cfg(test)]
mod compact_relation_tests {
    use super::*;
    #[test]
    fn lattice_scratch_is_discarded_and_escaping_types_are_promoted_transitively() {
        let store = crate::storage::Store::memory().unwrap();
        let mut engine = Engine::new(Rc::clone(&store));
        for (key, tag) in [("0", "empty"), ("1", "any"), ("a", "atom"), ("b", "atom")] {
            engine.insert(Node::syntax(key.into(), tag)).unwrap();
        }
        engine.flush().unwrap();
        store.commit().unwrap();
        engine.clear_decoded();
        store.begin().unwrap();
        let (output, discarded) = engine
            .with_scratch(|engine| {
                let negated = engine.negate("a")?;
                let output = engine.combine("product", "a", &negated)?;
                let discarded = engine.negate("b")?;
                assert!(!engine.subtype("a", "b")?);
                Ok((output, discarded))
            })
            .unwrap();
        engine.promote_value(&json!({"type":output})).unwrap();
        engine.flush().unwrap();
        store.commit().unwrap();
        engine.clear_decoded();
        store.begin().unwrap();
        assert_eq!(engine.node(&output).unwrap().tag, "product");
        assert!(engine.node(&discarded).is_err());
        assert_eq!(engine.subtypes.len().unwrap(), 0);
        assert_eq!(engine.nodes.len().unwrap(), 6);
    }
    #[test]
    fn compact_keys_and_product_shortcuts_match_the_general_evaluator() {
        let mut e = Engine::default();
        for (key, tag) in [("0", "empty"), ("1", "any"), ("a", "atom"), ("b", "atom")] {
            e.insert(Node::syntax(key.into(), tag)).unwrap();
        }
        let union = e.combine("union", "a", "b").unwrap();
        let mut roots = vec![
            "0".to_owned(),
            "1".to_owned(),
            "a".to_owned(),
            "b".to_owned(),
            union.clone(),
        ];
        for (key, left, right, schema) in [
            ("aa", "a", "a", ""),
            ("ua", &union, "a", ""),
            ("empty-a", "0", "a", ""),
            ("named-aa", "a", "a", "named"),
            ("named-empty", "0", "b", "named"),
        ] {
            let mut node = Node::syntax(key.into(), "product");
            node.left = left.into();
            node.right = right.into();
            node.schema = schema.into();
            e.insert(node).unwrap();
            roots.push(key.into());
        }
        let mut refinement = Node::syntax("refined".into(), "refinement");
        refinement.parent = "a".into();
        e.insert(refinement).unwrap();
        roots.push("refined".into());
        for a in &roots {
            for b in &roots {
                let not = e.negate(b).unwrap();
                let difference = e.combine("intersection", a, &not).unwrap();
                let expected = e.is_empty(&difference).unwrap();
                assert_eq!(e.subtype(a, b).unwrap(), expected, "inclusion {a} <= {b}");
                let intersection = e.combine("intersection", a, b).unwrap();
                let expected = e.is_empty(&intersection).unwrap();
                assert_eq!(e.disjoint(a, b).unwrap(), expected, "disjoint {a}, {b}");
            }
        }
        assert_eq!(
            std::mem::size_of::<(TypeId, TypeId)>(),
            2 * std::mem::size_of::<usize>()
        );
        let read = e.node("aa").unwrap();
        assert!(Rc::ptr_eq(&read, &e.node("aa").unwrap()));
    }
}

//! Owned static types. No cell/external handles occur in a type's normal form:
//! changing a formula while retaining its type therefore retains type_hash.
use super::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};
use crate::{sets::Node, storage::cell_operation::Datum};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Default, PartialEq, Hash, Serialize, Deserialize)]
pub(crate) enum Type {
    #[default]
    Absent,
    Storage(String),
    Base(BaseIdentity),
    OpaqueSubset {
        declaration: NominalDeclKey,
        parent: Box<Type>,
    },
    Set(std::rc::Rc<Node<Type>>),
    Cube(CubeSchema),
    CubeLevel(Option<BTreeMap<String, bool>>),
}

/// Roles identify axes. Rollable roles vary independently, which describes
/// the allowed role sets without storing their exponential expansion.
#[derive(Clone, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub(crate) struct CubeSchema {
    pub roles: BTreeMap<String, CubeAxis>,
}

#[derive(Clone, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub(crate) struct CubeAxis {
    pub dtype: Type,
    pub rolled: bool,
}
type Result<T> = std::result::Result<T, crate::CoreError>;
impl Type {
    pub(crate) fn storage_kind(&self) -> Result<String> {
        self.storage_kind_with(&mut |_| Ok(None))
    }

    pub(crate) fn storage_kind_with(
        &self,
        declared: &mut impl FnMut(&NominalDeclKey) -> Result<Option<String>>,
    ) -> Result<String> {
        if let Self::Base(BaseIdentity::Declared(identity)) = self {
            return Ok(declared(identity)?.unwrap_or_else(|| "any".into()));
        }
        let node = self.node();
        if !node.storage.is_empty() {
            return Ok(node.storage.clone());
        }
        Ok(match node.tag.as_str() {
            "empty" | "any" | "product" | "cube" | "not" => "any".into(),
            "literal" => node.primitive.storage_kind_with(declared)?,
            "refinement" => node.parent.storage_kind_with(declared)?,
            "union" | "intersection" => {
                let mut kinds = BTreeSet::new();
                for part in &node.parts {
                    let kind = part.storage_kind_with(declared)?;
                    if kind != "null" && kind != "any" {
                        kinds.insert(kind);
                    }
                }
                if kinds.len() == 1 {
                    kinds.into_iter().next().unwrap()
                } else {
                    "any".into()
                }
            }
            _ => match &node.primitive {
                Self::Storage(kind) => match kind.as_str() {
                    "unit" => "string",
                    "duration" | "calendar_duration" => "number",
                    kind => kind,
                },
                _ => "string",
            }
            .into(),
        })
    }
    pub(crate) fn hash(&self) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(crate::storage::canonical_key(self)?)
        ))
    }
}

/// Type algebra over immutable values. Logical entailment does not require
/// allocating a cell or registering a counterpart for either operand.
impl Type {
    pub(crate) fn empty() -> Self {
        Self::syntax("empty").into()
    }

    pub(crate) fn any() -> Self {
        Self::syntax("any").into()
    }

    pub(crate) fn builtin(kind: BuiltinKind) -> Self {
        Self::Base(BaseIdentity::Builtin(kind))
    }

    pub(crate) fn syntax(tag: &str) -> Node<Self> {
        Node::syntax(String::new(), tag)
    }

    pub(crate) fn tag(&self) -> &str {
        match self {
            Self::Absent | Self::Storage(_) => "",
            Self::Base(_) => "atom",
            Self::OpaqueSubset { .. } | Self::CubeLevel(Some(_)) => "refinement",
            Self::Set(node) => &node.tag,
            Self::Cube(_) => "cube",
            Self::CubeLevel(None) => "cube-level",
        }
    }

    pub(crate) fn node(&self) -> std::borrow::Cow<'_, Node<Self>> {
        use std::borrow::Cow;
        if let Self::Set(node) = self {
            return Cow::Borrowed(node);
        }
        let mut node = Self::syntax(self.tag());
        node.base_union = !matches!(self, Self::Absent | Self::Storage(_));
        match self {
            Self::Base(BaseIdentity::Builtin(kind)) => {
                node.name = kind.name().into();
                node.primitive = Self::Storage(kind.primitive().into());
                if *kind == BuiltinKind::Unit {
                    node.singleton = serde_json::json!("unit");
                }
            }
            Self::Base(BaseIdentity::Declared(declaration)) => {
                node.name = declaration.name.clone();
                node.namespace = declaration.namespace.clone();
                node.storage = "any".into();
            }
            Self::OpaqueSubset { parent, .. } => node.parent = parent.as_ref().clone(),
            Self::Cube(schema) => {
                for (role, axis) in &schema.roles {
                    node.fields.push(crate::sets::Component {
                        name: role.clone(),
                        dtype: axis.dtype.clone(),
                        path: Vec::new(),
                    });
                    node.schema.push(if axis.rolled { '1' } else { '0' });
                }
            }
            Self::CubeLevel(Some(roles)) => {
                node.parent = Self::CubeLevel(None);
                node.predicate = "cube-roles".into();
                for (role, rolled) in roles {
                    node.schema.push(if *rolled { '1' } else { '0' });
                    node.schema.push_str(role);
                    node.schema.push('\0');
                }
                node.storage = "any".into();
            }
            Self::CubeLevel(None) => node.storage = "any".into(),
            Self::Absent | Self::Storage(_) | Self::Set(_) => {}
        }
        Cow::Owned(node)
    }

    fn refinement_parent(&self) -> Option<&Self> {
        match self {
            Self::OpaqueSubset { parent, .. } => Some(parent),
            Self::Set(node) if node.tag == "refinement" => Some(&node.parent),
            Self::CubeLevel(Some(_)) => Some(&Type::CubeLevel(None)),
            _ => None,
        }
    }

    pub(crate) fn carrier(&self) -> &Self {
        let mut dtype = self;
        while let Some(parent) = dtype.refinement_parent() {
            dtype = parent;
        }
        dtype
    }

    pub(crate) fn ancestor(&self, ancestor: &Self) -> bool {
        self == ancestor
            || self
                .refinement_parent()
                .is_some_and(|parent| parent.ancestor(ancestor))
    }

    pub(crate) fn product(&self, other: &Self) -> Self {
        if self.tag() == "empty" || other.tag() == "empty" {
            return Self::empty();
        }
        let mut node = Self::syntax("product");
        node.left = self.clone();
        node.right = other.clone();
        node.base_union = self.node().base_union && other.node().base_union;
        node.into()
    }

    pub(crate) fn literal(&self, value: &serde_json::Value) -> Result<Self> {
        self.datum_literal(&Datum::from(value.clone()))
    }

    pub(crate) fn datum_literal(&self, value: &Datum) -> Result<Self> {
        let value = match value {
            Datum::Number(v) if !v.is_finite() => return Err("literal values must be finite".into()),
            Datum::Number(v) if v.fract() == 0. && *v >= i64::MIN as f64 && *v < i64::MAX as f64 => {
                Datum::Integer(*v as i64)
            }
            Datum::String(_) | Datum::Boolean(_) | Datum::Null
            | Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_) => value.clone(),
            Datum::Record(record) if record.get("nonfinite") == Some(&Datum::Boolean(true)) => {
                return Err("literal values must be finite".into());
            }
            _ => return Err("unsupported fact literal".into()),
        };
        let mut node = Self::syntax("literal");
        node.primitive = self.clone();
        node.base_union = true;
        node.value = value.into();
        Ok(node.into())
    }

    pub(crate) fn component(
        &self,
        side: &str,
        internal: bool,
        null: &Self,
    ) -> Result<Option<Self>> {
        let node = self.node();
        if node.tag == "product" && (internal || node.fields.is_empty()) {
            return Ok(Some(if side == "left" {
                node.left.clone()
            } else {
                node.right.clone()
            }));
        }
        if self.subtype(null)? {
            return Ok(Some(null.clone()));
        }
        if node.tag != "union" {
            return Ok(None);
        }
        let mut result = Self::empty();
        for part in &node.parts {
            let Some(value) = part.component(side, internal, null)? else {
                return Ok(None);
            };
            result = result.union(&value)?;
        }
        Ok(Some(result))
    }

    pub(crate) fn named_path(&self, name: &str, null: &Self) -> Result<Option<Vec<String>>> {
        let node = self.node();
        if node.tag == "product" {
            return Ok(node
                .fields
                .iter()
                .find(|f| f.name == name)
                .map(|f| f.path.clone()));
        }
        if node.tag != "union" {
            return Ok(None);
        }
        let mut path = None;
        for part in &node.parts {
            if part.subtype(null)? {
                continue;
            }
            let value = part.named_path(name, null)?;
            if value.is_none() || path.is_some() && path != value {
                return Ok(None);
            }
            path = value;
        }
        Ok(path)
    }

    pub(crate) fn named_product(&self, fields: &[(String, Self)]) -> Result<Self> {
        if self.tag() == "empty" {
            return Ok(self.clone());
        }
        let components = crate::semantics::product_fields(fields)?;
        let binary = self.node();
        let mut node = Self::syntax("product");
        node.left = binary.left.clone();
        node.right = binary.right.clone();
        node.base_union = binary.base_union;
        node.schema = components
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        node.fields = components;
        Ok(node.into())
    }

    pub(crate) fn without_null(&self, null: &Self) -> Result<Self> {
        if self.disjoint(null)? {
            return Ok(self.clone());
        }
        if self.subtype(null)? {
            return Ok(Self::empty());
        }
        if let Self::Set(node) = self {
            if node.tag == "union" {
                return node.parts.iter().try_fold(Self::empty(), |clean, part| {
                    clean.union(&part.without_null(null)?)
                });
            }
        }
        self.intersection(&null.negate())
    }

    pub(crate) fn public_union(&self, other: &Self, null: &Self) -> Result<Self> {
        if self != null && other != null && !(self.node().base_union && other.node().base_union) {
            return Err("| accepts base dimensions, products and their unions; use intersection for derived dimensions".into());
        }
        self.union(other)
    }

    pub(crate) fn union(&self, other: &Self) -> Result<Self> {
        self.combine(other, "union")
    }

    pub(crate) fn intersection(&self, other: &Self) -> Result<Self> {
        self.combine(other, "intersection")
    }

    fn combine(&self, other: &Self, tag: &str) -> Result<Self> {
        let union = tag == "union";
        let (top, bottom) = if union {
            ("any", "empty")
        } else {
            ("empty", "any")
        };
        if self == other || self.tag() == top || other.tag() == bottom {
            return Ok(self.clone());
        }
        if other.tag() == top || self.tag() == bottom {
            return Ok(other.clone());
        }

        let mut parts = BTreeMap::new();
        for value in [self, other] {
            let children = match value {
                Self::Set(node) if node.tag == tag => node.parts.as_slice(),
                _ => std::slice::from_ref(value),
            };
            for part in children {
                parts.insert(crate::storage::canonical_key(part)?, part.clone());
            }
        }
        let mut node = Self::syntax(tag);
        node.base_union = union && parts.values().all(|part| part.node().base_union);
        node.parts = parts.into_values().collect();
        Ok(node.into())
    }

    pub(crate) fn negate(&self) -> Self {
        match self.tag() {
            "empty" => Self::any(),
            "any" => Self::empty(),
            "not" => self.node().parent.clone(),
            _ => {
                let mut node = Self::syntax("not");
                node.parent = self.clone();
                node.into()
            }
        }
    }

    pub(crate) fn is_empty(&self) -> Result<bool> {
        for term in self.dnf(false) {
            if possible(term)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn subtype(&self, other: &Self) -> Result<bool> {
        if self == other || self.tag() == "empty" || other.tag() == "any" {
            return Ok(true);
        }
        match (self.tag(), other.tag()) {
            ("atom" | "refinement", "atom" | "refinement") if self.ancestor(other) => {
                return Ok(true)
            }
            ("atom" | "refinement", "atom" | "refinement") if self.carrier().tag() == "atom" => {
                return Ok(false)
            }
            ("union", _) => {
                for part in &self.node().parts {
                    if !part.subtype(other)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            (_, "intersection") => {
                for part in &other.node().parts {
                    if !self.subtype(part)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            ("product", "product") => {
                let a = self.node();
                let b = other.node();
                return Ok(self.is_empty()?
                    || a.schema == b.schema
                        && a.left.subtype(&b.left)?
                        && a.right.subtype(&b.right)?);
            }
            _ => {}
        }
        self.intersection(&other.negate())?.is_empty()
    }

    pub(crate) fn disjoint(&self, other: &Self) -> Result<bool> {
        match (self.tag(), other.tag()) {
            ("product", "product") => {
                let a = self.node();
                let b = other.node();
                return Ok(a.schema != b.schema
                    || a.left.disjoint(&b.left)?
                    || a.right.disjoint(&b.right)?);
            }
            ("union", _) => {
                for part in &self.node().parts {
                    if !part.disjoint(other)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            (_, "union") => return other.disjoint(self),
            ("atom" | "refinement", "atom" | "refinement")
                if self.carrier().tag() == "atom" && other.carrier().tag() == "atom" =>
            {
                return Ok(self.carrier() != other.carrier());
            }
            _ => {}
        }
        self.intersection(other)?.is_empty()
    }

    fn dnf(&self, neg: bool) -> Vec<Term<'_>> {
        match self.tag() {
            "empty" => {
                if neg {
                    vec![vec![]]
                } else {
                    vec![]
                }
            }
            "any" => {
                if neg {
                    vec![]
                } else {
                    vec![vec![]]
                }
            }
            "refinement" => {
                let mut terms = self.refinement_parent().unwrap().dnf(neg);
                if neg {
                    terms.push(vec![(self, true)]);
                } else {
                    for term in &mut terms {
                        term.push((self, false));
                    }
                }
                terms
            }
            tag @ ("not" | "union" | "intersection") => {
                let Self::Set(node) = self else {
                    unreachable!()
                };
                if tag == "not" {
                    return node.parent.dnf(!neg);
                }
                let union = (tag == "union") != neg;
                let mut out = if union { Vec::new() } else { vec![Vec::new()] };
                for part in &node.parts {
                    let terms = part.dnf(neg);
                    if union {
                        out.extend(terms);
                    } else {
                        let mut next = Vec::new();
                        for left in &out {
                            for right in &terms {
                                let mut term = left.clone();
                                term.extend_from_slice(right);
                                next.push(term);
                            }
                        }
                        out = next;
                    }
                }
                out
            }
            _ => vec![vec![(self, neg)]],
        }
    }
}

impl From<Node<Type>> for Type {
    fn from(node: Node<Type>) -> Self {
        Self::Set(node.into())
    }
}

type Term<'a> = Vec<(&'a Type, bool)>;

/// Whether the conjunction can have a fact. An opaque refinement represents an
/// arbitrary subset of its parent. A possible fact is not evidence of existence.
fn possible(term: Term<'_>) -> Result<bool> {
    let (mut positive, mut negative) = (Vec::new(), Vec::new());
    for (dtype, negated) in term {
        let (own, other) = if negated {
            (&mut negative, &positive)
        } else {
            (&mut positive, &negative)
        };
        if other.contains(&dtype) {
            return Ok(false);
        }
        own.push(dtype);
    }
    let (mut atom, mut literal, mut product): (Option<&Type>, Option<&Type>, Option<String>) =
        (None, None, None);
    let (mut left, mut right) = (Type::any(), Type::any());
    for dtype in &positive {
        match dtype.tag() {
            "refinement" => {}
            "product" => {
                let node = dtype.node();
                if atom.is_some()
                    || product
                        .as_ref()
                        .is_some_and(|schema| schema != &node.schema)
                {
                    return Ok(false);
                }
                product = Some(node.schema.clone());
                left = left.intersection(&node.left)?;
                right = right.intersection(&node.right)?;
            }
            _ => {
                if product.is_some() {
                    return Ok(false);
                }
                if let Type::Cube(schema) = dtype {
                    for axis in schema.roles.values() {
                        if !axis.rolled && axis.dtype.is_empty()? {
                            return Ok(false);
                        }
                    }
                }
                let carrier = if let Type::Set(node) = dtype {
                    if node.tag == "literal" {
                        node.primitive.carrier()
                    } else {
                        dtype.carrier()
                    }
                } else {
                    dtype.carrier()
                };
                if atom.is_some_and(|previous| previous != carrier) {
                    return Ok(false);
                }
                atom = Some(carrier);
                if dtype.tag() == "literal" {
                    if literal.is_some_and(|previous| previous != *dtype) {
                        return Ok(false);
                    }
                    literal = Some(dtype);
                }
            }
        }
    }
    if let Some(schema) = product {
        let mut rectangles = vec![(left, right)];
        for dtype in &negative {
            let node = dtype.node();
            if node.tag != "product" || node.schema != schema {
                continue;
            }
            let mut next = Vec::new();
            let nl = node.left.negate();
            let nr = node.right.negate();
            for (l, r) in rectangles {
                next.push((l.intersection(&nl)?, r.clone()));
                next.push((l, r.intersection(&nr)?));
            }
            rectangles = next;
        }
        for (l, r) in rectangles {
            if !l.is_empty()? && !r.is_empty()? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    let Some(atom) = atom else {
        return Ok(true);
    };
    if negative.contains(&atom) {
        return Ok(false);
    }
    let base = atom.node();
    if let Some(literal) = literal {
        let literal = literal.node();
        if !base.singleton.is_null() && literal.value != base.singleton {
            return Ok(false);
        }
        for dtype in &positive {
            if !crate::sets::accepts(&dtype.node(), literal.value.as_f64(), literal.value.as_str()) {
                return Ok(false);
            }
        }
        for dtype in &negative {
            let node = dtype.node();
            if node.tag == "refinement"
                && dtype.carrier() == atom
                && (!node.predicate.is_empty() || !node.temporal.is_empty())
                && crate::sets::accepts(&node, literal.value.as_f64(), literal.value.as_str())
            {
                return Ok(false);
            }
        }
    } else if !base.singleton.is_null() {
        return Ok(!negative.iter().any(|dtype| {
            let node = dtype.node();
            node.tag == "literal" && node.primitive == *atom && node.value == base.singleton
        }));
    } else if matches!(atom, Type::Base(BaseIdentity::Builtin(BuiltinKind::Bool))) {
        let mut excluded = [false; 2];
        for dtype in negative {
            let node = dtype.node();
            if node.tag == "literal" && node.primitive.carrier() == atom {
                if let Some(value) = node.value.as_bool() {
                    excluded[usize::from(value)] = true;
                }
            }
        }
        return Ok(!excluded.into_iter().all(|excluded| excluded));
    }
    Ok(true)
}

// Non-finite strides cannot be constructed by the set declaration boundary.
impl Eq for Type {}

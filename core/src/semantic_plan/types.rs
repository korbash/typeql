//! Owned static types. Cell addresses do not participate in a type's normal form.
use super::dates::Unit;
use super::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};
use crate::{
    sets::{Component, Node, Predicate},
    storage::cell_operation::Datum,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Hash, Deserialize)]
pub(crate) enum Type {
    #[default]
    Absent,
    Base(BaseIdentity),
    OpaqueSubset {
        declaration: NominalDeclKey,
        parent: Box<Type>,
    },
    Set(std::rc::Rc<Node<Type>>),
    Cube(CubeSchema),
    CubeLevel(Option<BTreeMap<String, bool>>),
}

/// Inspection uses an externally tagged Type with a labeled set document.
/// Canonical keys and persisted results use the enum directly.
#[derive(Serialize)]
#[serde(tag = "tag", rename_all = "snake_case")]
enum SetInspection<'a> {
    Empty,
    Any,
    Union {
        parts: &'a [Type],
    },
    Intersection {
        parts: &'a [Type],
    },
    Product {
        left: &'a Type,
        right: &'a Type,
        fields: &'a [Component<Type>],
    },
    Literal {
        primitive: &'a Type,
        value: &'a Datum,
    },
    Refinement {
        parent: &'a Type,
        predicate: &'static str,
        temporal: &'static str,
        unit: &'static str,
        step: Option<f64>,
    },
    #[serde(rename = "not")]
    Negate {
        parent: &'a Type,
    },
}

impl<'a> From<&'a Node<Type>> for SetInspection<'a> {
    fn from(node: &'a Node<Type>) -> Self {
        match node {
            Node::Empty => Self::Empty,
            Node::Any => Self::Any,
            Node::Union { parts } => Self::Union { parts },
            Node::Intersection { parts } => Self::Intersection { parts },
            Node::Product {
                left,
                right,
                fields,
            } => Self::Product {
                left,
                right,
                fields,
            },
            Node::Literal { primitive, value } => Self::Literal { primitive, value },
            Node::Refinement { parent, predicate } => {
                let (predicate, temporal, unit, step) = match predicate {
                    Predicate::Integer => ("integer", "", "", None),
                    Predicate::Temporal { kind, unit, step } => (
                        "",
                        match kind {
                            crate::temporal::Kind::Instant => "instant",
                            crate::temporal::Kind::Duration => "duration",
                            crate::temporal::Kind::Calendar => "calendar",
                        },
                        unit.map(Unit::name).unwrap_or(""),
                        *step,
                    ),
                };
                Self::Refinement {
                    parent,
                    predicate,
                    temporal,
                    unit,
                    step,
                }
            }
            Node::Negate { parent } => Self::Negate { parent },
        }
    }
}

impl Serialize for Type {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStructVariant;
        match self {
            Self::Absent => serializer.serialize_unit_variant("Type", 0, "Absent"),
            Self::Base(identity) => {
                serializer.serialize_newtype_variant("Type", 1, "Base", identity)
            }
            Self::OpaqueSubset {
                declaration,
                parent,
            } => {
                let mut variant =
                    serializer.serialize_struct_variant("Type", 2, "OpaqueSubset", 2)?;
                variant.serialize_field("declaration", declaration)?;
                variant.serialize_field("parent", parent)?;
                variant.end()
            }
            Self::Set(node) if serializer.is_human_readable() => serializer
                .serialize_newtype_variant("Type", 3, "Set", &SetInspection::from(node.as_ref())),
            Self::Set(node) => serializer.serialize_newtype_variant("Type", 3, "Set", node),
            Self::Cube(schema) => serializer.serialize_newtype_variant("Type", 4, "Cube", schema),
            Self::CubeLevel(roles) => {
                serializer.serialize_newtype_variant("Type", 5, "CubeLevel", roles)
            }
        }
    }
}

/// Roles identify axes. Rollable roles vary independently, describing the
/// allowed role sets without their exponential expansion.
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
    pub(crate) fn storage_kind(&self) -> Result<crate::storage_kind::StorageKind> {
        self.storage_kind_with(&mut |_| Ok(None))
    }

    pub(crate) fn storage_kind_with(
        &self,
        declared: &mut impl FnMut(&NominalDeclKey) -> Result<Option<crate::storage_kind::StorageKind>>,
    ) -> Result<crate::storage_kind::StorageKind> {
        use crate::storage_kind::StorageKind as Kind;
        match self {
            Self::Base(BaseIdentity::Declared(identity)) => {
                Ok(declared(identity)?.unwrap_or(Kind::Any))
            }
            Self::Base(BaseIdentity::Builtin(kind)) => Ok(match kind {
                BuiltinKind::String | BuiltinKind::Unit => Kind::String,
                BuiltinKind::Number | BuiltinKind::Duration | BuiltinKind::CalendarDuration => {
                    Kind::Number
                }
                BuiltinKind::Bool => Kind::Boolean,
                BuiltinKind::Null => Kind::Null,
                BuiltinKind::Time => Kind::DateTime,
                BuiltinKind::TimeOfDay => Kind::Time,
                BuiltinKind::Record => Kind::Record,
                BuiltinKind::Pair => Kind::Pair,
            }),
            Self::OpaqueSubset { parent, .. } => parent.storage_kind_with(declared),
            Self::Cube(_) | Self::CubeLevel(_) => Ok(Kind::Any),
            Self::Absent => Ok(Kind::String),
            Self::Set(node) => match node.as_ref() {
                Node::Literal { primitive, .. } => primitive.storage_kind_with(declared),
                Node::Refinement { parent, .. } => parent.storage_kind_with(declared),
                Node::Union { parts } | Node::Intersection { parts } => {
                    let mut kinds = BTreeSet::new();
                    for part in parts {
                        let kind = part.storage_kind_with(declared)?;
                        if !matches!(kind, Kind::Null | Kind::Any) {
                            kinds.insert(kind);
                        }
                    }
                    Ok(if kinds.len() == 1 {
                        kinds.pop_first().unwrap()
                    } else {
                        Kind::Any
                    })
                }
                Node::Empty | Node::Any | Node::Product { .. } | Node::Negate { .. } => {
                    Ok(Kind::Any)
                }
            },
        }
    }

    pub(crate) fn hash(&self) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(crate::storage::canonical_key(self)?)
        ))
    }

    pub(crate) fn empty() -> Self {
        Node::Empty.into()
    }

    pub(crate) fn any() -> Self {
        Node::Any.into()
    }

    pub(crate) fn builtin(kind: BuiltinKind) -> Self {
        Self::Base(BaseIdentity::Builtin(kind))
    }

    pub(crate) fn refined(parent: Self, predicate: Predicate) -> Self {
        Node::Refinement { parent, predicate }.into()
    }

    pub(crate) fn set_node(&self) -> Option<&Node<Self>> {
        match self {
            Self::Set(node) => Some(node),
            _ => None,
        }
    }

    pub(crate) fn tag(&self) -> &str {
        match self {
            Self::Absent => "",
            Self::Base(_) => "atom",
            Self::OpaqueSubset { .. } | Self::CubeLevel(Some(_)) => "refinement",
            Self::Set(node) => node.tag(),
            Self::Cube(_) => "cube",
            Self::CubeLevel(None) => "cube-level",
        }
    }

    pub(crate) fn base_name(&self) -> Option<&str> {
        match self {
            Self::Base(BaseIdentity::Builtin(kind)) => Some(kind.name()),
            Self::Base(BaseIdentity::Declared(key)) => Some(&key.name),
            _ => None,
        }
    }

    pub(crate) fn singleton(&self) -> Option<Datum> {
        matches!(self, Self::Base(BaseIdentity::Builtin(BuiltinKind::Unit))).then(|| "unit".into())
    }

    pub(crate) fn predicate(&self) -> Option<Predicate> {
        match self.set_node()? {
            Node::Refinement { predicate, .. } => Some(*predicate),
            _ => None,
        }
    }

    pub(crate) fn refinement_parent(&self) -> Option<&Self> {
        match self {
            Self::OpaqueSubset { parent, .. } => Some(parent),
            Self::Set(node) => match node.as_ref() {
                Node::Refinement { parent, .. } => Some(parent),
                _ => None,
            },
            Self::CubeLevel(Some(_)) => Some(&Self::CubeLevel(None)),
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
        if matches!(self.set_node(), Some(Node::Empty))
            || matches!(other.set_node(), Some(Node::Empty))
        {
            return Self::empty();
        }
        Node::Product {
            left: self.clone(),
            right: other.clone(),
            fields: Vec::new(),
        }
        .into()
    }

    pub(crate) fn literal(&self, value: &Datum) -> Result<Self> {
        let value = match value {
            Datum::Number(v) if !v.is_finite() => {
                return Err("literal values must be finite".into());
            }
            Datum::Number(v)
                if v.fract() == 0. && *v >= i64::MIN as f64 && *v < i64::MAX as f64 =>
            {
                Datum::Integer(*v as i64)
            }
            Datum::String(_)
            | Datum::Boolean(_)
            | Datum::Null
            | Datum::Integer(_)
            | Datum::Unsigned(_)
            | Datum::Number(_) => value.clone(),
            Datum::Record(record) if record.get("nonfinite") == Some(&Datum::Boolean(true)) => {
                return Err("literal values must be finite".into());
            }
            _ => return Err("unsupported fact literal".into()),
        };
        Ok(Node::Literal {
            primitive: self.clone(),
            value,
        }
        .into())
    }

    pub(crate) fn component(
        &self,
        side: &str,
        internal: bool,
        null: &Self,
    ) -> Result<Option<Self>> {
        if let Some(Node::Product {
            left,
            right,
            fields,
        }) = self.set_node()
        {
            if internal || fields.is_empty() {
                return Ok(Some(if side == "left" { left } else { right }.clone()));
            }
        }
        if self.subtype(null)? {
            return Ok(Some(null.clone()));
        }
        let Some(Node::Union { parts }) = self.set_node() else {
            return Ok(None);
        };
        let mut result = Self::empty();
        for part in parts {
            let Some(value) = part.component(side, internal, null)? else {
                return Ok(None);
            };
            result = result.union(&value)?;
        }
        Ok(Some(result))
    }

    pub(crate) fn named_path(&self, name: &str, null: &Self) -> Result<Option<Vec<String>>> {
        match self.set_node() {
            Some(Node::Product { fields, .. }) => Ok(fields
                .iter()
                .find(|field| field.name == name)
                .map(|field| field.path.clone())),
            Some(Node::Union { parts }) => {
                let mut path = None;
                for part in parts {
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
            _ => Ok(None),
        }
    }

    pub(crate) fn named_product(&self, fields: &[(String, Self)]) -> Result<Self> {
        let (left, right) = match self.set_node() {
            Some(Node::Empty) => return Ok(self.clone()),
            Some(Node::Product { left, right, .. }) => (left.clone(), right.clone()),
            _ => return Err("named product requires a product type".into()),
        };
        Ok(Node::Product {
            left,
            right,
            fields: crate::semantics::product_fields(fields)?,
        }
        .into())
    }

    pub(crate) fn without_null(&self, null: &Self) -> Result<Self> {
        if self.disjoint(null)? {
            return Ok(self.clone());
        }
        if self.subtype(null)? {
            return Ok(Self::empty());
        }
        if let Some(Node::Union { parts }) = self.set_node() {
            return parts.iter().try_fold(Self::empty(), |clean, part| {
                clean.union(&part.without_null(null)?)
            });
        }
        self.intersection(&null.negate())
    }

    fn permits_union_operand(&self) -> bool {
        match self {
            Self::Absent => false,
            Self::Set(node) => match node.as_ref() {
                Node::Product { left, right, .. } => {
                    left.permits_union_operand() && right.permits_union_operand()
                }
                Node::Union { parts } => parts.iter().all(Self::permits_union_operand),
                Node::Refinement { .. } | Node::Literal { .. } => true,
                Node::Empty | Node::Any | Node::Intersection { .. } | Node::Negate { .. } => false,
            },
            _ => true,
        }
    }

    pub(crate) fn public_union(&self, other: &Self, null: &Self) -> Result<Self> {
        if self != null
            && other != null
            && !(self.permits_union_operand() && other.permits_union_operand())
        {
            return Err("| accepts base dimensions, products and their unions; use intersection for derived dimensions".into());
        }
        self.union(other)
    }

    pub(crate) fn union(&self, other: &Self) -> Result<Self> {
        self.combine(other, true)
    }

    pub(crate) fn intersection(&self, other: &Self) -> Result<Self> {
        self.combine(other, false)
    }

    fn combine(&self, other: &Self, union: bool) -> Result<Self> {
        let top = |dtype: &Self| match dtype.set_node() {
            Some(Node::Any) => union,
            Some(Node::Empty) => !union,
            _ => false,
        };
        let bottom = |dtype: &Self| match dtype.set_node() {
            Some(Node::Empty) => union,
            Some(Node::Any) => !union,
            _ => false,
        };
        if self == other || top(self) || bottom(other) {
            return Ok(self.clone());
        }
        if top(other) || bottom(self) {
            return Ok(other.clone());
        }
        let mut parts = BTreeMap::new();
        for value in [self, other] {
            let children = match value.set_node() {
                Some(Node::Union { parts }) if union => parts.as_slice(),
                Some(Node::Intersection { parts }) if !union => parts.as_slice(),
                _ => std::slice::from_ref(value),
            };
            for part in children {
                parts.insert(crate::storage::canonical_key(part)?, part.clone());
            }
        }
        let parts = parts.into_values().collect();
        Ok(if union {
            Node::Union { parts }
        } else {
            Node::Intersection { parts }
        }
        .into())
    }

    pub(crate) fn negate(&self) -> Self {
        match self.set_node() {
            Some(Node::Empty) => Self::any(),
            Some(Node::Any) => Self::empty(),
            Some(Node::Negate { parent }) => parent.clone(),
            _ => Node::Negate {
                parent: self.clone(),
            }
            .into(),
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
        if self == other
            || matches!(self.set_node(), Some(Node::Empty))
            || matches!(other.set_node(), Some(Node::Any))
        {
            return Ok(true);
        }
        if self.base_or_refinement() && other.base_or_refinement() {
            if self.ancestor(other) {
                return Ok(true);
            }
            if matches!(self.carrier(), Self::Base(_)) {
                return Ok(false);
            }
        }
        match (self.set_node(), other.set_node()) {
            (Some(Node::Union { parts }), _) => {
                for part in parts {
                    if !part.subtype(other)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            (_, Some(Node::Intersection { parts })) => {
                for part in parts {
                    if !self.subtype(part)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            (
                Some(Node::Product {
                    left: a,
                    right: b,
                    fields: af,
                }),
                Some(Node::Product {
                    left: c,
                    right: d,
                    fields: bf,
                }),
            ) => {
                return Ok(self.is_empty()? || same_roles(af, bf) && a.subtype(c)? && b.subtype(d)?);
            }
            _ => {}
        }
        self.intersection(&other.negate())?.is_empty()
    }

    pub(crate) fn disjoint(&self, other: &Self) -> Result<bool> {
        match (self.set_node(), other.set_node()) {
            (
                Some(Node::Product {
                    left: a,
                    right: b,
                    fields: af,
                }),
                Some(Node::Product {
                    left: c,
                    right: d,
                    fields: bf,
                }),
            ) => {
                return Ok(!same_roles(af, bf) || a.disjoint(c)? || b.disjoint(d)?);
            }
            (Some(Node::Union { parts }), _) => {
                for part in parts {
                    if !part.disjoint(other)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            (_, Some(Node::Union { .. })) => return other.disjoint(self),
            _ => {}
        }
        if matches!(self.carrier(), Self::Base(_)) && matches!(other.carrier(), Self::Base(_)) {
            return Ok(self.carrier() != other.carrier());
        }
        self.intersection(other)?.is_empty()
    }

    fn base_or_refinement(&self) -> bool {
        matches!(self, Self::Base(_)) || self.refinement_parent().is_some()
    }

    fn dnf(&self, negated: bool) -> Vec<Term<'_>> {
        if let Some(parent) = self.refinement_parent() {
            let mut terms = parent.dnf(negated);
            if negated {
                terms.push(vec![(self, true)]);
            } else {
                for term in &mut terms {
                    term.push((self, false));
                }
            }
            return terms;
        }
        match self.set_node() {
            Some(Node::Empty) if negated => vec![vec![]],
            Some(Node::Any) if !negated => vec![vec![]],
            Some(Node::Empty | Node::Any) => vec![],
            Some(Node::Negate { parent }) => parent.dnf(!negated),
            Some(node @ (Node::Union { parts } | Node::Intersection { parts })) => {
                let union = matches!(node, Node::Union { .. }) != negated;
                let mut out = if union { Vec::new() } else { vec![Vec::new()] };
                for part in parts {
                    let terms = part.dnf(negated);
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
            _ => vec![vec![(self, negated)]],
        }
    }
}

impl From<Node<Type>> for Type {
    fn from(node: Node<Type>) -> Self {
        Self::Set(node.into())
    }
}

type Term<'a> = Vec<(&'a Type, bool)>;

fn same_roles(left: &[Component<Type>], right: &[Component<Type>]) -> bool {
    left.iter()
        .map(|field| &field.name)
        .eq(right.iter().map(|field| &field.name))
}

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
    let mut atom = None;
    let mut literal: Option<(&Type, &Datum)> = None;
    let mut product: Option<&[Component<Type>]> = None;
    let (mut left, mut right) = (Type::any(), Type::any());
    for dtype in positive.iter().copied() {
        if dtype.refinement_parent().is_some() {
            continue;
        }
        if let Some(Node::Product {
            left: l,
            right: r,
            fields,
        }) = dtype.set_node()
        {
            if atom.is_some() || product.is_some_and(|previous| !same_roles(previous, fields)) {
                return Ok(false);
            }
            product = Some(fields);
            left = left.intersection(l)?;
            right = right.intersection(r)?;
            continue;
        }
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
        let carrier = match dtype.set_node() {
            Some(Node::Literal { primitive, value }) => {
                if literal.is_some_and(|(previous, _)| previous != dtype) {
                    return Ok(false);
                }
                literal = Some((dtype, value));
                primitive.carrier()
            }
            _ => dtype.carrier(),
        };
        if atom.is_some_and(|previous| previous != carrier) {
            return Ok(false);
        }
        atom = Some(carrier);
    }
    if let Some(fields) = product {
        let mut rectangles = vec![(left, right)];
        for dtype in &negative {
            let Some(Node::Product {
                left,
                right,
                fields: other,
            }) = dtype.set_node()
            else {
                continue;
            };
            if !same_roles(fields, other) {
                continue;
            }
            let mut next = Vec::new();
            let nl = left.negate();
            let nr = right.negate();
            for (left, right) in rectangles {
                next.push((left.intersection(&nl)?, right.clone()));
                next.push((left, right.intersection(&nr)?));
            }
            rectangles = next;
        }
        for (left, right) in rectangles {
            if !left.is_empty()? && !right.is_empty()? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    let Some(atom) = atom else { return Ok(true) };
    if negative.contains(&atom) {
        return Ok(false);
    }
    let singleton = atom.singleton();
    if let Some((_, value)) = literal {
        if singleton
            .as_ref()
            .is_some_and(|singleton| singleton != value)
        {
            return Ok(false);
        }
        let accepts = |predicate| crate::sets::accepts(predicate, value.as_f64(), value.as_str());
        if positive
            .iter()
            .filter_map(|dtype| dtype.predicate())
            .any(|predicate| !accepts(predicate))
        {
            return Ok(false);
        }
        if negative
            .iter()
            .any(|dtype| dtype.carrier() == atom && dtype.predicate().is_some_and(accepts))
        {
            return Ok(false);
        }
    } else if let Some(singleton) = singleton {
        return Ok(!negative.iter().any(|dtype| {
            matches!(dtype.set_node(), Some(Node::Literal { primitive, value }) if primitive == atom && value == &singleton)
        }));
    } else if matches!(atom, Type::Base(BaseIdentity::Builtin(BuiltinKind::Bool))) {
        let mut excluded = [false; 2];
        for dtype in negative {
            if let Some(Node::Literal { primitive, value }) = dtype.set_node() {
                if primitive.carrier() == atom {
                    if let Some(value) = value.as_bool() {
                        excluded[usize::from(value)] = true;
                    }
                }
            }
        }
        return Ok(!excluded.into_iter().all(|excluded| excluded));
    }
    Ok(true)
}

// Non-finite strides cannot be constructed by the set declaration boundary.
impl Eq for Type {}

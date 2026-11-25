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
}

/// Inspection uses an externally tagged Type with a labeled set document.
/// Canonical keys and persisted results use the enum directly.
struct InspectSet<'a>(&'a Node<Type>);

impl Serialize for InspectSet<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("tag", self.0.tag())?;
        match self.0 {
            Node::Empty | Node::Any => (),
            Node::Union { parts } | Node::Intersection { parts } => {
                map.serialize_entry("parts", parts)?;
            }
            Node::Product {
                left,
                right,
                fields,
            } => {
                map.serialize_entry("left", left)?;
                map.serialize_entry("right", right)?;
                map.serialize_entry("fields", fields)?;
            }
            Node::Literal { primitive, value } => {
                map.serialize_entry("primitive", primitive)?;
                map.serialize_entry("value", value)?;
            }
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
                map.serialize_entry("parent", parent)?;
                map.serialize_entry("predicate", predicate)?;
                map.serialize_entry("temporal", temporal)?;
                map.serialize_entry("unit", unit)?;
                map.serialize_entry("step", &step)?;
            }
            Node::Negate { parent } => {
                map.serialize_entry("parent", parent)?;
            }
        }
        map.end()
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
            Self::Set(node) if serializer.is_human_readable() => {
                serializer.serialize_newtype_variant("Type", 3, "Set", &InspectSet(node.as_ref()))
            }
            Self::Set(node) => serializer.serialize_newtype_variant("Type", 3, "Set", node),
        }
    }
}

type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(PartialEq, Eq)]
enum DisplayScalar {
    Uniform(crate::model::StorageKind),
    Mixed(BTreeSet<crate::model::StorageKind>),
}

impl DisplayScalar {
    fn kinds(self) -> BTreeSet<crate::model::StorageKind> {
        match self {
            Self::Uniform(kind) => BTreeSet::from([kind]),
            Self::Mixed(kinds) => kinds,
        }
    }
}

impl Type {
    /// Nodes of this type written out as a tree, counting at most `limit`.
    /// Shared subtrees are visited once, so the count costs time linear in the
    /// shared graph even when the tree is exponentially larger.
    pub(crate) fn tree_size(
        &self,
        limit: usize,
        memo: &mut std::collections::HashMap<*const Node<Type>, usize>,
    ) -> usize {
        match self {
            Type::Absent | Type::Base(_) => 1,
            Type::OpaqueSubset { parent, .. } => parent.tree_size(limit, memo).saturating_add(1),
            Type::Set(node) => {
                let address = std::rc::Rc::as_ptr(node);
                if let Some(size) = memo.get(&address) {
                    return *size;
                }
                let mut size: usize = 1;
                let mut add = |child: &Type, size: &mut usize| {
                    if *size <= limit {
                        *size = size.saturating_add(child.tree_size(limit, memo));
                    }
                };
                match node.as_ref() {
                    Node::Empty | Node::Any => {}
                    Node::Union { parts } | Node::Intersection { parts } => {
                        for part in parts {
                            add(part, &mut size);
                        }
                    }
                    Node::Product {
                        left,
                        right,
                        fields,
                    } => {
                        add(left, &mut size);
                        add(right, &mut size);
                        for field in fields {
                            add(&field.dtype, &mut size);
                        }
                    }
                    Node::Literal { primitive, .. } => add(primitive, &mut size),
                    Node::Refinement { parent, .. } | Node::Negate { parent } => {
                        add(parent, &mut size)
                    }
                }
                let size = size.min(limit.saturating_add(1));
                memo.insert(address, size);
                size
            }
        }
    }
    pub(crate) fn storage_kind(&self) -> Result<crate::storage_kind::StorageKind> {
        use crate::storage_kind::StorageKind as Kind;
        match self {
            Self::Base(BaseIdentity::Declared(_)) => Ok(Kind::Any),
            Self::Base(BaseIdentity::Builtin(kind)) => Ok(match kind {
                BuiltinKind::String => Kind::String,
                BuiltinKind::Unit => Kind::Any,
                BuiltinKind::Number | BuiltinKind::Duration | BuiltinKind::CalendarDuration => {
                    Kind::Number
                }
                BuiltinKind::Bool => Kind::Boolean,
                BuiltinKind::Null => Kind::Null,
                BuiltinKind::Time => Kind::DateTime,
                BuiltinKind::TimeOfDay => Kind::Time,
                BuiltinKind::Record => Kind::Record,
            }),
            Self::OpaqueSubset { parent, .. } => parent.storage_kind(),
            Self::Absent => Err("absent type has no storage kind".into()),
            Self::Set(node) => match node.as_ref() {
                Node::Literal { primitive, .. } => primitive.storage_kind(),
                Node::Refinement { parent, .. } => parent.storage_kind(),
                Node::Union { parts } | Node::Intersection { parts } => {
                    let mut kinds = BTreeSet::new();
                    for part in parts {
                        if part.is_unit_carrier() {
                            return Ok(Kind::Any);
                        }
                        let kind = part.storage_kind()?;
                        if kind == Kind::Any && matches!(node.as_ref(), Node::Union { .. }) {
                            return Ok(Kind::Any);
                        }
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
            Self::OpaqueSubset { .. } => "refinement",
            Self::Set(node) => node.tag(),
        }
    }

    pub(crate) fn base_name(&self) -> Option<&str> {
        match self {
            Self::Base(BaseIdentity::Builtin(kind)) => Some(kind.name()),
            Self::Base(BaseIdentity::Declared(key)) => Some(&key.name),
            _ => None,
        }
    }

    pub(crate) fn is_unit_carrier(&self) -> bool {
        let dtype = self.carrier();
        match dtype {
            Self::Base(BaseIdentity::Builtin(BuiltinKind::Unit)) => true,
            Self::Set(node) => match node.as_ref() {
                Node::Literal { primitive, .. } => primitive.is_unit_carrier(),
                _ => false,
            },
            _ => false,
        }
    }

    pub(crate) fn needs_fact_key(&self) -> bool {
        let dtype = self.carrier();
        if matches!(dtype, Self::Base(BaseIdentity::Declared(_))) {
            return true;
        }
        match dtype.set_node() {
            Some(Node::Union { parts } | Node::Intersection { parts }) => {
                parts.iter().any(Self::needs_fact_key)
            }
            Some(Node::Product {
                left,
                right,
                fields,
            }) => !fields.is_empty() || left.needs_fact_key() || right.needs_fact_key(),
            Some(Node::Literal { primitive, .. }) => primitive.needs_fact_key(),
            _ => false,
        }
    }

    pub(crate) fn display_scalar_kind(
        &self,
        day: Option<&Self>,
    ) -> Result<Option<crate::model::StorageKind>> {
        Ok(match self.display_scalar(day)? {
            Some(DisplayScalar::Uniform(kind)) => Some(kind),
            _ => None,
        })
    }

    pub(crate) fn display_formula_kind(
        &self,
        day: Option<&Self>,
    ) -> Result<Option<crate::model::StorageKind>> {
        use crate::model::StorageKind;
        // Unit is shown as the text "all", so a formula with a Unit
        // alternative is a text column (§7.8).
        let unit = Self::builtin(BuiltinKind::Unit);
        let rest = self.without_null(&unit)?;
        if &rest != self {
            let rest = rest.without_null(&Self::builtin(BuiltinKind::Null))?;
            return Ok((rest.is_empty()? || rest.display_scalar(day)?.is_some())
                .then_some(StorageKind::String));
        }
        Ok(self.display_scalar(day)?.map(|scalar| match scalar {
            DisplayScalar::Uniform(kind) => kind,
            DisplayScalar::Mixed(_) => StorageKind::String,
        }))
    }

    pub(crate) fn display_scalar_kinds(
        &self,
        day: Option<&Self>,
    ) -> Result<Option<BTreeSet<crate::model::StorageKind>>> {
        Ok(self.display_scalar(day)?.map(DisplayScalar::kinds))
    }

    fn display_scalar(&self, day: Option<&Self>) -> Result<Option<DisplayScalar>> {
        use crate::model::StorageKind as Kind;
        let dtype = self.without_null(&Self::builtin(BuiltinKind::Null))?;
        if dtype.is_empty()? {
            return Ok(None);
        }
        if let Some(day) = day {
            if dtype.subtype(day)? {
                return Ok(Some(DisplayScalar::Uniform(Kind::Date)));
            }
        }
        if let Some(Node::Union { parts }) = dtype.set_node() {
            let mut result: Option<DisplayScalar> = None;
            for part in parts {
                let Some(scalar) = part.display_scalar(day)? else {
                    return Ok(None);
                };
                result = Some(match result {
                    Some(current) if current != scalar => {
                        let mut kinds = current.kinds();
                        kinds.extend(scalar.kinds());
                        DisplayScalar::Mixed(kinds)
                    }
                    _ => scalar,
                });
            }
            return Ok(result);
        }
        let kind = dtype.storage_kind()?;
        Ok(matches!(
            kind,
            Kind::String | Kind::Number | Kind::Boolean | Kind::Date | Kind::DateTime | Kind::Time
        )
        .then_some(DisplayScalar::Uniform(kind)))
    }

    pub(crate) fn has_product_type(&self) -> bool {
        match self.carrier().set_node() {
            Some(Node::Product { .. }) => true,
            Some(Node::Union { parts }) => parts.iter().any(Self::has_product_type),
            _ => false,
        }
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
        if self.is_unit_carrier() {
            return Err("Unit requires the tq.unit fact".into());
        }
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
            // Component alternatives are kept in normal form (§4.2).
            result = result.join(&value)?;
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
        let fields = crate::semantics::product_fields(fields)?;
        let (left, right) = match self.set_node() {
            Some(Node::Empty) => return Ok(self.clone()),
            Some(Node::Product { left, right, .. }) => (left.clone(), right.clone()),
            _ => return Err("named product requires a product type".into()),
        };
        Ok(Node::Product {
            left,
            right,
            fields,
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
        // Empty is the identity of `|`; any other operand is checked.
        let empty = |dtype: &Self| matches!(dtype.set_node(), Some(Node::Empty));
        if empty(self) {
            return Ok(other.clone());
        }
        if empty(other) {
            return Ok(self.clone());
        }
        if self != null
            && other != null
            && !(self.permits_union_operand() && other.permits_union_operand())
        {
            return Err("| accepts base dimensions, products and their unions; use intersection for derived dimensions".into());
        }
        // Written and declared unions are stored in normal form (§4.2).
        self.join(other)
    }

    pub(crate) fn union(&self, other: &Self) -> Result<Self> {
        self.combine(other, true)
    }

    pub(crate) fn intersection(&self, other: &Self) -> Result<Self> {
        self.combine(other, false)
    }

    /// Union in normal form: an alternative included in another alternative
    /// is absorbed, so `Day | Time` is `Time` (§4.3).
    pub(crate) fn join(&self, other: &Self) -> Result<Self> {
        if other.subtype(self)? {
            return Ok(self.clone());
        }
        if self.subtype(other)? {
            return Ok(other.clone());
        }
        let mut parts = Vec::new();
        for value in [self, other] {
            match value.set_node() {
                Some(Node::Union { parts: children }) => parts.extend(children.iter().cloned()),
                _ => parts.push(value.clone()),
            }
        }
        let mut kept: Vec<Self> = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let mut absorbed = false;
            for (other_index, other) in parts.iter().enumerate() {
                // Of two equal alternatives the first one stays.
                if index != other_index
                    && part.subtype(other)?
                    && (other_index < index || !other.subtype(part)?)
                {
                    absorbed = true;
                    break;
                }
            }
            if !absorbed {
                kept.push(part.clone());
            }
        }
        let joined = kept
            .iter()
            .try_fold(Self::empty(), |acc, part| acc.union(part))?;
        // `A | (B & ~A)` for `A ⊆ B` is `B`: a narrowed alternative and the
        // value it excluded together restore the wider type.
        if kept.len() > 1 {
            for part in &kept {
                let Some(Node::Intersection { parts }) = part.set_node() else {
                    continue;
                };
                let positive = parts
                    .iter()
                    .filter(|part| !matches!(part.set_node(), Some(Node::Negate { .. })))
                    .collect::<Vec<_>>();
                if positive.len() == parts.len() || positive.is_empty() {
                    continue;
                }
                let wider = positive
                    .into_iter()
                    .try_fold(Self::any(), |acc, part| acc.meet(part))?;
                if joined.subtype(&wider)? && wider.subtype(&joined)? {
                    return Ok(wider);
                }
            }
        }
        Ok(joined)
    }

    /// Intersection in normal form: disjoint operands give `Empty` and an
    /// included operand is the result (§4.2, §4.3).
    pub(crate) fn meet(&self, other: &Self) -> Result<Self> {
        if self.subtype(other)? {
            return Ok(self.clone());
        }
        if other.subtype(self)? {
            return Ok(other.clone());
        }
        let intersection = self.intersection(other)?;
        if intersection.is_empty()? {
            return Ok(Self::empty());
        }
        Ok(intersection)
    }

    /// The user-facing name of this type, as inspection prints it.
    pub(crate) fn presentation(&self) -> Result<String> {
        Ok(crate::type_presentation::owned(self, &[])?.name.clone())
    }

    /// The presentation with namespace-qualified declared names, for
    /// diagnostics that compare types.
    pub(crate) fn qualified(&self) -> Result<String> {
        crate::type_presentation::qualified(self)
    }

    /// The name of this type as the subject of a diagnostic: its presentation
    /// (`Day`, `Code`, `Unit`), or the carrier's name instead of an opaque
    /// type id.
    pub(crate) fn subject_name(&self) -> Result<String> {
        crate::type_presentation::subject_name(self)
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
        if left.is_empty()? || right.is_empty()? {
            return Ok(false);
        }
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
            for (x, y) in rectangles {
                // Exclude the rectangle in two disjoint pieces. The second
                // piece only needs the part of x that wasn't emitted first.
                let outside_x = x.intersection(&nl)?;
                if !outside_x.is_empty()? {
                    #[cfg(test)]
                    count_test_rectangles(1);
                    next.push((outside_x, y.clone()));
                }
                let outside_y = y.intersection(&nr)?;
                if !outside_y.is_empty()? {
                    let inside_x = x.intersection(left)?;
                    if !inside_x.is_empty()? {
                        #[cfg(test)]
                        count_test_rectangles(1);
                        next.push((inside_x, outside_y));
                    }
                }
            }
            if next.is_empty() {
                return Ok(false);
            }
            rectangles = next;
        }
        return Ok(true);
    }
    let Some(atom) = atom else { return Ok(true) };
    if negative.contains(&atom) {
        return Ok(false);
    }
    if let Some((_, value)) = literal {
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

#[cfg(test)]
thread_local! {
    static TEST_RECTANGLES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn count_test_rectangles(added: usize) {
    TEST_RECTANGLES.with(|counter| {
        if let Some(count) = counter.get() {
            let total = count + added;
            counter.set(Some(total));
            // Fail promptly on the unpruned algorithm instead of allocating
            // all 2^20 rectangles in a debug regression run.
            assert!(total <= 40, "created {total} rectangles before pruning");
        }
    });
}

#[cfg(test)]
#[test]
fn product_subtraction_prunes_empty_rectangles_during_twenty_subtractions() -> Result<()> {
    let string = Type::builtin(BuiltinKind::String);
    let positive = string.product(&Type::builtin(BuiltinKind::Bool));
    let negative = string.product(&Type::builtin(BuiltinKind::Number));
    let mut term = vec![(&positive, false)];
    term.extend(std::iter::repeat_n((&negative, true), 20));
    TEST_RECTANGLES.with(|counter| counter.set(Some(0)));
    let possible = possible(term);
    let count = TEST_RECTANGLES.with(|counter| counter.take());
    assert!(possible?);
    assert_eq!(count, Some(20));
    Ok(())
}

// Non-finite strides cannot be constructed by the set declaration boundary.
impl Eq for Type {}

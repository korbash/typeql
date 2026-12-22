//! Owned static types. Cell addresses do not participate in a type's normal form.
use super::dates::Unit;
use super::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};
use crate::{
    sets::{Component, Node, Predicate},
    storage::cell_operation::Datum,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, OnceLock},
};

mod interned;
mod literals;
mod terms;
pub(crate) use interned::TypeId;
use interned::InternedSet;
use literals::Literals;

thread_local! {
    static PROOFS: RefCell<Option<ProofMemo>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct ProofMemo {
    empty: HashMap<TypeId, bool>,
    restrictions: HashMap<Restriction, Type>,
    intersections: HashMap<(TypeId, TypeId), Type>,
    subtypes: HashMap<(TypeId, TypeId), bool>,
    disjoint: HashMap<(TypeId, TypeId), bool>,
}

#[derive(PartialEq, Eq, Hash)]
enum Restriction {
    Value(TypeId, TypeId),
    Projection(TypeId, Vec<String>, TypeId, TypeId),
}

// Do not keep every temporary branch type alive for an entire rebuild.
const PROOF_MEMO_CAPACITY: usize = 8192;
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(from = "WireType")]
pub(crate) enum Type {
    #[default]
    Absent,
    Base(BaseIdentity),
    OpaqueSubset {
        declaration: NominalDeclKey,
        parent: Arc<Type>,
        /// Subsets declared as members of one family are pairwise disjoint:
        /// a fact of the parent belongs to at most one of them.
        family: Option<NominalDeclKey>,
        metadata: OnceLock<(TypeId, usize)>,
    },
    Set(InternedSet),
}

#[derive(Deserialize)]
enum WireType {
    Absent,
    Base(BaseIdentity),
    OpaqueSubset {
        declaration: NominalDeclKey,
        parent: Box<Type>,
        #[serde(default)]
        family: Option<NominalDeclKey>,
    },
    Set(InternedSet),
}

impl From<WireType> for Type {
    fn from(wire: WireType) -> Self {
        match wire {
            WireType::Absent => Self::Absent,
            WireType::Base(base) => Self::Base(base),
            WireType::OpaqueSubset { declaration, parent, family } => {
                Self::nominal_subset(declaration, *parent, family)
            }
            WireType::Set(set) => Self::Set(set),
        }
    }
}

/// Inspection uses an externally tagged Type with a labeled set document.
/// Canonical keys and persisted results use the enum directly.
struct InspectSet<'a>(&'a InternedSet);

impl Serialize for InspectSet<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        let node = self.0.as_ref();
        map.serialize_entry("tag", node.tag())?;
        match node {
            Node::Empty | Node::Any => (),
            Node::Union { parts } | Node::Intersection { parts } => {
                map.serialize_entry("parts", parts)?;
            }
            Node::Product { fields } => map.serialize_entry("fields", fields)?,
            Node::Literal { primitive, value } => {
                map.serialize_entry("primitive", primitive)?;
                map.serialize_entry("value", value)?;
            }
            Node::Refinement { parent, predicate: Predicate::Text(parser) } => {
                map.serialize_entry("parent", parent)?;
                map.serialize_entry("predicate", "text_parse")?;
                map.serialize_entry("target", parser.target())?;
            }
            Node::Refinement { parent, predicate } => {
                let (predicate, temporal, unit, step) = match predicate {
                    Predicate::Integer => ("integer", "", "", None),
                    Predicate::NonZero => ("nonzero", "", "", None),
                    Predicate::Text(_) => unreachable!(),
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
                family,
                ..
            } => {
                let fields = 2 + usize::from(family.is_some());
                let mut variant =
                    serializer.serialize_struct_variant("Type", 2, "OpaqueSubset", fields)?;
                variant.serialize_field("declaration", declaration)?;
                variant.serialize_field("parent", parent)?;
                if let Some(family) = family {
                    variant.serialize_field("family", family)?;
                }
                variant.end()
            }
            Self::Set(node) if serializer.is_human_readable() => {
                serializer.serialize_newtype_variant("Type", 3, "Set", &InspectSet(node))
            }
            Self::Set(node) => serializer.serialize_newtype_variant("Type", 3, "Set", node),
        }
    }
}

type Result<T> = std::result::Result<T, crate::CoreError>;

impl Type {
    pub(crate) fn identity(&self) -> TypeId {
        static ABSENT: OnceLock<TypeId> = OnceLock::new();
        match self {
            Self::Absent => *ABSENT.get_or_init(|| TypeId::of(&"absent")),
            Self::Base(base) => TypeId::base(base),
            Self::OpaqueSubset { declaration, parent, family, metadata } => metadata
                .get_or_init(|| Self::subset_metadata(declaration, parent, family.as_ref())).0,
            Self::Set(node) => node.id(),
        }
    }

    /// Number of nodes in the expanded type. Interned structural nodes count
    /// their children once at construction, including repeated edges.
    pub(crate) fn tree_size(&self) -> usize {
        match self {
            Self::Absent | Self::Base(_) => 1,
            Self::OpaqueSubset { declaration, parent, family, metadata } => metadata
                .get_or_init(|| Self::subset_metadata(declaration, parent, family.as_ref())).1,
            Self::Set(node) => node.tree_size(),
        }
    }

    pub(crate) fn subset(declaration: NominalDeclKey, parent: Self) -> Self {
        Self::nominal_subset(declaration, parent, None)
    }

    /// A subset that shares no fact with any other member of `family`.
    pub(crate) fn family_member(
        family: NominalDeclKey,
        declaration: NominalDeclKey,
        parent: Self,
    ) -> Self {
        Self::nominal_subset(declaration, parent, Some(family))
    }

    fn nominal_subset(
        declaration: NominalDeclKey,
        parent: Self,
        family: Option<NominalDeclKey>,
    ) -> Self {
        let metadata =
            OnceLock::from(Self::subset_metadata(&declaration, &parent, family.as_ref()));
        Self::OpaqueSubset {
            declaration,
            parent: Arc::new(parent),
            family,
            metadata,
        }
    }

    fn subset_metadata(
        declaration: &NominalDeclKey,
        parent: &Self,
        family: Option<&NominalDeclKey>,
    ) -> (TypeId, usize) {
        let id = match family {
            Some(family) => TypeId::of(&("member", family, declaration, parent.identity())),
            None => TypeId::of(&("subset", declaration, parent.identity())),
        };
        (id, 1 + parent.tree_size())
    }

    /// The family in which this subset is declared disjoint from the others.
    pub(crate) fn disjoint_family(&self) -> Option<&NominalDeclKey> {
        match self {
            Self::OpaqueSubset { family, .. } => family.as_ref(),
            _ => None,
        }
    }

    /// Different members of one family under one parent share no fact. A
    /// family says nothing about a member declared inside another member or
    /// under another parent.
    fn rival_member(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::OpaqueSubset {
                    declaration: left,
                    parent: over,
                    family: Some(family),
                    ..
                },
                Self::OpaqueSubset {
                    declaration: right,
                    parent: under,
                    family: Some(other),
                    ..
                },
            ) => family == other && over == under && left != right,
            _ => false,
        }
    }

    /// The type followed by each set it refines, up to its carrier.
    fn bounds(&self) -> impl Iterator<Item = &Self> {
        std::iter::successors(Some(self), |dtype| {
            dtype
                .exclusions()
                .map(|(base, _)| base)
                .or_else(|| dtype.refinement_parent())
        })
    }

    /// Logical carrier before choosing a dialect or a physical representation.
    pub(crate) fn scalar_storage(&self) -> Result<(Self, crate::storage_kind::StorageKind)> {
        let dtype = self.without_null(&Self::builtin(BuiltinKind::Null))?;
        let kind = dtype.storage_kind()?;
        Ok((dtype, kind))
    }

    pub(crate) fn storage_kind(&self) -> Result<crate::storage_kind::StorageKind> {
        use crate::storage_kind::StorageKind as Kind;
        if let Some((base, _)) = self.exclusions() {
            return base.storage_kind();
        }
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
        Ok(self.identity().hex())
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

    pub(crate) fn expanded_set_node(&self) -> Option<&Node<Self>> {
        match self {
            Self::Set(node) => Some(node.as_ref()),
            _ => None,
        }
    }

    pub(crate) fn logical_node(&self) -> Option<&Node<Self>> {
        match self {
            Self::Set(node) if node.exclusions().is_none() => Some(node.as_ref()),
            _ => None,
        }
    }

    fn plain_node(&self) -> Option<&Node<Self>> {
        self.logical_node()
    }

    fn exclusions(&self) -> Option<(&Self, &Literals)> {
        match self {
            Self::Set(set) => set.exclusions(),
            _ => None,
        }
    }

    // Removing finitely many literal values cannot exhaust these carriers.
    fn infinite_scalar(&self) -> bool {
        match self {
            Self::Base(BaseIdentity::Builtin(BuiltinKind::Number | BuiltinKind::String)) => true,
            _ => matches!(self.plain_node(), Some(Node::Refinement { parent,
                predicate: Predicate::Integer | Predicate::NonZero,
            }) if parent.infinite_scalar()),
        }
    }

    /// A finite number of rejected literals cannot exhaust this type.
    /// The converse need not hold for types we cannot prove infinite.
    pub(super) fn contains_infinite_scalar(&self) -> bool {
        self.infinite_scalar() || self.exclusions().is_some()
            || matches!(self.plain_node(), Some(Node::Union { parts })
                if parts.iter().any(|part| part.infinite_scalar() || part.exclusions().is_some()))
    }

    fn literal_exclusions(parts: &[Self]) -> Option<(Self, Literals)> {
        let mut base = None;
        let mut negative = Vec::new();
        for part in parts {
            match part.plain_node() {
                Some(Node::Negate { parent }) if matches!(parent.plain_node(), Some(Node::Literal { .. })) => {
                    negative.push(parent);
                }
                _ if base.is_none() && part.infinite_scalar() => base = Some(part.clone()),
                _ => return None,
            }
        }
        let base = base?;
        let mut literals: Option<Literals> = None;
        for literal in negative {
            if !literal.subtype(&base).ok()? {
                return None;
            }
            literals = Some(match literals {
                None => Literals::One(literal.clone()),
                Some(previous) => previous.with(literal.clone()),
            });
        }
        Some((base, literals?))
    }

    fn collect_literals<'a>(&'a self, literals: &mut Vec<&'a Self>) -> bool {
        if *self == Self::builtin(BuiltinKind::Null) {
            literals.push(self);
            return true;
        }
        match self.plain_node() {
            Some(Node::Literal { .. }) => {
                literals.push(self);
                true
            }
            Some(Node::Union { parts }) => parts.iter().all(|part| part.collect_literals(literals)),
            _ => false,
        }
    }

    fn collect_exclusions<'a>(&'a self, literals: &mut Vec<&'a Self>) -> bool {
        match self.plain_node() {
            Some(Node::Negate { parent }) => parent.collect_literals(literals),
            Some(Node::Intersection { parts }) => {
                parts.iter().all(|part| part.collect_exclusions(literals))
            }
            _ => false,
        }
    }

    fn restrict_literal(&self, bound: &Self) -> Result<Option<Self>> {
        if let Some(Node::Union { parts }) = self.plain_node() {
            if parts.iter().any(|part| part.infinite_scalar() || part.exclusions().is_some()) {
                let mut literals = Vec::new();
                if bound.collect_exclusions(&mut literals) || bound.collect_literals(&mut literals) {
                    let parts = parts.iter().map(|part| part.restrict(bound)).collect::<Result<_>>()?;
                    return Self::join_parts(parts).map(Some);
                }
            }
        }
        let (base, excluded) = match self.exclusions() {
            Some((base, excluded)) => (base, Some(excluded)),
            None if self.infinite_scalar() => (self, None),
            None => return Ok(None),
        };
        if let Some((target, additional)) = bound.exclusions() {
            if base == target {
                return Ok(Some(match excluded {
                    Some(previous) => Self::Set(InternedSet::excluding(base.clone(), previous.merge(additional))),
                    None => bound.clone(),
                }));
            }
        }
        let mut literals = Vec::new();
        if bound.collect_exclusions(&mut literals) {
            let mut updated = excluded.cloned();
            let mut changed = false;
            for literal in literals {
                crate::interrupt::check()?;
                if updated.as_ref().is_some_and(|set| set.contains(literal.identity()))
                    || base.disjoint(literal)?
                {
                    continue;
                }
                changed = true;
                updated = Some(match updated {
                    Some(previous) => previous.with(literal.clone()),
                    None => Literals::One(literal.clone()),
                });
            }
            if !changed {
                return Ok(Some(self.clone()));
            }
            return Ok(updated.map(|literals| Self::Set(InternedSet::excluding(base.clone(), literals))));
        }
        if excluded.is_some() && (
            matches!(bound.plain_node(), Some(Node::Literal { .. }))
            || *bound == Self::builtin(BuiltinKind::Null))
        {
            return Ok(Some(if self.disjoint(bound)? { Self::empty() } else { bound.clone() }));
        }
        Ok(None)
    }

    pub(crate) fn tag(&self) -> &str {
        match self {
            Self::Absent => "",
            Self::Base(_) => "atom",
            Self::OpaqueSubset { .. } => "refinement",
            Self::Set(node) => {
                if node.exclusions().is_some() { "intersection" } else { node.as_ref().tag() }
            }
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
        matches!(dtype, Self::Base(BaseIdentity::Builtin(BuiltinKind::Unit)))
            || matches!(dtype.plain_node(), Some(Node::Literal { primitive, .. }) if primitive.is_unit_carrier())
    }

    pub(crate) fn needs_fact_key(&self) -> bool {
        let dtype = self.carrier();
        if matches!(dtype, Self::Base(BaseIdentity::Declared(_))) {
            return true;
        }
        match dtype.plain_node() {
            Some(Node::Union { parts } | Node::Intersection { parts }) => {
                parts.iter().any(Self::needs_fact_key)
            }
            Some(Node::Product { fields }) => {
                !positional_roles(fields) || fields.iter().any(|field| field.dtype.needs_fact_key())
            }
            Some(Node::Literal { primitive, .. }) => primitive.needs_fact_key(),
            _ => false,
        }
    }

    pub(crate) fn display_scalar_kind(
        &self,
        day: Option<&Self>,
    ) -> Result<Option<crate::model::StorageKind>> {
        use crate::model::StorageKind as Kind;
        let dtype = self.without_null(&Self::builtin(BuiltinKind::Null))?;
        if dtype.is_empty()? {
            return Ok(None);
        }
        if let Some(day) = day {
            if dtype.subtype(day)? {
                return Ok(Some(Kind::Date));
            }
        }
        if let Some(Node::Union { parts }) = dtype.plain_node() {
            let mut result = None;
            for part in parts {
                let Some(scalar) = part.display_scalar_kind(day)? else {
                    return Ok(None);
                };
                if result.replace(scalar).is_some_and(|previous| previous != scalar) {
                    return Ok(None);
                }
            }
            return Ok(result);
        }
        let kind = dtype.storage_kind()?;
        Ok(matches!(
            kind,
            Kind::String | Kind::Number | Kind::Boolean | Kind::Date | Kind::DateTime | Kind::Time
        )
        .then_some(kind))
    }

    pub(crate) fn has_product_type(&self) -> bool {
        match self.carrier().plain_node() {
            Some(Node::Product { .. }) => true,
            Some(Node::Union { parts } | Node::Intersection { parts }) => parts.iter().any(Self::has_product_type),
            _ => false,
        }
    }

    pub(crate) fn predicate(&self) -> Option<Predicate> {
        match self.plain_node()? {
            Node::Refinement { predicate, .. } => Some(*predicate),
            _ => None,
        }
    }

    pub(crate) fn refinement_parent(&self) -> Option<&Self> {
        match self {
            Self::OpaqueSubset { parent, .. } => Some(parent),
            Self::Set(node) if node.exclusions().is_none() => match node.as_ref() {
                Node::Refinement { parent, .. } => Some(parent),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn nominal_root(&self) -> Option<&NominalDeclKey> {
        match self.carrier() {
            Type::Base(BaseIdentity::Declared(root)) => Some(root),
            _ => None,
        }
    }

    pub(crate) fn nominal_roots(&self) -> Option<Vec<NominalDeclKey>> {
        fn collect(dtype: &Type, roots: &mut Vec<NominalDeclKey>) -> bool {
            if let Some(root) = dtype.nominal_root() {
                roots.push(root.clone());
                return true;
            }
            match dtype.carrier().plain_node() {
                Some(Node::Union { parts }) => parts.iter().all(|part| collect(part, roots)),
                _ => false,
            }
        }
        let mut roots = Vec::new();
        if !collect(self, &mut roots) {
            return None;
        }
        roots.sort_unstable();
        roots.dedup();
        (!roots.is_empty()).then_some(roots)
    }

    pub(crate) fn carrier(&self) -> &Self {
        let mut dtype = self;
        while let Some(parent) = dtype
            .exclusions()
            .map(|(base, _)| base)
            .or_else(|| dtype.refinement_parent())
        {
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

    #[cfg(test)]
    pub(crate) fn product(&self, other: &Self) -> Self {
        Self::positional_product([self.clone(), other.clone()]).unwrap().0
    }

    /// Set multiplication concatenates the roles of positional products.
    /// Tuple values call `positioned` directly and preserve each argument.
    pub(crate) fn positional_product(
        operands: impl IntoIterator<Item = Self>,
    ) -> Result<(Self, Vec<usize>)> {
        let mut populations = vec![Vec::new()];
        let mut widths = Vec::new();
        for operand in operands {
            if matches!(operand.plain_node(), Some(Node::Empty)) {
                return Ok((operand, Vec::new()));
            }
            let mut rectangles = match operand.positional_rectangles()? {
                Some(rectangles) => rectangles,
                None => vec![Rectangle(vec![operand])],
            };
            widths.push(rectangles[0].0.len());
            if rectangles.len() == 1 {
                let Rectangle(roles) = rectangles.pop().unwrap();
                for fields in &mut populations {
                    fields.extend(roles.iter().cloned());
                }
                continue;
            }
            // Keep each operand's correlated alternatives together. Projecting
            // their marginals is safe when reading a role, but would add facts here.
            let mut extended = Vec::new();
            for fields in populations {
                for Rectangle(roles) in &rectangles {
                    crate::interrupt::charge(fields.len() + roles.len())?;
                    let mut fields = fields.clone();
                    fields.extend(roles.iter().cloned());
                    extended.push(fields);
                }
            }
            populations = extended;
        }
        let dtype = if populations.len() == 1 {
            Self::positioned(populations.pop().unwrap())
        } else {
            Self::combine_parts(populations.into_iter().map(Self::positioned), true)?
        };
        Ok((dtype, widths))
    }

    fn positional_rectangles(&self) -> Result<Option<Vec<Rectangle>>> {
        if let Some(fields) = self.position_roles() {
            let roles = fields.iter().map(|field| field.dtype.clone()).collect();
            return Ok(Some(vec![Rectangle(roles)]));
        }
        let null = Self::builtin(BuiltinKind::Null);
        if !self.has_product_type() || !self.disjoint(&null)? {
            return Ok(None);
        }
        let Some(products) = self.product_alternatives(&null)? else {
            return Ok(None);
        };
        let Some((first, rest)) = products.split_first() else {
            return Ok(None);
        };
        let fields = first.0.fields;
        if !positional_roles(fields)
            || rest.iter().any(|(shape, _)| !same_roles(fields, shape.fields))
        {
            return Ok(None);
        }
        let mut rectangles = products
            .into_iter()
            .flat_map(|(_, rectangles)| rectangles)
            .collect::<Vec<_>>();
        let first = &rectangles[0].0;
        let mut differing = (0..fields.len()).filter(|&axis| {
            rectangles[1..].iter().any(|rect| rect.0[axis] != first[axis])
        });
        // A union with only one varying axis is itself a rectangle.
        match (differing.next(), differing.next()) {
            (None, _) => rectangles.truncate(1),
            (Some(axis), None) => {
                let alternatives = rectangles.iter().map(|rect| rect.0[axis].clone()).collect();
                let union = Self::join_parts(alternatives)?;
                rectangles.truncate(1);
                rectangles[0].0[axis] = union;
            }
            _ => {}
        }
        Ok(Some(rectangles))
    }

    pub(super) fn positioned(values: Vec<Self>) -> Self {
        Self::product_from_roles(values.into_iter().enumerate().map(|(index, dtype)| Component {
            name: (index + 1).to_string(),
            dtype,
        }).collect())
    }

    fn position_roles(&self) -> Option<&[Component<Self>]> {
        match self.plain_node() {
            Some(Node::Product { fields }) if positional_roles(fields) => Some(fields),
            _ => None,
        }
    }

    pub(crate) fn has_position_roles(&self) -> bool {
        self.position_roles().is_some()
    }

    pub(crate) fn literal(&self, value: &Datum) -> Result<Self> {
        if self.is_unit_carrier() {
            return Err("Unit requires the tq.unit fact".into());
        }

        let primitive = match self.carrier().plain_node() {
            Some(Node::Literal { primitive, .. }) => primitive,
            _ => self.carrier(),
        };
        if value.is_null() {
            return Ok(Self::builtin(BuiltinKind::Null));
        }
        if !matches!(primitive, Self::Base(_)) {
            return Err("literal requires one scalar carrier".into());
        }
        let value = match value {
            Datum::String(value) if *primitive == Self::builtin(BuiltinKind::Time) => {
                Datum::String(
                    crate::temporal::normalize_timestamp(value).ok_or("invalid instant literal")?,
                )
            }
            _ if *primitive == Self::builtin(BuiltinKind::Time) => {
                return Err("invalid instant literal".into())
            }
            Datum::Number(v) if !v.is_finite() => {
                return Err("literal values must be finite".into());
            }
            Datum::Number(v)
                if v.fract() == 0. && *v >= i64::MIN as f64 && *v < i64::MAX as f64 =>
            {
                Datum::Integer(*v as i64)
            }

            Datum::Unsigned(value) => Datum::from(*value),
            Datum::Number(v)
                if v.fract() == 0. && *v >= i64::MAX as f64 && *v < u64::MAX as f64 =>
            {
                Datum::Unsigned(*v as u64)
            }
            Datum::String(_) | Datum::Boolean(_) | Datum::Integer(_) | Datum::Number(_) => {
                value.clone()
            }
            _ => return Err("unsupported fact literal".into()),
        };
        Ok(Node::Literal {
            primitive: primitive.clone(),
            value,
        }
        .into())
    }

    /// Borrow the sole literal without materializing a finite union.
    pub(crate) fn single_literal(&self) -> Option<(&Self, &Datum)> {
        let node = match self.plain_node()? {
            Node::Union { parts } => {
                let [only] = parts.as_slice() else { return None };
                only.plain_node()?
            }
            node => node,
        };
        match node {
            Node::Literal { primitive, value } => Some((primitive, value)),
            _ => None,
        }
    }

    /// Enumerate an exact finite bound in its canonical literal carriers.
    pub(crate) fn finite_literals(&self) -> Option<Vec<(Self, Datum)>> {
        let alternatives = match self.plain_node() {
            Some(Node::Union { parts }) => parts,
            _ => std::slice::from_ref(self),
        };
        alternatives
            .iter()
            .map(|part| match part.plain_node() {
                Some(Node::Literal { primitive, value }) => {
                    Some((primitive.clone(), value.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Position roles are decimal names in position order.
    pub(crate) fn product_layout(
        &self,
        null: &Self,
    ) -> Result<Option<std::borrow::Cow<'_, [Component<Self>]>>> {
        if let Some(Node::Product { fields }) = self.plain_node() {
            return Ok(Some(std::borrow::Cow::Borrowed(fields)));
        }
        let Some(products) = self.product_alternatives(null)? else {
            return Ok(None);
        };
        let Some(((first, _), rest)) = products.split_first() else {
            return Ok(None);
        };
        if rest.iter().any(|(shape, _)| !same_roles(first.fields, shape.fields)) {
            return Ok(None);
        }
        let mut fields = Vec::with_capacity(first.fields.len());
        for (index, field) in first.fields.iter().enumerate() {
            let dtype = Self::join_parts(products.iter().flat_map(|(_, rectangles)| {
                rectangles.iter().map(|rectangle| rectangle.0[index].clone())
            }).collect())?;
            fields.push(Component { name: field.name.clone(), dtype });
        }
        Ok(Some(std::borrow::Cow::Owned(fields)))
    }

    pub(crate) fn project_roles(&self, roles: &[String], null: &Self) -> Result<Option<Self>> {
        let mut dtype = self.clone();
        for role in roles {
            let Some(field) = dtype.role_projection(role, null)? else { return Ok(None) };
            dtype = field.dtype;
        }
        Ok(Some(dtype))
    }

    pub(crate) fn role_projection(&self, name: &str, null: &Self) -> Result<Option<FieldProjection>> {
        if let Some(Node::Product { fields }) = self.plain_node() {
            let Some(position) = role_index(fields, name) else {
                return Ok(None);
            };
            let dtype = if self.is_empty()? {
                Self::empty()
            } else {
                fields[position].dtype.clone()
            };
            return Ok(Some(FieldProjection {
                role: name.into(),
                dtype,
                alternatives: vec![ProjectionAlternative {
                    roles: fields.iter().map(|field| field.name.clone()).collect(),
                    position,
                }],
            }));
        }
        let Some(products) = self.product_alternatives(null)? else {
            return Ok(None);
        };
        if products.is_empty() {
            return Ok(None);
        }
        let mut types = Vec::new();
        if !self.disjoint(null)? {
            types.push(null.clone());
        }
        let mut alternatives = BTreeMap::new();
        for (shape, rectangles) in products {
            let Some(position) = role_index(shape.fields, name) else {
                return Ok(None);
            };
            types.extend(rectangles.into_iter().map(|rectangle| rectangle.0[position].clone()));
            let roles = shape.fields.iter().map(|field| field.name.clone()).collect::<Vec<_>>();
            alternatives.entry(roles.clone()).or_insert_with(|| ProjectionAlternative {
                roles,
                position,
            });
        }
        Ok(Some(FieldProjection {
            role: name.into(),
            dtype: Self::join_parts(types)?,
            alternatives: alternatives.into_values().collect(),
        }))
    }

    /// Keep the products and component values for which the role path passes.
    pub(crate) fn restrict_projection(
        &self,
        roles: &[String],
        bound: &Self,
        null: &Self,
    ) -> Result<Self> {
        Self::restrict_cached(
            || Restriction::Projection(self.identity(), roles.to_vec(), bound.identity(), null.identity()),
            || self.restrict_field(roles, bound, null),
        )
    }

    fn restrict_field(&self, roles: &[String], bound: &Self, null: &Self) -> Result<Self> {
        let Some((role, rest)) = roles.split_first() else {
            return self.restrict(bound);
        };
        let Some(products) = self.product_alternatives(null)? else {
            return Ok(self.clone());
        };
        let mut retained = Vec::new();
        if !self.disjoint(null)? && null.subtype(bound)? {
            retained.push(null.clone());
        }
        for (shape, rectangles) in products {
            let Some(index) = role_index(shape.fields, role) else {
                return Ok(self.clone());
            };
            for mut rectangle in rectangles {
                let axis = &mut rectangle.0[index];
                *axis = axis.restrict_field(rest, bound, null)?;
                if !axis.is_empty()? {
                    retained.push(rectangle.rebuild(shape));
                }
            }
        }
        Self::join_parts(retained)
    }

    /// Non-null alternatives with all role correlations intact. In contrast
    /// to product_layout, each rectangle is a separate membership test.
    pub(crate) fn product_components(
        &self,
        null: &Self,
    ) -> Result<Option<Vec<Vec<Component<Self>>>>> {
        let Some(products) = self.product_alternatives(null)? else {
            return Ok(None);
        };
        let mut components = Vec::new();
        for (shape, rectangles) in products {
            components.extend(
                rectangles
                    .into_iter()
                    .map(|rectangle| rectangle.components(shape)),
            );
        }
        Ok(Some(components))
    }

    fn product_alternatives<'a>(&'a self, null: &Self) -> Result<Option<Vec<ProductTerm<'a>>>> {
        let mut products = Vec::new();
        let non_product = self.any_term(|positive, negative| {
            if let Some(product) = product_rectangles(positive, negative, Type::restrict)? {
                if !product.1.is_empty() {
                    products.push(product);
                }
                return Ok(false);
            }
            Ok(!positive.contains(&null) && possible_atoms(positive, negative)?)
        })?;
        Ok((!non_product).then_some(products))
    }

    pub(crate) fn restrict(&self, bound: &Self) -> Result<Self> {
        Self::restrict_cached(
            || Restriction::Value(self.identity(), bound.identity()),
            || self.restrict_type(bound),
        )
    }

    fn restrict_cached(
        key: impl FnOnce() -> Restriction,
        restrict: impl FnOnce() -> Result<Self>,
    ) -> Result<Self> {
        memoized(key, |memo| &mut memo.restrictions, || {
            crate::interrupt::count_planning_work(crate::interrupt::WorkKind::SqlTypeRestrictions);
            restrict()
        })
    }

    fn restrict_type(&self, bound: &Self) -> Result<Self> {
        if let Some(result) = self.restrict_literal(bound)? {
            return Ok(result);
        }
        if self.subtype(bound)? {
            return Ok(self.clone());
        }
        if bound.subtype(self)? {
            return Ok(bound.clone());
        }
        if self.disjoint(bound)? {
            return Ok(Self::empty());
        }
        // Keep a finite union as a union of its possible alternatives.
        for (alternatives, other) in [(self, bound), (bound, self)] {
            if let Some(Node::Union { parts }) = alternatives.plain_node() {
                let parts = parts
                    .iter()
                    .map(|part| part.restrict(other))
                    .collect::<Result<Vec<_>>>()?;
                return Self::join_parts(parts);
            }
        }
        self.intersection(bound)
    }

    pub(crate) fn named_product(fields: &[(String, Self)]) -> Result<Self> {
        let fields = crate::semantics::product_fields(fields)?;
        Ok(Self::product_from_roles(fields))
    }

    pub(crate) fn product_from_roles(fields: Vec<Component<Self>>) -> Self {
        if fields.is_empty() || (fields.len() == 1 && positional_roles(&fields))
            || fields.iter().any(|field| matches!(field.dtype.plain_node(), Some(Node::Empty))) {
            return Self::empty();
        }
        Node::Product { fields }.into()
    }

    fn optional_arm(&self, null: &Self) -> Option<&Self> {
        let Node::Union { parts } = self.plain_node()? else { return None };
        match parts.as_slice() {
            [a, b] if a == null => Some(b),
            [a, b] if b == null => Some(a),
            _ => None,
        }
    }

    pub(crate) fn without_null(&self, null: &Self) -> Result<Self> {
        // For T | Null only T can survive. Keep its exact refinements
        // and exclusions, including the usual normalization of empty T.
        if let Some(present) = self.optional_arm(null) {
            if present.disjoint(null)? {
                return Ok(if present.subtype(null)? { Self::empty() } else { present.clone() });
            }
        }
        if self.disjoint(null)? {
            return Ok(self.clone());
        }
        if self.subtype(null)? {
            return Ok(Self::empty());
        }
        if let Some(Node::Union { parts }) = self.plain_node() {
            return parts.iter().try_fold(Self::empty(), |clean, part| {
                clean.union(&part.without_null(null)?)
            });
        }
        self.intersection(&null.negate())
    }

    /// Independently declared roots are disjoint by definition. Send only
    /// shared roots and unknown carriers to the ordinary set solver. One
    /// unknown carrier should add a single scan, not all pairs of known roots.
    pub(crate) fn compare_candidates<'a>(
        domains: impl Iterator<Item = &'a Type>,
        mut compare: impl FnMut(usize, usize) -> Result<bool>,
    ) -> Result<bool> {
        let mut by_root = HashMap::<_, Vec<usize>>::new();
        let mut unknown = Vec::new();
        let mut considered = Vec::new();
        for (i, domain) in domains.enumerate() {
            let mut visit = |j| {
                crate::interrupt::planning_charge(1)?;
                compare(i, j)
            };
            match domain.nominal_roots() {
                Some(roots) => {
                    for root in roots {
                        let candidates = by_root.entry(root).or_default();
                        for &j in candidates.iter() {
                            if considered[j] != i && !visit(j)? {
                                return Ok(false);
                            }
                            considered[j] = i;
                        }
                        candidates.push(i);
                    }
                    for &j in &unknown {
                        if !visit(j)? {
                            return Ok(false);
                        }
                    }
                }
                None => {
                    for j in 0..i {
                        if !visit(j)? {
                            return Ok(false);
                        }
                    }
                    unknown.push(i);
                }
            }
            considered.push(i);
        }
        Ok(true)
    }

    pub(crate) fn union(&self, other: &Self) -> Result<Self> {
        self.combine(other, true)
    }

    pub(crate) fn intersection(&self, other: &Self) -> Result<Self> {
        memoized(
            || ordered_pair(self.identity(), other.identity()),
            |memo| &mut memo.intersections,
            || self.combine(other, false),
        )
    }

    /// A restriction can retain many distinct literal alternatives at once.
    /// Normalize that union once, without re-proving disjointness of every
    /// prefix of the same alternatives.
    pub(super) fn join_parts(mut parts: Vec<Self>) -> Result<Self> {
        let null = Self::builtin(BuiltinKind::Null);
        let mut have_null = false;
        parts.retain(|part| {
            if part == &null {
                return !std::mem::replace(&mut have_null, true);
            }
            !matches!(part.plain_node(), Some(Node::Empty))
        });
        if parts.len() > 1 && Self::distinct_literals(parts.iter().filter(|part| *part != &null)) {
            let mut kept = Vec::with_capacity(parts.len());
            for part in parts {
                if !part.is_empty()? {
                    kept.push(part);
                }
            }
            if kept.len() < 2 {
                return Ok(kept.pop().unwrap_or_else(Self::empty));
            }
            return Self::combine_parts(kept, true);
        }
        parts
            .into_iter()
            .try_fold(Self::empty(), |acc, part| acc.join(&part))
    }

    /// Union in normal form: an alternative included in another alternative
    /// is absorbed, so `Day | Time` is `Time` (§4.3).
    pub(crate) fn join(&self, other: &Self) -> Result<Self> {
        if self.disjoint_literal_alternatives(other)? {
            return self.union(other);
        }
        if other.subtype(self)? {
            return Ok(self.clone());
        }
        if self.subtype(other)? {
            return Ok(other.clone());
        }
        let mut parts = Vec::new();
        for value in [self, other] {
            match value.plain_node() {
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
                let wider = if let Some((base, _)) = part.exclusions() {
                    base.clone()
                } else if let Some(Node::Intersection { parts }) = part.logical_node() {
                    let positive = parts
                        .iter()
                        .filter(|part| !matches!(part.logical_node(), Some(Node::Negate { .. })))
                        .collect::<Vec<_>>();
                    if positive.len() == parts.len() || positive.is_empty() {
                        continue;
                    }
                    positive.into_iter().try_fold(Self::any(), |acc, part| acc.meet(part))?
                } else {
                    continue;
                };
                if joined.subtype(&wider)? && wider.subtype(&joined)? {
                    return Ok(wider);
                }
            }
        }
        Ok(joined)
    }

    /// Distinct literal values of one carrier cannot absorb one another.
    /// The same proof applies to products distinguished by a literal side.
    fn disjoint_literal_alternatives(&self, other: &Self) -> Result<bool> {
        if ![self, other]
            .iter()
            .any(|value| matches!(value.plain_node(), Some(Node::Union { .. })))
        {
            return Ok(false);
        }
        let parts = [self, other]
            .into_iter()
            .flat_map(|value| match value.plain_node() {
                Some(Node::Union { parts }) => parts.as_slice(),
                _ => std::slice::from_ref(value),
            })
            .collect::<Vec<_>>();
        if Self::distinct_literals(parts.iter().copied()) {
            for part in parts {
                if part.is_empty()? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn distinct_literals<'a>(parts: impl Iterator<Item = &'a Self> + Clone) -> bool {
        LiteralPosition::ALL.into_iter().any(|position| {
            let mut known = None;
            let mut literals = std::collections::HashSet::new();
            parts.clone().all(|part| {
                let Some((primitive, value)) = position.literal(part) else {
                    return false;
                };
                if known.is_some_and(|carrier| carrier != primitive) || !literals.insert(value) {
                    return false;
                }
                known = Some(primitive);
                true
            })
        })
    }

    /// A literal partition has at most one compatible alternative for each
    /// input. Compare the payload rectangles of that alternative directly
    /// instead of testing coverage by the complement of the entire union.
    fn literal_partition_subtype(left: &[Self], right: &[Self]) -> Result<Option<bool>> {
        let null = Self::builtin(BuiltinKind::Null);
        for position in LiteralPosition::ALL {
            let mut by_literal = HashMap::new();
            let mut has_null = false;
            for part in right {
                if part == &null {
                    has_null = true;
                } else if let Some((_, value)) = position.literal(part) {
                    if by_literal.insert(value, part).is_some() {
                        break;
                    }
                } else {
                    break;
                }
            }
            if by_literal.len() + usize::from(has_null) != right.len() {
                continue;
            }
            let mut pairs = Vec::with_capacity(left.len());
            for part in left {
                if part == &null {
                    pairs.push((part, has_null.then_some(&null)));
                } else if let Some((_, value)) = position.literal(part) {
                    pairs.push((part, by_literal.get(value).copied()));
                } else {
                    break;
                }
            }
            if pairs.len() != left.len() {
                continue;
            }
            crate::interrupt::charge(left.len() + right.len())?;
            for (part, target) in pairs {
                let covered = match target {
                    Some(target) => part.subtype(target)?,
                    None => part.is_empty()?,
                };
                if !covered {
                    return Ok(Some(false));
                }
            }
            return Ok(Some(true));
        }
        Ok(None)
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
        let top = |dtype: &Self| match dtype.plain_node() {
            Some(Node::Any) => union,
            Some(Node::Empty) => !union,
            _ => false,
        };
        let bottom = |dtype: &Self| match dtype.plain_node() {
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
        Self::combine_parts([self.clone(), other.clone()], union)
    }

    fn combine_parts(values: impl IntoIterator<Item = Self>, union: bool) -> Result<Self> {
        let mut parts = BTreeMap::new();
        for value in values {
            let children = match value.logical_node() {
                Some(Node::Union { parts }) if union => parts.as_slice(),
                Some(Node::Intersection { parts }) if !union => parts.as_slice(),
                _ => std::slice::from_ref(&value),
            };
            for part in children {
                parts.insert(part.identity(), part.clone());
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
        match self.plain_node() {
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
        if let Self::Set(set) = self {
            if set.exclusions().is_some() {
                return Ok(false);
            }
            return set.known_empty(|| self.prove_empty());
        }
        memoized(|| self.identity(), |memo| &mut memo.empty, || self.prove_empty())
    }

    fn prove_empty(&self) -> Result<bool> {
        match self.logical_node() {
            Some(Node::Product { fields }) => {
                for field in fields {
                    if field.dtype.is_empty()? {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            Some(Node::Union { parts }) => {
                for part in parts {
                    if !part.is_empty()? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            _ => {}
        }
        Ok(!self.any_term(possible)?)
    }

    pub(crate) fn with_proof_memo<T>(evaluate: impl FnOnce() -> T) -> T {
        if PROOFS.with(|memo| memo.borrow().is_some()) {
            return evaluate();
        }
        struct Restore(Option<ProofMemo>);
        impl Drop for Restore {
            fn drop(&mut self) {
                PROOFS.with(|memo| *memo.borrow_mut() = self.0.take());
            }
        }
        let _restore = Restore(PROOFS.with(|memo| memo.replace(Some(ProofMemo::default()))));
        evaluate()
    }

    pub(crate) fn subtype(&self, other: &Self) -> Result<bool> {
        if self == other
            || matches!(self.plain_node(), Some(Node::Empty))
            || matches!(other.plain_node(), Some(Node::Any))
        {
            return Ok(true);
        }
        memoized(
            || (self.identity(), other.identity()),
            |memo| &mut memo.subtypes,
            || self.prove_subtype(other),
        )
    }

    fn prove_subtype(&self, other: &Self) -> Result<bool> {
        // A non-null value can only match the present arm of an optional
        // type. Keep a narrowed scalar on that arm in its compact form.
        let null = Self::builtin(BuiltinKind::Null);
        if let Some(present) = other.optional_arm(&null) {
            if self.disjoint(&null)? {
                return self.subtype(present);
            }
        }
        if let Some((base, excluded)) = self.exclusions() {
            let mut literals = Vec::new();
            if other.collect_exclusions(&mut literals) {
                for literal in literals {
                    if !excluded.contains(literal.identity()) && !base.disjoint(literal)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            if let Some((target, missing)) = other.exclusions() {
                if base == target {
                    return Ok(excluded.contains_all(missing));
                }
            } else if base.subtype(other)? {
                return Ok(true);
            } else if other.collect_literals(&mut literals) || base.disjoint(other)? {
                return Ok(false);
            }
        } else if let Some((base, excluded)) = other.exclusions() {
            if matches!(self.plain_node(), Some(Node::Literal { .. }))
                || *self == Self::builtin(BuiltinKind::Null)
            {
                return Ok(!excluded.contains(self.identity()) && self.subtype(base)?);
            }
            if base == self {
                return Ok(false);
            }
        }
        if self.base_or_refinement() && other.base_or_refinement() {
            if self.ancestor(other) {
                return Ok(true);
            }
            if matches!(self.carrier(), Self::Base(_)) {
                return Ok(false);
            }
        }
        match (self.plain_node(), other.plain_node()) {
            (Some(Node::Union { parts: left }), Some(Node::Union { parts: right })) => {
                if let Some(covered) = Self::literal_partition_subtype(left, right)? {
                    return Ok(covered);
                }
            }
            (_, Some(Node::Union { parts })) if parts.contains(self) => return Ok(true),
            _ => {}
        }
        match (self.plain_node(), other.plain_node()) {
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
                Some(Node::Product { fields: af }),
                Some(Node::Product { fields: bf }),
            ) => {
                if self.is_empty()? {
                    return Ok(true);
                }
                if !same_roles(af, bf) {
                    return Ok(false);
                }
                for (left, right) in af.iter().zip(bf) {
                    if !left.dtype.subtype(&right.dtype)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            _ => {}
        }
        self.intersection(&other.negate())?.is_empty()
    }

    pub(crate) fn disjoint(&self, other: &Self) -> Result<bool> {
        memoized(
            || ordered_pair(self.identity(), other.identity()),
            |memo| &mut memo.disjoint,
            || self.prove_disjoint(other),
        )
    }

    fn prove_disjoint(&self, other: &Self) -> Result<bool> {
        if let Some((base, excluded)) = self.exclusions() {
            if let Some((target, _)) = other.exclusions() {
                if base == target {
                    return Ok(false);
                }
            } else {
                let mut literals = Vec::new();
                if other.collect_literals(&mut literals) {
                    for literal in literals {
                        if !excluded.contains(literal.identity()) && !base.disjoint(literal)? {
                            return Ok(false);
                        }
                    }
                    return Ok(true);
                }
                literals.clear();
                if other.collect_exclusions(&mut literals) {
                    return Ok(false);
                }
                if base.disjoint(other)? {
                    return Ok(true);
                }
                if base.subtype(other)? {
                    return Ok(false);
                }
            }
        } else if other.exclusions().is_some() {
            return other.prove_disjoint(self);
        }
        match (self.plain_node(), other.plain_node()) {
            (Some(Node::Literal { .. }), Some(Node::Literal { .. })) => {
                return Ok(self != other);
            }
            (
                Some(Node::Product { fields: af }),
                Some(Node::Product { fields: bf }),
            ) => {
                if !same_roles(af, bf) {
                    return Ok(true);
                }
                for (left, right) in af.iter().zip(bf) {
                    if left.dtype.disjoint(&right.dtype)? {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            (Some(Node::Union { parts }), _) => {
                for part in parts {
                    if !part.disjoint(other)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            (_, Some(Node::Union { parts })) => {
                for part in parts {
                    if !self.disjoint(part)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            _ => {}
        }
        if matches!(self.carrier(), Self::Base(_)) && matches!(other.carrier(), Self::Base(_)) {
            // A refinement lies inside every set above it. Rival members
            // anywhere above the two types therefore separate them.
            return Ok(self.carrier() != other.carrier()
                || self
                    .bounds()
                    .any(|left| other.bounds().any(|right| left.rival_member(right))));
        }
        self.intersection(other)?.is_empty()
    }

    fn base_or_refinement(&self) -> bool {
        matches!(self, Self::Base(_)) || self.refinement_parent().is_some()
    }

}

fn ordered_pair(left: TypeId, right: TypeId) -> (TypeId, TypeId) {
    (left.min(right), left.max(right))
}

fn memoized<K: std::hash::Hash + Eq, V: Clone>(
    key: impl FnOnce() -> K,
    map: fn(&mut ProofMemo) -> &mut HashMap<K, V>,
    compute: impl FnOnce() -> Result<V>,
) -> Result<V> {
    let _phase = crate::interrupt::Phase::Proof.enter();
    let key = PROOFS.with(|memo| memo.borrow().is_some()).then(key);
    if let Some(key) = &key {
        if let Some(value) =
            PROOFS.with(|memo| map(memo.borrow_mut().as_mut()?).get(key).cloned())
        {
            crate::interrupt::check()?;
            return Ok(value);
        }
    }
    let value = compute()?;
    if let Some(key) = key {
        PROOFS.with(|memo| {
            let mut memo = memo.borrow_mut();
            let entries = map(memo.as_mut().expect("active type proof memo"));
            if entries.len() < PROOF_MEMO_CAPACITY {
                entries.insert(key, value.clone());
            }
        });
    }
    Ok(value)
}

impl From<Node<Type>> for Type {
    fn from(node: Node<Type>) -> Self {
        Self::Set(InternedSet::new(node))
    }
}

#[derive(Clone, Copy)]
enum LiteralPosition {
    Scalar,
    First,
    Last,
}

impl LiteralPosition {
    const ALL: [Self; 3] = [Self::Scalar, Self::First, Self::Last];

    fn literal(self, dtype: &Type) -> Option<(&Type, &Datum)> {
        let selected = match (self, dtype.plain_node()) {
            (Self::Scalar, _) => dtype,
            (Self::First, Some(Node::Product { fields })) => &fields.first()?.dtype,
            (Self::Last, Some(Node::Product { fields })) => &fields.last()?.dtype,
            _ => return None,
        };
        match selected.plain_node() {
            Some(Node::Literal { primitive, value }) => Some((primitive, value)),
            _ => None,
        }
    }
}

pub(crate) struct FieldProjection {
    pub(crate) role: String,
    pub(crate) dtype: Type,
    pub(crate) alternatives: Vec<ProjectionAlternative>,
}

pub(crate) struct ProjectionAlternative {
    pub(crate) roles: Vec<String>,
    pub(crate) position: usize,
}

struct Rectangle(Vec<Type>);

#[derive(Clone, Copy)]
struct ProductShape<'a> {
    fields: &'a [Component<Type>],
}

type ProductTerm<'a> = (ProductShape<'a>, Vec<Rectangle>);

fn positional_roles(fields: &[Component<Type>]) -> bool {
    fields.first().is_some_and(|field| field.name == "1")
}

fn role_index(fields: &[Component<Type>], name: &str) -> Option<usize> {
    if positional_roles(fields) {
        let index = name.parse::<usize>().ok()?.checked_sub(1)?;
        return fields.get(index).filter(|field| field.name == name).map(|_| index);
    }
    fields.binary_search_by(|field| field.name.as_str().cmp(name)).ok()
}

impl Rectangle {
    fn components(self, shape: ProductShape<'_>) -> Vec<Component<Type>> {
        shape
            .fields
            .iter()
            .zip(self.0)
            .map(|(field, dtype)| Component {
                name: field.name.clone(),
                dtype,
            })
            .collect()
    }

    fn rebuild(self, shape: ProductShape<'_>) -> Type {
        Type::product_from_roles(self.components(shape))
    }
}

fn same_roles(left: &[Component<Type>], right: &[Component<Type>]) -> bool {
    left.iter().map(|field| &field.name).eq(right.iter().map(|field| &field.name))
}

/// Whether the conjunction can have a fact. An opaque refinement represents an
/// arbitrary subset of its parent. A possible fact is not evidence of existence.
fn possible(positive: &[&Type], negative: &[&Type]) -> Result<bool> {
    if let Some((_, rectangles)) = product_rectangles(positive, negative, Type::intersection)? {
        return Ok(!rectangles.is_empty());
    }
    possible_atoms(positive, negative)
}

fn product_rectangles<'a>(
    positive: &[&'a Type],
    negative: &[&Type],
    intersect: impl Fn(&Type, &Type) -> Result<Type>,
) -> Result<Option<ProductTerm<'a>>> {
    if let ([dtype], []) = (positive, negative) {
        if let Some(Node::Product { fields }) = dtype.plain_node() {
            let axes = fields.iter().map(|field| &field.dtype).collect::<Vec<_>>();
            let mut rectangles = Vec::new();
            if !empty_axes(&axes)? {
                rectangles.push(Rectangle(axes.into_iter().cloned().collect()));
            }
            return Ok(Some((ProductShape { fields }, rectangles)));
        }
    }
    let Some(fields) = positive.iter().find_map(|dtype| match dtype.plain_node() {
        Some(Node::Product { fields, .. }) => Some(fields.as_slice()),
        _ => None,
    }) else {
        return Ok(None);
    };
    let shape = ProductShape { fields };
    let mut axes = vec![Type::any(); fields.len()];
    for dtype in positive.iter().copied() {
        match dtype.plain_node() {
            Some(Node::Product { fields: actual }) if same_roles(fields, actual) => {
                for (axis, field) in axes.iter_mut().zip(actual) {
                    *axis = intersect(axis, &field.dtype)?;
                    if axis.is_empty()? {
                        return Ok(Some((shape, Vec::new())));
                    }
                }
            }
            _ if dtype.refinement_parent().is_some() => {}
            _ => return Ok(Some((shape, Vec::new()))),
        }
    }
    let mut rectangles = vec![Rectangle(axes)];
    for dtype in negative {
        let Some(Node::Product { fields: actual }) = dtype.plain_node() else {
            continue;
        };
        if !same_roles(fields, actual) {
            continue;
        }
        let target = actual.iter().map(|field| &field.dtype).collect::<Vec<_>>();
        let complements = target.iter().map(|axis| axis.negate()).collect::<Vec<_>>();
        let mut next = Vec::new();
        for Rectangle(axes) in rectangles {
            crate::interrupt::check()?;
            if disjoint_axes(&axes, &target)? {
                #[cfg(test)]
                count_test_rectangles(1);
                next.push(Rectangle(axes));
                continue;
            }

            // Partition by the first position outside the excluded product.
            let mut inside = axes;
            for (index, complement) in complements.iter().enumerate() {
                let outside = intersect(&inside[index], complement)?;
                if !outside.is_empty()? {
                    let mut piece = inside.clone();
                    piece[index] = outside;
                    #[cfg(test)]
                    count_test_rectangles(1);
                    next.push(Rectangle(piece));
                }
                if index + 1 < inside.len() {
                    inside[index] = intersect(&inside[index], target[index])?;
                    if inside[index].is_empty()? {
                        break;
                    }
                }
            }
        }
        if next.is_empty() {
            return Ok(Some((shape, next)));
        }
        rectangles = next;
    }
    Ok(Some((shape, rectangles)))
}

fn empty_axes(axes: &[&Type]) -> Result<bool> {
    for axis in axes {
        if axis.is_empty()? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn disjoint_axes(left: &[Type], right: &[&Type]) -> Result<bool> {
    for (a, b) in left.iter().zip(right) {
        if a.disjoint(b)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn possible_atoms(positive: &[&Type], negative: &[&Type]) -> Result<bool> {
    let mut atom = None;
    let mut members = Vec::<&Type>::new();
    let mut literal: Option<(&Type, &Datum)> = None;
    for dtype in positive.iter().copied() {
        // A fact belongs to at most one member of a family. A history state,
        // for instance, has exactly one payload, including the empty Deleted
        // one. The conjunction lists every set above a refinement, and may
        // interleave the members of several families.
        if dtype.disjoint_family().is_some() {
            if members.iter().any(|previous| previous.rival_member(dtype)) {
                return Ok(false);
            }
            members.push(dtype);
        }
        if dtype.refinement_parent().is_some() {
            continue;
        }
        let carrier = match dtype.logical_node() {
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
            if let Some(Node::Literal { primitive, value }) = dtype.logical_node() {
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
    let number = Type::builtin(BuiltinKind::Number);
    let negatives = (0..20).map(|literal| {
        number.literal(&literal.into()).map(|literal| string.product(&literal))
    }).collect::<Result<Vec<_>>>()?;
    let negative = negatives.iter().collect::<Vec<_>>();
    TEST_RECTANGLES.with(|counter| counter.set(Some(0)));
    let possible = possible(&[&positive], &negative);
    let count = TEST_RECTANGLES.with(|counter| counter.take());
    assert!(possible?);
    assert_eq!(count, Some(20));
    Ok(())
}

#[cfg(test)]
#[test]
fn ordered_literal_projections_partition_uniform_and_mixed_payloads() -> Result<()> {
    fn measure(size: usize, mixed: bool) -> Result<usize> {
        let null = Type::builtin(BuiltinKind::Null);
        let string = Type::builtin(BuiltinKind::String);
        let number = Type::builtin(BuiltinKind::Number);
        let payload = |i: usize| {
            if mixed && i % 2 == 0 {
                &string
            } else {
                &number
            }
        };
        let literals = (0..size)
            .map(|i| string.literal(&format!("part-{i}").into()))
            .collect::<Result<Vec<_>>>()?;
        let field = ["1".into()];
        let original = Type::combine_parts(
            literals
                .iter()
                .enumerate()
                .map(|(i, literal)| literal.product(payload(i))),
            true,
        )?;
        let mut remaining = original.clone();
        let (result, work) = crate::interrupt::measured_work(|| -> Result<()> {
            for (i, literal) in literals.into_iter().enumerate() {
                let selected = remaining.restrict_projection(&field, &literal, &null)?;
                assert_eq!(selected, literal.product(payload(i)));
                let excluded = literal.negate().without_null(&null)?;
                remaining = remaining.restrict_projection(&field, &excluded, &null)?;
                assert!(remaining.subtype(&original)?);
            }
            assert!(remaining.is_empty()?);
            Ok(())
        });
        result?;
        Ok(work)
    }

    let sizes = [8, 32, 64, 128];
    for mixed in [false, true] {
        let work = sizes
            .map(|size| measure(size, mixed))
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
        eprintln!(
            "literal alternatives {sizes:?}, mixed payloads {mixed}: {work:?} charged operations"
        );
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn projection_and_field_restriction_use_the_same_product_difference() -> Result<()> {
    let null = Type::builtin(BuiltinKind::Null);
    let number = Type::builtin(BuiltinKind::Number);
    let string = Type::builtin(BuiltinKind::String);
    let one = number.literal(&1.into())?;
    let two = number.literal(&2.into())?;
    let pair = |a: &Type, b: &Type| {
        Type::named_product(&[("a".into(), a.clone()), ("b".into(), b.clone())])
    };
    let input = pair(&one.join(&two)?, &string)?;
    let excluded = pair(&one, &string)?;
    let by_tuple = input.intersection(&excluded.negate())?;
    let by_field = input.restrict_projection(&["a".into()], &one.negate(), &null)?;
    for narrower in [&by_tuple, &by_field] {
        let projected = narrower.role_projection("a", &null)?.unwrap();
        assert_eq!(projected.dtype, two);
    }
    let label = string.literal(&"kept".into())?;
    let narrowed = by_tuple.restrict_projection(&["b".into()], &label, &null)?;
    assert_eq!(narrowed.role_projection("b", &null)?.unwrap().dtype, label);
    assert_eq!(narrowed.role_projection("a", &null)?.unwrap().dtype, two);
    Ok(())
}

#[cfg(test)]
#[test]
fn literal_types_use_exact_canonical_values_and_the_base_carrier() -> Result<()> {
    let number = Type::builtin(BuiltinKind::Number);
    let integer = Type::refined(number.clone(), Predicate::Integer);
    let decimal = number.literal(&Datum::Number(1.0))?;
    let refined = integer.literal(&Datum::Integer(1))?;
    let unsigned = number.literal(&Datum::Unsigned(1))?;
    assert_eq!(decimal, refined);
    assert_eq!(decimal, unsigned);
    assert_eq!(
        number.literal(&Datum::Number(2.0_f64.powi(63)))?,
        number.literal(&Datum::Unsigned(1 << 63))?
    );
    assert!(!decimal.disjoint(&refined)?);
    assert!(decimal.subtype(&integer)?);
    assert!(decimal.disjoint(&number.literal(&Datum::Integer(2))?)?);
    let time = Type::builtin(BuiltinKind::Time);
    assert_eq!(
        time.literal(&"2026-01-01".into())?,
        time.literal(&"2025-12-31T23:00:00-01:00".into())?
    );
    Ok(())
}

impl PartialEq for Type {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Base(left), Self::Base(right)) => left == right,
            (Self::Absent, Self::Absent) => true,
            (Self::OpaqueSubset { .. }, Self::OpaqueSubset { .. }) | (Self::Set(_), Self::Set(_)) => {
                self.identity() == other.identity()
            }
            _ => false,
        }
    }
}

impl std::hash::Hash for Type {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Absent => 0u8.hash(state),
            Self::Base(base) => base.hash(state),
            _ => self.identity().hash(state),
        }
    }
}

impl Eq for Type {}

#[test]
fn finite_literal_exclusions_share_prefixes_and_keep_the_same_identity() -> Result<()> {
    let number = Type::builtin(BuiltinKind::Number);
    let integer = Type::refined(number, Predicate::Integer);
    let literals = (0..100).map(|value| integer.literal(&value.into()))
        .collect::<Result<Vec<_>>>()?;
    let excluding = |literals: &mut dyn Iterator<Item = &Type>| {
        literals.fold(Ok(integer.clone()), |base, literal| base?.restrict(&literal.negate()))
    };
    let forward = excluding(&mut literals.iter())?;
    let reverse = excluding(&mut literals.iter().rev())?;
    assert_eq!(forward, reverse);
    assert!(forward.subtype(&integer)?);
    assert!(forward.disjoint(&literals[90])?);
    let remaining = integer.literal(&101.into())?;
    assert!(!forward.disjoint(&remaining)?);
    let null = Type::builtin(BuiltinKind::Null);
    let disjoint = literals[90].union(&null)?;
    let overlapping = remaining.union(&null)?;
    assert!(forward.disjoint(&disjoint)? && disjoint.disjoint(&forward)?);
    assert!(!forward.disjoint(&overlapping)? && !overlapping.disjoint(&forward)?);
    let decoded = crate::storage::test_support::roundtrip(&forward)?;
    assert_eq!(forward, decoded);
    Ok(())
}

#[test]
fn positional_roles_distinguish_flat_and_nested_products() -> Result<()> {
    let number = Type::builtin(BuiltinKind::Number);
    let null = Type::builtin(BuiltinKind::Null);
    let pair = number.product(&number);
    let nested = Type::positioned(vec![pair.clone(), number.clone()]);
    let triple = Type::positioned(vec![number.clone(); 3]);
    assert_eq!(pair.product(&number), triple);
    assert_eq!(number.product(&pair), triple);
    let fields = triple.product_layout(&null)?.unwrap();
    assert_eq!(fields.iter().map(|field| field.name.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
    assert_eq!(nested.role_projection("1", &null)?.unwrap().dtype, pair);
    assert!(triple.disjoint(&nested)?);
    assert!(!triple.subtype(&nested)? && !nested.subtype(&triple)?);
    assert_eq!(triple.union(&nested)?.product_layout(&null)?, None);
    let one = number.literal(&Datum::Integer(1))?;
    let narrowed = triple.restrict_projection(&["2".into()], &one, &null)?;
    assert_eq!(narrowed.role_projection("2", &null)?.unwrap().dtype, one);
    let narrowed = nested.restrict_projection(&["1".into(), "2".into()], &one, &null)?;
    let first = narrowed.role_projection("1", &null)?.unwrap().dtype;
    assert_eq!(first.role_projection("2", &null)?.unwrap().dtype, one);
    let decoded = crate::storage::test_support::roundtrip(&triple)?;
    assert_eq!(triple, decoded);

    Ok(())
}

#[test]
fn positional_product_keeps_correlations_and_mixed_operands() -> Result<()> {
    let number = Type::builtin(BuiltinKind::Number);
    let string = Type::builtin(BuiltinKind::String);
    let boolean = Type::builtin(BuiltinKind::Bool);
    let null = Type::builtin(BuiltinKind::Null);
    let unit = Type::builtin(BuiltinKind::Unit);
    let one = number.literal(&Datum::Integer(1))?;
    let two = number.literal(&Datum::Integer(2))?;
    let a = string.literal(&Datum::from("a"))?;
    let b = string.literal(&Datum::from("b"))?;
    let left = one.product(&a);
    let right = two.product(&b);
    let correlated = left.union(&right)?;
    let (result, widths) = Type::positional_product([correlated, boolean.clone()])?;
    assert_eq!(widths, [2, 1]);
    assert!(left.product(&boolean).subtype(&result)?);
    assert!(right.product(&boolean).subtype(&result)?);
    assert!(one.product(&b).product(&boolean).disjoint(&result)?);
    assert_eq!(result.role_projection("2", &null)?.unwrap().dtype, a.union(&b)?);
    assert_eq!(result.role_projection("3", &null)?.unwrap().dtype, boolean);

    let mixed = [
        left.union(&right.product(&unit))?,
        left.union(&Type::named_product(&[("a".into(), one), ("b".into(), a)])?)?,
        left.union(&number)?,
        left.union(&null)?,
    ];
    for operand in mixed {
        let (result, widths) = Type::positional_product([operand.clone(), unit.clone()])?;
        assert_eq!(widths, [1, 1]);
        assert_eq!(result.role_projection("1", &null)?.unwrap().dtype, operand);
    }
    Ok(())
}

#[test]
fn finite_complements_extend_a_nullable_scalar_exclusion() -> Result<()> {
    let number = Type::builtin(BuiltinKind::Number);
    let integer = Type::refined(number.clone(), Predicate::Integer);
    let null = Type::builtin(BuiltinKind::Null);
    let one = number.literal(&Datum::Integer(1))?;
    let two = number.literal(&Datum::Integer(2))?;
    let three = number.literal(&Datum::Integer(3))?;
    let first = integer.union(&null)?.restrict(&one.union(&two)?.negate())?;
    let narrowed = first.restrict(&two.union(&three)?.negate())?;
    let present = narrowed.without_null(&null)?;
    assert!(present.logical_node().is_none());
    assert!(matches!(present.expanded_set_node(), Some(Node::Intersection { .. })));
    assert!(narrowed.disjoint(&one.union(&two)?.union(&three)?)?);
    assert!(null.subtype(&narrowed)?);
    assert!(number.literal(&Datum::Integer(4))?.subtype(&narrowed)?);
    let other = integer.restrict(&two.union(&three)?.negate())?;
    assert_eq!(first.without_null(&null)?.restrict(&other)?, present);
    Ok(())
}

#[test]
fn members_of_one_family_are_disjoint_and_plain_subsets_are_not() -> Result<()> {
    let key = |name: &str| NominalDeclKey {
        namespace: "demo".into(),
        name: name.into(),
    };
    let root = Type::Base(BaseIdentity::Declared(key("Order")));
    let member = |family: &str, name: &str| Type::family_member(key(family), key(name), root.clone());
    let (paid, open) = (member("Status", "Paid"), member("Status", "Open"));
    assert!(paid.disjoint(&open)?);
    assert!(paid.intersection(&open)?.is_empty()?);
    assert!(paid.subtype(&open.negate())?);
    assert!(!paid.disjoint(&paid)?);
    assert!(paid.subtype(&root)? && !root.subtype(&paid.union(&open)?)?);

    // Nothing is known between families, or about a subset outside them,
    // whatever the declarations are called.
    let plain = Type::subset(key("Paid"), root.clone());
    assert_ne!(plain, paid);
    for other in [&member("Channel", "Web"), &plain, &Type::subset(key("Vip"), root.clone())] {
        assert!(!paid.disjoint(other)?);
        assert!(!paid.intersection(other)?.is_empty()?);
    }

    // A name alone is no evidence: subsets spelled like the reserved
    // carriers of history branches stay ordinary subsets.
    let spelled = |label: &str| {
        Type::subset(
            NominalDeclKey {
                namespace: "@sdk".into(),
                name: format!("history:branch:{label}:4:demoOrder"),
            },
            root.clone(),
        )
    };
    assert!(!spelled("1").disjoint(&spelled("2"))?);
    assert!(!spelled("1").intersection(&spelled("deleted"))?.is_empty()?);

    // Everything inside a member is outside its rivals, through any
    // number of refinements and whatever other families lie in between.
    let inside = |name: &str, parent: &Type| Type::subset(key(name), parent.clone());
    let web = Type::family_member(key("Channel"), key("Web"), paid.clone());
    let large = inside("Large", &web);
    for narrowed in [&inside("Late", &paid), &web, &large] {
        assert!(narrowed.disjoint(&open)? && open.disjoint(narrowed)?);
        assert!(narrowed.disjoint(&inside("Stale", &open))?);
        assert!(narrowed.intersection(&open)?.is_empty()?);
        assert!(!narrowed.disjoint(&paid)?);
        assert!(narrowed.subtype(&paid)?);
    }
    assert!(paid.restrict(&inside("Late", &root))?.disjoint(&open)?);
    // A conjunction may list a member of another family between two rivals.
    let all = |parts: &[&Type]| Type::from(Node::Intersection {
        parts: parts.iter().map(|part| (*part).clone()).collect(),
    });
    let channel = member("Channel", "Web");
    assert!(all(&[&paid, &channel, &open]).is_empty()?);
    assert!(all(&[&channel, &paid, &member("Channel", "Shop")]).is_empty()?);
    assert!(!all(&[&paid, &channel]).is_empty()?);

    // The declaration is disjointness of members under one parent. It
    // says nothing about a member nested in another member, or about
    // members whose parents differ.
    let nested = Type::family_member(key("Status"), key("Refunded"), paid.clone());
    assert!(!nested.disjoint(&paid)? && !nested.intersection(&paid)?.is_empty()?);
    assert!(nested.disjoint(&open)?, "it is inside Paid, a rival of Open");
    let elsewhere = Type::family_member(key("Status"), key("Open"), inside("Vip", &root));
    assert!(!paid.disjoint(&elsewhere)?);
    assert!(!paid.intersection(&elsewhere)?.is_empty()?);

    // The family is part of the type in every encoding.
    let restored: Type = serde_json::from_value(serde_json::to_value(&paid).unwrap()).unwrap();
    assert_eq!(restored, paid);
    assert!(restored.disjoint(&open)?);
    for bytes in [rmp_serde::to_vec_named(&paid), rmp_serde::to_vec(&paid)] {
        let restored: Type = rmp_serde::from_slice(&bytes.unwrap()).unwrap();
        assert_eq!(restored.disjoint_family(), Some(&key("Status")));
    }
    let restored: Type = rmp_serde::from_slice(&rmp_serde::to_vec(&plain).unwrap()).unwrap();
    assert_eq!(restored, plain);
    assert_eq!(restored.disjoint_family(), None);
    Ok(())
}

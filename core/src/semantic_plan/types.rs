//! Owned static types. Cell addresses do not participate in a type's normal form.
use super::dates::Unit;
use super::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};
use crate::{
    sets::{Component, Node, Predicate},
    storage::cell_operation::Datum,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
};

thread_local! {
    static PROOFS: RefCell<Option<ProofMemo>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct ProofMemo {
    empty: HashMap<Type, bool>,
    restrictions: HashMap<Restriction, Type>,
}

#[derive(PartialEq, Eq, Hash)]
enum Restriction {
    Value(Type, Type),
    Projection(Type, Vec<String>, Type, Type),
}

// Do not keep every temporary branch type alive for an entire rebuild.
const PROOF_MEMO_CAPACITY: usize = 8192;
#[derive(Clone, Debug, Default, PartialEq, Hash, Deserialize)]
pub(crate) enum Type {
    #[default]
    Absent,
    Base(BaseIdentity),
    OpaqueSubset {
        declaration: NominalDeclKey,
        parent: Box<Type>,
    },
    Set(std::sync::Arc<Node<Type>>),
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
                let address = std::sync::Arc::as_ptr(node);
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
            match dtype.carrier().set_node() {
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

        let primitive = match self.carrier().set_node() {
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

    /// Enumerate an exact finite bound in its canonical literal carriers.
    pub(crate) fn finite_literals(&self) -> Option<Vec<(Self, Datum)>> {
        let alternatives = match self.set_node() {
            Some(Node::Union { parts }) => parts,
            _ => std::slice::from_ref(self),
        };
        alternatives
            .iter()
            .map(|part| match part.set_node() {
                Some(Node::Literal { primitive, value }) => {
                    Some((primitive.clone(), value.clone()))
                }
                _ => None,
            })
            .collect()
    }

    pub(crate) fn component(
        &self,
        side: &str,
        internal: bool,
        null: &Self,
    ) -> Result<Option<Self>> {
        let field = if internal {
            Field::Side(side)
        } else {
            Field::Positional(side)
        };
        Ok(self
            .project_field(field, null)?
            .map(|projection| projection.dtype))
    }

    pub(crate) fn named_path(&self, name: &str, null: &Self) -> Result<Option<Vec<String>>> {
        Ok(self
            .project_field(Field::Named(name), null)?
            .and_then(|projection| projection.uniform_path().map(<[_]>::to_vec)))
    }

    pub(crate) fn role_projection(
        &self,
        name: &str,
        null: &Self,
    ) -> Result<Option<FieldProjection>> {
        if let Some(projection) = self.project_field(Field::Named(name), null)? {
            return Ok(Some(projection));
        }
        if matches!(name, "left" | "right") {
            return self.project_field(Field::Positional(name), null);
        }
        Ok(None)
    }

    /// The roles of a common product layout, including the empty role list
    /// of a positional product. Layouts that disagree have no shared list.
    pub(crate) fn product_layout(&self, null: &Self) -> Result<Option<&[Component<Self>]>> {
        if let Some(Node::Product { fields, .. }) = self.set_node() {
            return Ok(Some(fields));
        }
        let Some(products) = self.product_alternatives(null)? else {
            return Ok(None);
        };
        let Some((first, rest)) = products.split_first() else {
            return Ok(None);
        };
        let layout = |fields: &[Component<Self>]| {
            fields
                .iter()
                .map(|field| (field.name.clone(), field.path.clone()))
                .collect::<Vec<_>>()
        };
        let expected = layout(first.0);
        Ok(rest
            .iter()
            .all(|(fields, _)| layout(fields) == expected)
            .then_some(first.0))
    }

    fn project_field(&self, field: Field<'_>, null: &Self) -> Result<Option<FieldProjection>> {
        // A simple product already is a rectangle. Keep ordinary tuple reads
        // proportional to the length of the selected path.
        if let Some(Node::Product {
            left,
            right,
            fields,
        }) = self.set_node()
        {
            let Some(path) = field.path(fields) else {
                return Ok(None);
            };
            let dtype = if left.is_empty()? || right.is_empty()? {
                Self::empty()
            } else {
                project_pair(left, right, &path, null)?
            };
            let roles = fields.iter().map(|field| field.name.clone()).collect();
            let alternatives = vec![ProjectionAlternative {
                roles,
                path,
                input: self.clone(),
            }];
            return Ok(Some(FieldProjection {
                dtype,
                alternatives,
            }));
        }
        let Some(products) = self.product_alternatives(null)? else {
            return Ok(None);
        };
        let mut values = Vec::new();
        if !self.disjoint(null)? {
            values.push(null.clone());
        }
        let products = products
            .into_iter()
            .map(|(shape, rectangles)| {
                let path = field.path(shape)?;
                Some((shape, rectangles, path))
            })
            .collect::<Option<Vec<_>>>();
        let Some(products) = products else {
            return Ok(None);
        };
        // Most named products keep a role at the same position. There is no
        // runtime layout test in that case, so avoid rebuilding a second
        // union of every input rectangle just to describe its single path.
        if let Some((shape, _, path)) = products.first() {
            if products.iter().all(|(_, _, other)| other == path) {
                for (_, rectangles, _) in &products {
                    for Rectangle(left, right) in rectangles {
                        values.push(project_pair(left, right, path, null)?);
                    }
                }
                return Ok(Some(FieldProjection {
                    dtype: Self::join_parts(values)?,
                    alternatives: vec![ProjectionAlternative {
                        roles: shape.iter().map(|field| field.name.clone()).collect(),
                        path: path.clone(),
                        input: self.clone(),
                    }],
                }));
            }
        }
        let mut alternatives = BTreeMap::<_, ProjectionAlternative>::new();
        for (shape, rectangles, path) in products {
            let mut input = Vec::new();
            for rectangle in rectangles {
                values.push(project_pair(&rectangle.0, &rectangle.1, &path, null)?);
                if matches!(field, Field::Named(_)) {
                    input.push(rectangle.rebuild(shape, null)?);
                }
            }
            let roles = shape
                .iter()
                .map(|field| field.name.clone())
                .collect::<Vec<_>>();
            let input = Self::join_parts(input)?;
            if let Some(alternative) = alternatives.get_mut(&roles) {
                alternative.input = alternative.input.join(&input)?;
            } else {
                alternatives.insert(roles.clone(), ProjectionAlternative { roles, path, input });
            }
        }
        if alternatives.is_empty() && matches!(field, Field::Named(_)) {
            return Ok(None);
        }
        Ok(Some(FieldProjection {
            dtype: Self::join_parts(values)?,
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
            || Restriction::Projection(self.clone(), roles.to_vec(), bound.clone(), null.clone()),
            || self.restrict_field(&[], roles, bound, null),
        )
    }

    fn restrict_field(
        &self,
        sides: &[String],
        roles: &[String],
        bound: &Self,
        null: &Self,
    ) -> Result<Self> {
        if sides.is_empty() && roles.is_empty() {
            return self.restrict(bound);
        }
        let Some(products) = self.product_alternatives(null)? else {
            return Ok(self.clone());
        };
        let mut retained = Vec::new();
        if !self.disjoint(null)? && null.subtype(bound)? {
            retained.push(null.clone());
        }
        for (shape, rectangles) in products {
            let path;
            let (sides, roles) = if sides.is_empty() {
                let (name, roles) = roles.split_first().expect("nonempty role path");
                let Some(found) = Field::Named(name)
                    .path(shape)
                    .or_else(|| Field::Positional(name).path(shape))
                else {
                    return Ok(self.clone());
                };
                path = found;
                (path.as_slice(), roles)
            } else {
                (sides, roles)
            };
            let (side, rest) = sides.split_first().ok_or("empty product field path")?;
            for Rectangle(left, right) in rectangles {
                let kept = if side == "left" {
                    Rectangle(left.restrict_field(rest, roles, bound, null)?, right)
                } else {
                    Rectangle(left, right.restrict_field(rest, roles, bound, null)?)
                };
                if !kept.0.is_empty()? && !kept.1.is_empty()? {
                    retained.push(kept.rebuild(shape, null)?);
                }
            }
        }
        Self::join_parts(retained)
    }

    fn product_alternatives<'a>(&'a self, null: &Self) -> Result<Option<Vec<ProductTerm<'a>>>> {
        let mut products = Vec::new();
        for term in self.dnf(false)? {
            let Some((positive, negative)) = split_term(term) else {
                continue;
            };
            if let Some(product) = product_rectangles(&positive, &negative, Type::restrict)? {
                if !product.1.is_empty() {
                    products.push(product);
                }
            } else if !positive.contains(&null) && possible_atoms(&positive, &negative)? {
                return Ok(None);
            }
        }
        Ok(Some(products))
    }

    pub(crate) fn restrict(&self, bound: &Self) -> Result<Self> {
        Self::restrict_cached(
            || Restriction::Value(self.clone(), bound.clone()),
            || self.restrict_type(bound),
        )
    }

    fn restrict_cached(
        key: impl FnOnce() -> Restriction,
        restrict: impl FnOnce() -> Result<Self>,
    ) -> Result<Self> {
        let key = PROOFS.with(|memo| memo.borrow().is_some()).then(key);
        if let Some(key) = &key {
            if let Some(proved) =
                PROOFS.with(|memo| memo.borrow().as_ref()?.restrictions.get(key).cloned())
            {
                crate::interrupt::check()?;
                return Ok(proved);
            }
        }
        crate::interrupt::count_planning_work(crate::interrupt::WorkKind::SqlTypeRestrictions);
        let proved = restrict()?;
        if let Some(key) = key {
            PROOFS.with(|memo| {
                let mut memo = memo.borrow_mut();
                let entries = &mut memo.as_mut().expect("active type proof memo").restrictions;
                if entries.len() < PROOF_MEMO_CAPACITY {
                    entries.insert(key, proved.clone());
                }
            });
        }
        Ok(proved)
    }

    fn restrict_type(&self, bound: &Self) -> Result<Self> {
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
            if let Some(Node::Union { parts }) = alternatives.set_node() {
                let parts = parts
                    .iter()
                    .map(|part| part.restrict(other))
                    .collect::<Result<Vec<_>>>()?;
                return Self::join_parts(parts);
            }
        }
        self.intersection(bound)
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

    /// A restriction can retain many distinct literal alternatives at once.
    /// Normalize that union once, without re-proving disjointness of every
    /// prefix of the same alternatives.
    fn join_parts(mut parts: Vec<Self>) -> Result<Self> {
        let null = Self::builtin(BuiltinKind::Null);
        let mut have_null = false;
        parts.retain(|part| {
            if part == &null {
                return !std::mem::replace(&mut have_null, true);
            }
            !matches!(part.set_node(), Some(Node::Empty))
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

    /// Distinct literal values of one carrier cannot absorb one another.
    /// The same proof applies to products distinguished by a literal side.
    fn disjoint_literal_alternatives(&self, other: &Self) -> Result<bool> {
        if ![self, other]
            .iter()
            .any(|value| matches!(value.set_node(), Some(Node::Union { .. })))
        {
            return Ok(false);
        }
        let parts = [self, other]
            .into_iter()
            .flat_map(|value| match value.set_node() {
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
        Self::combine_parts([self.clone(), other.clone()], union)
    }

    fn combine_parts(values: impl IntoIterator<Item = Self>, union: bool) -> Result<Self> {
        let mut parts = BTreeMap::new();
        for value in values {
            let children = match value.set_node() {
                Some(Node::Union { parts }) if union => parts.as_slice(),
                Some(Node::Intersection { parts }) if !union => parts.as_slice(),
                _ => std::slice::from_ref(&value),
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
        match self.set_node() {
            Some(Node::Product { left, right, .. }) => {
                return Ok(left.is_empty()? || right.is_empty()?);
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
        if let Some(empty) =
            PROOFS.with(|memo| memo.borrow().as_ref()?.empty.get(self).copied())
        {
            crate::interrupt::check()?;
            return Ok(empty);
        }
        let mut empty = true;
        for term in self.dnf(false)? {
            if possible(term)? {
                empty = false;
                break;
            }
        }
        PROOFS.with(|memo| {
            if let Some(memo) = memo.borrow_mut().as_mut() {
                if memo.empty.len() < PROOF_MEMO_CAPACITY {
                    memo.empty.insert(self.clone(), empty);
                }
            }
        });
        Ok(empty)
    }

    pub(crate) fn with_proof_memo<T>(evaluate: impl FnOnce() -> T) -> T {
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
            (Some(Node::Union { parts: left }), Some(Node::Union { parts: right })) => {
                if let Some(covered) = Self::literal_partition_subtype(left, right)? {
                    return Ok(covered);
                }
            }
            (_, Some(Node::Union { parts })) if parts.contains(self) => return Ok(true),
            _ => {}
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
            (Some(Node::Literal { .. }), Some(Node::Literal { .. })) => {
                return Ok(self != other);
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

    fn dnf(&self, negated: bool) -> Result<Vec<Term<'_>>> {
        crate::interrupt::check()?;
        if let Some(parent) = self.refinement_parent() {
            let mut terms = parent.dnf(negated)?;
            if negated {
                terms.push(vec![(self, true)]);
            } else {
                for term in &mut terms {
                    term.push((self, false));
                }
            }
            return Ok(terms);
        }
        Ok(match self.set_node() {
            Some(Node::Empty) if negated => vec![vec![]],
            Some(Node::Any) if !negated => vec![vec![]],
            Some(Node::Empty | Node::Any) => vec![],
            Some(Node::Negate { parent }) => return parent.dnf(!negated),
            Some(node @ (Node::Union { parts } | Node::Intersection { parts })) => {
                let union = matches!(node, Node::Union { .. }) != negated;
                let mut out = if union { Vec::new() } else { vec![Vec::new()] };
                for part in parts {
                    let mut terms = part.dnf(negated)?;
                    if union {
                        out.extend(terms);
                    } else if terms.is_empty() {
                        return Ok(Vec::new());
                    } else if terms.len() == 1 {
                        // A conjunction of ordinary exclusions is one term.
                        // Append its atoms without copying its growing prefix.
                        let atoms = terms.pop().unwrap();
                        for term in &mut out {
                            crate::interrupt::charge(1 + atoms.len())?;
                            term.extend_from_slice(&atoms);
                        }
                    } else {
                        let mut next = Vec::new();
                        for left in &out {
                            for right in &terms {
                                crate::interrupt::charge(1 + left.len() + right.len())?;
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
        })
    }
}

impl From<Node<Type>> for Type {
    fn from(node: Node<Type>) -> Self {
        Self::Set(node.into())
    }
}

type Term<'a> = Vec<(&'a Type, bool)>;

#[derive(Clone, Copy)]
enum LiteralPosition {
    Scalar,
    Left,
    Right,
}

impl LiteralPosition {
    const ALL: [Self; 3] = [Self::Scalar, Self::Left, Self::Right];

    fn literal(self, dtype: &Type) -> Option<(&Type, &Datum)> {
        let selected = match (self, dtype.set_node()) {
            (Self::Scalar, _) => dtype,
            (Self::Left, Some(Node::Product { left, .. })) => left,
            (Self::Right, Some(Node::Product { right, .. })) => right,
            _ => return None,
        };
        match selected.set_node() {
            Some(Node::Literal { primitive, value }) => Some((primitive, value)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Field<'a> {
    Named(&'a str),
    Positional(&'a str),
    Side(&'a str),
}

impl Field<'_> {
    fn path(self, fields: &[Component<Type>]) -> Option<Vec<String>> {
        match self {
            Self::Named(name) => fields
                .iter()
                .find(|field| field.name == name)
                .map(|field| field.path.clone()),
            Self::Side(side) => Some(vec![side.into()]),
            Self::Positional(side) if fields.is_empty() && matches!(side, "left" | "right") => {
                Some(vec![side.into()])
            }
            Self::Positional(_) => None,
        }
    }
}

pub(crate) struct FieldProjection {
    pub(crate) dtype: Type,
    pub(crate) alternatives: Vec<ProjectionAlternative>,
}

impl FieldProjection {
    pub(crate) fn uniform_path(&self) -> Option<&[String]> {
        let first = &self.alternatives.first()?.path;
        self.alternatives
            .iter()
            .all(|part| part.path == *first)
            .then_some(first)
    }
}

pub(crate) struct ProjectionAlternative {
    pub(crate) roles: Vec<String>,
    pub(crate) path: Vec<String>,
    pub(crate) input: Type,
}

struct Rectangle(Type, Type);
type ProductTerm<'a> = (&'a [Component<Type>], Vec<Rectangle>);

fn project_pair(left: &Type, right: &Type, path: &[String], null: &Type) -> Result<Type> {
    let (side, rest) = path.split_first().ok_or("empty product field path")?;
    let value = if side == "left" { left } else { right };
    rest.iter().try_fold(value.clone(), |value, side| {
        value
            .component(side, true, null)?
            .ok_or_else(|| "invalid product field path".into())
    })
}

impl Rectangle {
    fn rebuild(self, shape: &[Component<Type>], null: &Type) -> Result<Type> {
        let Self(left, right) = self;
        let mut fields = shape.to_vec();
        for field in &mut fields {
            field.dtype = project_pair(&left, &right, &field.path, null)?;
        }
        Ok(Node::Product {
            left,
            right,
            fields,
        }
        .into())
    }
}

fn same_roles(left: &[Component<Type>], right: &[Component<Type>]) -> bool {
    left.iter()
        .map(|field| &field.name)
        .eq(right.iter().map(|field| &field.name))
}

/// Whether the conjunction can have a fact. An opaque refinement represents an
/// arbitrary subset of its parent. A possible fact is not evidence of existence.
fn possible(term: Term<'_>) -> Result<bool> {
    let Some((positive, negative)) = split_term(term) else {
        return Ok(false);
    };
    if let Some((_, rectangles)) = product_rectangles(&positive, &negative, Type::intersection)? {
        return Ok(!rectangles.is_empty());
    }
    possible_atoms(&positive, &negative)
}

fn split_term(term: Term<'_>) -> Option<(Vec<&Type>, Vec<&Type>)> {
    let (mut positive, mut negative) = (Vec::new(), Vec::new());
    for (dtype, negated) in term {
        let (own, other) = if negated {
            (&mut negative, &positive)
        } else {
            (&mut positive, &negative)
        };
        if other.contains(&dtype) {
            return None;
        }
        own.push(dtype);
    }
    Some((positive, negative))
}

fn product_rectangles<'a>(
    positive: &[&'a Type],
    negative: &[&Type],
    intersect: impl Fn(&Type, &Type) -> Result<Type>,
) -> Result<Option<ProductTerm<'a>>> {
    if negative.is_empty() {
        if let [dtype] = positive {
            if let Some(Node::Product {
                left,
                right,
                fields,
            }) = dtype.set_node()
            {
                let rectangles = if left.is_empty()? || right.is_empty()? {
                    Vec::new()
                } else {
                    vec![Rectangle(left.clone(), right.clone())]
                };
                return Ok(Some((fields, rectangles)));
            }
        }
    }
    let Some(fields) = positive.iter().find_map(|dtype| match dtype.set_node() {
        Some(Node::Product { fields, .. }) => Some(fields.as_slice()),
        _ => None,
    }) else {
        return Ok(None);
    };
    let (mut left, mut right) = (Type::any(), Type::any());
    for dtype in positive.iter().copied() {
        match dtype.set_node() {
            Some(Node::Product {
                left: l,
                right: r,
                fields: other,
            }) if same_roles(fields, other) => {
                left = intersect(&left, l)?;
                right = intersect(&right, r)?;
            }
            _ if dtype.refinement_parent().is_some() => {}
            _ => return Ok(Some((fields, Vec::new()))),
        }
    }
    if left.is_empty()? || right.is_empty()? {
        return Ok(Some((fields, Vec::new())));
    }
    let mut rectangles = vec![Rectangle(left, right)];
    for dtype in negative {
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
        for Rectangle(x, y) in rectangles {
            crate::interrupt::check()?;
            if x.disjoint(left)? || y.disjoint(right)? {
                // A different discriminator (or a disjoint payload) excludes
                // nothing from this rectangle. Keep its axes unchanged instead
                // of accumulating irrelevant negated bounds on either axis.
                #[cfg(test)]
                count_test_rectangles(1);
                next.push(Rectangle(x, y));
                continue;
            }
            // Exclude the rectangle in two disjoint pieces. The second
            // piece only needs the part of x that wasn't emitted first.
            let outside_x = intersect(&x, &nl)?;
            if !outside_x.is_empty()? {
                #[cfg(test)]
                count_test_rectangles(1);
                next.push(Rectangle(outside_x, y.clone()));
            }
            let outside_y = intersect(&y, &nr)?;
            if !outside_y.is_empty()? {
                let inside_x = intersect(&x, left)?;
                if !inside_x.is_empty()? {
                    #[cfg(test)]
                    count_test_rectangles(1);
                    next.push(Rectangle(inside_x, outside_y));
                }
            }
        }
        if next.is_empty() {
            return Ok(Some((fields, next)));
        }
        rectangles = next;
    }
    Ok(Some((fields, rectangles)))
}

fn possible_atoms(positive: &[&Type], negative: &[&Type]) -> Result<bool> {
    let mut atom = None;
    let mut literal: Option<(&Type, &Datum)> = None;
    for dtype in positive.iter().copied() {
        if dtype.refinement_parent().is_some() {
            continue;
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

#[cfg(test)]
#[test]
fn ordered_literal_projection_partitions_fit_the_work_budget() -> Result<()> {
    // Gate 6a: the parts carry the same payload type or alternate between
    // Integer and String; both partitions cost the same.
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
        let field = ["left".into()];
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
        for (sizes, work) in sizes.windows(2).zip(work.windows(2)) {
            assert!(
                work[1] * sizes[0] * sizes[0] <= work[0] * sizes[1] * sizes[1],
                "work at {} and {} alternatives was {} and {}",
                sizes[0],
                sizes[1],
                work[0],
                work[1],
            );
        }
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
        a.product(b)
            .named_product(&[("a".into(), a.clone()), ("b".into(), b.clone())])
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

// Non-finite strides cannot be constructed by the set declaration boundary.
impl Eq for Type {}

#[test]
fn emptiness_proofs_charge_expanded_terms_to_the_engine_budget() {
    let alternative: Type = Node::Union {
        parts: vec![
            Type::builtin(BuiltinKind::Bool),
            Type::builtin(BuiltinKind::Number),
        ],
    }
    .into();
    let intersection: Type = Node::Intersection {
        parts: vec![alternative; 24],
    }
    .into();
    assert!(matches!(
        crate::interrupt::with_work_budget(|| intersection.is_empty()),
        Err(crate::CoreError::Limit(message)) if message == "TypeQL engine work budget of 4194304 operations exhausted"
    ));
}

//! The result of translating an expression: its SQL and what it is a fact
//! of. The identity of a fact is its base and payload; the base is static
//! unless the value may be a fact of several bases, where every alternative
//! carries its base (`ValueOp::Identity`). Values that meet (a lookup key and
//! the stored key, a probe and the groups, the operands of a comparison, the
//! parts of a union) are laid out alike: a fact of one base meeting facts of
//! several carries its base too.
use super::scope::RowsId;
use super::Planner;
use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};
use crate::semantic_plan::{Type, values::StaticType};
use crate::sets::Node;
use crate::sql::{relation::Expression, scalar};
use super::{defect, Result};
use crate::sql::relation::{Shape as Layout, TypeLayout, ValueOp};
use crate::sql::{scalar::PhysicalType, Sql};
use std::{collections::{HashMap, HashSet}, sync::Arc};

/// A value read in the carrier of its already narrowed logical type.
#[derive(Clone)]
pub(super) enum ReadKind {
    Scalar(PhysicalType),
    Reference { base: BaseIdentity, key: PhysicalType },
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Value {
    pub sql: Sql,
    pub shape: Access,
    pub layout: Arc<TypeLayout>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Access {
    /// A scalar, or a composite value as it is laid out.
    Plain,
    /// A fact of one base (or of a population without one, such as the
    /// values of an image): `sql` is its identity. `rows` are rows of the
    /// select whose fact it is, when it was read or found there.
    Fact {
        base: Option<BaseIdentity>,
        rows: Option<RowsId>,
        parts: Option<Arc<[String]>>,
        product: Option<Arc<ProductAccess>>,
    },
    /// Conditional paths to the rows where reference fields are read.
    Routes(Arc<FactRoutes>),
    Product(Arc<ProductAccess>),
    /// A fact of several bases read back from a column: its identity
    /// carries its base.
    EncodedIdentity,
}

/// Access information for a product's reference fields. Its components'
/// values live in the logical SQL product, independently of these paths.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct ProductAccess {
    layout: Layout,
    fields: Arc<[FieldAccess]>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FieldAccess {
    layout: Arc<TypeLayout>,
    access: Access,
    expression: Sql,
}

impl ProductAccess {
    fn of(layout: Layout, fields: Vec<Value>) -> Access {
        let fields = fields.into_iter().map(|field| FieldAccess {
            layout: field.layout,
            access: field.shape,
            expression: field.sql,
        }).collect();
        Access::Product(Arc::new(Self { layout, fields }))
    }

    fn without_part_proof(&self) -> Arc<Self> {
        Arc::new(Self {
            layout: self.layout,
            fields: self.fields.iter().cloned().map(|field| FieldAccess {
                layout: field.layout,
                access: field.access.without_part_proof(),
                expression: field.expression,
            }).collect(),
        })
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct FactRoutes {
    // All alternatives decode the very same row. Only the exact expression
    // carrying this proof may bypass the tag for a stored whole-set field.
    common_row: Option<(crate::sql::relation::SqlId, RowsId, Sql)>,
    arms: Arc<[(Sql, Value)]>,
    bases: Arc<[BaseIdentity]>,
    layout: Arc<TypeLayout>,
    total: bool,
    disjoint: bool,
}

impl FactRoutes {
    fn new(arms: Vec<(Sql, Value)>, disjoint: bool, layout: Arc<TypeLayout>) -> Self {
        let mut bases = Vec::new();
        let mut total = true;
        for (when, value) in &arms {
            for base in value.bases() {
                if !bases.contains(&base) { bases.push(base); }
            }
            total &= !when.may_raise()
                && !matches!(&value.shape, Access::Routes(choice) if !choice.total);
        }
        Self { common_row: None, arms: arms.into(), bases: bases.into(), layout, total, disjoint }
    }

    pub(super) fn arms(&self) -> &[(Sql, Value)] { &self.arms }
    pub(super) fn disjoint(&self) -> bool { self.disjoint }
}

impl Access {
    fn tagged(&self) -> bool {
        match self {
            Self::EncodedIdentity => true,
            Self::Routes(selection) => selection.layout.carries_nominal_sort(),
            Self::Product(product) | Self::Fact { base: None, product: Some(product), .. } => {
                product.fields.iter().any(|field| field.access.tagged())
            }
            _ => false,
        }
    }

    fn without_part_proof(self) -> Self {
        match self {
            Self::Fact { base, rows, product, .. } => Self::Fact {
                base, rows, parts: None,
                product: product.map(|product| product.without_part_proof()),
            },
            Self::Product(product) => Self::Product(product.without_part_proof()),
            Self::Routes(selection) => Self::Routes(Arc::new(FactRoutes::new(
                selection.arms().iter().map(|(when, value)| {
                    (when.clone(), value.clone().without_part_proof())
                }).collect(),
                selection.disjoint(),
                selection.layout.clone(),
            ))),
            shape => shape,
        }
    }
}

impl Value {
    pub fn plain(sql: Sql) -> Self {
        let layout = if sql.is_literal_null() {
            Arc::new(TypeLayout::Absent)
        } else {
            let present = Arc::new(TypeLayout::Scalar {
                carrier: sql.physical(), literal: sql.known_literal().cloned(),
            });
            if sql.nullable() { Arc::new(TypeLayout::Optional(present)) } else { present }
        };
        Self { sql, shape: Access::Plain, layout }
    }

    pub(super) fn with_sql(mut self, sql: Sql) -> Self {
        self.sql = sql;
        self
    }

    pub(super) fn with_type(mut self, layout: Arc<TypeLayout>) -> Self {
        self.layout = layout;
        self
    }

    pub(super) fn with_access(mut self, shape: Access) -> Self {
        self.shape = shape;
        self
    }

    fn product(sql: Sql, shape: Layout, fields: Vec<Self>) -> Self {
        let layout = Arc::new(TypeLayout::Product {
            shape, fields: fields.iter().map(|field| field.layout.clone()).collect(),
        });
        Self { sql, shape: ProductAccess::of(shape, fields), layout }
    }

    pub fn null() -> Self {
        Self::plain(Sql::null())
    }

    pub fn unit() -> Self {
        Self::product(Sql::value(ValueOp::Product(Layout::Unit), []), Layout::Unit, Vec::new())
    }

    pub fn fact(sql: Sql, base: Option<BaseIdentity>, rows: Option<RowsId>) -> Self {
        Self::plain(sql).as_fact(base, rows)
    }

    /// A recovered fact keeps the product key and the rows it identifies.
    pub fn as_fact(mut self, base: Option<BaseIdentity>, rows: Option<RowsId>) -> Self {
        let product = match self.shape {
            Access::Product(product) => Some(product),
            _ => None,
        };
        if let Some(base) = &base {
            if self.layout.nominal_root() != Some(base) {
                self.layout = Arc::new(TypeLayout::Reference {
                    base: base.clone(), key: self.layout,
                });
            }
        }
        self.shape = Access::Fact { base, rows, parts: None, product };
        self
    }

    pub(super) fn with_common_row(mut self, rows: RowsId, key: Sql) -> Self {
        if let Access::Routes(routes) = &mut self.shape {
            if routes.total && !self.sql.may_raise() {
                Arc::make_mut(routes).common_row = Some((self.sql.1, rows, key));
            }
        }
        self
    }

    pub(super) fn held_row(&self) -> Option<(RowsId, &Sql)> {
        match &self.shape {
            Access::Fact { rows: Some(at), .. } => Some((*at, &self.sql)),
            Access::Routes(routes) => {
                let (expression, at, key) = routes.common_row.as_ref()?;
                // Layout annotations do not restrict the value. A guard,
                // new choice or any other transformation ends the proof.
                let mut sql = &self.sql;
                while *expression != sql.1 {
                    let Expression::Value(ValueOp::TypedLayout(_), parts) = sql.0.as_ref() else {
                        return None;
                    };
                    sql = &parts[0];
                }
                Some((*at, key))
            }
            _ => None,
        }
    }

    pub fn from_part(mut self, part: Option<&super::scope::Part>) -> Self {
        if let (Access::Fact { parts, .. }, Some(population)) =
            (&mut self.shape, part.and_then(|part| part.population.as_ref()))
        {
            *parts = Some(Arc::from([population.included.clone()]));
        }
        self
    }

    pub fn possible_parts(&self) -> Option<Arc<[String]>> {
        match &self.shape {
            Access::Fact { parts, .. } => parts.clone(),
            Access::Routes(selection) => {
                let mut parts = std::collections::BTreeSet::new();
                for (_, value) in selection.arms() {
                    if value.always_null() { continue; }
                    parts.extend(value.possible_parts()?.iter().cloned());
                }
                Some(parts.into_iter().collect::<Vec<_>>().into())
            }
            _ => None,
        }
    }

    /// A recovered key carries the part selected by its logical type.
    /// This proof is about fact identity, never about other values a metric
    /// on that part might return.
    pub fn can_name_part(&self, part: Option<&super::scope::Part>) -> bool {
        match (self.possible_parts(), part) {
            (Some(known), Some(super::scope::Part { population: Some(population), .. })) =>
                known.iter().any(|key| !population.excludes(key)),
            _ => true,
        }
    }

    /// A template used to read several inputs cannot narrow to the parts
    /// of its first input. A single input retains its source proof.
    pub fn without_part_proof(mut self) -> Self {
        self.shape = self.shape.without_part_proof();
        self
    }

    /// The bases of the facts the value may be (empty for a value that is
    /// not a fact of a base).
    pub fn bases(&self) -> Vec<BaseIdentity> {
        let mut bases = Vec::new();
        self.collect_bases(&mut bases);
        bases
    }

    /// A metric on a union can be applied on one narrower, already held
    /// fact. Compare the outer identity on that path, before stripping a
    /// nominal tag or decomposing a tuple into lookup slots.
    pub(super) fn may_share_fact(&self, other: &Self) -> bool {
        fn overlap(a: &TypeLayout, b: &TypeLayout) -> bool {
            use TypeLayout::*;
            match (a, b) {
                (Absent, _) | (_, Absent) => false,
                (Encoded, _) | (_, Encoded) => true,
                (Optional(inner), _) => overlap(inner, b),
                (_, Optional(inner)) => overlap(a, inner),
                (Union(items), _) => items.iter().any(|item| overlap(item, b)),
                (_, Union(items)) => items.iter().any(|item| overlap(a, item)),
                (Reference { base: left, .. }, Reference { base: right, .. }) => left == right,
                (Product { shape: left, .. }, Product { shape: right, .. }) => left == right,
                (Scalar { .. }, Scalar { .. }) => true,
                (Scalar { carrier: PhysicalType::Variant, .. }, _)
                | (_, Scalar { carrier: PhysicalType::Variant, .. }) => true,
                _ => false,
            }
        }
        overlap(&self.layout, &other.layout)
    }

    fn collect_bases(&self, bases: &mut Vec<BaseIdentity>) {
        match &self.shape {
            Access::Fact {
                base: Some(base), ..
            } => {
                if !bases.contains(base) {
                    bases.push(base.clone());
                }
            }
            Access::Routes(selection) => bases.extend(selection.bases.iter().cloned()),
            _ => {}
        }
    }

    /// Whether the identity of the value carries its base: it may be a fact
    /// of several bases.
    pub fn tagged(&self) -> bool {
        self.shape.tagged()
    }

    fn product_view(&self) -> Option<&ProductAccess> {
        match &self.shape {
            Access::Product(product) | Access::Fact { base: None, product: Some(product), .. } => Some(product),
            _ => None,
        }
    }

    fn product_access(&self) -> Option<(Layout, usize)> {
        let product = self.product_view()?;
        matches!(product.layout, Layout::Product { .. }).then_some((product.layout, product.fields.len()))
    }

    fn product_field(&self, position: usize, carrier: PhysicalType) -> Self {
        let access = self.product_view().and_then(|product| product.fields.get(position));
        if let Some(field) = access {
            return Self { sql: field.expression.clone(), shape: field.access.clone(), layout: field.layout.clone() };
        }
        let sql = if self.sql.physical() == PhysicalType::Variant {
                Sql::value(ValueOp::Field { position, carrier }, [self.sql.clone()])
        } else {
            return Self::null();
        };
        let shape = if carrier == PhysicalType::Variant && self.tagged() {
            Access::EncodedIdentity
        } else {
            Access::Plain
        };
        let mut value = Self::plain(sql).with_access(shape);
        if matches!(value.shape, Access::EncodedIdentity) {
            value.layout = Arc::new(TypeLayout::Encoded);
        }
        value
    }

    fn product_fields(&self) -> Option<(Layout, Vec<Value>)> {
        let (layout, width) = self.product_access()?;
        Some((layout, (0..width).map(|position| {
            self.product_field(position, PhysicalType::Variant)
        }).collect()))
    }

    /// Compare fixed roles before projecting computed keys into columns.
    /// A guarded literal is either that literal or null. It cannot match
    /// a different non-null literal, even with null-safe tuple equality.
    pub(super) fn excludes_tuple_key(&self, probe: &Self) -> bool {
        fn different(mut stored: &Sql, probe: &Sql) -> bool {
            let Some(literal) = probe.constant() else { return false };
            if stored.physical() != probe.physical() || literal.physical() != probe.physical() {
                return false;
            }
            while let Expression::Value(ValueOp::Case, arms) = stored.0.as_ref() {
                let [_, value, other] = arms.as_slice() else { break };
                if !other.is_literal_null() { break; }
                stored = value;
            }
            stored.constant().is_some_and(|key| literal.sql_equal(key) == Some(false))
        }

        let (Some(left), Some(right)) = (self.product_view(), probe.product_view()) else {
            return false;
        };
        left.layout == right.layout && !self.sql.may_raise() && !probe.sql.may_raise()
            && left.fields.iter().zip(right.fields.iter()).any(|(a, b)| {
                !a.access.tagged() && !b.access.tagged()
                    && (different(&a.expression, &b.expression) || different(&b.expression, &a.expression))
            })
    }

    pub(super) fn guard_lookups(self, condition: &Sql) -> Self {
        use super::guard::guard_sql;
        if !self.sql.has_fallible_lookup() { return self; }
        let sql = guard_sql(&self.sql, condition);
        let shape = if let Some(product) = self.product_view() {
            let parts = (0..product.fields.len()).map(|position| {
                self.product_field(position, PhysicalType::Variant).guard_lookups(condition)
            }).collect();
            let shape = ProductAccess::of(product.layout, parts);
            match (&self.shape, shape) {
                (Access::Fact { base, rows, parts, .. }, Access::Product(product)) => Access::Fact {
                    base: base.clone(), rows: *rows, parts: parts.clone(), product: Some(product),
                },
                (_, shape) => shape,
            }
        } else {
            match &self.shape {
                Access::Routes(selection) => Access::Routes(Arc::new(FactRoutes::new(
                    selection.arms().iter().map(|(when, arm)| {
                        (guard_sql(when, condition), arm.clone().guard_lookups(condition))
                    }).collect(),
                    selection.disjoint(),
                    selection.layout.clone(),
                ))),
                shape => shape.clone(),
            }
        };
        Self { sql, shape, layout: self.layout }
    }

    pub(super) fn is_present_product(&self) -> bool {
        self.product_view().is_some() && !self.sql.nullable()
    }

    pub fn is_unit(&self) -> bool {
        self.product_view().is_some_and(|product| product.layout == Layout::Unit)
    }

    /// Whether the value is null on every row.
    pub fn always_null(&self) -> bool {
        always_null(&self.sql)
    }
}

impl Planner<'_> {
    /// Intern the role and leaf layout of a value from the semantic type and
    /// the selected physical identity of each reference it can contain.
    pub(super) fn with_layout(&mut self, value: Value, dtype: &Type) -> Result<Value> {
        let logical = self.component_layout(dtype)?;
        let value = value.with_type(logical);
        if let Some(layout) = self.selection_layout(dtype)? {
            Ok(self.layout_value(value, layout))
        } else {
            Ok(value)
        }
    }

    pub(super) fn selection_layout(&mut self, dtype: &Type) -> Result<Option<usize>> {
        if !dtype.has_product_type() && !matches!(dtype.logical_node(), Some(Node::Union { .. })) {
            return Ok(None);
        }
        let index = self.intern_type_layout(dtype)?;
        Ok((dtype.has_product_type() || self.layouts[index].carries_nominal_sort()).then_some(index))
    }

    fn layout_value(&self, mut value: Value, index: usize) -> Value {
        if !matches!(value.sql.0.as_ref(), Expression::Value(ValueOp::TypedLayout(known), _) if *known == index) {
            value.sql = Sql::value(ValueOp::TypedLayout(index), [value.sql]);
        }
        value
    }

    fn annotate_selection(&mut self, value: Value, declared: Option<usize>) -> Value {
        let ty = declared.or_else(|| {
            (value.layout.has_roles() || value.layout.carries_nominal_sort())
                .then(|| self.intern_layout(value.layout.clone()))
        });
        match ty {
            Some(index) => self.layout_value(value, index),
            None => value,
        }
    }

    pub(super) fn selection_type<'a>(&mut self, values: impl Iterator<Item = &'a Value>, declared: Option<usize>) -> Arc<TypeLayout> {
        match declared {
            Some(declared) => self.layouts[declared].clone(),
            None => TypeLayout::alternatives_of(values.map(|value| value.layout.clone())),
        }
    }

    fn intern_type_layout(&mut self, dtype: &Type) -> Result<usize> {
        if let Some(&known) = self.type_slots.get(dtype) {
            return known.ok_or_else(super::recoveries::cyclic_recovery);
        }
        // A selected key can itself contain a reference to this type.
        self.type_slots.insert(dtype.clone(), None);
        let layout = match self.type_layout(dtype) {
            Ok(layout) => layout,
            Err(error) => {
                self.type_slots.remove(dtype);
                return Err(error);
            }
        };
        let index = self.intern_layout(Arc::new(layout));
        self.type_slots.insert(dtype.clone(), Some(index));
        Ok(index)
    }

    fn intern_layout(&mut self, layout: Arc<TypeLayout>) -> usize {
        *self.logical_layouts.entry(layout.clone()).or_insert_with(|| {
            let index = self.layouts.len();
            self.layouts.push(layout);
            index
        })
    }

    fn component_layout(&mut self, dtype: &Type) -> Result<Arc<TypeLayout>> {
        let index = self.intern_type_layout(dtype)?;
        Ok(self.layouts[index].clone())
    }

    fn type_layout(&mut self, dtype: &Type) -> Result<TypeLayout> {
        let null = Type::builtin(BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        if clean.is_empty()? { return Ok(TypeLayout::Absent); }
        let layout = match clean.logical_node() {
            Some(Node::Union { parts }) => TypeLayout::Union(
                parts.iter().map(|part| self.component_layout(part)).collect::<Result<_>>()?,
            ),
            _ if clean.has_product_type() => {
                let roles = clean.product_layout(&null)?.ok_or_else(|| {
                    crate::CoreError::Internal("a product type has no common role layout".into())
                })?;
                let shape = self.shape(crate::formula::ValueShape::Roles(
                    roles.iter().map(|role| role.name.clone()).collect(),
                ));
                TypeLayout::Product {
                    shape,
                    fields: roles.iter().map(|role| self.component_layout(&role.dtype)).collect::<Result<_>>()?,
                }
            }
            Some(Node::Literal { value, .. }) => {
                let sql = crate::sql::literal(value)?;
                TypeLayout::Scalar { carrier: sql.physical(), literal: sql.constant().cloned().map(Arc::new) }
            }
            _ if clean == Type::builtin(BuiltinKind::Unit) =>
                TypeLayout::Product { shape: Layout::Unit, fields: Vec::new() },
            _ => {
                if let Some(base) = super::stored::nominal_domain(&clean)? {
                    let key = self.reference_identity(&clean)?;
                    let field = match key {
                        Some(key) => self.component_layout(&key)?,
                        None => Arc::new(TypeLayout::Scalar { carrier: PhysicalType::Variant, literal: None }),
                    };
                    self.domain_layout(&base);
                    TypeLayout::Reference { base, key: field }
                } else {
                    TypeLayout::Scalar { carrier: PhysicalType::logical(&clean)?, literal: None }
                }
            }
        };
        Ok(if dtype.disjoint(&null)? { layout } else { TypeLayout::Optional(Arc::new(layout)) })
    }

    pub(super) fn read_kind(&mut self, dtype: &Type) -> Result<Option<ReadKind>> {
        if let Some(kind) = self.read_kinds.get(dtype) { return Ok(kind.clone()); }
        let kind = self.carrier_of(dtype)?;
        self.read_kinds.insert(dtype.clone(), kind.clone());
        Ok(kind)
    }

    fn carrier_of(&self, dtype: &Type) -> Result<Option<ReadKind>> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        if dtype.has_product_type() || dtype.is_empty()? { return Ok(None); }
        if let Some(base) = super::stored::nominal_domain(&dtype)? {
            let Some(identity) = self.reference_identity(&dtype)? else { return Ok(None); };
            let key = PhysicalType::logical(&identity)?;
            return Ok((key != PhysicalType::Variant).then_some(ReadKind::Reference { base, key }));
        }
        let physical = PhysicalType::logical(&dtype)?;
        Ok((physical != PhysicalType::Variant).then_some(ReadKind::Scalar(physical)))
    }

    /// Read a value in the carrier requested by its consumer. This does
    /// no work when a constructed field already has its own carrier.
    pub(super) fn read_kind_value(&mut self, value: Value, kind: Option<&ReadKind>) -> Result<Value> {
        if value.sql.physical() != PhysicalType::Variant || matches!(value.shape, Access::Product(_)) {
            return Ok(value);
        }
        match kind {
            Some(ReadKind::Reference { base, key }) if value.tagged() => Ok(self.fact_of_base(&value, base, *key)),
            Some(ReadKind::Scalar(kind)) if !value.tagged() => {
                let sql = scalar::refine(&value.sql, PhysicalType::Variant, *kind, None)?;
                Ok(value.with_sql(sql))
            }
            _ => Ok(value),
        }
    }

    pub(super) fn field_value(&mut self, value: &Value, position: usize, carrier: PhysicalType) -> Value {
        if let Access::Routes(selection) = &value.shape {
            let arms = selection.arms().iter().map(|(when, arm)| {
                (when.clone(), self.field_value(arm, position, carrier))
            }).collect();
            return self.choice(arms, Value::null());
        }
        value.product_field(position, carrier)
    }

    fn role_names(&self, shape: Layout) -> Vec<String> {
        match shape {
            Layout::Product { roles: Some(roles), .. } => self.field_roles[&roles].clone(),
            Layout::Product { roles: None, arity } => (1..=arity).map(|index| index.to_string()).collect(),
            _ => Vec::new(),
        }
    }

    fn role_index(&self, shape: Layout, role: &str) -> Option<usize> {
        match shape {
            Layout::Product { roles: Some(layout), .. } =>
                self.field_roles[&layout].iter().position(|name| name == role),
            Layout::Product { roles: None, arity } =>
                role.parse::<usize>().ok().and_then(|position| position.checked_sub(1))
                    .filter(|position| *position < arity),
            _ => None,
        }
    }

    fn role_layout(&self, layout: &TypeLayout, role: &str) -> Arc<TypeLayout> {
        match layout {
            TypeLayout::Product { shape, fields } => self.role_index(*shape, role)
                .map_or_else(|| Arc::new(TypeLayout::Absent), |index| fields[index].clone()),
            TypeLayout::Union(parts) => TypeLayout::alternatives_of(
                parts.iter().map(|part| self.role_layout(part, role)),
            ),
            TypeLayout::Optional(inner) => TypeLayout::alternatives_of(
                [self.role_layout(inner, role), Arc::new(TypeLayout::Absent)].into_iter(),
            ),
            TypeLayout::Encoded => Arc::new(TypeLayout::Encoded),
            _ => Arc::new(TypeLayout::Absent),
        }
    }

    pub(super) fn role_value(&mut self, value: &Value, role: &str, carrier: PhysicalType) -> Value {
        if let Access::Routes(selection) = &value.shape {
            let arms = selection.arms().iter().map(|(when, arm)| {
                (when.clone(), self.role_value(arm, role, carrier))
            }).collect();
            return self.choice(arms, Value::null());
        }
        let position = value.product_access().and_then(|(shape, _)| self.role_index(shape, role));
        if let Some(position) = position {
            return value.product_field(position, carrier);
        }
        if value.sql.physical() != PhysicalType::Variant {
            return Value::null();
        }
        let layout = self.role_layout(&value.layout, role);
        let base = layout.nominal_root().cloned();
        // A tagged enclosing value also tags the references inside a
        // projected tuple, even if its own type would use bare keys.
        let encoded = carrier == PhysicalType::Variant
            && (layout.carries_nominal_sort() || (value.tagged() && layout.contains_nominal_sort()));
        let role = self.role_id(role);
        let sql = Sql::value(ValueOp::Role { role, carrier }, [value.sql.clone()]);
        let field = Value::plain(sql).with_type(layout);
        if encoded {
            field.with_access(Access::EncodedIdentity)
        } else if let Some(base) = base {
            field.as_fact(Some(base), None)
        } else {
            field
        }
    }

    pub(super) fn construct_product(&mut self, layout: Layout, fields: Vec<Value>) -> Value {
        // A computed product can become a UNION input before any declared
        // result type is visited. Its monomorphic references still need
        // domain shapes for the typed product layout used by lowering.
        for field in &fields {
            if let Access::Fact { base: Some(base), .. } = &field.shape {
                self.domain_layout(base);
            }
        }
        let sql = Sql::value(ValueOp::Product(layout), fields.iter().map(|field| field.sql.clone()));
        Value::product(sql, layout, fields)
    }

    pub(super) fn equal_values(&mut self, left: Value, right: Value, negated: bool) -> Result<Sql> {
        let dtype = self.selection_type([&left, &right].into_iter(), None);
        let (left, right) = self.meet(&left, &right);
        let (left, right, contract) = if [left.physical(), right.physical()].contains(&PhysicalType::Variant) {
            (left, right, Some(self.intern_layout(dtype)))
        } else {
            let (left, right) = super::values::scalar_pair(left, right)?;
            let typed = |value: Sql| {
                if value.is_untyped_null() { return value; }
                let physical = value.physical();
                let nullable = value.nullable();
                value.typed_nullable(physical, nullable)
            };
            (typed(left), typed(right), None)
        };
        let equal = Sql::value(ValueOp::Equal(negated), [left, right]);
        Ok(match contract {
            Some(index) => Sql::value(ValueOp::TypedLayout(index), [equal]),
            None => equal,
        })
    }

    pub(super) fn role_literal(part: &Type, role: &str) -> Result<Option<crate::datum::Datum>> {
        let null = Type::builtin(BuiltinKind::Null);
        let Some(fields) = part.product_layout(&null)? else { return Ok(None); };
        let Some(field) = fields.iter().find(|field| field.name == role) else { return Ok(None); };
        Ok(match field.dtype.logical_node() {
            Some(Node::Literal { value, .. }) => Some(value.clone()),
            _ => None,
        })
    }

    pub(super) fn discriminator(parts: &[&Type]) -> Result<Option<String>> {
        if parts.len() < 2 {
            return Ok(None);
        }
        let null = Type::builtin(BuiltinKind::Null);
        let Some(fields) = parts[0].product_layout(&null)? else { return Ok(None); };
        'roles: for field in fields.iter() {
            let mut literals = HashSet::new();
            for part in parts {
                let Some(literal) = Self::role_literal(part, &field.name)? else { continue 'roles; };
                if !literals.insert(literal) { continue 'roles; }
            }
            return Ok(Some(field.name.clone()));
        }
        Ok(None)
    }

    pub(super) fn type_matches(&mut self, value: &Value, dtype: &Type) -> Result<Sql> {
        if dtype == &Type::builtin(BuiltinKind::Null) {
            return Ok(value.sql.clone().is_null(false));
        }
        if let Some(Node::Union { parts }) = dtype.logical_node() {
            let tests = parts
                .iter()
                .map(|part| self.type_matches(value, part))
                .collect::<Result<Vec<_>>>()?;
            return Ok(Sql::predicates(false, true, tests));
        }
        if let Some(base) = super::stored::nominal_domain(dtype)? {
            return self.of_base(value, &base);
        }
        let null = Type::builtin(BuiltinKind::Null);
        if let Some(fields) = dtype.product_layout(&null)? {
            let shape = self.shape(crate::formula::ValueShape::Roles(
                fields.iter().map(|field| field.name.clone()).collect(),
            ));
            let mut tests = vec![Sql::value(ValueOp::ShapeMatches(shape), [value.sql.clone()])];
            for field in fields.iter() {
                let part = self.role_value(value, &field.name, PhysicalType::Variant);
                tests.push(self.type_matches(&part, &field.dtype)?);
            }
            return Ok(Sql::predicates(true, true, tests));
        }
        if dtype.subtype(&Type::builtin(BuiltinKind::Unit))? {
            return Ok(Sql::value(ValueOp::IsUnit, [value.sql.clone()]));
        }
        let physical = PhysicalType::logical(dtype)?;
        let source = value.sql.physical();
        if source != PhysicalType::Variant
            && source.common(physical) == PhysicalType::Variant
            && physical != PhysicalType::Variant
        {
            return Ok(Sql::bool(false));
        }
        let refined = scalar::refine(&value.sql, source, physical, None)?;
        if let Some(Node::Literal { value, .. }) = dtype.logical_node() {
            return Ok(Sql::value(ValueOp::Equal(false), [refined, crate::sql::literal(value)?]));
        }
        Ok(refined.is_null(true))
    }

    pub(super) fn reference_identity(&self, dtype: &Type) -> Result<Option<Type>> {
        if let Some(key) = self.history_identity(dtype)? {
            return Ok(Some(key));
        }
        Ok(self.reference_key_metric(dtype)?.map(|(_, dtype)| dtype))
    }

    pub(super) fn reference_key_metric(&self, dtype: &Type) -> Result<Option<(crate::storage::CellId, Type)>> {
        Ok(reference_key_metric(self.attempt, dtype)?)
    }

    /// The layout of the identity of facts of `base`.
    pub(super) fn domain_layout(&mut self, base: &BaseIdentity) -> usize {
        let Layout::Identity(domain) = self.shape(crate::formula::ValueShape::Domain(
            crate::model::FactDomain::Nominal(base.clone()),
        )) else {
            unreachable!("a domain shape is an identity");
        };
        domain
    }

    /// A choice between values: each where its condition holds, `fallback`
    /// elsewhere. Facts of several bases carry their bases.
    pub(super) fn choice(&mut self, arms: Vec<(Sql, Value)>, fallback: Value) -> Value {
        self.choose(arms, fallback, None)
    }

    pub(super) fn choose(&mut self, arms: Vec<(Sql, Value)>, fallback: Value, declared: Option<usize>) -> Value {
        // A choice with a fact among its alternatives keeps them: a fact is
        // read on the rows where it was found, and carries its base where
        // the other alternatives are of other kinds.
        let fact = |value: &Value| {
            matches!(
                value.shape,
                Access::Fact { .. } | Access::Routes(_) | Access::EncodedIdentity | Access::Product(_)
            )
        };
        let layout = self.selection_type(arms.iter().map(|(_, value)| value).chain([&fallback]), declared);
        let facts =
            !arms.is_empty() && (fact(&fallback) || arms.iter().any(|(_, value)| fact(value)));
        if !facts {
            let sql = Sql::case(
                arms.into_iter().map(|(when, value)| (when, value.sql)),
                fallback.sql,
            );
            let value = Value::plain(sql).with_type(layout);
            return self.annotate_selection(value, declared);
        }
        let mut alternatives = arms;
        if !fallback.always_null() {
            alternatives.push((Sql::bool(true), fallback));
        }
        // Products of the same layout can share one path for each
        // reference field. Keep product presence in the value DAG.
        if let Some((shape, width)) = alternatives.first().and_then(|(_, value)| value.product_access()) {
            if alternatives.iter().all(|(_, value)| value.product_access() == Some((shape, width))) {
                let mut fields = Vec::new();
                for position in 0..width {
                    let arms = alternatives.iter().map(|(when, value)| {
                        (when.clone(), self.field_value(value, position, PhysicalType::Variant))
                    }).collect();
                    fields.push(self.choice(arms, Value::null()));
                }
                let original = Sql::case(
                    alternatives.iter().map(|(when, value)| (when.clone(), value.sql.clone())),
                    Sql::null(),
                );
                // A reference slot may be encoded differently in different
                // alternatives even when the roles have the same shape.
                // Build that slot from its typed fields before reading it
                // back. Keep the missing-product marker separately.
                let sql = if fields.iter().any(Value::tagged) {
                    let product = Sql::value(
                        ValueOp::Product(shape),
                        fields.iter().map(|field| field.sql.clone()),
                    );
                    if original.nullable() {
                        Sql::case([(original.is_null(true), product)], Sql::null())
                    } else {
                        product
                    }
                } else {
                    original
                };
                let value = Value::product(sql, shape, fields).with_type(layout);
                return self.annotate_selection(value, declared);
            }
        }
        let mut selection = FactRoutes::new(alternatives, false, layout);
        if selection.total && selection.arms().iter().any(|(_, value)| matches!(value.shape, Access::Routes(_))) {
            selection = FactRoutes::new(combine_paths(selection.arms()), true, selection.layout.clone());
        }
        let tagged = selection.layout.carries_nominal_sort();
        let mut branches = Vec::new();
        for (when, value) in selection.arms() {
            branches.push((
                when.clone(),
                if tagged {
                    self.tag(value)
                } else {
                    value.sql.clone()
                },
            ));
        }
        let value = Value {
            sql: Sql::case(branches, Sql::null()),
            layout: selection.layout.clone(),
            shape: Access::Routes(Arc::new(selection)),
        };
        self.annotate_selection(value, declared)
    }

    /// Choose the first present value as a whole. A payload and its
    /// nominal sort must select the same operand, including after a read.
    pub(super) fn coalesce_values(&mut self, values: Vec<Value>, declared: Option<usize>) -> Value {
        let layout = self.selection_type(values.iter(), declared);
        if values.iter().all(|value| matches!(value.shape, Access::Plain)) {
            let value = Value::plain(Sql::value(ValueOp::Coalesce, values.into_iter().map(|value| value.sql))).with_type(layout);
            return self.annotate_selection(value, declared);
        }

        let tagged = layout.carries_nominal_sort();
        let arguments = values.iter().map(|value| {
            if tagged { self.tag(value) } else { value.sql.clone() }
        }).collect::<Vec<_>>();
        let sql = Sql::value(ValueOp::Coalesce, arguments);
        let template = values.iter().find(|value| !value.always_null());
        let value = match template {
            Some(template) if template.product_access().is_some_and(|layout| {
                values.iter().filter(|value| !value.always_null())
                    .all(|value| value.product_access() == Some(layout))
            }) => reshaped_layout(template, sql, tagged),
            _ if tagged => Value::plain(sql).with_access(Access::EncodedIdentity),
            Some(template) => match template.bases().as_slice() {
                [base] => Value::fact(sql, Some(base.clone()), None),
                _ => Value::plain(sql),
            },
            None => Value::plain(sql),
        };
        let value = value.with_type(layout);
        self.annotate_selection(value, declared)
    }

    /// The identity of the value carrying its base.
    pub(super) fn tag(&mut self, value: &Value) -> Sql {
        match &value.shape {
            Access::Fact {
                base: Some(base), ..
            } if !value.always_null() => {
                let domain = self.domain_layout(base);
                Sql::value(ValueOp::Identity(domain), [value.sql.clone()])
            }
            Access::Routes(arms) if !value.tagged() => {
                let branches = arms.arms()
                    .iter()
                    .map(|(when, arm)| (when.clone(), self.tag(arm)))
                    .collect::<Vec<_>>();
                Sql::case(branches, Sql::null())
            }
            Access::Product(product) | Access::Fact { base: None, product: Some(product), .. } => {
                let parts = (0..product.fields.len()).map(|position| {
                    let field = value.product_field(position, PhysicalType::Variant);
                    self.tag(&field)
                }).collect::<Vec<_>>();
                let tagged = Sql::value(ValueOp::Product(product.layout), parts);
                // A tuple read from a window/lookup may be absent as a whole.
                if value.sql.nullable() {
                    Sql::case([(value.sql.clone().is_null(true), tagged)], Sql::null())
                } else {
                    tagged
                }
            }
            _ => value.sql.clone(),
        }
    }

    /// The SQL of two values that meet, laid out alike: where either may be
    /// a fact of several bases, both carry their bases.
    pub(super) fn meet(&mut self, left: &Value, right: &Value) -> (Sql, Sql) {
        if !left.sql.nullable() && !right.sql.nullable() {
            if let (Some((left_shape, left_fields)), Some((shape, right_fields))) =
                (left.product_fields(), right.product_fields())
            {
                if left_shape == shape && left_fields.len() == right_fields.len() {
                    let (left, right): (Vec<_>, Vec<_>) = left_fields.iter().zip(&right_fields)
                        .map(|(left, right)| self.meet(left, right)).unzip();
                    return (Sql::value(ValueOp::Product(shape), left), Sql::value(ValueOp::Product(shape), right));
                }
            }
        }
        if self.selection_type([left, right].into_iter(), None).carries_nominal_sort() {
            (self.tag(left), self.tag(right))
        } else {
            (left.sql.clone(), right.sql.clone())
        }
    }

    /// A staged key is declared by its writer. Both a writer and a
    /// candidate reader use that declaration to choose the representation.
    pub(super) fn write_key(&mut self, value: &Value) -> Result<Sql> {
        self.key_in(value, &value.layout)
    }

    pub(super) fn lookup_key(&mut self, probe: &Value, target: &Value) -> Result<Sql> {
        self.key_in(probe, &target.layout)
    }

    fn key_in(&mut self, probe: &Value, layout: &TypeLayout) -> Result<Sql> {
        let mut compatible = Vec::new();
        let value = self.match_key(probe, layout, &mut compatible)?;
        Ok(if compatible.is_empty() {
            value
        } else {
            Sql::case([(Sql::predicates(true, true, compatible), value)], Sql::null())
        })
    }

    fn match_key(&mut self, probe: &Value, layout: &TypeLayout, compatible: &mut Vec<Sql>) -> Result<Sql> {
        if layout.carries_nominal_sort() {
            return Ok(self.tag(probe));
        }
        // The branches of one history name the same object. Their union is
        // one reference, and its bare key has no slot for a tag.
        if let Some(base) = layout.nominal_root() {
            let carrier = reference_carrier(layout).unwrap_or(PhysicalType::Variant);
            let payload = if probe.layout.nominal_root() == Some(base) && !probe.tagged() {
                probe.sql.clone()
            } else {
                compatible.push(Sql::predicates(false, true, [
                    self.of_base(probe, base)?,
                    missing(probe, false),
                ]));
                self.payload(probe, base, carrier)
            };
            // The selected identity owns the carrier of a reference
            // key. A bare payload and a stripped tag enter those same
            // slots before physical equality is lowered.
            return if payload.physical() == PhysicalType::Variant && carrier != PhysicalType::Variant {
                Ok(scalar::recover(&payload, PhysicalType::Variant, carrier)?)
            } else {
                Ok(payload)
            };
        }
        let plain = match layout {
            TypeLayout::Optional(inner) => inner.as_ref(),
            _ => layout,
        };
        Ok(match plain {
            TypeLayout::Product { shape: shape @ Layout::Product { .. }, fields }
                if probe.tagged() => {
                let role_names = self.role_names(*shape);
                let mut tests = vec![Sql::value(ValueOp::ShapeMatches(*shape), [probe.sql.clone()])];
                let projected = role_names.iter().zip(fields).map(|(role, layout)| {
                    let field = self.role_value(probe, role, PhysicalType::Variant);
                    self.match_key(&field, layout, &mut tests)
                }).collect::<Result<Vec<_>>>()?;
                let value = Sql::value(ValueOp::Product(*shape), projected);
                let present = missing(probe, true);
                let matches = Sql::predicates(true, true, tests);
                // A missing component of a present product is not a
                // product with every role missing.
                compatible.push(Sql::predicates(false, true, [missing(probe, false), matches]));
                Sql::case([(present, value)], Sql::null())
            }
            TypeLayout::Scalar { carrier, .. } if probe.sql.physical() == PhysicalType::Variant
                && *carrier != PhysicalType::Variant && probe.layout.as_ref() != layout => {
                let carrier = if *carrier == PhysicalType::Int { PhysicalType::Decimal } else { *carrier };
                scalar::refine(&probe.sql, PhysicalType::Variant, carrier, None)?
            }
            _ => probe.sql.clone(),
        })
    }

    /// Trait of the union's logical type and the corresponding input reads.
    pub(super) fn union_inputs(&mut self, values: &[Value]) -> (bool, Vec<Sql>) {
        let dtype = self.selection_type(values.iter(), None);
        let tagged = dtype.carries_nominal_sort();
        let declared = (dtype.has_roles() || tagged).then(|| self.intern_layout(dtype.clone()));
        let inputs = values.iter().map(|value| {
            let sql = if tagged { self.tag(value) } else { value.sql.clone() };
            match declared {
                Some(index) => Sql::value(ValueOp::TypedLayout(index), [sql]),
                None => sql,
            }
        }).collect();
        (tagged, inputs)
    }

    /// Project the typed key already carried by a nominal fact. The same
    /// conversion is used for a key metric and the default reference display.
    pub(super) fn carried_key(
        &mut self,
        fact: &Value,
        base: &BaseIdentity,
        result: &Type,
    ) -> Result<Value> {
        let carrier = PhysicalType::logical(result)?;
        let payload = self.payload(fact, base, carrier);
        let sql = if always_null(&payload) && !payload.may_raise() {
            // An absent Unit or tuple has no scalar VARIANT payload. Its
            // shape comes from the logical layout below. A typed VARIANT
            // here would require runtime array inspection even for NULL.
            if carrier == PhysicalType::Variant {
                Sql::null()
            } else {
                scalar::typed_null(carrier)
            }
        } else if carrier != PhysicalType::Variant && payload.physical() != carrier {
            Sql::value(ValueOp::IdentityPayload { carrier, exact: false }, [payload])
        } else {
            payload
        };
        self.with_layout(Value::plain(sql), result)
    }

    /// The value where it is a fact of `base`, null elsewhere. Each
    /// alternative keeps the rows it was found on: reading a metric of it
    /// needs no second lookup by the chosen key.
    pub(super) fn fact_of_base(&mut self, value: &Value, base: &BaseIdentity, carrier: PhysicalType) -> Value {
        match &value.shape {
            Access::Fact { base: Some(own), .. } if own == base => value.clone(),
            Access::Routes(selection) => {
                let arms = selection.arms().iter().map(|(when, arm)| {
                    let fact = match arm.bases().is_empty() && !arm.tagged() {
                        true => Value::null(),
                        false => self.fact_of_base(arm, base, carrier),
                    };
                    (when.clone(), fact)
                }).collect();
                self.choice(arms, Value::null())
            }
            _ => Value::fact(self.payload(value, base, carrier), Some(base.clone()), None),
        }
    }

    /// The identity of a fact where it has the base `base`: its payload, or
    /// null for a fact of another base.
    pub(super) fn payload(
        &mut self,
        value: &Value,
        base: &BaseIdentity,
        carrier: PhysicalType,
    ) -> Sql {
        match &value.shape {
            Access::Fact {
                base: Some(own), ..
            } => {
                if own == base {
                    value.sql.clone()
                } else {
                    Sql::null()
                }
            }
            Access::Fact { base: None, .. } | Access::Plain if !value.tagged() => value.sql.clone(),
            // Arm by arm: the payload of each fact of that base.
            Access::Routes(arms) => {
                let branches = arms.arms()
                    .iter()
                    .map(|(when, arm)| {
                        // An alternative that is no fact of a base (Unit) has
                        // no payload.
                        let payload = match arm.bases().is_empty() && !arm.tagged() {
                            true => Sql::null(),
                            false => self.payload(arm, base, carrier),
                        };
                        (when.clone(), payload)
                    })
                    .collect::<Vec<_>>();
                Sql::case(branches, Sql::null())
            }
            _ => {
                let domain = self.domain_layout(base);
                let tagged = self.tag(value);
                Sql::case(
                    [(
                        Sql::value(
                            ValueOp::ShapeMatches(Layout::Identity(domain)),
                            [tagged.clone()],
                        ),
                        Sql::value(
                            ValueOp::IdentityPayload { carrier, exact: true },
                            [tagged],
                        ),
                    )],
                    Sql::null(),
                )
            }
        }
    }
}

/// Group paths through nested selections by the leaf they read. A selector
/// still takes its decisions in CASE order. A repeated leaf is reached via
/// one selector, so sharing an earlier selection does not duplicate its
/// fields or its fact accesses.
fn combine_paths(arms: &[(Sql, Value)]) -> Vec<(Sql, Value)> {
    let mut leaves = Vec::<Value>::new();
    let mut positions = HashMap::<Value, usize>::new();
    let mut choices = Vec::new();
    for (condition, value) in arms {
        let mut reachable = HashMap::<usize, Sql>::new();
        let mut visit = |test: Sql, leaf: &Value| {
            if leaf.always_null() { return; }
            let position = *positions.entry(leaf.clone()).or_insert_with(|| {
                let position = leaves.len();
                leaves.push(leaf.clone());
                position
            });
            reachable.entry(position).and_modify(|previous| {
                *previous = Sql::permission_or(previous.clone(), test.clone());
            }).or_insert(test);
        };
        match &value.shape {
            Access::Routes(selection) => {
                // Once nested, a selector may still contain an ordered
                // (non-overlapping only after selection) list.
                let mut earlier = Sql::bool(false);
                for (test, leaf) in selection.arms() {
                    if selection.disjoint() {
                        visit(test.clone(), leaf);
                        continue;
                    }
                    let test = if test.nullable() {
                        Sql::native(crate::sql::relation::NativeOp::Coalesce,
                            [test.clone(), Sql::bool(false)])
                    } else { test.clone() };
                    let allowed = Sql::unary(crate::sql::relation::Unary::Not, earlier.clone(), true);
                    visit(Sql::permission_and(allowed, test.clone()), leaf);
                    earlier = Sql::permission_or(earlier, test);
                }
            }
            _ => visit(Sql::bool(true), value),
        }
        choices.push((condition.clone(), reachable));
    }
    leaves.into_iter().enumerate().map(|(index, leaf)| {
        let mut selected = Sql::bool(false);
        for (when, reachable) in choices.iter().rev() {
            let present = reachable.get(&index).cloned().unwrap_or_else(|| Sql::bool(false));
            selected = select_path(when.clone(), present, selected);
        }
        (selected, leaf)
    }).collect()
}

fn select_path(mut when: Sql, chosen: Sql, mut remaining: Sql) -> Sql {
    use crate::sql::relation::{Expression, NativeOp};
    // The following branch reads the same leaf under another condition.
    // The OR preserves selection order and avoids two reads of its gate.
    if let Expression::Native(NativeOp::Case { simple: false, fallback: true }, args) = remaining.0.as_ref() {
        if let [next, value, fallback] = args.as_slice() {
            if *value == chosen {
                when = Sql::permission_or(when, next.clone());
                remaining = fallback.clone();
            }
        }
    }
    Sql::native_case(None, [(when, chosen)], Some(remaining))
}

/// A value read back from a column (`sql`) that holds the value `template`
/// was: its components and the bases of its facts, without the rows it was
/// found in. A fact of an image is a fact of its key, not a row of it.
pub(super) fn reshaped(template: &Value, sql: Sql) -> Value {
    reshaped_layout(template, sql, template.tagged())
}

fn reshaped_layout(template: &Value, sql: Sql, tagged: bool) -> Value {
    if let Some((layout, width)) = template.product_access() {
        // Even a product with no reference paths supplies the carriers
        // of the columns it wrote. A later read can request a wider type.
        let fields = (0..width).map(|position| {
            let part = template.product_field(position, PhysicalType::Variant);
            let carrier = if tagged && !part.bases().is_empty() {
                PhysicalType::Variant
            } else {
                part.sql.physical()
            };
            reshaped_layout(
                &part,
                Sql::value(ValueOp::Field { position, carrier }, [sql.clone()]),
                tagged,
            )
        }).collect();
        return Value::product(sql, layout, fields).with_type(template.layout.clone());
    }

    let shape = match &template.shape {
        Access::Routes(_) if tagged && !template.bases().is_empty() => Access::EncodedIdentity,
        Access::Routes(_) if !tagged && template.bases().len() == 1 => Access::Fact {
            base: template.bases().pop(),
            rows: None,
            parts: template.possible_parts(),
            product: None,
        },
        Access::Fact { base: Some(_), .. } if tagged => Access::EncodedIdentity,
        Access::Fact { base, parts, .. } => Access::Fact {
            base: base.clone(),
            rows: None,
            parts: parts.clone(),
            product: None,
        },
        _ if template.tagged() => Access::EncodedIdentity,
        _ => Access::Plain,
    };
    Value { sql, shape, layout: template.layout.clone() }
}

/// The common carrier of the bare keys of a reference to one base.
fn reference_carrier(layout: &TypeLayout) -> Option<PhysicalType> {
    match layout {
        TypeLayout::Reference { key, .. } => match key.as_ref() {
            TypeLayout::Scalar { carrier, .. } => Some(*carrier),
            _ => None,
        },
        TypeLayout::Optional(inner) => reference_carrier(inner),
        TypeLayout::Union(parts) => {
            let mut carriers = parts.iter().map(|part| reference_carrier(part));
            let first = carriers.next()??;
            carriers.all(|carrier| carrier == Some(first)).then_some(first)
        }
        _ => None,
    }
}

/// Whether `value` is missing (`negated`: present): for a choice of facts
/// of several bases, whether the fact of the alternative taken is (its
/// tagged layout need not be read).
pub(super) fn missing(value: &Value, negated: bool) -> Sql {
    if let Some((_, key)) = value.held_row() {
        return key.clone().is_null(negated);
    }
    match &value.shape {
        Access::Routes(arms) if value.tagged() => Sql::case(
            arms.arms().iter()
                .map(|(when, arm)| (when.clone(), missing(arm, negated))),
            Sql::bool(!negated),
        ),
        _ => value.sql.clone().is_null(negated),
    }
}

impl Planner<'_> {
    /// Whether a fact (of several bases) has the base `base`: never null.
    pub(super) fn of_base(&mut self, value: &Value, base: &BaseIdentity) -> Result<Sql> {
        Ok(match &value.shape {
            Access::Fact {
                base: Some(own), ..
            } => match own == base {
                true => value.sql.clone().is_null(true),
                false => Sql::bool(false),
            },
            Access::Routes(arms) => {
                let branches = arms.arms()
                    .iter()
                    .map(|(when, arm)| Ok((when.clone(), self.of_base(arm, base)?)))
                    .collect::<Result<Vec<_>>>()?;
                Sql::case(branches, Sql::bool(false))
            }
            Access::EncodedIdentity => {
                let domain = self.domain_layout(base);
                Sql::value(
                    ValueOp::ShapeMatches(Layout::Identity(domain)),
                    [value.sql.clone()],
                )
            }
            // The common inverse identifies a row but does not tell
            // which nominal root it belongs to. Refuse to invent a tag.
            Access::Fact { base: None, rows: Some(at), .. }
                if self.rows(*at).recovered_type.as_ref()
                    .and_then(Type::nominal_roots).is_some_and(|roots| roots.len() > 1) =>
            {
                return super::unsupported("the nominal type of a recovered union without a branch discriminator");
            }
            _ => Sql::bool(false),
        })
    }
}

/// Assign the computed leaves of a lookup key to columns of its input.
impl Planner<'_> {
    pub(super) fn projected_keys(
        &mut self,
        value: &Value,
        at: &dyn Fn(&str, &Sql) -> Sql,
        computed: &mut Vec<(String, Sql)>,
    ) -> Result<Value> {
        if let Some((shape, fields)) = value.product_fields() {
            let fields = fields.iter().map(|field| self.projected_keys(field, at, computed))
                .collect::<Result<Vec<_>>>()?;
            let sql = Sql::value(ValueOp::Product(shape), fields.iter().map(|field| field.sql.clone()));
            return Ok(Value::product(sql, shape, fields).with_type(value.layout.clone()));
        }
        let sql = self.write_key(value)?;
        if sql.as_column().is_some() || sql.constant().is_some() {
            return Ok(value.clone().with_sql(sql));
        }
        let name = format!("__typeql_key_{}", computed.len() + 1);
        let column = at(&name, &sql);
        computed.push((name, sql));
        Ok(value.clone().with_sql(column))
    }
}

/// The join keys of a lookup of `probe` on the stored key `target`: one
/// column, or a tuple matched component by component. A component the
/// target holds as a literal is a condition on the probe; `None` when a
/// literal component never matches.
pub(super) struct LookupKeys {
    pub keys: Vec<crate::sql::relation::JoinKey>,
    pub tests: Vec<Sql>,
    pub witness: Option<(String, PhysicalType)>,
}

pub(super) fn lookup_keys(planner: &mut Planner<'_>, target: &Value, probe: &Value) -> Result<Option<LookupKeys>> {
    use crate::sql::relation::JoinKey;

    fn align(
        planner: &mut Planner<'_>,
        target: &Value,
        probe: &Value,
        leaves: &mut Vec<(Sql, Sql)>,
        conditions: &mut Vec<Sql>,
    ) -> Result<bool> {
        let Some((shape, components)) = target.product_fields() else {
            let value = if probe.layout.nominal_root().is_some() || probe.tagged() {
                planner.match_key(probe, &target.layout, conditions)?
            } else {
                probe.sql.clone()
            };
            leaves.push((target.sql.clone(), value));
            return Ok(true);
        };
        let values = if let Some((probe_shape, values)) = probe.product_fields() {
            if shape != probe_shape {
                return Ok(false);
            }
            values
        } else if probe.sql.physical() == PhysicalType::Variant {
            // The input decoder has already mapped stored arrays to
            // their declared roles. Compare the candidate in those roles.
            conditions.push(Sql::value(ValueOp::ShapeMatches(shape), [probe.sql.clone()]));
            planner.role_names(shape).iter()
                .map(|role| planner.role_value(probe, role, PhysicalType::Variant))
                .collect()
        } else {
            return Ok(false);
        };
        for (stored, value) in components.iter().zip(values) {
            if !align(planner, stored, &value, leaves, conditions)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    let tuple = target.product_access().is_some();
    if !tuple && target.sql.as_column().is_none() {
        return super::unsupported("an inverse of a computed key");
    }
    let mut pairs = Vec::new();
    let mut keys = Vec::new();
    let mut conditions = Vec::new();
    if !align(planner, target, probe, &mut pairs, &mut conditions)? {
        return Ok(None);
    }
    for (stored, value) in pairs {
        // Equality uses the common scalar carrier, not the set of
        // possible casts. For example, turning 9 into "9" is lossless
        // but does not make the two values the same key.
        let disjoint = tuple
            && value.physical() != PhysicalType::Variant
            && stored.physical() != PhysicalType::Variant
            && value.physical().common(stored.physical()) == PhysicalType::Variant;
        if stored.constant().is_some() {
            if disjoint {
                return Ok(None);
            }
            // Test a part's discriminator before constructing its join.
            // A guard on the result cannot protect a comparison of keys
            // from different scalar families in the ON clause.
            let matches = Sql::value(ValueOp::Equal(false), [value, stored]);
            if matches.excludes_lookup()? {
                return Ok(None);
            }
            conditions.push(matches);
            continue;
        }
        let Some(column) = stored.as_column().cloned() else {
            return defect("an inverse of a computed key component");
        };
        let value = if disjoint {
            // Different carriers can meet only on the null components of
            // two present tuples. Do not compare the original payloads.
            if !column.nullable || !value.nullable() {
                return Ok(None);
            }
            conditions.push(value.is_null(false));
            scalar::typed_null(column.physical)
        } else if tuple
            && value.physical() == PhysicalType::Variant
            && column.physical != PhysicalType::Variant
        {
            // Comparing an Integer column with a Number payload widens
            // the column. Converting the payload to Integer could round it.
            let carrier = if column.physical == PhysicalType::Int {
                PhysicalType::Decimal
            } else {
                column.physical
            };
            let selected = scalar::refine(&value, PhysicalType::Variant, carrier, None)?;
            // The carrier projection is null on a different alternative
            // as well as on null itself. Keep those cases distinct when
            // a null component could match the stored key.
            if column.nullable {
                conditions.push(Sql::predicates(
                    false,
                    true,
                    [value.is_null(false), selected.clone().is_null(true)],
                ));
            }
            selected
        } else if value.physical() == column.physical || value.is_literal_null() {
            value
        } else {
            match (
                value.physical().conversion(column.physical),
                column.physical.conversion(value.physical()),
            ) {
                (scalar::Conversion::Exact, _) => {
                    scalar::widen(&value, value.physical(), column.physical)?
                }
                // The relational equality widens the stored side instead.
                (_, scalar::Conversion::Exact) => value,
                _ => return Ok(None),
            }
        };
        let null_safe = tuple && column.nullable && value.nullable();
        keys.push((value, column.name, null_safe, column.physical));
    }
    if keys.is_empty() {
        return super::unsupported("an inverse of a key without stored columns");
    }
    // Components of a tuple compare null-safely (a tuple with a null
    // component is still a fact).
    let multi_column = keys.len() > 1;
    let witness = keys
        .iter()
        .find(|(probe, _, null_safe, _)| !(*null_safe || multi_column) || !probe.nullable())
        .map(|(_, column, _, carrier)| (column.clone(), *carrier));
    let keys = keys
        .into_iter()
        .map(|(value, column, null_safe, _)| JoinKey {
            probe: value,
            column,
            null_safe: null_safe || multi_column,
        })
        .collect();
    Ok(Some(LookupKeys {
        keys,
        tests: conditions,
        witness,
    }))
}

/// Whether a value is null on every row.
pub(super) fn always_null(value: &Sql) -> bool {
    use crate::sql::relation::Expression;
    match value.0.as_ref() {
        Expression::Value(ValueOp::Scalar { .. } | ValueOp::TypedLayout(_), parts) => {
            always_null(&parts[0])
        }
        // A choice all of whose results are null.
        Expression::Value(ValueOp::Case, arms) if !arms.is_empty() => arms
            .iter()
            .skip(1)
            .step_by(2)
            .chain(arms.last())
            .all(always_null),
        _ => value.is_literal_null(),
    }
}

/// Whether the value reads no column of any row.
pub(super) fn constant(value: &Sql) -> bool {
    let mut columns = 0;
    value.visit_columns(&mut |_| columns += 1);
    columns == 0 && !value.reads_lookup()
}

#[test]
fn cyclic_reference_keys_fail_only_the_selected_group() -> std::result::Result<(), crate::CoreError> {
    use super::{Failure, QueryRecoveries};
    use crate::semantic_plan::{evaluation::Evaluator, identity::{MetricDeclKey, NominalDeclKey}};
    use crate::storage::{
        bindings::{Contract, ReadKind, Recovery, RecoveryRead, RecoveryRole},
        cell_operation::{Operation, SetRecipe},
        CellFormula, CellId, CellInput, NameOwner, Store,
    };

    let store = Store::memory()?;
    let mut evaluator = Evaluator::new(&store.sdk_types())?;
    let mut save = |operation, inputs| {
        let formula = CellFormula { operation, inputs };
        let result = evaluator.evaluate(&formula, store.fetch())?;
        store.save_cell(formula, result)
    };
    let nominal = |name: &str| NominalDeclKey { namespace: "demo".into(), name: name.into() };
    let a = save(Operation::Dimension { declaration: nominal("A") }, vec![])?;
    let b = save(Operation::Dimension { declaration: nominal("B") }, vec![])?;
    let number = save(Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(BuiltinKind::Number))), vec![])?;
    let mut publish = |group: &str, target: CellId, key: CellId| -> std::result::Result<(), crate::CoreError> {
        let owner = NameOwner::from_module("demo");
        let metric = save(
            Operation::SourceField {
                key: MetricDeclKey { namespace: "demo".into(), name: group.into(), domain: target },
                unique: true,
                fixture_identity: false,
            },
            vec![CellInput::Cell(target), CellInput::Cell(key)],
        )?;
        let columns = save(Operation::Composition(vec![group.into()]), vec![CellInput::Cell(metric)])?;
        let slot = store.physical_input(group, "target", target, owner.clone())?;
        let selection = store.physical_input(group, "selection", columns, owner.clone())?;
        store.stage_physical_binding(group, target, Contract::Recovery(Recovery {
            role: RecoveryRole::Automatic, target: slot.clone(), target_selection: selection,
            target_view: Default::default(), identity: group.into(), fact_value: vec![],
            reads: vec![RecoveryRead {
                source: group.into(), binding: group.into(), kind: ReadKind::Whole,
                population: slot, fields: vec![],
            }],
            parts: vec![], discriminator: None, sources: Default::default(),
            tables: vec![], lookups: vec![], stored: vec![],
        }), owner, None)
    };
    publish("a_by_b", a, b)?;
    publish("b_by_a", b, a)?;
    let root = Type::Base(BaseIdentity::Declared(nominal("A")));
    // Resolve A → B → A before the scalar alternative becomes available.
    let mut attempts = 0;
    let mut attempt = |context: &super::Attempt<'_>, _| {
        attempts += 1;
        let temporary = Default::default();
        let conditions = Default::default();
        let decisions = Default::default();
        let mut planner = super::planner(context, &temporary, &conditions, &decisions, None)?;
        let result = planner.component_layout(&root);
        assert!(planner.type_slots.values().all(Option::is_some));
        let layout = result?;
        let TypeLayout::Reference { key, .. } = layout.as_ref() else { panic!("expected A by B") };
        let TypeLayout::Reference { key, .. } = key.as_ref() else { panic!("expected B by id") };
        assert!(matches!(key.as_ref(), TypeLayout::Scalar { .. }));
        // A successful retry must return a complete plan. This fixture
        // only describes the identity layouts, so project one constant.
        let query = super::Select::new(vec![Sql::int(1)]).query();
        Ok(super::reuse::Plan {
            relation: crate::sql::relation::normalize(&[], &query, &Default::default(), &[])?,
            parameters: vec![],
            result_columns: vec![],
            materializations: vec![],
            search: None,
        })
    };
    assert!(
        matches!(QueryRecoveries::plan(super::QueryContext::direct(&store), &mut attempt),
        Err(Failure::NoStorage { message, .. }) if message == "cyclic recovery through inverse keys")
    );
    publish("b_by_id", b, number)?;
    QueryRecoveries::plan(super::QueryContext::direct(&store), attempt)
        .map_err(Failure::into_error)?;
    assert_eq!(attempts, 3);
    Ok(())
}

/// The selected identity metric of the facts of a reference type and its
/// value type: the total injective metric that decodes the fact.
pub(super) fn reference_key_metric(
    attempt: &super::Attempt<'_>,
    dtype: &Type,
) -> std::result::Result<Option<(crate::storage::CellId, Type)>, crate::CoreError> {
    let store = attempt.store();
    match super::stored::nominal_domain(dtype)? {
        Some(BaseIdentity::Declared(root)) => {
            // A physical record can join its tables through another
            // injection. Every reference to the base still has one layout.
            if let Some(key) = store.cell_base_key(&root)? {
                let StaticType::Metric(metric) = store.require_result(&key)?.r#type else {
                    return Err(crate::CoreError::Internal("invalid local key type".into()));
                };
                return Ok(Some((key, metric.result)));
            }
        }
        _ => return Ok(None),
    }
    let mut dtype = dtype;
    loop {
        let key = crate::semantic_plan::values::Source::Nominal {
            domain: dtype.clone(),
        }
        .population_key()?;
        if let Some((_, recovery)) = attempt.recovery(&key)? {
            if let Some(key) = recovery_key_metric(store, &recovery)? {
                return Ok(Some(key));
            }
        }
        let Some(parent) = dtype.refinement_parent() else {
            return Ok(None);
        };
        dtype = parent;
    }
}

pub(super) fn recovery_key_metric(
    store: &crate::storage::Store,
    recovery: &crate::storage::bindings::Recovery,
) -> std::result::Result<Option<(crate::storage::CellId, Type)>, crate::CoreError> {
    if recovery.is_fact_value() {
        return Ok(None);
    }
    let selection = recovery.target_selection.cell(store)?;
    for (name, identity) in crate::storage::bindings::columns(store, &selection)? {
        if name == recovery.identity {
            if let StaticType::Metric(metric) = store.require_result(&identity)?.r#type {
                return Ok(Some((identity, metric.result)));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod row_failure_tests {
    use super::*;
    #[test]
    fn constant_only_failures_stay_constant_in_a_shared_dag() {
        let mut value = Sql::binary(
            crate::formula::Operator::Divide,
            Sql::int(1),
            Sql::int(0),
            false,
        );
        let condition = Sql::column("r", "k", PhysicalType::Bool, false);
        assert!(value.may_raise());
        for _ in 0..32 {
            value = Sql::case(
                [(condition.clone(), value.clone())],
                Sql::case([(condition.clone(), Sql::int(0))], value),
            );
        }
        assert!(!value.row_may_raise());
    }
}

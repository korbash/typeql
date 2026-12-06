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
    access: Access,
    expression: Sql,
}

impl ProductAccess {
    fn of(layout: Layout, fields: Vec<Value>) -> Access {
        let fields = fields.into_iter().map(|field| FieldAccess {
            access: field.shape,
            expression: field.sql,
        }).collect();
        Access::Product(Arc::new(Self { layout, fields }))
    }

    fn without_part_proof(&self) -> Arc<Self> {
        Arc::new(Self {
            layout: self.layout,
            fields: self.fields.iter().cloned().map(|field| FieldAccess {
                access: field.access.without_part_proof(),
                expression: field.expression,
            }).collect(),
        })
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct FactRoutes {
    arms: Arc<[(Sql, Value)]>,
    bases: Arc<[BaseIdentity]>,
    carries_identity: bool,
    total: bool,
    disjoint: bool,
}

impl FactRoutes {
    pub(super) fn new(arms: Vec<(Sql, Value)>, disjoint: bool) -> Self {
        let mut bases = Vec::new();
        let mut tagged = false;
        let mut has_scalar = false;
        let mut total = true;
        for (when, value) in &arms {
            let found = value.bases();
            has_scalar |= found.is_empty() && !value.always_null();
            for base in found {
                if !bases.contains(&base) { bases.push(base); }
            }
            tagged |= value.tagged();
            total &= !when.may_raise()
                && !matches!(&value.shape, Access::Routes(choice) if !choice.total);
        }
        tagged |= bases.len() > 1 || (has_scalar && !bases.is_empty());
        Self { arms: arms.into(), bases: bases.into(), carries_identity: tagged, total, disjoint }
    }

    pub(super) fn arms(&self) -> &[(Sql, Value)] { &self.arms }
    pub(super) fn disjoint(&self) -> bool { self.disjoint }
}

impl Access {
    fn tagged(&self) -> bool {
        match self {
            Self::EncodedIdentity => true,
            Self::Routes(selection) => selection.carries_identity,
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
            ))),
            shape => shape,
        }
    }
}

impl Value {
    pub fn plain(sql: Sql) -> Self {
        Self {
            sql,
            shape: Access::Plain,
        }
    }

    pub fn null() -> Self {
        Self::plain(Sql::null())
    }

    pub fn unit() -> Self {
        Self {
            sql: Sql::value(ValueOp::Product(Layout::Unit), []),
            shape: ProductAccess::of(Layout::Unit, Vec::new()),
        }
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
        self.shape = Access::Fact { base, rows, parts: None, product };
        self
    }

    pub fn from_part(mut self, part: Option<&super::scope::Part>) -> Self {
        if let (Access::Fact { parts, .. }, Some(part)) = (&mut self.shape, part) {
            *parts = Some(Arc::from([part.population.included.clone()]));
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
            (Some(known), Some(part)) =>
                known.iter().any(|key| !part.population.excluded.contains(key)),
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
            return Self { sql: field.expression.clone(), shape: field.access.clone() };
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
        Self { sql, shape }
    }

    fn product_fields(&self) -> Option<(Layout, Vec<Value>)> {
        let (layout, width) = self.product_access()?;
        Some((layout, (0..width).map(|position| {
            self.product_field(position, PhysicalType::Variant)
        }).collect()))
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
                ))),
                shape => shape.clone(),
            }
        };
        Self { sql, shape }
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
    pub(super) fn with_layout(&mut self, mut value: Value, dtype: &Type) -> Result<Value> {
        if !dtype.has_product_type() {
            return Ok(value);
        }
        let index = self.intern_type_layout(dtype)?;
        if !matches!(value.sql.0.as_ref(), Expression::Value(ValueOp::TypedLayout(known), _) if *known == index) {
            value.sql = Sql::value(ValueOp::TypedLayout(index), [value.sql]);
        }
        Ok(value)
    }

    fn intern_type_layout(&mut self, dtype: &Type) -> Result<usize> {
        if let Some(&known) = self.type_slots.get(dtype) {
            return Ok(known);
        }
        let layout = self.type_layout(dtype)?;
        let index = self.layouts.len();
        self.layouts.push(Arc::new(layout));
        self.type_slots.insert(dtype.clone(), index);
        Ok(index)
    }

    fn component_layout(&mut self, dtype: &Type) -> Result<Arc<TypeLayout>> {
        let index = self.intern_type_layout(dtype)?;
        Ok(self.layouts[index].clone())
    }

    fn type_layout(&mut self, dtype: &Type) -> Result<TypeLayout> {
        let null = Type::builtin(BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        if clean.is_empty()? { return Ok(TypeLayout::Absent); }
        let layout = match clean.set_node() {
            Some(Node::Union { parts }) => TypeLayout::Union(
                parts.iter().map(|part| self.component_layout(part)).collect::<Result<_>>()?,
            ),
            Some(Node::Product { left, right, fields }) => {
                let (shape, components) = if fields.is_empty() {
                    (Layout::Product { roles: None, arity: 2 }, vec![left, right])
                } else {
                    let roles = fields.iter().map(|field| field.name.clone()).collect();
                    let shape = self.shape(crate::formula::ValueShape::Roles(roles));
                    (shape, fields.iter().map(|field| &field.dtype).collect())
                };
                TypeLayout::Product {
                    shape,
                    fields: components.into_iter().map(|field| self.component_layout(field)).collect::<Result<_>>()?,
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
                    TypeLayout::Product { shape: Layout::Identity(self.domain_layout(&base)), fields: vec![field] }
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
            Some(ReadKind::Reference { base, key }) if value.tagged() => {
                let payload = self.payload(&value, base, *key);
                Ok(Value::fact(payload, Some(base.clone()), None))
            }
            Some(ReadKind::Scalar(kind)) if !value.tagged() => {
                let sql = scalar::refine(&value.sql, PhysicalType::Variant, *kind, None)?;
                Ok(Value { sql, shape: value.shape })
            }
            _ => Ok(value),
        }
    }

    /// A named or positional path in the value layout. The source of a
    /// reference is retained for fields constructed on these rows.
    pub(super) fn component(&mut self, value: &Value, path: &[String]) -> Value {
        let mut current = value.clone();
        for step in path {
            current = self.field_value(&current, usize::from(step == "right"), PhysicalType::Variant);
        }
        current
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

    pub(super) fn construct_product(&mut self, layout: Layout, fields: Vec<Value>) -> Value {
        let sql = Sql::value(ValueOp::Product(layout), fields.iter().map(|field| field.sql.clone()));
        Value { sql, shape: ProductAccess::of(layout, fields) }
    }

    pub(super) fn equal_values(&mut self, left: Value, right: Value, negated: bool) -> Result<Sql> {
        let (left, right) = if [left.sql.physical(), right.sql.physical()].contains(&PhysicalType::Variant)
            || bases_differ(&left, &right)
        {
            self.meet(&left, &right)
        } else {
            let (left, right) = super::values::scalar_pair(left.sql, right.sql)?;
            let typed = |value: Sql| {
                if value.is_untyped_null() { return value; }
                let physical = value.physical();
                let nullable = value.nullable();
                value.typed_nullable(physical, nullable)
            };
            (typed(left), typed(right))
        };
        Ok(Sql::value(ValueOp::Equal(negated), [left, right]))
    }

    pub(super) fn literal_at<'a>(part: &'a Type, path: &[String]) -> Option<&'a crate::datum::Datum> {
        let mut dtype = part;
        for side in path {
            let Some(Node::Product { left, right, .. }) = dtype.set_node() else {
                return None;
            };
            dtype = if side == "left" { left } else { right };
        }
        match dtype.set_node() {
            Some(Node::Literal { value, .. }) => Some(value),
            _ => None,
        }
    }

    pub(super) fn discriminator(parts: &[&Type]) -> Option<Vec<String>> {
        if parts.len() < 2 {
            return None;
        }
        let Some(Node::Product { fields, .. }) = parts.first()?.set_node() else {
            return None;
        };
        fields.iter().find_map(|field| {
            let literals = parts
                .iter()
                .map(|part| Self::literal_at(part, &field.path))
                .collect::<Option<HashSet<_>>>()?;
            (literals.len() == parts.len()).then(|| field.path.clone())
        })
    }

    pub(super) fn type_matches(&mut self, value: &Value, dtype: &Type) -> Result<Sql> {
        if dtype == &Type::builtin(BuiltinKind::Null) {
            return Ok(value.sql.clone().is_null(false));
        }
        if let Some(Node::Union { parts }) = dtype.set_node() {
            let tests = parts
                .iter()
                .map(|part| self.type_matches(value, part))
                .collect::<Result<Vec<_>>>()?;
            return Ok(Sql::predicates(false, true, tests));
        }
        if let Some(base) = super::stored::nominal_domain(dtype)? {
            return Ok(self.of_base(value, &base));
        }
        if let Some(Node::Product { left, right, fields }) = dtype.set_node() {
            let shape = if fields.is_empty() {
                crate::sql::relation::Shape::Product {
                    roles: None,
                    arity: 2,
                }
            } else {
                self.shape(crate::formula::ValueShape::Roles(
                    fields.iter().map(|field| field.name.clone()).collect(),
                ))
            };
            let shape = Sql::value(ValueOp::ShapeMatches(shape), [value.sql.clone()]);
            // With no literal discriminator, the product's typed layout
            // distinguishes alternatives that share the same role names.
            let mut tests = vec![shape];
            if fields.is_empty() {
                for (side, dtype) in [("left", left), ("right", right)] {
                    let part = self.component(value, &[side.to_owned()]);
                    tests.push(self.type_matches(&part, dtype)?);
                }
            } else {
                for field in fields {
                    let part = self.component(value, &field.path);
                    tests.push(self.type_matches(&part, &field.dtype)?);
                }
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
        if let Some(Node::Literal { value, .. }) = dtype.set_node() {
            return Ok(Sql::value(ValueOp::Equal(false), [refined, crate::sql::literal(value)?]));
        }
        Ok(refined.is_null(true))
    }

    pub(super) fn reference_identity(&self, dtype: &Type) -> Result<Option<Type>> {
        if super::stored::nominal_domain(dtype)?.is_none() {
            return Ok(None);
        }
        let mut dtype = dtype;
        loop {
            let key = crate::semantic_plan::values::Source::Nominal {
                domain: dtype.clone(),
            }
            .population_key()?;
            if let Some((_, recovery)) = self.store.selected_recovery(&key)? {
                if !recovery.is_fact_value() {
                    let selection = recovery.target_selection.cell(self.store)?;
                    if let Some((_, identity)) =
                        crate::storage::bindings::columns(self.store, &selection)?
                            .into_iter()
                            .find(|(name, _)| name == &recovery.identity)
                    {
                        if let StaticType::Metric(metric) =
                            self.store.require_result(&identity)?.r#type
                        {
                            return Ok(Some(metric.result));
                        }
                    }
                }
            }
            let Some(parent) = dtype.refinement_parent() else {
                return Ok(None);
            };
            dtype = parent;
        }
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
        // A choice with a fact among its alternatives keeps them: a fact is
        // read on the rows where it was found, and carries its base where
        // the other alternatives are of other kinds.
        let fact = |value: &Value| {
            matches!(
                value.shape,
                Access::Fact { .. } | Access::Routes(_) | Access::EncodedIdentity | Access::Product(_)
            )
        };
        let facts =
            !arms.is_empty() && (fact(&fallback) || arms.iter().any(|(_, value)| fact(value)));
        if !facts {
            let sql = Sql::case(
                arms.into_iter().map(|(when, value)| (when, value.sql)),
                fallback.sql,
            );
            return Value::plain(sql);
        }
        let mut alternatives = arms;
        if !fallback.always_null() {
            alternatives.push((Sql::bool(true), fallback));
        }
        // Products of the same layout can share one path for each
        // reference field. Keep product presence in the value DAG.
        if let Some((layout, width)) = alternatives.first().and_then(|(_, value)| value.product_access()) {
            if alternatives.iter().all(|(_, value)| value.product_access() == Some((layout, width))) {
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
                        ValueOp::Product(layout),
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
                return Value { sql, shape: ProductAccess::of(layout, fields) };
            }
        }
        let mut selection = FactRoutes::new(alternatives, false);
        if selection.total && selection.arms().iter().any(|(_, value)| matches!(value.shape, Access::Routes(_))) {
            selection = FactRoutes::new(combine_paths(selection.arms()), true);
        }
        let tagged = selection.carries_identity;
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
        Value {
            sql: Sql::case(branches, Sql::null()),
            shape: Access::Routes(Arc::new(selection)),
        }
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
            if let (Some((_, left_fields)), Some((shape, right_fields))) =
                (left.product_fields(), right.product_fields())
            {
                if left_fields.len() == right_fields.len() {
                    let (left, right): (Vec<_>, Vec<_>) = left_fields.iter().zip(&right_fields)
                        .map(|(left, right)| self.meet(left, right)).unzip();
                    return (Sql::value(ValueOp::Product(shape), left), Sql::value(ValueOp::Product(shape), right));
                }
            }
        }
        if left.tagged() || right.tagged() || bases_differ(left, right) {
            (self.tag(left), self.tag(right))
        } else {
            (left.sql.clone(), right.sql.clone())
        }
    }

    /// The values of the parts of a union, laid out alike.
    pub(super) fn alike(&mut self, values: &[Value]) -> Vec<Sql> {
        if alike_tagged(values) {
            values.iter().map(|value| self.tag(value)).collect()
        } else {
            values.iter().map(|value| value.sql.clone()).collect()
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
                            ValueOp::Field {
                                position: 0,
                                carrier,
                            },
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
        return Value { sql, shape: ProductAccess::of(layout, fields) };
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
    Value { sql, shape }
}

/// Whether `value` is missing (`negated`: present): for a choice of facts
/// of several bases, whether the fact of the alternative taken is (its
/// tagged layout need not be read).
pub(super) fn missing(value: &Value, negated: bool) -> Sql {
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
    pub(super) fn of_base(&mut self, value: &Value, base: &BaseIdentity) -> Sql {
        match &value.shape {
            Access::Fact {
                base: Some(own), ..
            } => match own == base {
                true => value.sql.clone().is_null(true),
                false => Sql::bool(false),
            },
            Access::Routes(arms) => {
                let branches = arms.arms()
                    .iter()
                    .map(|(when, arm)| (when.clone(), self.of_base(arm, base)))
                    .collect::<Vec<_>>();
                Sql::case(branches, Sql::bool(false))
            }
            Access::EncodedIdentity => {
                let domain = self.domain_layout(base);
                Sql::value(
                    ValueOp::ShapeMatches(Layout::Identity(domain)),
                    [value.sql.clone()],
                )
            }
            _ => Sql::bool(false),
        }
    }
}

/// Assign the computed leaves of a lookup key to columns of its input.
pub(super) fn projected_keys(
    value: &Value,
    at: &dyn Fn(&str, &Sql) -> Sql,
    computed: &mut Vec<(String, Sql)>,
) -> Value {
    if let Some((shape, fields)) = value.product_fields() {
        let fields = fields.iter().map(|field| projected_keys(field, at, computed)).collect::<Vec<_>>();
        let sql = Sql::value(ValueOp::Product(shape), fields.iter().map(|field| field.sql.clone()));
        return Value { sql, shape: ProductAccess::of(shape, fields) };
    }
    if value.sql.as_column().is_some() || value.sql.constant().is_some() {
        return value.clone();
    }
    let name = format!("__typeql_key_{}", computed.len() + 1);
    computed.push((name.clone(), value.sql.clone()));
    Value { sql: at(&name, &value.sql), shape: value.shape.clone() }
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

pub(super) fn lookup_keys(target: &Value, probe: &Value) -> Result<Option<LookupKeys>> {
    use crate::sql::relation::{JoinKey, Shape};

    fn align(
        target: &Value,
        probe: &Value,
        leaves: &mut Vec<(Sql, Sql)>,
        conditions: &mut Vec<Sql>,
    ) -> bool {
        let Some((shape, components)) = target.product_fields() else {
            leaves.push((target.sql.clone(), probe.sql.clone()));
            return true;
        };
        let values = if let Some((_, values)) = probe.product_fields() {
            if components.len() != values.len() {
                return false;
            }
            values
        } else if probe.sql.physical() == PhysicalType::Variant {
            // A stored product column is decoded by position. Its
            // logical roles were checked before the key reaches SQL.
            let present = Sql::value(ValueOp::ShapeMatches(shape), [probe.sql.clone()]);
            let present = match shape {
                Shape::Product { roles: Some(_), arity } => {
                    let positional = Shape::Product { roles: None, arity };
                    Sql::predicates(false, true, [
                        present,
                        Sql::value(ValueOp::ShapeMatches(positional), [probe.sql.clone()]),
                    ])
                }
                _ => present,
            };
            conditions.push(present);
            (0..components.len())
                .map(|position| {
                    Value::plain(Sql::value(
                        ValueOp::Field { position, carrier: PhysicalType::Variant },
                        [probe.sql.clone()],
                    ))
                })
                .collect()
        } else {
            return false;
        };
        components
            .iter()
            .zip(values)
            .all(|(stored, value)| align(stored, &value, leaves, conditions))
    }

    let tuple = target.product_access().is_some();
    if !tuple && target.sql.as_column().is_none() {
        return super::unsupported("an inverse of a computed key");
    }
    let mut pairs = Vec::new();
    let mut keys = Vec::new();
    let mut conditions = Vec::new();
    if !align(target, probe, &mut pairs, &mut conditions) {
        return Ok(None);
    }
    for (stored, value) in pairs {
        if stored.constant().is_some() {
            conditions.push(Sql::value(ValueOp::Equal(false), [value, stored]));
            continue;
        }
        let Some(column) = stored.as_column().cloned() else {
            return defect("an inverse of a computed key component");
        };
        // An exact conversion to the stored kind; otherwise SQL compares the
        // values as they are.
        let value = if tuple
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

/// Whether the values of the parts of a union carry their bases when laid
/// out alike: facts of several bases.
pub(super) fn alike_tagged(values: &[Value]) -> bool {
    let mut bases = Vec::new();
    for value in values {
        for base in value.bases() {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
    }
    bases.len() > 1 || values.iter().any(Value::tagged)
}

/// Whether two values are facts of different bases: equal payloads are
/// different facts.
pub(super) fn bases_differ(left: &Value, right: &Value) -> bool {
    let (left, right) = (left.bases(), right.bases());
    !left.is_empty()
        && !right.is_empty()
        && left
            .iter()
            .chain(&right)
            .any(|base| !left.contains(base) || !right.contains(base))
}

/// Whether a value is null on every row.
pub(super) fn always_null(value: &Sql) -> bool {
    use crate::sql::relation::Expression;
    match value.0.as_ref() {
        Expression::Value(ValueOp::Scalar { .. }, parts) => always_null(&parts[0]),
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

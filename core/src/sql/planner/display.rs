//! The output value of a display column (semantics §7.8): a scalar as it is,
//! a fact by its display setting or its identity, Unit as `"all"`, and a
//! union by the alternative each value takes. Display is applied only in the
//! output projection.
use super::scope::RowsId;
use super::value::{Shape, Value};
use super::{Failure, Planner, Result};
use crate::model::{FactDomain, StorageKind};
use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};
use crate::semantic_plan::values::StaticType;
use crate::semantic_plan::Type;
use crate::sets::Node;
use crate::sql::relation::{Expression, ValueOp};
use crate::sql::{scalar, scalar::PhysicalType, Sql};
use crate::storage::CellId;
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub(super) const DISPLAY_TYPE_ERROR: &str = "display column requires a common SQL scalar type";

/// The error of a display column whose type has no common scalar form.
pub(super) fn type_error_of(name: &str) -> crate::CoreError {
    format!("display column {name} requires a common SQL scalar type").into()
}

fn type_error<T>() -> Result<T> {
    Err(Failure::Undisplayable)
}

/// The text of a scalar shown in its own kind.
pub(super) fn text_of(value: Sql) -> Result<Sql> {
    text(value.clone(), &[scalar_kind(&value)])
}

/// Escape the one declared scalar-text value; retain the typed input only
/// to select JSON number/boolean versus string encoding after flattening.
fn json_text_value(value: Sql) -> Result<Sql> {
    let kind = if value.physical() == PhysicalType::Variant {
        StorageKind::DateTime
    } else {
        scalar_kind(&value)
    };
    let text = crate::sql::scalar_display_text(&value, &[kind])?;
    Ok(Sql::value(ValueOp::JsonScalar, [value, text]).component(None))
}

fn scalar_kind(value: &Sql) -> StorageKind {
    match value.physical() {
        PhysicalType::Int | PhysicalType::Decimal | PhysicalType::Double => StorageKind::Number,
        PhysicalType::Date => StorageKind::Date,
        PhysicalType::Timestamp => StorageKind::DateTime,
        PhysicalType::Time => StorageKind::Time,
        PhysicalType::Bool => StorageKind::Boolean,
        _ => StorageKind::String,
    }
}

/// The text of a value of one of `kinds`; a choice shows the text of each
/// alternative, read in its own kind.
fn text(value: Sql, kinds: &[StorageKind]) -> Result<Sql> {
    use crate::sql::relation::{Expression, SharedKey};
    fn component(value: &Sql) -> bool {
        match value.0.as_ref() {
            Expression::Shared(SharedKey::Component(_), _) => {
                value.physical() != PhysicalType::Variant
            }
            Expression::Shared(_, value) | Expression::Alias { value, .. } => component(value),
            Expression::Value(ValueOp::Scalar { .. }, parts) => component(&parts[0]),
            _ => false,
        }
    }
    // A total formatter of one physical kind reads the complete CASE once.
    // Distribute only when alternatives need different scalar encodings.
    // A component is an already declared evaluation site. Peeling its CASE
    // would discard the selecting condition attached by the CASE owner.
    if !component(&value) && (kinds.len() != 1 || value.physical() == PhysicalType::Variant) {
        if let Expression::Value(ValueOp::Case, arms) = super::values::unshared(&value).0.as_ref() {
            let (fallback, pairs) = arms
                .split_last()
                .ok_or_else(|| crate::CoreError::Internal("case without a fallback".into()))?;
            let mut branches = Vec::new();
            for pair in pairs.chunks(2) {
                let [when, then] = pair else {
                    return super::defect("malformed case");
                };
                let shown = text(then.clone(), kinds)?;
                branches.push((when.clone(), shown));
            }
            return Ok(Sql::case(branches, text(fallback.clone(), kinds)?));
        }
    }
    if super::value::always_null(&value) {
        return Ok(value);
    }
    // A day among instants is the instant of its midnight.
    let value = if value.physical() == PhysicalType::Date
        && kinds.contains(&StorageKind::DateTime)
        && !kinds.contains(&StorageKind::Date)
    {
        scalar::widen(&value, PhysicalType::Date, PhysicalType::Timestamp)?
    } else {
        value
    };
    Ok(crate::sql::scalar_display_text(&value, kinds)?)
}

impl Planner<'_> {
    fn day(&self) -> Option<Type> {
        self.evaluator.builtin("Day").cloned()
    }

    /// The displayed row fact of `root`: its dimension's display setting
    /// read on the row, or the fact shown by its type.
    pub(super) fn displayed_fact(&mut self, root: &CellId, rows: RowsId) -> Result<Sql> {
        let (formula, value) = self.fetch().read(root)?;
        let StaticType::Set(dtype) = value.r#type.clone() else {
            return super::defect("display of a non-set");
        };
        let fact = self.fact(&formula, &value, rows)?;
        if let Some(domain) = self.store.cell_dimension_domain(root)? {
            if let Some(setting) = self.store.cell_display_value(&domain)? {
                let label = self.cell(&setting.cell, rows)?;
                return Ok(self.shown_label(&fact, label, &setting.cell, rows)?.0);
            }
        }
        self.displayed(fact, &dtype, rows)
    }

    /// `value` of type `dtype` as it is shown.
    pub(super) fn displayed(&mut self, value: Value, dtype: &Type, rows: RowsId) -> Result<Sql> {

        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        // A value of type Null is shown as null.
        if dtype.is_empty()? {
            return Ok(Sql::null());
        }
        if let Some(setting) = self.store.cell_display_value_for_type(&dtype)? {
            return Ok(self.label(&value, &setting, rows)?.0);
        }
        let unit = Type::builtin(BuiltinKind::Unit);
        if dtype.subtype(&unit)? {
            return Ok(Sql::case(
                [(Sql::value(ValueOp::IsUnit, [value.sql]), Sql::text("all"))],
                Sql::null(),
            ));
        }
        let day = self.day();
        match dtype.set_node() {
            Some(crate::sets::Node::Union { parts }) => {
                self.displayed_union(value, parts, &unit, rows)
            }
            _ if dtype.display_scalar_kind(day.as_ref())?.is_some() => Ok(value.sql),
            _ if dtype.has_product_type() => {
                self.displayed_tuple(value, &dtype, rows)
            }
            _ if super::stored::nominal_domain(&dtype)?.is_some() => {
                if let Some(identity) = self.reference_identity(&dtype)? {
                    if identity.display_scalar_kind(day.as_ref())?.is_none() {
                        return self.displayed_identity(value, &identity, rows, false);
                    }
                }
                let (Some(_), Some(physical)) = self.reference_kind(&dtype)? else {
                    return type_error();
                };
                Ok(self.identity_of(&value, Some(physical), false))
            }
            _ => type_error(),
        }
    }

    fn component(&mut self, value: &Value, path: &[String]) -> Value {
        let Some((side, rest)) = path.split_first() else {
            return value.clone();
        };
        // A tuple/scalar choice need not carry base tags in SQL. Extract
        // each arm with its original reference metadata before choosing it.
        if let super::value::Shape::Choice(arms) = &value.shape {
            let arms = arms
                .iter()
                .map(|(when, arm)| (when.clone(), self.component(arm, path)))
                .collect();
            return self.choice(arms, Value::null());
        }
        let position = usize::from(side == "right");
        let built = match super::values::unshared(&value.sql).0.as_ref() {
            Expression::Value(ValueOp::Product(_), parts) => {
                parts.get(position).cloned().map(Value::plain)
            }
            _ => None,
        };
        let part = match value.components().and_then(|parts| parts.get(position)).cloned().or(built) {
            Some(part) => part,
            None if value.sql.physical() != PhysicalType::Variant => return Value::null(),
            None => Value {
                sql: Sql::value(
                    ValueOp::Field {
                        position,
                        carrier: PhysicalType::Variant,
                    },
                    [value.sql.clone()],
                ),
                shape: if value.tagged() {
                    super::value::Shape::Tagged
                } else {
                    super::value::Shape::Plain
                },
            },
        };
        self.component(&part, rest)
    }

    /// Products are encoded only at the output boundary; their typed layout
    /// remains the input to every relational operation.
    fn displayed_tuple(
        &mut self,
        value: Value,
        dtype: &Type,
        rows: RowsId,
    ) -> Result<Sql> {
        let Some(crate::sets::Node::Product {
            left,
            right,
            fields,
        }) = dtype.set_node()
        else {
            return type_error();
        };
        let mut pieces = vec![Sql::text(if fields.is_empty() { "[" } else { "{" })];
        if fields.is_empty() {
            for (position, dtype) in [left, right].into_iter().enumerate() {
                if position > 0 {
                    pieces.push(Sql::text(","));
                }
                let part = self.component(
                    &value,
                    &[if position == 0 { "left" } else { "right" }.into()],
                );
                pieces.push(self.json_value(part, dtype, rows)?);
            }
        } else {
            for (position, field) in fields.iter().enumerate() {
                if position > 0 {
                    pieces.push(Sql::text(","));
                }
                pieces.push(Sql::text(format!(
                    "{}:",
                    serde_json::to_string(&field.name).expect("string JSON encoding")
                )));
                let part = self.component(&value, &field.path);
                pieces.push(self.json_value(part, &field.dtype, rows)?);
            }
        }
        pieces.push(Sql::text(if fields.is_empty() { "]" } else { "}" }));
        let shown = pieces
            .into_iter()
            .reduce(|left, right| Sql::binary(crate::formula::Operator::Concat, left, right, false))
            .expect("tuple delimiters");
        Ok(Sql::case([(value.sql.is_null(false), Sql::null())], shown))
    }

    fn json_value(
        &mut self,
        value: Value,
        dtype: &Type,
        rows: RowsId,
    ) -> Result<Sql> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        if let Some(setting) = self.store.cell_display_value_for_type(&dtype)? {
            let shown = self.label(&value, &setting, rows)?.0;
            return json_text_value(shown);
        }
        if let Some(crate::sets::Node::Union { parts }) = dtype.set_node() {
            let day = self.day();
            let mut scalar = true;
            for part in parts {
                scalar &= part.display_scalar_kind(day.as_ref())?.is_some()
                    && self.store.cell_display_value_for_type(part)?.is_none()
                    && super::stored::nominal_domain(part)?.is_none()
                    && !part.subtype(&Type::builtin(BuiltinKind::Unit))?;
            }
            if scalar {
                return json_text_value(value.sql);
            }
            return self.displayed_alternatives(value, parts, rows, true);
        }
        if let Some(identity) = self.reference_identity(&dtype)? {
            return self.displayed_identity(value, &identity, rows, true);
        }
        let product = dtype.has_product_type();
        let shown = self.displayed(value, &dtype, rows)?;
        Ok(if product {
            Sql::value(ValueOp::Coalesce, [shown, Sql::text("null")])
        } else {
            json_text_value(shown)?
        })
    }

    fn displayed_identity(
        &mut self,
        value: Value,
        identity: &Type,
        rows: RowsId,
        json: bool,
    ) -> Result<Sql> {
        if let Shape::Choice(arms) = value.shape {
            let mut shown = Vec::new();
            for (when, arm) in arms {
                if !arm.always_null() {
                    shown.push((when, self.displayed_identity(arm, identity, rows, json)?));
                }
            }
            return Ok(Self::combine_display(shown, Self::missing_display(json)));
        }
        let key = self.identity_of(&value, Some(PhysicalType::logical(identity)?), false);
        if json {
            return self.json_value(Value::plain(key), identity, rows);
        }
        self.displayed(Value::plain(key), identity, rows)
    }

    fn missing_display(json: bool) -> Sql {
        if json { Sql::text("null") } else { Sql::null() }
    }

    fn combine_display(arms: Vec<(Sql, Sql)>, fallback: Sql) -> Sql {
        let mut distinct: Vec<(Sql, Sql)> = Vec::new();
        for (when, shown) in arms {
            if when.constant_bool() == Some(false) {
                continue;
            }
            if let Some((previous, _)) = distinct.last_mut().filter(|(_, other)| *other == shown) {
                *previous = Sql::predicates(false, true, [previous.clone(), when]);
            } else {
                distinct.push((when, shown));
            }
        }
        Sql::case(distinct, fallback)
    }

    fn displayed_alternatives(
        &mut self,
        value: Value,
        parts: &[Type],
        rows: RowsId,
        json: bool,
    ) -> Result<Sql> {
        let products = parts
            .iter()
            .filter(|part| part.has_product_type())
            .collect::<Vec<_>>();
        let tag_path = Self::discriminator(&products);
        let tag = tag_path
            .as_ref()
            .map(|path| self.component(&value, path).sql.component(None));
        let known_tag = tag
            .as_ref()
            .and_then(|tag| super::values::unshared(tag).constant());
        let product = (products.len() < parts.len() && tag_path.is_some()).then(|| {
            Sql::value(ValueOp::IsProduct, [value.sql.clone()]).component(None)
        });
        let mut arms = Vec::new();
        for part in parts {
            let literal = tag_path.as_ref().and_then(|path| Self::literal_at(part, path));
            let when = match (literal, &tag) {
                (Some(literal), Some(tag)) => {
                    if let Some(known) = known_tag {
                        if Some(known) != crate::sql::literal(literal)?.constant() {
                            continue;
                        }
                        Sql::bool(true)
                    } else {
                        let matches = Sql::value(
                            ValueOp::Equal(false),
                            [tag.clone(), crate::sql::literal(literal)?],
                        );
                        Sql::predicates(true, true, product.iter().cloned().chain([matches]))
                    }
                }
                _ => self.type_matches(&value, part)?,
            };
            if when.constant_bool() == Some(false) {
                continue;
            }
            let shown = if json {
                self.json_value(value.clone(), part, rows)?
            } else {
                let shown = self.displayed(value.clone(), part, rows)?;
                text_of(shown)?
            };
            if when.constant_bool() == Some(true) && arms.is_empty() {
                return Ok(shown);
            }
            let last = when.constant_bool() == Some(true);
            arms.push((when.clone(), super::guard::guard_sql(&shown, &when)));
            if last {
                break;
            }
        }
        Ok(Self::combine_display(arms, Self::missing_display(json)))
    }

    fn literal_at<'a>(part: &'a Type, path: &[String]) -> Option<&'a crate::datum::Datum> {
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

    fn discriminator(parts: &[&Type]) -> Option<Vec<String>> {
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

    fn type_matches(&mut self, value: &Value, dtype: &Type) -> Result<Sql> {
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

    fn reference_identity(&self, dtype: &Type) -> Result<Option<Type>> {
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

    /// The identifying value of a fact: the payload of a fact whose layout
    /// carries its base, the value itself when it is the identity.
    fn identity_of(&mut self, value: &Value, carrier: Option<PhysicalType>, tagged: bool) -> Sql {
        let scalar = carrier.is_some_and(|carrier| carrier != PhysicalType::Variant);
        let tagged =
            tagged || value.tagged() || (scalar && value.sql.physical() == PhysicalType::Variant);
        if tagged {
            let sql = self.tag(value);
            Sql::value(
                ValueOp::IdentityPayload(carrier.unwrap_or(PhysicalType::Variant)),
                [sql],
            )
        } else {
            value.sql.clone()
        }
    }

    fn displayed_union(
        &mut self,
        value: Value,
        parts: &[Type],
        unit: &Type,
        rows: RowsId,
    ) -> Result<Sql> {
        let day = self.day();
        if parts.iter().any(|part| part.has_product_type()) {
            return self.displayed_alternatives(value, parts, rows, false);
        }
        // Alternatives with the same nominal root use the display of their
        // common ancestor.
        let mut roots = BTreeMap::<BaseIdentity, Vec<&Type>>::new();
        let mut scalars = BTreeSet::new();
        let mut scalar_carrier: Option<PhysicalType> = None;
        let mut has_unit = false;
        for part in parts {
            if let Some(base) = super::stored::nominal_domain(part)? {
                roots.entry(base).or_default().push(part);
            } else if part.subtype(unit)? {
                has_unit = true;
            } else {
                match part.display_scalar_kind(day.as_ref())? {
                    Some(kind) => {
                        let physical = PhysicalType::logical(part)?;
                        scalar_carrier =
                            Some(scalar_carrier.map_or(physical, |old| old.common(physical)));
                        scalars.insert(kind)
                    }
                    None => return type_error(),
                };
            }
        }
        if roots.is_empty() && !has_unit && scalars.len() == 1 {
            return Ok(value.sql);
        }
        // A scalar among one base and Unit is a fact of that base (Unit is
        // laid out as a product).
        if value.sql.physical() != PhysicalType::Variant && scalars.is_empty() && roots.len() == 1 {
            let (base, parts) = roots.into_iter().next().expect("one root");
            let dtype = match parts.as_slice() {
                [part] => (*part).clone(),
                _ => Type::Base(base),
            };
            return self.displayed(value, &dtype, rows);
        }
        let mut kinds = scalars.clone();
        let mut branches = Vec::new();
        let tagged = self.tag(&value);
        if has_unit {
            kinds.insert(StorageKind::String);
            branches.push((
                Sql::value(ValueOp::IsUnit, [tagged.clone()]),
                Sql::text("all"),
                StorageKind::String,
            ));
        }
        for (base, parts) in roots {
            let root = Type::Base(base.clone());
            let common =
                std::iter::successors(parts.first().copied(), |dtype| dtype.refinement_parent())
                    .find(|dtype| parts.iter().all(|part| part.ancestor(dtype)))
                    .unwrap_or(&root);
            // Whether the value is a fact of this base: by the alternatives
            // of a value whose facts are known, otherwise by its layout.
            let when = match value.shape {
                super::value::Shape::Fact { .. } | super::value::Shape::Choice(_) => {
                    self.of_base(&value, &base)
                }
                _ => {
                    let shape = self.shape(crate::formula::ValueShape::Domain(
                        FactDomain::Nominal(base),
                    ));
                    Sql::value(ValueOp::ShapeMatches(shape), [tagged.clone()])
                }
            };
            let complex_identity = match self.reference_identity(common)? {
                Some(identity) => identity.display_scalar_kind(day.as_ref())?.is_none(),
                None => false,
            };
            let (shown, kind) = match self.store.cell_display_value_for_type(common)? {
                // The setting of this base read on the fact: null on facts of
                // other bases.
                Some(setting) => self.label(&value, &setting, rows)?,
                None if complex_identity => {
                    let shown = self.displayed(value.clone(), common, rows)?;
                    let kind = scalar_kind(&shown);
                    (shown, kind)
                }
                None => {
                    // A setting needs no scalar identity. Only the default
                    // display reads the payload in its identity's carrier.
                    let (reference, carrier) = self.reference_kind(common)?;
                    (
                        Sql::case(
                            [(when.clone(), self.identity_of(&value, carrier, true))],
                            Sql::null(),
                        ),
                        reference.map_or_else(type_error, Ok)?,
                    )
                }
            };
            kinds.insert(kind);
            branches.push((when, shown, kind));
        }
        let textual = kinds.len() > 1;
        let branches = branches
            .into_iter()
            .map(|(when, shown, kind)| {
                Ok((
                    when,
                    if textual {
                        text(shown, &[kind])?
                    } else {
                        shown
                    },
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let default = match (scalars.len(), scalars.first()) {
            (0, _) => Sql::null(),
            (1, Some(&kind)) if textual => text(value.sql.clone(), &[kind])?,
            // Only scalar alternatives belong in the default. The logical
            // value can also carry nominal identities as products, even when
            // those identities have the same scalar display type. Refinement
            // selects the scalar payload; display of facts is owned above.
            (1, _) => scalar::refine(
                &value.sql,
                value.sql.physical(),
                scalar_carrier.expect("a scalar alternative"),
                None,
            )?,
            _ if textual => text(
                value.sql.clone(),
                &scalars.iter().copied().collect::<Vec<_>>(),
            )?,
            _ => value.sql.clone(),
        };
        let shown = if branches.is_empty() {
            default
        } else {
            Sql::case(branches, default)
        };
        Ok(match kinds.first().filter(|_| !textual) {
            Some(StorageKind::Date) => {
                scalar::model_cast(&shown, shown.physical(), PhysicalType::Date, None)?
            }
            Some(StorageKind::String) if !scalars.is_empty() || has_unit => {
                scalar::widen(&shown, PhysicalType::Variant, PhysicalType::Text)?
            }
            _ => shown,
        })
    }

    /// The kind and carrier of the identity a reference to `dtype` shows:
    /// the selected identity of its nearest recovered ancestor. A nominal
    /// identity is already carried by the reference.
    pub(super) fn reference_kind(
        &mut self,
        dtype: &Type,
    ) -> Result<(Option<StorageKind>, Option<PhysicalType>)> {
        let Some(identity) = self.reference_identity(dtype)? else {
            return Ok((None, None));
        };
        let Some(kind) = identity.display_scalar_kind(self.day().as_ref())? else {
            return type_error();
        };
        Ok((Some(kind), Some(PhysicalType::logical(&identity)?)))
    }

    /// A fact shown by the display setting of its type: the setting read on
    /// the fact, and the kind of the label.
    fn label(
        &mut self,
        value: &Value,
        setting: &CellId,
        rows: RowsId,
    ) -> Result<(Sql, StorageKind)> {
        let label = self.apply_on_fact(setting, value, rows)?;
        self.shown_label(value, label, setting, rows)
    }

    /// A label of `fact` as it is shown. A null fact is an absent reference;
    /// a null label of an existing fact stays a null presentation.
    fn shown_label(
        &mut self,
        fact: &Value,
        label: Value,
        setting: &CellId,
        rows: RowsId,
    ) -> Result<(Sql, StorageKind)> {
        let StaticType::Metric(metric) = self.fetch().read(setting)?.1.r#type else {
            return super::defect("invalid _value display formula");
        };
        let dtype = metric.result;
        let day = self.day();
        let unit = Type::builtin(BuiltinKind::Unit);
        let kinds = if dtype.disjoint(&unit)? {
            match dtype.display_scalar_kinds(day.as_ref())? {
                Some(kinds) => kinds,
                None => return type_error(),
            }
        } else {
            BTreeSet::new()
        };
        let (label, kind) = match kinds.iter().copied().next() {
            // Unit labels read "all"; with other alternatives the label is text.
            _ if kinds.is_empty() => (self.displayed(label, &dtype, rows)?, StorageKind::String),
            _ if kinds.len() > 1 => (
                text(label.sql, &kinds.iter().copied().collect::<Vec<_>>())?,
                StorageKind::String,
            ),
            Some(StorageKind::Date) => (
                scalar::model_cast(&label.sql, label.sql.physical(), PhysicalType::Date, None)?,
                StorageKind::Date,
            ),
            Some(kind) => (label.sql, kind),
            None => return type_error(),
        };
        Ok((
            Sql::case([(fact.sql.clone().is_null(false), Sql::null())], label),
            kind,
        ))
    }
}

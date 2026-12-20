//! The output value of a display column (semantics §7.8): a scalar as it is,
//! a fact by its explicit display or its carried key, Unit as `"all"`, and a
//! union by the alternative each value takes. Display is applied only in the
//! output projection.
mod identity;
use super::scope::RowsId;
use super::layout::Value;
use super::{Failure, Planner, Result};
use crate::dimension_display::DisplayFormula;
use crate::model::StorageKind;
use crate::semantic_plan::identity::BuiltinKind;
use crate::semantic_plan::values::StaticType;
use crate::semantic_plan::Type;
use crate::sql::relation::ValueOp;
use crate::sql::{scalar, scalar::PhysicalType, Sql};
use crate::storage::CellId;
use std::collections::BTreeSet;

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
    // A mixed carrier retains each leaf's own kind. Keep full timestamps
    // without promoting dates from other alternatives to timestamps.
    let kind = if value.physical() == PhysicalType::Variant {
        StorageKind::DateTime
    } else {
        scalar_kind(&value)
    };
    Ok(crate::sql::scalar_display_text(&value, &[kind], false)?)
}

/// Escape the one declared scalar-text value; retain the typed input only
/// to select JSON number/boolean versus string encoding after flattening.
fn json_text_value(value: Sql) -> Result<Sql> {
    let text = text_of(value.clone())?;
    Ok(Sql::value(ValueOp::JsonScalar, [value, text]))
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

fn text(value: Sql, kinds: &[StorageKind]) -> Result<Sql> {
    let promote_date = kinds.contains(&StorageKind::DateTime) && !kinds.contains(&StorageKind::Date);
    Ok(crate::sql::scalar_display_text(&value, kinds, promote_date)?)
}

impl Planner<'_> {
    fn day(&self) -> Option<Type> {
        self.evaluator.builtin("Day").cloned()
    }

    /// The displayed row fact of `root`: its dimension's display setting
    /// read on the row, or the fact shown by its type.
    pub(super) fn displayed_fact(&mut self, root: &CellId, rows: RowsId) -> Result<Sql> {
        let cell = self.fetch().cell(root)?;
        let StaticType::Set(dtype) = &cell.result.r#type else {
            return super::defect("display of a non-set");
        };
        let fact = self.fact(&cell, rows)?;
        if let Some(formula) = &self.display_formulas.row {
            let label = self.cell(&formula.cell, rows)?;
            return self.shown_label(Some(&fact), label, formula, rows, false);
        }
        self.displayed(fact, dtype, rows)
    }

    /// The key is part of the fact. Reading it never needs another lookup
    /// or a visible metric. A union of different bases chooses its payload
    /// inside the matching arm, retaining each branch's own key layout.
    fn default_key(&mut self, value: &Value, dtype: &Type) -> Result<Option<(Value, Type)>> {
        let Some(base) = super::stored::nominal_domain(dtype)? else {
            return Ok(None);
        };
        let Some(key) = self.reference_identity(dtype)? else {
            return type_error();
        };
        Ok(Some((self.carried_key(value, &base, &key)?, key)))
    }

    /// `value` of type `dtype` as it is shown.
    pub(super) fn displayed(&mut self, value: Value, dtype: &Type, rows: RowsId) -> Result<Sql> {

        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        // A value of type Null is shown as null.
        if dtype.is_empty()? {
            return Ok(Sql::null());
        }
        if let Some(formula) = self.display_formulas.for_type(&dtype) {
            return self.label(&value, &dtype, formula, rows, false);
        }
        if let Some((key, dtype)) = self.default_key(&value, &dtype)? {
            return self.displayed(key, &dtype, rows);
        }
        let unit = Type::builtin(BuiltinKind::Unit);
        if dtype.subtype(&unit)? {
            return Ok(Sql::case(
                [(Sql::value(ValueOp::IsUnit, [value.sql]), Sql::text("all"))],
                Sql::null(),
            ));
        }
        let day = self.day();
        match dtype.logical_node() {
            Some(crate::sets::Node::Union { parts }) => {
                self.displayed_union(value, parts, &unit, rows)
            }
            _ if dtype.display_scalar_kind(day.as_ref())?.is_some() => {
                if super::layout::always_null(&value.sql) {
                    Ok(scalar::typed_null(PhysicalType::logical(&dtype)?))
                } else {
                    Ok(value.sql)
                }
            }
            _ if dtype.has_product_type() => {
                self.displayed_tuple(value, &dtype, rows)
            }
            _ => type_error(),
        }
    }

    /// Products are encoded only at the output boundary; their typed layout
    /// remains the input to every relational operation.
    fn displayed_tuple(
        &mut self,
        value: Value,
        dtype: &Type,
        rows: RowsId,
    ) -> Result<Sql> {
        let null = Type::builtin(BuiltinKind::Null);
        let fields = dtype.product_layout(&null)?.ok_or(Failure::Undisplayable)?;
        if crate::semantic_plan::identity::is_system_id(&fields) {
            return self.displayed_id(&value, &fields[0].dtype);
        }
        let positional = fields.first().is_none_or(|field| field.name == "1");
        let mut pieces = vec![Sql::text(if positional { "[" } else { "{" })];
        for (index, field) in fields.iter().enumerate() {
            if index > 0 {
                pieces.push(Sql::text(","));
            }
            if !positional {
                pieces.push(Sql::text(format!(
                    "{}:",
                    serde_json::to_string(&field.name).expect("string JSON encoding")
                )));
            }
            let part = self.role_value(&value, &field.name, PhysicalType::Variant);
            pieces.push(self.json_value(part, &field.dtype, rows)?);
        }
        pieces.push(Sql::text(if positional { "]" } else { "}" }));
        let shown = pieces
            .into_iter()
            .reduce(|left, right| Sql::binary(crate::formula::Operator::Concat, left, right, false))
            .expect("tuple delimiters");
        // A constructed tuple is present even when all its fields are null.
        // Display reads its fields directly, so no additional read of the
        // whole tuple is needed to test presence. Keep the public nullability
        // of the displayed column even when these rows prove it present.
        if value.is_present_product() {
            Ok(shown.typed_nullable(PhysicalType::Text, true))
        } else {
            Ok(Sql::case([(value.sql.is_null(false), Sql::null())], shown))
        }
    }

    fn json_value(
        &mut self,
        value: Value,
        dtype: &Type,
        rows: RowsId,
    ) -> Result<Sql> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        if let Some(formula) = self.display_formulas.for_type(&dtype) {
            return self.label(&value, &dtype, formula, rows, true);
        }
        if let Some((key, dtype)) = self.default_key(&value, &dtype)? {
            return self.json_value(key, &dtype, rows);
        }
        if let Some(crate::sets::Node::Union { parts }) = dtype.logical_node() {
            let day = self.day();
            let mut scalar = true;
            for part in parts {
                scalar &= part.display_scalar_kind(day.as_ref())?.is_some()
                    && self.display_formulas.for_type(part).is_none()
                    && !part.subtype(&Type::builtin(BuiltinKind::Unit))?;
            }
            if scalar {
                return json_text_value(value.sql);
            }
            return self.displayed_alternatives(value, parts, rows, true);
        }
        let product = dtype.has_product_type();
        let shown = self.displayed(value, &dtype, rows)?;
        Ok(if product {
            Sql::value(ValueOp::Coalesce, [shown, Sql::text("null")])
        } else {
            json_text_value(shown)?
        })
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
        let tag_path = Self::discriminator(&products)?;
        let tag = tag_path
            .as_ref()
            .map(|role| self.role_value(&value, role, PhysicalType::Variant).sql);
        let known_tag = tag
            .as_ref()
            .and_then(|tag| tag.constant());
        let product = (products.len() < parts.len() && tag_path.is_some()).then(|| {
            Sql::value(ValueOp::IsProduct, [value.sql.clone()])
        });
        let mut arms = Vec::new();
        for part in parts {
            let literal = tag_path.as_deref().map(|role| Self::role_literal(part, role)).transpose()?.flatten();
            let when = match (literal, &tag) {
                (Some(literal), Some(tag)) => {
                    if let Some(known) = known_tag {
                        if Some(known) != crate::sql::literal(&literal)?.constant() {
                            continue;
                        }
                        Sql::bool(true)
                    } else {
                        let matches = Sql::value(
                            ValueOp::Equal(false),
                            [tag.clone(), crate::sql::literal(&literal)?],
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
        let mut scalars = BTreeSet::new();
        let mut scalar_carrier: Option<PhysicalType> = None;
        let mut branches = Vec::new();
        let mut has_unit = false;
        for part in parts {
            if self.display_formulas.for_type(part).is_none() {
                if part.subtype(unit)? {
                    has_unit = true;
                    continue;
                }
                if let Some(kind) = part.display_scalar_kind(day.as_ref())? {
                    let physical = PhysicalType::logical(part)?;
                    scalar_carrier =
                        Some(scalar_carrier.map_or(physical, |old| old.common(physical)));
                    scalars.insert(kind);
                    continue;
                }
            }

            let when = self.type_matches(&value, part)?;
            if when.constant_bool() == Some(false) {
                continue;
            }
            let shown = self.displayed(value.clone(), part, rows)?;
            branches.push((when, shown.clone(), scalar_kind(&shown)));
        }
        if branches.is_empty() && !has_unit && scalars.len() == 1 {
            return Ok(value.sql);
        }
        let mut kinds = scalars.clone();
        kinds.extend(branches.iter().filter_map(|(_, shown, kind)| {
            (!shown.is_untyped_null()).then_some(*kind)
        }));
        if has_unit {
            kinds.insert(StorageKind::String);
            branches.push((
                Sql::value(ValueOp::IsUnit, [self.tag(&value)]),
                Sql::text("all"),
                StorageKind::String,
            ));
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

    /// Read the formula selected for the logical type of the reference.
    fn label(
        &mut self,
        fact: &Value,
        dtype: &Type,
        formula: &DisplayFormula,
        rows: RowsId,
        json: bool,
    ) -> Result<Sql> {
        match self.carried_metric(&formula.cell, fact, dtype)? {
            Some(label) => self.shown_label(None, label, formula, rows, json),
            None => {
                let label = self.apply_on_typed_fact(&formula.cell, fact, dtype, rows)?;
                self.shown_label(Some(fact), label, formula, rows, json)
            }
        }
    }

    /// The formula's result is presented by its own type. An absent
    /// reference has no label, even if the formula is a constant.
    fn shown_label(
        &mut self,
        fact: Option<&Value>,
        label: Value,
        formula: &DisplayFormula,
        rows: RowsId,
        json: bool,
    ) -> Result<Sql> {
        let dtype = &formula.result;
        let day = self.day();
        let label = if dtype.display_scalar_kind(day.as_ref())? == Some(StorageKind::Date) {
            let shown = scalar::model_cast(&label.sql, label.sql.physical(), PhysicalType::Date, None)?;
            label.with_sql(shown)
        } else {
            label
        };
        let shown = self.displayed(label, dtype, rows)?;
        let shown = if json { json_text_value(shown)? } else { shown };
        Ok(match fact {
            Some(fact) => Sql::case(
                [(fact.sql.clone().is_null(false), Self::missing_display(json))],
                shown,
            ),
            None => shown,
        })
    }
}

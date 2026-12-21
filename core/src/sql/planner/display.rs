//! Output projection (§7.8). Nominal facts are shown by system ID. Scalar
//! fields and explicitly selected tuple roles keep their own value types.
mod identity;
use super::scope::RowsId;
use super::layout::Value;
use super::{Failure, Planner, Result};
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

    pub(super) fn displayed_fact(&mut self, root: &CellId, rows: RowsId) -> Result<Sql> {
        let cell = self.fetch().cell(root)?;
        let StaticType::Set(dtype) = &cell.result.r#type else {
            return super::defect("display of a non-set");
        };
        let fact = self.fact(&cell, rows)?;
        let shown = self.displayed(fact, dtype)?;
        // A row of an ID image is itself a present ID, including ID(null).
        // Its logical tuple column can still have nullable payload leaves.
        let fields = dtype.product_layout(&Type::builtin(BuiltinKind::Null))?;
        Ok(if fields.is_some_and(|fields| crate::semantic_plan::identity::is_system_id(&fields)) {
            shown.typed_nullable(PhysicalType::Text, false)
        } else {
            shown
        })
    }

    /// `value` of type `dtype` as it is shown.
    pub(super) fn displayed(&mut self, value: Value, dtype: &Type) -> Result<Sql> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        // A value of type Null is shown as null.
        if dtype.is_empty()? {
            return Ok(Sql::null());
        }
        if dtype.nominal_roots().is_some() {
            return self.reference_json(value, &dtype);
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
                self.displayed_union(value, parts, &unit)
            }
            _ if dtype.display_scalar_kind(day.as_ref())?.is_some() => {
                if super::layout::always_null(&value.sql) {
                    Ok(scalar::typed_null(PhysicalType::logical(&dtype)?))
                } else {
                    Ok(value.sql)
                }
            }
            _ if dtype.has_product_type() => {
                self.displayed_tuple(value, &dtype)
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
            pieces.push(self.json_value(part, &field.dtype)?);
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
    ) -> Result<Sql> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        if dtype.nominal_roots().is_some() {
            let object = self.reference_json(value, &dtype)?;
            return Ok(Sql::value(ValueOp::Coalesce, [object, Sql::text("null")]));
        }
        if let Some(crate::sets::Node::Union { parts }) = dtype.logical_node() {
            let day = self.day();
            let mut scalar = true;
            for part in parts {
                scalar &= part.display_scalar_kind(day.as_ref())?.is_some()
                    && !part.subtype(&Type::builtin(BuiltinKind::Unit))?;
            }
            if scalar {
                return json_text_value(value.sql);
            }
            return self.displayed_alternatives(value, parts, true);
        }
        let product = dtype.has_product_type();
        let shown = self.displayed(value, &dtype)?;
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
                self.json_value(value.clone(), part)?
            } else {
                let shown = self.displayed(value.clone(), part)?;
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
    ) -> Result<Sql> {
        let day = self.day();
        if parts.iter().any(|part| part.has_product_type()) {
            return self.displayed_alternatives(value, parts, false);
        }
        let mut scalars = BTreeSet::new();
        let mut scalar_carrier: Option<PhysicalType> = None;
        let mut branches = Vec::new();
        let mut has_unit = false;
        for part in parts {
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

            let when = self.type_matches(&value, part)?;
            if when.constant_bool() == Some(false) {
                continue;
            }
            let shown = self.displayed(value.clone(), part)?;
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
            (1, Some(&kind)) => {
                // The scalar arm can share its input with a tagged nominal fact.
                let selected = scalar::refine(
                    &value.sql,
                    value.sql.physical(),
                    scalar_carrier.expect("a scalar alternative"),
                    None,
                )?;
                if textual { text(selected, &[kind])? } else { selected }
            }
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

}

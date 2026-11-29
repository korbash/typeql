//! The output value of a display column (semantics §7.8): a scalar as it is,
//! a fact by its display setting or its identity, Unit as `"all"`, and a
//! union by the alternative each value takes. Display is applied only in the
//! output projection.
use super::scope::RowsId;
use super::value::Value;
use super::{Failure, Planner, Result};
use crate::model::{FactDomain, StorageKind};
use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};
use crate::semantic_plan::values::StaticType;
use crate::semantic_plan::Type;
use crate::sql::relation::ValueOp;
use crate::sql::{scalar, scalar::PhysicalType, Sql};
use crate::storage::CellId;
use std::collections::{BTreeMap, BTreeSet};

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
    let kind = match value.physical() {
        PhysicalType::Int | PhysicalType::Decimal => StorageKind::Number,
        PhysicalType::Date => StorageKind::Date,
        PhysicalType::Timestamp => StorageKind::DateTime,
        PhysicalType::Time => StorageKind::Time,
        PhysicalType::Bool => StorageKind::Boolean,
        _ => StorageKind::String,
    };
    text(value, &[kind])
}

/// The text of a value of one of `kinds`; a choice shows the text of each
/// alternative, read in its own kind.
fn text(value: Sql, kinds: &[StorageKind]) -> Result<Sql> {
    use crate::sql::relation::Expression;
    if let Expression::Value(ValueOp::Case, arms) = super::values::unshared(&value).0.as_ref() {
        let (fallback, pairs) = arms.split_last().ok_or("case without a fallback")?;
        let mut branches = Vec::new();
        for pair in pairs.chunks(2) {
            let [when, then] = pair else {
                return super::defect("malformed case");
            };
            branches.push((when.clone(), text(then.clone(), kinds)?));
        }
        return Ok(Sql::case(branches, text(fallback.clone(), kinds)?));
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

    /// Whether a value of `dtype` has a shown form: a display setting of its
    /// type, Unit, a scalar, a fact, or a union of those. A product without
    /// a setting has none, whatever its storage.
    pub(super) fn displayable(&self, dtype: &Type) -> Result<bool> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        if dtype.is_empty()? || self.store.cell_display_value_for_type(&dtype)?.is_some() {
            return Ok(true);
        }
        let unit = Type::builtin(BuiltinKind::Unit);
        let day = self.day();
        let shown = |part: &Type| -> Result<bool> {
            Ok(part.subtype(&unit)?
                || part.display_scalar_kind(day.as_ref())?.is_some()
                || super::stored::nominal_domain(part)?.is_some())
        };
        match dtype.set_node() {
            Some(crate::sets::Node::Union { parts }) => {
                for part in parts {
                    if !shown(part)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => shown(&dtype),
        }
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
            _ if super::stored::nominal_domain(&dtype)?.is_some() => {
                let (Some(_), Some(physical)) = self.reference_kind(&dtype)? else {
                    return type_error();
                };
                Ok(self.identity_of(&value, Some(physical), false))
            }
            _ => type_error(),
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
                ValueOp::Field {
                    position: 0,
                    carrier: carrier.unwrap_or(PhysicalType::Variant),
                },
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
            let (shown, kind) = match self.store.cell_display_value_for_type(common)? {
                // The setting of this base read on the fact: null on facts of
                // other bases.
                Some(setting) => self.label(&value, &setting, rows)?,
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
            Some(StorageKind::Date) => scalar::model_cast(
                "display_date",
                &shown,
                shown.physical(),
                PhysicalType::Date,
                None,
            )?,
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
        let day = self.day();
        let mut dtype = dtype;
        loop {
            let key = crate::semantic_plan::values::Source::Nominal {
                domain: dtype.clone(),
            }
            .population_key()?;
            if let Some((_, recovery)) = self.store.selected_recovery(&key)? {
                if !recovery.is_fact_value() {
                    let selection = recovery.target_selection.cell(self.store)?;
                    let (_, identity) = crate::storage::bindings::columns(self.store, &selection)?
                        .into_iter()
                        .find(|(name, _)| name == &recovery.identity)
                        .ok_or("selected binding has no identity metric")?;
                    let StaticType::Metric(identity) = self.store.require_result(&identity)?.r#type
                    else {
                        return Err(
                            crate::CoreError::from("selected identity is not a metric").into()
                        );
                    };
                    if super::stored::nominal_domain(&identity.result)?.is_none() {
                        let Some(kind) = identity.result.display_scalar_kind(day.as_ref())? else {
                            return type_error();
                        };
                        return Ok((Some(kind), Some(PhysicalType::logical(&identity.result)?)));
                    }
                }
            }
            let Some(parent) = dtype.refinement_parent() else {
                return Ok((None, None));
            };
            dtype = parent;
        }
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
            return Err(crate::CoreError::from("invalid _value display formula").into());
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
                scalar::model_cast(
                    "display_date",
                    &label.sql,
                    label.sql.physical(),
                    PhysicalType::Date,
                    None,
                )?,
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

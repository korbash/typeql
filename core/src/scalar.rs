//! Scalar classification and conversion rules shared by expression typing,
//! binding and lowering. A conversion class says what a conversion can do.
//! Each consumer supplies the evidence required in its context.
use crate::semantic_plan::{dates::Unit, identity::BuiltinKind, Type};
use crate::sets::{Node, Predicate};
use crate::storage_kind::StorageKind;
// Keep the persisted enum and metadata unchanged. Its meaning here is
// the class of a scalar, before any choice of representation in a dialect.
pub(crate) use crate::model::PhysicalType as ScalarKind;

type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Conversion {
    Exact,
    Lossy,
    Fallible,
    Unsupported,
}

pub(crate) enum LogicalScalar<'a> {
    Type(&'a Type),
    Declared(StorageKind),
}

impl<'a> From<&'a Type> for LogicalScalar<'a> {
    fn from(value: &'a Type) -> Self {
        Self::Type(value)
    }
}

impl From<StorageKind> for LogicalScalar<'_> {
    fn from(value: StorageKind) -> Self {
        Self::Declared(value)
    }
}

/// Mixed physical kinds and identities requiring another storage
/// implementation have no implicit document encoding.
pub(crate) fn validate_document_layout(dtype: &Type) -> Result<()> {
    validate_document_keys(dtype, None)
}

/// Resolve the same logical paths used by readers and writers. A mapped key
/// must neither shadow a sibling's default name nor rename an array index.
pub(crate) fn validate_document_keys(
    dtype: &Type,
    format: Option<&crate::model::DocumentFormat>,
) -> Result<()> {
    use crate::model::{DocumentFormat, DocumentPath};
    use std::collections::BTreeSet;

    fn walk(dtype: &Type, path: &DocumentPath<'_>, remaining: &mut BTreeSet<&str>) -> Result<()> {
        let fields = dtype
            .product_layout(&Type::builtin(BuiltinKind::Null))?
            .ok_or("expected a fixed product layout")?;
        let mut siblings = BTreeSet::new();
        for field in fields.iter() {
            let (name, child) = path.child(&field.name);
            if !child.path.is_empty() {
                if remaining.remove(child.path.as_str())
                    && field
                        .name
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_digit)
                {
                    return Err(format!("cannot rename array position {}", child.path).into());
                }
                if !siblings.insert(name) {
                    return Err(
                        format!("duplicate JSON object key {name} at {}", child.path).into(),
                    );
                }
            }
            if ScalarKind::logical(&field.dtype)? == ScalarKind::Variant {
                walk(&field.dtype, &child, remaining)?;
            }
        }
        Ok(())
    }

    let mut remaining = match format {
        Some(DocumentFormat::Mapped(_, names)) => {
            if names.is_empty() || names.values().any(|key| !crate::semantics::identifier(key)) {
                return Err("expected JSON keys to be physical identifiers".into());
            }
            names.keys().map(String::as_str).collect()
        }
        _ => BTreeSet::new(),
    };
    walk(dtype, &DocumentPath::new(format), &mut remaining)?;
    if let Some(unknown) = remaining.first() {
        return Err(format!("unknown JSON role path {unknown}").into());
    }
    Ok(())
}

/// Every logical path at which a document of this type can have a key.
pub(crate) fn document_paths(
    dtype: &Type,
    path: &mut Vec<String>,
    paths: &mut std::collections::BTreeSet<String>,
) -> Result<()> {
    let fields = dtype
        .product_layout(&Type::builtin(BuiltinKind::Null))?
        .ok_or("expected a fixed product layout")?;
    for field in fields.iter() {
        path.push(field.name.clone());
        paths.insert(path.join("."));
        if ScalarKind::logical(&field.dtype)? == ScalarKind::Variant {
            document_paths(&field.dtype, path, paths)?;
        }
        path.pop();
    }
    Ok(())
}

/// Durations share the numeric SQL carrier, but their values are not
/// members of Number. Remove refinements within the correct primitive.
pub(crate) fn numeric_carrier(clean: &Type) -> Result<Type> {
    for kind in [
        BuiltinKind::Number,
        BuiltinKind::Duration,
        BuiltinKind::CalendarDuration,
    ] {
        let base = Type::builtin(kind);
        if clean.subtype(&base)? {
            return Ok(base);
        }
    }
    Ok(Type::builtin(BuiltinKind::Number))
}

/// An incoming scalar, before the table's row predicate and refinements.
/// Keep the physical integer class. Structured and nominal representations
/// use their own decoding rules.
pub(crate) fn row_carrier(declared: &Type) -> Result<Option<Type>> {
    let null = Type::builtin(BuiltinKind::Null);
    let clean = declared.without_null(&null)?;
    if clean.nominal_roots().is_some() || clean.has_product_type() || clean.is_unit_carrier() {
        return Ok(None);
    }
    let base = match ScalarKind::logical(declared)? {
        ScalarKind::Text => Type::builtin(BuiltinKind::String),
        ScalarKind::Int => Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer),
        ScalarKind::Decimal | ScalarKind::Double => numeric_carrier(&clean)?,
        ScalarKind::Bool => Type::builtin(BuiltinKind::Bool),
        ScalarKind::Variant => return Ok(None),
        _ => match clean.finite_literals() {
            Some(parts) => parts
                .into_iter()
                .try_fold(Type::empty(), |set, (ty, _)| set.union(&ty))?,
            None => clean,
        },
    };
    Ok(Some(base.union(&null)?))
}

impl ScalarKind {
    /// A single value of this type can be carried as either an integer or
    /// a real number. Their native text conversions need not coincide.
    pub(crate) fn has_numeric_classes(self) -> bool {
        matches!(self, Self::Decimal | Self::Double | Self::Variant)
    }

    pub(crate) fn logical<'a>(value: impl Into<LogicalScalar<'a>>) -> Result<Self> {
        let kind = match value.into() {
            LogicalScalar::Declared(kind) => kind,
            LogicalScalar::Type(dtype) => {
                let (dtype, kind) = dtype.scalar_storage()?;
                if kind == StorageKind::Number {
                    let integer =
                        Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
                    if dtype.subtype(&integer)? {
                        return Ok(Self::Int);
                    }
                }
                if kind == StorageKind::DateTime && date_only(&dtype) {
                    return Ok(Self::Date);
                }
                kind
            }
        };
        Ok(match kind {
            StorageKind::Boolean => Self::Bool,
            StorageKind::Number => Self::Decimal,
            StorageKind::String | StorageKind::Null => Self::Text,
            StorageKind::Date => Self::Date,
            StorageKind::DateTime => Self::Timestamp,
            StorageKind::Time => Self::Time,
            StorageKind::Any => Self::Variant,
            _ => return Err(format!("no SQL type for {kind}").into()),
        })
    }

    pub(crate) fn conversion(self, target: Self) -> Conversion {
        use Conversion::*;
        use ScalarKind::*;
        match (self, target) {
            (a, b) if a == b => Exact,
            (_, Variant) | (Int, Decimal) | (Date, Timestamp) | (Bool, Int | Decimal) => Exact,
            (Int | Decimal, Double) | (Decimal, Int) | (Timestamp, Date | Time) => Lossy,
            (Int | Decimal | Double | Bool | Date | Timestamp | Time | Variant, Text) => Exact,
            (Text | Variant, _) | (Double, Decimal | Int) | (Int | Decimal | Double, Bool) => {
                Fallible
            }
            _ => Unsupported,
        }
    }

    // These legacy spellings are part of public diagnostics, independent
    // of the dialect selected when a query is printed.
    fn diagnostic_name(self) -> &'static str {
        match self {
            Self::Bool => "BOOLEAN",
            Self::Int => "NUMBER(38,0)",
            Self::Decimal => "DECFLOAT",
            Self::Double => "DOUBLE",
            Self::Text => "VARCHAR",
            Self::Date => "DATE",
            Self::Timestamp => "TIMESTAMP_TZ",
            Self::Time => "TIME",
            Self::Variant => "VARIANT",
        }
    }
}

fn date_only(dtype: &Type) -> bool {
    match dtype.logical_node() {
        Some(Node::Literal { primitive, .. }) => date_only(primitive),
        Some(Node::Union { parts }) => parts.iter().all(date_only),
        Some(Node::Intersection { parts }) => parts.iter().any(date_only),
        _ => matches!(
            dtype.predicate(),
            Some(Predicate::Temporal {
                unit: Some(Unit::Day | Unit::Week | Unit::Month | Unit::Quarter | Unit::Year),
                ..
            })
        ),
    }
}

pub(crate) fn require_conversion<T>(
    source: ScalarKind,
    target: ScalarKind,
    proof: Option<T>,
) -> Result<T> {
    proof.ok_or_else(|| {
        format!(
            "no checked SQL conversion from {} to {}",
            source.diagnostic_name(),
            target.diagnostic_name()
        )
        .into()
    })
}

pub(crate) fn validate_public_cast(receiver: &Type, target: ScalarKind, null: &Type) -> Result<()> {
    let nonnull = receiver.without_null(null)?;
    if nonnull.is_empty()? {
        return Ok(());
    }
    let source = ScalarKind::logical(&nonnull)?;
    let supported = source.conversion(target) != Conversion::Unsupported;
    require_conversion(source, target, supported.then_some(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ScalarKind::*;

    #[test]
    fn conversion_classes_cover_the_persisted_scalar_kinds() {
        // Rows are sources, columns are targets in the same order. Pin the
        // four classes separately: only an explicit cast may request loss.
        let kinds = [
            Bool, Int, Decimal, Double, Text, Date, Timestamp, Time, Variant,
        ];
        let expected = [
            "EEEUEUUUE",
            "FEELEUUUE",
            "FLELEUUUE",
            "FFFEEUUUE",
            "FFFFEFFFE",
            "UUUUEEEUE",
            "UUUUELELE",
            "UUUUEUUEE",
            "FFFFEFFFE",
        ];
        for (source, row) in kinds.into_iter().zip(expected) {
            let actual: String = kinds
                .into_iter()
                .map(|target| match source.conversion(target) {
                    Conversion::Exact => 'E',
                    Conversion::Lossy => 'L',
                    Conversion::Fallible => 'F',
                    Conversion::Unsupported => 'U',
                })
                .collect();
            assert_eq!(actual, row, "{source:?}");
        }
    }

    #[test]
    fn public_casts_use_the_non_null_refinement_and_keep_the_diagnostic() -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let integer = Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
        let instant = Type::builtin(BuiltinKind::Time);
        let day = Type::refined(
            instant.clone(),
            Predicate::Temporal {
                kind: crate::temporal::Kind::Instant,
                unit: Some(Unit::Day),
                step: None,
            },
        );
        assert_eq!(ScalarKind::logical(&integer.union(&null)?)?, Int);
        assert_eq!(ScalarKind::logical(&day.union(&null)?)?, Date);
        assert_eq!(ScalarKind::logical(&instant)?, Timestamp);
        validate_public_cast(&instant, Date, &null)?;
        validate_public_cast(&null, Time, &null)?;
        let error = validate_public_cast(&day.union(&null)?, Decimal, &null).unwrap_err();
        assert_eq!(
            error.to_string(),
            "no checked SQL conversion from DATE to DECFLOAT"
        );
        Ok(())
    }
}

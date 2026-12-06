//! Formula result typing and projection rules for the dimension front end.
use crate::semantic_plan::Type;
use crate::sets::Component;
use crate::storage::cell_operation::TableKey;

pub(crate) fn option_names<'a>(
    keys: impl IntoIterator<Item = &'a TableKey>,
    accepted: &[&str],
    context: &str,
) -> Result<(), crate::CoreError> {
    for key in keys {
        match key {
            TableKey::Name(name) if accepted.contains(&name.as_str()) => {}
            TableKey::Name(name) => return Err(format!("unknown {context} option {name}").into()),
            _ => return Err(format!("{context} options require string keys").into()),
        }
    }
    Ok(())
}

pub(crate) struct BinaryType<'a> {
    pub operator: Option<crate::formula::Operator>,
    pub left: &'a Type,
    pub right: &'a Type,
    pub integer: &'a Type,
    pub null: &'a Type,
    /// None means a typed operand; Some records a literal's integrality.
    pub left_literal_integral: Option<bool>,
    pub right_literal_integral: Option<bool>,
    pub nullable: bool,
}
/// Integer arithmetic preserves the exact result type when proved.
pub(crate) fn binary_type(request: BinaryType<'_>) -> Result<Option<Type>, crate::CoreError> {
    use crate::formula::Operator;
    let a = request.left.without_null(request.null)?;
    let b = request.right.without_null(request.null)?;
    let integral = |t: &Type, literal: Option<bool>| -> Result<bool, crate::CoreError> {
        match literal {
            Some(value) => Ok(value),
            None => t.subtype(request.integer),
        }
    };
    if matches!(
        request.operator,
        Some(Operator::Add | Operator::Subtract | Operator::Multiply)
    ) && integral(&a, request.left_literal_integral)?
        && integral(&b, request.right_literal_integral)?
    {
        Ok(Some(if request.nullable {
            request.integer.union(request.null)?
        } else {
            request.integer.clone()
        }))
    } else {
        Ok(None)
    }
}
#[derive(serde::Serialize)]
pub(crate) struct ScalarType<T> {
    #[serde(rename = "type")]
    pub dtype: T,
    pub returns: T,
    pub nullable: bool,
}

pub(crate) fn scalar(
    dtype: &Type,
    null: &Type,
    add_null: bool,
) -> Result<ScalarType<Type>, crate::CoreError> {
    let nullable = !dtype.disjoint(null)? || add_null;
    let value = dtype.without_null(null)?;
    let returns = if add_null {
        dtype.union(null)?
    } else {
        dtype.clone()
    };
    Ok(ScalarType {
        dtype: if value.is_empty()? {
            null.clone()
        } else {
            value
        },
        returns,
        nullable,
    })
}

pub(crate) fn identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn storage_capabilities(
    dtype: &Type,
    kind: crate::storage_kind::StorageKind,
) -> Vec<String> {
    use crate::storage_kind::StorageKind as Kind;
    let mut result = vec![
        "symbol",
        "comparable",
        "nullable",
        "aggregate_any",
        "dimension",
        "window",
    ];
    match kind {
        Kind::Boolean => result.extend(["boolean", "aggregate_boolean"]),
        Kind::Number => result.extend(["ordered", "number", "aggregate_number"]),
        Kind::String => result.extend(["ordered", "string"]),
        Kind::DateTime => result.extend(["ordered", "datetime"]),
        Kind::Date => result.extend(["ordered", "date"]),
        Kind::Time => result.extend(["ordered", "time"]),
        Kind::Record => result.extend(["record", "row_transform"]),
        _ => {}
    }
    let mut names = Vec::new();
    let mut at = dtype;
    loop {
        if let Some(crate::sets::Predicate::Temporal {
            kind: crate::temporal::Kind::Instant,
            unit,
            ..
        }) = at.predicate()
        {
            names.push(unit.map_or("", |unit| unit.name()));
        }
        let Some(parent) = at.refinement_parent() else {
            break;
        };
        at = parent;
    }
    let mut owned: Vec<String> = result.into_iter().map(|s| format!("typeql.{s}")).collect();
    for name in names {
        let key = format!("typeql.{name}");
        if !owned.contains(&key) {
            owned.push(key);
        }
    }
    owned
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};

    #[test]
    fn declared_roots_are_independent_and_builtin_subsets_share_their_carrier() {
        let dtype = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "demo".into(),
            name: "item".into(),
        }));
        let number = Type::builtin(BuiltinKind::Number);
        let subset = Type::subset(
            NominalDeclKey {
                namespace: "demo".into(),
                name: "count".into(),
            },
            number.clone(),
        );
        assert_eq!(
            dtype.storage_kind().unwrap(),
            crate::storage_kind::StorageKind::Any
        );
        assert!(dtype.disjoint(&number).unwrap());
        assert!(subset.subtype(&number).unwrap());
        assert_eq!(subset.carrier(), &number);
        assert_eq!(
            subset.storage_kind().unwrap(),
            crate::storage_kind::StorageKind::Number
        );
    }

    #[test]
    fn nullable_storage_keeps_the_declared_scalar_kind() {
        let number = Type::builtin(BuiltinKind::Number);
        let null = Type::builtin(BuiltinKind::Null);
        let result = scalar(&number.union(&null).unwrap(), &null, false).unwrap();
        assert_eq!(
            result.dtype.storage_kind().unwrap(),
            crate::storage_kind::StorageKind::Number
        );
        assert!(result.nullable);
    }
}

/// Public integer result rule shared by declaration and owned operation adapters.
pub(crate) fn integer_operation(
    method: crate::storage::cell_operation::Method,
    precision: Option<f64>,
) -> bool {
    use crate::storage::cell_operation::Method::*;
    matches!(method, Floor | Ceil) || method == Round && precision.unwrap_or(0.) <= 0.
}

/// The named product rule used by set requests and owned value construction.
pub(crate) fn product_fields<T: Clone>(
    fields: &[(String, T)],
) -> Result<Vec<Component<T>>, crate::CoreError> {
    if fields.len() < 2 {
        return Err("named product expects at least two fields".into());
    }
    let mut fields = fields.to_vec();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    let mut components = Vec::new();
    let mut names = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        let name = field.0.as_str();
        if !identifier(name) {
            return Err("product field name must be an identifier".into());
        }
        if names.last().is_some_and(|v| v == name) {
            return Err(format!("duplicate product field {name}").into());
        }
        names.push(name.to_owned());
        components.push(Component {
            name: name.into(),
            dtype: field.1.clone(),
            path: packed_component(i, fields.len()),
        });
    }
    Ok(components)
}

/// Path used by the legacy binary SQL representation of a product.
pub(crate) fn packed_component(index: usize, count: usize) -> Vec<String> {
    let mut path = vec!["left".into(); count - (index + 1).max(2)];
    path.push(if index == 0 { "left" } else { "right" }.into());
    path
}

#[cfg(test)]
mod typed_algebra_tests {
    use super::*;
    use crate::semantic_plan::identity::BuiltinKind::*;

    #[test]
    fn nullable_carriers_and_literal_identities_are_canonical() {
        let number = Type::builtin(Number);
        let null = Type::builtin(Null);
        let literal = |value| number.literal(&value).unwrap();
        assert_eq!(literal(2.into()), literal(2.0.into()));
        assert_ne!(
            literal(9007199254740992_i64.into()),
            literal(9007199254740993_i64.into())
        );
        assert_eq!(null.without_null(&null).unwrap(), Type::empty());
        let scalar = scalar(&number, &null, true).unwrap();
        assert_eq!(scalar.dtype, number);
        assert!(scalar.nullable);
        assert_eq!(scalar.returns, number.union(&null).unwrap());
    }

    #[test]
    fn product_roles_project_without_establishing_inclusion() {
        let number = Type::builtin(Number);
        let string = Type::builtin(String);
        let null = Type::builtin(Null);
        let pair = number.product(&string);
        let product = Type::named_product(&[
                ("amount".into(), number.clone()),
                ("currency".into(), string.clone()),
            ])
            .unwrap();
        let reordered = Type::named_product(&[
                ("currency".into(), string.clone()),
                ("amount".into(), number.clone()),
            ])
            .unwrap();
        let other = Type::named_product(&[
                ("count".into(), number.clone()),
                ("currency".into(), string),
            ])
            .unwrap();
        assert_eq!(product, reordered);
        assert!(product.disjoint(&other).unwrap());
        assert!(product.disjoint(&pair).unwrap());
        assert_eq!(
            product.named_path("amount", &null).unwrap(),
            Some(vec!["left".into()])
        );
        assert_eq!(product.named_path("_size", &null).unwrap(), None);
        assert_eq!(
            pair.component("left", false, &null).unwrap(),
            Some(number.clone())
        );
        assert!(!pair.subtype(&number).unwrap());
    }
}

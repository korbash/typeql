//! Carriers of stored values: the nominal base of a fact type and the layout
//! of a stored column that holds values of several physical types.
use crate::model::StoredKey;
use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};
use crate::semantic_plan::Type;
use crate::sets::Node;
use crate::sql::scalar::PhysicalType;
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, crate::CoreError>;

/// The layout of a stored value of this type.
pub(super) fn stored_key(dtype: &Type) -> Result<Option<StoredKey>> {
    let null = Type::builtin(BuiltinKind::Null);
    let dtype = dtype.without_null(&null)?;
    let carrier = dtype.carrier();
    if let Some(base) = nominal_domain(carrier)? {
        return Ok(Some(StoredKey::Nominal(base)));
    }
    let alternatives = match carrier.logical_node() {
        Some(Node::Union { parts }) => parts.iter().collect::<Vec<_>>(),
        _ => vec![&dtype],
    };
    if !alternatives
        .iter()
        .any(|alternative| alternative.has_product_type())
    {
        let unit_type = Type::builtin(BuiltinKind::Unit);
        let unit = alternatives.contains(&&unit_type);
        let kinds = alternatives
            .iter()
            .filter(|alternative| ***alternative != unit_type)
            .map(|alternative| PhysicalType::logical(*alternative))
            .collect::<Result<BTreeSet<_>>>()?;
        if (unit || kinds.len() > 1) && !kinds.contains(&PhysicalType::Variant) {
            return Ok(Some(StoredKey::ScalarUnion {
                kinds: kinds.into_iter().collect(),
                unit,
            }));
        }
        return Ok(Some(StoredKey::Scalar(PhysicalType::logical(&dtype)?)));
    }
    let scalars = alternatives
        .iter()
        .copied()
        .filter(|part| !part.has_product_type())
        .collect::<Vec<_>>();
    if !scalars.is_empty() {
        // Only distinct physical kinds identify these alternatives. A
        // nominal fact or Unit can share ARRAY with a product and needs an
        // explicit discriminator rather than a guessed storage layout.
        if scalars
            .iter()
            .any(|part| **part == Type::builtin(BuiltinKind::Unit))
        {
            return Ok(None);
        }
        for scalar in &scalars {
            if PhysicalType::logical(*scalar)? == PhysicalType::Variant {
                return Ok(None);
            }
        }
        let combine = |parts: Vec<&Type>| -> Result<Type> {
            let mut result = Type::empty();
            for part in parts {
                result = result.union(part)?;
            }
            Ok(result)
        };
        let scalar = combine(scalars)?;
        let product = combine(
            alternatives
                .iter()
                .copied()
                .filter(|part| part.has_product_type())
                .collect(),
        )?;
        let (Some(scalar), Some(product)) = (stored_key(&scalar)?, stored_key(&product)?) else {
            return Ok(None);
        };
        return Ok(Some(StoredKey::ScalarOrProduct {
            scalar: Box::new(scalar),
            product: Box::new(product),
        }));
    }
    let mut roles = None;
    for alternative in alternatives {
        let Some(Node::Product { fields, .. }) = alternative.logical_node() else {
            return Ok(None);
        };
        let names = fields
            .iter()
            .map(|field| field.name.clone())
            .collect::<Vec<_>>();
        if roles.as_ref().is_some_and(|roles| *roles != names) {
            return Ok(None);
        }
        roles = Some(names);
    }
    let [Some(left), Some(right)] = [
        carrier.component("left", true, &null)?,
        carrier.component("right", true, &null)?,
    ] else {
        return Ok(None);
    };
    let [Some(left), Some(right)] = [stored_key(&left)?, stored_key(&right)?] else {
        return Ok(None);
    };
    Ok(Some(StoredKey::Product {
        roles: roles.unwrap_or_default(),
        left: Box::new(left),
        right: Box::new(right),
    }))
}

/// The one declared base whose facts a value of this type is, if any.
pub(super) fn nominal_domain(dtype: &Type) -> Result<Option<BaseIdentity>> {
    Ok(match dtype.carrier() {
        Type::Base(base @ BaseIdentity::Declared(_)) => Some(base.clone()),
        Type::Set(node) => match node.as_ref() {
            Node::Literal { primitive, .. } => nominal_domain(primitive)?,
            Node::Union { parts } => {
                let mut domain = None;
                for part in parts {
                    if *part == Type::builtin(BuiltinKind::Null) {
                        continue;
                    }
                    let Some(key) = nominal_domain(part)? else {
                        return Ok(None);
                    };
                    if domain.as_ref().is_some_and(|domain| *domain != key) {
                        return Ok(None);
                    }
                    domain = Some(key);
                }
                domain
            }
            _ => None,
        },
        _ => None,
    })
}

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
pub(super) fn stored_key(
    dtype: &Type,
    reference_identity: &impl Fn(&Type) -> super::Result<Option<Type>>,
) -> super::Result<Option<StoredKey>> {
    key_layout(dtype, reference_identity, &mut BTreeSet::new())
}

fn key_layout(
    dtype: &Type,
    reference_identity: &impl Fn(&Type) -> super::Result<Option<Type>>,
    active: &mut BTreeSet<crate::semantic_plan::TypeId>,
) -> super::Result<Option<StoredKey>> {
    let null = Type::builtin(BuiltinKind::Null);
    let dtype = dtype.without_null(&null)?;
    let carrier = dtype.carrier();
    if let Some(base) = nominal_domain(carrier)? {
        // A stored nominal component contains the selected key of its
        // fact. Decode it in that key's layout, including nested roles.
        return match reference_identity(&dtype)? {
            Some(key) => {
                let id = dtype.identity();
                if !active.insert(id) {
                    return Err(super::recoveries::cyclic_recovery());
                }
                let layout = key_layout(&key, reference_identity, active);
                active.remove(&id);
                layout
            }
            None => Ok(Some(StoredKey::Nominal(base))),
        };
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
        let (Some(scalar), Some(product)) = (
            key_layout(&scalar, reference_identity, active)?,
            key_layout(&product, reference_identity, active)?,
        ) else {
            return Ok(None);
        };
        return Ok(Some(StoredKey::ScalarOrProduct {
            scalar: Box::new(scalar),
            product: Box::new(product),
        }));
    }
    let Some(roles) = dtype.product_layout(&null)? else {
        return Ok(None);
    };
    let mut fields = Vec::with_capacity(roles.len());
    for role in roles.iter() {
        let Some(key) = key_layout(&role.dtype, reference_identity, active)? else {
            return Ok(None);
        };
        fields.push((role.name.clone(), key));
    }
    Ok(Some(StoredKey::Product { fields }))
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

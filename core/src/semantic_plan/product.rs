//! Product construction over typed leaves and logical source keys.
use super::{BinaryValue, Expr, Operand, Type};
use crate::formula::ExpressionKind;
use crate::formula::{Expression, Metadata, NamedField};
type Result<T> = std::result::Result<T, crate::CoreError>;

/// Structural members are selected from the exact owned result type, before
/// presentation. Named products expose names; positional products expose sides.
pub(crate) fn projection_path(
    dtype: &Type,
    name: &str,
    null: &Type,
) -> Result<Option<Vec<String>>> {
    if let Some(path) = dtype.named_path(name, null)? {
        return Ok(Some(path));
    }
    if matches!(name, "left" | "right") && dtype.component(name, false, null)?.is_some() {
        return Ok(Some(vec![name.into()]));
    }
    Ok(None)
}

/// Typed projection over one parent expression. The caller supplies a direct
/// Cell reference (or its ordered PairElement view), never independent fields.
pub(crate) fn project(
    mut expression: Expr,
    dtype: &Type,
    path: &[String],
    null: &Type,
) -> Result<(Expr, Type)> {
    let mut dtype = dtype.to_owned();
    for side in path {
        if !matches!(side.as_str(), "left" | "right") {
            return Err("invalid product projection".into());
        }
        dtype = dtype
            .component(side, true, null)?
            .ok_or("not a product component")?;
        let kind = dtype.storage_kind()?;
        expression = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Call {
                name: format!("tuple_{side}_{kind}"),
                arguments: vec![expression],
            },
        }));
    }
    Ok((expression, dtype))
}

pub(crate) fn apply(
    pair: bool,
    names: Option<&[String]>,
    values: Vec<Operand>,
) -> Result<BinaryValue> {
    if values.len() < 2 {
        return Err("product expects at least two fields".into());
    }
    if names.is_some_and(|names| names.len() != values.len()) {
        return Err("product field count differs from its values".into());
    }
    let anchor = values
        .iter()
        .find(|value| !value.source_key.is_unit())
        .unwrap_or(&values[0]);
    for value in &values {
        if value.shape != crate::model::MetricShape::Scalar {
            return Err("product requires scalar metrics".into());
        }
        if !value.source_key.is_unit() && value.source_key != anchor.source_key {
            return Err("product components must have the same source".into());
        }
    }
    let mut returns = values[0].value_type.clone();
    for value in values.iter().skip(1) {
        returns = returns.product(&value.value_type);
    }
    if let Some(names) = names {
        let fields = names
            .iter()
            .zip(&values)
            .map(|(name, value)| (name.clone(), value.value_type.clone()))
            .collect::<Vec<_>>();
        returns = returns.named_product(&fields)?;
    }
    let leaves = values
        .iter()
        .map(|value| value.expression.clone())
        .collect::<Vec<_>>();
    let expression = if pair {
        Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Pair { values: leaves },
        }))
    } else {
        let mut parts = leaves.iter();
        let mut result = parts.next().unwrap().clone();
        for right in parts {
            result = Expr::call("tuple", vec![result, right.clone()]);
        }
        if let (Some(names), Expr::Node(node)) = (names, &mut result) {
            node.meta_mut().named_fields = Some(
                names
                    .iter()
                    .zip(leaves)
                    .map(|(name, value)| NamedField {
                        name: name.clone(),
                        value,
                    })
                    .collect(),
            );
        }
        result
    };
    Ok(BinaryValue {
        expression,
        source: anchor.source.clone(),
        returns,
        nullable: false,
    })
}

/// Ordered component types of the existing left-associated pair product.
pub(crate) fn component_types(dtype: &Type, count: usize) -> Result<Vec<Type>> {
    if count == 1 {
        return Ok(vec![dtype.clone()]);
    }
    let Some(crate::sets::Node::Product { left, right, .. }) = dtype.set_node() else {
        return Err("aggregation pair has no product type".into());
    };
    let mut fields = component_types(left, count - 1)?;
    fields.push(right.clone());
    Ok(fields)
}

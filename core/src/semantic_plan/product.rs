//! Product construction over typed leaves and logical source keys.
use super::{BinaryValue, Expr, Operand, SourceKey};
use crate::formula::{Expression, Metadata, NamedField};
type Result<T> = std::result::Result<T, crate::CoreError>;

/// Structural members are selected from the exact owned result type, before
/// presentation. Named products expose names; positional products expose sides.
pub(crate) fn projection_path(
    sets: &mut crate::sets::Engine,
    dtype: &str,
    name: &str,
    null: &str,
) -> Result<Option<Vec<String>>> {
    if let Some(path) = crate::semantics::named_path(sets, dtype, name, null)? {
        return Ok(Some(path));
    }
    if matches!(name, "left" | "right")
        && crate::semantics::component(sets, dtype, name, false, null)?.is_some()
    {
        return Ok(Some(vec![name.into()]));
    }
    Ok(None)
}

/// Typed projection over one parent expression. The caller supplies a direct
/// Cell reference (or its ordered PairElement view), never independent fields.
pub(crate) fn project<I: Clone, S: Clone, P: Clone>(
    sets: &mut crate::sets::Engine,
    mut expression: Expr<I, S, P>,
    dtype: &str,
    path: &[String],
    null: &str,
) -> Result<(Expr<I, S, P>, String)> {
    let mut dtype = dtype.to_owned();
    for side in path {
        if !matches!(side.as_str(), "left" | "right") {
            return Err("invalid product projection".into());
        }
        dtype = crate::semantics::component(sets, &dtype, side, true, null)?
            .ok_or("not a product component")?;
        let kind = crate::semantics::storage_kind(sets, &dtype)?;
        expression = Expr::Node(Box::new(Expression::Call {
            meta: Metadata::default(),
            name: format!("tuple_{side}_{kind}"),
            arguments: vec![expression],
        }));
    }
    Ok((expression, dtype))
}

pub(crate) fn apply<I: Clone, S: Clone, P: Clone, F: Clone, K: SourceKey>(
    sets: &mut crate::sets::Engine,
    pair: bool,
    names: Option<&[String]>,
    values: Vec<Operand<I, S, K>>,
) -> Result<BinaryValue<I, S, P, F>> {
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
    let mut returns = values[0].inference_type.clone();
    for value in values.iter().skip(1) {
        returns = crate::set_ops::product(sets, &returns, &value.inference_type)?;
    }
    if let Some(names) = names {
        let fields = names
            .iter()
            .zip(&values)
            .map(|(name, value)| (name.clone(), value.inference_type.clone()))
            .collect::<Vec<_>>();
        returns = crate::semantics::named_product(sets, &returns, &fields)?;
    }
    let plan = |formula: bool| {
        let leaves = values
            .iter()
            .map(|value| {
                Expr::Input(if formula {
                    value.formula.clone()
                } else {
                    value.expression.clone()
                })
            })
            .collect::<Vec<_>>();
        if pair {
            return Expr::Node(Box::new(Expression::Pair {
                meta: Metadata::default(),
                values: leaves,
            }));
        }
        let mut parts = leaves.iter();
        let mut left = parts.next().unwrap().clone();
        for right in parts {
            left = Expr::Node(Box::new(Expression::Call {
                meta: Metadata::default(),
                name: "tuple".into(),
                arguments: vec![left, right.clone()],
            }));
        }
        if formula {
            if let (Some(names), Expr::Node(node)) = (names, &mut left) {
                let Expression::Call { meta, .. } = node.as_mut() else {
                    unreachable!()
                };
                meta.named_fields = Some(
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
        }
        left
    };
    Ok(BinaryValue {
        expression: plan(false),
        formula: plan(true),
        source: anchor.source.clone(),
        returns,
        nullable: false,
    })
}

/// Ordered component types of the existing left-associated pair product.
pub(crate) fn component_types(
    sets: &crate::sets::Engine,
    dtype: &str,
    count: usize,
) -> Result<Vec<String>> {
    if count == 1 {
        return Ok(vec![dtype.into()]);
    }
    let node = sets.node(dtype)?;
    if node.tag != "product" {
        return Err("aggregation pair has no product type".into());
    }
    let mut fields = component_types(sets, &node.left, count - 1)?;
    fields.push(node.right.clone());
    Ok(fields)
}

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
    Ok(dtype
        .role_projection(name, null)?
        .and_then(|projection| projection.uniform_path().map(<[_]>::to_vec)))
}

/// Typed projection over one parent expression. The caller supplies a direct
/// Cell reference, never independent fields.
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
        let physical_type = crate::sql::scalar::PhysicalType::logical(&dtype)?;
        expression = Expr::Node(Box::new(Expression {
            meta: Metadata {
                physical_type: Some(physical_type),
                product_field: Some(crate::formula::ProductField {
                    position: usize::from(side == "right"),
                    keyed: dtype.needs_fact_key(),
                }),
                ..Metadata::default()
            },
            kind: ExpressionKind::Call {
                name: "product_field".into(),
                arguments: vec![expression],
            },
        }));
    }
    Ok((expression, dtype))
}

/// Select a role using the exact layout tag when alternatives place it in
/// different positions.
pub(crate) fn lower_projection(
    expression: Expr,
    dtype: &Type,
    projection: super::types::FieldProjection,
    null: &Type,
) -> Result<(Expr, Type)> {
    if let Some(path) = projection.uniform_path() {
        let (expression, _) = project(expression, dtype, path, null)?;
        return Ok((expression, projection.dtype));
    }
    if projection.alternatives.is_empty() {
        return Ok((
            Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Null {},
            })),
            projection.dtype,
        ));
    }
    let tag = Expr::call("tuple_roles", vec![expression.clone()]);
    let branches = projection
        .alternatives
        .into_iter()
        .map(|alternative| {
            let tag_value =
                crate::sql::tuple_role_tag(alternative.roles.iter().map(String::as_str));
            let when = Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Compare {
                    operator: crate::formula::Operator::Equal,
                    left: tag.clone(),
                    right: Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Literal {
                            value: tag_value.into(),
                        },
                    })),
                },
            }));
            let (then_value, _) = project(
                expression.clone(),
                &alternative.input,
                &alternative.path,
                null,
            )?;
            Ok(crate::formula::Branch { when, then_value })
        })
        .collect::<Result<Vec<_>>>()?;
    let expression = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Case {
            branches,
            default: Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Null {},
            })),
        },
    }));
    Ok((expression, projection.dtype))
}

pub(crate) fn apply(names: Option<&[String]>, values: Vec<Operand>) -> Result<BinaryValue> {
    if values.len() < 2 {
        return Err("tq.tuple expects at least two values".into());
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
    Ok(BinaryValue {
        expression: result,
        source: anchor.source.clone(),
        returns,
        nullable: false,
    })
}

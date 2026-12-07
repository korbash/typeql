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
    let mut remaining = path;
    while !remaining.is_empty() {
        let fields = dtype.product_layout(null)?.ok_or("not a product component")?;
        if let Some((index, role, count)) = fields.iter().enumerate().find_map(|(index, field)| {
            let saved = crate::semantics::packed_component(index, fields.len());
            remaining.starts_with(&saved).then_some((index, field, saved.len()))
        }) {
            let result = dtype.role_projection(&role.name, null)?
                .ok_or("invalid product role")?.dtype;
            expression = projected_role(expression, index, &role.name, &result)?;
            remaining = &remaining[count..];
            dtype = result;
        } else if remaining[0] == "left" && fields.len() > 2
            && fields[0].name == "1"
        {
            // The public left projection of a flat positional tuple is its prefix.
            let prefix = &fields[..fields.len() - 1];
            let roles = prefix.iter().enumerate().map(|(index, field)| {
                projected_role(expression.clone(), index, &field.name, &field.dtype)
            }).collect::<Result<Vec<_>>>()?;
            expression = Expr::call("tuple", roles);
            dtype = Type::positioned(prefix.iter().map(|field| field.dtype.clone()).collect());
            remaining = &remaining[1..];
        } else {
            return Err("invalid product projection".into());
        }
    }
    Ok((expression, dtype))
}

pub(super) fn project_role(expression: Expr, dtype: &Type, name: &str, null: &Type) -> Result<Expr> {
    let roles = dtype.product_layout(null)?.ok_or("projection has no product roles")?;
    let (index, role) = roles.iter().enumerate().find(|(_, role)| role.name == name)
        .ok_or("invalid product role")?;
    let dtype = dtype.role_projection(name, null)?.map_or_else(|| role.dtype.clone(), |role| role.dtype);
    projected_role(expression, index, name, &dtype)
}

fn projected_role(expression: Expr, index: usize, role: &str, dtype: &Type) -> Result<Expr> {
    Ok(Expr::Node(Box::new(Expression {
        meta: Metadata {
            physical_type: Some(crate::sql::scalar::PhysicalType::logical(dtype)?),
            field_name: Some(role.to_owned()),
            product_field: Some(crate::formula::ProductField {
                position: index,
                keyed: dtype.needs_fact_key(),
            }),
            ..Metadata::default()
        },
        kind: ExpressionKind::Call {
            name: "product_field".into(),
            arguments: vec![expression],
        },
    })))
}

/// Select a role using the product layout when alternatives place it in
/// different positions.
pub(crate) fn lower_projection(
    expression: Expr,
    dtype: &Type,
    projection: super::types::FieldProjection,
    null: &Type,
) -> Result<(Expr, Type)> {
    if let Some(path) = projection.uniform_path().filter(|_| {
        projection.alternatives.len() == 1
    }) {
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
    let branches = projection
        .alternatives
        .into_iter()
        .map(|alternative| {
            let when = Expr::Node(Box::new(Expression {
                meta: Metadata {
                    shape: Some(crate::formula::ValueShape::Roles(alternative.roles)),
                    ..Default::default()
                },
                kind: ExpressionKind::Call {
                    name: crate::sql::SHAPE_MATCHES.into(),
                    arguments: vec![expression.clone()],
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
    let types = values.iter().map(|value| value.value_type.clone());
    let returns = match names {
        Some(names) => Type::named_product(&names.iter().cloned().zip(types).collect::<Vec<_>>())?,
        None => Type::positioned(types.collect()),
    };
    let leaves = values
        .iter()
        .map(|value| value.expression.clone())
        .collect::<Vec<_>>();
    let mut result = Expr::call("tuple", leaves.clone());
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

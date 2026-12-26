//! Product construction over typed leaves and logical source keys.
use super::{BinaryValue, Expr, Operand, Type};
use crate::formula::ExpressionKind;
use crate::formula::{Expression, Metadata, NamedField};
use crate::lua_boundary::SetOperator;
use crate::storage::{cell_operation::Operation, CellFormula, CellId, CellInput};
type Result<T> = std::result::Result<T, crate::CoreError>;

/// Postorder syntax groups preserve parentheses without a recursive wire value.
#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum ProductOperand<T> {
    Group { group: usize },
    Value(T),
}

/// Re-associate written multiplications before hashing the formula. This
/// concerns pure multiplication syntax only. Types determine role layouts.
pub(crate) fn positional_formula<T>(
    groups: &[Vec<ProductOperand<T>>],
    mut operand_cell: impl FnMut(&T) -> Result<CellId>,
    mut formula: impl FnMut(&CellId) -> Result<Option<CellFormula>>,
) -> Result<CellFormula> {
    let operator = SetOperator::Product;
    let root = groups.len().checked_sub(1).ok_or("product has no operands")?;
    let mut pending = vec![(root, groups[root].iter())];
    let mut inputs = Vec::new();
    while let Some((group, operands)) = pending.last_mut() {
        match operands.next() {
            Some(ProductOperand::Group { group: child }) if child < group => {
                crate::interrupt::check()?;
                pending.push((*child, groups[*child].iter()));
            }
            Some(ProductOperand::Group { .. }) => return Err("invalid product operand group".into()),
            Some(ProductOperand::Value(operand)) => {
                let cell = operand_cell(operand)?;
                match formula(&cell)? {
                    Some(CellFormula {
                        operation: Operation::SetExpression { operator: SetOperator::Product, .. },
                        inputs: parts,
                    }) => inputs.extend(parts),
                    _ => inputs.push(CellInput::Cell(cell)),
                }
            }
            None => {
                pending.pop();
            }
        }
    }
    if inputs.len() < 2 {
        return Err("tq.product expects at least two dimensions".into());
    }
    Ok(CellFormula {
        operation: Operation::SetExpression { operator, fields: Vec::new() },
        inputs,
    })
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
    for role in path {
        let projection = dtype.role_projection(role, null)?.ok_or("invalid product role")?;
        (expression, dtype) = lower_projection(expression, projection)?;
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
            physical_type: Some(crate::scalar::ScalarKind::logical(dtype)?),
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
    projection: super::types::FieldProjection,
) -> Result<(Expr, Type)> {
    if let Some(first) = projection.alternatives.first().filter(|first| {
        projection.alternatives.iter().all(|other| other.position == first.position)
    }) {
        let expression = projected_role(expression, first.position, &projection.role, &projection.dtype)?;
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
                    name: crate::formula::ValueShape::MATCHES.into(),
                    arguments: vec![expression.clone()],
                },
            }));
            let then_value = projected_role(
                expression.clone(),
                alternative.position,
                &projection.role,
                &projection.dtype,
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
    if names.is_some() && values.is_empty() {
        return Err("named tuple expects at least one field".into());
    }
    if names.is_none() && values.len() < 2 {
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

/// Whether the stored role paths determine every value of `dtype` at `path`.
pub(crate) fn projections_cover(
    dtype: &Type,
    path: &mut Vec<String>,
    stored: &std::collections::BTreeSet<Vec<String>>,
    null: &Type,
) -> Result<bool> {
    Ok(empty_encoding(dtype, path, Some(stored), null)?.is_some())
}

/// A split history field stores every leaf, with no intermediate columns.
pub(crate) fn leaves_preserve_presence(dtype: &Type, null: &Type) -> Result<bool> {
    Ok(empty_encoding(dtype, &mut Vec::new(), None, null)?.is_some())
}

/// Return the subset encoded entirely by NULL slots, or None if these
/// projections cannot distinguish the values. A whole stored subtree
/// preserves its own presence, even if all of its children are nullable.
fn empty_encoding(
    dtype: &Type,
    path: &mut Vec<String>,
    stored: Option<&std::collections::BTreeSet<Vec<String>>>,
    null: &Type,
) -> Result<Option<Type>> {
    if stored.is_some_and(|paths| paths.contains(path.as_slice())) {
        return Ok(Some(dtype.intersection(null)?));
    }
    if stored.is_some() && path.len() > 64 {
        return Ok(None);
    }
    let Some(fields) = dtype.product_layout(null)? else {
        return if stored.is_none() {
            Ok(Some(dtype.intersection(null)?))
        } else {
            Ok(None)
        };
    };
    let mut fields = fields.into_owned();
    for field in &mut fields {
        path.push(field.name.clone());
        let result = empty_encoding(&field.dtype, path, stored, null)?;
        path.pop();
        let Some(empty) = result else { return Ok(None) };
        field.dtype = empty;
    }
    // Intersect with the original type: each role can admit NULL without
    // any single alternative admitting NULL in every role simultaneously.
    let present = dtype.intersection(&Type::product_from_roles(fields))?;
    if dtype.disjoint(null)? {
        return Ok(Some(present));
    }
    Ok(present.is_empty()?.then(|| null.clone()))
}

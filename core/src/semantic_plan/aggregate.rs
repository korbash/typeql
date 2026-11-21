//! Aggregate semantics over owned typed operands.
use super::values::Source;
use super::{Expr, Operand};
use crate::formula::{Aggregate, ExpressionKind};
use crate::temporal::Builtins;
use crate::{
    formula::{Expression, Metadata, Operator},
    storage::cell_operation::{Argument, Method, TableKey},
};
type Result<T> = std::result::Result<T, crate::CoreError>;

pub(super) fn axis_column(index: usize) -> String {
    format!("__typeql_axis_{}", index + 1)
}
pub(super) fn grouping_column(index: usize) -> String {
    format!("__typeql_grouping_{}", index + 1)
}
pub(crate) struct Key {
    pub expression: Expr,
    pub dtype: super::Type,
    pub shape: crate::model::MetricShape,
    pub nullable: bool,
    pub source_key: super::values::ResolvedSourceKey,
    pub role: String,
    pub rolled: bool,
}
pub(crate) struct Group {
    pub input: Source,
    pub dimensions: Vec<Expr>,
    pub filter: Option<Expr>,
    pub cube: Option<super::CubeSchema>,
}
pub(crate) struct Output {
    pub expression: Expr,
    pub group: Group,
    pub domain: super::Type,
    pub returns: super::Type,
    pub nullable: bool,
}
pub(crate) fn apply(
    method: Method,
    receiver: Operand,
    dimensions: Vec<Key>,
    types: &crate::temporal::Types,
) -> Result<Output> {
    let name = method.name();
    let count_facts = method == Method::Count && receiver.shape == crate::model::MetricShape::Row;
    if !count_facts {
        crate::metrics::require_scalar(receiver.shape, name)?;
    }
    let kind = receiver.dtype.storage_kind()?;
    if matches!(method, Method::Sum | Method::Avg)
        && kind != crate::storage_kind::StorageKind::Number
        && !(method == Method::Sum && kind == crate::storage_kind::StorageKind::Boolean)
    {
        return Err(format!("{name} requires a numeric metric").into());
    }
    // A non-nullable metric says nothing about the number of source facts.
    // An ungrouped, unfiltered Unit source is known to contain its one fact.
    let nullable = !dimensions.is_empty() || !receiver.source_key.is_unit() || receiver.nullable;
    let temporal = if matches!(method, Method::Sum | Method::Avg) {
        crate::temporal::operation(method, &receiver.value_type, &receiver.dtype, types)?
    } else {
        None
    };
    let returns = result_type(
        method,
        &receiver.dtype,
        temporal.as_ref(),
        types.require("Integer")?,
        types.require("Number")?,
        types.require("Null")?,
    )?;
    let (domain, group) = group(receiver.source, &receiver.source_key, dimensions, types)?;
    let operation = Aggregate::from_method(method)?;
    let plan = |value| {
        Expr::Node(Box::new(Expression {
            meta: Metadata {
                metric_type: Some(kind),
                dimension_filter: group.filter.clone(),
                ..Default::default()
            },
            kind: ExpressionKind::Aggregate {
                name: operation,
                metric: if count_facts {
                    Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Literal { value: 1.into() },
                    }))
                } else {
                    value
                },
                dimensions: group.dimensions.clone(),
                metric_source: Some(group.input.clone()),
            },
        }))
    };
    Ok(Output {
        expression: plan(receiver.expression),
        group,
        domain,
        returns,
        nullable,
    })
}

pub(super) fn group(
    input: Source,
    source_key: &super::values::ResolvedSourceKey,
    keys: Vec<Key>,
    types: &crate::temporal::Types,
) -> Result<(super::Type, Group)> {
    let rollup = keys.iter().any(|key| key.rolled);
    let mut filter = None;
    let mut regular_axes = Vec::new();
    let mut roles = std::collections::BTreeMap::new();
    for key in &keys {
        crate::metrics::require_scalar(key.shape, "aggregation by")?;
        if key.source_key != *source_key {
            return Err("aggregation dimension must be derived from the metric source".into());
        }
        // Population and source predicates never narrow the key type.
        let dtype = key.dtype.without_null(types.require("Null")?)?;
        if rollup {
            let role = &key.role;
            if role == "level" {
                return Err("cube role level conflicts with the level metric".into());
            }
            let axis = super::CubeAxis {
                dtype: dtype,
                rolled: key.rolled,
            };
            if roles.insert(role.clone(), axis).is_some() {
                return Err(format!("duplicate cube role {role}").into());
            }
        } else {
            regular_axes.push(dtype);
        }
        if key.nullable {
            let predicate = Expr::Node(Box::new(Expression {
                meta: Metadata {
                    negated: Some(true),
                    ..Default::default()
                },
                kind: ExpressionKind::NullCheck {
                    value: key.expression.clone(),
                },
            }));
            filter = Some(match filter {
                None => predicate,
                Some(previous) => Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Boolean {
                        operator: Operator::And,
                        left: previous,
                        right: predicate,
                    },
                })),
            });
        }
    }
    let cube = rollup.then_some(super::CubeSchema { roles });
    let domain = match &cube {
        Some(schema) => super::Type::Cube(schema.clone()),
        None => domain(regular_axes, types)?,
    };
    let dimensions = keys.into_iter().map(|key| key.expression).collect();
    Ok((
        domain,
        Group {
            input,
            dimensions,
            filter,
            cube,
        },
    ))
}

pub(super) fn domain(
    axes: Vec<super::Type>,
    types: &crate::temporal::Types,
) -> Result<super::Type> {
    let mut axes = axes.into_iter();
    let Some(first) = axes.next() else {
        return Ok(types.require("Unit")?.clone());
    };
    Ok(axes.fold(first, |domain, axis| domain.product(&axis)))
}

/// A stable role order keeps both the group identity and its projections fixed.
pub(crate) fn arguments(value: Option<&Argument>) -> Result<Vec<(&str, usize)>> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let error = "aggregation by requires a table of named keys";
    let Argument::Table(entries) = value else {
        return Err(error.into());
    };
    entries
        .iter()
        .map(|(key, axis)| {
            let TableKey::Name(name) = key else {
                return Err(error.into());
            };
            if !crate::semantics::identifier(name) {
                return Err(error.into());
            }
            let (Argument::Input(input) | Argument::Dimension(input)) = axis else {
                return Err("a grouping key requires one scalar expression".into());
            };
            let input = *input;
            Ok((name.as_str(), input))
        })
        .collect()
}

fn result_type(
    method: Method,
    input: &super::Type,
    temporal: Option<&super::Type>,
    integer: &super::Type,
    number: &super::Type,
    null: &super::Type,
) -> Result<super::Type> {
    let input = input.without_null(null)?;
    if matches!(method, Method::Count | Method::Uniq) {
        return Ok(integer.clone());
    }
    if matches!(method, Method::Min | Method::Max)
        || method == Method::Sum && input.subtype(integer)?
    {
        return Ok(input);
    }
    temporal.unwrap_or(number).without_null(null)
}

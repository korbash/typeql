//! Aggregate semantics over owned typed operands.
use super::values::Source;
use super::{Expr, Operand};
use crate::formula::{Aggregate, ExpressionKind};
use crate::{
    formula::{Expression, Metadata},
    storage::cell_operation::Method,
};
type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) struct Key {
    pub expression: Expr,
    pub dtype: super::Type,
    pub shape: crate::model::MetricShape,
    pub nullable: bool,
    pub source_key: super::values::ResolvedSourceKey,
    /// The metric name of a key read as `x.name`, for diagnostics.
    pub name: Option<String>,
    /// Whether the key's metric is defined on the aggregated facts.
    pub applies: bool,
}
pub(crate) struct Group {
    pub input: Source,
    pub group_key: Option<Expr>,
    pub filter: Option<Expr>,
}
pub(crate) struct Output {
    pub expression: Expr,
    pub group: Group,
    pub domain: super::Type,
    pub returns: super::Type,
    pub nullable: bool,
}
/// `domain` is the object name of the aggregated dimension, for diagnostics.
pub(crate) fn apply(
    method: Method,
    receiver: Operand,
    domain: Option<&str>,
    key: Option<Key>,
    types: &crate::temporal::Types,
) -> Result<Output> {
    let name = method.name();
    let count_facts = method == Method::Count && receiver.shape == crate::model::MetricShape::Row;
    if !count_facts {
        crate::metrics::require_scalar(receiver.shape, name)?;
    }
    if matches!(method, Method::Min | Method::Max) {
        crate::metrics::require_ordered(&receiver.dtype, name, types)?;
    }
    let kind = receiver.dtype.storage_kind()?;
    let no_observations = !count_facts && receiver.dtype.subtype(types.require("Null")?)?;
    if matches!(method, Method::Sum | Method::Avg)
        && !no_observations
        && kind != crate::storage_kind::StorageKind::Number
    {
        let hint = if kind == crate::storage_kind::StorageKind::Boolean {
            "; to count true values use count over a filter: D:filter(predicate):count()"
        } else {
            ""
        };
        return Err(format!("{name} requires a numeric metric{hint}").into());
    }
    // A non-nullable metric says nothing about the number of source facts.
    // Both singleton sources have one row. A filter may lose that row, so
    // use source identity here, never just the static bound of the input.
    let singleton = receiver.source_key.is_unit()
        || (count_facts
            && receiver.dtype == *types.require("Null")?
            && receiver.source_key
                == super::source::ResolvedSource::nominal(receiver.dtype.clone()).comparison_key());
    let nullable = key.is_some() || !singleton || receiver.nullable;
    let temporal = if matches!(method, Method::Sum | Method::Avg) && !no_observations {
        crate::temporal::operation(method, &receiver.value_type, &receiver.dtype, types)?
    } else {
        None
    };
    let returns = if count_facts && !receiver.dtype.is_empty()? {
        // COUNT observes the literal 1 per fact, including the null fact.
        types.require("Integer")?.clone()
    } else {
        result_type(
            method,
            &receiver.dtype,
            temporal.as_ref(),
            types.require("Integer")?,
            types.require("Number")?,
            types.require("Null")?,
        )?
    };
    let (domain, group) = group(receiver.source, &receiver.source_key, domain, key, types)?;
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
                group_key: group.group_key.clone(),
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

/// Select the value on one observation. Count rows even when the value
/// itself is null. A group can always have fewer than n observations.
pub(crate) fn first(
    receiver: Operand,
    domain: Option<&str>,
    key: Option<Key>,
    order_by: Vec<Expr>,
    n: u64,
    types: &crate::temporal::Types,
) -> Result<Output> {
    let (domain, group) = group(receiver.source, &receiver.source_key, domain, key, types)?;
    let returns = receiver.value_type.union(types.require("Null")?)?;
    let expression = Expr::Node(Box::new(Expression {
        meta: Metadata {
            dimension_filter: group.filter.clone(),
            ..Default::default()
        },
        kind: ExpressionKind::First {
            metric: receiver.expression,
            order_by,
            n,
            group_key: group.group_key.clone(),
            metric_source: group.input.clone(),
        },
    }));
    Ok(Output { expression, group, domain, returns, nullable: true })
}

fn group(
    input: Source,
    source_key: &super::values::ResolvedSourceKey,
    domain: Option<&str>,
    key: Option<Key>,
    types: &crate::temporal::Types,
) -> Result<(super::Type, Group)> {
    let Some(key) = key else {
        return Ok((
            types.require("Unit")?.clone(),
            Group {
                input,
                group_key: None,
                filter: None,
            },
        ));
    };
    crate::metrics::require_scalar(key.shape, "aggregation by")?;
    if key.source_key != *source_key {
        // Suggest a read on the aggregated dimension only when the key's own
        // metric is defined on its facts; a same-named metric may not exist.
        let hint = match (&key.name, domain) {
            (Some(name), Some(domain)) if key.applies => {
                format!("; for an aggregate over {domain} use {domain}.{name}")
            }
            _ => "; derive the key from the aggregated dimension".into(),
        };
        return Err(format!("aggregation key must be derived from the metric source{hint}").into());
    }
    let domain = key.dtype.without_null(types.require("Null")?)?;
    let filter = key.nullable.then(|| {
        Expr::Node(Box::new(Expression {
            meta: Metadata {
                negated: true,
                ..Default::default()
            },
            kind: ExpressionKind::NullCheck {
                value: key.expression.clone(),
            },
        }))
    });
    Ok((
        domain,
        Group {
            input,
            group_key: Some(key.expression),
            filter,
        },
    ))
}

fn result_type(
    method: Method,
    input: &super::Type,
    temporal: Option<&super::Type>,
    integer: &super::Type,
    number: &super::Type,
    null: &super::Type,
) -> Result<super::Type> {
    if input.subtype(null)? {
        return Ok(null.clone());
    }
    let input = input.without_null(null)?;
    if matches!(method, Method::Count | Method::Uniq) {
        return Ok(integer.clone());
    }
    if matches!(method, Method::Min | Method::Max) {
        return Ok(input);
    }
    if method == Method::Sum && input.subtype(integer)? {
        return Ok(integer.clone());
    }
    temporal.unwrap_or(number).without_null(null)
}

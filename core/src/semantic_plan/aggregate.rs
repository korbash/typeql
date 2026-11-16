//! Aggregate semantics over owned typed operands. Both declaration construction
//! and immutable input substitution use this body; adapters only project sources.
use super::{Expr, Operand, SourceKey};
use crate::formula::{Expression, Metadata, Operator};
use crate::temporal::Builtins;
type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) fn is_method(name: &str) -> bool {
    matches!(name, "sum" | "avg" | "min" | "max" | "count" | "uniq")
}
pub(crate) struct Key<I, P, S, K> {
    pub expression: Expr<I, P, S>,
    pub dtype: String,
    pub shape: crate::model::MetricShape,
    pub nullable: bool,
    pub source_key: K,
}
pub(crate) struct Group<I, P, S> {
    pub input: S,
    pub dimensions: Vec<Expr<I, P, S>>,
    pub filter: Option<Expr<I, P, S>>,
}
pub(crate) struct Output<I, P, S> {
    pub expression: Expr<I, P, S>,
    pub formula: Expr<I, P, S>,
    pub group: Group<I, P, S>,
    pub domain: String,
    pub returns: String,
    pub nullable: bool,
}
pub(crate) fn apply<I: Clone, P: Clone, S: Clone, K: SourceKey>(
    sets: &mut crate::sets::Engine,
    name: &str,
    receiver: Operand<I, S, K>,
    dimensions: Vec<Key<I, P, S, K>>,
    types: &impl Builtins,
) -> Result<Output<I, P, S>> {
    if !is_method(name) {
        return Err(format!("unknown aggregate {name}").into());
    }
    let count_facts = name == "count" && receiver.shape == crate::model::MetricShape::Row;
    if !count_facts {
        crate::metrics::require_scalar(receiver.shape, name)?;
    }
    let kind = crate::semantics::storage_kind(sets, &receiver.dtype)?;
    if matches!(name, "sum" | "avg") && kind != "number" && !(name == "sum" && kind == "boolean") {
        return Err(format!("{name} requires a numeric metric").into());
    }
    let nullable = !matches!(name, "count" | "uniq") && receiver.nullable;
    let temporal = if matches!(name, "sum" | "avg") {
        crate::temporal::operation(sets, name, &receiver.temporal_type, &receiver.dtype, types)?
    } else {
        None
    };
    let returns = result_type(
        sets,
        name,
        &receiver.dtype,
        temporal.as_deref(),
        types.get("Integer")?,
        types.get("Number")?,
        types.get("Null")?,
    )?;
    let mut domain: Option<String> = None;
    let mut filter = None;
    for key in &dimensions {
        crate::metrics::require_scalar(key.shape, "aggregation by")?;
        if key.source_key != receiver.source_key {
            return Err("aggregation dimension must be derived from the metric source".into());
        }
        // The key carrier determines the group dimension; population and source
        // predicates never narrow it. Null keys are removed before aggregation.
        let dtype = crate::set_ops::nonnull(sets, &key.dtype, types.get("Null")?)?;
        domain = Some(match domain {
            None => dtype,
            Some(previous) => crate::set_ops::product(sets, &previous, &dtype)?,
        });
        if key.nullable {
            let predicate = Expr::Node(Box::new(Expression::NullCheck {
                meta: Metadata {
                    negated: Some(true),
                    ..Default::default()
                },
                value: key.expression.clone(),
            }));
            filter = Some(match filter {
                None => predicate,
                Some(previous) => Expr::Node(Box::new(Expression::Boolean {
                    meta: Metadata::default(),
                    operator: Operator::And,
                    left: previous,
                    right: predicate,
                })),
            });
        }
    }
    let dimensions = dimensions
        .into_iter()
        .map(|key| key.expression)
        .collect::<Vec<_>>();
    let plan = |value| {
        Expr::Node(Box::new(Expression::Aggregate {
            meta: Metadata {
                metric_type: Some(kind.clone()),
                dimension_filter: filter.clone(),
                ..Default::default()
            },
            name: name.into(),
            metric: if count_facts {
                Expr::Node(Box::new(Expression::Literal {
                    meta: Metadata::default(),
                    value: serde_json::json!(1),
                }))
            } else {
                Expr::Input(value)
            },
            dimensions: dimensions.clone(),
            metric_source: Some(receiver.source.clone()),
        }))
    };
    Ok(Output {
        expression: plan(receiver.expression),
        formula: plan(receiver.formula),
        group: Group {
            input: receiver.source,
            dimensions,
            filter,
        },
        domain: match domain {
            Some(domain) => domain,
            None => types.get("Unit")?.into(),
        },
        returns,
        nullable,
    })
}

/// The by syntax has one deterministic decoding rule for original and saved
/// calls. Tables are arrays; metric and pair references remain direct inputs.
pub(crate) fn arguments(value: Option<&serde_json::Value>, out: &mut Vec<usize>) -> Result<()> {
    let Some(value) = value else { return Ok(()) };
    if value.is_null() || value["kind"] == "nil" {
        return Ok(());
    }
    if let Some(index) = value["input"].as_u64() {
        out.push(index as usize);
        return Ok(());
    }
    if value["kind"] == "table" {
        let entries = value["entries"]
            .as_object()
            .ok_or("invalid aggregation dimensions")?;
        for index in 1..=entries.len() {
            arguments(
                Some(
                    entries
                        .get(&format!("n:{index}"))
                        .ok_or("aggregation dimensions must be an array")?,
                ),
                out,
            )?;
        }
        return Ok(());
    }
    Err("aggregation dimension must be a metric, pair, or array".into())
}

/// Family return typing also serves the remaining public type-query adapter.
/// Validation and grain stay in apply; this never consults a native result.
pub(crate) fn result_type(
    sets: &mut crate::sets::Engine,
    name: &str,
    input: &str,
    temporal: Option<&str>,
    integer: &str,
    number: &str,
    null: &str,
) -> Result<String> {
    let input = crate::set_ops::nonnull(sets, input, null)?;
    if matches!(name, "count" | "uniq") {
        return Ok(integer.into());
    }
    if matches!(name, "min" | "max") || name == "sum" && sets.subtype(&input, integer)? {
        return Ok(input);
    }
    crate::set_ops::nonnull(sets, temporal.unwrap_or(number), null)
}

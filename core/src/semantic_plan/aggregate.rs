//! Aggregate semantics over owned typed operands.
use super::{Expr, Operand, SourceKey};
use crate::formula::{Expression, Metadata, Operator};
use crate::temporal::Builtins;
type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) fn is_method(name: &str) -> bool {
    matches!(name, "sum" | "avg" | "min" | "max" | "count" | "uniq")
}
pub(super) fn axis_column(index: usize) -> String {
    format!("__typeql_axis_{}", index + 1)
}
pub(super) fn grouping_column(index: usize) -> String {
    format!("__typeql_grouping_{}", index + 1)
}
pub(super) const LEVEL_VALUE: &str = "__typeql_level_value";
pub(crate) struct Key<I, P, S, K> {
    pub expression: Expr<I, P, S>,
    pub dtype: String,
    pub shape: crate::model::MetricShape,
    pub nullable: bool,
    pub source_key: K,
    pub role: Option<String>,
    pub rolled: bool,
}
pub(crate) struct Group<I, P, S> {
    pub input: S,
    pub dimensions: Vec<Expr<I, P, S>>,
    pub filter: Option<Expr<I, P, S>>,
    pub cube: Option<super::CubeSchema>,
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
    // A non-nullable metric says nothing about the number of source facts.
    // An ungrouped, unfiltered Unit source is known to contain its one fact.
    let nullable = !dimensions.is_empty() || !receiver.source_key.is_unit() || receiver.nullable;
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
    let (domain, group) = group(sets, receiver.source, &receiver.source_key, dimensions, types)?;
    let plan = |value| {
        Expr::Node(Box::new(Expression::Aggregate {
            meta: Metadata {
                metric_type: Some(kind.clone()),
                dimension_filter: group.filter.clone(),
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
            dimensions: group.dimensions.clone(),
            metric_source: Some(group.input.clone()),
        }))
    };
    Ok(Output {
        expression: plan(receiver.expression),
        formula: plan(receiver.formula),
        group,
        domain,
        returns,
        nullable,
    })
}

pub(super) fn group<I: Clone, P: Clone, S: Clone, K: SourceKey>(
    sets: &mut crate::sets::Engine,
    input: S,
    source_key: &K,
    mut keys: Vec<Key<I, P, S, K>>,
    types: &impl Builtins,
) -> Result<(String, Group<I, P, S>)> {
    let named = keys.iter().any(|key| key.role.is_some());
    let rollup = keys.iter().any(|key| key.rolled);
    if named && !rollup {
        return Err("cube requires at least one rollable role".into());
    }
    if named && keys.iter().any(|key| key.role.is_none()) || !named && rollup {
        return Err("cube axes require distinct names".into());
    }
    if named {
        keys.sort_by(|a, b| a.role.cmp(&b.role));
    }
    let mut filter = None;
    let mut regular_axes = Vec::new();
    let mut roles = std::collections::BTreeMap::new();
    for key in &keys {
        crate::metrics::require_scalar(key.shape, "aggregation by")?;
        if key.source_key != *source_key {
            return Err("aggregation dimension must be derived from the metric source".into());
        }
        // Population and source predicates never narrow the key type.
        let dtype = crate::set_ops::nonnull(sets, &key.dtype, types.get("Null")?)?;
        if let Some(role) = &key.role {
            if role == "level" {
                return Err("cube role level conflicts with the level metric".into());
            }
            let axis = super::CubeAxis { dtype: super::Type::capture(sets, &dtype)?, rolled: key.rolled };
            if roles.insert(role.clone(), axis).is_some() {
                return Err(format!("duplicate cube role {role}").into());
            }
        } else {
            regular_axes.push(dtype);
        }
        if key.nullable {
            let predicate = Expr::Node(Box::new(Expression::NullCheck {
                meta: Metadata { negated: Some(true), ..Default::default() },
                value: key.expression.clone(),
            }));
            filter = Some(match filter {
                None => predicate,
                Some(previous) => Expr::Node(Box::new(Expression::Boolean {
                    meta: Metadata::default(), operator: Operator::And, left: previous, right: predicate,
                })),
            });
        }
    }
    let cube = named.then_some(super::CubeSchema { roles });
    let domain = match &cube {
        Some(schema) => super::Type::Cube(schema.clone()).restore(sets)?,
        None => domain(sets, regular_axes, types)?,
    };
    let dimensions = keys.into_iter().map(|key| key.expression).collect();
    Ok((domain, Group { input, dimensions, filter, cube }))
}

pub(super) fn domain(
    sets: &mut crate::sets::Engine,
    axes: Vec<String>,
    types: &impl Builtins,
) -> Result<String> {
    let mut axes = axes.into_iter();
    let Some(first) = axes.next() else { return Ok(types.get("Unit")?.into()); };
    axes.try_fold(first, |domain, axis| crate::set_ops::product(sets, &domain, &axis))
}

/// The by syntax has one deterministic decoding rule for original and saved
/// calls. Named tables retain semantic roles, arrays retain positional keys.
pub(crate) fn arguments(value: Option<&serde_json::Value>, out: &mut Vec<(Option<String>, usize)>) -> Result<()> {
    let Some(value) = value else { return Ok(()) };
    if value.is_null() || value["kind"] == "nil" {
        return Ok(());
    }
    if let Some(index) = value["input"].as_u64() {
        out.push((None, index as usize));
        return Ok(());
    }
    if value["kind"] == "table" {
        let entries = value["entries"]
            .as_object()
            .ok_or("invalid aggregation dimensions")?;
        if entries.keys().any(|role| role.starts_with("s:")) {
            for (role, axis) in entries {
                let role = role.strip_prefix("s:").filter(|role| !role.is_empty() && !role.contains('\0'))
                    .ok_or("cube axes require nonempty role names")?;
                let input = axis["input"].as_u64().ok_or("a cube role requires one key metric")?;
                out.push((Some(role.into()), input as usize));
            }
            return Ok(());
        }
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

fn result_type(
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

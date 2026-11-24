//! Window formulas retain the receiver population and reference their explicit keys.
use super::*;
use crate::formula::{ExpressionKind, Window};
use crate::{formula::Metadata, metrics::require_scalar};
use cell_operation::{Argument as Syntax, TableKey};

impl Evaluator {
    pub(super) fn window(
        &mut self,
        formula: &CellFormula,
        method: Method,
        arguments: &[Syntax],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let name = method.name();
        let inputs = self.check_inputs(formula, fetch)?;
        let receiver = inputs.first().ok_or("window requires a metric")?;
        let (plan, dtype) = metric(receiver)?;
        require_scalar(plan.shape, name)?;
        let options = match arguments {
            [] => &Syntax::NULL,
            [options] if options.table().is_some() || options.is_null() => options,
            _ => return Err(format!("{name} expects an options table").into()),
        };
        options.validate_option_names(&["partition_by", "order_by", "offset"], name)?;
        let partition = window_keys(options, "partition_by")?;
        let ordering = window_keys(options, "order_by")?;
        if ordering.is_empty() {
            return Err(format!("{name} requires order_by").into());
        }
        let nullable = method == Method::Lag;
        let offset = options.option("offset").filter(|offset| !offset.is_null());
        let arguments = if nullable {
            let offset = offset.map_or(Ok(1), |offset| {
                offset
                    .value()
                    .and_then(cell_operation::Datum::positive_integer)
                    .ok_or("lag offset must be a positive integer")
            })?;
            vec![Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Literal {
                    value: offset.into(),
                },
            }))]
        } else {
            if offset.is_some() {
                return Err("row_number does not accept offset".into());
            }
            Vec::new()
        };

        let population = window_source(receiver, plan, fetch)?;
        let receiver_key = population.comparison_key()?;
        // A fact with a null partition key gets null (semantics §3.4).
        let mut null_partition = false;
        let mut keys = |clause, indexes: Vec<usize>| -> Result<Vec<Expr>> {
            indexes
                .into_iter()
                .map(|index| {
                    let input = inputs.get(index).ok_or("window lost a key input")?;
                    let (key_plan, key_type) = metric(input)?;
                    require_scalar(key_plan.shape, clause)?;
                    null_partition |= clause == "partition_by" && key_plan.properties.nullable;
                    if clause == "order_by" {
                        crate::metrics::require_ordered(&key_type.result, clause, &self.builtins)?;
                    }
                    let source_key = window_source(input, key_plan, fetch)?.comparison_key()?;
                    let expression = Expr::Input(input.cell.clone());
                    if source_key != receiver_key
                        && !super::super::domains::is_group_key(&population, &expression, fetch)?
                    {
                        return Err(format!("{name} {clause} must have the metric source").into());
                    }
                    Ok(expression)
                })
                .collect()
        };
        let partition_by = keys("partition_by", partition)?;
        let order_by = keys("order_by", ordering)?;
        let source = Source::Input(receiver.cell.clone());
        let receiver_value = if nullable {
            Expr::Input(receiver.cell.clone())
        } else {
            // ROW_NUMBER only uses the population and its ordering keys.
            Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Literal { value: 1.into() },
            }))
        };
        let expression = Expr::Node(Box::new(Expression {
            meta: Metadata {
                source_type: Some(source.clone()),
                ..Default::default()
            },
            kind: ExpressionKind::Window {
                name: Window::from_method(method)?,
                metric: receiver_value,
                arguments,
                partition_by,
                order_by,
            },
        }));
        let result = if nullable {
            dtype.result.union(self.builtins.require("Null")?)?
        } else {
            self.builtins.require("Integer")?.clone()
        };
        let result = if null_partition {
            result.union(self.builtins.require("Null")?)?
        } else {
            result
        };
        let properties = crate::metric_properties::Properties {
            nullable: nullable || null_partition,
        };
        Completed::new(
            Value::Metric(MetricPlan {
                shape: plan.shape,
                source,
                expression: expression,

                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: dtype.domain.clone(),
                result,
            }),
        )
    }
}

fn window_source(
    input: &Input,
    plan: &MetricPlan,
    fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<Source> {
    super::super::values::resolve_source(&plan.source, &input.formula, &mut *fetch)
}

fn window_keys(options: &Syntax, option: &str) -> Result<Vec<usize>> {
    let Some(syntax) = options.option(option).filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let index = |value: &Syntax| {
        value
            .input()
            .ok_or_else(|| "ordering requires a metric".into())
    };
    if let Some(entries) = syntax.table() {
        if entries.keys().any(|key| !matches!(key, TableKey::Index(_))) {
            return Err(
                format!("{option} expects a metric or a list of metrics, not named keys").into(),
            );
        }
        return entries.values().map(index).collect();
    }
    Ok(vec![index(syntax)?])
}

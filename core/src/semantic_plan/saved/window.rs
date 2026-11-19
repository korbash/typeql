//! Window formulas retain the receiver population and reference their explicit keys.
use super::*;
use crate::{formula::Metadata, metric_create, metrics::require_scalar, temporal::Builtins};
use serde_json::Value as Syntax;

impl Evaluator {
    pub(super) fn window(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let name = formula.literals["method"]
            .as_str()
            .ok_or("missing window method")?;
        let inputs = self.check_inputs(formula, fetch)?;
        let receiver = inputs.first().ok_or("window requires a metric")?;
        let (plan, dtype) = metric(receiver)?;
        require_scalar(plan.shape, name)?;
        let arguments = formula.literals["arguments"]
            .as_array()
            .ok_or("missing window arguments")?;
        let options = match arguments.as_slice() {
            [] => &Syntax::Null,
            [options] if matches!(options["kind"].as_str(), Some("table" | "nil")) => {
                &options["entries"]
            }
            _ => return Err(format!("{name} expects an options table").into()),
        };
        let partition = window_keys(&options["s:partition_by"])?;
        let ordering = window_keys(&options["s:order_by"])?;
        if ordering.is_empty() {
            return Err(format!("{name} requires order_by").into());
        }
        let nullable = name == "lag";
        let offset = &options["s:offset"];
        let arguments = if nullable {
            let offset = if offset.is_null() || offset["kind"] == "nil" {
                1
            } else {
                let invalid = "lag offset must be a positive integer";
                let value = &offset["value"];
                value
                    .as_u64()
                    .or_else(|| {
                        value
                            .as_f64()
                            .filter(|value| {
                                *value >= 1. && *value < u64::MAX as f64 && value.fract() == 0.
                            })
                            .map(|value| value as u64)
                    })
                    .filter(|value| *value > 0)
                    .ok_or(invalid)?
            };
            vec![Expr::Node(Box::new(Expression::Literal {
                meta: Metadata::default(),
                value: offset.into(),
            }))]
        } else {
            if !offset.is_null() && offset["kind"] != "nil" {
                return Err("row_number does not accept offset".into());
            }
            Vec::new()
        };

        let population = window_source(receiver, plan, fetch)?;
        let receiver_key = population.comparison_key()?;
        let mut keys = |clause, indexes: Vec<usize>| -> Result<Vec<ExpressionPlan>> {
            indexes
                .into_iter()
                .map(|index| {
                    let input = inputs.get(index).ok_or("window lost a key input")?;
                    let (key_plan, _) = metric(input)?;
                    require_scalar(key_plan.shape, clause)?;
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
            Expr::Node(Box::new(Expression::Literal {
                meta: Metadata::default(),
                value: 1.into(),
            }))
        };
        let expression = Expr::Node(Box::new(Expression::Window {
            meta: Metadata {
                source_type: Some(source.clone()),
                ..Default::default()
            },
            name: name.into(),
            metric: receiver_value,
            arguments,
            partition_by,
            order_by,
        }));
        let result = if nullable {
            dtype.result.union(self.owned_builtins.require("Null")?)?
        } else {
            self.owned_builtins.require("Integer")?.clone()
        };
        let parents = inputs
            .iter()
            .filter_map(|input| metric(input).ok())
            .map(|(plan, _)| metric_create::ParentProperties {
                shape: plan.shape,
                nullable: plan.properties.nullable,
                unused: plan.properties.unused,
                unused_origins: plan.properties.unused_origins.clone(),
            })
            .collect::<Vec<_>>();
        let properties = metric_create::infer_properties(
            metric_create::PropertyDeclaration {
                shape: plan.shape,
                nullable: Some(nullable),
                explicit_returns: false,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        Completed::new(
            Value::Metric(MetricPlan {
                shape: plan.shape,
                source,
                expression: expression.clone(),
                formula: expression,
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
    super::super::values::resolve_source(&plan.source, &input.formula, |id| {
        let (formula, value) = fetch(id)?;
        value.validate_inputs(&formula)?;
        Ok((formula, value.value))
    })
}

fn window_keys(syntax: &Syntax) -> Result<Vec<usize>> {
    if syntax.is_null() || syntax["kind"] == "nil" {
        return Ok(Vec::new());
    }
    let index = |value: &Syntax| {
        value["input"]
            .as_u64()
            .map(|index| index as usize)
            .ok_or_else(|| "ordering requires a metric".into())
    };
    if let Some(entries) = syntax["entries"].as_object() {
        let mut entries = entries.iter().collect::<Vec<_>>();
        let position = |key: &str| {
            key.strip_prefix("n:")
                .and_then(|key| key.parse::<u64>().ok())
        };
        if entries.iter().all(|(key, _)| position(key).is_some()) {
            entries.sort_by_key(|(key, _)| position(key));
        }
        return entries.into_iter().map(|(_, value)| index(value)).collect();
    }
    Ok(vec![index(syntax)?])
}

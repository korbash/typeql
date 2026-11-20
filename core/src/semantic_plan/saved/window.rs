//! Window formulas retain the receiver population and reference their explicit keys.
use super::*;
use crate::{formula::Metadata, metric_properties, metrics::require_scalar, temporal::Builtins};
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
        let partition = window_keys(options.option("partition_by"))?;
        let ordering = window_keys(options.option("order_by"))?;
        if ordering.is_empty() {
            return Err(format!("{name} requires order_by").into());
        }
        let nullable = method == Method::Lag;
        let offset = options.option("offset").filter(|offset| !offset.is_null());
        let arguments = if nullable {
            let offset = offset.map_or(Ok(1), |offset| {
                offset.value().and_then(cell_operation::Datum::positive_integer).ok_or("lag offset must be a positive integer")
            })?;
            vec![Expr::Node(Box::new(Expression::Literal {
                meta: Metadata::default(),
                value: offset.into(),
            }))]
        } else {
            if offset.is_some() {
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
            .map(|(plan, _)| metric_properties::ParentProperties {
                shape: plan.shape,
                nullable: plan.properties.nullable,
                unused: plan.properties.unused,
                unused_origins: plan.properties.unused_origins.clone(),
            })
            .collect::<Vec<_>>();
        let properties = metric_properties::infer_properties(
            metric_properties::PropertyDeclaration {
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

fn window_keys(syntax: Option<&Syntax>) -> Result<Vec<usize>> {
    let Some(syntax) = syntax.filter(|value| !value.is_null()) else { return Ok(Vec::new()); };
    let index = |value: &Syntax| value.input().ok_or_else(|| "ordering requires a metric".into());
    if let Some(entries) = syntax.table() {
        let mut ordered = entries.iter().collect::<Vec<_>>();
        if ordered.iter().any(|(key, _)| !matches!(key, TableKey::Index(_))) {
            ordered.sort_by_cached_key(|(key, _)| match key {
                TableKey::Index(index) => format!("n:{index}"),
                TableKey::Name(name) => format!("s:{name}"),
                TableKey::Other(key) => key.clone(),
            });
        }
        return ordered.into_iter().map(|(_, value)| index(value)).collect();
    }
    Ok(vec![index(syntax)?])
}

//! Rank a metric's categories by summed scores and label its original facts.
use super::*;
use crate::{
    formula::Metadata,
    metric_properties,
    metrics::{require_kind, require_scalar},
    semantic_plan::SourceKey,
    temporal::Builtins,
};
use cell_operation::Argument as Syntax;

impl Evaluator {
    pub(super) fn top(
        &mut self,
        formula: &CellFormula,
        arguments: &[Syntax],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {

        let [options] = arguments else {
            return Err("top expects an options table".into());
        };
        if options.table().is_none() { return Err("top expects an options table".into()); }
        let by = options.option("by").ok_or("top requires by")?;
        let limit = options.option("limit").map_or(Ok(10), |value| {
            value.value().and_then(cell_operation::Datum::positive_integer).ok_or("top limit must be a positive integer")
        })?;
        let inputs = self.check_inputs(formula, fetch)?;
        let receiver = inputs.first().ok_or("top requires a metric")?;
        let (plan, dtype) = metric(receiver).map_err(|_| "top expects a scalar metric")?;
        require_scalar(plan.shape, "top")?;
        let source_key = self.basic_input(receiver, fetch)?.value.source_key;
        let mut operand = |syntax: &Syntax, name| {
            let input = if let Some(index) = syntax.input() {
                let input = inputs.get(index).ok_or("top lost an input")?;
                let mut value = self.basic_input(input, fetch)?.value;
                value.parameter = super::super::values::is_parameter(&input.cell, &mut *fetch)?;
                value
            } else {
                self.basic_literal(syntax, None)?.value
            };
            require_scalar(input.shape, name)?;
            if input.source_key != source_key && !input.source_key.is_unit() && !input.parameter {
                return Err(format!("{name} must have the metric source").into());
            }
            Ok::<_, crate::CoreError>(input)
        };
        let by = operand(by, "top by")?;
        require_kind(
            &by.dtype.storage_kind()?,
            &["number"],
            by.dtype.tag(),
            "top by",
        )?;
        let other_syntax = options.option("other").unwrap_or(&Syntax::NULL);
        let other = operand(other_syntax, "top other")?;
        let null = self.owned_builtins.require("Null")?;
        let category = dtype.result.without_null(null)?;
        // Both primitive literals and explicit references must belong to the
        // existing category type. A storage carrier does not confer membership.
        let other_type = &other.temporal_type;
        let other_value = other_type.without_null(null)?;
        if !other_value.subtype(&category)? {
            return Err("top other must belong to the receiver category type".into());
        }
        let result = if other.nullable {
            category.union(null)?
        } else {
            category
        };
        let source = Source::Input(receiver.cell.clone());
        let expression = Expr::Node(Box::new(Expression::Top {
            meta: Metadata::default(),
            value: Expr::Input(receiver.cell.clone()),
            by: expression(Expr::Input(by.expression))?,
            other: expression(Expr::Input(other.expression))?,
            limit,
            input_source: Some(source.clone()),
        }));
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
                nullable: Some(other.nullable),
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

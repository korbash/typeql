//! Rank a metric's categories by summed scores and label its original facts.
use super::*;
use crate::{
    formula::Metadata,
    metric_properties,
    metrics::{require_kind, require_scalar},
    semantic_plan::SourceKey,
    temporal::Builtins,
};
use serde_json::Value as Syntax;

impl Evaluator {
    pub(super) fn top(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let arguments = formula.literals["arguments"]
            .as_array()
            .ok_or("missing top arguments")?;
        let [options] = arguments.as_slice() else {
            return Err("top expects an options table".into());
        };
        let options = options["entries"]
            .as_object()
            .ok_or("top expects an options table")?;
        let by = options.get("s:by").ok_or("top requires by")?;
        let limit = options.get("s:limit").map_or(Ok(10), |value| {
            positive_integer(&value["value"]).ok_or("top limit must be a positive integer")
        })?;
        let inputs = self.check_inputs(formula, fetch)?;
        let receiver = inputs.first().ok_or("top requires a metric")?;
        let (plan, dtype) = metric(receiver).map_err(|_| "top expects a scalar metric")?;
        require_scalar(plan.shape, "top")?;
        let source_key = self.basic_input(receiver, fetch)?.value.source_key;
        let mut operand = |syntax: &Syntax, name| {
            let input = if let Some(index) = syntax["input"].as_u64() {
                let input = inputs.get(index as usize).ok_or("top lost an input")?;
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
        let null_default = serde_json::json!({"kind":"nil","value":null});
        let other_syntax = options.get("s:other").unwrap_or(&null_default);
        let other = operand(other_syntax, "top other")?;
        let null = self.owned_builtins.require("Null")?;
        let category = dtype.result.without_null(null)?;
        // Both primitive literals and explicit references must belong to the
        // existing category type. A storage carrier does not confer membership.
        let other_type = if other_syntax.get("dtype").is_some() {
            &other.dtype
        } else {
            &other.temporal_type
        };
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

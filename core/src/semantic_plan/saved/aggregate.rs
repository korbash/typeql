//! Decode immutable call inputs; all aggregate typing and grouping is in the kernel.
use super::*;
use crate::semantic_plan::aggregate as kernel;
use crate::temporal::Builtins;
impl Evaluator {
    pub(super) fn aggregate(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            if let CellInput::Cell(cell) = input {
                let (formula, value) = fetch(cell)?;
                value.validate_inputs(&formula)?;
                if let Value::Error(cause) = &value.value {
                    return Err(cause.clone().into());
                }
                inputs.push(Input {
                    cell: cell.clone(),
                    formula,
                    value,
                });
            }
        }
        let first = inputs
            .first()
            .ok_or("aggregate requires a metric or dimension")?;
        let receiver = self.aggregate_input(first, fetch)?;
        let arguments = formula.literals["arguments"]
            .as_array()
            .ok_or("missing aggregate arguments")?;
        if arguments.len() > 1 {
            return Err("aggregation expects one options table".into());
        }
        let options = arguments.first();
        if options.is_some_and(|v| v["kind"] != "table" && v["kind"] != "nil") {
            return Err("aggregation expects an options table".into());
        }
        let mut indexes = Vec::new();
        kernel::arguments(options.map(|v| &v["entries"]["s:by"]), &mut indexes)?;
        let mut keys = Vec::new();
        for index in indexes {
            let input = inputs.get(index).ok_or("aggregation lost a key input")?;
            let mut key = self.aggregate_input(input, fetch)?;
            if matches!(input.value.r#type, StaticType::Set(_)) {
                key.shape = crate::model::MetricShape::Scalar;
            }
            if key.shape == crate::model::MetricShape::Pair {
                let (_, dtype) = metric(input)?;
                let values = super::super::values::pair_components(&input.cell, &mut *fetch)?;
                let result = dtype.result.restore(&mut self.sets)?;
                let types =
                    super::super::product::component_types(&self.sets, &result, values.len())?;
                for (index, dtype) in types.into_iter().enumerate() {
                    let nullable = !self.sets.disjoint(&dtype, self.types.get("Null")?)?;
                    keys.push(kernel::Key {
                        expression: Expr::PairElement {
                            input: Argument::Cell(input.cell.clone()),
                            index,
                        },
                        dtype,
                        shape: crate::model::MetricShape::Scalar,
                        nullable,
                        source_key: self.aggregate_input(input, fetch)?.source_key,
                    });
                }
            } else {
                keys.push(kernel::Key {
                    expression: Expr::Input(Argument::Cell(input.cell.clone())),
                    dtype: key.inference_type,
                    shape: key.shape,
                    nullable: key.nullable,
                    source_key: key.source_key,
                });
            }
        }
        let output = kernel::apply::<_, Source, _, _>(
            &mut self.sets,
            formula.literals["method"]
                .as_str()
                .ok_or("missing aggregate")?,
            receiver,
            keys,
            &self.types,
        )?;
        let source = match output.group.filter {
            Some(predicate) => Source::Filter {
                input: Box::new(output.group.input),
                predicate: expression(predicate)?,
            },
            None => output.group.input,
        };
        let source = Source::Group {
            input: Box::new(source),
            dimensions: output
                .group
                .dimensions
                .into_iter()
                .map(expression)
                .collect::<Result<_>>()?,
        };
        let scalar = crate::semantics::scalar_type(
            &mut self.sets,
            &output.returns,
            self.types.get("Null")?,
            output.nullable,
        )?;
        let parents = inputs
            .iter()
            .filter_map(|input| {
                metric(input)
                    .ok()
                    .map(|(plan, _)| crate::metric_create::ParentProperties {
                        shape: plan.shape,
                        nullable: plan.properties.nullable,
                        unused: plan.properties.unused,
                        unused_origins: plan.properties.unused_origins.clone(),
                    })
            })
            .collect::<Vec<_>>();
        let properties = crate::metric_create::infer_properties(
            crate::metric_create::PropertyDeclaration {
                shape: crate::model::MetricShape::Scalar,
                nullable: Some(scalar.nullable),
                explicit_returns: false,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                expression: expression(output.expression)?,
                formula: expression(output.formula)?,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: Type::capture(&self.sets, &output.domain)?,
                result: Type::capture(&self.sets, &scalar.returns)?,
            }),
        )
    }
    pub(super) fn aggregate_input(
        &mut self,
        input: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Operand<Argument, Source, super::super::values::ResolvedSourceKey>> {
        Ok(match (&input.value.value, &input.value.r#type) {
            (Value::Metric(_), StaticType::Metric(_)) => self.basic_input(input, fetch)?.value,
            (
                Value::Set {
                    source: Some(source),
                    ..
                },
                StaticType::Set(dtype),
            ) => {
                let dtype = dtype.restore(&mut self.sets)?;
                let resolved =
                    super::super::values::resolve_source(source, &input.formula, |id| {
                        let (formula, value) = fetch(id)?;
                        value.validate_inputs(&formula)?;
                        Ok((formula, value.value))
                    })?;
                Operand {
                    expression: Argument::Cell(input.cell.clone()),
                    formula: Argument::Cell(input.cell.clone()),
                    dtype: dtype.clone(),
                    temporal_type: dtype.clone(),
                    inference_type: dtype,
                    shape: crate::model::MetricShape::Row,
                    nullable: false,
                    source: Source::Input(input.cell.clone()),
                    source_key: resolved.comparison_key()?,
                    parameter: false,
                    literal: false,
                    literal_integral: None,
                }
            }
            _ => return Err("aggregate requires a metric or dimension".into()),
        })
    }
}

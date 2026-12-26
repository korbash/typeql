//! Decode immutable call inputs; all aggregate typing and grouping is in the kernel.
use super::*;
use crate::semantic_plan::aggregate as kernel;
impl Evaluator {
    pub(super) fn aggregate(
        &mut self,
        formula: &CellFormula,
        method: Method,
        arguments: &[cell_operation::Argument],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs
            .first()
            .ok_or("aggregate requires a metric or dimension")?;
        // An aggregate over the empty dimension observes nothing: null (§6).
        if let (Value::Set { source: None, .. }, StaticType::Set(dtype)) =
            (&first.value.value, &first.value.r#type)
        {
            if method != Method::First && inputs.len() == 1 && dtype.is_empty()? {
                return Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source: Source::Unit,
                        expression: Expr::Node(Box::new(Expression {
                            meta: Default::default(),
                            kind: crate::formula::ExpressionKind::Null {},
                        })),
                        properties: crate::metric_properties::Properties { nullable: true },
                        unique: false,
                    }),
                    StaticType::Metric(MetricType {
                        domain: self.builtins.require("Unit")?.clone(),
                        result: self.builtins.require("Null")?.clone(),
                    }),
                );
            }
        }
        let receiver = self.aggregate_input(first, fetch)?;

        if arguments.len() > 1 {
            return Err("aggregation expects one options table".into());
        }
        let options = arguments.first();
        if options.is_some_and(|v| v.table().is_none() && !v.is_null()) {
            return Err("aggregation expects an options table".into());
        }
        if let Some(options) = options {
            let names: &[&str] = if method == Method::First {
                &["by", "order_by", "n"]
            } else {
                &["by"]
            };
            options.validate_option_names(names, method.name())?;
        }
        let aggregated = match &first.value.r#type {
            StaticType::Set(dtype) => Some(dtype.clone()),
            StaticType::Metric(dtype) => Some(dtype.domain.clone()),
            _ => None,
        };
        let mut key = self.key_argument(
            &inputs,
            options.and_then(|value| value.option("by")),
            aggregated.as_ref(),
            fetch,
        )?;
        // Defined(f) restricts observations of its input population. A key
        // on that same input is also evaluated on each retained fact.
        if matches!(method, Method::Count | Method::First) {
            if let (
                Some(key),
                Value::Set {
                    plan: super::super::values::SetPlan::Defined(_),
                    source: Some(_),
                },
            ) = (&mut key, &first.value.value)
            {
                let source = source::for_cell(&first.cell, fetch)?;
                if let Kind::Filter { input, .. } = source.kind() {
                    if input.comparison_key() == key.source_key {
                        key.source_key = receiver.source_key.clone();
                    }
                }
            }
        }
        let domain = Self::aggregated_domain_name(first, fetch)?;
        let output = if method == Method::First {
            let options = options.ok_or("first requires order_by")?;
            let n = options.option("n").map_or(Ok(1), |value| {
                value.value().and_then(cell_operation::Datum::positive_integer)
                    .ok_or("first n must be a positive integer")
            })?;
            let orders = super::window::window_keys(options, "order_by")?;
            if orders.is_empty() {
                return Err("first requires order_by".into());
            }
            let population = source::for_cell(&first.cell, fetch)?;
            let mut order_by = Vec::with_capacity(orders.len());
            for index in orders {
                let input = inputs.get(index).ok_or_else(broken("first lost an ordering key"))?;
                let (plan, dtype) = metric(input)?;
                crate::metrics::require_scalar(plan.shape, "first order_by")?;
                crate::metrics::require_ordered(&dtype.result, "first order_by", &self.builtins)?;
                let expr = Expr::Input(input.cell);
                if source::for_cell(&input.cell, fetch)?.comparison_key() != receiver.source_key
                    && !super::super::domains::is_group_key(&population, &expr, fetch)?
                {
                    return Err("first order_by must have the metric source".into());
                }
                order_by.push(expr);
            }
            kernel::first(receiver, domain.as_deref(), key, order_by, n, &self.builtins)?
        } else {
            kernel::apply(method, receiver, domain.as_deref(), key, &self.builtins)?
        };
        let source = group_source(output.group);
        let scalar = crate::semantics::scalar(
            &output.returns,
            self.builtins.require("Null")?,
            output.nullable,
        )?;
        let properties = crate::metric_properties::Properties {
            nullable: scalar.nullable,
        };
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                expression: output.expression,

                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: output.domain,
                result: scalar.returns,
            }),
        )
    }
    fn key_argument(
        &mut self,
        inputs: &[Input],
        by: Option<&cell_operation::Argument>,
        aggregated: Option<&Type>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<kernel::Key>> {
        let Some(by) = by.filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        let cell_operation::Argument::Input(index) = by else {
            return Err("aggregation by requires a scalar key metric".into());
        };
        let input = inputs.get(*index).ok_or_else(broken("aggregation lost its key input"))?;
        if !matches!(input.value.r#type, StaticType::Metric(_)) {
            return Err("aggregation by requires a scalar key metric".into());
        }
        let key = self.aggregate_input(input, fetch)?;
        let applies = match (&input.value.r#type, aggregated) {
            (StaticType::Metric(dtype), Some(aggregated)) => aggregated.subtype(&dtype.domain)?,
            _ => false,
        };
        Ok(Some(kernel::Key {
            applies,
            expression: Expr::Input(input.cell),
            dtype: key.value_type,
            shape: key.shape,
            nullable: key.nullable,
            source_key: key.source_key,
            name: match &input.formula.operation {
                Operation::Member(member) | Operation::PiecewiseMember(member) => {
                    member.name.clone()
                }
                Operation::Interface(interface) => interface.name.clone(),
                _ => None,
            },
        }))
    }
    /// The object name of the aggregated dimension: the object read as the
    /// receiver, or as the receiver of the aggregated metric. A dimension
    /// that is not read through its object name stays anonymous.
    fn aggregated_domain_name(
        input: &Input,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<String>> {
        let object = |formula: &CellFormula| match &formula.operation {
            Operation::NamedValue {
                key: crate::storage::CellNameKey::Object { name, .. },
                ..
            } => Some(name.clone()),
            _ => None,
        };
        Ok(
            match (&input.formula.operation, input.formula.inputs.first()) {
                (
                    Operation::Member(_) | Operation::PiecewiseMember(_),
                    Some(CellInput::Cell(receiver)),
                ) if matches!(input.value.value, Value::Metric(_)) => {
                    object(&fetch.read(receiver)?.0)
                }
                _ => object(&input.formula),
            },
        )
    }
    pub(super) fn aggregate_input(
        &mut self,
        input: &Input,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Operand> {
        Ok(match (&input.value.value, &input.value.r#type) {
            (Value::Metric(_), StaticType::Metric(_)) => self.basic_input(input, fetch)?.value,
            (
                Value::Set {
                    source: Some(_),
                    ..
                },
                StaticType::Set(dtype),
            ) => {
                let dtype = dtype.clone();
                let resolved = source::for_cell(&input.cell, fetch)?;
                Operand {
                    expression: Expr::Input(input.cell.clone()),

                    dtype: dtype.clone(),
                    value_type: dtype,
                    shape: crate::model::MetricShape::Row,
                    nullable: false,
                    source: Source::Input(input.cell.clone()),
                    source_key: resolved.comparison_key(),
                    parameter: false,
                    literal: false,
                    literal_integral: None,
                }
            }
            _ => return Err("aggregate requires a metric or dimension".into()),
        })
    }
}

fn group_source(group: kernel::Group) -> Source {
    let source = match group.filter {
        Some(predicate) => Source::Filter {
            proof: None,
            input: Box::new(group.input),
            predicate: predicate,
        },
        None => group.input,
    };
    Source::Group {
        input: Box::new(source),
        group_key: group.group_key,
    }
}

//! Current immutable inputs adapt to the shared total-check kernel.
use super::*;
use crate::formula::ExpressionKind;
use crate::{
    formula::Metadata,
    semantic_plan::{membership as kernel, values::SetPlan},
    temporal::Builtins,
};
use cell_operation::{Argument as Syntax, Datum, TableKey};
impl Evaluator {
    pub(super) fn filtered_domain(
        &mut self,
        receiver: &Input,
        predicate: &Input,
        domain: &Type,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Type> {
        let Operation::Call {
            method: Method::Is,
            arguments,
        } = &predicate.formula.operation
        else {
            return Ok(domain.clone());
        };
        let [Syntax::Dimension(index) | Syntax::Input(index)] = arguments.as_slice() else {
            return Ok(domain.clone());
        };
        let Some(CellInput::Cell(tested)) = predicate.formula.inputs.first() else {
            return Ok(domain.clone());
        };
        if tested != &receiver.cell {
            return Ok(domain.clone());
        }
        let Some(CellInput::Cell(target)) = predicate.formula.inputs.get(*index) else {
            return Ok(domain.clone());
        };
        let (_, target) = fetch(target)?;
        let StaticType::Set(target) = target.r#type else {
            return Ok(domain.clone());
        };
        if target.subtype(domain)? {
            Ok(target)
        } else if domain.subtype(&target)? {
            Ok(domain.clone())
        } else {
            domain.intersection(&target)
        }
    }

    pub(super) fn range_contains(
        &mut self,
        window: &Input,
        arguments: &[Syntax],
        inputs: &[Input],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let [candidate] = arguments else {
            return Err("window:contains expects one value".into());
        };
        let window_type = metric(window)?.1.result.clone();
        let candidate = if let Some(index) = candidate.input() {
            self.check_operand(inputs.get(index).ok_or("missing window candidate")?, fetch)?
        } else {
            self.basic_literal(candidate, Some(&window_type))?.value
        };
        crate::metrics::require_scalar(candidate.shape, "window:contains")?;
        let candidate_type = candidate
            .dtype
            .without_null(self.builtins.require("Null")?)?;
        let window_type = window_type.without_null(self.builtins.require("Null")?)?;
        if !candidate_type.subtype(&window_type)? {
            return Err("window:contains expects a value of the parameter's temporal type".into());
        }
        let parameter = Expr::Input(window.cell.clone());
        let expression = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::RangeContains {
                parameter,
                value: candidate.expression,
            },
        }));
        self.complete_check(
            super::super::BinaryValue {
                expression,
                source: candidate.source,
                returns: self.builtins.require("Bool")?.clone(),
                nullable: false,
            },
            inputs,
        )
    }

    pub(super) fn check_inputs(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Vec<Input>> {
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
        Ok(inputs)
    }
    pub(super) fn check_operand(
        &mut self,
        input: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Operand> {
        if matches!(
            input.value.r#type,
            StaticType::Metric(_) | StaticType::Literal(_)
        ) {
            let mut value = self.basic_input(input, fetch)?.value;
            if matches!(input.value.r#type, StaticType::Metric(_)) {
                value.parameter = super::super::values::is_parameter(&input.cell, fetch)?;
            }
            return Ok(value);
        }
        match (&input.value.value, &input.value.r#type) {
            (
                Value::Set {
                    source: Some(_), ..
                },
                StaticType::Set(_),
            ) => {
                let mut value = self.aggregate_input(input, fetch)?;
                value.shape = crate::model::MetricShape::Scalar;
                Ok(value)
            }
            _ => Err("contains expects a scalar value or a dimension with a logical source".into()),
        }
    }
    fn complete_check(
        &mut self,
        output: super::super::BinaryValue,
        inputs: &[Input],
    ) -> Result<Completed> {
        let domain = match &output.source {
            Source::Input(id) => match &inputs
                .iter()
                .find(|i| &i.cell == id)
                .ok_or("check source is not an input")?
                .value
                .r#type
            {
                StaticType::Metric(dtype) => dtype.domain.clone(),
                StaticType::Set(dtype) => dtype.clone(),
                _ => return Err("check source has no domain".into()),
            },
            Source::Unit => Type::Base(super::super::identity::BaseIdentity::Builtin(
                super::super::identity::BuiltinKind::Unit,
            )),
            _ => {
                return Err(crate::CoreError::Internal(
                    "check produced an undeclared source".into(),
                ))
            }
        };
        let parents = inputs
            .iter()
            .filter_map(|input| metric(input).ok().map(|(plan, _)| plan.parent_properties()))
            .collect::<Vec<_>>();
        let mut properties = crate::metric_properties::infer_properties(
            crate::metric_properties::PropertyDeclaration {
                shape: crate::model::MetricShape::Scalar,
                nullable: Some(output.nullable),
                explicit_returns: true,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        properties.nullable = output.nullable;
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: output.source,
                expression: output.expression,

                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: output.returns,
            }),
        )
    }
    pub(super) fn membership_target(
        &mut self,
        target: &Input,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<(Type, Option<kernel::Population>)> {
        let result = match (&target.value.value, &target.value.r#type) {
            (Value::Set { plan, source }, StaticType::Set(dtype)) => {
                let key = dtype.clone();
                let kind = key.storage_kind()?;
                let dynamic = if let Some(source) = source {
                    let resolved =
                        super::super::values::resolve_source(source, &target.formula, &mut *fetch)?;
                    matches!(plan, SetPlan::Defined(_)) || resolved.dynamic_population(true)
                } else {
                    false
                };
                let population = source.as_ref().map(|_| kernel::Population {
                    target: key.clone(),
                    kind,
                    candidate: Expr::Input(target.cell.clone()),
                    source: Source::Input(target.cell.clone()),
                    dynamic,
                    parameter: false,
                });
                (key, population)
            }
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "is target")?;
                let result = dtype.result.clone();
                if super::super::values::is_parameter(&target.cell, fetch)? {
                    let kind = result.storage_kind()?;
                    return Ok((
                        result.clone(),
                        Some(kernel::Population {
                            target: result,
                            kind,
                            candidate: Expr::Input(target.cell.clone()),
                            source: Source::Unit,
                            dynamic: true,
                            parameter: true,
                        }),
                    ));
                }
                if result.subtype(self.builtins.require("Null")?)? {
                    return Ok((Type::empty(), None));
                }
                let key = dtype.domain.clone();
                let kind = key.storage_kind()?;
                let source = Source::Input(target.cell.clone());
                let predicate = Expr::Node(Box::new(Expression {
                    meta: Metadata {
                        negated: Some(true),
                        ..Default::default()
                    },
                    kind: ExpressionKind::NullCheck {
                        value: Expr::Input(target.cell.clone()),
                    },
                }));
                let candidate = Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Field {
                        plan: source.clone(),
                        name: crate::model::FACT_IDENTITY.into(),
                    },
                }));
                (
                    key.clone(),
                    Some(kernel::Population {
                        target: key,
                        kind,
                        candidate,
                        source: Source::Filter {
                            input: Box::new(source),
                            predicate,
                        },
                        dynamic: true,
                        parameter: false,
                    }),
                )
            }
            _ => return Err("is expects a value, dimension or type".into()),
        };
        Ok(result)
    }
    pub(super) fn membership_call(
        &mut self,
        formula: &CellFormula,
        negated: bool,
        arguments: &[Syntax],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let receiver = self.check_operand(inputs.first().ok_or("is needs a receiver")?, fetch)?;
        let mut flat = Vec::new();
        for argument in arguments {
            if let Some(entries) = argument.table() {
                for index in 1..=entries.len() {
                    let value = entries
                        .get(&TableKey::Index(index))
                        .ok_or("is expects a dense target list")?;
                    if value.table().is_some() {
                        return Err("is target lists cannot be nested".into());
                    }
                    flat.push(value);
                }
            } else {
                flat.push(argument);
            }
        }
        // No arguments denotes Null. An explicitly empty table denotes Empty.
        let null = Syntax::NULL;
        if arguments.is_empty() {
            flat.push(&null);
        }
        let mut targets = Vec::new();
        for argument in flat {
            targets.push(match argument {
                Syntax::Input(index) | Syntax::Dimension(index) => self.membership_target(
                    inputs.get(*index).ok_or("is lost a target input")?,
                    fetch,
                )?,
                _ => (self.basic_literal(argument, None)?.value.value_type, None),
            });
        }
        let output = kernel::apply_many(receiver, targets, negated, &self.builtins)?;
        self.complete_check(output, &inputs)
    }
    pub(super) fn parameter(
        &mut self,
        formula: &CellFormula,
        arguments: &[Syntax],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs.first().ok_or("parameter needs a receiver")?;
        let (dtype, source) = match &first.value.r#type {
            StaticType::Set(dtype) => (dtype.clone(), Source::Unit),
            StaticType::Metric(dtype) => (dtype.result.clone(), Source::Input(first.cell.clone())),
            _ => return Err("parameter requires a dimension or metric".into()),
        };

        if arguments.len() != 2 {
            return Err("parameter expects a name and description".into());
        }
        let name = arguments[0]
            .value()
            .and_then(Datum::as_str)
            .ok_or("parameter name must be a SQL identifier")?;
        let description = arguments[1]
            .value()
            .and_then(Datum::as_str)
            .ok_or("parameter description must be a non-empty string")?;
        let scalar = crate::semantics::scalar(&dtype, self.builtins.require("Null")?, false)?;
        let named = self
            .builtins
            .iter()
            .find(|(_, t)| **t == scalar.dtype)
            .map(|(name, _)| name.clone());
        let value_type = match named {
            Some(name) => name,
            None => match &scalar.dtype {
                Type::Base(super::super::identity::BaseIdentity::Declared(declaration))
                | Type::OpaqueSubset { declaration, .. } => declaration.name.clone(),
                _ => match scalar.dtype.storage_kind()? {
                    crate::storage_kind::StorageKind::Number => "Number",
                    crate::storage_kind::StorageKind::Boolean => "Bool",
                    crate::storage_kind::StorageKind::String => "String",
                    crate::storage_kind::StorageKind::DateTime => "Time",
                    crate::storage_kind::StorageKind::Date => "Date",
                    crate::storage_kind::StorageKind::Time => "TimeOfDay",
                    crate::storage_kind::StorageKind::Null => "Null",
                    _ => return Err("parameter requires a scalar type".into()),
                }
                .into(),
            },
        };
        let value_type = if scalar.nullable && value_type != "Null" {
            format!("{value_type} | Null")
        } else {
            value_type
        };
        let expression = kernel::parameter(name, description, &value_type)?;
        let nullable = scalar.nullable;
        self.complete_check(
            super::super::BinaryValue {
                expression,
                source,
                returns: dtype,
                nullable,
            },
            &inputs,
        )
    }
}

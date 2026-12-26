use super::*;

impl Source {
    /// Im(key, input). The key is evaluated on each input assignment,
    /// including its extension by null outside the metric's domain.
    /// Excluding null belongs to the caller, not to the grouping operation.
    pub(crate) fn full_image(input: Source, key: Expr) -> Self {
        Self::Image { input: Box::new(input), key }
    }
}

impl Evaluator {
    pub(super) fn image(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let Some(CellInput::Cell(key)) = formula.inputs.first() else {
            return Err("image requires a scalar metric".into());
        };
        let (_, value) = fetch.read(key)?;
        let (dtype, nullable) = match (value.r#type, value.value) {
            (StaticType::Metric(dtype), Value::Metric(plan))
                if plan.shape == crate::model::MetricShape::Scalar =>
            {
                (dtype.result, plan.properties.nullable)
            }
            (_, Value::Error(cause)) => return Err(cause.into()),
            _ => return Err("image requires a scalar metric".into()),
        };
        let dtype = dtype.without_null(self.builtins.require("Null")?)?;
        let dtype = if !nullable && crate::history::reference_type(&dtype) {
            crate::history::key_image_type(*key, fetch)?.unwrap_or(dtype)
        } else {
            dtype
        };
        let source = Source::Input(*key);
        let input = if nullable {
            Source::Filter {
                proof: None,
                input: Box::new(source),
                predicate: Expr::Node(Box::new(Expression {
                    meta: crate::formula::Metadata {
                        negated: true,
                        ..Default::default()
                    },
                    kind: crate::formula::ExpressionKind::NullCheck {
                        value: Expr::Input(*key),
                    },
                })),
            }
        } else {
            source
        };
        Completed::new(
            Value::Set {
                plan: super::super::values::SetPlan::Static(dtype.clone()),
                source: Some(Source::full_image(input, Expr::Input(*key))),
            },
            StaticType::Set(dtype),
        )
    }

    pub(super) fn prepare_projection(
        &mut self,
        formula: &CellFormula,
        path: &[String],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let Some(CellInput::Cell(domain)) = formula.inputs.first() else {
            return Err("prepared projection has no dimension".into());
        };
        let (_, value) = fetch.read(domain)?;
        let StaticType::Set(dtype) = value.r#type else {
            return Err(match value.value {
                Value::Error(cause) => cause.into(),
                _ => "prepared projection requires a dimension".into(),
            });
        };
        let null = self.builtins.require("Null")?;
        let (expression, result) =
            super::super::product::project(Expr::Input(domain.clone()), &dtype, path, null)?;
        let nullable = !result.disjoint(null)?;
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(domain.clone()),
                expression,
                properties: crate::metric_properties::Properties { nullable },
                unique: path.is_empty(),
            }),
            StaticType::Metric(MetricType {
                domain: dtype,
                result,
            }),
        )
    }

    pub(super) fn prepared_fields(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        if let Operation::PreparedFields(names) = &formula.operation {
            if let Some(pair) = names.windows(2).find(|pair| pair[0] == pair[1]) {
                return Err(format!("duplicate prepared field {}", pair[0]).into());
            }
        }
        let Some(CellInput::Cell(domain)) = formula.inputs.first() else {
            return Err("local dimension has no source".into());
        };
        let (_, value) = fetch.read(domain)?;
        let StaticType::Set(dtype) = value.r#type else {
            return Err(match value.value {
                Value::Error(cause) => cause.into(),
                _ => "prepared fields require a dimension".into(),
            });
        };
        Completed::new(
            Value::Set {
                plan: super::super::values::SetPlan::Static(dtype.clone()),
                source: Some(Source::Input(domain.clone())),
            },
            StaticType::Set(dtype),
        )
    }
}

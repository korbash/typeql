//! Product values and grouping keys share symbolic inputs and native operands.
use super::*;
impl Graph {
    pub(super) fn value_anchor<'a>(
        &mut self,
        arguments: impl IntoIterator<Item = &'a Value>,
    ) -> Result<Expression> {
        let mut anchor = None;
        for argument in arguments {
            if let Some(reference) = argument.get("reference") {
                let value = self.expression(reference)?;
                let raw = crate::catalog::metric_data(value.raw)?;
                let nonunit =
                    crate::context::with(|c| c.catalog.borrow().sources.key(raw.source_id))?
                        != "unit";
                if anchor.is_none() || nonunit {
                    anchor = Some(value);
                    if nonunit {
                        break;
                    }
                }
            }
        }
        Ok(match anchor {
            Some(value) => value,
            None => {
                let semantics = self.semantics(0)?;
                let dtype = text(&semantics["builtins"]["Null"])?;
                let raw = metric_id(&crate::metric_create::create(
                    &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":{"tag":"null"}}),
                    crate::metric_create::Draft {
                        source: json!({"tag":"unit"}),
                        explicit_returns: true,
                        ..Default::default()
                    },
                )?)?;
                let cell = self.formula_input(raw, dtype)?;
                let facade = handle("cell-unit-product-anchor", &cell)?;
                definition(
                    facade,
                    json!({"kind":"Metric","native_id":raw,"project":null}),
                    false,
                )?;
                Expression {
                    cell,
                    facade,
                    raw,
                    dtype: dtype.into(),
                    project: 0,
                    source: None,
                    declaration: None,
                    dimension: false,
                    method: None,
                    namespace: None,
                    projection: None,
                }
            }
        })
    }

    pub(super) fn product_value(&mut self, record: &Value) -> Result<()> {
        let arguments = record["values"]
            .as_array()
            .ok_or("product expects components")?;
        if arguments.len() < 2 {
            return Err("product expects at least two fields".into());
        }
        let anchor = self.value_anchor(arguments.iter().map(|argument| &argument["value"]))?;
        let parent = crate::catalog::metric_data(anchor.raw)?;
        let target = crate::context::with(|c| c.catalog.borrow().sources.expand(parent.source_id))?;
        let mut values = Vec::new();
        let mut inputs = Vec::new();
        let mut field_types = Vec::new();
        for argument in arguments {
            let (mut raw, dtype, cell) = if let Some(reference) = argument["value"].get("reference")
            {
                let value = self.expression(reference)?;
                if value.project != 0 && anchor.project != 0 && value.project != anchor.project {
                    return Err("product components belong to another project".into());
                }
                (value.raw, value.dtype, value.cell)
            } else {
                self.literal(&argument["value"], &anchor)?
            };
            let metric = crate::catalog::metric_data(raw)?;
            if metric.shape != crate::catalog::MetricShape::Scalar {
                return Err("product requires scalar metrics".into());
            }
            let source =
                crate::context::with(|c| c.catalog.borrow().sources.expand(metric.source_id))?;
            let same = crate::metrics::evaluate(
                &json!({"method":"same_source","left":source,"right":target}),
            )?;
            if same != true {
                if source["tag"] != "unit" {
                    return Err("product components must have the same source".into());
                }
                raw = self.clone_formula(
                    raw,
                    &dtype,
                    &json!({"source":parent.source(),"project_id":parent.project_id}),
                )?;
            }
            values.push((raw, dtype.clone()));
            inputs.push(cell);
            field_types.push(json!({"name":argument["name"],"type":dtype}));
        }
        let mut dtype = values[0].1.clone();
        for (_, right) in values.iter().skip(1) {
            dtype = text(
                &crate::set_requests::evaluate(
                    &json!({"method":"product","left":dtype,"right":right}),
                )?["value"]["type"],
            )?
            .into();
        }
        if record["named"] == true {
            dtype = text(
                &crate::set_requests::evaluate(
                    &json!({"method":"named_product","left":dtype,"fields":field_types}),
                )?["value"]["type"],
            )?
            .into();
        }
        let semantics = self.semantics(anchor.project)?;
        let pair = record["name"] == "pair";
        let raw = if pair {
            let expressions = values
                .iter()
                .map(|(raw, _)| Ok(crate::catalog::metric_data(*raw)?.expression))
                .collect::<Result<Vec<_>>>()?;
            metric_id(&crate::metric_create::create(
                &json!({"scalar":{"method":"scalar_result","left":semantics["builtins"]["Pair"],"null":semantics["null"]},
                "expression":{"tag":"pair","values":expressions},"formula":{"tag":"pair","values":expressions}}),
                crate::metric_create::Draft {
                    project_id: parent.project_id,
                    shape: crate::catalog::MetricShape::Pair,
                    source: parent.source(),
                    source_id: Some(parent.source_id),
                    explicit_returns: true,
                    parents: values.iter().map(|value| value.0).collect(),
                    annotations: crate::catalog::Annotations {
                        components: values.iter().map(|value| value.0).collect(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )?)?
        } else {
            let mut left = values[0].0;
            let mut left_type = values[0].1.clone();
            for (index, (right, right_type)) in values.iter().enumerate().skip(1) {
                left_type = text(
                    &crate::set_requests::evaluate(
                        &json!({"method":"product","left":left_type,"right":right_type}),
                    )?["value"]["type"],
                )?
                .into();
                if index + 1 == values.len() {
                    left_type = dtype.clone();
                }
                let result = crate::metric_operation::evaluate(
                    &json!({"name":"call","receiver":left,"arguments":[{"handle":right}],
                    "options":{"call":"tuple","returns":left_type},"semantics":semantics}),
                )?;
                let raw = metric_id(&result)?;
                left = self.clone_formula(
                    raw,
                    &left_type,
                    &json!({"annotations":{"components":[left,right]}}),
                )?;
            }
            if record["named"] == true {
                let metric = crate::catalog::metric_data(left)?;
                let mut formula =
                    crate::arena::node(metric.formula.ok_or("tuple has no formula")?)?;
                formula["named_fields"]=json!(arguments.iter().zip(&values).map(|(argument,(raw,_))| {
                    let metric=crate::catalog::metric_data(*raw)?;
                    Ok(json!({"name":argument["name"],"value":metric.formula.or(metric.expression)}))
                }).collect::<Result<Vec<_>>>()?);
                left = self.clone_formula(left, &dtype, &json!({"formula":formula}))?;
            }
            left
        };
        self.expression_result(record,&anchor,raw,&dtype,if pair{"pair"}else{"tuple"},inputs,
            json!({"fields":if record["named"]==true{Some(arguments.iter().map(|value|&value["name"]).collect::<Vec<_>>())}else{None}}),None)
    }
}

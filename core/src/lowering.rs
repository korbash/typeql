//! Formula lowering over registered metric handles. No Lua action interpreter.
use serde_json::{json, Value};
type Result<T> = std::result::Result<T, crate::CoreError>;
pub(crate) fn binary(request: &Value) -> Result<Value> {
    let mut semantics = request["semantics"].clone();
    semantics["method"] = json!("temporal_binary");
    // Register syntax before inspecting handles or literal carriers.
    crate::set_requests::evaluate(&semantics)?;
    let literal = |arg: &Value,
                   expected: &Value,
                   receiver: &crate::metric_operation::Operand|
     -> Result<crate::metric_operation::Operand> {
        let kind = crate::semantic_plan::LiteralKind::parse(arg["kind"].as_str().unwrap_or(""))?;
        let plan = crate::context::with_sets(|engine| {
            crate::semantic_plan::binary_literal::<usize, usize, crate::formula::FormulaSource>(
                engine,
                kind,
                &arg["literal"],
                expected.as_str().ok_or("missing expected type")?,
                &semantics,
            )
        })?;
        let id = plan.plan.intern()?;
        Ok(crate::metric_operation::Operand {
            id: None,
            shape: crate::catalog::MetricShape::Scalar,
            dtype: plan.dtype.clone(),
            returns: plan.dtype,
            source: receiver.source(),
            source_id: receiver.source_id,
            expression: Some(id),
            formula: Some(id),
            nullable: plan.nullable,
            true_refinements: Vec::new(),
            false_refinements: Vec::new(),
        })
    };
    let mut parents = Vec::new();
    for key in ["left", "right"] {
        if !request[key]["handle"].is_null() {
            parents.push(request[key]["handle"].clone());
        }
    }
    let first = crate::metric_operation::Operand::metric(
        parents
            .first()
            .ok_or("binary operation requires a metric")?,
    )?;
    let left = if request["left"]["handle"].is_null() {
        literal(&request["left"], &json!(first.dtype), &first)?
    } else {
        crate::metric_operation::Operand::metric(&request["left"]["handle"])?
    };
    let right = if request["right"]["handle"].is_null() {
        literal(&request["right"], &json!(left.dtype), &first)?
    } else {
        crate::metric_operation::Operand::metric(&request["right"]["handle"])?
    };
    for (key, arg) in [("left", &request["left"]), ("right", &request["right"])] {
        if arg["kind"] == "number" && arg["literal"]["nonfinite"] != true {
            let node = crate::context::with_sets(|e| {
                crate::membership::literal(
                    e,
                    &arg["literal"],
                    semantics["builtins"]["Number"]
                        .as_str()
                        .ok_or("missing Number dimension")?,
                )
            })?;
            semantics[key] = json!(node);
        }
    }
    use serde::Deserialize;
    let op = request["operator"]
        .as_str()
        .ok_or("missing binary operator")?;
    let operator =
        crate::formula::Operator::deserialize(serde::de::value::StrDeserializer::<
            serde::de::value::Error,
        >::new(if op == ".." { "||" } else { op }))
        .map_err(|e| crate::CoreError::Invalid(format!("invalid binary operator: {e}")))?;
    let operand = |metric: crate::metric_operation::Operand, key: &str| -> Result<_> {
        let source_key = crate::metric_operation::source(&metric)?["key"]
            .as_str()
            .ok_or("missing binary source key")?
            .to_owned();
        let expression = metric.expression.ok_or("missing binary operand")?;
        let value = &request["semantics"][format!("{key}_literal")];
        Ok(crate::semantic_plan::Operand {
            expression,
            formula: metric.formula.unwrap_or(expression),
            dtype: metric.dtype,
            temporal_type: semantics[key].as_str().unwrap_or("0").into(),
            inference_type: request["semantics"][key].as_str().unwrap_or("0").into(),
            shape: metric.shape,
            nullable: metric.nullable,
            source: (metric.source, metric.source_id, metric.id.or(first.id)),
            source_key,
            parameter: crate::arena::typed(expression)?.tag() == "parameter",
            literal: request[key]["handle"].is_null(),
            literal_integral: if value.is_null() {
                None
            } else {
                Some(value.as_f64().is_some_and(|v| v.fract() == 0.))
            },
        })
    };
    let left = operand(left, "left")?;
    let right = operand(right, "right")?;
    let result: crate::semantic_plan::BinaryValue<_, _, usize, crate::formula::FormulaSource> =
        crate::context::with_sets(|engine| {
            crate::semantic_plan::binary(
                engine,
                operator,
                left,
                right,
                &semantics,
                crate::semantics::binary_type,
            )
        })?;
    let (source, source_id, source_metric) = result.source;
    let expression = result.expression.intern()?;
    let formula = result.formula.intern()?;
    let mut scalar = semantics.clone();
    scalar["method"] = json!("scalar_result");
    scalar["left"] = json!(result.returns);
    let draft = crate::metric_create::Draft {
        source,
        source_id: Some(source_id),
        nullable: Some(result.nullable),
        parents: parents.iter().filter_map(Value::as_u64).collect(),
        ..Default::default()
    };
    let mut out = crate::metric_create::create(
        &json!({"scalar":scalar,"expression":expression,"formula":formula}),
        draft,
    )?;
    out["source"] = crate::context::with(|c| c.catalog.borrow().sources.handle(source_id));
    out["source_metric"] = json!(source_metric);
    Ok(out)
}


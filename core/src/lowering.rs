//! Formula lowering over registered metric handles. No Lua action interpreter.
use serde_json::{json, Value};
type Result<T> = std::result::Result<T, crate::CoreError>;
// The unported application adapter consumes the owned logical check; it owns
// only temporary native reference conversion, never membership rules or AST.
fn membership(request:&Value,raw:Value)->Result<Value> {
    let target=request["left"].as_str().ok_or("missing membership target")?;
    let dtype=request["right"].as_str().ok_or("missing membership candidate type")?;
    let check=crate::context::with_sets(|sets|crate::membership::symbolic(sets,dtype,target,request,false))?;
    let mut targets=Vec::new();check.populations(&mut targets);
    let mut populations=Vec::new();
    for target in targets {
        let target=target.as_str();
        let source=match request["sources"].get(target) {Some(source)=>source.clone(),None=>crate::catalog::source(request["project"].as_u64().ok_or("missing membership project")?,target)?};
        let candidate=if source["expression"].is_null() {crate::arena::put(json!({"tag":"field","plan":source["plan"],"name":source["identity"]}))?}else{source["expression"].as_u64().ok_or("membership source has no identity")? as usize};
        let source=if source["source"].is_null() {json!({"tag":"plan","id":source["plan"]})}else{source["source"].clone()};
        populations.push(crate::semantic_plan::membership::Population{target:target.into(),kind:crate::context::with_sets(|sets|crate::semantics::storage_kind(sets,target))?,candidate:crate::semantic_plan::Expr::Input(candidate),source:serde_json::from_value::<crate::formula::FormulaSource>(source).map_err(|e|crate::CoreError::Invalid(e.to_string()))?,dynamic:false});
    }
    let raw=raw.as_u64().ok_or("missing membership expression")? as usize;
    let plan:crate::semantic_plan::Expr<usize,usize,crate::formula::FormulaSource>=crate::semantic_plan::membership::build(&check,&crate::semantic_plan::Expr::Input(raw),&populations)?;
    Ok(json!(plan.intern()?))
}
fn metric(id: &Value) -> Result<std::rc::Rc<crate::catalog::Metric>> {
    crate::catalog::metric_data(id.as_u64().ok_or("missing metric handle")?)
}
fn get_field(
    record: &crate::catalog::Metric,
    name: &str,
) -> Result<Option<std::rc::Rc<crate::catalog::Metric>>> {
    record
        .fields
        .get(name)
        .map(|id| crate::catalog::metric_data(*id))
        .transpose()
}
fn projection_bindings(
    projection: &Value,
) -> Result<Option<std::collections::HashMap<String, usize>>> {
    let Some(projection) = projection.as_object() else {
        return Ok(None);
    };
    let mut bindings = std::collections::HashMap::new();
    for (name, id) in projection {
        if let Some(expression) = metric(id)?.expression {
            bindings.insert(name.clone(), expression);
        }
    }
    Ok(Some(bindings))
}
fn transform(
    roots: [usize; 2],
    domain: &crate::catalog::Metric,
    input: &crate::catalog::Metric,
    projection: Option<std::collections::HashMap<String, usize>>,
) -> Result<[usize; 2]> {
    use crate::arena_transform::{self, Transform};
    arena_transform::metric_transform(|| {
        let from =
            usize::try_from(domain.plan.unwrap_or(0)).map_err(|_| "invalid domain plan ID")?;
        let operation = if input.shape == crate::catalog::MetricShape::Row && projection.is_none() {
            let mut fields = [Vec::new(), Vec::new()];
            let mut formulas = Vec::new();
            for (index, row) in [domain, input].into_iter().enumerate() {
                for (name, id) in &row.fields {
                    fields[index].push(name.clone());
                    formulas.push(
                        crate::catalog::metric_data(*id)?
                            .formula
                            .ok_or("missing field formula")?,
                    );
                }
            }
            let keys = arena_transform::registered_keys(&formulas)?;
            let mut keys = keys.into_iter();
            let mut keyed = [Vec::new(), Vec::new()];
            for (index, names) in fields.into_iter().enumerate() {
                for name in names {
                    keyed[index].push((name, keys.next()));
                }
            }
            Transform::Rebase {
                from,
                to: usize::try_from(input.plan.unwrap_or(0))
                    .map_err(|_| "invalid input plan ID")?,
                names: arena_transform::rebase_names(&keyed[0], &keyed[1]),
            }
        } else {
            Transform::Pullback {
                from,
                parent: input.expression.ok_or("missing pullback parent")?,
                projection: projection.unwrap_or_default(),
            }
        };
        let result = arena_transform::registered(&roots, &operation)?;
        result
            .try_into()
            .map_err(|_| "missing transformed application roots".into())
    })
}
pub(crate) fn apply(request: &Value) -> Result<Value> {
    use crate::catalog::MetricShape;
    let receiver = metric(&request["receiver"])?;
    let declaration = metric(&request["value"])?;
    let domain = metric(&request["domain"])?;
    let fact = if request["fact"].is_null() {
        receiver.clone()
    } else {
        metric(&request["fact"])?
    };
    let mut semantics = request["semantics"].clone();
    let internal = request["internal"]
        .as_str()
        .ok_or("missing declaration field")?;
    let public = request["name"].as_str().ok_or("missing declaration name")?;
    semantics["internal_field"] = json!(receiver.fields.contains_key(internal));
    semantics["public_field"] = json!(receiver.fields.contains_key(public));
    let plan = crate::set_requests::evaluate(&semantics)?;
    let plan = &plan["value"];
    let action = plan["action"].as_str().unwrap_or("");
    let mut value = declaration.clone();
    let mut returns_override: Option<String> = None;
    if semantics["identity"] == true {
        returns_override = Some(
            semantics["result"]
                .as_str()
                .ok_or("missing identity result")?
                .into(),
        );
    }
    let mut clear_unused = false;
    let mut expression = json!(value.expression);
    let mut formula = json!(value.formula);
    let mut exposed = semantics["result"].clone();
    let mut parents = vec![declaration.id, receiver.id];
    match action {
        "null" => {
            expression = json!({"tag":"null"});
            formula = expression.clone();
            let scalar = crate::set_requests::evaluate(
                &json!({"method":"scalar_result","left":semantics["result"],"null":semantics["null"]}),
            )?;
            returns_override = Some(crate::context::with_sets(|e| {
                e.combine(
                    "union",
                    scalar["value"]["type"].as_str().unwrap(),
                    semantics["null"].as_str().unwrap(),
                )
            })?);
            exposed = semantics["null"].clone();
            clear_unused = true;
            parents.clear();
        }
        "lifted" | "local_formula" | "local" => {
            value = match action {
                "lifted" => get_field(&receiver, public)?,
                "local_formula" => {
                    get_field(&receiver, internal)?.or(get_field(&receiver, public)?)
                }
                _ => get_field(&receiver, internal)?,
            }
            .ok_or("missing local application field")?;
            expression = json!(value.expression);
            formula = json!(value.formula);
            parents = vec![value.id];
        }
        "pullback" => {
            let input = if plan["identity_input"] == true {
                &fact
            } else {
                &receiver
            };
            parents = vec![declaration.id];
            if input.shape == MetricShape::Scalar {
                parents.push(input.id);
            }
            let transformed = transform(
                [
                    value.expression.ok_or("missing application expression")?,
                    value.formula.ok_or("missing application formula")?,
                ],
                &domain,
                input,
                projection_bindings(&request["projection"])?,
            )?;
            expression = json!(transformed[0]);
            formula = json!(transformed[1]);
        }
        "projection" => {
            if !request["projection"][internal].is_null() {
                value = metric(&request["projection"][internal])?;
                expression = json!(value.expression);
                formula = json!(value.formula);
                parents = vec![value.id];
            } else {
                parents = vec![declaration.id];
                if receiver.shape == MetricShape::Scalar {
                    parents.push(receiver.id);
                }
                let transformed = transform(
                    [
                        value.expression.ok_or("missing application expression")?,
                        value.formula.ok_or("missing application formula")?,
                    ],
                    &domain,
                    &receiver,
                    projection_bindings(&request["projection"])?,
                )?;
                expression = json!(transformed[0]);
                formula = json!(transformed[1]);
            }
        }
        "identity" => {
            parents = vec![fact.id];
            value = fact.clone();
            expression = json!(value.expression);
            formula = json!(value.formula);
            returns_override = Some(
                semantics["result"]
                    .as_str()
                    .ok_or("missing identity return")?
                    .into(),
            );
        }
        "property" => {
            parents = vec![fact.id];
            expression = json!({"tag":"property","parent":fact.expression,"name":internal,"target_plan":domain.plan,"source_type":request["source_type"]});
            formula = json!({"tag":"property","parent":fact.formula,"name":internal});
            if internal == "__fact" {
                expression = json!(fact.expression);
                formula = json!(fact.formula);
            }
            returns_override = Some(crate::context::with_sets(|e| {
                if fact.nullable {
                    e.combine(
                        "union",
                        &declaration.returns,
                        semantics["null"].as_str().unwrap(),
                    )
                } else {
                    Ok(declaration.returns.clone())
                }
            })?);
        }
        action => return Err(format!("unknown application action {action}").into()),
    }
    if semantics["identity"] == true && fact.nullable {
        returns_override = Some(crate::context::with_sets(|e| {
            e.combine(
                "union",
                returns_override.as_deref().unwrap_or(&value.returns),
                semantics["null"].as_str().ok_or("missing null dimension")?,
            )
        })?);
    }
    if action != "null" {
        semantics["method"] = json!("application_result");
        semantics["inferred"] = json!(returns_override.as_deref().unwrap_or(&value.returns));
        let result = crate::set_requests::evaluate(&semantics)?;
        exposed = result["value"]["type"].clone();
        if (value.shape != MetricShape::Scalar
            || matches!(action, "local" | "local_formula" | "lifted"))
            && returns_override
                .as_ref()
                .is_none_or(|returns| returns == &value.returns)
            && result["value"]["guard_domain"] != true
            && result["value"]["guard_null"] != true
        {
            let mut public = semantics.clone();
            public["method"] = json!("scalar_result");
            public["left"] = exposed;
            return Ok(
                json!({"existing":value.id,"public":crate::set_requests::evaluate(&public)?}),
            );
        }
        if result["value"]["guard_domain"] == true || result["value"]["guard_null"] == true {
            returns_override = Some(crate::context::with_sets(|e| {
                e.combine(
                    "union",
                    returns_override.as_deref().unwrap_or(&value.returns),
                    semantics["null"].as_str().unwrap(),
                )
            })?);
        }
        if result["value"]["guard_domain"] == true {
            let mut membership_request = semantics.clone();
            membership_request["left"] = semantics["domain"].clone();
            membership_request["right"] = semantics["left"].clone();
            membership_request["project"] = request["project"].clone();
            expression = json!({"tag":"case","branches":[{"when":membership(&membership_request,json!(fact.expression))?,"then_value":expression}],"default":{"tag":"null"}});
            formula = json!({"tag":"case","branches":[{"when":membership(&membership_request,json!(fact.formula))?,"then_value":formula}],"default":{"tag":"null"}});
        }
        if result["value"]["guard_null"] == true {
            expression = json!({"tag":"case","branches":[{"when":{"tag":"null_check","value":fact.expression,"negated":true},"then_value":expression}],"default":{"tag":"null"}});
            formula = json!({"tag":"case","branches":[{"when":{"tag":"null_check","value":fact.formula,"negated":true},"then_value":formula}],"default":{"tag":"null"}});
        }
    }
    let mut scalar = semantics.clone();
    scalar["method"] = json!("scalar_result");
    scalar["left"] = json!(returns_override.as_deref().unwrap_or(&value.returns));
    let draft = crate::metric_create::Draft {
        shape: MetricShape::Scalar,
        source: receiver.source(),
        source_id: Some(receiver.source_id),
        name: declaration.name.clone(),
        doc: declaration.doc.clone(),
        unique: value.unique,
        explicit_returns: true,
        unused: !clear_unused && value.unused,
        unused_origins: if clear_unused {
            None
        } else {
            value.unused_origins.clone()
        },
        parents: parents.clone(),
        ..Default::default()
    };
    let mut result = crate::metric_create::create(
        &json!({"scalar":scalar,"expression":expression,"formula":formula}),
        draft,
    )?;
    result["parents"] = json!(parents);
    let mut public = semantics;
    public["method"] = json!("scalar_result");
    public["left"] = exposed;
    result["public"] = crate::set_requests::evaluate(&public)?;
    Ok(result)
}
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

#[cfg(test)]
mod warmup_tests {
    use super::*;
    #[test]
    fn application_uses_source_handles_without_expanding_a_source_tree() {
        crate::context::enter(
            std::rc::Rc::new(crate::context::CoreContext::default()),
            || {
                let source = json!({"_runtime":700});
                let created = crate::metric_create::evaluate(&json!({
                    "scalar":{"method":"scalar_result","left":"a","null":"null","nodes":[
                        {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
                        {"key":"a","tag":"atom"},{"key":"null","tag":"atom"}]},
                    "expression":{"tag":"literal","value":1},
                    "metric":{"shape":"scalar","source":source,"source_data":{
                        "tag":"group","key":"cycle","input":{"tag":"group","key":"cycle"}}}
                }))
                .unwrap();
                let id = &created["id"];
                // Expanding this tree is invalid and would fail in the old path.
                assert!(crate::catalog::metric(id).is_err());
                let result = apply(&json!({"receiver":id,"value":id,"domain":id,"fact":id,
                "internal":"identity","name":"identity",
                "semantics":{"method":"application","left":"a","domain":"a","result":"a",
                    "null":"null","identity":true}}))
                .unwrap();
                let metric = crate::catalog::metric_data(result["id"].as_u64().unwrap()).unwrap();
                assert_eq!(
                    metric.source_id,
                    crate::catalog::metric_data(id.as_u64().unwrap())
                        .unwrap()
                        .source_id
                );
                assert_eq!(
                    metric.expression,
                    crate::catalog::metric_data(id.as_u64().unwrap())
                        .unwrap()
                        .expression
                );
            },
        );
    }
}

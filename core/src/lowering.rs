//! Formula lowering over registered metric handles. No Lua action interpreter.
use serde_json::{json, Value};
type Result<T> = std::result::Result<T, crate::CoreError>;
fn call(name: &str, args: Vec<Value>) -> Value {
    json!({"tag":"call","name":name,"arguments":args})
}
fn coalesce(value: Value) -> Value {
    json!({"tag":"coalesce","arguments":[value,{"tag":"literal","value":false}]})
}
fn equal(a: Value, b: Value) -> Value {
    coalesce(json!({"tag":"compare","operator":"=","left":a,"right":b}))
}
pub(crate) fn membership(request: &Value, raw: Value) -> Result<Value> {
    let mut semantics = request.clone();
    semantics["method"] = json!("membership");
    let plan = crate::set_requests::evaluate(&semantics)?;
    let plan = plan.get("value").unwrap_or(&plan);
    fn build(node: &Value, request: &Value, raw: &Value) -> Result<Value> {
        Ok(match node["action"].as_str().unwrap_or("") {
            "is_null" | "is_not_null" => {
                json!({"tag":"null_check","value":raw,"negated":node["action"]=="is_not_null"})
            }
            "literal" => json!({"tag":"literal","value":node["value"]}),
            "equal" => equal(raw.clone(), json!({"tag":"literal","value":node["value"]})),
            "not" => {
                json!({"tag":"unary","operator":"NOT","operand":build(&node["part"],request,raw)?})
            }
            "union" | "intersection" => {
                let mut parts = node["parts"]
                    .as_array()
                    .ok_or("missing membership parts")?
                    .iter();
                let mut value = build(
                    parts.next().ok_or("empty membership formula")?,
                    request,
                    raw,
                )?;
                for part in parts {
                    value = json!({"tag":"boolean","operator":if node["action"]=="union" {"OR"}else{"AND"},"left":value,"right":build(part,request,raw)?});
                }
                value
            }
            "integer" => equal(raw.clone(), call("floor", vec![raw.clone()])),
            "mod" => equal(
                call(
                    "mod",
                    vec![raw.clone(), json!({"tag":"literal","value":node["step"]})],
                ),
                json!({"tag":"literal","value":0}),
            ),
            "utc_alignment" => {
                let aligned = if node["round"]["action"] == "identity" {
                    raw.clone()
                } else {
                    call(
                        node["round"]["call"]
                            .as_str()
                            .ok_or("missing temporal round")?,
                        vec![raw.clone()],
                    )
                };
                equal(
                    call(
                        "convert_timezone",
                        vec![raw.clone(), json!({"tag":"literal","value":"UTC"})],
                    ),
                    aligned,
                )
            }
            "lookup" => {
                let project = request["project"]
                    .as_u64()
                    .ok_or("missing membership project")?;
                let target = node["target"].as_str().ok_or("missing membership target")?;
                let source = match request["sources"].get(target) {
                    Some(source) => source.clone(),
                    None => crate::catalog::source(project, target)?,
                };
                let kind = crate::set_requests::evaluate(
                    &json!({"method":"storage","left":target,"null":request["null"]}),
                )?["value"]["kind"]
                    .clone();
                coalesce(
                    json!({"tag":"in_query","value":raw,"candidate":if source["expression"].is_null(){json!({"tag":"field","plan":source["plan"],"name":source["identity"]})}else{source["expression"].clone()},"candidate_source":if source["source"].is_null(){json!({"tag":"plan","id":source["plan"]})}else{source["source"].clone()},"value_kind":kind}),
                )
            }
            action => return Err(format!("unknown membership action {action}").into()),
        })
    }
    build(plan, request, &raw)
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
fn storage(dtype: &Value, null_key: &Value) -> Result<Value> {
    Ok(
        crate::set_requests::evaluate(&json!({"method":"storage","left":dtype,"null":null_key}))?
            ["value"]["kind"]
            .clone(),
    )
}
fn instant(raw: Value, metric: &crate::metric_operation::Operand, null: &Value) -> Result<Value> {
    let conversion = crate::temporal::evaluate(
        &json!({"method":"instant_cast","kind":storage(&json!(metric.dtype),null)?}),
    )?;
    Ok(if conversion == "cast" {
        raw
    } else {
        call(
            conversion.as_str().ok_or("missing instant conversion")?,
            vec![raw],
        )
    })
}
pub(crate) fn binary(request: &Value) -> Result<Value> {
    binary_inferred(request, None)
}
pub(crate) fn binary_inferred(
    request: &Value,
    inference_key: Option<crate::storage::CellInference>,
) -> Result<Value> {
    let mut semantics = request["semantics"].clone();
    semantics["method"] = json!("temporal_binary");
    // Register syntax before inspecting handles or literal carriers.
    crate::set_requests::evaluate(&semantics)?;
    let literal = |arg: &Value,
                   expected: &Value,
                   receiver: &crate::metric_operation::Operand|
     -> Result<crate::metric_operation::Operand> {
        let kind = arg["kind"].as_str().unwrap_or("");
        let carrier = match kind {
            "nil" => "Null",
            "boolean" => "Bool",
            "number" => "Number",
            "string" => "String",
            _ => return Err(format!("unsupported TypeQL literal type {kind}").into()),
        };
        let dtype = if kind == "nil" {
            expected.clone()
        } else {
            semantics["builtins"][carrier].clone()
        };
        crate::metrics::evaluate(
            &json!({"method":"ensure_literal","is_null":kind=="nil","left":{"kind":storage(&dtype,&semantics["null"])?},"right":{"kind":storage(expected,&semantics["null"])?}}),
        )?;
        let node = if kind == "nil" {
            json!({"tag":"null"})
        } else if arg["literal"]["nonfinite"] == true {
            json!({"tag":"literal","nonfinite":true})
        } else {
            json!({"tag":"literal","value":arg["literal"]})
        };
        let id = crate::arena::put(node)?;
        Ok(crate::metric_operation::Operand {
            id: None,
            shape: crate::catalog::MetricShape::Scalar,
            dtype: expected.as_str().ok_or("missing expected type")?.into(),
            returns: expected.as_str().unwrap().into(),
            source: receiver.source(),
            source_id: receiver.source_id,
            expression: Some(id),
            formula: Some(id),
            nullable: kind == "nil",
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
    let mut left = if request["left"]["handle"].is_null() {
        literal(&request["left"], &json!(first.dtype), &first)?
    } else {
        crate::metric_operation::Operand::metric(&request["left"]["handle"])?
    };
    let mut right = if request["right"]["handle"].is_null() {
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
    let temporal = crate::set_requests::evaluate(&semantics)?;
    let temporal = &temporal["value"];
    let op = request["operator"]
        .as_str()
        .ok_or("missing binary operator")?;
    if temporal["swap"] == true {
        std::mem::swap(&mut left, &mut right);
    }
    let receiver =
        if left.source().is_object() && crate::metric_operation::source(&left)?["key"] != "unit" {
            left.clone()
        } else if right.source().is_object()
            && crate::metric_operation::source(&right)?["key"] != "unit"
        {
            right.clone()
        } else {
            first.clone()
        };
    if !request["right"]["handle"].is_null()
        && temporal.is_null()
        && !request["left"]["handle"].is_null()
    {
        for operand in [&left, &right] {
            let tag = crate::arena::node(operand.expression.ok_or("missing binary operand")?)?
                ["tag"]
                .clone();
            crate::metrics::evaluate(
                &json!({"method":"ensure_source","left":crate::metric_operation::source(operand)?,"right":crate::metric_operation::source(&receiver)?,"has_expected":true,"expression_tag":tag}),
            )?;
        }
    }
    if temporal.is_null() {
        let accepted = if op == ".." { "string" } else { "number" };
        for metric in [&left, &right] {
            crate::metrics::evaluate(
                &json!({"method":"kind","name":op,"left":{"shape":json!(metric.shape),"kind":storage(&json!(metric.dtype),&semantics["null"])?},"accepted":{accepted:true}}),
            )?;
        }
    }
    let nullable = left.nullable || right.nullable;
    let mut returns = if temporal.is_object() {
        temporal["type"].clone()
    } else {
        semantics["builtins"][if op == ".." { "String" } else { "Number" }].clone()
    };
    if temporal.is_null() {
        let mut inference = semantics.clone();
        inference["method"] = json!("binary_type");
        inference["left"] = request["semantics"]["left"].clone();
        inference["right"] = request["semantics"]["right"].clone();
        inference["nullable"] = json!(nullable);
        let infer = || {
            let value = crate::set_requests::evaluate(&inference)?;
            serde_json::from_value::<Option<String>>(value["value"].clone()).map_err(|e| {
                crate::CoreError::Internal(format!("invalid inferred binary type: {e}"))
            })
        };
        let inferred = if let Some(mut key) = inference_key {
            key.parameters["nullable"] = json!(nullable);
            crate::context::with(|c| c.store.cell_infer_type(&key, infer))?
        } else {
            infer()?
        };
        if let Some(inferred) = inferred {
            returns = json!(inferred);
        }
    }
    let mut nodes = serde_json::Map::new();
    for key in ["expression", "formula"] {
        let a = json!(left.node(key));
        let b = json!(right.node(key));
        let mut node = match temporal["action"].as_str() {
            Some("elapsed") => call(
                "elapsed_seconds",
                vec![
                    instant(a, &left, &semantics["null"])?,
                    instant(b, &right, &semantics["null"])?,
                ],
            ),
            Some("add") => call(
                temporal["call"]
                    .as_str()
                    .ok_or("missing temporal addition")?,
                vec![
                    instant(a, &left, &semantics["null"])?,
                    if temporal["negate"] == true {
                        json!({"tag":"unary","operator":"-","operand":b})
                    } else {
                        b
                    },
                ],
            ),
            _ => json!({"tag":"binary","operator":if op==".." {"||"}else{op},"left":a,"right":b}),
        };
        // Calendar-day results must retain DATE storage. In Snowflake, a DATE
        // and a midnight timestamp compare differently inside an ARRAY key.
        if temporal["date_result"] == true {
            node = call("cast_date", vec![node]);
        }
        nodes.insert(key.into(), node);
    }
    let mut scalar = semantics.clone();
    scalar["method"] = json!("scalar_result");
    scalar["left"] = returns;
    let draft = crate::metric_create::Draft {
        source: receiver.source(),
        source_id: Some(receiver.source_id),
        nullable: Some(nullable),
        parents: parents.iter().filter_map(Value::as_u64).collect(),
        ..Default::default()
    };
    let mut out = crate::metric_create::create(
        &json!({"scalar":scalar,"expression":nodes.remove("expression").unwrap(),"formula":nodes.remove("formula").unwrap()}),
        draft,
    )?;
    out["source"] = crate::context::with(|c| c.catalog.borrow().sources.handle(receiver.source_id));
    out["source_metric"] = json!(receiver.id.or(first.id));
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

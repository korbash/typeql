//! Builtin operation arguments, grouping and type results.
use super::*;
impl Graph {
    pub(super) fn operation_call(
        &mut self,
        record: &Value,
        mut callee: Expression,
        arguments: Vec<Value>,
        inputs: Vec<CellId>,
        formula_arguments: Value,
    ) -> Result<()> {
        let method = callee.method.clone().ok_or("missing method name")?;
        let name = method.as_str();

        let mut args = Vec::new();
        let parent = crate::catalog::metric_data(callee.raw)?;
        if crate::context::with(|c| c.catalog.borrow().sources.key(parent.source_id))? == "unit" {
            for reference in arguments.iter().filter_map(|a| a.get("reference")) {
                let peer = self.expression(reference)?;
                let raw = crate::catalog::metric_data(peer.raw)?;
                if crate::context::with(|c| c.catalog.borrow().sources.key(raw.source_id))?
                    != "unit"
                {
                    callee.raw = self.clone_formula(
                        callee.raw,
                        &callee.dtype,
                        &json!({"source":raw.source(),"project_id":raw.project_id}),
                    )?;
                    break;
                }
            }
        }
        let grouping = matches!(name, "sum" | "avg" | "min" | "max" | "count" | "uniq");
        let supplied = if grouping {
            fn flatten(graph: &Graph, value: &Value, out: &mut Vec<Value>) -> Result<()> {
                if value["kind"] == "nil" || value.is_null() {
                    return Ok(());
                }
                if let Some(reference) = value.get("reference") {
                    let expression = graph.expression(reference)?;
                    let raw = crate::catalog::metric_data(expression.raw)?;
                    if raw.shape == crate::catalog::MetricShape::Pair {
                        for id in &raw.annotations.components {
                            out.push(json!({"handle":id}));
                        }
                    } else if expression.dimension {
                        out.push(json!({"handle":raw.fields.get("__fact").or_else(||raw.fields.get("id")).ok_or("aggregation dimension needs an identity")?}));
                    } else {
                        out.push(value.clone());
                    }
                    return Ok(());
                }
                if value["kind"] == "table" {
                    let entries = value["entries"]
                        .as_object()
                        .ok_or("invalid aggregation dimensions")?;
                    for index in 1..=entries.len() {
                        flatten(
                            graph,
                            entries
                                .get(&format!("n:{index}"))
                                .ok_or("aggregation dimensions must be an array")?,
                            out,
                        )?;
                    }
                    return Ok(());
                }
                Err("aggregation dimension must be a metric, pair, or array".into())
            }
            let mut dimensions = Vec::new();
            if let Some(options) = arguments.first() {
                flatten(self, &options["entries"]["s:by"], &mut dimensions)?;
            }
            dimensions
        } else {
            arguments.clone()
        };
        if name == "count"
            && crate::catalog::metric_data(callee.raw)?.shape == crate::catalog::MetricShape::Row
        {
            let (raw, _, _) = self.literal(&json!({"kind":"number","value":1}), &callee)?;
            callee.raw = raw;
        }
        for arg in &supplied {
            if arg["handle"].is_u64() {
                args.push(arg.clone());
            } else if let Some(reference) = arg.get("reference") {
                let value = self.expression(reference)?;
                args.push(json!({"handle":value.raw}));
            } else if arg.get("dtype").is_some() {
                args.push(json!({"handle":self.literal(arg,&callee)?.0}));
            } else {
                args.push(json!({"kind":arg["kind"],"value":arg["value"]}));
            }
        }
        let mut semantics = self.semantics()?;
        semantics["left"] = json!(callee.dtype);
        let kind = storage(&callee.dtype)?["kind"]
            .as_str()
            .unwrap_or("any")
            .to_owned();
        if name == "contains" && kind != "string" {
            if crate::arena::node(parent.expression.ok_or("missing parameter expression")?)?["tag"]
                != "parameter"
            {
                return Err("temporal :contains() expects a parameter metric".into());
            }
            let argument = arguments
                .first()
                .ok_or("temporal contains needs a candidate")?;
            let raw = if let Some(reference) = argument.get("reference") {
                self.expression(reference)?.raw
            } else {
                self.literal(argument, &callee)?.0
            };
            let candidate = crate::catalog::metric_data(raw)?;
            if !matches!(
                storage(&candidate.dtype)?["kind"].as_str(),
                Some("datetime" | "date" | "time" | "month" | "year")
            ) {
                return Err("temporal contains expects a temporal metric".into());
            }
            let dtype = text(&semantics["builtins"]["Bool"])?.to_owned();
            let expression = json!({"tag":"range_contains","parameter":parent.expression,"value":candidate.expression});
            let result = crate::metric_create::evaluate(
                &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},
                    "expression":expression,"formula":expression,"metric":{"project_id":parent.project_id,"shape":"scalar","source":parent.source(),"explicit_returns":true,"parents":[parent.id,raw]}}),
            )?;
            return self.expression_result(
                record,
                &callee,
                metric_id(&result)?,
                &dtype,
                "call",
                inputs,
                json!({"method":name,"arguments":formula_arguments}),
                None,
            );
        }
        let (operation, options) = match name {
            "eq" => ("compare", json!({"operator":"="})),
            "ne" => ("compare", json!({"operator":"<>"})),
            "lt" => ("compare", json!({"operator":"<"})),
            "lte" => ("compare", json!({"operator":"<="})),
            "gt" => ("compare", json!({"operator":">"})),
            "gte" => ("compare", json!({"operator":">="})),
            "and_" => ("boolean", json!({"operator":"AND"})),
            "or_" => ("boolean", json!({"operator":"OR"})),
            "not_" => ("unary", json!({"operator":"NOT"})),
            "is_null" => ("null_check", json!({"negated":false})),
            "is_not_null" => ("null_check", json!({"negated":true})),
            "coalesce" => ("coalesce", json!({})),
            "where" => ("where", json!({})),
            "choose" => ("choose", json!({})),
            "min" | "max" | "sum" | "avg" | "count" | "uniq" => {
                ("aggregate", json!({"aggregate":name}))
            }
            "round" => {
                if args.is_empty() || args[0]["kind"] == "nil" {
                    args = vec![json!({"kind":"number","value":0})];
                }
                ("call", json!({"call":"round"}))
            }
            "lower" | "upper" | "floor" | "ceil" | "abs" | "contains" => {
                ("call", json!({"call":name}))
            }
            "strip" => ("call", json!({"call":"trim"})),
            "substring" => ("call", json!({"call":"substring"})),
            "regexp_like" => ("call", json!({"call":"regexp_like"})),
            "split_part" => ("call", json!({"call":"split_part"})),
            "to_string" => (
                "call",
                json!({"call":if args.is_empty(){"cast_string"}else{"to_varchar"}}),
            ),
            "to_number" => (
                "call",
                json!({"call":match kind.as_str(){"string"=>"to_number","year"=>"year",_=>"cast_number"}}),
            ),
            "to_boolean" => ("call", json!({"call":"cast_boolean"})),
            "to_datetime" | "to_date" | "to_time" => {
                let call = if kind == "string" {
                    args = arguments
                        .first()
                        .and_then(|a| a["entries"].get("s:format"))
                        .filter(|v| v["kind"] != "nil")
                        .cloned()
                        .into_iter()
                        .collect();
                    match name {
                        "to_datetime" => "to_timestamp",
                        "to_date" => "to_date",
                        _ => "to_time",
                    }
                } else if name == "to_datetime" && kind == "number" {
                    let option = arguments
                        .first()
                        .ok_or("to_datetime requires unit = 'second' or 'millisecond'")?;
                    let unit = if option["kind"] == "table" {
                        &option["entries"]["s:unit"]["value"]
                    } else {
                        &option["value"]
                    };
                    match unit.as_str() {
                        Some("second") => {}
                        Some("millisecond") => {
                            let mut division = semantics.clone();
                            division["right"] = semantics["builtins"]["Number"].clone();
                            division["operator"] = json!("/");
                            division["integer"] = semantics["builtins"]["Integer"].clone();
                            callee.raw = metric_id(&crate::lowering::binary(
                                &json!({"semantics":division,"operator":"/","left":{"handle":callee.raw},"right":{"kind":"number","literal":1000}}),
                            )?)?;
                        }
                        _ => {
                            return Err("to_datetime unit must be 'second' or 'millisecond'".into())
                        }
                    }
                    args.clear();
                    "to_timestamp_tz"
                } else {
                    args.clear();
                    match name {
                        "to_datetime" => "cast_timestamp",
                        "to_date" => "cast_date",
                        _ => "cast_time",
                    }
                };
                ("call", json!({"call":call}))
            }
            "to_hour" => ("call", json!({"call":"hour"})),
            "to_timezone" => {
                if arguments
                    .first()
                    .and_then(|v| v["value"].as_str())
                    .is_none_or(str::is_empty)
                {
                    return Err("to_timezone expects a non-empty timezone name".into());
                }
                ("call", json!({"call":"convert_timezone"}))
            }
            "diff" => {
                let unit = match arguments.get(1) {
                    None => "day",
                    Some(v) if v["kind"] == "string" => text(&v["value"])?,
                    Some(v) if v["kind"] == "table" => {
                        v["entries"]["s:unit"]["value"].as_str().unwrap_or("day")
                    }
                    _ => return Err("diff options must be a unit string or table".into()),
                };
                if !matches!(
                    unit,
                    "second" | "minute" | "hour" | "day" | "week" | "month" | "quarter" | "year"
                ) {
                    return Err(format!("unsupported date difference unit {unit}").into());
                }
                let argument = arguments.first().ok_or("diff start is missing")?;
                let raw = if let Some(reference) = argument.get("reference") {
                    self.expression(reference)?.raw
                } else {
                    self.literal(argument, &callee)?.0
                };
                if !matches!(
                    storage(&crate::catalog::metric_data(raw)?.dtype)?["kind"].as_str(),
                    Some("datetime" | "date" | "time" | "month" | "year")
                ) {
                    return Err("diff start expects a temporal metric".into());
                }
                args = vec![json!({"handle":raw})];
                ("call", json!({"call":format!("datediff_{unit}")}))
            }
            "cube" => ("cube", json!({})),
            "top" => {
                let entries = &arguments.first().ok_or("top expects options")?["entries"];
                args.clear();
                for name in ["s:by", "s:other"] {
                    let argument = entries
                        .get(name)
                        .cloned()
                        .unwrap_or(json!({"kind":"nil","value":null}));
                    args.push(if let Some(reference) = argument.get("reference") {
                        json!({"handle":self.expression(reference)?.raw})
                    } else {
                        argument
                    });
                }
                (
                    "top",
                    json!({"limit":entries["s:limit"]["value"].as_u64().unwrap_or(10)}),
                )
            }
            "row_number" | "lag" => {
                let entries = &arguments.first().unwrap_or(&Value::Null)["entries"];
                let flatten = |value: &Value| -> Result<Vec<Value>> {
                    let values = if value.get("reference").is_some() {
                        vec![value.clone()]
                    } else {
                        value["entries"]
                            .as_object()
                            .into_iter()
                            .flat_map(|e| e.values())
                            .cloned()
                            .collect()
                    };
                    values
                        .iter()
                        .map(|v| Ok(json!({"handle":self.expression(&v["reference"])?.raw})))
                        .collect()
                };
                let partition = flatten(&entries["s:partition_by"])?;
                let ordering = flatten(&entries["s:order_by"])?;
                args.clear();
                (
                    "window",
                    json!({"window":name,"partition":partition,"ordering":ordering,"offset":entries["s:offset"]["value"]}),
                )
            }
            "map" => {
                let mapping = arguments
                    .first()
                    .and_then(|v| v["entries"].as_object())
                    .ok_or("map expects a mapping")?;
                let mut pairs = Vec::new();
                for (key, value) in mapping {
                    let (kind, literal) = if let Some(value) = key.strip_prefix("n:") {
                        (
                            "number",
                            serde_json::from_str::<Value>(value).map_err(|_| "invalid map key")?,
                        )
                    } else if let Some(value) = key.strip_prefix("s:") {
                        ("string", json!(value))
                    } else if let Some(value) = key.strip_prefix("b:") {
                        ("boolean", json!(value == "true"))
                    } else {
                        return Err("invalid map key".into());
                    };
                    let value = if let Some(reference) = value.get("reference") {
                        json!({"handle":self.expression(reference)?.raw})
                    } else {
                        value.clone()
                    };
                    pairs.push(json!({"key":{"kind":kind,"value":literal},"value":value}));
                }
                let default = arguments
                    .get(1)
                    .and_then(|v| v["entries"].get("s:default"))
                    .cloned()
                    .unwrap_or(json!({"kind":"nil","value":null}));
                let default = if let Some(reference) = default.get("reference") {
                    json!({"handle":self.expression(reference)?.raw})
                } else {
                    default
                };
                args.clear();
                ("map", json!({"mapping":pairs,"default":default}))
            }
            _ => return Err(format!("unimplemented method {name}").into()),
        };
        let public_args = arguments
            .iter()
            .filter_map(|v| {
                if let Some(reference) = v.get("reference") {
                    self.expression(reference)
                        .ok()
                        .map(|e| crate::metric_operation::PublicArgument::Typed { dtype: e.dtype })
                } else if let Some(dtype) = v.get("dtype") {
                    self.resolve(dtype).ok().and_then(|key| {
                        key.as_str()
                            .map(|key| crate::metric_operation::PublicArgument::Typed {
                                dtype: key.into(),
                            })
                    })
                } else if matches!(
                    v["kind"].as_str(),
                    Some("nil" | "boolean" | "number" | "string")
                ) {
                    Some(crate::metric_operation::PublicArgument::Literal {
                        kind: v["kind"].as_str().unwrap().into(),
                        value: v["value"].clone(),
                    })
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let response = crate::metric_operation::apply(
            crate::metric_operation::Operation::parse(operation)?,
            callee.raw,
            &args,
            &options,
            &semantics,
            Some(crate::metric_operation::PublicOperation {
                receiver: callee.dtype.clone(),
                name: name.into(),
                arguments: public_args,
                precision: (name == "round").then(|| {
                    arguments
                        .first()
                        .map(|a| a["value"].clone())
                        .unwrap_or(json!(0))
                }),
                literal_type: None,
                literal_null: None,
            }),
        )?;
        let raw = integer(&response["id"])?;
        let dtype = response["public"]["value"]["returns"]
            .as_str()
            .unwrap_or(&callee.dtype);
        return self.expression_result(
            record,
            &callee,
            raw,
            dtype,
            "call",
            inputs,
            json!({"method":name,"arguments":formula_arguments}),
            None,
        );
    }
}

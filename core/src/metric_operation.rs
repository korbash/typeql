//! Builtin operations validate, infer and construct formulas in one native call.
use serde_json::{json, Value};
type Result<T> = std::result::Result<T, crate::CoreError>;
#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Operation {
    Compare,
    Unary,
    Boolean,
    NullCheck,
    Call,
    Coalesce,
    Where,
    Choose,
    Case,
    Map,
    Aggregate,
    Window,
    Cube,
    Top,
}
impl Operation {
    pub(crate) fn parse(name: &str) -> Result<Self> {
        use serde::Deserialize;
        Self::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(name))
            .map_err(|e| crate::CoreError::Invalid(format!("invalid builtin operation: {e}")))
    }
    fn name(self) -> &'static str {
        match self {
            Self::Compare => "compare",
            Self::Unary => "unary",
            Self::Boolean => "boolean",
            Self::NullCheck => "null_check",
            Self::Call => "call",
            Self::Coalesce => "coalesce",
            Self::Where => "where",
            Self::Choose => "choose",
            Self::Case => "case",
            Self::Map => "map",
            Self::Aggregate => "aggregate",
            Self::Window => "window",
            Self::Cube => "cube",
            Self::Top => "top",
        }
    }
}
#[derive(Clone)]
pub(crate) struct Operand {
    pub id: Option<u64>,
    pub shape: crate::catalog::MetricShape,
    pub dtype: String,
    pub returns: String,
    pub source: Value,
    pub source_id: crate::sources::Id,
    pub expression: Option<usize>,
    pub formula: Option<usize>,
    pub nullable: bool,
    pub true_refinements: Vec<crate::catalog::Refinement>,
    pub false_refinements: Vec<crate::catalog::Refinement>,
}
impl Operand {
    pub(crate) fn source(&self) -> Value {
        self.source.clone()
    }
    pub(crate) fn metric(id: &Value) -> Result<Self> {
        Self::from_id(id.as_u64().ok_or("missing metric handle")?)
    }
    fn from_id(id: u64) -> Result<Self> {
        let m = crate::catalog::metric_data(id)?;
        Ok(Self {
            id: Some(m.id),
            shape: m.shape,
            dtype: m.dtype.clone(),
            returns: m.returns.clone(),
            source: m.source(),
            source_id: m.source_id,
            expression: m.expression,
            formula: m.formula,
            nullable: m.nullable,
            true_refinements: m.true_refinements.clone(),
            false_refinements: m.false_refinements.clone(),
        })
    }
    pub(crate) fn node(&self, key: &str) -> Option<usize> {
        if key == "formula" {
            self.formula
        } else {
            self.expression
        }
    }
}
fn builtin(s: &Value, name: &str) -> Result<Value> {
    s["builtins"][name]
        .as_str()
        .map(|v| json!(v))
        .ok_or_else(|| crate::CoreError::Invalid(format!("missing builtin {name}")))
}
fn kind(t: &Value, _s: &Value) -> Result<Value> {
    crate::context::with_sets(|e| {
        Ok(json!(crate::semantics::storage_kind(
            e,
            t.as_str().ok_or("missing metric type")?
        )?))
    })
}
fn scalar(m: &Operand, name: &str) -> Result<()> {
    crate::metrics::require_scalar(m.shape, name)
}
fn check_kind(m: &Operand, accepted: &str, name: &str, s: &Value) -> Result<()> {
    scalar(m, name)?;
    crate::metrics::require_kind(
        kind(&json!(m.dtype), s)?.as_str().unwrap(),
        &[accepted],
        &m.dtype,
        name,
    )
}
fn compatible(a: &Operand, b: &Operand, name: &str, s: &Value) -> Result<()> {
    compatible_type(&a.dtype, b, name, s)
}
fn compatible_type(dtype: &str, b: &Operand, name: &str, s: &Value) -> Result<()> {
    crate::metrics::require_compatible(
        kind(&json!(dtype), s)?.as_str().unwrap(),
        kind(&json!(b.dtype), s)?.as_str().unwrap(),
        dtype,
        &b.dtype,
        name,
    )
}
pub(crate) fn source(m: &Operand) -> Result<Value> {
    crate::context::with(|c| {
        let catalog = c.catalog.borrow();
        let key = catalog.sources.key(m.source_id)?;
        Ok(json!({"tag":if key=="unit" {"unit"}else{"source"},"key":key}))
    })
}
fn argument(
    a: &Value,
    expected: Option<&Value>,
    receiver: &Operand,
    s: &Value,
    anchor: bool,
) -> Result<Operand> {
    if a["handle"].is_u64() {
        let mut m = Operand::metric(&a["handle"])?;
        if anchor {
            let tag = crate::arena::node(m.expression.ok_or("missing expression")?)?["tag"].clone();
            let anchored = crate::metrics::evaluate(
                &json!({"method":"ensure_source","left":source(&m)?,"right":source(receiver)?,"has_expected":true,"expression_tag":tag}),
            )?;
            if anchored == true {
                m.source = receiver.source.clone();
                m.source_id = receiver.source_id;
            }
        }
        return Ok(m);
    }
    let name = match a["kind"].as_str().unwrap_or("") {
        "nil" => "Null",
        "boolean" => "Bool",
        "number" => "Number",
        "string" => "String",
        v => return Err(format!("unsupported TypeQL literal type {v}").into()),
    };
    let carrier = builtin(s, name)?;
    let dtype = expected.unwrap_or(&carrier);
    let is_null = a["kind"] == "nil";
    crate::metrics::evaluate(
        &json!({"method":"ensure_literal","is_null":is_null,"left":{"kind":kind(&carrier,s)?,"name":carrier},"right":{"kind":kind(dtype,s)?,"name":dtype}}),
    )?;
    let node = if is_null {
        json!({"tag":"null"})
    } else if a["value"]["nonfinite"] == true {
        json!({"tag":"literal","nonfinite":true})
    } else {
        json!({"tag":"literal","value":a["value"]})
    };
    let id = crate::arena::put(node)?;
    let dtype = dtype.as_str().ok_or("missing literal type")?.to_owned();
    Ok(Operand {
        id: None,
        shape: crate::catalog::MetricShape::Scalar,
        returns: dtype.clone(),
        dtype,
        nullable: is_null,
        source: receiver.source(),
        source_id: receiver.source_id,
        expression: Some(id),
        formula: Some(id),
        true_refinements: Vec::new(),
        false_refinements: Vec::new(),
    })
}
fn combine(a: &Value, b: &Value, mode: &str, s: &Value) -> Result<Value> {
    Ok(crate::set_requests::evaluate(
        &json!({"method":"merge_metric","left":a,"right":b,"mode":mode,"null":s["null"]}),
    )?["value"]["type"]
        .clone())
}
fn refs(
    op: &str,
    a: &Operand,
    b: Option<&Operand>,
    literal: &Value,
    negated: bool,
) -> Result<Value> {
    crate::metrics::evaluate(
        &json!({"method":"refinements","operator":op,"literal":literal,"negated":negated,
        "left_true":a.true_refinements,"left_false":a.false_refinements,"right_true":b.map(|v|&v.true_refinements),"right_false":b.map(|v|&v.false_refinements)}),
    )
}
fn nullable(policy: &str, values: &[Operand]) -> Result<Value> {
    let selected = values.iter().enumerate().filter(|(i, _)| match policy {
        "fallbacks" => *i > 0,
        "case" => *i % 2 == 1 || *i + 1 == values.len(),
        _ => true,
    });
    Ok(json!(if policy == "all" {
        selected.clone().all(|(_, v)| v.nullable)
    } else {
        selected.clone().any(|(_, v)| v.nullable)
    }))
}
fn keys(values: &[Operand]) -> Result<Vec<Value>> {
    crate::arena::keys(
        &values
            .iter()
            .map(|v| json!(v.expression))
            .collect::<Vec<_>>(),
    )
}
fn group_dimension(m: &Operand, r: &Operand) -> Result<bool> {
    let dimensions = crate::context::with(|c| {
        let catalog = c.catalog.borrow();
        let record = catalog.sources.get(r.source_id)?;
        Ok::<_, crate::CoreError>(if record.data.tag == "group" {
            record.data.dimensions.clone()
        } else {
            Vec::new()
        })
    })?;
    let key = keys(std::slice::from_ref(m))?[0].clone();
    for id in dimensions {
        let node = crate::arena::node(id)?;
        if crate::arena::keys(&[json!(id)])?[0] == key {
            return Ok(true);
        }
        if (node["tag"] == "cube" || node["tag"] == "top")
            && crate::arena::keys(&[node["value"].clone()])?[0] == key
        {
            return Ok(true);
        }
    }
    Ok(false)
}
pub(crate) fn apply(
    operation: Operation,
    receiver: u64,
    args: &[Value],
    options: &Value,
    s: &Value,
    public: Option<PublicOperation>,
) -> Result<Value> {
    crate::set_requests::evaluate(s)?;
    let receiver = Operand::from_id(receiver)?;
    let name = operation.name();
    scalar(&receiver, name)?;
    let mut parents = vec![receiver.clone()];
    let mut returns = options["returns"]
        .as_str()
        .map(|v| json!(v))
        .unwrap_or_else(|| json!(receiver.dtype));
    let mut nullable_value = Value::Null;
    let mut refinements = json!({"true":[],"false":[]});
    let mut nodes = serde_json::Map::new();
    let mut mapped_keys: Vec<Operand> = Vec::new();
    let mut source_id = receiver.source_id;
    let mut dimension_filter = None;
    let mut source_handle = receiver.source.clone();
    let mut group_refs = Value::Null;
    let mut partition = Vec::new();
    let mut ordering = Vec::new();
    match operation {
        Operation::Compare => {
            let b = argument(
                args.first().ok_or("missing comparison operand")?,
                Some(&json!(receiver.dtype)),
                &receiver,
                s,
                true,
            )?;
            scalar(&b, name)?;
            compatible(
                &receiver,
                &b,
                options["operator"].as_str().unwrap_or(name),
                s,
            )?;
            let literal = crate::arena::evaluate(
                &json!({"method":"get","id":json!(b.expression),"field":"value"}),
            )?;
            refinements = refs(
                options["operator"].as_str().unwrap_or("="),
                &receiver,
                None,
                &literal,
                false,
            )?;
            // Both TRUE and FALSE comparisons require defined operands in
            // SQL. UNKNOWN is excluded by a filter, but remains a CASE ELSE.
            for metric in [&receiver, &b] {
                if metric.id.is_some() {
                    let target = crate::arena::keys(&[json!(metric.formula)])?[0].clone();
                    let constraint =
                        json!({"target":target,"subtype":metric.dtype,"preserve_null":false});
                    for branch in ["true", "false"] {
                        refinements[branch]
                            .as_array_mut()
                            .ok_or("missing refinements")?
                            .push(constraint.clone());
                    }
                }
            }
            if options["operator"] == "=" && !literal.is_null() {
                let primitive = builtin(
                    s,
                    if literal.is_string() {
                        "String"
                    } else if literal.is_boolean() {
                        "Bool"
                    } else {
                        "Number"
                    },
                )?;
                let exact = crate::set_requests::evaluate(
                    &json!({"method":"literal","left":primitive,"value":literal}),
                )?["value"]["type"]
                    .clone();
                if !crate::context::with_sets(|e| {
                    e.disjoint(
                        &receiver.dtype,
                        exact.as_str().ok_or("missing literal type")?,
                    )
                })? {
                    let target = crate::arena::keys(&[json!(receiver.formula)])?[0].clone();
                    refinements["true"]
                        .as_array_mut()
                        .ok_or("missing refinements")?
                        .push(json!({"target":target,"subtype":exact,"preserve_null":false}));
                }
            }
            returns = builtin(s, "Bool")?;
            parents.push(b);
        }
        Operation::Unary => {
            if options["operator"] == "-" {
                check_kind(&receiver, "number", "unary -", s)?;
                returns = builtin(s, "Number")?;
            } else if options["operator"] == "NOT" {
                check_kind(&receiver, "boolean", "not", s)?;
                returns = builtin(s, "Bool")?;
            } else {
                return Err("invalid unary operator".into());
            }
            refinements = refs(
                options["operator"].as_str().unwrap_or("NOT"),
                &receiver,
                None,
                &Value::Null,
                false,
            )?;
        }
        Operation::Boolean => {
            check_kind(&receiver, "boolean", name, s)?;
            let b = argument(&args[0], Some(&builtin(s, "Bool")?), &receiver, s, true)?;
            check_kind(&b, "boolean", name, s)?;
            refinements = refs(
                options["operator"].as_str().unwrap_or("AND"),
                &receiver,
                Some(&b),
                &Value::Null,
                false,
            )?;
            returns = builtin(s, "Bool")?;
            parents.push(b);
        }
        Operation::NullCheck => {
            returns = builtin(s, "Bool")?;
            nullable_value = json!(false);
            let target = crate::arena::keys(&[json!(receiver.formula)])?[0].clone();
            let mut nonnull = receiver.clone();
            nonnull.true_refinements = vec![crate::catalog::Refinement {
                target: target.as_str().ok_or("missing refinement key")?.into(),
                subtype: receiver.dtype.clone(),
                preserve_null: false,
            }];
            nonnull.false_refinements.clear();
            refinements = refs(
                "null_check",
                &nonnull,
                None,
                &Value::Null,
                options["negated"] == true,
            )?;
        }
        Operation::Call => {
            let call = options["call"].as_str().ok_or("missing scalar call")?;
            let (result, min, max) = crate::operations::call_signature(call)?;
            if !(min..=max).contains(&(args.len() + 1)) {
                return Err(format!(
                    "invalid argument count for {call}: got {}, expected {min}..={max}",
                    args.len() + 1
                )
                .into());
            }
            if let Some(result) = result.filter(|_| !options["returns"].is_string()) {
                returns = builtin(s, result)?;
            }
            for a in args {
                parents.push(argument(a, None, &receiver, s, true)?);
            }
            if options["call"] == "tuple" {
                nullable_value = json!(false);
            }
        }
        Operation::Coalesce => {
            for a in args {
                let b = argument(a, Some(&json!(receiver.dtype)), &receiver, s, true)?;
                compatible(&receiver, &b, name, s)?;
                parents.push(b);
            }
            nullable_value = nullable("all", &parents)?;
            if !receiver.nullable {
                refinements =
                    json!({"true":receiver.true_refinements,"false":receiver.false_refinements});
            }
        }
        Operation::Where => {
            let condition = argument(&args[0], Some(&builtin(s, "Bool")?), &receiver, s, true)?;
            check_kind(&condition, "boolean", "where condition", s)?;
            let other = argument(&args[1], Some(&json!(receiver.dtype)), &receiver, s, true)?;
            compatible(&receiver, &other, name, s)?;
            nullable_value = nullable("any", &[receiver.clone(), other.clone()])?;
            parents = vec![condition, receiver.clone(), other];
        }
        Operation::Choose => {
            check_kind(&receiver, "boolean", name, s)?;
            let yes = argument(&args[0], None, &receiver, s, true)?;
            let no = argument(&args[1], Some(&json!(yes.dtype)), &receiver, s, true)?;
            compatible(&yes, &no, name, s)?;
            returns = json!(yes.dtype);
            nullable_value = nullable("any", &[yes.clone(), no.clone()])?;
            parents.extend([yes, no]);
        }
        Operation::Case => {
            parents.clear();
            returns = builtin(s, "Null")?;
            for (i, a) in args.iter().enumerate() {
                let m = argument(a, None, &receiver, s, true)?;
                if i + 1 < args.len() && i % 2 == 0 {
                    check_kind(&m, "boolean", "case", s)?;
                } else {
                    returns = combine(&returns, &json!(m.dtype), "case", s)?;
                }
                parents.push(m);
            }
            nullable_value = nullable("case", &parents)?;
        }
        Operation::Map => {
            parents.truncate(1);
            let pairs = options["mapping"]
                .as_array()
                .ok_or("map expects a mapping")?;
            let mut output = Value::Null;
            for pair in pairs {
                let m = argument(&pair["value"], None, &receiver, s, true)?;
                if pair["value"]["kind"] != "nil" {
                    output = json!(m.dtype);
                    break;
                }
            }
            if output.is_null() {
                output = json!(argument(&options["default"], None, &receiver, s, true)?.dtype);
            }
            let mut candidates = Vec::new();
            for pair in pairs {
                let candidate = argument(
                    &pair["key"],
                    Some(&json!(receiver.dtype)),
                    &receiver,
                    s,
                    true,
                )?;
                let value = argument(&pair["value"], Some(&output), &receiver, s, true)?;
                if kind(&output, s)? != "null" {
                    compatible_type(output.as_str().ok_or("missing map type")?, &value, "map", s)?;
                }
                compatible(&receiver, &candidate, "=", s)?;
                candidates.push(candidate);
                parents.push(value);
            }
            let default = argument(&options["default"], Some(&output), &receiver, s, true)?;
            if kind(&output, s)? != "null" {
                compatible_type(
                    output.as_str().ok_or("missing map type")?,
                    &default,
                    "map",
                    s,
                )?;
            }
            parents.push(default);
            returns = output;
            nullable_value = nullable("fallbacks", &parents)?;
            mapped_keys = candidates;
        }
        Operation::Aggregate => {
            let aggregate = options["aggregate"].as_str().ok_or("missing aggregate")?;
            match aggregate {
                "count" | "uniq" => nullable_value = json!(false),
                "sum" | "avg" => {
                    let input_kind = kind(&json!(receiver.dtype), s)?;
                    if input_kind != "number" && !(aggregate == "sum" && input_kind == "boolean") {
                        return Err(format!("{aggregate} requires a numeric metric").into());
                    }
                    nullable_value = json!(receiver.nullable);
                }
                "min" | "max" => nullable_value = json!(receiver.nullable),
                _ => return Err(format!("unknown aggregate {aggregate}").into()),
            }
            returns = if matches!(aggregate, "min" | "max") {
                json!(receiver.dtype)
            } else {
                builtin(s, "Number")?
            };
            let mut dimensions = Vec::new();
            for a in args {
                let d = argument(a, None, &receiver, s, false)?;
                scalar(&d, "aggregation by")?;
                dimensions.push(d);
            }
            let key_values = keys(&dimensions)?;
            let receiver_source = source(&receiver)?;
            let is_group = crate::context::with(|c| {
                c.catalog
                    .borrow()
                    .sources
                    .get(receiver.source_id)
                    .map(|v| v.data.tag == "group")
            })?;
            let mut source_key = format!(
                "group({}:{})",
                receiver_source["key"].as_str().unwrap(),
                key_values
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let mut filter = Value::Null;
            for d in &dimensions {
                if d.source_id != receiver.source_id && !is_group {
                    return Err(
                        "aggregation dimension must be derived from the metric source".into(),
                    );
                }
                if d.nullable {
                    let condition = json!({"tag":"null_check","value":d.expression,"negated":true});
                    filter = if filter.is_null() {
                        condition
                    } else {
                        json!({"tag":"boolean","operator":"AND","left":filter,"right":condition})
                    };
                }
            }
            if !filter.is_null() {
                let id = crate::arena::put(filter)?;
                dimension_filter = Some(id);
                source_key = crate::sources::filtered_key(&source_key, id)?;
            }
            let data = crate::catalog::Source {
                tag: "group".into(),
                key: Some(source_key),
                dimensions: dimensions.iter().filter_map(|v| v.expression).collect(),
                dimension_metrics: dimensions.iter().filter_map(|v| v.id).collect(),
                dimension_filter,
                ..Default::default()
            };
            source_id = crate::context::with(|c| {
                c.catalog
                    .borrow_mut()
                    .sources
                    .insert_record(crate::sources::Record {
                        data,
                        input: Some(receiver.source_id),
                        alternatives: Vec::new(),
                        branches: Vec::new(),
                    })
            })?;
            source_handle = json!({"_runtime":crate::allocate()?});
            crate::context::with(|c| {
                c.catalog
                    .borrow_mut()
                    .sources
                    .bind_id(&source_handle, source_id)
            })?;
            group_refs = json!(dimensions.iter().map(|d| d.id).collect::<Vec<_>>());
            parents.extend(dimensions);
        }
        Operation::Window => {
            for a in options["partition"].as_array().into_iter().flatten() {
                let m = argument(a, None, &receiver, s, false)?;
                scalar(&m, "partition_by")?;
                partition.push(m);
            }
            for a in options["ordering"].as_array().into_iter().flatten() {
                let m = argument(a, None, &receiver, s, false)?;
                scalar(&m, "order_by")?;
                ordering.push(m);
            }
            if ordering.is_empty() {
                return Err(format!(
                    "{} requires order_by",
                    options["window"].as_str().unwrap_or("operation")
                )
                .into());
            }
            if options["window"] == "row_number" && !options["offset"].is_null() {
                return Err("row_number does not accept offset".into());
            }
            let offset = if options["offset"].is_null() {
                1.
            } else {
                options["offset"].as_f64().unwrap_or(0.)
            };
            if offset < 1. || offset.fract() != 0. {
                return Err("lag offset must be a positive integer".into());
            }
            for (kind, values) in [("partition_by", &partition), ("order_by", &ordering)] {
                for m in values {
                    if m.source_id != receiver.source_id && !group_dimension(m, &receiver)? {
                        return Err(format!(
                            "{} {kind} must have the metric source",
                            options["window"].as_str().unwrap_or("operation")
                        )
                        .into());
                    }
                }
            }
            returns = if options["window"] == "row_number" {
                builtin(s, "Number")?
            } else {
                json!(receiver.returns)
            };
            nullable_value = json!(options["window"] != "row_number");
            nodes.insert("offset".into(), json!(offset as u64));
            parents.extend(partition.clone());
            parents.extend(ordering.clone());
        }
        Operation::Cube => {}
        Operation::Top => {
            let by = argument(&args[0], None, &receiver, s, true)?;
            let other = argument(&args[1], Some(&json!(receiver.dtype)), &receiver, s, true)?;
            check_kind(&by, "number", "top by", s)?;
            compatible(&receiver, &other, "top other", s)?;
            let limit = options["limit"]
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or("top limit must be a positive integer")?;
            nodes.insert("limit".into(), json!(limit));
            parents.extend([by, other]);
        }
    }
    let offset = nodes.remove("offset");
    let limit = nodes.remove("limit");

    for key in ["expression", "formula"] {
        let ids: Vec<_> = parents.iter().map(|m| json!(m.node(key))).collect();
        let value = json!(receiver.node(key));
        let node = match operation {
            Operation::Compare => {
                json!({"tag":"compare","operator":options["operator"],"left":ids[0],"right":ids[1]})
            }
            Operation::Boolean => {
                json!({"tag":"boolean","operator":options["operator"],"left":ids[0],"right":ids[1]})
            }
            Operation::Unary => {
                json!({"tag":"unary","operator":options["operator"],"operand":value})
            }
            Operation::NullCheck => {
                json!({"tag":"null_check","value":value,"negated":options["negated"]})
            }
            Operation::Call => json!({"tag":"call","name":options["call"],"arguments":ids}),
            Operation::Coalesce => json!({"tag":"coalesce","arguments":ids}),
            Operation::Where | Operation::Choose => {
                json!({"tag":"case","branches":[{"when":ids[0],"then_value":ids[1]}],"default":ids[2]})
            }
            Operation::Case => {
                json!({"tag":"case","branches":ids[..ids.len()-1].chunks(2).map(|v|json!({"when":v[0],"then_value":v[1]})).collect::<Vec<_>>(),"default":ids.last()})
            }
            Operation::Map => {
                json!({"tag":"case","branches":mapped_keys.iter().zip(&ids[1..]).map(|(candidate,result)|json!({"when":{"tag":"compare","operator":"=","left":value,"right":candidate.node(key)},"then_value":result})).collect::<Vec<_>>(),"default":ids.last()})
            }
            Operation::Aggregate => {
                json!({"tag":"aggregate","name":options["aggregate"],"metric":value,"metric_type":kind(&json!(receiver.dtype),s)?,"metric_source":json!(receiver.source),"dimensions":parents[1..].iter().map(|v|json!(v.expression)).collect::<Vec<_>>(),"dimension_filter":dimension_filter})
            }
            Operation::Window => {
                json!({"tag":"window","name":options["window"],"metric":value,"arguments":if options["window"]=="row_number"{vec![]}else{vec![json!({"tag":"literal","value":offset})]},"partition_by":partition.iter().map(|m|json!(m.expression)).collect::<Vec<_>>(),"order_by":ordering.iter().map(|m|json!(m.expression)).collect::<Vec<_>>()})
            }
            Operation::Cube => json!({"tag":"cube","value":value}),
            Operation::Top => {
                json!({"tag":"top","value":value,"by":ids[1],"other":ids[2],"limit":limit,"input_source":json!(receiver.source)})
            }
        };
        nodes.insert(key.into(), node);
    }
    let parent_ids: Vec<_> = parents.iter().filter_map(|m| m.id).collect();
    let mut scalar_request = s.clone();
    scalar_request["method"] = json!("scalar_result");
    scalar_request["left"] = returns;
    if nullable_value.is_null() {
        nullable_value = nullable("any", &parents)?;
    }
    if matches!(
        operation,
        Operation::Choose
            | Operation::Where
            | Operation::Case
            | Operation::Map
            | Operation::Coalesce
    ) {
        let formula = crate::arena::put(nodes["formula"].clone())?;
        let initial=crate::set_requests::evaluate(&json!({"method":"scalar_result","left":scalar_request["left"],"null":s["null"],"add_null":nullable_value}))?["value"]["returns"].as_str().ok_or("missing result type")?.to_owned();
        let inferred = crate::inference::result(formula, &initial, &parents, source_id, s)?;
        scalar_request["left"] = json!(inferred);
        nullable_value = crate::context::with_sets(|e| {
            Ok(json!(!e.disjoint(
                &inferred,
                s["null"].as_str().ok_or("missing Null")?
            )?))
        })?;
    }
    let draft = crate::metric_create::Draft {
        source: source_handle.clone(),
        source_id: Some(source_id),
        nullable: nullable_value.as_bool(),
        parents: parent_ids.clone(),
        true_refinements: serde_json::from_value(refinements["true"].clone())
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?,
        false_refinements: serde_json::from_value(refinements["false"].clone())
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?,
        ..Default::default()
    };
    let mut result = crate::metric_create::create(
        &json!({"scalar":scalar_request,"expression":nodes["expression"],"formula":nodes["formula"]}),
        draft,
    )?;
    result["parents"] = json!(parent_ids);
    result["source_id"] = json!(source_id);
    result["source"] = if source_handle["_runtime"].is_number() {
        source_handle
    } else {
        crate::context::with(|c| c.catalog.borrow().sources.handle(source_id))
    };
    if source_id != receiver.source_id {
        result["source_data"] =
            crate::context::with(|c| c.catalog.borrow().sources.expand(source_id))?;
    }
    result["group_refs"] = group_refs;
    result["refinements"] = refinements;
    if let Some(public) = public {
        let metric = crate::catalog::metric_data(result["id"].as_u64().unwrap())?;
        result["public"] = public_result(public, s, &metric)?;
    }
    Ok(result)
}

pub(crate) enum PublicArgument {
    Typed { dtype: String },
    Literal { kind: String, value: Value },
}
pub(crate) struct PublicOperation {
    pub receiver: String,
    pub name: String,
    pub arguments: Vec<PublicArgument>,
    pub precision: Option<Value>,
    pub literal_type: Option<String>,
    pub literal_null: Option<bool>,
}
fn public_result(
    operation: PublicOperation,
    s: &Value,
    metric: &crate::catalog::Metric,
) -> Result<Value> {
    let mut public = s.clone();
    public["left"] = json!(operation.receiver);
    public["name"] = json!(operation.name);
    public["method"] = json!("temporal_operation");
    public["raw_type"] = json!(metric.returns);
    let temporal = crate::set_requests::evaluate(&public)?["value"].clone();
    let mut arguments = Vec::new();
    for argument in operation.arguments {
        arguments.push(match argument {
            PublicArgument::Typed { dtype } => json!(dtype),
            PublicArgument::Literal { kind, value } => {
                let carrier=match kind.as_str() { "nil"=>"Null", "boolean"=>"Bool", "number"=>"Number", "string"=>"String", v=>return Err(format!("invalid public literal kind {v}").into()) };
                if carrier=="Null" { builtin(s,carrier)? } else {
                    crate::set_requests::evaluate(&json!({"method":"literal","left":builtin(s,carrier)?,"value":value,"null":s["null"]}))?["value"]["type"].clone()
                }
            }
        });
    }
    public["method"] = json!("operation_type");
    public["arguments"] = json!(arguments);
    public["temporal_type"] = temporal;
    public["integer"] = builtin(s, "Integer")?;
    public["nullable"] = json!(metric.nullable);
    public["precision"] = json!(operation.precision);
    public["literal_type"] = json!(operation.literal_type);
    public["literal_null"] = json!(operation.literal_null);
    let inferred = if matches!(
        public["name"].as_str(),
        Some("choose" | "where" | "map" | "coalesce")
    ) {
        json!(metric.returns)
    } else {
        crate::set_requests::evaluate(&public)?["value"].clone()
    };
    public["method"] = json!("scalar_result");
    public["left"] = if inferred.is_null() {
        json!(metric.returns)
    } else {
        inferred
    };
    crate::set_requests::evaluate(&public)
}

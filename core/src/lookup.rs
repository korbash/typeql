//! Resolve the current lexical candidate list, then apply an unprojected winner.
//! The resolution itself is never cached by type/name: aliases, ranks and local
//! declaration identities are supplied on every lookup.
use serde_json::{json, Value};
#[derive(Clone)]
pub(crate) enum Member {
    GroupKey {
        index: u64,
        metric: u64,
    },
    Field {
        metric: u64,
        direct: bool,
        identity: bool,
    },
    Projection(Vec<String>),
    Declaration {
        descriptor: Value,
        selected: Value,
    },
    Component,
    Namespace,
    Operation {
        hidden: bool,
    },
}
pub(crate) struct MemberQuery<'a> {
    pub name: &'a str,
    pub access: Option<&'a str>,
    pub receiver: &'a crate::catalog::Metric,
    pub dtype: &'a str,
    pub body: &'a Value,
    pub semantics: &'a Value,
    pub namespaces: &'a [String],
}
/// Select once, before lowering. Inspector and expression construction consume
/// the same decision; lexical declaration precedence remains in evaluate().
pub(crate) fn member(
    query: MemberQuery<'_>,
    declarations: impl FnOnce() -> Result<(Value, Vec<Value>), crate::CoreError>,
) -> Result<Member, crate::CoreError> {
    let MemberQuery {
        name,
        access,
        receiver,
        dtype,
        body,
        semantics,
        namespaces,
    } = query;
    if access == Some("ops") {
        return Ok(Member::Operation { hidden: false });
    }
    let source = crate::context::with(|c| c.catalog.borrow().sources.expand(receiver.source_id))?;
    if source["tag"] == "group" {
        if let Some(index) = source["key_names"][name]
            .as_u64()
            .or_else(|| name.strip_prefix('_').and_then(|v| v.parse().ok()))
        {
            let metric = source["dimension_metrics"]
                .as_array()
                .and_then(|v| index.checked_sub(1).and_then(|i| v.get(i as usize)))
                .and_then(Value::as_u64)
                .ok_or("group key index out of range")?;
            return Ok(Member::GroupKey { index, metric });
        }
    }
    let owner = &body["owner"];
    if owner["physical"] == true
        || body["kind"] == "Metric"
        || access == Some("fields")
        || receiver.shape == crate::catalog::MetricShape::Struct
    {
        if let Some(metric) = receiver.fields.get(name) {
            return Ok(Member::Field {
                metric: *metric,
                direct: true,
                identity: false,
            });
        }
    }
    let mut projection = semantics.clone();
    projection["method"] = json!("named_path");
    projection["left"] = json!(dtype);
    projection["name"] = json!(name);
    if let Some(path) = crate::set_requests::evaluate(&projection)?["value"].as_array() {
        return Ok(Member::Projection(
            path.iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "invalid member projection".into())
                })
                .collect::<Result<_, crate::CoreError>>()?,
        ));
    }
    let (response, candidates) = declarations()?;
    let selected = response["value"]["candidates"]
        .as_array()
        .ok_or("missing member candidates")?;
    if selected.len() > 1 {
        return Err(format!("ambiguous metric {name}").into());
    }
    if let Some(selected) = selected.first() {
        let descriptor = candidates
            .iter()
            .find(|v| v["id"] == selected["id"])
            .ok_or("missing member candidate")?
            .clone();
        return Ok(Member::Declaration {
            descriptor,
            selected: selected.clone(),
        });
    }
    let hidden = owner["imported_fields"].is_object() && owner["imported_fields"][name] != true;
    if (hidden || owner["masked_fields"][name] == true)
        && (!candidates.is_empty()
            || receiver.fields.contains_key(name)
            || receiver.semantic_fields.contains_key(name))
    {
        return Err(if hidden {
            format!("metric {name} is not imported")
        } else {
            format!("no metric {name} in scope")
        }
        .into());
    }
    if let Some(metric) = receiver
        .fields
        .get(name)
        .or_else(|| receiver.semantic_fields.get(name))
    {
        let identity = owner["enumerated"] == true
            && crate::context::with(|c| c.catalog.borrow().plans.get(&receiver.plan.unwrap_or(0)))?
                .is_some_and(|plan| plan.identity.as_deref() == Some(name));
        return Ok(Member::Field {
            metric: *metric,
            direct: false,
            identity,
        });
    }
    if name == "left" || name == "right" {
        let mut component = semantics.clone();
        component["method"] = json!("component");
        component["left"] = json!(dtype);
        component["name"] = json!(name);
        component["internal"] = json!(false);
        match crate::set_requests::evaluate(&component) {
            Ok(value) if value["value"].is_string() => return Ok(Member::Component),
            Ok(_) | Err(crate::CoreError::Invalid(_)) => (),
            Err(control) => return Err(control),
        }
    }
    if access == Some("fields") {
        return Err(format!("no metric {name} in scope").into());
    }
    if namespaces.iter().any(|namespace| namespace == name) {
        return Ok(Member::Namespace);
    }
    Ok(Member::Operation { hidden })
}

pub(crate) fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    let mut result = crate::set_requests::evaluate(request)?;
    let value = &result["value"];
    if value["full"] != true || !request["application"].is_object() {
        return Ok(result);
    }
    let candidates = match value["candidates"].as_array() {
        Some(c) if c.len() == 1 => c,
        _ => return Ok(result),
    };
    let winner = &candidates[0];
    if winner["path"]
        .as_array()
        .is_none_or(|path| !path.is_empty())
    {
        return Ok(result);
    }
    let descriptor = request["declarations"]
        .as_array()
        .and_then(|d| d.iter().find(|d| d["id"] == winner["id"]))
        .ok_or("missing resolved declaration")?;
    if let Some(applied) = apply_member(request, descriptor)? {
        result["value"]["applied"] = applied;
    }
    Ok(result)
}

pub(crate) fn apply_member(
    request: &Value,
    descriptor: &Value,
) -> Result<Option<Value>, crate::CoreError> {
    let declaration = crate::context::with(|c| {
        c.catalog
            .borrow()
            .declarations
            .get(
                &descriptor["declaration"]
                    .as_u64()
                    .ok_or("missing declaration handle")?,
            )?
            .ok_or(crate::CoreError::Invalid(
                "unknown resolved declaration".into(),
            ))
    })?;
    let application = &declaration["application"];
    if !application.is_object() {
        return Ok(None);
    }
    let mut semantics =
        json!({"left":request["left"],"null":request["null"],"known":request["known"]});
    semantics["method"] = json!("application");
    semantics["domain"] = declaration["domain"].clone();
    semantics["result"] = declaration["result"].clone();
    for key in ["formula", "identity"] {
        semantics[key] = application[key].clone()
    }
    for key in ["dimension", "domain_chain", "builtins"] {
        semantics[key] = request["application"][key].clone()
    }
    semantics["projection"] = request["application"]["projection"].clone();
    semantics["lifted"] = descriptor["lifted"].clone();
    semantics["catalog_member"] = descriptor["catalog_member"].clone();
    let applied = crate::lowering::apply(
        &json!({"semantics":semantics,"receiver":request["receiver_metric"],"fact":request["application"]["fact"],
        "project":declaration["project"],"value":application["value"],"domain":application["domain"],"internal":application["internal"],"name":declaration["name"],
        "source_type":application["source_type"],"graph":application["graph"],"projection":request["application"]["projection_fields"]}),
    )?;
    Ok(Some(applied))
}

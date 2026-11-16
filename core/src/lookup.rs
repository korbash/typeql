//! Resolve the current file-scope candidate list; application is owned.
//! Each lookup supplies current imports and immutable selected declarations.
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
        formula: crate::storage::CellFormula,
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
    declarations: impl FnOnce() -> Result<(Value, Vec<Value>, crate::storage::CellFormula), crate::CoreError>,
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
    let (response, candidates, formula) = declarations()?;
    let selected = response["value"]["candidates"]
        .as_array()
        .ok_or("missing member candidates")?;
    if selected.len() > 1 {
        return Err(format!("ambiguous metric {name}").into());
    }
    if let Some(selected)=selected.first() {
        let descriptor=candidates.iter().find(|v|v["id"]==selected["id"]).ok_or("missing member candidate")?.clone();
        return Ok(Member::Declaration {descriptor,selected:selected.clone(),formula});
    }
    let hidden = false;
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
    crate::set_requests::evaluate(request)
}

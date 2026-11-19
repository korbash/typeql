//! Resolve the current file-scope candidate list; application is owned.
//! Each lookup supplies current imports and immutable selected declarations.
use serde_json::Value;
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
    Declaration {
        formula: crate::storage::CellFormula,
    },
    Operation {
        hidden: bool,
    },
}
pub(crate) struct MemberQuery<'a> {
    pub name: &'a str,
    pub access: Option<&'a str>,
    pub receiver: &'a crate::catalog::Metric,
    pub body: &'a Value,
}
/// Select once, before lowering. Inspector and expression construction consume
/// the same decision; domain selection is fixed before lowering.
pub(crate) fn member(
    query: MemberQuery<'_>,
    declarations: impl FnOnce() -> Result<crate::semantic_plan::saved::Selection, crate::CoreError>,
) -> Result<Member, crate::CoreError> {
    let MemberQuery {
        name,
        access,
        receiver,
        body,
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
    let selection = declarations()?;
    if let Some(condition) = selection.formula.literals["lookup"].get("condition") {
        let condition: crate::semantic_plan::saved::SelectionCondition =
            serde_json::from_value(condition.clone())
                .map_err(|error| crate::CoreError::Internal(error.to_string()))?;
        return Err(condition.message().into());
    }
    if matches!(selection.response, crate::dimensions::Ranking::Lookup(candidates) if !candidates.is_empty()) {
        return Ok(Member::Declaration { formula: selection.formula });
    }
    let hidden = false;
    if access == Some("fields") {
        return Err(format!("no metric {name} in scope").into());
    }
    Ok(Member::Operation { hidden })
}

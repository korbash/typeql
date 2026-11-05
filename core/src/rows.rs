//! Whole-record transformations over registered metric handles.
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
type Result<T> = std::result::Result<T, crate::CoreError>;
fn collect(id: &Value, seen: &mut HashSet<u64>, out: &mut Vec<Value>) -> Result<()> {
    if !seen.insert(id.as_u64().ok_or("invalid row metric")?) {
        return Ok(());
    }
    let metric = crate::catalog::metric(id)?;
    for field in metric["fields"]
        .as_object()
        .into_iter()
        .flatten()
        .chain(metric["semantic_fields"].as_object().into_iter().flatten())
    {
        collect(field.1, seen, out)?;
    }
    out.push(metric);
    Ok(())
}
pub(crate) fn refine(request: &Value) -> Result<Value> {
    let mut records = Vec::new();
    collect(&request["metric"], &mut HashSet::new(), &mut records)?;
    let scalar_roots: Vec<_> = records
        .iter()
        .filter(|m| m["shape"] == "scalar")
        .map(|m| m["formula"].clone())
        .collect();
    let keys = crate::arena::keys(&scalar_roots)?;
    let mut keys = keys.into_iter();
    let mut semantics = request["semantics"].clone();
    semantics["metrics"]=json!(records.iter().map(|m|json!({"id":m["id"],"shape":m["shape"],"type":m["type"],"nullable":m["nullable"],"key":if m["shape"]=="scalar"{keys.next().unwrap()}else{Value::Null}})).collect::<Vec<_>>());
    semantics["refinements"] = request["refinements"].clone();
    let updates = crate::set_requests::evaluate(&semantics)?;
    let updates = &updates["value"];
    let mut replacements = HashMap::<u64, Value>::new();
    let mut changed = Vec::new();
    for mut metric in records {
        let old = metric["id"].as_u64().unwrap();
        let mut dirty = false;
        for name in ["fields", "semantic_fields"] {
            for (_, id) in metric[name].as_object_mut().into_iter().flatten() {
                if let Some(replacement) = replacements.get(&id.as_u64().unwrap()) {
                    *id = replacement.clone();
                    dirty = true;
                }
            }
        }
        for id in metric["ordered_fields"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if let Some(replacement) = replacements.get(&id.as_u64().unwrap()) {
                *id = replacement.clone();
            }
        }
        let update = &updates[old.to_string()];
        let mut scalar = semantics.clone();
        scalar["method"] = json!("scalar_result");
        scalar["left"] = metric["returns"].clone();
        if update.is_object() {
            scalar["left"] = update["type"].clone();
            scalar["add_null"] = update["nullable"].clone();
            dirty = true;
        }
        if !dirty {
            continue;
        }
        let normalized = crate::set_requests::evaluate(&scalar)?;
        scalar["left"] = normalized["value"]["returns"].clone();
        let parent_ids = metric["parents"].as_array().cloned().unwrap_or_default();
        metric["explicit_returns"] = json!(true);
        metric["nullable"] = normalized["value"]["nullable"].clone();
        let mut response = crate::metric_create::evaluate(
            &json!({"scalar":scalar,"expression":metric["expression"],"formula":metric["formula"],"metric":metric}),
        )?;
        response["parents"] = json!(parent_ids);
        response["shape"] = metric["shape"].clone();
        response["fields"] = metric["fields"].clone();
        response["ordered_fields"] = metric["ordered_fields"].clone();
        response["semantic_fields"] = metric["semantic_fields"].clone();
        replacements.insert(old, response["id"].clone());
        changed.push(json!({"original":old,"metric":response}));
    }
    Ok(
        json!({"root":replacements.get(&request["metric"].as_u64().unwrap()).unwrap_or(&request["metric"]),"changed":changed}),
    )
}
pub(crate) fn union_schema(request: &Value) -> Result<Value> {
    let mut branches = Vec::new();
    let mut inputs = Vec::new();
    let mut plans = HashSet::new();
    let mut project = None;
    for id in request["metrics"].as_array().into_iter().flatten() {
        let row = crate::catalog::metric(id)?;
        if row["shape"] != "row" || !row["plan"].is_u64() {
            return Err("row one_of requires materialized row alternatives".into());
        }
        if project.as_ref().is_some_and(|p| p != &row["project_id"]) {
            return Err("one_of alternatives must belong to one project".into());
        }
        project = Some(row["project_id"].clone());
        if !plans.insert(row["plan"].as_u64().unwrap()) {
            continue;
        }
        inputs.push(id.clone());
        let mut fields = Vec::new();
        for field in row["ordered_fields"].as_array().into_iter().flatten() {
            let m = crate::catalog::metric(field)?;
            fields.push(json!({"name":m["name"],"type":m["type"],"nullable":m["nullable"],"unique":m["unique"],"doc":m["doc"]}));
        }
        branches.push(fields);
    }
    let mut semantics = request["semantics"].clone();
    semantics["branches"] = json!(branches);
    let mut response = crate::set_requests::evaluate(&semantics)?;
    response["value"] = json!({"fields":response["value"],"inputs":inputs});
    Ok(response)
}

#[derive(serde::Deserialize)]
struct RowView {
    receiver: u64,
    result: u64,
    name: String,
    receiver_type: String,
    #[serde(default)]
    row_fields: bool,
    #[serde(default)]
    public_fields: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    assigned: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    rename: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    drop: Vec<String>,
    #[serde(default)]
    masked: std::collections::BTreeMap<String, bool>,
    imported: Option<std::collections::BTreeMap<String, bool>>,
    #[serde(default)]
    conditions: Vec<RowCondition>,
}
#[derive(serde::Deserialize)]
struct RowCondition {
    member_of: Option<String>,
    #[serde(default)]
    same_receiver: bool,
}
/// Derive the result interface independently of Lua's lexical visibility.
pub(crate) fn view(request: &Value) -> Result<Value> {
    let r: RowView = serde_json::from_value(request.clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid row view: {e}")))?;
    let previous = crate::catalog::metric(&json!(r.receiver))?;
    let result = crate::catalog::metric(&json!(r.result))?;
    let fields: std::collections::BTreeSet<_> = result["fields"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(n, _)| n.clone())
        .collect();
    let mut hints = std::collections::BTreeMap::new();
    if matches!(
        r.name.as_str(),
        "assign" | "alias" | "drop" | "rename" | "select"
    ) {
        for name in fields.iter().chain(
            result["semantic_fields"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(n, _)| n),
        ) {
            if previous["fields"].get(name).is_some()
                || previous["semantic_fields"].get(name).is_some()
            {
                if let Some(t) = r.public_fields.get(name) {
                    hints.insert(name.clone(), t.clone());
                }
            }
        }
        if r.name == "rename" {
            for (old, new) in &r.rename {
                if let Some(t) = r.public_fields.get(old) {
                    hints.insert(new.clone(), t.clone());
                }
            }
        }
        if matches!(r.name.as_str(), "assign" | "alias") {
            hints.extend(r.assigned);
        }
    }
    let action = if r.row_fields && !matches!(r.name.as_str(), "filter" | "named") {
        match r.name.as_str() {
            "assign" | "rename" | "drop" | "select" => "local",
            "alias" | "nest" | "describe" | "materialized_as" => "inherit",
            _ => "infer",
        }
    } else {
        "view"
    };
    let mut masked = r.masked;
    if action == "local" {
        if r.name == "rename" {
            for old in r.rename.keys() {
                masked.insert(old.clone(), true);
            }
        }
        if r.name == "drop" {
            for name in r.drop {
                masked.insert(name, true);
            }
        }
        for name in &fields {
            masked.remove(name);
        }
    }
    let imported = r.imported.map(|_| {
        fields
            .iter()
            .map(|n| (n.clone(), true))
            .collect::<std::collections::BTreeMap<_, _>>()
    });
    let mut dtype = r.receiver_type;
    let mut filtered = false;
    if r.name == "filter" {
        crate::context::with_sets(|e| {
            for c in &r.conditions {
                if c.same_receiver {
                    if let Some(t) = &c.member_of {
                        dtype = e.combine("intersection", &dtype, t)?;
                        continue;
                    }
                }
                filtered = true;
            }
            Ok(())
        })?;
    }
    let types = crate::set_requests::evaluate(&json!({"method":"union","left":dtype,"right":"0"}))?;
    Ok(
        json!({"types":types,"action":action,"hints":hints,"masked":masked,"imported":imported,"type":dtype,"filtered":filtered}),
    )
}

#[derive(serde::Deserialize)]
struct GroupBranch {
    flags: std::collections::BTreeMap<String, u64>,
}
fn grouping_request(source: &Value, semantics: &Value) -> Result<Value> {
    fn add(source: &Value, sources: &mut Vec<Value>, plans: &mut HashSet<u64>) -> Result<usize> {
        if source.is_null() {
            return Ok(0);
        }
        let mut source = source.clone();
        if source["tag"] == "plan" {
            let id = source["id"].as_u64().ok_or("missing grouping plan")?;
            if !plans.insert(id) {
                return Err("cyclic grouping source".into());
            }
            source = crate::context::with(|c| c.catalog.borrow().plans.get(&id))?
                .ok_or_else(|| "unknown grouping plan".to_owned())
                .map_err(crate::CoreError::Invalid)
                .and_then(|p| {
                    serde_json::to_value(p).map_err(|e| crate::CoreError::Invalid(e.to_string()))
                })?;
            if let Some(input) = source["input"].as_u64() {
                source["input"] = json!({"tag":"plan","id":input});
            }
        }
        let id = sources.len() + 1;
        sources.push(json!({"tag":source["tag"]}));
        if !source["input"].is_null() {
            sources[id - 1]["input"] = json!(add(&source["input"], sources, plans)?);
        }
        let mut dimensions = Vec::new();
        for (index, expression) in source["dimensions"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let handle = source["dimension_metrics"][index]
                .as_u64()
                .ok_or("missing grouping metric handle")?;
            let m = crate::catalog::metric_data(handle)?;
            let n = crate::arena::node(
                expression.as_u64().ok_or("invalid grouping expression")? as usize
            )?;
            dimensions.push(json!({"id":crate::arena::keys(std::slice::from_ref(expression))?[0],"type":m.returns,"tag":n["tag"]}));
        }
        sources[id - 1]["dimensions"] = json!(dimensions);
        Ok(id)
    }
    let mut sources = Vec::new();
    let root = add(source, &mut sources, &mut HashSet::new())?;
    let mut request = semantics.clone();
    request["method"] = json!("group_branches");
    request["source"] = json!(root);
    request["sources"] = json!(sources);
    request["unit"] = semantics["builtins"]["Unit"].clone();
    Ok(request)
}
pub(crate) fn grouping(request: &Value) -> Result<Value> {
    crate::set_requests::evaluate(&request["semantics"])?;
    let branches = crate::set_requests::evaluate(&grouping_request(
        &request["source"],
        &request["semantics"],
    )?)?;
    let mut domain = "0".to_owned();
    crate::context::with_sets(|e| {
        for b in branches["value"].as_array().into_iter().flatten() {
            domain = e.combine(
                "union",
                &domain,
                b["type"].as_str().ok_or("missing branch type")?,
            )?;
        }
        Ok(())
    })?;
    let domain =
        crate::set_requests::evaluate(&json!({"method":"union","left":domain,"right":"0"}))?;
    Ok(json!({"branches":branches,"domain":domain}))
}
#[derive(serde::Deserialize)]
struct GroupProjection {
    receiver: u64,
    path: Vec<String>,
    semantics: Value,
}
pub(crate) fn project_group(request: &Value) -> Result<Value> {
    let r: GroupProjection = serde_json::from_value(request.clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid group projection: {e}")))?;
    let receiver = crate::catalog::metric(&json!(r.receiver))?;
    let source = &receiver["source_data"];
    crate::set_requests::evaluate(&r.semantics)?;
    if source["tag"] != "group" || r.path.is_empty() {
        return Ok(Value::Null);
    }
    let grouped = crate::set_requests::evaluate(&grouping_request(source, &r.semantics)?)?;
    let branches: Vec<GroupBranch> = serde_json::from_value(grouped["value"].clone())
        .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
    let dimensions: Vec<u64> = serde_json::from_value(source["dimension_metrics"].clone())
        .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
    let mut target = "0".to_owned();
    let mut cases = Vec::new();
    let mut parents = vec![r.receiver];
    let null = r.semantics["null"]
        .as_str()
        .ok_or("missing null dimension")?;
    let mut direct = None;
    for branch in branches {
        let mut indices: Vec<_> = (0..dimensions.len())
            .filter(|i| branch.flags.get(&format!("__typeql_grouping_{}", i + 1)) != Some(&1))
            .collect();
        for side in &r.path {
            if indices.len() < 2 {
                indices.clear();
                break;
            }
            match side.as_str() {
                "right" => indices = vec![*indices.last().unwrap()],
                _ => {
                    indices.pop();
                }
            }
        }
        if indices.len() != 1 {
            continue;
        }
        let metric = crate::catalog::metric_data(dimensions[indices[0]])?;
        let value = metric.expression.ok_or("missing grouping formula")?;
        let mut condition = None;
        for (index, dimension) in dimensions.iter().enumerate() {
            if let Some(flag) = branch
                .flags
                .get(&format!("__typeql_grouping_{}", index + 1))
            {
                let d = crate::catalog::metric_data(*dimension)?;
                let node = crate::arena::node(d.expression.ok_or("missing cube formula")?)?;
                if node["tag"] != "cube" {
                    return Err("grouping flag requires a cube key".into());
                }
                let grouping =
                    crate::arena::put(json!({"tag":"grouping_flag","value":node["value"]}))?;
                let literal = crate::arena::put(json!({"tag":"literal","value":flag}))?;
                let check = crate::arena::put(
                    json!({"tag":"compare","operator":"=","left":grouping,"right":literal}),
                )?;
                condition = Some(if let Some(previous) = condition {
                    crate::arena::put(
                        json!({"tag":"boolean","operator":"AND","left":previous,"right":check}),
                    )?
                } else {
                    check
                });
            }
        }
        crate::context::with_sets(|e| {
            let negated = e.negate(null)?;
            let nonnull = e.combine("intersection", &metric.returns, &negated)?;
            target = e.combine("union", &target, &nonnull)?;
            Ok(())
        })?;
        parents.push(metric.id);
        if let Some(condition) = condition {
            cases.push(json!({"when":condition,"then_value":value}));
        } else {
            direct = Some(value);
            break;
        }
    }
    if direct.is_none() && cases.is_empty() {
        return Ok(Value::Null);
    }
    let expression = if let Some(value) = direct {
        value
    } else {
        target = crate::context::with_sets(|e| e.combine("union", &target, null))?;
        let fallback = crate::arena::put(json!({"tag":"null"}))?;
        crate::arena::put(json!({"tag":"case","branches":cases,"default":fallback}))?
    };
    let mut scalar = r.semantics.clone();
    scalar["method"] = json!("scalar_result");
    scalar["left"] = json!(target);
    let mut result = crate::metric_create::evaluate(
        &json!({"scalar":scalar,"expression":expression,"formula":expression,
        "metric":{"shape":"scalar","source":receiver["source"],"source_data":source,"explicit_returns":true,"parents":parents}}),
    )?;
    result["parents"] = json!(parents);
    Ok(result)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum FieldOperation {
    Rename,
    Drop,
    Select,
}
#[derive(serde::Deserialize)]
struct FieldSelection {
    receiver: u64,
    name: FieldOperation,
    #[serde(default)]
    mapping: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    names: Vec<String>,
}
pub(crate) fn select_fields(request: &Value) -> Result<Value> {
    let r: FieldSelection = serde_json::from_value(request.clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid field selection: {e}")))?;
    let receiver = crate::catalog::metric_data(r.receiver)?;
    let mut out = Vec::new();
    match r.name {
        FieldOperation::Select => {
            for name in r.names {
                let id = receiver.fields.get(&name).ok_or_else(|| {
                    crate::CoreError::Invalid(format!("select references absent field {name}"))
                })?;
                let field = crate::catalog::metric_data(*id)?;
                out.push(json!({"name":name,"handle":id,"doc":field.doc}));
            }
        }
        FieldOperation::Rename | FieldOperation::Drop => {
            let removed: HashSet<_> = r.names.into_iter().collect();
            let mut seen = HashSet::new();
            for id in receiver.ordered_fields.clone() {
                let field = crate::catalog::metric_data(id)?;
                let old = field.name.clone().ok_or("row field has no name")?;
                if matches!(r.name, FieldOperation::Drop) && removed.contains(&old) {
                    continue;
                }
                let name = if matches!(r.name, FieldOperation::Rename) {
                    r.mapping.get(&old).unwrap_or(&old).clone()
                } else {
                    old
                };
                if !seen.insert(name.clone()) {
                    return Err(format!("rename creates duplicate field {name}").into());
                }
                out.push(json!({"name":name,"handle":id,"doc":field.doc}));
            }
        }
    }
    Ok(json!(out))
}

/// Public row fields exclude storage columns already owned by a semantic member.
pub(crate) fn members(request: &Value) -> Result<Value> {
    let receiver = crate::catalog::metric_data(
        request["receiver"]
            .as_u64()
            .ok_or("missing member receiver")?,
    )?;
    fn key(metric: &crate::catalog::Metric) -> Result<String> {
        match metric.expression {
            Some(id) => Ok(crate::arena::keys(&[json!(id)])?[0]
                .as_str()
                .unwrap()
                .into()),
            None => Ok("nil".into()),
        }
    }
    fn owned(
        id: u64,
        owner: &str,
        keys: &mut std::collections::HashMap<String, std::collections::HashSet<String>>,
        seen: &mut std::collections::HashSet<u64>,
    ) -> Result<()> {
        if !seen.insert(id) {
            return Ok(());
        }
        let metric = crate::catalog::metric_data(id)?;
        if metric.shape == crate::catalog::MetricShape::Scalar {
            keys.entry(key(&metric)?).or_default().insert(owner.into());
        } else {
            for id in metric.ordered_fields.clone() {
                owned(id, owner, keys, seen)?;
            }
        }
        Ok(())
    }
    let mut owners = std::collections::HashMap::new();
    for (name, id) in &receiver.semantic_fields {
        owned(
            *id,
            name,
            &mut owners,
            &mut std::collections::HashSet::new(),
        )?;
    }
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in &receiver.ordered_fields {
        let field = crate::catalog::metric_data(*id)?;
        let name = field.name.as_deref().unwrap_or("");
        let hidden = owners
            .get(&key(&field)?)
            .is_some_and(|owners| owners.iter().any(|owner| owner != name));
        if !field.unused && !hidden {
            result.push(json!({"name":name,"metric":id,"description":field.doc}));
            seen.insert(name.to_owned());
        }
    }
    for (name, id) in receiver.semantic_fields.clone() {
        if seen.insert(name.clone()) {
            let field = crate::catalog::metric_data(id)?;
            result.push(json!({"name":name,"metric":id,"description":field.doc}));
        }
    }
    Ok(json!(result))
}

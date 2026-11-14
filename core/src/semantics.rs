//! Formula result typing and projection rules for the dimension front end.
use crate::sets::{Component, Engine, Node};
use serde_json::{json, Value};
fn eq(e: &mut Engine, a: &str, b: &str) -> Result<bool, crate::CoreError> {
    Ok(e.subtype(a, b)? && e.subtype(b, a)?)
}
fn clean(e: &mut Engine, t: &str, null: &str) -> Result<String, crate::CoreError> {
    crate::set_ops::nonnull(e, t, null)
}
pub(crate) struct BinaryType<'a> {
    pub operator: Option<crate::formula::Operator>,
    pub left: &'a str,
    pub right: &'a str,
    pub integer: &'a str,
    pub null: &'a str,
    /// None means a typed operand; Some records a literal's integrality.
    pub left_literal_integral: Option<bool>,
    pub right_literal_integral: Option<bool>,
    pub nullable: bool,
}
/// Native requests and saved formula evaluation use this one set-semantic body.
pub(crate) fn binary_type(
    e: &mut Engine,
    request: BinaryType<'_>,
) -> Result<Option<String>, crate::CoreError> {
    use crate::formula::Operator;
    let a = clean(e, request.left, request.null)?;
    let b = clean(e, request.right, request.null)?;
    let integral =
        |e: &mut Engine, t: &str, literal: Option<bool>| -> Result<bool, crate::CoreError> {
            match literal {
                Some(value) => Ok(value),
                None => e.subtype(t, request.integer),
            }
        };
    if matches!(
        request.operator,
        Some(Operator::Add | Operator::Subtract | Operator::Multiply)
    ) && integral(e, &a, request.left_literal_integral)?
        && integral(e, &b, request.right_literal_integral)?
    {
        Ok(Some(if request.nullable {
            e.combine("union", request.integer, request.null)?
        } else {
            request.integer.into()
        }))
    } else {
        Ok(None)
    }
}
#[derive(serde::Serialize)]
pub(crate) struct ScalarType {
    #[serde(rename = "type")]
    pub dtype: String,
    pub returns: String,
    pub nullable: bool,
}
pub(crate) fn scalar_type(
    e: &mut Engine,
    t: &str,
    null: &str,
    add_null: bool,
) -> Result<ScalarType, crate::CoreError> {
    let nullable = !e.disjoint(t, null)? || add_null;
    let value = clean(e, t, null)?;
    let dtype = if e.is_empty(&value)? {
        null.into()
    } else {
        value
    };
    let returns = if add_null {
        e.combine("union", t, null)?
    } else {
        t.into()
    };
    Ok(ScalarType {
        dtype,
        returns,
        nullable,
    })
}
fn finite(e: &mut Engine, t: &str, null: &str) -> Result<bool, crate::CoreError> {
    let n = e.node(t)?;
    if n.tag == "literal" || eq(e, t, null)? {
        return Ok(true);
    }
    if n.tag != "union" {
        return Ok(false);
    }
    for p in &n.parts {
        if !finite(e, p, null)? {
            return Ok(false);
        }
    }
    Ok(true)
}
fn named_path(
    e: &mut Engine,
    t: &str,
    name: &str,
    null: &str,
) -> Result<Option<Vec<String>>, crate::CoreError> {
    let n = e.node(t)?;
    if !n.fields.is_empty() {
        return Ok(n
            .fields
            .clone()
            .into_iter()
            .find(|v| v.name == name)
            .map(|v| v.path));
    }
    if n.tag != "union" {
        return Ok(None);
    }
    let mut path = None;
    for part in &n.parts {
        if e.subtype(part, null)? {
            continue;
        }
        let value = named_path(e, part, name, null)?;
        if value.is_none() || path.is_some() && path != value {
            return Ok(None);
        }
        path = value;
    }
    Ok(path)
}
fn component(
    e: &mut Engine,
    t: &str,
    side: &str,
    internal: bool,
    null: &str,
) -> Result<Option<String>, crate::CoreError> {
    let n = e.node(t)?;
    if n.tag == "product" && (internal || n.fields.is_empty()) {
        return Ok(Some(if side == "left" {
            n.left.clone()
        } else {
            n.right.clone()
        }));
    }
    if e.subtype(t, null)? {
        return Ok(Some(null.into()));
    }
    if n.tag != "union" {
        return Ok(None);
    }
    let mut result = String::from("0");
    for part in &n.parts {
        let Some(value) = component(e, part, side, internal, null)? else {
            return Ok(None);
        };
        result = e.combine("union", &result, &value)?;
    }
    Ok(Some(result))
}
pub(crate) fn evaluate(e: &mut Engine, r: &Value) -> Result<Value, crate::CoreError> {
    let t = r["left"].as_str().unwrap_or("0");
    let null = r["null"].as_str().unwrap_or("");
    let method = r["method"].as_str().unwrap_or("");
    match method {
        "catalog_validate" => {
            let mut scalars = null.to_owned();
            for name in ["String", "Number", "Bool"] {
                scalars = e.combine(
                    "union",
                    &scalars,
                    r["builtins"][name]
                        .as_str()
                        .ok_or("missing catalog carrier")?,
                )?;
            }
            for field in r["fields"].as_array().ok_or("missing catalog fields")? {
                let dtype = field["type"].as_str().ok_or("missing catalog field type")?;
                if e.subtype(dtype, &scalars)? {
                    for row in r["rows"].as_array().ok_or("missing catalog rows")? {
                        let name = field["name"].as_str().ok_or("missing catalog field name")?;
                        let value = &row[name];
                        let accepted = crate::membership::analyze(
                            e,
                            &json!({"method":"accepts_literal","left":dtype,"value":value,"null":null,"builtins":r["builtins"]}),
                        )?;
                        if accepted != true {
                            return Err(format!(
                                "catalog value does not belong to {}: {name}={value}",
                                e.node(dtype)?.name
                            )
                            .into());
                        }
                    }
                }
            }
            Ok(json!(true))
        }
        "defined_type" => {
            let unit = r["unit"].as_str().ok_or("missing Unit type")?;
            Ok(json!(if e.subtype(t, null)? {
                null.to_owned()
            } else if !e.disjoint(t, null)? {
                e.combine("union", unit, null)?
            } else {
                unit.to_owned()
            }))
        }
        "group_key_type" => {
            let expression = r["expression"]
                .as_u64()
                .ok_or("missing group key formula")? as usize;
            let cube = crate::context::with(|c| {
                c.arena.borrow().get(expression).map(|n| n.tag() == "cube")
            })?;
            Ok(json!(if cube {
                e.combine("union", t, null)?
            } else {
                t.to_owned()
            }))
        }
        "aligned_type" => {
            let value = clean(e, t, null)?;
            Ok(json!(if r["nullable"] == true {
                e.combine("union", &value, null)?
            } else {
                value
            }))
        }
        "identity_reference" => {
            let target = r["right"].as_str().ok_or("missing identity domain")?;
            let left = clean(e, t, null)?;
            let right = clean(e, target, null)?;
            if !eq(e, &left, &right)? {
                return Ok(json!(false));
            }
            let metric = crate::catalog::metric_data(
                r["metric"].as_u64().ok_or("missing identity metric")?,
            )?;
            let value = metric
                .formula
                .or(metric.expression)
                .ok_or("missing identity formula")?;
            let key = crate::arena::keys(&[json!(value)])?[0].clone();
            if let Some(id) = r["fact"].as_u64() {
                let fact = crate::catalog::metric_data(id)?;
                if let Some(id) = fact.formula.or(fact.expression) {
                    if crate::arena::keys(&[json!(id)])?[0] == key {
                        return Ok(json!(true));
                    }
                }
            }
            let source = crate::context::with(|c| {
                let catalog = c.catalog.borrow();
                let mut id = metric.source_id;
                let mut seen = std::collections::HashSet::new();
                loop {
                    if !seen.insert(id) {
                        return Err(crate::CoreError::Invalid("cyclic identity source".into()));
                    }
                    let record = catalog.sources.get(id)?;
                    if record.data.tag == "project"
                        || record.data.dependency_tag.as_deref() == Some("project")
                    {
                        if let Some(input) = record.input {
                            id = input;
                            continue;
                        }
                    }
                    return Ok(record.data.clone());
                }
            })?;
            if source.tag == "group" && source.dimensions.len() == 1 {
                let formula = if let Some(id) = source.dimension_metrics.first() {
                    let dimension = crate::catalog::metric_data(*id)?;
                    dimension.formula.or(dimension.expression)
                } else {
                    source.dimensions.first().copied()
                };
                if let Some(id) = formula {
                    return Ok(json!(crate::arena::keys(&[json!(id)])?[0] == key));
                }
            }
            Ok(json!(false))
        }
        "finite_values" => {
            if r["set_operation"] == "product" {
                return Ok(json!({"action":"cross"}));
            }
            let mut values = std::collections::BTreeMap::new();
            let mut kind = None;
            let mut valid = if r["set_operation"] == "intersection" {
                collect_literals(
                    e,
                    r["candidate_left"]
                        .as_str()
                        .ok_or("missing finite operand")?,
                    &mut values,
                    &mut kind,
                )?
            } else {
                collect_literals(e, t, &mut values, &mut kind)?
            };
            if !valid && r["set_operation"] == "intersection" {
                values.clear();
                kind = None;
                valid = collect_literals(
                    e,
                    r["candidate_right"]
                        .as_str()
                        .ok_or("missing finite operand")?,
                    &mut values,
                    &mut kind,
                )?;
            }
            if !valid {
                return Ok(Value::Null);
            }
            let kind = kind
                .or_else(|| r["element_type"].as_str().map(str::to_owned))
                .unwrap_or_else(|| r["string"].as_str().unwrap_or("").into());
            let mut rows = Vec::new();
            for (key, value) in values {
                if e.subtype(&key, t)? {
                    rows.push(value);
                }
            }
            rows.sort_by_key(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            });
            Ok(json!({"action":"values","type":kind,"values":rows}))
        }

        "literal" => {
            let key = crate::membership::literal(e, &r["value"], t)?;
            Ok(json!({"type":key,"reference":"new"}))
        }
        "refine_metrics" => {
            let mut updates = serde_json::Map::new();
            for metric in r["metrics"].as_array().into_iter().flatten() {
                if metric["shape"] != "scalar" {
                    continue;
                }
                let mut t = metric["type"]
                    .as_str()
                    .ok_or("missing refinement dimension")?
                    .to_owned();
                let mut nullable = metric["nullable"] == true;
                let mut changed = false;
                for constraint in r["refinements"].as_array().into_iter().flatten() {
                    if constraint["target"] != metric["key"] {
                        continue;
                    }
                    let target = constraint["type"]
                        .as_str()
                        .ok_or("missing narrowing dimension")?;
                    let next = if e.subtype(target, &t)? {
                        target.to_owned()
                    } else {
                        e.combine("intersection", &t, target)?
                    };
                    if !e.is_empty(&next)? {
                        t = next;
                        nullable &= constraint["preserve_null"] != false;
                        changed = true;
                    }
                }
                if changed {
                    updates.insert(
                        metric["id"].to_string(),
                        json!({"type":t,"nullable":nullable}),
                    );
                }
            }
            Ok(Value::Object(updates))
        }
        "merge_metric" => {
            let other = r["right"].as_str().ok_or("missing metric result")?;
            let a = storage_kind(e, t)?;
            let b = storage_kind(e, other)?;
            if r["mode"] == "case" && a != "null" && b != "null" && a != b {
                return Err("tq.case has incompatible result dimensions".into());
            }
            let key = e.combine("union", t, other)?;
            Ok(json!({"type":key}))
        }
        "configure_storage" => {
            let kind = if let Some(kind) = r["kind"].as_str() {
                kind.to_owned()
            } else {
                storage_kind(
                    e,
                    r["right"]
                        .as_str()
                        .ok_or("missing storage representation")?,
                )?
            };
            std::rc::Rc::make_mut(e.nodes.get_mut(t)?.ok_or("unknown storage dimension")?)
                .storage = kind;
            Ok(json!(true))
        }
        "row_union_schema" => {
            let branches = r["branches"].as_array().ok_or("missing union branches")?;
            let mut names = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for branch in branches {
                for field in branch.as_array().into_iter().flatten() {
                    let name = field["name"].as_str().ok_or("missing union field")?;
                    if seen.insert(name.to_owned()) {
                        names.push(name.to_owned());
                    }
                }
            }
            let mut out = Vec::new();
            for name in names {
                let mut result = String::from("0");
                let mut nullable = false;
                let mut unique = true;
                let mut doc = Value::Null;
                for branch in branches {
                    let field = branch
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|f| f["name"] == name);
                    if let Some(field) = field {
                        result = e.combine(
                            "union",
                            &result,
                            field["type"].as_str().ok_or("missing union type")?,
                        )?;
                        nullable |= field["nullable"] == true;
                        unique &= field["unique"] == true;
                        if doc.is_null() {
                            doc = field["doc"].clone();
                        }
                    } else {
                        nullable = true;
                        unique = false;
                    }
                }
                out.push(json!({"name":name,"type":result,"nullable":nullable,"unique":unique,"doc":doc}));
            }
            Ok(json!(out))
        }
        "storage" => {
            let kind = storage_kind(e, t)?;
            Ok(json!({"kind":kind,"capabilities":storage_capabilities(e,t,&kind)?}))
        }
        "scalar_result" => Ok(json!(scalar_type(e, t, null, r["add_null"] == true)?)),
        "application" | "application_result" => {
            let domain = r["domain"].as_str().ok_or("missing metric domain")?;
            let result = r["result"].as_str().ok_or("missing metric result")?;
            let nonnull = clean(e, t, null)?;
            let full = e.subtype(&nonnull, domain)?;
            let nullable = !e.disjoint(t, null)?;
            let same = r["domain_chain"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| v.as_str() == Some(domain));
            let action = if e.disjoint(&nonnull, domain)? {
                "null"
            } else if r["lifted"] == true {
                "lifted"
            } else if r["formula"] == true
                && r["dimension"] == true
                && same
                && (r["internal_field"] == true
                    || r["catalog_member"] == true && r["public_field"] == true)
            {
                "local_formula"
            } else if r["formula"] == true {
                "pullback"
            } else if r["projection"] == true && same {
                "projection"
            } else if r["dimension"] == true && same && r["internal_field"] == true {
                "local"
            } else if r["identity"] == true {
                "identity"
            } else {
                "property"
            };
            let mut returns = result.to_owned();
            if r["identity"] != true {
                if let Some(inferred) = r["inferred"].as_str() {
                    if e.subtype(inferred, result)? {
                        returns = inferred.into();
                    }
                }
            }
            if !full || nullable {
                returns = e.combine("union", &returns, null)?;
            }
            if action == "null" { returns = null.into(); }
            Ok(
                json!({"action":action,"type":returns,"identity_input":r["dimension"]==true&&!same,
                "guard_domain":!full&&r["lifted"]!=true,"guard_null":r["formula"]==true&&nullable}),
            )
        }
        "fact_equal" => Ok(json!(
            e.carrier(t)? == e.carrier(r["right"].as_str().ok_or("missing fact type")?)?
                && r["value"] == r["other_value"]
        )),
        "named_path" => Ok(json!(named_path(
            e,
            t,
            r["name"].as_str().unwrap_or(""),
            null
        )?)),
        "component" => Ok(json!(component(
            e,
            t,
            r["name"].as_str().unwrap_or(""),
            r["internal"] == true,
            null
        )?)),
        "cast_type" => {
            let target = r["right"].as_str().ok_or("missing cast target")?;
            let source_kind = storage_kind(e, t)?;
            let target_kind = storage_kind(e, target)?;
            if source_kind != "null"
                && source_kind != "any"
                && target_kind != "any"
                && source_kind != target_kind
            {
                return Err(format!("cannot refine {source_kind} to {target_kind}").into());
            }
            if e.node(target)?.tag == "refinement" && r["declared_parent"] != true {
                let nonnull = clean(e, t, null)?;
                if !e.subtype(&nonnull, target)? {
                    return Err(format!(
                        "as_type cannot prove {}; use a conversion or rounding operation",
                        r["target_name"].as_str().unwrap_or("type")
                    )
                    .into());
                }
            }
            Ok(json!(if e.disjoint(t, null)? {
                target.into()
            } else {
                e.combine("union", target, null)?
            }))
        }
        "public_union" => {
            let other = r["right"].as_str().ok_or("missing union operand")?;
            if !(e.node(t)?.base_union && e.node(other)?.base_union) && t != null && other != null {
                return Err("| accepts base dimensions, products and their unions; use intersection for derived dimensions".into());
            }
            let key = e.combine("union", t, other)?;
            Ok(
                json!({"type":key,"reference":if key==t{"left"}else if key==other{"right"}else{"new"}}),
            )
        }
        "named_product" => {
            if t=="0" {return Ok(json!({"type":t,"reference":"left"}));}
            let fields=r["fields"].as_array().ok_or("missing product fields")?.iter().map(|field|Ok((
                field["name"].as_str().ok_or("missing field name")?.to_owned(),
                field["type"].as_str().ok_or("missing component type")?.to_owned()))).collect::<Result<Vec<_>,crate::CoreError>>()?;
            let key=named_product(e,t,&fields)?;
            Ok(json!({"type":key,"reference":if key==t {"left"}else{"new"}}))
        }
        "operation_type" => {
            let key = r["name"].as_str().unwrap_or("");
            let integer = r["integer"].as_str().unwrap_or("");
            let args: Vec<_> = r["arguments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let mut out = r["temporal_type"].as_str().map(str::to_owned);
            let nonnull = clean(e, t, null)?;
            if matches!(key, "min" | "max" | "lag")
                || key == "sum" && e.subtype(&nonnull, integer)?
            {
                out = Some(clean(e, t, null)?);
                if key == "lag" {
                    out = Some(e.combine("union", out.as_ref().unwrap(), null)?);
                }
            }
            match key {
                "literal" => {
                    out = Some(if r["literal_null"] == true {
                        null.into()
                    } else {
                        r["literal_type"]
                            .as_str()
                            .or(args.first().copied())
                            .unwrap_or(null)
                            .into()
                    })
                }
                "choose" => {
                    out = Some(e.combine(
                        "union",
                        args.first().copied().unwrap_or(null),
                        args.get(1).copied().unwrap_or(null),
                    )?)
                }
                "coalesce" => {
                    let mut value = t.to_owned();
                    for arg in args {
                        if !e.disjoint(&value, null)? {
                            let nonnull = clean(e, &value, null)?;
                            value = e.combine("union", &nonnull, arg)?;
                        }
                    }
                    out = Some(value);
                }
                "map" => {
                    let mut value = String::from("0");
                    for arg in args {
                        value = e.combine("union", &value, arg)?;
                    }
                    out = Some(value);
                }
                _ => {}
            }
            if matches!(key, "choose" | "coalesce" | "map")
                && out
                    .as_ref()
                    .is_some_and(|v| !finite(e, v, null).unwrap_or(false))
            {
                out = None;
            }
            if integer_operation(key,r["precision"].as_f64())
            {
                out = Some(integer.into());
            }
            if r["nullable"] == true {
                if let Some(value) = out {
                    out = Some(e.combine("union", &value, null)?);
                }
            }
            Ok(json!(out))
        }
        "binary_type" => {
            use serde::Deserialize;
            let operator =
                crate::formula::Operator::deserialize(serde::de::value::StrDeserializer::<
                    serde::de::value::Error,
                >::new(
                    r["operator"].as_str().unwrap_or("")
                ))
                .ok();
            let literal = |v: &Value| {
                if v.is_null() {
                    None
                } else {
                    Some(v.as_f64().is_some_and(|v| v.fract() == 0.))
                }
            };
            Ok(json!(binary_type(
                e,
                BinaryType {
                    operator,
                    left: t,
                    right: r["right"].as_str().unwrap_or("0"),
                    integer: r["integer"].as_str().unwrap_or(""),
                    null,
                    left_literal_integral: literal(&r["left_literal"]),
                    right_literal_integral: literal(&r["right_literal"]),
                    nullable: r["nullable"] == true,
                }
            )?))
        }
        _ => Err(format!("unknown dimension semantic operation {method}").into()),
    }
}
fn identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn collect_literals(
    e: &mut Engine,
    t: &str,
    values: &mut std::collections::BTreeMap<String, Value>,
    kind: &mut Option<String>,
) -> Result<bool, crate::CoreError> {
    let n = e.node(t)?;
    if n.tag == "empty" {
        return Ok(true);
    }
    if n.tag == "literal" {
        let carrier = e.carrier(&n.primitive)?;
        if let Some(previous) = kind {
            if !eq(e, previous, &carrier)? {
                return Ok(false);
            }
        }
        *kind = Some(carrier);
        values.insert(n.key.clone(), n.value.clone());
        return Ok(true);
    }
    if n.tag == "union" {
        for part in &n.parts {
            if !collect_literals(e, part, values, kind)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    Ok(false)
}

// SQL storage is metadata of the same dimension, never another nominal type.
pub(crate) fn storage_kind(e: &mut Engine, t: &str) -> Result<String, crate::CoreError> {
    let n = e.node(t)?;
    if !n.storage.is_empty() {
        return Ok(n.storage.clone());
    }
    Ok(match n.tag.as_str() {
        "empty" | "any" | "product" | "not" => "any".into(),
        "literal" => storage_kind(e, &n.primitive)?,
        "refinement" => storage_kind(e, &n.parent)?,
        "union" | "intersection" => {
            let mut kinds = std::collections::BTreeSet::new();
            for part in &n.parts {
                let kind = storage_kind(e, part)?;
                if kind != "null" && kind != "any" {
                    kinds.insert(kind);
                }
            }
            if kinds.len() == 1 {
                kinds.into_iter().next().unwrap()
            } else {
                "any".into()
            }
        }
        _ => match n.primitive.as_str() {
            "" | "unit" => "string",
            "duration" | "calendar_duration" => "number",
            v => v,
        }
        .into(),
    })
}
fn storage_capabilities(
    e: &mut Engine,
    t: &str,
    kind: &str,
) -> Result<Vec<String>, crate::CoreError> {
    let mut result = vec![
        "symbol",
        "comparable",
        "nullable",
        "aggregate_any",
        "dimension",
        "window",
    ];
    match kind {
        "boolean" => result.extend(["boolean", "aggregate_boolean"]),
        "number" => result.extend(["ordered", "number", "aggregate_number"]),
        "string" => result.extend(["ordered", "string"]),
        "datetime" => result.extend(["ordered", "datetime"]),
        "date" => result.extend(["ordered", "date"]),
        "time" => result.extend(["ordered", "time"]),
        "record" => result.extend(["record", "row_transform"]),
        "pair" => result.push("pair"),
        _ => {}
    }
    let n = e.node(t)?;
    let mut names = Vec::new();
    let mut at = Some(n);
    while let Some(node) = at {
        if node.temporal == "instant" {
            names.push(node.unit.clone());
        }
        at = if node.tag == "refinement" {
            Some(e.node(&node.parent)?)
        } else {
            None
        };
    }
    let mut owned: Vec<String> = result.into_iter().map(|s| format!("typeql.{s}")).collect();
    for name in names {
        let key = format!("typeql.{name}");
        if !owned.contains(&key) {
            owned.push(key);
        }
    }
    Ok(owned)
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    fn engine() -> Engine {
        let mut e = Engine::default();
        for (key, tag, primitive) in [
            ("0", "empty", ""),
            ("1", "any", ""),
            ("null", "atom", "null"),
            ("number", "atom", "number"),
            ("domain", "atom", ""),
        ] {
            let mut node = Node::syntax(key.into(), tag);
            node.primitive = primitive.into();
            e.insert(node).unwrap();
        }
        e
    }
    #[test]
    fn storage_representation_does_not_create_semantic_inheritance() {
        let mut e = engine();
        evaluate(
            &mut e,
            &json!({"method":"configure_storage","left":"domain","right":"number"}),
        )
        .unwrap();
        assert!(!e.subtype("domain", "number").unwrap());
        assert_eq!(
            evaluate(
                &mut e,
                &json!({"method":"cast_type","left":"domain","right":"number","null":"null"})
            )
            .unwrap(),
            json!("number")
        );
    }
    #[test]
    fn nullable_storage_keeps_the_declared_scalar_kind() {
        let mut e = engine();
        evaluate(
            &mut e,
            &json!({"method":"configure_storage","left":"domain","kind":"number"}),
        )
        .unwrap();
        let t = e.combine("union", "domain", "null").unwrap();
        assert_eq!(
            evaluate(&mut e, &json!({"method":"storage","left":t})).unwrap()["kind"],
            json!("number")
        );
        let result = evaluate(
            &mut e,
            &json!({"method":"scalar_result","left":t,"null":"null"}),
        )
        .unwrap();
        assert_eq!(result["type"], json!("domain"));
        assert_eq!(result["nullable"], json!(true));
    }
    #[test]
    fn variant_only_fields_are_nullable_and_not_unique() {
        let mut e = engine();
        let result = evaluate(
            &mut e,
            &json!({"method":"row_union_schema","null":"null","branches":[
                [{"name":"amount","type":"number","unique":true}],[]
            ]}),
        )
        .unwrap();
        assert_eq!(result[0]["type"], json!("number"));
        assert_eq!(result[0]["nullable"], json!(true));
        assert_eq!(result[0]["unique"], json!(false));
    }
}

/// Public integer result rule shared by declaration and owned operation adapters.
pub(crate) fn integer_operation(name:&str, precision:Option<f64>)->bool {
    matches!(name,"floor"|"ceil"|"count"|"uniq"|"row_number") || name=="round" && precision.unwrap_or(0.)<=0.
}

#[cfg(test)]
mod application_tests {
    use super::*;
    #[test]
    fn a_proven_null_application_has_only_null_even_with_an_inferred_fallback() {
        let mut e=Engine::default();
        for node in json!([
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"null","tag":"atom","name":"Null","primitive":"null"},
            {"key":"inside","tag":"atom","name":"Inside","namespace":"demo"},
            {"key":"outside","tag":"atom","name":"Outside","namespace":"demo"}
        ]).as_array().unwrap(){e.insert(serde_json::from_value(node.clone()).unwrap()).unwrap();}
        let zero=crate::membership::literal(&mut e,&json!(0),"number").unwrap();
        for method in ["application","application_result"] {
            for (receiver,expected) in [("null","null"),("outside","null"),("inside",zero.as_str())] {
                let result=evaluate(&mut e,&json!({"method":method,"left":receiver,"domain":"inside","result":"number","inferred":zero,"null":"null","formula":true,"dimension":true,"domain_chain":[receiver]})).unwrap();
                let actual=result["type"].as_str().unwrap();
                assert!(e.subtype(actual,expected).unwrap() && e.subtype(expected,actual).unwrap(),"{result}");
                assert_eq!(result["action"]=="null",receiver!="inside");
            }
        }
    }
}

/// The named product rule used by set requests and owned value construction.
pub(crate) fn named_product(e:&mut Engine,t:&str,fields:&[(String,String)])->Result<String,crate::CoreError> {
    if t == "0" {
        return Ok(t.into());
    }
    if fields.len() < 2 {
        return Err("named product expects at least two fields".into());
    }
    let mut fields = fields.to_vec();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    let mut components = Vec::new();
    let mut names = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        let name = field.0.as_str();
        if !identifier(name) {
            return Err("product field name must be an identifier".into());
        }
        if names.last().is_some_and(|v| v == name) {
            return Err(format!("duplicate product field {name}").into());
        }
        names.push(name.to_owned());
        let mut path = vec!["left".into(); fields.len() - (i + 1).max(2)];
        path.push(if i == 0 { "left" } else { "right" }.into());
        components.push(Component {
            name: name.into(),
            dtype: field.1.clone(),
            path,
        });
    }
    let binary = e.node(t)?;
    let mut n = Node::syntax(
        format!("record({};{})", names.join(","), binary.key),
        "product",
    );
    n.left = binary.left.clone();
    n.right = binary.right.clone();
    n.base_union = binary.base_union;
    n.fields = components;
    n.schema = names.join(",");
    e.insert(n)

}

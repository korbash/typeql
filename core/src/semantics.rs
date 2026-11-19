//! Formula result typing and projection rules for the dimension front end.
use crate::sets::{Component, TypeWire};
use serde_json::{json, Value};
use crate::semantic_plan::Type;
fn eq(e: &mut TypeWire, a: &str, b: &str) -> Result<bool, crate::CoreError> {
    Ok(e.subtype(a, b)? && e.subtype(b, a)?)
}
fn clean(e: &mut TypeWire, t: &str, null: &str) -> Result<String, crate::CoreError> {
    crate::set_ops::nonnull(e, t, null)
}
pub(crate) struct FiniteValues {
    pub(crate) dtype: String,
    pub(crate) values: Vec<Value>,
}

pub(crate) fn finite_values(
    engine: &mut TypeWire,
    dtype: &str,
    intersection: Option<(Option<&str>, Option<&str>)>,
    fallback: &str,
) -> Result<Option<FiniteValues>, crate::CoreError> {
    let mut values = std::collections::BTreeMap::new();
    let mut kind = None;
    let found = if let Some((left, right)) = intersection {
        if collect_literals(engine, left.ok_or("missing finite operand")?, &mut values, &mut kind)? {
            true
        } else {
            values.clear();
            kind = None;
            collect_literals(engine, right.ok_or("missing finite operand")?, &mut values, &mut kind)?
        }
    } else {
        collect_literals(engine, dtype, &mut values, &mut kind)?
    };
    if !found {
        return Ok(None);
    }
    let mut rows = Vec::new();
    for (key, value) in values {
        if engine.subtype(&key, dtype)? {
            rows.push(value);
        }
    }
    rows.sort_by_key(|value| value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string()));
    Ok(Some(FiniteValues { dtype: kind.unwrap_or_else(|| fallback.to_owned()), values: rows }))
}

pub(crate) struct BinaryType<'a> {
    pub operator: Option<crate::formula::Operator>,
    pub left: &'a Type,
    pub right: &'a Type,
    pub integer: &'a Type,
    pub null: &'a Type,
    /// None means a typed operand; Some records a literal's integrality.
    pub left_literal_integral: Option<bool>,
    pub right_literal_integral: Option<bool>,
    pub nullable: bool,
}
/// Native requests and saved formula evaluation use this one set-semantic body.
pub(crate) fn binary_type(
    request: BinaryType<'_>,
) -> Result<Option<Type>, crate::CoreError> {
    use crate::formula::Operator;
    let a = request.left.without_null(request.null)?;
    let b = request.right.without_null(request.null)?;
    let integral =
        |t: &Type, literal: Option<bool>| -> Result<bool, crate::CoreError> {
            match literal {
                Some(value) => Ok(value),
                None => t.subtype(request.integer),
            }
        };
    if matches!(
        request.operator,
        Some(Operator::Add | Operator::Subtract | Operator::Multiply)
    ) && integral(&a, request.left_literal_integral)?
        && integral(&b, request.right_literal_integral)?
    {
        Ok(Some(if request.nullable {
            request.integer.union(request.null)?
        } else {
            request.integer.clone()
        }))
    } else {
        Ok(None)
    }
}
#[derive(serde::Serialize)]
pub(crate) struct ScalarType<T> {
    #[serde(rename = "type")]
    pub dtype: T,
    pub returns: T,
    pub nullable: bool,
}

pub(crate) fn scalar(dtype: &Type, null: &Type, add_null: bool) -> Result<ScalarType<Type>, crate::CoreError> {
    let nullable = !dtype.disjoint(null)? || add_null;
    let value = dtype.without_null(null)?;
    let returns = if add_null { dtype.union(null)? } else { dtype.clone() };
    Ok(ScalarType {
        dtype: if value.is_empty()? { null.clone() } else { value },
        returns,
        nullable,
    })
}

pub(crate) fn scalar_type(wire: &TypeWire, dtype: &str, null: &str, add_null: bool) -> Result<ScalarType<String>, crate::CoreError> {
    let result = scalar(&wire.dtype(dtype)?, &wire.dtype(null)?, add_null)?;
    Ok(ScalarType {
        dtype: result.dtype.wire_key()?,
        returns: result.returns.wire_key()?,
        nullable: result.nullable,
    })
}
fn finite(e: &mut TypeWire, t: &str, null: &str) -> Result<bool, crate::CoreError> {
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
pub(crate) fn named_path(
    e: &mut TypeWire,
    t: &str,
    name: &str,
    null: &str,
) -> Result<Option<Vec<String>>, crate::CoreError> {
    e.dtype(t)?.named_path(name, &e.dtype(null)?)
}
pub(crate) fn component(
    e: &mut TypeWire,
    t: &str,
    side: &str,
    internal: bool,
    null: &str,
) -> Result<Option<String>, crate::CoreError> {
    e.dtype(t)?
        .component(side, internal, &e.dtype(null)?)?
        .as_ref()
        .map(Type::wire_key)
        .transpose()
}
pub(crate) fn evaluate(e: &mut TypeWire, r: &Value) -> Result<Value, crate::CoreError> {
    let t = r["left"].as_str().unwrap_or("0");
    let null = r["null"].as_str().unwrap_or("");
    let method = r["method"].as_str().unwrap_or("");
    match method {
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
            let intersection = (r["set_operation"] == "intersection")
                .then(|| (r["candidate_left"].as_str(), r["candidate_right"].as_str()));
            let fallback = r["element_type"].as_str().or_else(|| r["string"].as_str()).unwrap_or("");
            Ok(match finite_values(e, t, intersection, fallback)? {
                Some(finite) => json!({"action":"values","type":finite.dtype,"values":finite.values}),
                None => Value::Null,
            })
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
        "storage" => {
            let kind = storage_kind(e, t)?;
            Ok(json!({"kind":kind,"capabilities":storage_capabilities(&e.dtype(t)?,&kind)}))
        }
        "scalar_result" => Ok(json!(scalar_type(e, t, null, r["add_null"] == true)?)),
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
            let key = crate::set_ops::public_union(e, t, other, null)?;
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
            if key=="lag" {
                let result=clean(e,t,null)?;out=Some(e.combine("union",&result,null)?);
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
                _ => {}
            }
            if matches!(key, "choose" | "coalesce")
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
                BinaryType {
                    operator,
                    left: &e.dtype(t)?,
                    right: &e.dtype(r["right"].as_str().unwrap_or("0"))?,
                    integer: &e.dtype(r["integer"].as_str().unwrap_or(""))?,
                    null: &e.dtype(null)?,
                    left_literal_integral: literal(&r["left_literal"]),
                    right_literal_integral: literal(&r["right_literal"]),
                    nullable: r["nullable"] == true,
                }
            )?.as_ref().map(Type::wire_key).transpose()?))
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
    e: &mut TypeWire,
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
pub(crate) fn storage_kind(e: &mut TypeWire, t: &str) -> Result<String, crate::CoreError> {
    e.storage_kind(t)
}
pub(crate) fn storage_capabilities(dtype: &Type, kind: &str) -> Vec<String> {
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
    let mut names = Vec::new();
    let mut at = dtype.clone();
    loop {
        let node = at.node();
        if node.temporal == "instant" {
            names.push(node.unit.clone());
        }
        if node.tag != "refinement" { break; }
        at = node.parent.clone();
    }
    let mut owned: Vec<String> = result.into_iter().map(|s| format!("typeql.{s}")).collect();
    for name in names {
        let key = format!("typeql.{name}");
        if !owned.contains(&key) {
            owned.push(key);
        }
    }
    owned
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};

    #[test]
    fn storage_representation_does_not_create_semantic_inheritance() {
        let dtype = Type::Base(BaseIdentity::Declared(NominalDeclKey { namespace: "demo".into(), name: "item".into() }));
        let key = crate::sets::TypeWire::present(&dtype, "", "number").unwrap();
        let wire = TypeWire::default();
        let number = Type::builtin(BuiltinKind::Number);
        assert_eq!(storage_kind(&mut TypeWire::default(), &key).unwrap(), "number");
        assert!(wire.dtype(&key).unwrap().disjoint(&number).unwrap());
    }

    #[test]
    fn nullable_storage_keeps_the_declared_scalar_kind() {
        let number = Type::builtin(BuiltinKind::Number);
        let null = Type::builtin(BuiltinKind::Null);
        let result = scalar(&number.union(&null).unwrap(), &null, false).unwrap();
        assert_eq!(result.dtype.storage_kind().unwrap(), "number");
        assert!(result.nullable);
    }
}

/// Public integer result rule shared by declaration and owned operation adapters.
pub(crate) fn integer_operation(name:&str, precision:Option<f64>)->bool {
    matches!(name,"floor"|"ceil"|"row_number") || name=="round" && precision.unwrap_or(0.)<=0.
}

/// The named product rule used by set requests and owned value construction.
pub(crate) fn named_product(e:&mut TypeWire,t:&str,fields:&[(String,String)])->Result<String,crate::CoreError> {
    let fields = fields.iter().map(|(name, key)| Ok((name.clone(), e.dtype(key)?)))
        .collect::<Result<Vec<_>, crate::CoreError>>()?;
    e.dtype(t)?.named_product(&fields)?.wire_key()
}
pub(crate) fn product_fields<T: Clone>(fields: &[(String, T)]) -> Result<Vec<Component<T>>, crate::CoreError> {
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
    Ok(components)
}

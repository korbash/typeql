//! Inspection walks the same typed set engine, arena and plan catalog as SQL.
//! Lua contributes only declaration paths and, afterwards, source coordinates.
use crate::formula::{Expression as E, FormulaSource, Id};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
#[derive(Default, Deserialize)]
struct Labels {
    #[serde(default)]
    plans: HashMap<usize, String>,
    #[serde(default)]
    runtime: HashMap<u64, String>,
}
struct Renderer<'a> {
    labels: &'a Labels,
    remaining: usize,
    dependencies: Vec<Value>,
    seen: HashSet<String>,
}
impl Renderer<'_> {
    fn dep(&mut self, name: String, path: Option<String>) -> String {
        if self
            .seen
            .insert(path.clone().unwrap_or_else(|| name.clone()))
        {
            let mut dependency = json!({"name":name});
            if let Some(path) = path {
                dependency["path"] = json!(path);
            }
            self.dependencies.push(dependency);
        }
        name
    }
    fn list(&mut self, ids: &[Id]) -> Result<String, crate::CoreError> {
        ids.iter()
            .map(|id| self.render(*id))
            .collect::<Result<Vec<_>, _>>()
            .map(|v| v.join(", "))
    }
    fn render(&mut self, id: Id) -> Result<String, crate::CoreError> {
        if self.remaining == 0 {
            return Ok("…".into());
        }
        self.remaining -= 1;
        let e = crate::context::with(|c| c.arena.borrow().get(id))?;
        let m = e.meta();
        if let (Some(name), Some(parent)) = (&m.field_name, m.field_parent) {
            return Ok(format!("{}.{name}", self.render(parent)?));
        }
        if let Some(fields) = &m.named_fields {
            let mut values = Vec::new();
            for f in fields {
                values.push(format!("{} = {}", f.name, self.render(f.value)?))
            }
            return Ok(format!("tq.tuple {{ {} }}", values.join(", ")));
        }
        Ok(match &e {
            E::Field { plan, .. } | E::Record { plan, .. } => {
                let field = if let E::Field { name, .. } = &e {
                    Some(name)
                } else {
                    None
                };
                let plan_data =
                    crate::context::with(|c| c.catalog.borrow().plans.get(&(*plan as u64)))?;
                let name = format!(
                    "{}{}",
                    plan_data
                        .as_ref()
                        .map(|p| p.name.as_str())
                        .filter(|n| !n.is_empty())
                        .unwrap_or("source"),
                    field.map(|n| format!(".{n}")).unwrap_or_default()
                );
                let path = self
                    .labels
                    .plans
                    .get(plan)
                    .filter(|_| {
                        field.is_none_or(|field| {
                            plan_data
                                .as_ref()
                                .is_some_and(|p| p.schema.iter().any(|c| &c.name == field))
                        })
                    })
                    .map(|p| format!("{p}{}", field.map(|n| format!(".{n}")).unwrap_or_default()));
                self.dep(name, path)
            }
            E::Literal { value, .. } => {
                if value.is_null() {
                    "nil".into()
                } else {
                    value.to_string()
                }
            }
            E::Null { .. } => "nil".into(),
            E::Parameter { name, .. } => format!("parameter({})", json!(name)),
            E::Binary {
                operator,
                left,
                right,
                ..
            }
            | E::Compare {
                operator,
                left,
                right,
                ..
            }
            | E::Boolean {
                operator,
                left,
                right,
                ..
            } => {
                let op = match operator.as_str() {
                    "=" => "==",
                    "<>" => "~=",
                    "AND" => "and",
                    "OR" => "or",
                    op => op,
                };
                format!("({} {op} {})", self.render(*left)?, self.render(*right)?)
            }
            E::Unary {
                operator, operand, ..
            } => format!(
                "({} {})",
                operator.as_str().to_lowercase(),
                self.render(*operand)?
            ),
            E::Property { parent, name, .. } => {
                let parent = self.render(*parent)?;
                let path = match &m.source_type {
                    Some(FormulaSource::Runtime { _runtime }) => self
                        .labels
                        .runtime
                        .get(_runtime)
                        .map(|p| format!("{p}.{name}")),
                    _ => None,
                };
                self.dep(format!("{parent}.{name}"), path)
            }
            E::MetricRelation { parent, value, .. } => {
                if let Some(asof) = &m.asof {
                    format!(
                        "{}:asof({}{})",
                        self.render(*value)?,
                        self.render(*parent)?,
                        if asof == "next" {
                            ", { fallback = \"next\" }"
                        } else {
                            ""
                        }
                    )
                } else {
                    let name = m.name.as_deref().unwrap_or("metric");
                    let parent = self.render(*parent)?;
                    let path = match &m.source_type {
                        Some(FormulaSource::Runtime { _runtime }) => self
                            .labels
                            .runtime
                            .get(_runtime)
                            .map(|p| format!("{p}.{name}")),
                        _ => None,
                    };
                    self.dep(format!("{parent}.{name}"), path)
                }
            }
            E::Relation { parent, target, .. } => {
                format!("{}.{}", self.render(*parent)?, target.column)
            }
            E::Aggregate {
                metric,
                name,
                dimensions,
                ..
            } => format!(
                "{}:{name} {{ by = {{ {} }} }}",
                self.render(*metric)?,
                self.list(dimensions)?
            ),
            E::Window {
                metric,
                name,
                partition_by,
                order_by,
                arguments,
                ..
            } => format!(
                "{}:{name} {{ partition_by = {{ {} }}, order_by = {{ {} }}{} }}",
                self.render(*metric)?,
                self.list(partition_by)?,
                self.list(order_by)?,
                if arguments.is_empty() {
                    String::new()
                } else {
                    format!(", arguments = {{ {} }}", self.list(arguments)?)
                }
            ),
            E::Call {
                name, arguments, ..
            } => {
                let side = if name.starts_with("tuple_left_") {
                    Some("left")
                } else if name.starts_with("tuple_right_") {
                    Some("right")
                } else {
                    None
                };
                if let Some(side) = side {
                    format!(
                        "{}.{side}",
                        self.render(
                            *arguments
                                .first()
                                .ok_or("tuple extraction requires an argument")?
                        )?
                    )
                } else {
                    format!(
                        "{}({})",
                        if name == "tuple" { "tq.tuple" } else { name },
                        self.list(arguments)?
                    )
                }
            }
            E::Coalesce { arguments, .. } => format!("coalesce({})", self.list(arguments)?),
            E::Case {
                branches, default, ..
            } => {
                let mut lines = vec!["case {".into()];
                for b in branches {
                    lines.push(format!(
                        "  {{ when = {}, then_value = {} }},",
                        self.render(b.when)?,
                        self.render(b.then_value)?
                    ));
                }
                lines.push(format!("  default = {}\n}}", self.render(*default)?));
                lines.join("\n")
            }
            E::In {
                value, candidates, ..
            } => format!(
                "{}:isin {{ {} }}",
                self.render(*value)?,
                self.list(candidates)?
            ),
            E::InQuery {
                value, candidate, ..
            } => format!(
                "{}:isin({})",
                self.render(*value)?,
                self.render(*candidate)?
            ),
            E::NullCheck { value, .. } => format!(
                "{}:{}()",
                self.render(*value)?,
                if m.negated == Some(true) {
                    "is_not_null"
                } else {
                    "is_null"
                }
            ),
            E::RangeContains {
                parameter, value, ..
            } => format!(
                "{}:contains({})",
                self.render(*parameter)?,
                self.render(*value)?
            ),
            E::GroupingFlag { value, .. } => format!("GROUPING({})", self.render(*value)?),
            E::Cube { value, .. } => format!("{}:cube()", self.render(*value)?),
            E::Top {
                value,
                by,
                limit,
                other,
                ..
            } => format!(
                "{}:top {{ by = {}, limit = {limit}, other = {} }}",
                self.render(*value)?,
                self.render(*by)?,
                self.render(*other)?
            ),
            E::Pair { values, .. } => format!("pair({})", self.list(values)?),
            E::ValueUnion { alternatives, .. } => {
                format!("one_of {{ {} }}", self.list(alternatives)?)
            }
            E::Unused { name, .. } => format!("unused({})", json!(name)),
            E::Result { .. } => {
                format!("result({})", json!(m.description.as_deref().unwrap_or("")))
            }
            E::Struct { name, .. } => name.clone(),
            E::Group { dimensions, .. } => format!("group {{ {} }}", self.list(dimensions)?),
        })
    }
}
fn formula(id: usize, labels: &Labels) -> Result<Value, crate::CoreError> {
    let mut r = Renderer {
        labels,
        remaining: 512,
        dependencies: Vec::new(),
        seen: HashSet::new(),
    };
    let code = r.render(id)?;
    Ok(json!({"code":code,"language":"typeql","dependencies":r.dependencies}))
}
fn structure(
    engine: &crate::sets::Engine,
    dtype: &str,
    level: usize,
    budget: &mut usize,
) -> Result<Value, crate::CoreError> {
    let n = engine.node(dtype)?;
    let mut out = json!({"type":dtype,"operation":n.tag,"children":[]});
    *budget = budget.saturating_sub(1);
    if level >= 12 || *budget == 0 {
        out["truncated"] = json!(true);
        return Ok(out);
    }
    let parts: Vec<(String, Option<String>)> = match n.tag.as_str() {
        "union" | "intersection" => n.parts.clone().into_iter().map(|p| (p, None)).collect(),
        "product" => {
            if n.fields.is_empty() {
                vec![(n.left.clone(), None), (n.right.clone(), None)]
            } else {
                n.fields
                    .clone()
                    .into_iter()
                    .map(|f| (f.dtype, Some(f.name)))
                    .collect()
            }
        }
        "refinement" | "not" => vec![(n.parent.clone(), None)],
        "literal" => {
            out["literal"] = n.value.clone();
            vec![(n.primitive.clone(), None)]
        }
        _ => vec![],
    };
    let mut children = Vec::new();
    for (p, field) in parts {
        if *budget == 0 {
            out["truncated"] = json!(true);
            break;
        }
        let mut child = structure(engine, &p, level + 1, budget)?;
        if let Some(field) = field {
            child["field"] = json!(field)
        }
        children.push(child)
    }
    out["children"] = json!(children);
    Ok(out)
}
fn lineage(
    id: usize,
    labels: &Labels,
    visited: &mut HashSet<usize>,
    remaining: &mut usize,
    level: usize,
) -> Result<Value, crate::CoreError> {
    let p = crate::context::with(|c| c.catalog.borrow().plans.get(&(id as u64)))?
        .ok_or("unknown construction plan")?;
    let mut out = json!({"operation":p.tag,"name":p.name,"children":[]});
    if let Some(path) = labels.plans.get(&id) {
        out["reference"] = json!({"name":p.name,"path":path})
    }
    if !visited.insert(id) || *remaining == 0 || level >= 16 {
        out["truncated"] = json!(true);
        return Ok(out);
    }
    *remaining -= 1;
    let mut expressions = Vec::new();
    for id in &p.conditions {
        expressions.push(
            formula(*id, labels)?["code"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
        );
    }
    if !expressions.is_empty() {
        out["expression"] = json!(expressions.join(" and "))
    }
    let mut children = Vec::new();
    let mut seen = HashSet::new();
    for id in p
        .input
        .into_iter()
        .chain(p.left)
        .chain(p.right)
        .chain(p.branches)
    {
        if !seen.insert(id) {
            continue;
        }
        if *remaining == 0 {
            out["truncated"] = json!(true);
            break;
        }
        children.push(lineage(id, labels, visited, remaining, level + 1)?)
    }
    out["children"] = json!(children);
    Ok(out)
}
fn source_lineage(
    id: crate::sources::Id,
    labels: &Labels,
    visited: &mut HashSet<crate::sources::Id>,
    remaining: &mut usize,
    level: usize,
) -> Result<Value, crate::CoreError> {
    let record = crate::context::with(|c| c.catalog.borrow().sources.get(id))?;
    if record.data.tag == "plan" {
        if let Some(plan) = record.data.id {
            return lineage(plan, labels, &mut HashSet::new(), remaining, level);
        }
    }
    let mut out = json!({"operation":record.data.tag,"children":[]});
    if !visited.insert(id) || *remaining == 0 || level >= 16 {
        out["truncated"] = json!(true);
        return Ok(out);
    }
    *remaining -= 1;
    let mut expressions = Vec::new();
    for id in record.data.conditions {
        if let Some(expression) = crate::catalog::metric_data(id)?.expression {
            expressions.push(
                formula(expression, labels)?["code"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
            );
        }
    }
    if let Some(expression) = record.data.dimension_filter {
        expressions.push(
            formula(expression, labels)?["code"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
        );
    }
    if !expressions.is_empty() {
        out["expression"] = json!(expressions.join(" and "))
    }
    let mut children = Vec::new();
    for child in record
        .input
        .into_iter()
        .chain(record.alternatives)
        .chain(record.branches)
    {
        if *remaining == 0 {
            out["truncated"] = json!(true);
            break;
        }
        children.push(source_lineage(
            child,
            labels,
            visited,
            remaining,
            level + 1,
        )?);
    }
    out["children"] = json!(children);
    Ok(out)
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    let labels: Labels =
        serde_json::from_value(request.get("labels").cloned().unwrap_or(json!({})))
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
    if request["method"] == "formula" {
        return formula(
            request["expression"]
                .as_u64()
                .ok_or("missing formula handle")? as usize,
            &labels,
        );
    }
    let dtype = request["type"]
        .as_str()
        .ok_or("missing construction type")?;
    let structure = crate::context::with_sets(|e| structure(e, dtype, 0, &mut 96))?;
    let plan = request["plan"].as_u64().map(|p| p as usize);
    let construction = if let Some(metric) = request["metric"].as_u64() {
        let metric = crate::catalog::metric_data(metric)?;
        Some(if let Some(plan) = metric.plan {
            lineage(plan as usize, &labels, &mut HashSet::new(), &mut 64, 0)?
        } else {
            source_lineage(metric.source_id, &labels, &mut HashSet::new(), &mut 64, 0)?
        })
    } else {
        plan.map(|id| lineage(id, &labels, &mut HashSet::new(), &mut 64, 0))
            .transpose()?
    };
    Ok(json!({"structure":structure,"construction":construction}))
}

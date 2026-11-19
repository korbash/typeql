//! Formula labels for remaining native descriptors in the saved reader.
use crate::formula::{Expression as E, Id};
use serde_json::{json, Value};
use std::collections::HashSet;
struct Renderer {
    remaining: usize,
    dependencies: Vec<Value>,
    seen: HashSet<String>,
}
impl Renderer {
    fn dep(&mut self, name: String) -> String {
        if self.seen.insert(name.clone()) {
            self.dependencies.push(json!({"name":name}));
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
                self.dep(name)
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
                self.dep(format!("{parent}.{name}"))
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
                    self.dep(format!("{parent}.{name}"))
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
                "{}:is {{ {} }}",
                self.render(*value)?,
                self.list(candidates)?
            ),
            E::InQuery {
                value, candidate, ..
            } => format!(
                "{}:is({})",
                self.render(*value)?,
                self.render(*candidate)?
            ),
            E::NullCheck { value, .. } => format!(
                "{}:{}()",
                self.render(*value)?,
                if m.negated == Some(true) {
                    "is_not"
                } else {
                    "is"
                }
            ),
            E::RangeContains {
                parameter, value, ..
            } => format!(
                "range_contains({}, {})",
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
pub(crate) fn formula(id: usize) -> Result<Value, crate::CoreError> {
    let mut r = Renderer {
        remaining: 512,
        dependencies: Vec::new(),
        seen: HashSet::new(),
    };
    let code = r.render(id)?;
    Ok(json!({"code":code,"language":"typeql","dependencies":r.dependencies}))
}

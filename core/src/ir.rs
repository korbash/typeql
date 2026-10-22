//! Inspection IR over the same closed graph used by SQL and transformations.
use serde_json::{json, Value};
use std::collections::HashMap;
type Result<T> = std::result::Result<T, crate::CoreError>;
struct Reader<'a> {
    graph: &'a Value,
    plans: HashMap<u64, &'a Value>,
}
impl<'a> Reader<'a> {
    fn new(graph: &'a Value) -> Self {
        Self {
            graph,
            plans: graph["plans"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["id"].as_u64().map(|id| (id, p)))
                .collect(),
        }
    }
    fn plan_ref(&self, id: u64) -> Result<Value> {
        let plan = self.plans.get(&id).ok_or("unknown IR plan")?;
        let mut out = json!({"kind":"plan_ref","id":id});
        copy(&mut out, plan, &["name"]);
        Ok(out)
    }
    fn list(&self, value: &Value, depth: usize) -> Result<Vec<Value>> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| self.expression(v.as_u64().ok_or("invalid IR expression")?, depth + 1))
            .collect()
    }
    fn expression(&self, id: u64, depth: usize) -> Result<Value> {
        if depth > 256 {
            return Err("IR formula nesting limit exceeded".into());
        }
        let nodes = &self.graph["expressions"];
        let node = nodes["nodes"]
            .get(id.to_string())
            .ok_or("unknown IR expression")?;
        let tag = node["tag"].as_str().ok_or("missing IR expression tag")?;
        let kind = match tag {
            "value_union" => "one_of",
            other => other,
        };
        let mut out = json!({"kind":kind});
        let mut children: Vec<&str> = Vec::new();
        let mut lists: Vec<&str> = Vec::new();
        match tag {
            "field" => {
                out["source"] = self.plan_ref(number(node, "plan")?)?;
                copy(&mut out, node, &["name"]);
            }
            "null" => {}
            "literal" => copy(&mut out, node, &["value"]),
            "parameter" => copy(&mut out, node, &["name", "description", "value_type"]),
            "binary" | "compare" | "boolean" => {
                copy(&mut out, node, &["operator"]);
                children.extend(["left", "right"]);
            }
            "unary" => {
                copy(&mut out, node, &["operator"]);
                children.push("operand");
            }
            "call" => {
                copy(&mut out, node, &["name"]);
                lists.push("arguments");
            }
            "coalesce" => lists.push("arguments"),
            "case" => {
                let mut branches = Vec::new();
                for b in node["branches"].as_array().into_iter().flatten() {
                    branches.push(json!({"when":self.expression(number(b,"when")?,depth+1)?,"then_value":self.expression(number(b,"then_value")?,depth+1)?}));
                }
                out["branches"] = json!(branches);
                children.push("default");
            }
            "in" => {
                children.push("value");
                lists.push("candidates");
            }
            "in_query" => {
                children.extend(["value", "candidate"]);
                out["candidate_source"] = self.source(&node["candidate_source"], depth + 1)?;
            }
            "null_check" => {
                copy(&mut out, node, &["negated"]);
                children.push("value");
            }
            "range_contains" => children.extend(["parameter", "value"]),
            "relation" => {
                copy(&mut out, node, &["identity", "target"]);
                children.push("parent");
            }
            "metric_relation" => {
                copy(&mut out, node, &["asof", "name"]);
                children.extend(["parent", "key", "value"]);
                out["value_source"] = self.source(&node["value_source"], depth + 1)?;
            }
            "aggregate" => {
                out["function_name"] = node["name"].clone();
                children.push("metric");
                lists.push("dimensions");
            }
            "window" => {
                out["function_name"] = node["name"].clone();
                children.push("metric");
                lists.extend(["arguments", "partition_by", "order_by"]);
            }
            "cube" | "grouping_flag" => children.push("value"),
            "top" => {
                copy(&mut out, node, &["limit"]);
                children.extend(["value", "by", "other"]);
            }
            "pair" => lists.push("values"),
            "value_union" => lists.push("alternatives"),
            "record" => {
                out["source"] = self.plan_ref(number(node, "plan")?)?;
            }
            "result" => copy(&mut out, node, &["description"]),
            "struct" | "unused" => copy(&mut out, node, &["name"]),
            "property" => {
                copy(&mut out, node, &["name"]);
                children.push("parent");
            }
            _ => return Err(format!("unsupported IR expression {tag}").into()),
        }
        for key in children {
            if let Some(id) = node[key].as_u64() {
                out[key] = self.expression(id, depth + 1)?;
            }
        }
        for key in lists {
            out[key] = json!(self.list(&node[key], depth + 1)?);
        }
        Ok(out)
    }
    fn source(&self, source: &Value, depth: usize) -> Result<Value> {
        match source["tag"].as_str().unwrap_or("unit") {
            "unit" => Ok(json!({"kind":"unit"})),
            "plan" => self.plan_ref(number(source, "id")?),
            "group" => {
                let mut out = json!({"kind":"group","input":self.source(&source["input"],depth+1)?,"dimensions":self.list(&source["dimensions"],depth+1)?});
                copy(&mut out, source, &["key"]);
                Ok(out)
            }
            "union_source" => {
                let mut alternatives = Vec::new();
                for s in source["alternatives"].as_array().into_iter().flatten() {
                    alternatives.push(self.source(s, depth + 1)?);
                }
                Ok(json!({"kind":"one_of_sources","alternatives":alternatives}))
            }
            tag => Err(format!("unsupported IR source {tag}").into()),
        }
    }
    fn plan(&self, id: u64, depth: usize) -> Result<Value> {
        if depth > 256 {
            return Err("IR plan nesting limit exceeded".into());
        }
        let node = self.plans.get(&id).ok_or("unknown IR plan")?;
        let tag = node["tag"].as_str().ok_or("missing IR plan tag")?;
        let mut schema = Vec::new();
        for c in node["schema"].as_array().into_iter().flatten() {
            let mut field = json!({"name":c["name"],"unused":c["unused"]==true,"nullable":c["nullable"]==true,"unique":c["unique"]==true});
            copy(&mut field, c, &["value_type", "description", "physical"]);
            for key in ["expression", "formula"] {
                if let Some(id) = c[key].as_u64() {
                    field[key] = self.expression(id, depth + 1)?;
                }
            }
            schema.push(field);
        }
        let mut out =
            json!({"kind":if tag=="union"{"one_of_rows"}else{tag},"id":id,"schema":schema});
        match tag {
            "values" => {
                copy(&mut out, node, &["name", "rows"]);
            }
            "model" => copy(&mut out, node, &["name", "identity"]),
            "table" => copy(&mut out, node, &["name", "table"]),
            "filter" | "project" | "result" => {
                out["input"] = self.plan(number(node, "input")?, depth + 1)?;
                if tag == "filter" {
                    out["conditions"] = json!(self.list(&node["conditions"], depth + 1)?);
                }
                if tag == "result" {
                    copy(&mut out, node, &["name"]);
                    out["source"] = self.source(&node["result_source"], depth + 1)?;
                }
            }
            "union" => {
                copy(&mut out, node, &["name"]);
                out["branches"] = json!(node["branches"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| self.plan(v.as_u64().ok_or("invalid branch")?, depth + 1))
                    .collect::<Result<Vec<_>>>()?);
            }
            "cross" => {
                out["left"] = self.plan(number(node, "left")?, depth + 1)?;
                out["right"] = self.plan(number(node, "right")?, depth + 1)?;
            }
            _ => return Err(format!("unsupported IR plan {tag}").into()),
        }
        Ok(out)
    }
    fn indexed(&self, index: &Value) -> Result<Value> {
        let root = self.graph["expression_roots"]
            .get(
                index
                    .as_u64()
                    .ok_or("invalid IR root index")?
                    .wrapping_sub(1) as usize,
            )
            .ok_or("missing IR root")?;
        self.expression(root.as_u64().ok_or("invalid IR root")?, 0)
    }
}
fn copy(out: &mut Value, node: &Value, keys: &[&str]) {
    for key in keys {
        if !node[*key].is_null() {
            out[*key] = node[*key].clone();
        }
    }
}
fn number(node: &Value, key: &str) -> Result<u64> {
    node[key]
        .as_u64()
        .ok_or_else(|| crate::CoreError::Invalid(format!("missing IR {key}")))
}
pub fn evaluate(request: &Value) -> Result<Value> {
    let reader = Reader::new(&request["graph"]);
    match request["method"].as_str().unwrap_or("") {
        "expression" => reader.indexed(&json!(1)),
        "plan" => reader.plan(number(request, "plan")?, 0),
        "metric" => {
            let descriptor = &request["metric"];
            let mut out = json!({"kind":"metric","source":reader.source(&request["graph"]["source"],0)?,"parents":[]});
            copy(
                &mut out,
                descriptor,
                &["name", "shape", "value_type", "materialization"],
            );
            for key in ["formula", "expression"] {
                if !descriptor[key].is_null() {
                    out[key] = reader.indexed(&descriptor[key])?;
                }
            }
            let mut parents = Vec::new();
            for p in descriptor["parents"].as_array().into_iter().flatten() {
                let mut parent = json!({});
                copy(&mut parent, p, &["name", "value_type"]);
                if !p["expression"].is_null() {
                    parent["expression"] = reader.indexed(&p["expression"])?;
                }
                parents.push(parent);
            }
            out["parents"] = json!(parents);
            if let Some(id) = descriptor["plan"].as_u64() {
                out["plan"] = reader.plan(id, 0)?;
            }
            if let Some(fields) = descriptor["metrics"].as_array() {
                let mut metrics = Vec::new();
                for f in fields {
                    let mut field = json!({"unused":f["unused"]==true});
                    copy(&mut field, f, &["name", "value_type", "description"]);
                    if !f["expression"].is_null() {
                        field["expression"] = reader.indexed(&f["expression"])?;
                    }
                    metrics.push(field);
                }
                out["metrics"] = json!(metrics);
            }
            Ok(out)
        }
        method => Err(format!("unknown IR operation {method}").into()),
    }
}

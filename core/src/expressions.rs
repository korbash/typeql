//! Canonical formulas and transformations over the closed expression graph.
use crate::sql::{Expression, Graph, Plan};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
type Result<T> = std::result::Result<T, crate::CoreError>;
impl crate::arena_transform::Store for Formulas {
    fn expression(&self, id: usize) -> Result<Expression> {
        self.expr(id)
    }
    fn insert(&mut self, expression: Expression) -> Result<usize> {
        self.graph.expressions.add(expression)
    }
    fn identity(&self, plan: usize) -> Result<Option<String>> {
        Ok(self.plans.get(&plan).and_then(|plan| plan.identity.clone()))
    }
    fn source(&self, source: &crate::formula::FormulaSource) -> Result<crate::catalog::Source> {
        match source {
            crate::formula::FormulaSource::Stored { source_id } => crate::context::with(|c| {
                serde_json::from_value(c.catalog.borrow().sources.expand(*source_id)?)
                    .map_err(|e| crate::CoreError::Invalid(e.to_string()))
            }),
            crate::formula::FormulaSource::Data(source) => Ok(source.as_ref().clone()),
            crate::formula::FormulaSource::Runtime { _runtime } => {
                crate::context::with(|c| c.catalog.borrow().sources.runtime_typed(*_runtime))
            }
        }
    }
}
pub(crate) struct Formulas {
    pub graph: Graph,
    pub plans: HashMap<usize, Plan>,
    keys: HashMap<usize, String>,
    normalized: HashMap<usize, usize>,
    rebased_names: HashMap<String, String>,
}
impl Formulas {
    pub fn new(graph: Graph) -> Result<Self> {
        if graph.version != 1 {
            return Err("unsupported TypeQL graph version".into());
        }
        let plans = graph.plans.iter().map(|p| (p.id, p.clone())).collect();
        Ok(Self {
            graph,
            plans,
            keys: HashMap::new(),
            normalized: HashMap::new(),
            rebased_names: HashMap::new(),
        })
    }
    pub fn expr(&self, id: usize) -> Result<Expression> {
        self.graph
            .expressions
            .get(id)
            .cloned()
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown expression {id}")))
    }
    pub fn add(&mut self, tag: &str, data: Value) -> Result<usize> {
        let mut data = data
            .as_object()
            .cloned()
            .ok_or("formula fields must be an object")?;
        data.insert("tag".into(), json!(tag));
        self.graph
            .expressions
            .add(Expression::from_value(json!(data))?)
    }
    pub fn key(&mut self, id: usize) -> Result<String> {
        self.key_inner(id, &mut HashSet::new())
    }
    fn key_inner(&mut self, id: usize, seen: &mut HashSet<usize>) -> Result<String> {
        if id == 0 {
            return Ok("nil".into());
        }
        if let Some(key) = self.keys.get(&id) {
            return Ok(key.clone());
        }
        if !seen.insert(id) {
            return Err("cyclic expression graph".into());
        }
        let e = self.expr(id)?;
        let list = |this: &mut Self,
                    name: crate::formula::Field,
                    seen: &mut HashSet<usize>|
         -> Result<String> {
            e.ids(name)
                .into_iter()
                .map(|id| this.key_inner(id, seen))
                .collect::<Result<Vec<_>>>()
                .map(|v| v.join(","))
        };
        let key = match e.tag() {
            "field" => format!(
                "field({},{})",
                e.id(crate::formula::Field::Plan)?,
                e.text(crate::formula::Field::Name)?
            ),
            "literal" => format!("literal({})", e.value(crate::formula::Field::Value)),
            "null" => "null".into(),
            "parameter" => format!("parameter({})", e.text(crate::formula::Field::Name)?),
            "binary" | "compare" | "boolean" => format!(
                "{}({},{},{})",
                e.tag(),
                e.text(crate::formula::Field::Operator)?,
                self.key_inner(e.id(crate::formula::Field::Left)?, seen)?,
                self.key_inner(e.id(crate::formula::Field::Right)?, seen)?
            ),
            "unary" => format!(
                "unary({},{})",
                e.text(crate::formula::Field::Operator)?,
                self.key_inner(e.id(crate::formula::Field::Operand)?, seen)?
            ),
            "call" => format!(
                "call({},{})",
                e.text(crate::formula::Field::Name)?,
                list(self, crate::formula::Field::Arguments, seen)?
            ),
            "coalesce" => format!(
                "coalesce({})",
                list(self, crate::formula::Field::Arguments, seen)?
            ),
            "case" => {
                let mut parts = Vec::new();
                for branch in e
                    .value(crate::formula::Field::Branches)
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    parts.push(format!(
                        "{}->{}",
                        self.key_inner(branch["when"].as_u64().unwrap_or(0) as usize, seen)?,
                        self.key_inner(branch["then_value"].as_u64().unwrap_or(0) as usize, seen)?
                    ));
                }
                format!(
                    "case({},else={})",
                    parts.join(","),
                    self.key_inner(e.id(crate::formula::Field::Default)?, seen)?
                )
            }
            "in" => format!(
                "in({},{})",
                self.key_inner(e.id(crate::formula::Field::Value)?, seen)?,
                list(self, crate::formula::Field::Candidates, seen)?
            ),
            "in_query" => format!(
                "in_query({},{})",
                self.key_inner(e.id(crate::formula::Field::Value)?, seen)?,
                self.key_inner(e.id(crate::formula::Field::Candidate)?, seen)?
            ),
            "null_check" => format!(
                "null_check({},{})",
                e.flag(crate::formula::Field::Negated),
                self.key_inner(e.id(crate::formula::Field::Value)?, seen)?
            ),
            "range_contains" => format!(
                "range_contains({},{})",
                self.key_inner(e.id(crate::formula::Field::Parameter)?, seen)?,
                self.key_inner(e.id(crate::formula::Field::Value)?, seen)?
            ),
            "aggregate" => format!(
                "aggregate({},{},{}{})",
                e.text(crate::formula::Field::Name)?,
                self.key_inner(e.id(crate::formula::Field::Metric)?, seen)?,
                list(self, crate::formula::Field::Dimensions, seen)?,
                if let Some(filter) = e.meta().dimension_filter {
                    format!(",defined:{}", self.key_inner(filter, seen)?)
                } else {
                    String::new()
                }
            ),
            "window" => format!(
                "window({},{},args={},partition={},order={})",
                e.text(crate::formula::Field::Name)?,
                self.key_inner(e.id(crate::formula::Field::Metric)?, seen)?,
                list(self, crate::formula::Field::Arguments, seen)?,
                list(self, crate::formula::Field::PartitionBy, seen)?,
                list(self, crate::formula::Field::OrderBy, seen)?
            ),
            "cube" | "grouping_flag" => format!(
                "{}({})",
                if e.tag() == "cube" {
                    "cube"
                } else {
                    "grouping"
                },
                self.key_inner(e.id(crate::formula::Field::Value)?, seen)?
            ),
            "top" => format!(
                "top({},{},{},{})",
                e.value(crate::formula::Field::Limit),
                self.key_inner(e.id(crate::formula::Field::Value)?, seen)?,
                self.key_inner(e.id(crate::formula::Field::By)?, seen)?,
                self.key_inner(e.id(crate::formula::Field::Other)?, seen)?
            ),
            "pair" => format!("pair({})", list(self, crate::formula::Field::Values, seen)?),
            "value_union" => format!(
                "value_union({})",
                list(self, crate::formula::Field::Alternatives, seen)?
            ),
            "relation" => format!(
                "relation({},{}.{})",
                self.key_inner(e.id(crate::formula::Field::Parent)?, seen)?,
                e.value(crate::formula::Field::Target)["table"]
                    .as_str()
                    .unwrap_or(""),
                e.value(crate::formula::Field::Target)["column"]
                    .as_str()
                    .unwrap_or("")
            ),
            "metric_relation" => {
                let s = e.value(crate::formula::Field::ValueSource);
                let source = if s["tag"] == "unit" {
                    "unit".into()
                } else if let Some(key) = s["key"].as_str() {
                    key.into()
                } else {
                    format!("plan:{}", s["id"])
                };
                format!(
                    "metric_relation({},{},{},source:{}{})",
                    self.key_inner(e.id(crate::formula::Field::Parent)?, seen)?,
                    self.key_inner(e.id(crate::formula::Field::Key)?, seen)?,
                    self.key_inner(e.id(crate::formula::Field::Value)?, seen)?,
                    source,
                    if !e.value(crate::formula::Field::Asof).is_null() {
                        format!(",asof:{}", e.text(crate::formula::Field::Asof)?)
                    } else {
                        String::new()
                    }
                )
            }
            "record" => format!("record({})", e.id(crate::formula::Field::Plan)?),
            "property" => format!(
                "property({},{})",
                self.key_inner(e.id(crate::formula::Field::Parent)?, seen)?,
                e.text(crate::formula::Field::Name)?
            ),
            "result" => format!("result({})", e.value(crate::formula::Field::Description)),
            "struct" | "unused" => format!("{}({})", e.tag(), e.text(crate::formula::Field::Name)?),
            tag => return Err(format!("unknown formula node {tag}").into()),
        };
        seen.remove(&id);
        self.keys.insert(id, key.clone());
        Ok(key)
    }
    pub fn children(&self, id: usize) -> Result<Vec<usize>> {
        let mut e = self.expr(id)?;
        let mut result = Vec::new();
        e.map_links(false, &mut |id, name| {
            if id > 0 && name != "field_parent" {
                result.push(id);
            }
            Ok(id)
        })?;
        Ok(result)
    }
    pub fn map_children<F>(&mut self, id: usize, mut visit: F) -> Result<usize>
    where
        F: FnMut(&mut Self, usize, &str) -> Result<usize>,
    {
        let mut e = self.expr(id)?;
        let mut changed = false;
        e.map_links(false, &mut |child, name| {
            if child == 0 || name == "field_parent" {
                return Ok(child);
            }
            let next = visit(self, child, name)?;
            changed |= child != next;
            Ok(next)
        })?;
        if !changed {
            return Ok(id);
        }
        e.mark_origin(id);
        self.graph.expressions.add(e)
    }
    pub fn normalize(&mut self, id: usize) -> Result<usize> {
        self.normalize_inner(id, &mut HashSet::new())
    }
    fn normalize_inner(&mut self, id: usize, seen: &mut HashSet<String>) -> Result<usize> {
        if let Some(id) = self.normalized.get(&id) {
            return Ok(*id);
        }
        let e = self.expr(id)?;
        let result = if e.tag() == "field" {
            let key = self.key(id)?;
            if !seen.insert(key.clone()) {
                return Err(format!("cyclic formula in auto_reverse_from: {key}").into());
            }
            let field_name = e.text(crate::formula::Field::Name)?;
            let formula = self
                .plans
                .get(&e.id(crate::formula::Field::Plan)?)
                .and_then(|p| p.schema.iter().find(|c| c.name == field_name))
                .and_then(|c| c.formula.or(c.expression));
            let result = if let Some(formula) = formula {
                if self.key(formula)? != key {
                    self.normalize_inner(formula, seen)?
                } else {
                    id
                }
            } else {
                id
            };
            seen.remove(&key);
            result
        } else if e.tag() == "property" {
            let parent = self.normalize_inner(e.id(crate::formula::Field::Parent)?, seen)?;
            let p = self.expr(parent)?;
            let name = e.text(crate::formula::Field::Name)?;
            let parent_name = p.text(crate::formula::Field::Name)?;
            if p.tag() == "field"
                && self
                    .plans
                    .get(&p.id(crate::formula::Field::Plan)?)
                    .is_some_and(|plan| {
                        plan.identity.as_deref() == Some(parent_name)
                            && plan.schema.iter().any(|c| c.name == name)
                    })
            {
                let field = self.add(
                    "field",
                    json!({"plan":p.id(crate::formula::Field::Plan)?,"name":name}),
                )?;
                self.normalize_inner(field, seen)?
            } else {
                self.map_children(id, |this, child, _| this.normalize_inner(child, seen))?
            }
        } else {
            self.map_children(id, |this, child, _| this.normalize_inner(child, seen))?
        };
        self.normalized.insert(id, result);
        Ok(result)
    }
    #[cfg(test)]
    pub(crate) fn legacy_pullback(
        &mut self,
        id: usize,
        from: usize,
        parent: usize,
        projection: &Value,
    ) -> Result<usize> {
        let expression = self.expr(id)?;
        if expression.tag() == "field" && expression.id(crate::formula::Field::Plan)? == from {
            let name = expression.text(crate::formula::Field::Name)?;
            if let Some(value) = projection[name].as_u64() {
                return Ok(value as usize);
            }
            if self.plans.get(&from).and_then(|v| v.identity.as_deref()) == Some(name) {
                return Ok(parent);
            }
            return self.add(
                "property",
                json!({"parent":parent,"name":name,"target_plan":from,"origin":id}),
            );
        }
        self.map_children(id, |this, child, _| {
            this.legacy_pullback(child, from, parent, projection)
        })
    }
    #[cfg(test)]
    pub(crate) fn legacy_rebase(&mut self, id: usize, from: usize, to: usize) -> Result<usize> {
        let e = self.expr(id)?;
        if e.tag() == "field" {
            if e.id(crate::formula::Field::Plan)? == from {
                return self.add(
                    "field",
                    json!({"plan":to,"name":self.rebased_names.get(e.text(crate::formula::Field::Name)?).map(String::as_str).unwrap_or(e.text(crate::formula::Field::Name)?),"origin":id}),
                );
            }
            return Ok(id);
        }
        let next = self.map_children(id, |this, child, name| {
            if e.tag() == "metric_relation" && name != "parent"
                || e.tag() == "in_query" && name == "candidate"
                || e.tag() == "range_contains" && name == "parameter"
            {
                Ok(child)
            } else {
                this.legacy_rebase(child, from, to)
            }
        })?;
        let mut node = self.expr(next)?.to_value();
        let mut changed = false;
        for name in ["metric_source", "input_source"] {
            if node[name]["id"].as_u64() == Some(from as u64) {
                node.as_object_mut()
                    .unwrap()
                    .insert(name.into(), json!({"tag":"plan","id":to}));
                changed = true;
            }
        }
        if changed {
            node.as_object_mut()
                .unwrap()
                .insert("origin".into(), json!(e.meta().origin.unwrap_or(id)));
            let id = self.graph.expressions.add(Expression::from_value(node)?)?;
            Ok(id)
        } else {
            Ok(next)
        }
    }
    #[cfg(test)]
    pub(crate) fn legacy_transform(
        &mut self,
        roots: &[usize],
        operation: &crate::arena_transform::Transform,
    ) -> Result<Vec<usize>> {
        match operation {
            crate::arena_transform::Transform::Pullback {
                from,
                parent,
                projection,
            } => {
                let projection = json!(projection);
                roots
                    .iter()
                    .map(|id| self.legacy_pullback(*id, *from, *parent, &projection))
                    .collect()
            }
            crate::arena_transform::Transform::Rebase { from, to, names } => {
                self.rebased_names = names.clone();
                roots
                    .iter()
                    .map(|id| self.legacy_rebase(*id, *from, *to))
                    .collect()
            }
        }
    }
    pub fn row_formula(&self, id: usize, seen: &mut HashSet<usize>) -> Result<bool> {
        if !seen.insert(id) {
            return Ok(true);
        }
        let e = self.expr(id)?;
        if matches!(e.tag(), "field" | "literal" | "null" | "parameter") {
            return Ok(true);
        }
        if !matches!(
            e.tag(),
            "binary"
                | "compare"
                | "boolean"
                | "unary"
                | "call"
                | "coalesce"
                | "case"
                | "in"
                | "null_check"
                | "range_contains"
                | "pair"
                | "value_union"
                | "property"
        ) {
            return Ok(false);
        }
        for child in self.children(id)? {
            if !self.row_formula(child, seen)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub fn replace(&mut self, id: usize, stored: &HashMap<String, usize>) -> Result<usize> {
        let key = self.key(id)?;
        if let Some(id) = stored.get(&key) {
            return Ok(*id);
        }
        let e = self.expr(id)?;
        if !matches!(
            e.tag(),
            "literal"
                | "null"
                | "binary"
                | "compare"
                | "boolean"
                | "unary"
                | "call"
                | "coalesce"
                | "case"
                | "in"
                | "null_check"
        ) {
            return Err(format!("no stored formula for {key}").into());
        }
        self.map_children(id, |this, child, _| this.replace(child, stored))
    }
}
pub fn evaluate(request: &Value) -> Result<Value> {
    let graph: Graph = serde_json::from_value(request["graph"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid expression graph: {e}")))?;
    let mut formulas = Formulas::new(graph)?;
    let roots = request["graph"]["expression_roots"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if request["method"] == "rebase" {
        let target: Vec<_> = request["target_fields"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        for field in request["source_fields"].as_array().into_iter().flatten() {
            let name = field["name"].as_str().unwrap_or("");
            if target.iter().any(|v| v["name"].as_str() == Some(name)) {
                continue;
            }
            if let Some(alias) = target
                .iter()
                .find(|v| !field["key"].is_null() && v["key"] == field["key"])
            {
                if let Some(alias) = alias["name"].as_str() {
                    formulas.rebased_names.insert(name.into(), alias.into());
                }
            }
        }
    }
    if matches!(request["method"].as_str(), Some("pullback" | "rebase")) {
        use crate::arena_transform::{self, Transform};
        let roots = roots
            .iter()
            .map(|root| {
                root.as_u64()
                    .map(|id| id as usize)
                    .ok_or(crate::CoreError::Invalid("invalid expression root".into()))
            })
            .collect::<Result<Vec<_>>>()?;
        let operation = if request["method"] == "pullback" {
            Transform::Pullback {
                from: request["from"].as_u64().unwrap_or(0) as usize,
                parent: request["parent"].as_u64().unwrap_or(0) as usize,
                projection: request["projection"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(name, value)| {
                        value.as_u64().map(|id| (name.clone(), id as usize))
                    })
                    .collect(),
            }
        } else {
            Transform::Rebase {
                from: request["from"].as_u64().unwrap_or(0) as usize,
                to: request["to"].as_u64().unwrap_or(0) as usize,
                names: std::mem::take(&mut formulas.rebased_names),
            }
        };
        let (values, _) = arena_transform::transform(&mut formulas, &roots, &operation)?;
        return Ok(json!({"values":values,"expressions":formulas.graph.expressions}));
    }
    let mut values = Vec::new();
    for (index, root) in roots.iter().enumerate() {
        let id = root.as_u64().ok_or("invalid expression root")? as usize;
        values.push(match request["method"].as_str().unwrap_or("") {
            "key" => json!(formulas.key(id)?),
            "row_formula" => json!(formulas.row_formula(id, &mut HashSet::new())?),
            "semantic_id" => {
                let metadata = request["entries"]
                    .as_array()
                    .and_then(|entries| entries.get(index))
                    .unwrap_or(request);
                let row = formulas.row_formula(id, &mut HashSet::new())?;
                let mut domain = metadata["domain"].as_str().unwrap_or("");
                let mut source = "unit".to_owned();
                if row {
                    if let Some(shape) = metadata["domain_chain"]
                        .as_array()
                        .and_then(|values| values.iter().find(|v| v["filtered"] != true))
                    {
                        domain = shape["key"].as_str().unwrap_or(domain);
                    }
                } else {
                    if let Some(s) = metadata["source_chain"]
                        .as_array()
                        .and_then(|values| values.iter().find(|v| v["tag"] != "project"))
                    {
                        source = if let Some(key) = s["key"].as_str() {
                            key.to_owned()
                        } else if let Some(id) = s["id"].as_u64() {
                            format!("plan:{id}")
                        } else {
                            "unit".into()
                        };
                    }
                }
                json!(format!(
                    "{domain}->{}:{source}:{}",
                    metadata["type"].as_str().unwrap_or(""),
                    formulas.key(id)?
                ))
            }
            "normalize" => json!(formulas.normalize(id)?),
            method => return Err(format!("unknown formula operation {method}").into()),
        });
    }
    Ok(json!({"values":values,"expressions":formulas.graph.expressions}))
}

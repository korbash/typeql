//! Materialization contracts, automatic recovery and read coverage validation.
use crate::expressions::Formulas;
use crate::sql::{Graph, Source};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Deserialize)]
struct Field {
    name: String,
    expression: usize,
    formula: usize,
    type_key: String,
    #[serde(default)]
    kind: String,
    nullable: bool,
    returns_name: String,
    unused: bool,
}
#[derive(Clone, Deserialize)]
struct Root {
    shape: String,
    project: usize,
    plan: Option<usize>,
    source: Source,
    materialization: bool,
    fields: Vec<Field>,
    unused: bool,
}
fn row_domain(f: &Formulas, mut id: usize) -> Result<usize, crate::CoreError> {
    let mut seen = HashSet::new();
    while seen.insert(id) {
        let p = f.plans.get(&id).ok_or("unknown reverse plan")?;
        if p.tag != "project" {
            return Ok(id);
        }
        id = p.input.ok_or("projection has no input")?;
    }
    Err("cyclic row plan".into())
}
fn finite(f: &Formulas, id: usize, seen: &mut HashSet<usize>) -> Result<bool, crate::CoreError> {
    if !seen.insert(id) {
        return Err("cyclic finite source".into());
    }
    let p = f.plans.get(&id).ok_or("unknown reverse source")?.clone();
    let result = match p.tag.as_str() {
        "values" => true,
        "project" | "filter" => finite(f, p.input.ok_or("missing finite input")?, seen)?,
        "union" => {
            let mut result = !p.branches.is_empty();
            for branch in p.branches {
                if !finite(f, branch, seen)? {
                    result = false;
                    break;
                }
            }
            result
        }
        _ => false,
    };
    seen.remove(&id);
    Ok(result)
}
fn prepare(f: &Formulas, roots: &[Root], request: &Value) -> Result<Value, crate::CoreError> {
    let target = &roots[0];
    if target.shape != "row" || target.plan.is_none() || target.materialization {
        return Err("reverse_from expects a virtual row model".into());
    }
    if roots.len() < 2 {
        return Err("reverse_from expects an explicitly selected materialized model".into());
    }
    let mut sources = Vec::new();
    for physical in &roots[1..] {
        let finite = physical
            .plan
            .map(|id| finite(f, id, &mut HashSet::new()))
            .transpose()?
            .unwrap_or(false)
            && !physical.materialization;
        if physical.shape != "row" || !physical.materialization && !finite {
            return Err(
                "reverse_from source must be a materialized model or finite catalog".into(),
            );
        }
        if physical.project != target.project {
            return Err("reverse_from source belongs to another project".into());
        }
        sources.push(json!({"finite":finite}));
    }
    if request["builder_valid"] != true {
        return Err("reverse_from expects a function receiving the physical read".into());
    }
    Ok(json!({"sources":sources}))
}
fn automatic(f: &mut Formulas, roots: &[Root], request: &Value) -> Result<Value, crate::CoreError> {
    let (target, physical, read) = (&roots[0], &roots[1], &roots[2]);
    let label = request["label"].as_str().unwrap_or("auto_reverse_from");
    if row_domain(f, target.plan.ok_or("missing target plan")?)?
        != row_domain(f, physical.plan.ok_or("missing physical plan")?)?
    {
        return Err(format!("{label}: row coverage cannot be proved across different sources, filters or unions; use reverse_from").into());
    }
    let read_fields: HashMap<_, _> = read
        .fields
        .iter()
        .map(|v| (&v.name, v.expression))
        .collect();
    let mut stored = HashMap::new();
    let mut components: HashMap<String, HashMap<String, String>> = HashMap::new();
    for field in &physical.fields {
        if field.unused {
            continue;
        }
        let mut formula = f.normalize(field.formula)?;
        let mut input = *read_fields
            .get(&field.name)
            .ok_or("missing physical read field")?;
        stored.entry(f.key(formula)?).or_insert(input);
        loop {
            let node = f.expr(formula)?;
            if node.tag() != "property" {
                break;
            }
            let mut found = None;
            for inverse in request["inverses"].as_array().into_iter().flatten() {
                if inverse["name"] != node.text(crate::formula::Field::Name)? {
                    continue;
                }
                let key_root = roots
                    .get(inverse["key"].as_u64().unwrap_or(0) as usize - 1)
                    .ok_or("missing inverse key")?;
                let value_root = roots
                    .get(inverse["value"].as_u64().unwrap_or(0) as usize - 1)
                    .ok_or("missing inverse identity")?;
                if value_root
                    .source
                    .id
                    .or(value_root.plan)
                    .is_none_or(|id| f.plans.get(&id).is_none_or(|p| p.reverse.is_none()))
                {
                    continue;
                }
                let key = key_root.fields[0].expression;
                let value = value_root.fields[0].expression;
                let aggregate=f.add("aggregate",json!({"name":"min","metric":value,"dimensions":[key],"metric_source":value_root.source,"metric_type":value_root.fields[0].kind}))?;
                let group = json!({"tag":"group","input":value_root.source,"dimensions":[key],"key":format!("inverse-group:{}",f.key(key)?)});
                found=Some(f.add("metric_relation",json!({"name":"inverse","parent":input,"key":key,"value":aggregate,"value_source":group,"inverse":true}))?);
                break;
            }
            let Some(next) = found else {
                break;
            };
            input = next;
            formula = node.id(crate::formula::Field::Parent)?;
            stored.entry(f.key(formula)?).or_insert(input);
        }
        let mut formula = f.normalize(field.formula)?;
        loop {
            let node = f.expr(formula)?;
            if node.tag() != "call" {
                break;
            }
            let side = if node
                .text(crate::formula::Field::Name)?
                .starts_with("tuple_left_")
            {
                Some("left")
            } else if node
                .text(crate::formula::Field::Name)?
                .starts_with("tuple_right_")
            {
                Some("right")
            } else {
                None
            };
            let Some(side) = side else {
                break;
            };
            let parent = node
                .ids(crate::formula::Field::Arguments)
                .first()
                .copied()
                .ok_or("tuple projection has no argument")?;
            components
                .entry(f.key(parent)?)
                .or_default()
                .insert(side.into(), f.key(formula)?);
            formula = parent;
        }
    }
    loop {
        let mut changed = false;
        for (key, parts) in &components {
            if stored.contains_key(key) {
                continue;
            }
            if let (Some(left), Some(right)) = (
                parts.get("left").and_then(|v| stored.get(v)),
                parts.get("right").and_then(|v| stored.get(v)),
            ) {
                let expression = f.add("call", json!({"name":"tuple","arguments":[left,right]}))?;
                stored.insert(key.clone(), expression);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let (mut fields, mut missing) = (Vec::new(), Vec::new());
    for field in &target.fields {
        let formula = f.normalize(field.formula)?;
        match f.replace(formula, &stored) {
            Ok(expression) => fields.push(json!({"name":field.name,"expression":expression})),
            Err(error) if !field.unused => missing.push(format!("{} ({error})", field.name)),
            Err(_) => {}
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "{label}: cannot recover {}; use reverse_from or preserve the missing formulas",
            missing.join("; ")
        )
        .into());
    }
    Ok(json!({"fields":fields,"expressions":f.graph.expressions}))
}
struct Reader<'a> {
    f: &'a mut Formulas,
    scans: HashSet<usize>,
    label: &'a str,
    expressions: HashSet<(usize, usize)>,
    plans: HashSet<(usize, usize)>,
}
impl Reader<'_> {
    fn source(&mut self, s: &Source, depth: usize) -> Result<(), crate::CoreError> {
        if let Some(id) = s.id {
            self.plan(id, depth)?;
        }
        if let Some(input) = &s.input {
            self.source(input, depth)?;
        }
        for &id in &s.dimensions {
            self.expression(id, depth)?;
        }
        if let Some(id) = s.dimension_filter {
            self.expression(id, depth)?;
        }
        Ok(())
    }
    fn plan(&mut self, id: usize, depth: usize) -> Result<(), crate::CoreError> {
        if !self.plans.insert((id, depth.min(1))) {
            return Ok(());
        }
        let p = self.f.plans.get(&id).ok_or("unknown reverse plan")?.clone();
        match p.tag.as_str() {
            "table" => {
                if depth == 0 && !self.scans.contains(&id) {
                    return Err(format!(
                        "{}: reverse formula reads a different physical table",
                        self.label
                    )
                    .into());
                }
                return Ok(());
            }
            "model" => {
                if depth > 0 {
                    if let Some(reverse) = p.reverse {
                        return self.plan(reverse, depth);
                    }
                }
                return Err(
                    format!("{}: reverse formula depends on a virtual model", self.label).into(),
                );
            }
            _ => {}
        }
        for input in [p.input, p.left, p.right]
            .into_iter()
            .flatten()
            .chain(p.branches)
        {
            self.plan(input, depth)?;
        }
        for condition in p.conditions {
            self.expression(condition, depth)?;
        }
        if let Some(s) = p.result_source {
            self.source(&s, depth)?;
        }
        Ok(())
    }
    fn expression(&mut self, id: usize, depth: usize) -> Result<(), crate::CoreError> {
        if !self.expressions.insert((id, depth.min(1))) {
            return Ok(());
        }
        let e = self.f.expr(id)?;
        if e.tag() == "unused" {
            return Err(format!("{}: reverse formula depends on unused data", self.label).into());
        }
        if e.tag() == "field" {
            let plan = e.id(crate::formula::Field::Plan)?;
            let field_name = e.text(crate::formula::Field::Name)?;
            self.plan(plan, depth)?;
            let p = self.f.plans.get(&plan).ok_or("unknown field plan")?.clone();
            if let Some(c) = p.schema.iter().find(|c| c.name == field_name) {
                if c.unused {
                    return Err(format!(
                        "{}: reverse formula depends on unused data: {}",
                        self.label, c.name
                    )
                    .into());
                }
                if let Some(expression) = c.expression {
                    self.expression(expression, depth)?;
                }
            }
            for branch in p.branches {
                if let Some(c) = self
                    .f
                    .plans
                    .get(&branch)
                    .and_then(|p| p.schema.iter().find(|c| c.name == field_name))
                    .cloned()
                {
                    if let Some(expression) = c.expression {
                        self.expression(expression, depth)?;
                    }
                }
            }
            return Ok(());
        }
        if e.tag() == "metric_relation" && e.flag(crate::formula::Field::Inverse) {
            self.expression(e.id(crate::formula::Field::Parent)?, depth)?;
            for name in [crate::formula::Field::Key, crate::formula::Field::Value] {
                self.expression(e.id(name)?, depth + 1)?;
            }
            let source: Source =
                serde_json::from_value(e.value(crate::formula::Field::ValueSource).clone())
                    .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
            self.source(&source, depth + 1)?;
            return Ok(());
        }
        for child in self.f.children(id)? {
            self.expression(child, depth)?;
        }
        for name in [
            crate::formula::Field::CandidateSource,
            crate::formula::Field::ValueSource,
            crate::formula::Field::MetricSource,
            crate::formula::Field::InputSource,
        ] {
            if !e.value(name).is_null() {
                let source: Source = serde_json::from_value(e.value(name).clone())
                    .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
                self.source(&source, depth)?;
            }
        }
        Ok(())
    }
}
fn validate(f: &mut Formulas, roots: &[Root], request: &Value) -> Result<Value, crate::CoreError> {
    let (target, actual) = (&roots[0], &roots[1]);
    let label = request["label"].as_str().unwrap_or("reverse_from");
    if actual.shape != "row" || actual.plan.is_none() {
        return Err(format!("{label}: reverse formula must return a row model").into());
    }
    if actual.project != target.project {
        return Err(format!("{label}: reverse formula belongs to another project").into());
    }
    let mut fields = Vec::new();
    for expected in &target.fields {
        if expected.unused {
            continue;
        }
        let value = actual
            .fields
            .iter()
            .find(|v| v.name == expected.name)
            .ok_or_else(|| {
                crate::CoreError::Invalid(format!("{label}: missing field {}", expected.name))
            })?;
        if value.unused {
            return Err(format!("{label}: field {} depends on unused data", expected.name).into());
        }
        let accepts_null = value.kind == "null" && expected.nullable;
        let is_a =
            crate::context::with_sets(|sets| sets.subtype(&value.type_key, &expected.type_key))?;
        if !accepts_null && !is_a || value.nullable && !expected.nullable {
            return Err(format!(
                "{label}: incompatible type for {}: {}, expected {}",
                expected.name, value.returns_name, expected.returns_name
            )
            .into());
        }
        fields.push(expected.name.clone());
    }
    let mut reader = Reader {
        f,
        scans: roots[2..]
            .iter()
            .map(|read| read.plan.ok_or("physical read has no plan"))
            .collect::<Result<_, _>>()?,
        label,
        expressions: HashSet::new(),
        plans: HashSet::new(),
    };
    if actual.unused {
        return Err(format!("{label}: reverse formula depends on unused data").into());
    }
    reader.source(&actual.source, 0)?;
    for field in &actual.fields {
        if fields.contains(&field.name) {
            reader.expression(field.expression, 0)?;
        }
    }
    Ok(json!({"fields":fields}))
}
pub(crate) fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    let graph: Graph = serde_json::from_value(request["graph"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid reverse graph: {e}")))?;
    let mut roots: Vec<Root> = serde_json::from_value(request["graph"]["roots"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid reverse roots: {e}")))?;
    for root in &mut roots {
        for field in &mut root.fields {
            field.kind = crate::context::with_sets(|sets| {
                crate::semantics::storage_kind(sets, &field.type_key)
            })?;
        }
    }
    let mut f = Formulas::new(graph)?;
    if roots.is_empty() {
        return Err("reverse_from expects a virtual row model".into());
    }
    match request["method"].as_str().unwrap_or("") {
        "prepare" => prepare(&f, &roots, request),
        "automatic" => automatic(&mut f, &roots, request),
        "validate" => validate(&mut f, &roots, request),
        method => Err(format!("unknown reverse operation {method}").into()),
    }
}

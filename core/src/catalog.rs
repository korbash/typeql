//! Persistent project declarations and plan metadata.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
type Id = usize;
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Source {
    #[serde(default)]
    pub tag: String,
    pub id: Option<Id>,
    pub input: Option<Box<Source>>,
    #[serde(default)]
    pub dimensions: Vec<Id>,
    #[serde(default)]
    pub dimension_metrics: Vec<u64>,
    pub dimension_filter: Option<Id>,
    pub key: Option<String>,
    pub dependency_tag: Option<String>,
    #[serde(default)]
    pub conditions: Vec<u64>,
    #[serde(default)]
    pub alternatives: Vec<Source>,
    #[serde(default)]
    pub branches: Vec<Source>,
    /// Preserve transport metadata without keeping a second raw source record.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}
impl Source {
    pub(crate) fn plan(&self) -> Option<Id> {
        self.id
            .or_else(|| self.input.as_ref().and_then(|v| v.plan()))
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Column {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub unique: bool,
    pub physical: Option<Physical>,
    pub expression: Option<Id>,
    pub formula: Option<Id>,
    #[serde(default)]
    pub unused: bool,
    pub value_type: Option<String>,
    pub type_key: Option<String>,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Physical {
    pub table: String,
    pub column: String,
    pub source_name: Option<String>,
    pub unique: Option<bool>,
    pub nullable: Option<bool>,
    pub grain: Option<Value>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Plan {
    pub id: Id,
    pub tag: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub schema: Vec<Column>,
    pub identity: Option<String>,
    pub table: Option<String>,
    pub reverse: Option<Id>,
    pub input: Option<Id>,
    pub left: Option<Id>,
    pub right: Option<Id>,
    #[serde(default)]
    pub branches: Vec<Id>,
    #[serde(default)]
    pub conditions: Vec<Id>,
    #[serde(default)]
    pub rows: Vec<BTreeMap<String, Value>>,
    pub result_source: Option<Source>,
    #[serde(default)]
    pub variants: Vec<BTreeMap<String, String>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MetricShape {
    Scalar,
    Row,
    Struct,
    Pair,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Refinement {
    pub target: String,
    pub subtype: String,
    #[serde(default)]
    pub preserve_null: bool,
}
/// Canonical metric metadata. Lua owns callable declarations and source locations.
/// Production reads share Rc snapshots; full copies are only available in tests
/// that exercise copy-on-write mutation.
#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Metric {
    pub id: u64,
    pub shape: MetricShape,
    #[serde(rename = "type")]
    pub dtype: String,
    pub returns: String,
    pub source: Value,
    pub source_id: crate::sources::Id,
    pub expression: Option<usize>,
    pub formula: Option<usize>,
    pub plan: Option<u64>,
    pub name: Option<String>,
    pub doc: Option<String>,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub unused: bool,
    pub unused_origins: Option<Vec<String>>,
    #[serde(default)]
    pub fields: BTreeMap<String, u64>,
    #[serde(default)]
    pub semantic_fields: BTreeMap<String, u64>,
    #[serde(default)]
    pub ordered_fields: Vec<u64>,
    #[serde(default)]
    pub parents: Vec<u64>,
    #[serde(default)]
    pub true_refinements: Vec<Refinement>,
    #[serde(default)]
    pub false_refinements: Vec<Refinement>,
}
#[derive(Default)]
pub(crate) struct Catalog {
    pub plans: HashMap<u64, Plan>,
    pub declarations: HashMap<u64, Value>,
    pub metrics: HashMap<u64, Rc<Metric>>,
    pub sources: crate::sources::Registry,
    pub runtime_targets: HashMap<u64, u64>,
    pub dimension_sources: HashMap<(u64, String), Value>,
}
pub(crate) fn evaluate(request: &Value) -> Result<Value, String> {
    if request["nodes"].is_array() {
        crate::sets::with_engine(|engine| {
            for node in request["nodes"].as_array().unwrap() {
                let node: crate::sets::Node =
                    serde_json::from_value(node.clone()).map_err(|e| e.to_string())?;
                engine.insert(node);
            }
            Ok(())
        })?;
    }
    crate::context::with(|context| {
        let mut catalog = context.catalog.borrow_mut();
        match request["method"].as_str().unwrap_or("") {
            "source" => {
                catalog.dimension_sources.insert(
                    (
                        request["project"]
                            .as_u64()
                            .ok_or("missing source project")?,
                        request["type"]
                            .as_str()
                            .ok_or("missing source dimension")?
                            .into(),
                    ),
                    request["source"].clone(),
                );
                Ok(json!(true))
            }
            "variants" => {
                let plan = request["plan"].as_u64().ok_or("missing variant source")?;
                let variants = serde_json::from_value(request["variants"].clone())
                    .map_err(|e| format!("invalid row variants: {e}"))?;
                catalog
                    .plans
                    .get_mut(&plan)
                    .ok_or("unknown variant source")?
                    .variants = variants;
                Ok(json!(true))
            }
            "target" => {
                catalog.runtime_targets.insert(
                    request["runtime"]
                        .as_u64()
                        .ok_or("missing declaration handle")?,
                    request["plan"].as_u64().ok_or("missing target plan")?,
                );
                Ok(json!(true))
            }
            "reverse" => {
                let plan = request["plan"].as_u64().ok_or("missing reverse plan")?;
                catalog
                    .plans
                    .get_mut(&plan)
                    .ok_or("unknown reverse plan")?
                    .reverse = Some(
                    request["reverse"]
                        .as_u64()
                        .ok_or("missing reverse source")? as usize,
                );
                Ok(json!(true))
            }
            "register" => {
                for plan in request["plans"].as_array().into_iter().flatten() {
                    let mut plan: Plan = serde_json::from_value(plan.clone())
                        .map_err(|e| format!("invalid plan declaration: {e}"))?;
                    if plan.reverse.is_none() {
                        plan.reverse = catalog.plans.get(&(plan.id as u64)).and_then(|p| p.reverse);
                    }
                    if plan.variants.is_empty() {
                        plan.variants = catalog
                            .plans
                            .get(&(plan.id as u64))
                            .map(|p| p.variants.clone())
                            .unwrap_or_default();
                    }
                    catalog.plans.insert(plan.id as u64, plan);
                }
                for declaration in request["declarations"].as_array().into_iter().flatten() {
                    catalog.declarations.insert(
                        declaration["id"].as_u64().ok_or("missing declaration ID")?,
                        declaration.clone(),
                    );
                }
                Ok(json!(true))
            }
            method => Err(format!("unknown catalog operation {method}")),
        }
    })
}

pub(crate) fn resolve(request: &mut Value) -> Result<(), String> {
    crate::context::with(|context| {
        let catalog = context.catalog.borrow();
        if request["method"] == "interface" {
            let mut fields = serde_json::Map::new();
            if let Some(receiver) = request["receiver_metric"]
                .as_u64()
                .and_then(|id| catalog.metrics.get(&id))
            {
                for (name, id) in receiver.fields.iter().chain(&receiver.semantic_fields) {
                    if let Some(metric) = catalog.metrics.get(id) {
                        fields
                            .entry(name.clone())
                            .or_insert(serde_json::to_value(metric).map_err(|e| e.to_string())?);
                    }
                }
            }
            request["receiver_fields"] = json!(fields);
        }
        if request["method"] == "matrix" && request["project"].is_u64() {
            let mut declarations: Vec<_> = catalog
                .declarations
                .values()
                .filter(|d| d["project"] == request["project"])
                .cloned()
                .collect();
            declarations.sort_by_key(|d| d["id"].as_u64());
            request["declarations"] = json!(declarations);
        } else if let Some(declarations) = request
            .get_mut("declarations")
            .and_then(Value::as_array_mut)
        {
            for descriptor in declarations {
                if let Some(id) = descriptor["declaration"].as_u64() {
                    let original = catalog
                        .declarations
                        .get(&id)
                        .ok_or("unknown registered declaration")?;
                    for key in ["domain", "result", "name", "identity"] {
                        if descriptor[key].is_null() {
                            descriptor[key] = original[key].clone();
                        }
                    }
                }
            }
        }
        Ok(())
    })
}

pub(crate) fn metric(id: &Value) -> Result<Value, String> {
    crate::context::with(|context| {
        crate::diagnostics::add(&context.stats.metric_serializations, 1);
        let catalog = context.catalog.borrow();
        let metric = catalog
            .metrics
            .get(&id.as_u64().ok_or("missing metric handle")?)
            .ok_or("unknown metric handle")?;
        let mut metric = serde_json::to_value(metric).map_err(|e| e.to_string())?;
        let id = metric["source_id"]
            .as_u64()
            .ok_or("missing canonical metric source")?;
        metric["source_key"] = json!(catalog.sources.key(id)?);
        metric["source_data"] = catalog.sources.expand(id)?;
        Ok(metric)
    })
}
pub(crate) fn source(project: u64, dtype: &str) -> Result<Value, String> {
    crate::context::with(|context| {
        context
            .catalog
            .borrow()
            .dimension_sources
            .get(&(project, dtype.into()))
            .cloned()
            .ok_or_else(|| format!("dimension has no registered source: {dtype}"))
    })
}

pub(crate) fn metric_data(id: u64) -> Result<Rc<Metric>, String> {
    crate::context::with(|c| {
        crate::diagnostics::add(&c.stats.metric_reads, 1);
        c.catalog
            .borrow()
            .metrics
            .get(&id)
            .cloned()
            .ok_or("unknown metric handle".into())
    })
}

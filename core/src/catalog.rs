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
pub struct Column<T = String> {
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
    pub type_key: Option<T>,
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
pub struct Plan<T = String, S = Source> {
    pub id: Id,
    pub tag: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub schema: Vec<Column<T>>,
    pub identity: Option<String>,
    /// A newly declared dimension has its own fact identity, even when its
    /// fields are projected from another dimension. Views leave this unset.
    #[serde(default)]
    pub fact_domain: Option<String>,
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
    pub result_source: Option<S>,
    #[serde(default)]
    pub variants: Vec<BTreeMap<String, String>>,
    #[serde(default)]
    pub projections: BTreeMap<String, BTreeMap<String, String>>,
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
pub(crate) struct Refinement<T = String> {
    pub target: T,
    pub subtype: T,
    #[serde(default)]
    pub preserve_null: bool,
}
/// Canonical metric metadata. Lua owns callable declarations and source locations.
/// Production reads share Rc snapshots; full copies are only available in tests
/// that exercise copy-on-write mutation.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Location {
    pub path: String,
    pub line: i64,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Materialization {
    pub database: String,
    pub table: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct MetricPhysical<T = String> {
    pub table: String,
    pub column: String,
    pub source_name: Option<String>,
    pub unique: Option<bool>,
    pub nullable: Option<bool>,
    pub grain: Option<Value>,
    pub r#type: Option<T>,
    pub semantic_type: Option<T>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Annotations<T = String> {
    pub definition: Option<Location>,
    pub source_definition: Option<Location>,
    pub materialization_definition: Option<Location>,
    pub physical: Option<MetricPhysical<T>>,
    pub materialization: Option<Materialization>,
    pub materialization_origin: Option<u64>,
    #[serde(default)]
    pub is_result: bool,
    #[serde(default)]
    pub components: Vec<u64>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Metric<T = String> {
    pub id: u64,
    pub project_id: Option<u64>,
    #[serde(default)]
    pub annotations: Annotations<T>,
    pub shape: MetricShape,
    #[serde(rename = "type")]
    pub dtype: T,
    pub returns: T,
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
    pub true_refinements: Vec<Refinement<T>>,
    #[serde(default)]
    pub false_refinements: Vec<Refinement<T>>,
}
impl Metric {
    pub(crate) fn source(&self) -> Value {
        json!({"source_id":self.source_id})
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct DimensionSource {
    pub(crate) plan: Option<u64>,
    pub(crate) identity: Option<String>,
    pub(crate) expression: Option<usize>,
    pub(crate) source_id: Option<u64>,
}
pub(crate) struct Catalog {
    pub plans: crate::storage::ObjectMap<u64, Plan>,
    pub declarations: crate::storage::ObjectMap<u64, Value>,
    pub metrics: crate::storage::ObjectMap<u64, Rc<Metric>>,
    pub sources: crate::sources::Registry,
    pub runtime_targets: HashMap<u64, u64>,
    pub dimension_sources: crate::storage::ObjectMap<(u64, String), DimensionSource>,
    active_plans: std::collections::HashSet<u64>,
    active_declarations: std::collections::HashSet<u64>,
    restored: bool,
}
impl Catalog {
    pub(crate) fn new(store: Rc<crate::storage::Store>) -> Self {
        use crate::storage::{ObjectMap, Role};
        Self {
            plans: ObjectMap::new(Rc::clone(&store), Role::Plan),
            declarations: ObjectMap::new(Rc::clone(&store), Role::Declaration),
            metrics: ObjectMap::new(Rc::clone(&store), Role::Metric),
            sources: crate::sources::Registry::new(Rc::clone(&store)),
            runtime_targets: HashMap::new(),
            dimension_sources: ObjectMap::new(store, Role::DimensionSource),
            active_plans: Default::default(),
            active_declarations: Default::default(),
            restored: false,
        }
    }
    pub(crate) fn flush(&mut self) -> Result<(), String> {
        let sources = &self.sources;
        self.plans.flush_with(|plan| {
            let mut plan = plan.clone();
            if let Some(source) = plan.result_source.take() {
                let id = sources.snapshot(&source)?;
                plan.result_source = Some(Source {
                    tag: "stored".into(),
                    extra: BTreeMap::from([("source_id".into(), json!(id))]),
                    ..Source::default()
                });
            }
            Ok(plan)
        })?;
        let targets = &self.runtime_targets;
        self.declarations.flush_with(|declaration| {
            let mut declaration = declaration.clone();
            if let Some(runtime) = declaration["application"]["source_type"]["_runtime"].as_u64() {
                declaration["application"]["source_type"] = targets
                    .get(&runtime)
                    .map(|id| json!({"tag":"plan","id":id}))
                    .unwrap_or(Value::Null);
            }
            Ok(declaration)
        })?;
        self.metrics.flush()?;
        self.sources.flush()?;
        self.dimension_sources.flush()
    }
    pub(crate) fn clear_decoded(&mut self) {
        self.plans.clear_decoded();
        self.declarations.clear_decoded();
        self.metrics.clear_decoded();
        self.sources.clear_decoded();
        self.dimension_sources.clear_decoded();
    }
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
            "restore" => {
                catalog.restored = true;
                Ok(json!(true))
            }
            "metric_get" => serde_json::to_value(
                catalog
                    .metrics
                    .get(&request["id"].as_u64().ok_or("missing metric ID")?)
                    .ok_or("unknown metric")?,
            )
            .map_err(|e| e.to_string()),
            "plan_get" => serde_json::to_value(
                catalog
                    .plans
                    .get(&request["id"].as_u64().ok_or("missing plan ID")?)
                    .ok_or("unknown plan")?,
            )
            .map_err(|e| e.to_string()),
            "source_id" => {
                let source = &request["source"];
                let id = if let Some(runtime) = source["_runtime"].as_u64() {
                    catalog.sources.runtime_id(runtime)?
                } else {
                    catalog.sources.bind(source, None)?
                };
                Ok(json!(id))
            }
            "source_get" => catalog
                .sources
                .expand(request["id"].as_u64().ok_or("missing source ID")?),
            "source_node" => serde_json::to_value(
                catalog
                    .sources
                    .get(request["id"].as_u64().ok_or("missing source ID")?)?,
            )
            .map_err(|e| e.to_string()),
            "source" => {
                let input = &request["source"];
                let source_id = if input["source"].is_object() {
                    Some(catalog.sources.bind(&input["source"], None)?)
                } else {
                    None
                };
                let source = DimensionSource {
                    plan: input["plan"].as_u64(),
                    identity: input["identity"].as_str().map(str::to_owned),
                    expression: input["expression"].as_u64().map(|id| id as usize),
                    source_id,
                };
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
                    source,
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
                    let already_bound = !catalog.active_plans.insert(plan.id as u64);
                    if already_bound && plan.reverse.is_none() {
                        plan.reverse = catalog.plans.get(&(plan.id as u64)).and_then(|p| p.reverse);
                    }
                    if already_bound && plan.variants.is_empty() {
                        plan.variants = catalog
                            .plans
                            .get(&(plan.id as u64))
                            .map(|p| p.variants.clone())
                            .unwrap_or_default();
                    }
                    catalog.plans.insert(plan.id as u64, plan);
                }
                for declaration in request["declarations"].as_array().into_iter().flatten() {
                    catalog
                        .active_declarations
                        .insert(declaration["id"].as_u64().ok_or("missing declaration ID")?);
                    catalog.declarations.insert(
                        declaration["id"].as_u64().ok_or("missing declaration ID")?,
                        declaration.clone(),
                    );
                    if let (Some(project), Some(name)) = (
                        declaration["project"].as_u64(),
                        declaration["name"].as_str(),
                    ) {
                        if context.store.is_scope(project)? {
                            context.store.evaluate(&json!({"method":"bind","scope_id":project,"name":name,"target_id":declaration["id"],
                                "path":declaration["definition"]["path"],"line":declaration["definition"]["line"],"doc":declaration["doc"]}))?;
                        }
                    }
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
                .filter(|d| {
                    d["project"] == request["project"]
                        && d["id"].as_u64().is_some_and(|id| {
                            catalog.restored || catalog.active_declarations.contains(&id)
                        })
                })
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
        metric["source"] = catalog.sources.handle(id);
        metric["source_data"] = catalog.sources.expand(id)?;
        Ok(metric)
    })
}
pub(crate) fn source(project: u64, dtype: &str) -> Result<Value, String> {
    crate::context::with(|context| {
        let source = context
            .catalog
            .borrow()
            .dimension_sources
            .get(&(project, dtype.into()))
            .ok_or_else(|| format!("dimension has no registered source: {dtype}"))?;
        Ok(
            json!({"plan":source.plan,"identity":source.identity,"expression":source.expression,"source":source.source_id.map(|id|json!({"source_id":id}))}),
        )
    })
}

pub(crate) fn metric_data(id: u64) -> Result<Rc<Metric>, String> {
    crate::context::with(|c| {
        crate::diagnostics::add(&c.stats.metric_reads, 1);
        c.catalog
            .borrow()
            .metrics
            .get(&id)
            .ok_or("unknown metric handle".into())
    })
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    #[test]
    fn membership_source_survives_a_fresh_owner_without_lua_runtime_aliases() {
        let store = crate::storage::Store::memory().unwrap();
        let (project, source_id);
        {
            let context = Rc::new(crate::context::CoreContext::new(Rc::clone(&store)));
            (project, source_id) = crate::context::enter(context, || {
                crate::context::with(|c| c.command("begin")).unwrap();
                let project = store
                    .evaluate(&json!({"method":"scope","selector":"project"}))
                    .unwrap()
                    .as_u64()
                    .unwrap();
                crate::sets::with_engine(|engine| {
                    engine.insert(crate::sets::Node::syntax("0".into(), "empty"));
                    Ok(())
                })
                .unwrap();
                let expression = crate::arena::put(json!({"tag":"literal","value":1})).unwrap();
                let runtime = crate::allocate();
                let source_id = crate::context::with(|c| {
                    let mut catalog = c.catalog.borrow_mut();
                    let id = catalog.sources.register(&json!({"tag":"unit"})).unwrap();
                    catalog
                        .sources
                        .bind_id(&json!({"_runtime":runtime}), id)
                        .unwrap();
                    id
                });
                evaluate(&json!({"method":"source","project":project,"type":"0","source":{"expression":expression,"source":{"_runtime":runtime}}})).unwrap();
                crate::context::with(|c| c.command("commit")).unwrap();
                (project, source_id)
            });
        }
        crate::context::enter(
            Rc::new(crate::context::CoreContext::new(Rc::clone(&store))),
            || {
                assert_eq!(
                    source(project, "0").unwrap()["source"]["source_id"],
                    source_id
                );
                let audit = store.evaluate(&json!({"method":"audit"})).unwrap();
                assert_eq!(audit["valid"], true, "{audit}");
            },
        );
    }
}

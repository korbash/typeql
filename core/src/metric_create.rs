//! One creation draft. Parents are handles into the canonical metric catalog;
//! inferred state and dependency edges are never supplied as duplicate records.
use crate::catalog::{Metric, MetricShape, Refinement};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
pub(crate) struct Draft {
    pub(crate) project_id: Option<u64>,
    #[serde(default)]
    pub(crate) annotations: crate::catalog::Annotations,
    pub(crate) shape: MetricShape,
    pub(crate) source: Value,
    pub(crate) source_data: Option<Value>,
    #[serde(skip)]
    pub(crate) source_id: Option<crate::sources::Id>,
    pub(crate) plan: Option<u64>,
    pub(crate) name: Option<String>,
    pub(crate) doc: Option<String>,
    #[serde(default)]
    pub(crate) unique: bool,
    pub(crate) nullable: Option<bool>,
    #[serde(default)]
    pub(crate) explicit_returns: bool,
    #[serde(default)]
    pub(crate) unused: bool,
    pub(crate) unused_origins: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) parents: Vec<u64>,
    #[serde(default)]
    pub(crate) ordered_fields: Vec<u64>,
    #[serde(default)]
    pub(crate) fields: BTreeMap<String, u64>,
    #[serde(default)]
    pub(crate) semantic_fields: BTreeMap<String, u64>,
    #[serde(default)]
    pub(crate) true_refinements: Vec<Refinement>,
    #[serde(default)]
    pub(crate) false_refinements: Vec<Refinement>,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            project_id: None,
            annotations: Default::default(),
            shape: MetricShape::Scalar,
            source: Value::Null,
            source_data: None,
            source_id: None,
            plan: None,
            name: None,
            doc: None,
            unique: false,
            nullable: None,
            explicit_returns: false,
            unused: false,
            unused_origins: None,
            parents: Vec::new(),
            ordered_fields: Vec::new(),
            fields: BTreeMap::new(),
            semantic_fields: BTreeMap::new(),
            true_refinements: Vec::new(),
            false_refinements: Vec::new(),
        }
    }
}
/// Semantic properties of a parent; adapters supply these from native call
/// inputs or an immutable saved value, with no catalog/handle in the inference.
#[derive(Clone, Debug)]
pub(crate) struct ParentProperties {
    pub shape: MetricShape,
    pub nullable: bool,
    pub unused: bool,
    pub unused_origins: Option<Vec<String>>,
}
impl From<&Metric> for ParentProperties {
    fn from(metric: &Metric) -> Self {
        Self {
            shape: metric.shape,
            nullable: metric.nullable,
            unused: metric.unused,
            unused_origins: metric.unused_origins.clone(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Properties {
    pub nullable: bool,
    pub unused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unused_origins: Option<Vec<String>>,
}
pub(crate) struct PropertyDeclaration<'a> {
    pub shape: MetricShape,
    pub nullable: Option<bool>,
    pub explicit_returns: bool,
    pub unused: bool,
    pub unused_origins: Option<&'a [String]>,
    pub name: Option<&'a str>,
}
/// One semantic body, independent of transport and native storage. An explicit
/// contract controls nullability; unused origins propagate in stable order.
pub(crate) fn infer_properties(
    declaration: PropertyDeclaration<'_>,
    parents: &[ParentProperties],
) -> Properties {
    let nullable = declaration.nullable.unwrap_or_else(|| {
        !declaration.explicit_returns
            && declaration.shape == MetricShape::Scalar
            && parents
                .iter()
                .any(|p| p.shape == MetricShape::Scalar && p.nullable)
    });
    let mut unused = declaration.unused;
    let mut origins = declaration.unused_origins.map(<[String]>::to_vec);
    if unused {
        if origins.is_none() {
            origins = Some(vec![declaration.name.unwrap_or("<unused metric>").into()]);
        }
    } else {
        let mut found = BTreeSet::new();
        for parent in parents.iter().filter(|p| p.unused) {
            unused = true;
            found.extend(parent.unused_origins.iter().flatten().cloned());
        }
        if unused && !found.is_empty() {
            origins = Some(found.into_iter().collect());
        }
    }
    Properties {
        nullable,
        unused,
        unused_origins: origins,
    }
}
impl Draft {
    fn infer(&self, parents: &[std::rc::Rc<Metric>]) -> Properties {
        infer_properties(
            PropertyDeclaration {
                shape: self.shape,
                nullable: self.nullable,
                explicit_returns: self.explicit_returns,
                unused: self.unused,
                unused_origins: self.unused_origins.as_deref(),
                name: self.name.as_deref(),
            },
            &parents
                .iter()
                .map(|p| ParentProperties::from(p.as_ref()))
                .collect::<Vec<_>>(),
        )
    }
}
pub(crate) fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    let draft: Draft = serde_json::from_value(request["metric"].clone())
        .map_err(|e| crate::CoreError::Invalid(format!("invalid metric draft: {e}")))?;
    create(request, draft)
}
pub(crate) fn create(request: &Value, mut draft: Draft) -> Result<Value, crate::CoreError> {
    // Validate source handles before any formula/type allocation. Lua only
    // confirms updates after the complete metric response succeeds.
    let source_id = if let Some(id) = draft.source_id {
        id
    } else {
        crate::context::with(|c| {
            let mut catalog = c.catalog.borrow_mut();
            catalog.sources.update(&request["source_updates"])?;
            catalog
                .sources
                .bind(&draft.source, draft.source_data.as_ref())
        })?
    };
    let parents = draft
        .parents
        .iter()
        .map(|id| crate::catalog::metric_data(*id))
        .collect::<Result<Vec<_>, _>>()?;
    for check in request["checks"].as_array().into_iter().flatten() {
        crate::metrics::evaluate(check)?;
    }
    let metadata = draft.infer(&parents);
    let mut scalar_request = request["scalar"].clone();
    scalar_request["add_null"] = json!(metadata.nullable);
    let scalar = crate::set_requests::evaluate(&scalar_request)?;
    let mut out = json!({"metadata":metadata,"scalar":scalar});
    for key in ["expression", "formula"] {
        let mut node = request[key].clone();
        if request["builder"]["tag"] == "membership" {
            node = crate::lowering::membership(
                &request["builder"]["semantics"],
                request["builder"][key].clone(),
            )?;
        }
        if request["builder"]["tag"] == "binary" {
            node = json!({"tag":"binary","operator":request["builder"]["operator"],
                "left":request["builder"]["left"][key],"right":request["builder"]["right"][key]});
        }
        if !node.is_null() {
            out[key] = crate::arena::put_described(node)?;
        }
    }
    let expression = out["expression"]["id"].as_u64().map(|v| v as usize);
    let formula = out["formula"]["id"]
        .as_u64()
        .map(|v| v as usize)
        .or(expression);
    if request["builder"]["tag"] == "membership" {
        let target = request["builder"]["semantics"]["left"]
            .as_str()
            .ok_or("missing membership type")?;
        let key = crate::arena::keys(&[request["builder"]["formula"].clone()])?[0]
            .as_str()
            .ok_or("missing membership value key")?
            .to_owned();
        let inverse = crate::context::with_sets(|e| e.negate(target))?;
        draft.true_refinements.push(crate::catalog::Refinement {
            target: key.clone(),
            subtype: target.into(),
            preserve_null: false,
        });
        draft.false_refinements.push(crate::catalog::Refinement {
            target: key,
            subtype: inverse,
            preserve_null: true,
        });
        out["refinements"] = json!({"true":draft.true_refinements,"false":draft.false_refinements});
    }
    let mut project_id = draft.project_id;
    if project_id.is_none() {
        for id in &draft.parents {
            if let Some(metric) = crate::context::with(|c| c.catalog.borrow().metrics.get(id))? {
                project_id = metric.project_id;
                if project_id.is_some() {
                    break;
                }
            }
        }
    }
    let mut metric = Metric {
        id: 0,
        project_id,
        annotations: draft.annotations,
        shape: draft.shape,
        dtype: out["scalar"]["value"]["type"]
            .as_str()
            .ok_or("missing metric type")?
            .into(),
        returns: out["scalar"]["value"]["returns"]
            .as_str()
            .ok_or("missing metric result type")?
            .into(),
        nullable: out["scalar"]["value"]["nullable"] == true,
        source_id,
        expression,
        formula,
        plan: draft.plan,
        name: draft.name,
        doc: draft.doc,
        unique: draft.unique,
        unused: metadata.unused,
        unused_origins: metadata.unused_origins,
        fields: draft.fields,
        semantic_fields: draft.semantic_fields,
        ordered_fields: draft.ordered_fields,
        parents: draft.parents,
        true_refinements: draft.true_refinements,
        false_refinements: draft.false_refinements,
    };
    let mut identity = metric.clone();
    identity.annotations.definition = None;
    identity.annotations.source_definition = None;
    identity.annotations.materialization_definition = None;
    metric.id = crate::context::with(|c| c.store.intern_handle("metric-instance", &identity))?;
    out["id"] = json!(metric.id);
    crate::context::with(|c| {
        c.catalog
            .borrow_mut()
            .metrics
            .insert(metric.id, std::rc::Rc::new(metric))
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn create(metric: Value) -> Result<Value, crate::CoreError> {
        evaluate(
            &json!({"metric":metric,"scalar":{"method":"scalar_result","left":"number","null":"null","nodes":[
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number"},{"key":"null","tag":"atom","name":"Null"}]}}),
        )
    }
    #[test]
    fn creation_reads_current_parents_and_honors_explicit_nullability() {
        crate::context::enter(
            std::rc::Rc::new(crate::context::CoreContext::default()),
            || {
                let parent = create(json!({"shape":"scalar","source":{"tag":"unit"},"name":"Hidden","nullable":true,"unused":true})).unwrap()["id"].as_u64().unwrap();
                let draft = json!({"shape":"scalar","source":{"tag":"unit"},"parents":[parent]});
                let child = create(draft.clone()).unwrap();
                assert_eq!(child["scalar"]["value"]["nullable"], true);
                assert_eq!(child["metadata"]["unused_origins"], json!(["Hidden"]));
                for override_field in ["nullable", "explicit_returns"] {
                    let mut explicit = draft.clone();
                    explicit[override_field] = json!(override_field == "explicit_returns");
                    assert_eq!(
                        create(explicit).unwrap()["scalar"]["value"]["nullable"],
                        false
                    );
                }
                let snapshot = crate::catalog::metric_data(parent).unwrap();
                assert!(std::rc::Rc::ptr_eq(
                    &snapshot,
                    &crate::catalog::metric_data(parent).unwrap()
                ));
                crate::context::with(|c| {
                    let mut catalog = c.catalog.borrow_mut();
                    let metric =
                        std::rc::Rc::make_mut(catalog.metrics.get_mut(&parent).unwrap().unwrap());
                    metric.nullable = false;
                    metric.unused = false;
                    metric.unused_origins = None;
                });
                assert!(snapshot.unused && snapshot.nullable);
                let current = create(draft).unwrap();
                assert_eq!(current["scalar"]["value"]["nullable"], false);
                assert_eq!(current["metadata"]["unused"], false);
                assert_eq!(
                    crate::dependencies::evaluate(&json!({"method":"origins","id":current["id"]}))
                        .unwrap(),
                    json!([])
                );
                let before = crate::context::with(|c| c.catalog.borrow().metrics.len());
                assert!(create(
                    json!({"shape":"scalar","source":{"tag":"unit"},"parents":[u64::MAX]})
                )
                .is_err());
                assert_eq!(
                    crate::context::with(|c| c.catalog.borrow().metrics.len()),
                    before
                );
            },
        );
    }
}

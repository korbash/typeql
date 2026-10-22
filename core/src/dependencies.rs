//! Dependencies are registered with metric creation and traversed in Rust.
use crate::catalog::Catalog;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};
struct Traversal<'a> {
    catalog: &'a Catalog,
    metrics: HashSet<u64>,
    sources: HashSet<crate::sources::Id>,
    origins: BTreeSet<String>,
}
impl Traversal<'_> {
    fn source(&mut self, id: crate::sources::Id) -> Result<(), crate::CoreError> {
        if !self.sources.insert(id) {
            return Ok(());
        }
        let source = self.catalog.sources.get(id)?;
        if source
            .data
            .dependency_tag
            .as_deref()
            .unwrap_or(&source.data.tag)
            != "group"
        {
            for id in &source.data.conditions {
                self.metric(*id)?;
            }
            for id in source.branches.iter().chain(&source.alternatives) {
                self.source(*id)?;
            }
        }
        if let Some(id) = source.input {
            self.source(id)?;
        }
        Ok(())
    }
    fn metric(&mut self, id: u64) -> Result<(), crate::CoreError> {
        if !self.metrics.insert(id) {
            return Ok(());
        }
        let metric = self
            .catalog
            .metrics
            .get(&id)?
            .ok_or("unknown dependency metric")?;
        if metric.unused {
            if let Some(origins) = &metric.unused_origins {
                self.origins.extend(origins.iter().cloned());
            } else {
                self.origins
                    .insert(metric.name.clone().unwrap_or_else(|| "<unknown>".into()));
            }
        }
        let children: Vec<_> = metric
            .parents
            .iter()
            .chain(&metric.ordered_fields)
            .copied()
            .collect();
        let source = metric.source_id;
        for id in children {
            self.metric(id)?;
        }
        self.source(source)
    }
}
pub fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    match request["method"].as_str().unwrap_or("") {
        "origins" => crate::context::with(|context| {
            let catalog = context.catalog.borrow();
            let mut traversal = Traversal {
                catalog: &catalog,
                metrics: HashSet::new(),
                sources: HashSet::new(),
                origins: BTreeSet::new(),
            };
            traversal.metric(request["id"].as_u64().ok_or("missing dependency root")?)?;
            Ok(json!(traversal.origins))
        }),
        method => Err(format!("unknown dependency operation {method}").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_current_canonical_metrics_through_cycles_and_filter_conditions() {
        crate::context::enter(
            std::rc::Rc::new(crate::context::CoreContext::default()),
            || {
                crate::context::with(|c| {
                    let mut catalog = c.catalog.borrow_mut();
                    let filtered = catalog.sources.register(&json!({"tag":"filter","key":"filter","conditions":[2],"input":{"tag":"unit"}})).unwrap();
                    let unit = catalog.sources.register(&json!({"tag":"unit"})).unwrap();
                    for (id, name, parents, source) in [
                        (1, "result", vec![2], filtered),
                        (2, "hidden", vec![1], unit),
                    ] {
                        let metric = serde_json::from_value(json!({"id":id,"shape":"scalar","type":"0","returns":"0", "source":{"tag":"unit"},"source_id":source,"name":name,"parents":parents})).unwrap();
                        catalog
                            .metrics
                            .insert(id, std::rc::Rc::new(metric))
                            .unwrap();
                    }
                    let hidden =
                        std::rc::Rc::make_mut(catalog.metrics.get_mut(&2).unwrap().unwrap());
                    hidden.unused = true;
                    hidden.unused_origins = Some(vec!["missing".into()]);
                });
                assert_eq!(
                    evaluate(&json!({"method":"origins","id":1})).unwrap(),
                    json!(["missing"])
                );
                crate::context::with(|c| {
                    std::rc::Rc::make_mut(
                        c.catalog.borrow_mut().metrics.get_mut(&2).unwrap().unwrap(),
                    )
                    .unused = false
                });
                assert_eq!(
                    evaluate(&json!({"method":"origins","id":1})).unwrap(),
                    json!([])
                );
            },
        );
    }
}

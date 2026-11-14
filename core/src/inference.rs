//! Native input conversion for the shared typed formula inference kernel.
use crate::catalog::{Metric, Plan};
use crate::semantic_plan::inference as kernel;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
type Result<T> = std::result::Result<T, crate::CoreError>;
struct Native<'a> {
    plans: &'a crate::storage::ObjectMap<u64, Plan>,
    types: HashMap<usize, String>,
    guards: HashMap<usize, kernel::GuardBranches>,
}
impl kernel::Provider for Native<'_> {
    fn node(&self, id: usize) -> Result<Option<kernel::Node>> {
        Ok(Some(crate::arena::typed(id)?.try_map_refs(
            &mut Ok,
            &mut Ok,
            &mut |_| Ok(()),
        )?))
    }
    fn dtype(&self, id: usize) -> Option<&str> {
        self.types.get(&id).map(String::as_str)
    }
    fn guards(&self, id: usize) -> kernel::GuardBranches {
        self.guards.get(&id).cloned().unwrap_or_default()
    }
    fn plan(&self, id: usize) -> Result<Option<kernel::Plan>> {
        Ok(self.plans.get(&(id as u64))?.map(|p| kernel::Plan {
            tag: p.tag,
            variants: p.variants,
            branches: p.branches,
            input: p.input,
            schema: p
                .schema
                .into_iter()
                .map(|c| kernel::Field {
                    name: c.name,
                    dtype: c.type_key,
                    nullable: c.nullable,
                    formula: c.formula.or(c.expression),
                })
                .collect(),
        }))
    }
}
pub(crate) fn result(
    id: usize,
    fallback: &str,
    parents: &[crate::metric_operation::Operand],
    source: crate::sources::Id,
    semantics: &Value,
) -> Result<String> {
    let mut types = HashMap::new();
    let mut metrics = Vec::new();
    fn collect(
        m: std::rc::Rc<Metric>,
        types: &mut HashMap<usize, String>,
        seen: &mut HashSet<u64>,
        metrics: &mut Vec<std::rc::Rc<Metric>>,
    ) -> Result<()> {
        if !seen.insert(m.id) {
            return Ok(());
        }
        for id in &m.parents {
            collect(crate::catalog::metric_data(*id)?, types, seen, metrics)?;
        }
        if let Some(id) = m.formula.or(m.expression) {
            types.insert(id, m.returns.clone());
        }
        metrics.push(m);
        Ok(())
    }
    let mut seen = HashSet::new();
    for p in parents {
        if let Some(id) = p.id {
            collect(
                crate::catalog::metric_data(id)?,
                &mut types,
                &mut seen,
                &mut metrics,
            )?;
        }
    }
    types.insert(id, fallback.into());
    let expressions: Vec<_> = types.keys().copied().collect();
    let keys = crate::arena::keys(&expressions.iter().map(|id| json!(id)).collect::<Vec<_>>())?;
    let mut by_key = HashMap::<String, Vec<usize>>::new();
    for (id, key) in expressions.into_iter().zip(keys) {
        by_key
            .entry(key.as_str().ok_or("missing inference value key")?.into())
            .or_default()
            .push(id);
    }
    let mut guards = HashMap::<usize, [Vec<(usize, String, bool)>; 2]>::new();
    for metric in metrics {
        let Some(id) = metric.formula.or(metric.expression) else {
            continue;
        };
        for (branch, constraints) in [
            (0, &metric.false_refinements),
            (1, &metric.true_refinements),
        ] {
            for constraint in constraints {
                for value in by_key.get(&constraint.target).into_iter().flatten() {
                    guards.entry(id).or_default()[branch].push((
                        *value,
                        constraint.subtype.clone(),
                        constraint.preserve_null,
                    ));
                }
            }
        }
    }
    crate::context::with(|c| {
        let catalog = c.catalog.borrow();
        let mut source_id = source;
        let mut seen = HashSet::new();
        let plan = loop {
            if !seen.insert(source_id) {
                return Err(crate::CoreError::Invalid("cyclic inference source".into()));
            }
            let record = catalog.sources.get(source_id)?;
            if record.data.tag != "group" {
                if let Some(input) = record.input {
                    source_id = input;
                    continue;
                }
            }
            break record.data.id;
        };
        let provider = Native {
            plans: &catalog.plans,
            types,
            guards,
        };
        let builtins = crate::temporal::Types(
            semantics["builtins"]
                .as_object()
                .ok_or("missing builtins")?
                .iter()
                .map(|(name, key)| {
                    Ok((name.clone(), key.as_str().ok_or("invalid builtin")?.into()))
                })
                .collect::<Result<_>>()?,
        );
        crate::context::with_sets(|e| kernel::result(e, id, &provider, plan, &builtins))
    })
}

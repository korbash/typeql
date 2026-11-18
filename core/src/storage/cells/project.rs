//! Explicit native declaration reads use current Name metadata.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) const PROJECT_NAMESPACES: &str = "@project.namespaces";
pub(crate) const PROJECT_DECLARATIONS: &str = "@project.declarations";

impl Store {
    pub(crate) fn cell_project_declarations(&self) -> Result<BTreeMap<u64, u64>> {
        let mut declarations: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        for (_, _, binding) in self.cell_names()? {
            if let (Some(native), Some(facade)) = (
                binding.metadata["declaration"].as_u64(),
                binding.metadata["facade"].as_u64(),
            ) {
                let rank = binding.metadata["project_rank"].as_u64().unwrap_or(1);
                if declarations
                    .get(&native)
                    .is_none_or(|(previous, _)| rank >= *previous)
                {
                    declarations.insert(native, (rank, facade));
                }
            }
        }
        Ok(declarations
            .into_iter()
            .map(|(native, (_, facade))| (native, facade))
            .collect())
    }
    pub(crate) fn cell_project_view(&self, mut header: Value) -> Result<Value> {
        let declarations = self.cell_project_declarations()?;
        header["declarations"] = json!(declarations
            .iter()
            .map(|(id, facade)| (id.to_string(), *facade))
            .collect::<BTreeMap<_, _>>());
        Ok(header)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_declaration_read_tracks_current_name_precedence_without_writes() {
        let db = Store::memory().unwrap();
        let cell = db.cell_put(&Formula { operation: "literal".into(), inputs: vec![], literals: json!(1) }).unwrap();
        use crate::semantic_plan::{identity::{BaseIdentity, BuiltinKind}, values::{Completed, SetPlan, StaticType, Value}, Type};
        let dtype = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        let value = Value::Set { plan: SetPlan::Static(dtype.clone()), source: None };
        db.cell_complete(&cell, &Completed::new(value, StaticType::Set(dtype)).unwrap()).unwrap();
        let context = std::rc::Rc::new(crate::context::CoreContext::new(db.clone()));
        crate::context::enter(context, || {
            for (scope, name, metadata) in [
                ("domain", "field", json!({"declaration":40,"facade":41})),
                ("aliases", "field", json!({"declaration":40,"facade":42,"project_rank":0})),
            ] {
                db.cell_bind(scope, name, &Name { source: None, cell: cell.clone(), metadata }).unwrap();
            }
            let before = db.row_writes.get();
            assert_eq!(db.cell_project_declarations().unwrap(), BTreeMap::from([(40, 41)]));
            assert_eq!(db.row_writes.get(), before);
            db.cell_unbind("domain", "field").unwrap();
            assert_eq!(db.cell_project_declarations().unwrap(), BTreeMap::from([(40, 42)]));
        });
    }
}

//! SDK metadata belongs to one store and is immutable during its runtime.
//! Load the directory once, then only write explicitly changed seed metadata.
use super::*;

pub(super) struct Metadata {
    entries: BTreeMap<String, Value>,
    semantics: Value,
}
impl Metadata {
    fn refresh(&mut self) {
        let keys = self
            .entries
            .iter()
            .map(|(name, metadata)| (name.clone(), metadata["key"].clone()))
            .collect::<serde_json::Map<_, _>>();
        self.semantics =
            json!({"method":"scalar_result","null":keys.get("Null"),"builtins":keys,"known":[]});
    }
}
impl Graph {
    fn load_builtins(&self) -> Result<()> {
        if self.builtins.borrow().is_none() {
            let entries = crate::context::with(|c| c.store.cell_members("@sdk"))?
                .into_iter()
                .map(|(name, binding)| (name, binding.metadata))
                .collect();
            let mut metadata = Metadata {
                entries,
                semantics: Value::Null,
            };
            metadata.refresh();
            *self.builtins.borrow_mut() = Some(metadata);
        }
        Ok(())
    }
    pub(crate) fn seed_sdk(&self, seed: &crate::lua_boundary::SdkSeed) -> Result<()> {
        crate::context::with_sets(|sets| {
            for node in &seed.sets { sets.insert(node.clone())?; }
            Ok(())
        })?;
        self.register_builtins(seed.builtins.clone())
    }
    pub(super) fn register_builtins(&self, entries: Vec<crate::lua_boundary::BuiltinDeclaration>) -> Result<()> {
        self.load_builtins()?;
        let mut cached = self.builtins.borrow_mut();
        let metadata = cached.as_mut().unwrap();
        let mut changed = false;
        for declaration in entries {
            let name = declaration.name.as_str();
            if name.is_empty() { continue; }
            let entry = json!(declaration);
            if metadata.entries.get(name) == Some(&entry) { continue; }
            let cell = type_cell(&declaration.key, &self.named_types)?;
            crate::context::with(|c| {
                c.store.cell_bind(
                    "@sdk",
                    name,
                    &CellName {source:None,
                        cell,
                        metadata: entry.clone(),
                    },
                )
            })?;
            metadata.entries.insert(name.into(), entry.clone());
            changed = true;
        }
        if changed {
            metadata.refresh()
        }
        Ok(())
    }
    pub(super) fn semantics(&self) -> Result<Value> {
        self.load_builtins()?;
        Ok(self.builtins.borrow().as_ref().unwrap().semantics.clone())
    }
}

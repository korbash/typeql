//! SDK metadata belongs to one store and is immutable during its runtime.
//! Load the directory once, then only write explicitly changed seed metadata.
use super::*;

pub(super) struct Metadata {
    entries: BTreeMap<String, (crate::semantic_plan::Type, Value)>,
    semantics: Value,
}
impl Metadata {
    fn refresh(&mut self) -> Result<()> {
        let keys = self
            .entries
            .iter()
            .map(|(name, (dtype, _))| Ok((name.clone(), json!(dtype.wire_key()?))))
            .collect::<Result<serde_json::Map<_, _>>>()?;
        self.semantics =
            json!({"method":"scalar_result","null":keys.get("Null"),"builtins":keys,"known":[]});
        Ok(())
    }
}
impl Graph {
    fn load_builtins(&self) -> Result<()> {
        if self.builtins.borrow().is_none() {
            use crate::semantic_plan::values::StaticType;
            let mut entries = BTreeMap::new();
            for (name, binding) in crate::context::with(|c| c.store.cell_members("@sdk"))? {
                let value = crate::context::with(|c| c.store.cell_result_required(&binding.cell))?;
                if let StaticType::Set(dtype) = value.r#type {
                    entries.insert(name, (dtype, binding.metadata));
                }
            }
            let mut metadata = Metadata {
                entries,
                semantics: Value::Null,
            };
            metadata.refresh()?;
            *self.builtins.borrow_mut() = Some(metadata);
        }
        Ok(())
    }
    pub(crate) fn seed_sdk(&self, seed: &crate::lua_boundary::SdkSeed) -> Result<()> {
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
            let dtype = crate::sets::TypeWire.dtype(&declaration.key)?;
            let entry = json!({"name":declaration.name,"definition":declaration.definition,"description":declaration.description});
            if metadata.entries.get(name).is_some_and(|(old, meta)| old == &dtype && meta == &entry) { continue; }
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
            metadata.entries.insert(name.into(), (dtype, entry));
            changed = true;
        }
        if changed {
            metadata.refresh()?;
        }
        Ok(())
    }
    pub(super) fn semantics(&self) -> Result<Value> {
        self.load_builtins()?;
        Ok(self.builtins.borrow().as_ref().unwrap().semantics.clone())
    }
}

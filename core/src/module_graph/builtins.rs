//! SDK metadata belongs to one store and is immutable during its runtime.
//! Load the directory once, then only write explicitly changed seed metadata.
use super::*;

#[derive(Default)]
pub(super) struct Metadata {
    types: crate::temporal::Types,
    entries: BTreeMap<String, NameMetadata>,
}
impl Graph {
    fn load_builtins(&self) -> Result<()> {
        if self.builtins.borrow().is_none() {
            use crate::semantic_plan::values::StaticType;
            let mut metadata = Metadata::default();
            for (name, binding) in crate::context::with(|c| c.store.cell_members("@sdk"))? {
                let value = crate::context::with(|c| c.store.cell_result_required(&binding.cell))?;
                if let StaticType::Set(dtype) = value.r#type {
                    metadata.types.insert(name.clone(), dtype);
                    metadata.entries.insert(name, binding.metadata);
                }
            }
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
        for declaration in entries {
            let name = declaration.name.as_str();
            if name.is_empty() { continue; }
            let dtype = self.declared_type(declaration.input)?;
            let entry = NameMetadata {
                subject: crate::storage::DiagnosticSubject { name: Some(declaration.name.clone()), scope: None },
                definition: declaration.definition, description: declaration.description, ..Default::default()
            };
            if metadata.types.get(name) == Some(&dtype) && metadata.entries.get(name) == Some(&entry) { continue; }
            let cell = type_cell_for(&dtype, &mut complete)?;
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
            metadata.types.insert(name.into(), dtype);
            metadata.entries.insert(name.into(), entry);
        }
        Ok(())
    }
    pub(super) fn builtin_type(&self, name: &str) -> Result<crate::semantic_plan::Type> {
        use crate::temporal::Builtins;
        self.with_builtin_types(|types| types.require(name).cloned())
    }
    pub(super) fn with_builtin_types<T>(&self, use_types: impl FnOnce(&crate::temporal::Types) -> Result<T>) -> Result<T> {
        self.load_builtins()?;
        use_types(&self.builtins.borrow().as_ref().unwrap().types)
    }
}

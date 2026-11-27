//! SDK metadata belongs to one store and is immutable during its runtime.
//! Load the directory once, then only write explicitly changed seed metadata.
use super::*;

impl Graph {
    pub(crate) fn register_builtins(
        &self,
        entries: Vec<crate::lua_boundary::BuiltinDeclaration>,
    ) -> Result<()> {
        for declaration in entries {
            let name = declaration.name.as_str();
            if name.is_empty() {
                continue;
            }
            let dtype = self.declared_type(declaration.input)?;
            let entry = NameMetadata::new(
                NameOwner::from_module("@sdk"),
                NameProvenance::Builtin {
                    definition: declaration.definition,
                },
            );
            let unchanged = crate::context::with(|c| -> Result<_> {
                let key = crate::storage::CellNameKey::object("@sdk", name);
                Ok(c.store
                    .cell_saved_name(&key)?
                    .is_some_and(|value| value.metadata == entry)
                    && c.store.sdk_types().get(name) == Some(&dtype))
            })?;
            if unchanged {
                continue;
            }
            let cell = type_cell_for(&dtype, &mut complete)?;
            crate::context::with(|c| {
                c.store.cell_put_name(
                    &crate::storage::CellNameKey::object("@sdk", name),
                    &CellName {
                        source: None,
                        cell,
                        metadata: entry.clone(),
                    },
                )
            })?;
        }
        Ok(())
    }
    pub(super) fn builtin_type(&self, name: &str) -> Result<crate::semantic_plan::Type> {
        self.with_builtin_types(|types| types.require(name).cloned())
    }
    pub(super) fn with_builtin_types<T>(
        &self,
        use_types: impl FnOnce(&crate::temporal::Types) -> Result<T>,
    ) -> Result<T> {
        crate::context::with(|c| use_types(&c.store.sdk_types()))
    }
}

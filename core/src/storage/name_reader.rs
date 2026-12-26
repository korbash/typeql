//! Borrow Names from one graph revision. File scopes, aliases and selection
//! use the same ranges in a staged wave and on a published snapshot.
use super::{CellId, CellNameKey as Key, DeclarationLocation, Result, Store};
use crate::{
    scope::{FileScope, Import, View},
    semantic_plan::{
        evaluation::{Evaluator, NameBinding, ReadNames},
        identity::{BaseIdentity, NominalDeclKey},
        values::{StaticType, Value},
        Type,
    },
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(crate) struct NameReader<'a>(&'a Store);

impl Store {
    pub(crate) fn names(&self) -> NameReader<'_> {
        NameReader(self)
    }
}

impl ReadNames for NameReader<'_> {
    fn bindings(&mut self, key: &Key) -> Result<Vec<NameBinding>> {
        self.0.cell_selector_bindings(key)
    }

    fn nominal(&mut self, key: &Key, roots: &[NominalDeclKey]) -> Result<(Vec<NameBinding>, bool)> {
        self.0.nominal_selection_bindings(key, roots)
    }

    fn validation(&mut self, key: &Key) -> Result<Vec<NameBinding>> {
        self.0.metric_validation_bindings(key)
    }

    fn cycle_epoch(&self) -> Option<u64> {
        Some(self.0.cycle_epoch())
    }

    fn watch_cycle_name(&self, key: &Key) -> u64 {
        self.0.watch_cycle_name(key)
    }
}

impl NameReader<'_> {
    pub(crate) fn file_scope_key(&self, path: &str) -> Key {
        Key::FileScope(self.0.canonical_file_path(path))
    }

    pub(crate) fn existing_scope_at(&self, path: &str) -> Result<Option<(CellId, FileScope)>> {
        let key = self.file_scope_key(path);
        if let Some(binding) = self.0.cell_get_name(&key)? {
            if let Some(formula) = self.0.formula(&binding.cell)? {
                if let Some(scope) = Evaluator::scope_context(&formula) {
                    return Ok(Some((binding.cell, scope)));
                }
            }
        }
        Ok(None)
    }

    // Object/type presentation uses original export names. It does not alter
    // metric selection or infer a value family from an optional key domain.
    fn scope_inventory(&self, scope: &FileScope, objects: bool) -> Result<BTreeSet<(Key, String)>> {
        let mut scope = scope.clone();
        if objects {
            for import in &mut scope.imports {
                import.views.clear();
            }
        }
        let (names, _) = crate::scope::visible_names(&scope, None, |namespace, _| {
            let mut members = Vec::new();
            let mut includes = Vec::new();
            let range = Key::NamespaceMembers {
                namespace: namespace.clone(),
            };
            for NameBinding { key, cell, .. } in self.0.cell_selector_bindings(&range)? {
                if matches!(key, Key::Include { .. }) {
                    if let Value::Scope(scope) = self.0.require_result(&cell)?.value {
                        includes.extend(scope.imports);
                    }
                } else if key.member().is_some()
                    && (!objects || key.domain().is_none())
                    && !matches!(self.0.require_cell(&cell)?.result.value, Value::Error(_))
                {
                    members.push(key);
                }
            }
            if objects {
                for import in &mut includes {
                    import.views.clear();
                }
            }
            Ok((members, includes))
        })?;
        Ok(names)
    }

    pub(crate) fn visible_types(
        &self,
        path: &str,
    ) -> Result<Vec<(String, Type, Option<DeclarationLocation>)>> {
        let scope = self
            .existing_scope_at(path)?
            .map(|(_, scope)| scope)
            .unwrap_or_default();
        let names = self.scope_inventory(&scope, true)?;
        let mut visible = BTreeMap::<String, BTreeSet<CellId>>::new();
        let mut options = Vec::new();
        for (key, name) in names {
            if let Some(binding) = self.0.published_name(&key)? {
                visible
                    .entry(name.clone())
                    .or_default()
                    .insert(self.0.resolved_id(&binding.cell)?);
                options.push((name, binding));
            }
        }
        let mut entries = Vec::new();
        for (name, binding) in options {
            if visible[&name].len() != 1 {
                continue;
            }
            let result = self.0.require_result(&binding.cell)?;
            if let StaticType::Set(dtype) = result.r#type {
                entries.push((name, dtype, binding.metadata.definition().cloned()));
            }
        }
        Ok(entries)
    }
    pub(crate) fn namespace_names(&self, namespace: &str, views: Vec<View>) -> Result<Vec<String>> {
        let scope = FileScope {
            imports: vec![Import {
                namespace: namespace.into(),
                views,
            }],
        };
        let names = self.scope_inventory(&scope, false)?;
        Ok(names
            .into_iter()
            .map(|(_, name)| name)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect())
    }

    pub(crate) fn type_definition(&self, dtype: &Type) -> Result<Option<DeclarationLocation>> {
        // Definition fallback only: visible alias spelling is still chosen by
        // describe from the exact saved file Scope. No global alias search.
        let named_definition =
            |namespace: &str, name: &str| -> Result<Option<DeclarationLocation>> {
                let Some(binding) = self.0.published_name(&Key::object(namespace, name))? else {
                    return Ok(None);
                };
                let StaticType::Set(actual) = self.0.require_result(&binding.cell)?.r#type else {
                    return Ok(None);
                };
                if &actual != dtype {
                    return Ok(None);
                }
                Ok(binding.metadata.definition().cloned())
            };
        let definition = match dtype {
            Type::Base(BaseIdentity::Builtin(kind)) => named_definition("@sdk", kind.name())?,
            Type::Base(BaseIdentity::Declared(declaration)) => {
                named_definition(&declaration.namespace, &declaration.name)?
            }
            Type::OpaqueSubset(subset) => {
                let declaration = &subset.declaration;
                named_definition(&declaration.namespace, &declaration.name)?
            }
            Type::Set(_) => {
                let mut definition = None;
                for (_, binding) in self.0.cell_namespace_members(&"@sdk".into())? {
                    if let StaticType::Set(candidate) = self.0.require_result(&binding.cell)?.r#type
                    {
                        if &candidate == dtype {
                            definition = binding.metadata.definition().cloned();
                            break;
                        }
                    }
                }
                definition
            }
            _ => None,
        };
        Ok(definition)
    }
}

//! Candidates come exclusively from the executed imports of the access file.
//! Namespace exports do not grant visibility and source positions never rank.
use super::*;
use crate::lua_boundary::DisplayScope;
impl Graph {
    fn file_scope_key(path: &str) -> crate::storage::CellNameKey {
        crate::storage::CellNameKey::FileScope(crate::context::with(|c| {
            c.store.canonical_file_path(path)
        }))
    }
    #[cfg(test)]
    fn display_scope(record: &Value) -> Result<DisplayScope> {
        record
            .get("scope")
            .filter(|scope| !scope.is_null())
            .map(|scope| {
                serde_json::from_value(scope.clone())
                    .map_err(|error| CoreError::Invalid(error.to_string()))
            })
            .transpose()
            .map(Option::unwrap_or_default)
    }
    pub(in crate::module_graph) fn selection_scope_key_for(
        scope: &DisplayScope,
        path: Option<&str>,
    ) -> crate::storage::CellNameKey {
        if scope.namespace.is_some() || scope.source.is_some() {
            crate::storage::CellNameKey::QualifiedScope
        } else {
            Self::file_scope_key(scope.path.as_deref().or(path).unwrap_or(""))
        }
    }
    pub(in crate::module_graph) fn existing_scope_at(
        &self,
        path: &str,
    ) -> Result<Option<(CellId, crate::scope::FileScope)>> {
        let key = Self::file_scope_key(path);
        if let Some(binding) = crate::context::with(|c| c.store.cell_get_name(&key))? {
            if let Some(formula) = crate::context::with(|c| c.store.cell_formula(&binding.cell))? {
                if let Some(scope) =
                    crate::semantic_plan::evaluation::Evaluator::scope_context(&formula)
                {
                    return Ok(Some((binding.cell, scope)));
                }
            }
        }
        Ok(None)
    }
    pub(in crate::module_graph) fn file_scope_value_for(
        &self,
        input: &DisplayScope,
        path: Option<&str>,
    ) -> Result<(CellId, crate::scope::FileScope)> {
        let namespace = if let Some(source) = &input.source {
            Some(crate::storage::NameNamespace::Columns {
                binding: self.physical_binding_key(source.clone())?,
            })
        } else {
            input.namespace.clone().map(Into::into)
        };
        let scope = if let Some(namespace) = namespace {
            crate::scope::FileScope {
                imports: vec![crate::scope::Import {
                    namespace,
                    views: input.views.clone().unwrap_or_default(),
                }],
            }
        } else if let Some(scope) =
            self.existing_scope_at(input.path.as_deref().or(path).unwrap_or(""))?
        {
            return Ok(scope);
        } else {
            crate::scope::FileScope::default()
        };
        let cell = complete(CellFormula {
            operation: Operation::Scope(scope.clone()),
            inputs: vec![],
        })?;
        Ok((cell, scope))
    }
    pub(in crate::module_graph) fn file_scope_names(
        &self,
        scope: &crate::scope::FileScope,
    ) -> Result<(
        std::collections::BTreeSet<(crate::storage::CellNameKey, String)>,
        std::collections::BTreeSet<crate::storage::CellNameKey>,
    )> {
        self.scope_inventory(scope, false)
    }
    pub(in crate::module_graph) fn object_scope_names(
        &self,
        scope: &crate::scope::FileScope,
    ) -> Result<(
        std::collections::BTreeSet<(crate::storage::CellNameKey, String)>,
        std::collections::BTreeSet<crate::storage::CellNameKey>,
    )> {
        self.scope_inventory(scope, true)
    }
    // Object/type presentation uses original export names. It does not alter
    // metric selection or infer a value family from an optional key domain.
    fn scope_inventory(
        &self,
        scope: &crate::scope::FileScope,
        objects: bool,
    ) -> Result<(
        std::collections::BTreeSet<(crate::storage::CellNameKey, String)>,
        std::collections::BTreeSet<crate::storage::CellNameKey>,
    )> {
        let mut scope = scope.clone();
        if objects {
            for import in &mut scope.imports {
                import.views.clear();
            }
        }
        crate::scope::visible_names(&scope, None, |namespace| {
            let mut members = Vec::new();
            let mut includes = Vec::new();
            let range = crate::storage::CellNameKey::NamespaceMembers {
                namespace: namespace.clone(),
            };
            for crate::semantic_plan::evaluation::NameBinding { key, cell, .. } in
                crate::context::with(|c| c.store.cell_selector_bindings(&range))?
            {
                if matches!(key, crate::storage::CellNameKey::Include { .. }) {
                    if let crate::semantic_plan::values::Value::Scope(scope) =
                        crate::context::with(|c| c.store.cell_result_required(&cell))?.value
                    {
                        includes.extend(scope.imports);
                    }
                } else if key.member().is_some() && (!objects || key.domain().is_none()) {
                    members.push(key);
                }
            }
            if objects {
                for import in &mut includes {
                    import.views.clear();
                }
            }
            Ok((members, includes))
        })
    }
    #[cfg(test)]
    pub(in crate::module_graph) fn lookup_decision(
        &self,
        record: &Value,
        receiver: &CellId,
        interface: bool,
    ) -> Result<crate::semantic_plan::evaluation::Selection> {
        self.lookup_decision_for(
            record["name"].as_str(),
            &Self::display_scope(record)?,
            record["location"]["path"].as_str(),
            receiver,
            interface,
        )
    }
    pub(super) fn lookup_decision_for(
        &self,
        name: Option<&str>,
        context: &DisplayScope,
        path: Option<&str>,
        receiver: &CellId,
        interface: bool,
    ) -> Result<crate::semantic_plan::evaluation::Selection> {
        let (scope, _) = self.file_scope_value_for(context, path)?;
        let scope_key = Self::selection_scope_key_for(context, path);
        let formula = CellFormula {
            operation: {
                let scope = cell_operation::AccessScope {
                    key: scope_key.clone(),
                    qualified: context.namespace.is_some() || context.source.is_some(),
                };
                if interface {
                    Operation::Interface(cell_operation::Interface::new(scope))
                } else {
                    Operation::Member(cell_operation::Member {
                        name: name.map(str::to_owned),
                        scope: Some(scope),
                        ..Default::default()
                    })
                }
            },
            inputs: vec![
                crate::storage::CellInput::Cell(receiver.clone()),
                crate::storage::CellInput::Cell(scope),
                crate::storage::CellInput::Name(scope_key.clone()),
            ],
        };
        let mut evaluator = cell_evaluator()?;
        evaluator.select_decision(
            &formula,
            |key| crate::context::with(|c| c.store.cell_selector_bindings(key)),
            |cell| {
                crate::context::with(|c| {
                    Ok((
                        c.store
                            .cell_formula(cell)?
                            .ok_or("missing selection input")?,
                        c.store.cell_result_required(cell)?,
                    ))
                })
            },
        )
    }
}

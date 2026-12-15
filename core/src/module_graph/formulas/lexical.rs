//! Candidates come exclusively from the executed imports of the access file.
//! Namespace exports do not grant visibility and source positions never rank.
use super::*;
use crate::lua_boundary::DisplayScope;
impl Graph {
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
        if scope.namespace.is_some() {
            crate::storage::CellNameKey::QualifiedScope
        } else {
            crate::context::with(|c| {
                c.store
                    .names()
                    .file_scope_key(scope.path.as_deref().or(path).unwrap_or(""))
            })
        }
    }
    pub(in crate::module_graph) fn file_scope_value_for(
        &self,
        input: &DisplayScope,
        path: Option<&str>,
    ) -> Result<(CellId, crate::scope::FileScope)> {
        let namespace: Option<crate::storage::NameNamespace> =
            input.namespace.clone().map(Into::into);
        let scope = if let Some(namespace) = namespace {
            crate::scope::FileScope {
                imports: vec![crate::scope::Import {
                    namespace,
                    views: input.views.clone().unwrap_or_default(),
                }],
            }
        } else if let Some(scope) = crate::context::with(|c| {
            c.store
                .names()
                .existing_scope_at(input.path.as_deref().or(path).unwrap_or(""))
        })? {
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
    #[cfg(test)]
    pub(in crate::module_graph) fn lookup_decision(
        &self,
        record: &Value,
        receiver: &CellId,
        interface: bool,
    ) -> Result<crate::semantic_plan::evaluation::Selection> {
        let (decision, _) = self.lookup_decision_for(
            record["name"].as_str(),
            &Self::display_scope(record)?,
            record["location"]["path"].as_str(),
            receiver,
            interface,
        )?;
        Ok(decision)
    }
    pub(in crate::module_graph) fn lookup_decision_for(
        &self,
        name: Option<&str>,
        context: &DisplayScope,
        path: Option<&str>,
        receiver: &CellId,
        interface: bool,
    ) -> Result<(
        crate::semantic_plan::evaluation::Selection,
        crate::scope::FileScope,
    )> {
        let (scope, file_scope) = self.file_scope_value_for(context, path)?;
        let scope_key = Self::selection_scope_key_for(context, path);
        let formula = CellFormula {
            operation: {
                let scope = cell_operation::AccessScope {
                    key: scope_key.clone(),
                    qualified: context.namespace.is_some(),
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
                crate::storage::CellInput::Name(scope_key),
            ],
        };
        let decision = select_declaration(&formula)?;
        Ok((decision, file_scope))
    }
}

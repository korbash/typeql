//! A member read always selects a metric in the executing file scope.
use super::*;
use crate::lua_boundary::MemberConstruction;

impl Graph {
    pub(in crate::module_graph) fn member(&mut self, record: MemberConstruction) -> Result<()> {
        let result = (|| {
            if record.name == crate::semantic_plan::identity::ID_ROLE {
                return Err("system ID is opaque; use D:id():inverse(value) on its image".into());
            }
            if record.name == "_value" {
                // §7.8: the display setting is not an operand.
                return Err("x._value is not available as an operand; publish the display computation as an ordinary metric".into());
            }
            let receiver = self.syntax_cell(record.receiver)?;
            let (decision, _) = self.lookup_decision_for(
                Some(&record.name),
                &record.scope,
                record
                    .site
                    .location
                    .as_ref()
                    .map(|location| location.path.as_str()),
                &receiver,
                false,
            )?;
            self.complete_expression(&record.site, &record.name, decision.formula)
        })();
        match result {
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&record.site, &record.name, error.to_string())
            }
            result => result,
        }?;
        if let (Some(field), Some(location)) = (record.field, &record.site.location) {
            let cell = self
                .address_value(&record.site.reference)?
                .cell()
                .copied()
                .ok_or("missing member cell")?;
            let key = crate::context::with(|c| {
                let owner = c.store.name_owner(Some(location))?;
                let path = record.scope.path.as_deref().unwrap_or(&location.path);
                let key =
                    crate::storage::CellNameKey::Project(crate::storage::ProjectName::MemberRead {
                        module: owner.declared_by.clone(),
                        path: c.store.canonical_file_path(path),
                        field,
                        cell,
                        member_path: Some(Vec::new()),
                    });
                Ok::<_, CoreError>(key)
            })?;
            self.trace_output(
                record.site.reference,
                cell,
                accesses::ReadTrace::member(key),
            );
        }
        Ok(())
    }
}

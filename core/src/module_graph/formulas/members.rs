//! A member read always selects a metric in the executing file scope.
use super::*;
use crate::lua_boundary::MemberConstruction;

impl Graph {
    pub(in crate::module_graph) fn member(&mut self, record: MemberConstruction) -> Result<()> {
        let result = (|| {
            if record.name == crate::semantic_plan::identity::ID_ROLE {
                return Err("system ID is opaque; use .id.type or .id.key".into());
            }
            if record.name == "_value" {
                // §7.8: the display setting is not an operand.
                return Err("x._value is not available as an operand; publish the display computation as an ordinary metric".into());
            }
            let receiver = self.syntax_cell(record.receiver)?;
            if record.name != "id" {
                if let Some(selected) = Self::identity_part(receiver, &record.name)? {
                    self.values
                        .insert(record.site.reference.clone(), AddressValue::Cell(selected));
                    return Ok(());
                }
            }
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

use crate::semantic_plan::{
    evaluation::{identity::IdentityProjection, Evaluator, Selection},
    identity::NominalDeclKey,
};
struct GraphProjection;
impl crate::storage::ReadCells for GraphProjection {
    fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<crate::storage::GraphCell>> {
        crate::context::current().store.require_cell(id)
    }
    fn builtin_types(&self) -> Option<crate::temporal::Types> {
        Some(crate::context::current().store.sdk_types().clone())
    }
}
impl IdentityProjection for GraphProjection {
    fn complete(&mut self, formula: CellFormula) -> Result<CellId> {
        complete(formula)
    }
    fn key_selection(&self, receiver: CellId, roots: &[NominalDeclKey]) -> Result<Selection> {
        Evaluator::base_key_selection(
            receiver,
            roots,
            &mut crate::context::current().store.names(),
        )
    }
}
impl Graph {
    // The local-key layout is a property of the current declaration.
    // Reconstruct selection from the fact so a save changing arity or roles
    // has exactly the same projection as a fresh build of the reader.
    pub(in crate::module_graph) fn reselect_key(formula: &CellFormula) -> Result<Option<CellId>> {
        use crate::storage::{cell_operation::Method, CellInput};
        let (fact, first) = match &formula.operation {
            Operation::Member(m) | Operation::PiecewiseMember(m)
                if matches!(m.name.as_deref(), Some("@key[1]" | "@key.whole")) =>
            {
                (formula.inputs.first(), m.name.as_deref() == Some("@key[1]"))
            }
            Operation::Call {
                method: Method::KeyTuple | Method::KeyOrEmpty,
                ..
            } => (formula.inputs.last(), false),
            _ => return Ok(None),
        };
        let Some(CellInput::Cell(fact)) = fact else {
            return Ok(None);
        };
        let receiver = GraphProjection.identity_call(Method::Id, *fact)?;
        let Some(key) = GraphProjection.identity_part(receiver, "key")? else {
            return Ok(None);
        };
        if !first {
            return Ok(Some(key));
        }
        if let Some(number) = GraphProjection.key_position(key, 1)? {
            return Ok(Some(number));
        }
        GraphProjection.projection(key, "1".into()).map(Some)
    }

    pub(in crate::module_graph) fn key_position(
        receiver: CellId,
        index: usize,
    ) -> Result<Option<CellId>> {
        GraphProjection.key_position(receiver, index)
    }
    pub(in crate::module_graph) fn identity_part(
        receiver: CellId,
        name: &str,
    ) -> Result<Option<CellId>> {
        GraphProjection.identity_part(receiver, name)
    }
}

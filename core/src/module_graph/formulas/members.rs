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
                return Err(crate::module_graph::REMOVED_VALUE.into());
            }
            let receiver = self.syntax_cell(record.receiver)?;
            if record.scope.namespace.is_none() {
                if let Some(selected) = Self::local_batch_role(receiver, &record.name)? {
                    self.values
                        .insert(record.site.reference.clone(), AddressValue::Cell(selected));
                    return Ok(());
                }
            }
            if record.name != "id" {
                if let Some(selected) = Self::identity_part(receiver, &record.name)? {
                    if let Some(location) = &record.site.location {
                        // A key without a layout is an error of this read.
                        crate::context::with(|c| {
                            c.store.cell_publish_error_subject_at(
                                &selected,
                                DiagnosticSite::from(location.clone()),
                                None,
                                crate::storage::DiagnosticSubject::Site {
                                    scope: String::new(),
                                    name: record.name.clone(),
                                },
                            )
                        })?;
                    }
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
    fn key_selection(
        &self,
        receiver: CellId,
        roots: &[NominalDeclKey],
        history: &std::collections::BTreeMap<NominalDeclKey, CellId>,
    ) -> Result<Selection> {
        Evaluator::base_key_selection(
            receiver,
            roots,
            history,
            &mut crate::context::current().store.names(),
        )
    }
}
impl Graph {
    // A local family exposes its batch before any metric namespace has been
    // published. Named member reads still use the published batch metrics.
    fn local_batch_role(receiver: CellId, name: &str) -> Result<Option<CellId>> {
        use crate::history;
        use crate::storage::ReadCells;
        let Some((_, role)) = history::BATCH_FIELDS.into_iter().find(|(public, _)| *public == name)
        else {
            return Ok(None);
        };
        let Some((states, owner, member)) =
            history::structural_input(receiver, &mut GraphProjection)?
        else {
            return Ok(None);
        };
        if member != "batch"
            || matches!(GraphProjection.cell(&states)?.formula.operation, Operation::NamedValue { .. })
        {
            return Ok(None);
        }
        let Some(domain) = history::domain(owner, &mut GraphProjection)?
            .filter(|domain| domain.contract.is_some())
        else {
            return Ok(None);
        };
        let batch = complete(history::recipe(Operation::HistoryBatch, [domain.declaration]))?;
        let field = complete(history::field(batch, role))?;
        GraphProjection.apply_id_key(receiver, field).map(Some)
    }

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
        let Some(key) = Self::identity_part(receiver, "key")? else {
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

    /// The metrics that the columns of an input table hold besides its key.
    /// The input format binds them (docs/history-input.md §2), so they are
    /// named by their place in the format and follow the current branches.
    pub(in crate::module_graph) fn input_slots(
        history: &crate::history::Domain,
    ) -> Result<Vec<(String, CellId)>> {
        use crate::history;
        let mut slots = Vec::new();
        for role in ["revision", "version"] {
            slots.push((role.into(), complete(history.projection(role))?));
        }
        let batch = complete(history.projection("batch"))?;
        let mut leaves =
            history::batch_leaves(&mut GraphProjection, batch, history.declaration)?;
        let fields = history
            .branches
            .values()
            .flat_map(|fields| fields.keys())
            .collect::<std::collections::BTreeSet<_>>();
        for field in fields {
            let field = complete(history.projection(field))?;
            leaves.extend(history::reference_leaves(&mut GraphProjection, field)?);
        }
        for leaf in leaves {
            let (_, path) = history::projection(leaf, &mut GraphProjection)?
                .ok_or("missing projection of an input field")?;
            let name = if path[0] == "batch" {
                path.join(".")
            } else {
                format!("params.{}", path.join("."))
            };
            slots.push((name, leaf));
        }
        Ok(slots)
    }

    pub(in crate::module_graph) fn key_position(
        receiver: CellId,
        index: usize,
    ) -> Result<Option<CellId>> {
        GraphProjection.key_position(receiver, index)
    }
    /// A constructor and the saved wave build the same key. One that the
    /// model does not give is a value of the read, never a failed command.
    pub(in crate::module_graph) fn identity_part(
        receiver: CellId,
        name: &str,
    ) -> Result<Option<CellId>> {
        match GraphProjection.identity_part(receiver, name) {
            Err(cause @ (CoreError::Invalid(_) | CoreError::Semantic(_))) if name == "key" => {
                let Ok(fact) = GraphProjection.id_fact(receiver) else {
                    return Err(cause);
                };
                GraphProjection.unreadable_key(&cause, fact).map(Some)
            }
            result => result,
        }
    }
}

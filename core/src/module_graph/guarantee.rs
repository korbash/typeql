//! A guarantee completes the selected declaration in this execution unit.
//! Never change the shared formula body or an inherited metric on a subset.
use super::*;
use crate::lua_boundary::{CallConstruction, LuaDatum};
use crate::storage::{CellInput, DiagnosticSubject};

impl Graph {
    pub(super) fn guarantee(&mut self, call: &CallConstruction) -> Result<()> {
        let options_error = "guarantee expects exactly {inverse = true}";
        let [argument] = call.arguments.as_slice() else {
            return Err(options_error.into());
        };
        let options = declaration_syntax::options(argument, options_error)?;
        declaration_syntax::option_names(options, &["inverse"], "guarantee")?;
        if !matches!(
            declaration_syntax::option(options, "inverse")
                .and_then(|v| v.scalar())
                .map(|v| &v.value),
            Some(LuaDatum::Boolean(true))
        ) {
            return Err(options_error.into());
        }
        let expected = "guarantee requires a named metric on its exact declaration domain";
        let store = &crate::context::current().store;
        let member = store
            .formula(&self.syntax_cell(call.callee.clone())?)?
            .ok_or(expected)?;
        if !matches!(&member.operation, Operation::Member(m) if !m.projection && m.name.is_some()) {
            return Err(expected.into());
        }
        let Some(CellInput::Cell(receiver)) = member.inputs.first() else {
            return Err(expected.into());
        };
        let (key, selected) = if let Some(domain) = store.cell_dimension_domain(receiver)? {
            let selection = select_declaration(&member)?;
            let [(key, selected)] = selection.names.as_slice() else {
                return Err(expected.into());
            };
            if key.domain() != Some(&domain.key()?) {
                return Err(expected.into());
            }
            (key.clone(), Some(*selected))
        } else if self.error_message(receiver)?.is_some() {
            // publish_metric uses the exact receiver cell until its declaration
            // domain resolves. The name wave retargets the same publication,
            // including the guarantee. The member read remains a normal read.
            let key = cell_evaluator()?
                .pending_metric_declaration(&member, &mut store.names(), &mut store.fetch())?
                .ok_or(expected)?;
            (key, None)
        } else {
            return Err(expected.into());
        };
        let location = call.site.location.as_ref().ok_or(expected)?;
        let mut published = store.cell_get_name(&key)?.ok_or(expected)?;
        let local = "guarantee must follow the metric declaration in the same module";
        let reference = published
            .metadata
            .declaration_ref()
            .ok_or(local)?
            .to_owned();
        if selected.is_some_and(|id| id != published.cell)
            || published.metadata.owner_origin() != store.name_owner(Some(location))?
            || !matches!(self.values.get(&reference), Some(AddressValue::Published { key: k, cell })
                if k == &key && *cell == published.cell)
        {
            return Err(local.into());
        }
        let mut declaration = store.formula(&published.cell)?.ok_or(expected)?;
        let unique = match &mut declaration.operation {
            Operation::SourceField { unique, .. } | Operation::Formula { unique } => unique,
            _ => return Err(expected.into()),
        };
        if *unique {
            return Err("inverse guarantee already declared for this metric".into());
        }
        *unique = true;
        let cell = complete_at_subject(
            declaration,
            location,
            vec![],
            DiagnosticSubject::Name(key.clone()),
        )?;
        published.cell = cell;
        store.cell_put_name(&key, &published)?;
        self.values.insert(
            reference,
            AddressValue::Published {
                cell,
                key,
            },
        );
        self.complete_expression(
            &call.site,
            "guarantee",
            select_declaration(&member)?.formula,
        )
    }
}

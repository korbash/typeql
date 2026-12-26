//! Recomputing a complete partition still cannot reproduce a positional
//! window if equal sort keys let the database choose different row orders.
use super::{address, Address, CoreError, Planner, Result};
use crate::{
    formula::ExpressionKind,
    semantic_plan::{source, subject, values::Value, Expr},
    storage::CellId,
};
use std::collections::{BTreeMap, BTreeSet};

impl Planner<'_> {
    /// Follow the resolved population as well as each stored expression:
    /// a window may affect membership through a filter or a grouping key.
    pub(super) fn validate_windows(&self, reads: &[Address]) -> Result<()> {
        let mut visited = BTreeSet::new();
        let fields = self
            .target
            .expressions
            .iter()
            .map(|(name, cell, _)| (name.as_str(), *cell));
        for (slot, root) in std::iter::once(("domain", self.target.root)).chain(fields) {
            let mut pending = vec![root];
            while let Some(cell) = pending.pop() {
                crate::interrupt::check()?;
                if !visited.insert(cell) {
                    continue;
                }
                let entry = self.store.require_cell(&cell)?;
                entry.result.value.visit_inputs(&mut |id| {
                    pending.push(*id);
                    Ok(())
                })?;
                let Value::Metric(metric) = &entry.result.value else {
                    continue;
                };
                // The window evaluator creates a separate cell for each
                // operation. A published name points to that same cell.
                let Expr::Node(node) = &metric.expression else {
                    continue;
                };
                let ExpressionKind::Window {
                    name,
                    partition_by,
                    order_by,
                    ..
                } = &node.kind
                else {
                    continue;
                };
                if !self.window_ordered(cell, partition_by, order_by, reads)? {
                    return Err(CoreError::UnavailableReference(format!(
                        "{slot}: {} requires a deterministic order within each partition. Include a total injective metric in order_by or cover a complete key with partition_by and order_by",
                        name.sql()
                    )));
                }
            }
        }
        Ok(())
    }

    fn window_ordered(
        &self,
        cell: CellId,
        partition: &[Expr],
        order: &[Expr],
        reads: &[Address],
    ) -> Result<bool> {
        let mut fetch = self.store.fetch();
        let input = source::for_cell(&cell, &mut fetch)?;
        if input.is_unit() || (input.is_group() && input.observed_key().is_none()) {
            return Ok(true);
        }
        let mut terms = Vec::new();
        let mut state_order = BTreeMap::new();
        for expression in partition.iter().chain(order) {
            let Expr::Input(id) = expression else {
                continue;
            };
            if let Some((_, Expr::Input(key))) = input.observed_key() {
                if id == key {
                    return Ok(true);
                }
            }
            if source::for_cell(id, &mut fetch)?.id() != input.id() {
                continue;
            }
            if self.store.invertibility(id)?.is_some() {
                return Ok(true);
            }
            // Require every component and the revision on the same population.
            // A whole H.key or H.id supplies all its ID roles at once.
            if let Some((owner, path)) = crate::history::projection(*id, &mut fetch)? {
                if matches!(owner.kind, crate::history::Kind::History)
                    && input.filters_from(&source::for_cell(&owner.cell, &mut fetch)?)?
                {
                    let missing = state_order
                        .entry(owner.family.clone())
                        .or_insert(crate::storage::bindings::history::key_paths(&owner)?);
                    if path == ["key"] || path == ["id"] {
                        missing.retain(|p| p[0] != "id");
                    } else {
                        missing.retain(|p| *p != path);
                    }
                    if missing.is_empty() {
                        return Ok(true);
                    }
                }
            }
            terms.push(subject::term(id, &mut fetch)?);
        }

        // A declared composite key can distinguish rows even if no single
        // component does. Require actual equations on a covering read.
        // An optional table or an unbound raw key gives no such proof.
        for read in reads {
            let table = self.tables.writer(&address(read))?;
            let rep = &table.representation;
            if rep.optional
                || !input.filters_from(&source::for_cell(
                    &rep.domain.cell(self.store)?,
                    &mut fetch,
                )?)?
            {
                continue;
            }
            let Some(key) = self.store.row_key(&table.binding)? else {
                continue;
            };
            let equations = rep.equations(self.store)?;
            if key.subjects(self.store, &equations)?.is_none() {
                continue;
            }
            let mut complete = true;
            for part in key.parts {
                if !terms.contains(&subject::term(&part.metric, &mut fetch)?) {
                    complete = false;
                    break;
                }
            }
            if complete {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

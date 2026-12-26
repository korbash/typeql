//! A non-null key on a contributing row is already a fact of the image.
//! Use the selected scan and its input predicates as evidence. Merely sharing
//! a scalar type or a physical column name does not prove membership.
use super::layout::Value;
use super::scope::{Binding, RowsId, Scope};
use super::{Planner, Result};
use crate::sql::{scalar::PhysicalType, Sql};

impl Planner<'_> {
    /// A plain image stage has exactly one row per non-null scalar
    /// value. Filters and further joins can change that population.
    pub(super) fn scalar_image_stage(&self, probe: &Value, image: &Scope) -> Option<usize> {
        let image_rows = self.rows(image.rows);
        if image_rows.value_binding() != Some((probe.sql.physical(), false))
            || image_rows.lookup_filter
            || image_rows.pending_population_guard
            || !image.joins.is_empty()
            || !image.conditions.is_empty()
            || image.has_read_conditions()
            || probe.sql.physical() == PhysicalType::Variant
            || probe.tagged()
            || !probe.bases().is_empty()
        {
            return None;
        }
        image_rows.image_stage
    }

    /// Called only for a lookup of the image's own facts. At least one arm
    /// must include this exact column on every row on which it is non-null.
    pub(super) fn contributes_to_image(
        &self,
        probe: &Value,
        rows: RowsId,
        image: &Scope,
    ) -> Result<bool> {
        if self.untrusted.is_some() || self.attempt.recoveries.borrow().is_reference_request() {
            return Ok(false);
        }
        let Some(index) = self.scalar_image_stage(probe, image) else {
            return Ok(false);
        };
        let current = self.rows(rows);
        let Some(column) = probe.sql.as_column() else {
            return Ok(false);
        };
        if current.alias() != Some(&column.relation) || column.physical != probe.sql.physical() {
            return Ok(false);
        }
        let mut covered = false;
        for (scope, group) in self.stages[index].image_inputs() {
            crate::interrupt::planning_charge(1)?;
            let filters = || {
                scope
                    .conditions
                    .iter()
                    .chain(&scope.read_conditions)
                    .chain(&scope.local_read_conditions)
            };
            if group.sql.may_raise() || filters().any(Sql::may_raise) {
                return Ok(false);
            }
            if covered
                || !scope.joins.is_empty()
                || group.tagged()
                || !group.bases().is_empty()
                || group.sql.physical() != probe.sql.physical()
            {
                continue;
            }
            let target = self.rows(scope.rows);
            let key = group.sql.decided();
            let Some(other) = key.as_column() else {
                continue;
            };
            if target.alias() != Some(&other.relation)
                || other.name != column.name
                || other.physical != column.physical
            {
                continue;
            }
            // Apart from the implicit null exclusion of key:image(), every
            // predicate of this input must already hold on the current rows.
            let present = key.clone().is_null(true);
            if !filters().all(|test| test.decided() == present) {
                continue;
            }
            covered = target.bindings.iter().any(|(_, binding)| match binding {
                Binding::Read { binding } => current.bindings.iter().any(|(_, held)| {
                    let Binding::Read { binding: reader } = held else { return false };
                    self.reads.covers_column(
                        reader, &current.relation, binding, &target.relation, other,
                    )
                }),
                _ => false,
            });
        }
        Ok(covered)
    }
}

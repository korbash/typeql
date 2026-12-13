//! Row counts describe work on one pinned cut. They are never used by
//! migration, SQL selection or the statistics protocol.
use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputVolume {
    pub scope: AccessScope,
    pub publication: Position,
    pub from: Option<Position>,
    /// Complete physical table at publication, within scope.
    pub rows: u64,
    /// Journal entries before composition, only for a complete interval.
    pub journal_rows: Option<u64>,
}

impl InputVolume {
    pub(super) fn matches(&self, input: &Interval, scope: &AccessScope) -> bool {
        let Some(definition) = &input.definition else {
            return false;
        };
        self.scope == *scope
            && self.publication == input.to
            && self.from == input.from
            && definition.valid_size(self.rows)
            && input.to.version > 0
            && self.journal_rows.is_none_or(|rows| {
                input.history
                    && input.from.as_ref().is_some_and(|p| {
                        p.generation == input.to.generation
                            && (p != &input.to || rows == 0)
                            && (!definition.key.is_empty()
                                || rows <= input.to.version.saturating_sub(p.version))
                    })
            })
    }
}

/// Input sizes count each selected table or interval once. Do not sum
/// these with the stages below: one SQL query can fuse several stages.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Estimates {
    pub full_rows: Option<u64>,
    pub incremental_rows: Option<u64>,
    pub delivery_rows: Option<u64>,
    pub previous_rows: Option<u64>,
    pub full: Option<Work>,
    pub incremental: Option<Work>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub preimage_rows: Option<u64>,
    pub group_rows: Option<u64>,
    pub compared_keys: RowRange,
    /// Includes insertions and updates. Deletions require no new row.
    pub written_rows: RowRange,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowRange {
    pub min: u64,
    pub max: Option<u64>,
}

impl RowRange {
    fn exact(n: u64) -> Self {
        Self {
            min: n,
            max: Some(n),
        }
    }
}

impl Estimates {
    /// Called after discovery validation and strategy selection, before
    /// sealing. A static proposal exposes stages without assuming any data.
    pub fn for_plan(plan: &RefreshPlan) -> Self {
        let discovery = plan.request.discovery.as_ref();
        let mut result = Self::default();
        if let Some(d) = discovery {
            if !d.capabilities.pinned_reads || !d.capabilities.consistent_inputs {
                return result;
            }
            result.previous_rows = Some(d.previous.as_ref().map_or(0, |p| p.counters.rows_after));
        }
        if plan.definition.mode == Mode::Ingest {
            result.delivery_rows = discovery.and_then(|d| {
                d.intervals
                    .iter()
                    .flat_map(|i| &i.batches)
                    .try_fold(0_u64, |sum, b| sum.checked_add(b.rows))
            });
            return result;
        }
        if !plan.action.executable() && plan.action != Action::FullRequired {
            return result;
        }
        let mut full = Work {
            preimage_rows: Some(0),
            ..Work::default()
        };
        let Some(d) = discovery else {
            result.full = Some(full);
            result.incremental = Some(Work::default());
            return result;
        };
        result.full_rows = d
            .intervals
            .iter()
            .try_fold(0_u64, |sum, i| sum.checked_add(i.volume.as_ref()?.rows));
        let old = if plan.action == Action::Reset {
            0
        } else {
            d.previous.as_ref().map_or(0, |p| p.counters.rows_after)
        };
        // One row per fact. Only an identical resolved population supplies
        // a size; a grouping or filter can have a very different cardinality.
        let metadata_only = plan.action == Action::Verify && plan.jobs.is_empty();
        let new = if metadata_only {
            Some(old)
        } else if plan.definition.single_row == Some(SingleRow::Required) {
            Some(1)
        } else {
            d.intervals.iter().find_map(|i| {
                (i.definition.as_ref()?.domain == plan.definition.domain)
                    .then_some(i.volume.as_ref()?.rows)
            })
        };
        let empty_key = plan.definition.key.is_empty();
        let written_max =
            new.or_else(|| (empty_key || plan.definition.single_row.is_some()).then_some(1));
        let union_max = if empty_key {
            Some(old.max(new.unwrap_or(1)))
        } else {
            written_max.and_then(|n| old.checked_add(n))
        };
        full.compared_keys = if metadata_only {
            RowRange::exact(old)
        } else {
            RowRange {
                // FullRequired can still turn into Reset when --full is
                // requested. Only the new keys are then mandatory.
                min: if plan.action == Action::FullRequired {
                    new.unwrap_or(0)
                } else {
                    old.max(new.unwrap_or(0))
                },
                max: union_max,
            }
        };
        full.written_rows = RowRange {
            min: new.unwrap_or(0),
            max: written_max,
        };
        result.full = Some(full);
        let continuous = d.intervals.iter().all(|i| {
            i.from
                .as_ref()
                .is_some_and(|p| p == &i.to || (i.history && p.generation == i.to.generation))
        });
        // A selected incremental plan can replace an isolated slot from
        // its current input. The missing journal hides only the delta size.
        if d.previous.is_none()
            || (!continuous && plan.action != Action::Incremental)
            || matches!(plan.action, Action::Reset | Action::FullRequired)
        {
            return result;
        }
        result.incremental_rows = d.intervals.iter().try_fold(0_u64, |sum, i| {
            if i.from.as_ref() == Some(&i.to) {
                Some(sum)
            } else {
                sum.checked_add(i.volume.as_ref()?.journal_rows?)
            }
        });
        result.incremental = Some(if metadata_only {
            Work {
                preimage_rows: Some(0),
                group_rows: Some(0),
                compared_keys: RowRange::exact(0),
                written_rows: RowRange::exact(0),
            }
        } else if plan.action == Action::Verify {
            // The read-only snapshot check compares the stored target
            // against a complete projection. No candidate can be written.
            Work {
                preimage_rows: Some(0),
                group_rows: None,
                compared_keys: RowRange {
                    min: old,
                    max: union_max,
                },
                written_rows: RowRange::exact(0),
            }
        } else {
            Work {
                compared_keys: RowRange {
                    min: 0,
                    max: union_max,
                },
                written_rows: RowRange {
                    min: 0,
                    max: written_max,
                },
                ..Work::default()
            }
        });
        result
    }
}

use super::{Action, Decision, Definition};
use typeql_protocol::refresh::{HistoryContract, Interval};

pub(super) fn compare(
    plan: &mut Decision,
    old: &Definition,
    before: &HistoryContract,
    new: &Definition,
    after: &HistoryContract,
) {
    let migration = &mut plan.migration;
    // Share the preservation proof with the wire validator. Source slot
    // formulas identify stable roles. Predicates live separately on each
    // branch and can change only with a full check of the archive.
    if !new.preserves_history(old) {
        let reason = if before.identity != after.identity
            || before.key != after.key
            || before.revision != after.revision
        {
            "no verified bijection preserving history family, typed key roles and revision order"
        } else {
            "retained branches, their equations and batch references must survive migration"
        };
        migration.incompatible.push(reason.into());
    }

    // A projection that is absent from *every* retained branch is NULL
    // there by construction. Otherwise require a proven copy, including
    // applicability on each retained branch, even for nullable fields.
    for slot in new
        .slots
        .iter()
        .filter(|s| migration.added.contains(&s.name))
    {
        let name = &slot.name;
        match new.history_copy_source(old, slot) {
            Ok(Some(source)) => {
                migration.copies.insert(name.clone(), source.name.clone());
                plan.diagnostics.push(format!(
                    "{name}: copy {} on every retained revision",
                    source.name
                ));
            }
            Ok(None) => plan.diagnostics.push(format!(
                "{name}: fill NULL on retained history branches without this field"
            )),
            Err(reason) => migration.incompatible.push(reason),
        }
    }
    migration.transitions =
        before != after || old.catalogs != new.catalogs || old.contract != new.contract;
    if migration.transitions {
        plan.diagnostics.push(
            "validate all retained revisions, including superseded states, against the new branch declarations and references before publication".into(),
        );
    }
    plan.diagnostics
        .extend(migration.incompatible.iter().cloned());
}

pub(super) fn ingest(
    plan: &mut Decision,
    old: Option<&Definition>,
    new: &Definition,
    input: &Interval,
    reset: bool,
    moved: bool,
) {
    let initial = input.from.is_none() && input.batches.first().is_some_and(|b| b.batch_id == 1);
    if !plan.migration.incompatible.is_empty() {
        plan.select(
            Action::MigrationRequired,
            "preserve the existing history and supply a checked migration before switching",
        );
    } else if old.is_some() && !input.history {
        plan.select(
            Action::Unavailable,
            "missing history evidence, restore the verified archive or replay all deliveries",
        );
    } else if moved {
        if reset && initial {
            plan.select(
                Action::Reset,
                "carry the verified archive into the new generation before applying its first delta",
            );
        } else {
            plan.select(
                Action::MigrationRequired,
                "changing history input requires --reset and an initial delta at a verified boundary",
            );
        }
    } else if old.is_none() {
        if !initial {
            plan.select(Action::Unavailable, "waiting for an initial history delta");
        }
    } else if input
        .from
        .as_ref()
        .is_none_or(|p| p.generation != input.to.generation)
    {
        plan.select(
            Action::MigrationRequired,
            "cannot continue history across an unverified generation boundary",
        );
    } else if old == Some(new) && input.batches.is_empty() {
        plan.select(
            Action::Verify,
            "no pending batches or history definition changes",
        );
    }
}

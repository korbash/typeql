//! Freshness is a property of the tables that implement a read. A required
//! maximum applies separately to every table, including referenced sets.
use super::*;

/// Compare declared guarantees only. An unknown lag proves no bound.
pub(crate) fn meets_lag(declared: Option<u64>, max_lag: Option<u64>) -> bool {
    max_lag.is_none_or(|limit| declared.is_some_and(|lag| lag <= limit))
}

impl Representation {
    pub(crate) fn meets_lag(&self, max_lag: Option<u64>) -> bool {
        meets_lag(self.max_lag, max_lag)
    }
}

impl Store {
    /// Whether `key` is a published table that passes `test`.
    fn table_satisfies(&self, key: &str, test: impl FnOnce(&Representation) -> bool) -> Result<bool> {
        Ok(match self.physical_binding(key)? {
            Some(PhysicalBinding {
                contract: Contract::Representation(table),
                ..
            }) => test(&table),
            _ => false,
        })
    }

    pub(super) fn source_meets_lag(&self, key: &str, max_lag: Option<u64>) -> Result<bool> {
        self.table_satisfies(key, |table| table.meets_lag(max_lag))
    }

    /// Restrict a published record before collecting demand. Source numbers
    /// in stored recipes are positions in the original ordered list of reads.
    pub(crate) fn recovery_for_lag(
        &self,
        recovery: Recovery,
        max_lag: Option<u64>,
    ) -> Result<(Option<Recovery>, Vec<String>)> {
        self.recovery_for_reads(recovery, max_lag, None)
    }

    /// Apply physical restrictions together, before renumbering recipes.
    pub(crate) fn recovery_for_reads(
        &self,
        mut recovery: Recovery,
        max_lag: Option<u64>,
        independent: Option<&dyn Fn(&Representation) -> bool>,
    ) -> Result<(Option<Recovery>, Vec<String>)> {
        let mut excluded = Vec::new();
        if !recovery.is_automatic() {
            return Ok((None, excluded));
        }
        if independent.is_some() {
            // Re-resolve inverse keys under the same restriction. A stored
            // proof can include a different implementation of the key.
            recovery.lookups.clear();
        }
        if max_lag.is_some() || independent.is_some() {
            let mut eligible = BTreeSet::new();
            for (name, binding) in &recovery.sources {
                crate::interrupt::check()?;
                if max_lag.is_some() && !self.source_meets_lag(binding, max_lag)? {
                    excluded.push(name.clone());
                    continue;
                }
                if let Some(allowed) = independent {
                    if !self.table_satisfies(binding, allowed)? {
                        continue;
                    }
                }
                eligible.insert(binding.clone());
            }
            if recovery
                .parts
                .iter()
                .any(|part| !eligible.contains(&part.binding))
            {
                return Ok((None, excluded));
            }
            recovery
                .sources
                .retain(|_, binding| eligible.contains(binding));
            let mut positions = Vec::with_capacity(recovery.reads.len());
            let mut next = 0;
            recovery.reads.retain(|read| {
                let keep = match read.kind {
                    ReadKind::Partition => !recovery.parts.is_empty(),
                    _ => eligible.contains(&read.binding),
                };
                positions.push(keep.then_some(next));
                next += usize::from(keep);
                keep
            });
            recovery.stored.retain_mut(|stored| {
                let Some(old) = stored.read else {
                    return recovery.sources.contains_key(&stored.table);
                };
                stored.read = positions.get(old).copied().flatten();
                stored.read.is_some()
            });
        }
        let enumerates = recovery.enumerators().next().is_some();
        if enumerates {
            recovery.coalesce_stored_applications(self)?;
        }
        Ok((enumerates.then_some(recovery), excluded))
    }
}

#[test]
fn declared_lag_must_establish_the_requested_inclusive_limit() {
    for (declared, limit, allowed) in [
        (None, None, true),
        (Some(u64::MAX), None, true),
        (None, Some(u64::MAX), false),
        (None, Some(0), false),
        (Some(0), Some(0), true),
        (Some(1), Some(0), false),
        (Some(9), Some(10), true),
        (Some(10), Some(10), true),
        (Some(11), Some(10), false),
    ] {
        assert_eq!(meets_lag(declared, limit), allowed, "{declared:?}, {limit:?}");
    }
}

#[test]
fn freshness_preserves_recipe_indices_and_requires_a_complete_enumerator() -> Result<()> {
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::{Completed, SetPlan},
    };
    let store = Store::memory()?;
    let number = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
    let root = store.save_cell(
        CellFormula {
            operation: Operation::fixture("lag-root".into(), Datum::Null),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(number.clone()),
                source: None,
            },
            StaticType::Set(number),
        )?,
    )?;
    let slot = BindingCell::named("record", "target");
    let formula = CellId::fixture("amount");
    let mut record = Recovery {
        role: RecoveryRole::Automatic,
        target: slot.clone(),
        target_selection: slot.clone(),
        target_view: Default::default(),
        identity: "id".into(),
        fact_value: vec![],
        reads: vec![],
        parts: vec![],
        discriminator: None,
        sources: BTreeMap::new(),
        tables: vec![],
        lookups: vec![],
        stored: vec![],
    };
    for (name, max_lag, kind) in [
        ("catalog", None, ReadKind::Whole),
        ("daily", Some(86400), ReadKind::Whole),
        ("recent", Some(900), ReadKind::Whole),
        ("extra", Some(0), ReadKind::Optional),
    ] {
        let table = Representation {
            domain: slot.clone(),
            selection: slot.clone(),
            row: None,
            slots: None,
            optional: kind == ReadKind::Optional,
            max_lag,
            fill: Default::default(),
            scope: Default::default(),
            storage: if name == "catalog" {
                Storage::Finite { rows: vec![] }
            } else {
                Storage::Table(crate::storage::bindings::TableStorage {
                    database: "db".into(),
                    table: name.into(),
                    key: None,
                    json: Default::default(),
                })
            },
            name: name.into(),
            unused: vec![],
            row_inverse: vec![],
        };
        store.stage_physical_binding(
            name,
            root,
            Contract::Representation(table),
            NameOwner::from_module("fixture"),
            None,
        )?;
        record.sources.insert(name.into(), name.into());
        record.stored.push(StoredFormula {
            formula,
            table: name.into(),
            slot: "amount".into(),
            kind,
            subject: String::new(),
            read: Some(record.reads.len()),
            cell: Some(slot.clone()),
            rule: String::new(),
            field: None,
        });
        if name == "recent" {
            let mut alternate = record.stored.last().unwrap().clone();
            alternate.slot = "amount_alt".into();
            alternate.cell = Some(BindingCell::named("record", &alternate.slot));
            record.stored.push(alternate);
        }
        record.reads.push(RecoveryRead {
            source: name.into(),
            binding: name.into(),
            kind,
            population: slot.clone(),
            fields: vec![],
        });
    }
    assert_eq!(
        store.recovery_for_lag(record.clone(), None)?.0.as_ref(),
        Some(&record)
    );
    assert!(store
        .recovery_for_lag(record.clone(), Some(899))?
        .0
        .is_none());
    let (fresh, excluded) = store.recovery_for_lag(record.clone(), Some(900))?;
    assert_eq!(excluded, ["catalog", "daily"]);
    let fresh = fresh.unwrap();
    assert_eq!(fresh.reads.len(), 2);
    let independent = |table: &Representation| table.name != "daily";
    let (filtered, excluded) =
        store.recovery_for_reads(record.clone(), Some(86400), Some(&independent))?;
    assert_eq!(excluded, ["catalog"]);
    assert_eq!(filtered, Some(fresh.clone()));
    let recipes = fresh
        .stored_recipes(&formula)
        .map(|(i, entry)| {
            assert_eq!(entry.table, fresh.reads[i].binding);
            (i, entry.slot.as_str(), entry.table.as_str())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        recipes,
        [
            (0, "amount", "recent"),
            (0, "amount_alt", "recent"),
            (1, "amount", "extra")
        ]
    );

    record.role = RecoveryRole::Required {
        explicit: true,
        max_lag: None,
    };
    assert!(store.recovery_for_lag(record.clone(), None)?.0.is_none());
    record.role = RecoveryRole::Automatic;
    record.reads.truncate(1);
    record.reads[0].kind = ReadKind::Partition;
    record.reads[0].binding.clear();
    record.stored.clear();
    record.parts = ["daily", "recent"]
        .into_iter()
        .map(|name| RecoveryPart {
            population: slot.clone(),
            binding: name.into(),
            literals: vec![],
            bound: None,
        })
        .collect();
    assert!(store
        .recovery_for_lag(record.clone(), Some(900))?
        .0
        .is_none());
    assert!(store
        .recovery_for_reads(record.clone(), None, Some(&independent))?
        .0
        .is_none());
    assert!(store
        .recovery_for_reads(record.clone(), None, Some(&|_| true))?
        .0
        .is_some());
    assert!(store.recovery_for_lag(record, Some(86400))?.0.is_some());
    Ok(())
}

//! Exercise the same failures where each family records its evidence.
use super::{batch::Batch, *};
use crate::semantic_plan::values::{Completed, SetPlan, Value};
use crate::statistics::Evidence;
use crate::storage::{cell_operation::Datum, CellFormula, DeclarationLocation, NameOwner};

pub(crate) fn check(mut record: impl FnMut(CoreError) -> Result<Evidence>) -> Result<()> {
    let defect = CoreError::Read(crate::ReadFailure::SqlPlannerDefect {
        message: "planner defect".into(),
        location: Some(DeclarationLocation {
            path: "test.lua".into(),
            line: 42,
        }),
    });
    assert!(!defect.invalidates_command());
    for failure in [
        defect,
        CoreError::Internal("unexpected".into()),
        CoreError::Limit(crate::interrupt::CANCELLED.into()),
        CoreError::LocatedLimit {
            message: "budget exhausted".into(),
            location: "test.lua:42".into(),
        },
        CoreError::Storage("read failed".into()),
        CoreError::InputConflict("different version".into()),
    ] {
        assert_eq!(record(failure.clone()).unwrap_err(), failure);
    }
    assert!(matches!(
        record(CoreError::UnavailableReference("no independent source".into()))?,
        Evidence::NoEvidence { reason } if reason.contains("no independent source")
    ));
    Ok(())
}

pub(super) fn check_record(
    mut record: impl FnMut(&Store, TestRelation<'_>, &mut Batch, CoreError) -> Result<()>,
) -> Result<()> {
    let store = Store::memory()?;
    let dtype = Type::builtin(BuiltinKind::Unit);
    let cell = store.save_cell(
        CellFormula {
            operation: Operation::fixture("data test".into(), Datum::Null),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype),
        )?,
    )?;
    let input = |slot| store.physical_input("t", slot, cell, NameOwner::from_module("test"));
    let representation = Representation {
        domain: input("domain")?,
        selection: input("selection")?,
        row: None,
        slots: None,
        optional: false,
        max_lag: None,
        fill: Default::default(),
        scope: Default::default(),
        storage: Storage::Table(crate::storage::bindings::TableStorage {
            database: "db".into(),
            table: "t".into(),
            key: None,
            json: Default::default(),
        }),
        name: "db.t".into(),
        unused: vec![],
        row_inverse: vec![],
    };
    check(|error| {
        let rows = TestRelation {
            binding: "t",
            representation: &representation,
            row_key: RowKey {
                rule: RowKeyRule::SingleRow,
                null_excludes_row: false,
                parts: vec![],
                fixed: None,
                premises: vec![],
            },
            equations: vec![],
            conditions: vec![],
            columns: BTreeMap::new(),
            documents: BTreeMap::new(),
            key: vec![],
            fact_checks: vec![],
        };
        let mut batch = Batch::default();
        let result = record(&store, rows, &mut batch, error);
        assert!(batch.jobs.is_empty());
        assert_eq!(batch.checks.len(), usize::from(result.is_ok()));
        result?;
        Ok(batch.checks.pop().unwrap().evidence)
    })
}

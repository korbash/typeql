use super::*;
use crate::semantic_plan::{identity::BuiltinKind, Type};
use crate::sql::planner::{self, refresh_reads, Attempt};
use crate::sql::relation::{self, Dialect};
use crate::storage::{
    cell_operation::{Argument, Component, Datum, Method, Operation, SetRecipe},
    CellInput, LocalCells,
};

// Exercise the common grouping/lookup pipeline with a real recovered
// table. ID orders revisions, (STATUS, BUYER) is the typed business key,
// and a zero AMOUNT encodes the missing live tag.
#[test]
fn current_joins_the_maximum_on_every_role_before_rejecting_deletes(
) -> std::result::Result<(), crate::CoreError> {
    refresh_reads::tests::model(|store, root, fields| {
        let mut local = LocalCells::new();
        let mut eval = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
        let mut add = |operation, inputs: &[CellId]| -> std::result::Result<_, crate::CoreError> {
            let formula = CellFormula {
                operation,
                inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
            };
            Ok(store.temporary_cell(&mut eval, &mut local, formula)?.0)
        };
        let key = add(
            Operation::Product {
                named: true,
                fields: vec![
                    Component {
                        name: Some("tenant".into()),
                        value: Argument::Input(0),
                    },
                    Component {
                        name: Some("number".into()),
                        value: Argument::Input(1),
                    },
                ],
            },
            &[fields["STATUS"], fields["BUYER"]],
        )?;
        let deleted = add(
            Operation::Call {
                method: Method::Is,
                arguments: vec![Argument::Scalar(0.into())],
            },
            &[fields["AMOUNT"]],
        )?;
        let null_type = add(
            Operation::Set(SetRecipe::Structural(Type::builtin(BuiltinKind::Null))),
            &[],
        )?;
        let null = add(Operation::Literal(Datum::Null), &[null_type])?;
        let version = add(Operation::Case, &[root, deleted, null, fields["AMOUNT"]])?;
        let current = Current {
            input: root,
            key,
            revision: fields["ID"],
            version,
            id: key,
        };
        let formula = CellFormula {
            operation: Operation::Current,
            inputs: [root, key, current.revision, version, current.id]
                .map(CellInput::Cell)
                .into(),
        };
        let attempt = Attempt::direct(store);
        let plan = || -> Result<_> {
            let displays = Default::default();
            let conditions = Default::default();
            let decisions = Default::default();
            let mut planner =
                planner::planner(&attempt, &local, &displays, &conditions, &decisions, None)?;
            let mut scopes = planner.current_states(&formula, current)?;
            let scope = scopes.pop().expect("one source");
            let rev = planner.cell(&current.revision, scope.rows)?;
            let mut output = planner.select(vec![rev.sql.aliased("rev")], scope)?;
            let ctes = planner.finish(&mut output)?;
            let roles = planner::output_roles(&mut planner);
            Ok(
                relation::normalize_for(&ctes, &output, &roles, &planner.layouts, Dialect::Sqlite)?
                    .print()?,
            )
        };
        let sql = plan().map_err(planner::Failure::into_error)?;
        let db = rusqlite::Connection::open_in_memory().unwrap();
        for table in ["SOURCE", "RESULT", "CHILD"] {
            db.execute_batch(&format!(
                "CREATE TABLE {table}(ID INTEGER, BUYER INTEGER, AMOUNT REAL, STATUS TEXT);
                 INSERT INTO {table} VALUES
                 (1, 7, 2, 'A'), (4, 7, 0, 'A'), (3, 7, 9, 'A'),
                 (2, 7, 1, 'B'), (5, 8, 0, 'A'), (7, 8, 1, 'A'), (6, 8, 2, 'A');"
            ))
            .unwrap();
        }
        let mut actual = db
            .prepare(&sql)
            .unwrap()
            .query_map([], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        actual.sort_unstable();
        assert_eq!(actual, [2, 7], "{sql}");
        Ok(())
    })
}

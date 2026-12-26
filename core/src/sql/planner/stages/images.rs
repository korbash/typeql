//! Both kinds of image run through the same planner, including a stored
//! implementation of the input and the SQLite dialect's key lowering.
use super::*;
use crate::semantic_plan::{identity::BuiltinKind, Type};
use crate::sql::planner::{self, refresh_reads, Attempt};
use crate::sql::relation;
use crate::storage::{
    cell_operation::{Argument, Datum, Method, Operation, SetRecipe},
    CellInput, LocalCells,
};

#[test]
fn full_image_keeps_one_null_iff_the_input_produces_it() -> std::result::Result<(), crate::CoreError>
{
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
        let missing = add(
            Operation::Call {
                method: Method::Is,
                arguments: vec![Argument::Scalar(0.into())],
            },
            &[fields["AMOUNT"]],
        )?;
        let null = Type::builtin(BuiltinKind::Null);
        let null_type = add(Operation::Set(SetRecipe::Structural(null.clone())), &[])?;
        let none = add(Operation::Literal(Datum::Null), &[null_type])?;
        let key = add(Operation::Case, &[root, missing, none, fields["BUYER"]])?;
        let public = add(Operation::Image, &[key])?;
        let attempt = Attempt::direct(store);
        let plan = |source: Option<Source>| -> Result<_> {
            let conditions = Default::default();
            let decisions = Default::default();
            let mut planner = planner::planner(&attempt, &local, &conditions, &decisions, None)?;
            let cell = planner.fetch().cell(&public)?;
            let Plan::Set {
                source: Some(public),
                ..
            } = &cell.result.value
            else {
                panic!("image did not evaluate: {:?}", cell.result.value);
            };
            let source = source.as_ref().unwrap_or(public);
            let population = planner.population_key(source, &cell.formula)?;
            let mut scopes = planner.rows_of(&cell.formula, source, &[])?;
            assert_eq!(scopes.len(), 1);
            let scope = scopes.pop().unwrap();
            let fact = planner.fact_of(&population, scope.rows)?;
            let mut output = planner.select(vec![fact.sql.aliased("fact")], scope)?;
            let ctes = planner.finish(&mut output)?;
            let roles = planner::output_roles(&mut planner);
            Ok(
                relation::normalize_for(&ctes, &output, &roles, &planner.layouts, Dialect::Sqlite)?
                    .print()?,
            )
        };
        let full = Source::full_image(Source::Input(key), Expr::Input(key));
        let sql = plan(Some(full)).map_err(planner::Failure::into_error)?;
        let public_sql = plan(None).map_err(planner::Failure::into_error)?;
        let constant = Source::full_image(
            Source::Input(key),
            Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Null {},
            })),
        );
        let constant_sql = plan(Some(constant)).map_err(planner::Failure::into_error)?;
        let singleton =
            plan(Some(Source::Nominal { domain: null })).map_err(planner::Failure::into_error)?;
        let empty = plan(Some(Source::Nominal {
            domain: Type::empty(),
        }))
        .map_err(planner::Failure::into_error)?;
        // The same static target admits null in both cases. Its exact
        // population contains either that one row or no row at all.
        let membership = |keep: bool| -> Result<_> {
            let conditions = Default::default();
            let decisions = Default::default();
            let mut planner = planner::planner(&attempt, &local, &conditions, &decisions, None)?;
            let formula = CellFormula {
                operation: Operation::Call {
                    method: Method::Is,
                    arguments: vec![Argument::Input(1)],
                },
                inputs: vec![CellInput::Cell(key), CellInput::Cell(null_type)],
            };
            let source = Source::Filter {
                input: Box::new(Source::Input(null_type)),
                predicate: Expr::Node(Box::new(crate::formula::Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Literal { value: keep.into() },
                })),
                proof: None,
            };
            let scope = planner.populations(&root)?.pop().expect("one read");
            let answer = planner.in_query(
                &formula,
                &Expr::Input(key),
                &Expr::Input(null_type),
                &source,
                scope.rows,
            )?;
            let mut output = planner.select(vec![answer.aliased("answer")], scope)?;
            let ctes = planner.finish(&mut output)?;
            let roles = planner::output_roles(&mut planner);
            Ok(
                relation::normalize_for(&ctes, &output, &roles, &planner.layouts, Dialect::Sqlite)?
                    .print()?,
            )
        };
        let contains = membership(true).map_err(planner::Failure::into_error)?;
        let excludes = membership(false).map_err(planner::Failure::into_error)?;
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let rows = |sql: &str| {
            let mut results = db
                .prepare(sql)
                .unwrap_or_else(|e| panic!("{e}: {sql}"))
                .query_map([], |row| row.get::<_, Option<i64>>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            results.sort_unstable();
            results
        };
        let tables = ["SOURCE", "RESULT", "CHILD"];
        for table in tables {
            db.execute_batch(&format!(
                "CREATE TABLE {table}(ID INTEGER, BUYER INTEGER, AMOUNT REAL, STATUS TEXT);"
            ))
            .unwrap();
        }
        assert_eq!(rows(&singleton), [None], "{singleton}");
        for query in [&sql, &public_sql, &constant_sql, &empty] {
            assert!(rows(query).is_empty(), "{query}");
        }
        for table in tables {
            db.execute_batch(&format!(
                "INSERT INTO {table} VALUES (1,7,0,'a'),(2,8,0,'b'),(3,9,2,'a'),(4,9,3,'b');"
            ))
            .unwrap();
        }
        assert_eq!(rows(&sql), [None, Some(9)], "{sql}");
        assert_eq!(rows(&constant_sql), [None], "{constant_sql}");
        assert_eq!(rows(&public_sql), [Some(9)], "{public_sql}");
        assert_eq!(
            rows(&contains),
            [Some(0), Some(0), Some(1), Some(1)],
            "{contains}"
        );
        assert_eq!(rows(&excludes), [Some(0); 4], "{excludes}");
        Ok(())
    })
}

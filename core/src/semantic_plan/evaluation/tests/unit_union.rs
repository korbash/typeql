//! An overlap between two images requires duplicate elimination on the
//! complete value of each member, including the independent Unit fact.
use super::*;
use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};

fn record<'a>(
    evaluator: &'a mut Evaluator,
    cells: &'a mut Cells,
) -> impl FnMut(Operation, &[CellId]) -> CellId + 'a {
    move |operation, inputs| {
        let formula = CellFormula {
            operation,
            inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
        };
        let value = evaluate(evaluator, &formula, cells);
        insert(cells, formula, value)
    }
}

fn unit() -> Operation {
    Operation::Set(cell_operation::SetRecipe::Base(BaseIdentity::Builtin(
        BuiltinKind::Unit,
    )))
}

fn count() -> Operation {
    Operation::Call {
        method: Method::Count,
        arguments: vec![],
    }
}

fn sql(cells: &Cells, entry: &CellId) -> Result<String> {
    let query = sql_fixture::dimension(cells, entry, "total", |_, _| {
        serde_json::from_value(json!({
            "tag": "table", "table": "main.items", "identity": "id"
        }))
        .unwrap()
    })?;
    Ok(query.sql)
}

fn union_count_sql(unit_first: bool) -> Result<String> {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let base = domain(&mut cells, &item);
    // The nullable image skips NULL and has its own filter. The two
    // groupings then stay separate (SQLite has no GROUPING SETS).
    let boolean = &types["Bool"];
    let maybe_boolean = boolean.union(&types["Null"])?;
    let p = application::field(&mut cells, &base, &item, boolean, "p", false, false);
    let q = application::field(&mut cells, &base, &item, &maybe_boolean, "q", false, true);
    let count = {
        let mut cell = record(&mut evaluator, &mut cells);
        let p = cell(Operation::Image, &[p]);
        let q = cell(Operation::Image, &[q]);
        let unit = cell(unit(), &[]);
        let members = if unit_first {
            [unit, p, q]
        } else {
            [p, q, unit]
        };
        let union = cell(Operation::OneOf, &members);
        cell(count(), &[union])
    };
    sql(&cells, &count)
}

#[test]
fn overlapping_boolean_images_keep_unit_distinct_from_true() -> Result<()> {
    for first in [false, true] {
        let sql = union_count_sql(first)?;
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY, p BOOLEAN, q BOOLEAN);")
            .unwrap();
        for (change, expected) in [
            ("INSERT INTO items VALUES (1, TRUE, TRUE)", 2),
            ("INSERT INTO items VALUES (2, TRUE, NULL)", 2),
            ("INSERT INTO items VALUES (3, TRUE, FALSE)", 3),
            ("DELETE FROM items", 1),
        ] {
            db.execute(change, []).unwrap();
            let count: i64 = db
                .query_row(&sql, [], |row| row.get("total"))
                .unwrap_or_else(|error| panic!("{error}\n{sql}"));
            assert_eq!(count, expected, "{change}, unit first = {first}\n{sql}");
        }
    }
    Ok(())
}

#[test]
fn empty_input_keeps_the_unit_row_and_the_cube_grand_total() -> Result<()> {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let base = domain(&mut cells, &item);
    let (unit, count, total) = {
        let mut cell = record(&mut evaluator, &mut cells);
        let unit = cell(unit(), &[]);
        let count = cell(count(), &[base]);
        // The full roll-up has a literal level and the Unit marker for each axis.
        let marker = cell(Operation::Unit, &[]);
        let key = cell(
            Operation::Product {
                named: true,
                fields: vec![
                    Component {
                        name: Some("buyer".into()),
                        value: Syntax::Input(0),
                    },
                    Component {
                        name: Some("level".into()),
                        value: Syntax::Scalar(Datum::from(json!(""))),
                    },
                ],
            },
            &[marker],
        );
        let total = cell(Operation::Image, &[key]);
        (unit, count, total)
    };
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY);")
        .unwrap();
    for population in [unit, total] {
        let query = sql(&cells, &population)?;
        let rows: i64 = db
            .query_row(&format!("SELECT COUNT(*) FROM ({query})"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 1, "{query}");
    }
    let query = sql(&cells, &count)?;
    let result: Option<i64> = db.query_row(&query, [], |row| row.get("total")).unwrap();
    assert_eq!(result, None, "{query}");
    Ok(())
}

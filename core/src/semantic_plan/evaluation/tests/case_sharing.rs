//! Review 8, item 4.1: a case chain that reads the previous value in two
//! branches is a DAG. Branch narrowing must evaluate each shared input once
//! per assumption set, not once per path.
use super::dates::{scalar, temporal_types};
use super::*;

/// Inputs one evaluation may read before the test stops it. A path walk of
/// the 40-level chain needs about 2^40 reads.
const FETCH_LIMIT: usize = 200_000;
/// Inputs one level of the chain may read.
const READS_PER_LEVEL: usize = 64;

fn counted(
    evaluator: &mut Evaluator,
    formula: &CellFormula,
    cells: &Cells,
) -> (std::result::Result<Completed, crate::CoreError>, usize) {
    let mut reads = 0;
    let result = evaluator.evaluate(formula, |id: &CellId| {
        reads += 1;
        if reads > FETCH_LIMIT {
            return Err(crate::CoreError::Internal(format!(
                "case evaluation read more than {FETCH_LIMIT} inputs"
            )));
        }
        cells
            .get(id)
            .cloned()
            .ok_or_else(|| crate::CoreError::Internal("missing test cell".into()))
    });
    (result, reads)
}

#[test]
fn nested_case_over_a_shared_previous_value_reads_a_bounded_number_of_inputs_per_level() {
    let (types, item) = temporal_types();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let number = types["Number"].clone();
    let amount = scalar(&mut cells, &rows, &item, &number, json!(0), false);
    let mut e = Evaluator::new(&types).unwrap();
    let one = {
        let dtype = number.literal(&json!(1).into()).unwrap();
        let set = insert(
            &mut cells,
            CellFormula {
                operation: Operation::fixture("fixture-type".into(), Datum::from(json!(dtype))),
                inputs: vec![],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: None,
                },
                StaticType::Set(dtype),
            )
            .unwrap(),
        );
        let formula = CellFormula {
            operation: Operation::Literal(Datum::from(json!(1))),
            inputs: vec![CellInput::Cell(set)],
        };
        let value = evaluate(&mut e, &formula, &cells);
        insert(&mut cells, formula, value)
    };
    let mut x = amount;
    let mut reads = Vec::new();
    for i in 1..=40 {
        let test = CellFormula {
            operation: Operation::Call {
                method: Method::Is,
                arguments: vec![Syntax::Scalar(json!(i).into())],
            },
            inputs: vec![CellInput::Cell(amount)],
        };
        let value = evaluate(&mut e, &test, &cells);
        let test = insert(&mut cells, test, value);
        let next = add(&x, &one);
        let value = evaluate(&mut e, &next, &cells);
        let next = insert(&mut cells, next, value);
        let formula = CellFormula {
            operation: Operation::Case,
            inputs: [rows, test, x, next]
                .into_iter()
                .map(CellInput::Cell)
                .collect(),
        };
        let mut evaluator = Evaluator::new(&types).unwrap();
        let (value, count) = counted(&mut evaluator, &formula, &cells);
        let value = value.unwrap_or_else(|error| panic!("level {i}: {error}"));
        reads.push(count);
        x = insert(&mut cells, formula, value);
    }
    let StaticType::Metric(dtype) = &cells[&x].1.r#type else {
        panic!("{:?}", cells[&x].1)
    };
    assert!(dtype.result.subtype(&number).unwrap());
    // Equal assumption sets share results, a narrowing that proves nothing
    // new does not re-evaluate its readers, and a nested case deeper than one
    // level keeps its stored type: every level reads a bounded number of
    // inputs, so the whole chain is linear.
    assert!(
        reads.iter().all(|count| *count <= READS_PER_LEVEL),
        "reads per level: {reads:?}"
    );
}

/// Review 8, item 4.2: cancelling a request interrupts semantic work in Rust.
#[test]
fn an_interrupted_engine_thread_stops_evaluation_with_a_cancellation() {
    let (types, item) = temporal_types();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let number = types["Number"].clone();
    let amount = scalar(&mut cells, &rows, &item, &number, json!(0), false);
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    crate::interrupt::install(flag.clone());
    let sum = add(&amount, &amount);
    let mut e = Evaluator::new(&types).unwrap();
    let (value, _) = counted(&mut e, &sum, &cells);
    assert!(value.is_ok());
    flag.store(true, std::sync::atomic::Ordering::Release);
    let (value, reads) = counted(&mut e, &sum, &cells);
    let error = value.unwrap_err();
    assert_eq!(
        (error.code(), error.to_string().as_str(), reads),
        ("resource-limit", "TypeQL request cancelled", 0)
    );
    flag.store(false, std::sync::atomic::Ordering::Release);
}

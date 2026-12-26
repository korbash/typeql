//! Review 8, item 4.1: a case chain that reads the previous value in two
//! branches is a DAG. Branch narrowing must evaluate each shared input once
//! per assumption set, not once per path.
use super::dates::{scalar, temporal_types};
use super::super::case::NESTED_CASES;
use super::*;

/// Inputs one evaluation may read before the test stops it. A path walk of
/// a chain of N levels needs about 2^N reads.
const FETCH_LIMIT: usize = 200_000;
/// Inputs a level of the chain may read for each level below it.
const READS_PER_NESTED_LEVEL: usize = 16;

#[test]
fn conditional_fields_do_not_retype_a_shared_unconditional_formula_for_each_filter() -> Result<()> {
    use crate::semantic_plan::subject::term;
    use crate::storage::{GraphCell, ReadCells};
    use std::sync::Arc;
    struct Reader {
        graph: BTreeMap<CellId, Arc<GraphCell>>,
        reads: usize,
    }
    impl ReadCells for Reader {
        fn cell(&mut self, id: &CellId) -> Result<Arc<GraphCell>> {
            self.reads += 1;
            Ok(self.graph[id].clone())
        }
    }

    let (types, item) = temporal_types();
    let mut evaluator = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let nullable = types["Number"].union(&types["Null"])?;
    let field = super::application::field(&mut cells, &rows, &item, &nullable, "value", false, true);
    let other = super::application::field(&mut cells, &rows, &item, &types["Integer"], "v", false, false);
    let mut root = field;
    const DEPTH: usize = 32;
    for _ in 0..DEPTH {
        let formula = add(&root, &field);
        let value = evaluate(&mut evaluator, &formula, &cells);
        root = insert(&mut cells, formula, value);
    }
    let mut reader = Reader {
        graph: cells.into_iter().map(|(id, (formula, value))| {
            (id, GraphCell::new(formula, value))
        }).collect(),
        reads: 0,
    };
    let subject = term(&root, &mut reader)?;
    let other = term(&other, &mut reader)?;
    let mut full = 0;
    let mut filtered = 0;
    for version in 1..=16_i64 {
        let mut facts = FilterAssumptions::default();
        facts.insert(other.clone(), types["Number"].literal(&Datum::Integer(version))?)?;
        let facts = Arc::new(facts);
        reader.reads = 0;
        evaluator.types_on_filter(&[root], &facts, None, &mut reader)?;
        full += reader.reads;
        reader.reads = 0;
        let result = evaluator.apply_filter_constraints(
            root, &subject, nullable.clone(), &facts, &mut reader,
        )?;
        assert_eq!(result, nullable);
        filtered += reader.reads;
        if version > 1 {
            assert!(reader.reads <= 2, "repeated a shared walk of {} cells", reader.reads);
        }
    }
    eprintln!("shared nullable formula on 16 filters, cell reads: {full} full, {filtered} with conditional checks");
    assert!(full >= 16 * DEPTH);
    assert!(filtered <= 2 * DEPTH + 32);
    Ok(())
}

pub(super) fn counted(
    evaluator: &mut Evaluator,
    formula: &CellFormula,
    cells: &Cells,
) -> (std::result::Result<Completed, crate::CoreError>, usize) {
    use crate::storage::{GraphCell, ReadCells};
    /// A saved graph: every read of a cell returns the same vertex, with
    /// what was derived beside it.
    struct Reader<'a> {
        cells: &'a Cells,
        graph: BTreeMap<CellId, std::sync::Arc<GraphCell>>,
        reads: usize,
    }
    impl ReadCells for Reader<'_> {
        fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
            self.reads += 1;
            if self.reads > FETCH_LIMIT {
                return Err(crate::CoreError::Internal(format!(
                    "case evaluation read more than {FETCH_LIMIT} inputs"
                )));
            }
            if let Some(cell) = self.graph.get(id) {
                return Ok(cell.clone());
            }
            let (formula, value) = self.cells.get(id).cloned()
                .ok_or_else(|| crate::CoreError::Internal("missing test cell".into()))?;
            let cell = GraphCell::new(formula, value);
            self.graph.insert(*id, cell.clone());
            Ok(cell)
        }
    }
    let mut reader = Reader { cells, graph: BTreeMap::new(), reads: 0 };
    let result = evaluator.evaluate(formula, &mut reader as &mut dyn ReadCells);
    let reads = reader.reads;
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
    for i in 1..=NESTED_CASES {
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
    eprintln!("nested case chain, inputs read per level: {reads:?}, total {}", reads.iter().sum::<usize>());
    // Equal assumption sets share results and a narrowing that proves nothing
    // new does not re-evaluate its readers: a level reads each of the levels
    // below it a bounded number of times, not once per path.
    assert!(
        reads.iter().zip(1..).all(|(count, level)| *count <= READS_PER_NESTED_LEVEL * level),
        "reads per level: {reads:?}"
    );
}

/// Each level tests its own field and the innermost value reads all of them,
/// so no two paths have equal assumptions and the sets multiply with the
/// depth. Exhaustion stops inference with a diagnostic. In particular
/// it cannot make a deeper case silently retain its previous wide type.
#[test]
fn independent_conditions_stop_with_an_explicit_inference_limit() {
    use crate::interrupt::{WorkCounters, WorkKind};
    let (types, item) = temporal_types();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let nullable = types["Number"].union(&types["Null"]).unwrap();
    let mut e = Evaluator::new(&types).unwrap();
    let mut put = |cells: &mut Cells, formula: CellFormula| {
        let value = evaluate(&mut e, &formula, cells);
        insert(cells, formula, value)
    };
    let fields = (0..NESTED_CASES + 4)
        .map(|i| super::application::field(&mut cells, &rows, &item, &nullable, &format!("a{i}"), true, true))
        .collect::<Vec<_>>();
    let mut x = fields[0];
    for field in &fields[1..] {
        let sum = add(&x, field);
        x = put(&mut cells, sum);
    }
    const LIMIT: usize = 4096;
    let mut visited = Vec::new();
    for field in &fields {
        let present = put(&mut cells, CellFormula {
            operation: Operation::Call { method: Method::IsNot, arguments: vec![] },
            inputs: vec![CellInput::Cell(*field)],
        });
        let formula = CellFormula {
            operation: Operation::Case,
            inputs: [rows, present, x, x].into_iter().map(CellInput::Cell).collect(),
        };
        let work = WorkCounters::default();
        let value = {
            let _scope = work.enter();
            let mut query = Evaluator::new(&types).unwrap();
            query.limit_inference_for_test(LIMIT);
            counted(&mut query, &formula, &cells).0
        };
        visited.push(work.count(WorkKind::MatchingTests));
        assert!(visited.iter().all(|count| *count <= LIMIT as u64), "conditions assumed per level: {visited:?}");
        match value {
            Ok(value) => {
                assert!(matches!(value.r#type, StaticType::Metric(_)));
                x = insert(&mut cells, formula, value);
            }
            Err(crate::CoreError::Limit(message)) => {
                assert!(visited.len() > 2, "{visited:?}");
                assert_eq!(message, format!("inference exceeds {LIMIT} steps"));
                return;
            }
            Err(error) => panic!("unexpected failure on {visited:?}: {error}"),
        }
    }
    panic!("limit was not reported, conditions assumed per level: {visited:?}");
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

/// A known part selects one case arm; disproved arms add no restrictions.
#[test]
fn a_known_part_selects_a_case_arm_with_linear_semantic_work() {
    let measure = |n: i64| {
        let (types, item) = temporal_types();
        let mut cells = Cells::new();
        let rows = domain(&mut cells, &item);
        let number = types["Number"].clone();
        let amount =
            super::application::field(&mut cells, &rows, &item, &number, "amount", false, false);
        let absent = scalar(&mut cells, &rows, &item, &types["Null"], json!(null), true);
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut inputs = vec![CellInput::Cell(rows)];
        for i in 1..=n {
            let condition = CellFormula {
                operation: Operation::Call {
                    method: Method::Is,
                    arguments: vec![Syntax::Scalar(i.into())],
                },
                inputs: vec![CellInput::Cell(amount)],
            };
            let value = evaluate(&mut evaluator, &condition, &cells);
            let condition = insert(&mut cells, condition, value);
            inputs.extend([CellInput::Cell(condition), CellInput::Cell(amount)]);
        }
        inputs.push(CellInput::Cell(absent));
        let guards = inputs[1..inputs.len() - 1]
            .chunks_exact(2)
            .map(|pair| {
                let CellInput::Cell(cell) = pair[0] else {
                    unreachable!()
                };
                cell
            })
            .collect::<Vec<_>>();
        let case = CellFormula {
            operation: Operation::Case,
            inputs,
        };
        let value = evaluate(&mut evaluator, &case, &cells);
        let case = insert(&mut cells, case, value);
        struct Reader {
            cells: BTreeMap<CellId, std::sync::Arc<crate::storage::GraphCell>>,
            reads: usize,
        }
        impl crate::storage::ReadCells for Reader {
            fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<crate::storage::GraphCell>> {
                self.reads += 1;
                Ok(std::sync::Arc::clone(&self.cells[id]))
            }
        }
        let mut reader = Reader {
            cells: cells
                .iter()
                .map(|(id, (formula, value))| {
                    (
                        *id,
                        crate::storage::GraphCell::new(formula.clone(), value.clone()),
                    )
                })
                .collect(),
            reads: 0,
        };
        let mut evaluator = Evaluator::new(&types).unwrap();
        for selected in [n, n - 1, n] {
            let assumed = number.literal(&selected.into()).unwrap();
            let assumption = crate::semantic_plan::evaluation::Assumption {
                facts: vec![(crate::semantic_plan::subject::Term::Leaf(amount), assumed.clone())],
                part: Some(crate::semantic_plan::evaluation::PartPopulation {
                    included: "known-part".into(),
                    parents: vec![],
                    excluded: vec![],
                    domain: Some(item.clone()),
                }),
            };
            let conditions = evaluator
                .types_assuming(&guards, &assumption, &mut reader)
                .unwrap();
            let boolean = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool);
            for (i, dtype) in conditions.into_iter().enumerate() {
                assert_eq!(
                    dtype,
                    Some(
                        boolean
                            .literal(&((i as i64 + 1 == selected).into()))
                            .unwrap()
                    )
                );
            }
            let result = evaluator
                .types_assuming(&[case], &assumption, &mut reader)
                .unwrap();
            assert_eq!(result, vec![Some(assumed)]);
        }
        reader.reads
    };
    let small = measure(32);
    let large = measure(64);
    assert!(large < small * 5 / 2, "32={small}, 64={large}");
}

//! Errors met while a nested case is typed under the facts of an outer one.
//! Those facts can make it ill-typed, and then it keeps its type (§3.2). Any
//! other failure stops the inference and gives no type at all.
use super::super::super::work::measured;
use super::work::{references, References};
use super::*;
use crate::error::{SemanticError, SemanticErrorKind};

/// Reads a saved graph until its reads run out, then only fails.
struct Failing<'a> {
    saved: Saved<'a>,
    left: usize,
    error: &'a crate::CoreError,
    failed: bool,
}

impl ReadCells for Failing<'_> {
    fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
        if self.left == 0 {
            self.failed = true;
            return Err(self.error.clone());
        }
        self.left -= 1;
        self.saved.cell(id)
    }
}

/// Where `high` is a thing, `nested` reads a metric of persons only.
fn ill_typed_below() -> (Model, CellFormula) {
    let mut model = Model::new(false, false);
    let References { bases, fields: [person, thing], numbers: [tier, size] } = references(&mut model);
    let [high, low] = [4, 2].map(|bound| {
        let below = model.compared(Method::Lte, bound);
        model.case(&[(below, person)], thing)
    });
    let [high_person, low_person, high_thing] = [(high, bases[0]), (low, bases[0]), (high, bases[1])]
        .map(|(value, base)| model.call(Method::Is, vec![Syntax::Input(1)], &[value, base]));
    let read = model.save(CellFormula::application(high, tier));
    let other = model.save(CellFormula::application(high, size));
    let one = model.number(Some(1));
    let nested = model.case(&[(low_person, read), (high_thing, other)], one);
    let formula = case(&model.rows, &[(high_person, one)], &nested);
    (model, formula)
}

/// The result with `reads` reads allowed, and whether one more was tried.
fn evaluated(
    model: &Model, evaluator: &mut Evaluator, formula: &CellFormula, reads: usize, error: &crate::CoreError,
) -> (Result<Completed>, bool) {
    let mut graph = BTreeMap::new();
    let mut reader = Failing { saved: Saved { cells: &model.cells, graph: &mut graph }, left: reads, error, failed: false };
    let result = evaluator.evaluate(formula, &mut reader as &mut dyn ReadCells);
    (result, reader.failed)
}

fn unlimited(model: &Model, evaluator: &mut Evaluator, formula: &CellFormula) -> Completed {
    evaluated(model, evaluator, formula, usize::MAX, &crate::CoreError::Internal("no read fails".into())).0.unwrap()
}

fn key(value: &Completed) -> Vec<u8> {
    crate::canonical::key(value).unwrap()
}

#[test]
fn only_an_ill_typed_nested_case_keeps_its_type() {
    let (model, formula) = ill_typed_below();
    let evaluator = || Evaluator::new(&model.types).unwrap();
    let (complete, work) = measured(|| unlimited(&model, &mut evaluator(), &formula));
    assert!(model.types["Number"].subtype(result_type(&complete)).unwrap());
    assert!(!work.undecided.is_empty(), "no nested case is ill-typed");
    assert!(work.undecided.iter().all(|error| error.contains("not applicable")), "{:?}", work.undecided);

    let depth = SemanticError::new(SemanticErrorKind::NestingDepth, "too deep".into());
    let mut wrong = Vec::new();
    for error in [
        crate::CoreError::Storage("damaged row".into()),
        crate::CoreError::Internal("broken invariant".into()),
        crate::CoreError::Limit("out of budget".into()),
        crate::CoreError::Semantic(depth),
    ] {
        let (mut failures, mut ignored) = (0, Vec::new());
        for reads in 0.. {
            let mut reused = evaluator();
            let (outcome, failed) = evaluated(&model, &mut reused, &formula, reads, &error);
            let reported = match &outcome {
                Ok(Completed { value: Value::Error(found), .. }) => found.to_string() == error.to_string(),
                Ok(_) => false,
                Err(found) => found == &error,
            };
            if !failed {
                assert_eq!(key(&outcome.unwrap()), key(&complete));
                break;
            }
            failures += 1;
            if !reported {
                ignored.push(reads);
            }
            // What the failed attempt left behind changes nothing.
            if reads % 16 == 0 {
                assert_eq!(key(&unlimited(&model, &mut reused, &formula)), key(&complete), "{reads} reads");
            }
        }
        assert!(failures > 10);
        if !ignored.is_empty() {
            wrong.push(format!("{error}: ignored after {} of {failures} reads: {ignored:?}", ignored.len()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn cancelled_inference_of_an_ill_typed_nested_case_gives_no_type() {
    let (model, formula) = ill_typed_below();
    let evaluator = || Evaluator::new(&model.types).unwrap();
    let complete = key(&unlimited(&model, &mut evaluator(), &formula));
    let unused = crate::CoreError::Internal("no read fails".into());
    for steps in 0.. {
        let mut reused = evaluator();
        let run = || evaluated(&model, &mut reused, &formula, usize::MAX, &unused).0;
        match crate::interrupt::cancel_after(steps, run) {
            Ok(value) => {
                assert_eq!(key(&value), complete, "{steps} steps");
                assert!(steps > 100, "only {steps} stopping points");
                break;
            }
            Err(error) => assert_eq!(error, crate::CoreError::Limit(crate::interrupt::CANCELLED.into())),
        }
        if steps % 64 == 0 {
            assert_eq!(key(&unlimited(&model, &mut reused, &formula)), complete, "{steps} steps");
        }
    }
}

/// The type of `inner` fits the limit on its size. Where `n` is none of
/// several numbers it does not, and that is the diagnostic of `outer`.
#[test]
fn a_nested_type_beyond_the_size_limit_is_a_diagnostic() {
    let mut model = Model::new(false, false);
    let [n, flag] = [model.fields[3], model.fields[2]];
    let mut tuple = n;
    for _ in 0..13 {
        tuple = model.save(CellFormula {
            operation: Operation::Product {
                named: false,
                fields: [0, 0].map(|input| cell_operation::Component { name: None, value: Syntax::Input(input) }).to_vec(),
            },
            inputs: vec![CellInput::Cell(tuple)],
        });
    }
    let null = model.number(None);
    let inner = model.case(&[(flag, tuple)], null);
    let mut outer = inner;
    let mut results = Vec::new();
    for excluded in 1..=8 {
        let other = model.compared(Method::Ne, excluded);
        outer = model.case(&[(other, outer)], null);
        results.push(match &model.cells[&outer].1.value {
            Value::Error(error) => Some(error.to_string()),
            _ => None,
        });
    }
    assert!(results[0].is_none());
    let limit = "the result type has more than 65536 nodes".to_owned();
    assert_eq!(results.last().unwrap().as_ref(), Some(&limit), "{results:?}");
}

/// The branch value is the very cell the condition tests. Its type fits the
/// limit on the size and so does the tested set, but their common part does
/// not: that is the diagnostic of the case, at the first level and below.
/// The limit is lowered here: near the real one the common part of two
/// products costs gigabytes before its size is checked.
#[test]
fn a_branch_value_narrowed_beyond_the_size_limit_is_a_diagnostic() {
    const LIMIT: usize = 200;
    let mut model = Model::new(false, false);
    let number = model.types["Number"].clone();
    // A pair whose two roles hold the same type, as `tq.tuple(x, x)` has.
    let pair = |part: &Type| Type::product_from_roles(["1", "2"].map(|name| {
        crate::sets::Component { name: name.into(), dtype: part.clone() }
    }).to_vec());
    let (mut value, mut tested) =
        (number.union(&model.types["String"]).unwrap(), number.union(&model.types["Bool"]).unwrap());
    while value.restrict(&tested).unwrap().tree_size() <= LIMIT {
        (value, tested) = (pair(&value), pair(&tested));
    }
    let (rows, item) = (model.rows, super::super::setup().1);
    let field = super::super::application::field(&mut model.cells, &rows, &item, &value, "wide", true, false);
    let whole = model.cells[&field].1.r#type.tree_size().max(tested.tree_size());
    assert!(whole < LIMIT, "{whole} nodes before the narrowing");
    crate::semantic_plan::values::TYPE_NODES.set(LIMIT);
    let set = model.save(CellFormula {
        operation: Operation::Set(cell_operation::SetRecipe::Structural(tested)),
        inputs: vec![],
    });
    let inside = model.call(Method::Is, vec![Syntax::Input(1)], &[field, set]);
    let null = model.number(None);
    let error = |model: &Model, id: CellId| match &model.cells[&id].1.value {
        Value::Error(error) => Some(error.to_string()),
        _ => None,
    };
    let limit = Some(format!("the result type has more than {LIMIT} nodes"));
    let first = model.case(&[(inside, field)], null);
    assert_eq!(error(&model, first), limit);
    // Under an outer case the inner one does not keep its type either.
    let flag = model.fields[2];
    let inner = model.case(&[(flag, field)], null);
    assert_eq!(error(&model, inner), None);
    let outer = model.case(&[(inside, inner)], null);
    assert_eq!(error(&model, outer), limit);
}

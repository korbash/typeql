//! Inferred types of conditional expressions against the values they take on
//! every fact of a small world.
use super::case::{case, literal, result_type};
use super::dates::temporal_types;
use super::*;
use crate::storage::{GraphCell, ReadCells};
use reference::{Compare, Metric, Set, Value as Fact, World};

#[path = "../../../../tests/reference/mod.rs"]
mod reference;
mod dependencies;
mod exact;
mod joint;
mod failures;
mod shortcuts;
mod work;

struct Model {
    types: crate::temporal::Types,
    cells: Cells,
    /// The same cells with what is derived beside them, as in a saved graph.
    graph: BTreeMap<CellId, std::sync::Arc<GraphCell>>,
    rows: CellId,
    /// p and q are nullable flags, r is a total one and n is a number.
    fields: [CellId; 4],
    /// Infer without shortcuts.
    exhaustive: bool,
    contexts: usize,
    scale: Scale,
}

/// What the integers of a definition stand for in the field `n`. Only their
/// order matters, so one reference world serves every ordered carrier.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scale { Integer, Fraction, Day, Instant }

/// Reads one saved graph: a repeated read returns the same immutable cell.
struct Saved<'a> {
    cells: &'a Cells,
    graph: &'a mut BTreeMap<CellId, std::sync::Arc<GraphCell>>,
}

impl ReadCells for Saved<'_> {
    fn cell(&mut self, id: &CellId) -> Result<std::sync::Arc<GraphCell>> {
        if let Some(cell) = self.graph.get(id) {
            return Ok(cell.clone());
        }
        let (formula, value) = self.cells.get(id)
            .ok_or_else(|| crate::CoreError::Internal("missing test cell".into()))?;
        let cell = GraphCell::new(formula.clone(), value.clone());
        self.graph.insert(*id, cell.clone());
        Ok(cell)
    }
}

impl Scale {
    fn carrier(self) -> &'static str {
        match self {
            Self::Integer | Self::Fraction => "Number",
            Self::Day => "Day",
            Self::Instant => "Time",
        }
    }
}

const NAMES: [&str; 4] = ["p", "q", "r", "n"];
const NUMBERS: std::ops::RangeInclusive<i64> = 0..=6;

impl Model {
    fn new(nullable_number: bool, exhaustive: bool) -> Self {
        Self::scaled(nullable_number, exhaustive, Scale::Integer)
    }

    fn scaled(nullable_number: bool, exhaustive: bool, scale: Scale) -> Self {
        let (types, item) = temporal_types();
        let mut cells = Cells::new();
        let rows = domain(&mut cells, &item);
        let null = &types["Null"];
        let fields = [("Bool", true), ("Bool", true), ("Bool", false), (scale.carrier(), nullable_number)];
        let fields = std::array::from_fn(|i| {
            let (carrier, optional) = fields[i];
            let dtype = if optional { types[carrier].union(null).unwrap() } else { types[carrier].clone() };
            super::application::field(&mut cells, &rows, &item, &dtype, NAMES[i], true, optional)
        });
        Self { types, cells, graph: BTreeMap::new(), rows, fields, exhaustive, contexts: 0, scale }
    }

    /// `n` compared with a literal of its carrier.
    fn compared(&mut self, method: Method, bound: i64) -> CellId {
        let n = self.fields[3];
        let text = match self.scale {
            Scale::Integer => return self.call(method, vec![Syntax::Scalar(bound.into())], &[n]),
            Scale::Fraction => {
                let bound = Datum::Number(bound as f64 / 4.);
                return self.call(method, vec![Syntax::Scalar(bound)], &[n]);
            }
            Scale::Day => format!("2026-06-{:02}", bound + 1),
            Scale::Instant => format!("2026-06-01T{:02}:30:00Z", bound),
        };
        let carrier = self.save(CellFormula {
            operation: Operation::Set(cell_operation::SetRecipe::Structural(self.types[self.scale.carrier()].clone())),
            inputs: vec![],
        });
        let literal = self.save(CellFormula {
            operation: Operation::TypedLiteral { value: Datum::String(text), singleton: false, duration: false },
            inputs: vec![CellInput::Cell(carrier)],
        });
        self.call(method, vec![Syntax::Input(1)], &[n, literal])
    }

    fn save(&mut self, formula: CellFormula) -> CellId {
        let mut evaluator = Evaluator::new(&self.types).unwrap();
        evaluator.branches.exhaustive = self.exhaustive;
        let saved = Saved { cells: &self.cells, graph: &mut self.graph };
        let value = crate::cell_evaluation::evaluate(&mut evaluator, &formula, saved).unwrap();
        self.contexts += evaluator.branches.contexts();
        insert(&mut self.cells, formula, value)
    }

    fn call(&mut self, method: Method, arguments: Vec<Syntax>, inputs: &[CellId]) -> CellId {
        self.save(CellFormula {
            operation: Operation::Call { method, arguments },
            inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
        })
    }

    fn number(&mut self, value: Option<i64>) -> CellId {
        let mut evaluator = Evaluator::new(&self.types).unwrap();
        literal(&mut evaluator, &mut self.cells, json!(value))
    }

    fn case(&mut self, pairs: &[(CellId, CellId)], default: CellId) -> CellId {
        self.save(case(&self.rows, pairs, &default))
    }

    fn result(&self, id: CellId) -> &Type {
        result_type(&self.cells[&id].1)
    }

    /// Whether the type is exactly this set of integers and Null.
    fn is_exactly(&self, id: CellId, values: &[Option<i64>]) -> bool {
        let dtype = self.result(id);
        let null = &self.types["Null"];
        let literals = dtype.without_null(null).unwrap();
        let count = if literals.is_empty().unwrap() { Some(0) } else { literals.finite_literals().map(|v| v.len()) };
        self.contains(id, values)
            && dtype.disjoint(null).unwrap() != values.contains(&None)
            && count == Some(values.iter().flatten().count())
    }

    /// The finite values of a type, and whether it admits Null.
    fn shown(&self, id: CellId) -> String {
        let dtype = self.result(id);
        let null = &self.types["Null"];
        let literals = dtype.without_null(null).unwrap().finite_literals()
            .map(|values| values.into_iter().map(|(_, value)| value).collect::<Vec<_>>());
        format!("{literals:?} null: {}", !dtype.disjoint(null).unwrap())
    }

    fn contains(&self, id: CellId, values: &[Option<i64>]) -> bool {
        values.iter().all(|value| match value {
            None => self.types["Null"].subtype(self.result(id)).unwrap(),
            Some(n) => self.types["Number"].literal(&(*n).into()).unwrap().subtype(self.result(id)).unwrap(),
        })
    }
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// One expression as a cell and as its definition.
fn condition(model: &mut Model, random: &mut Random) -> (CellId, Metric) {
    let boxed = Box::new;
    let flag = random.below(3) as usize;
    let field = (model.fields[flag], Metric::Field(NAMES[flag]));
    match random.below(6) {
        0 | 1 => field,
        2 => (model.call(Method::Not, vec![], &[field.0]), Metric::Not(boxed(field.1))),
        3 => (
            model.call(Method::Is, vec![Syntax::Scalar(Datum::Null)], &[field.0]),
            Metric::Is(boxed(field.1), Set::Values(vec![Fact::Null])),
        ),
        4 => {
            let bound = random.below(7) as i64;
            let (method, compare) = [
                (Method::Gt, Compare::Gt),
                (Method::Gte, Compare::Gte),
                (Method::Lt, Compare::Lt),
                (Method::Lte, Compare::Lte),
                (Method::Eq, Compare::Eq),
                (Method::Ne, Compare::Ne),
            ][random.below(6) as usize];
            (
                model.call(method, vec![Syntax::Scalar(bound.into())], &[model.fields[3]]),
                // The independent oracle uses half-units for the input only.
                // Thus odd points cover the gaps between consecutive Number literals.
                Metric::Compare(compare, boxed(Metric::Field("n")), boxed(Metric::Constant(Fact::Int(2 * bound)))),
            )
        }
        _ => {
            let (left, right) = (condition(model, random), condition(model, random));
            (
                model.call(Method::And, vec![Syntax::Input(1)], &[left.0, right.0]),
                Metric::And(boxed(left.1), boxed(right.1)),
            )
        }
    }
}

fn expression(model: &mut Model, random: &mut Random, depth: usize) -> (CellId, Metric) {
    if depth == 0 || random.below(5) == 0 {
        let value = random.below(5) as i64;
        let value = (value > 0).then_some(value);
        return (model.number(value), Metric::Constant(value.map_or(Fact::Null, Fact::Int)));
    }
    if random.below(4) == 0 {
        let when = condition(model, random);
        // Two literals have no receiver of their own, so one arm is a case.
        let arms = [case_of(model, random, depth), expression(model, random, depth - 1)];
        return (
            model.call(Method::Choose, vec![Syntax::Input(1), Syntax::Input(2)], &[when.0, arms[0].0, arms[1].0]),
            Metric::Choose(Box::new(when.1), Box::new(arms[0].1.clone()), Box::new(arms[1].1.clone())),
        );
    }
    case_of(model, random, depth)
}

fn case_of(model: &mut Model, random: &mut Random, depth: usize) -> (CellId, Metric) {
    let mut cells = Vec::new();
    let mut branches = Vec::new();
    for _ in 0..1 + random.below(2) {
        let (when, value) = (condition(model, random), expression(model, random, depth - 1));
        cells.push((when.0, value.0));
        branches.push((when.1, value.1));
    }
    let default = expression(model, random, depth - 1);
    (model.case(&cells, default.0), Metric::Case(branches, Box::new(default.1)))
}

fn world() -> World {
    let mut world = World::default();
    let flags = [Fact::Null, Fact::Bool(false), Fact::Bool(true)];
    let mut key = 0;
    for p in &flags {
        for q in &flags {
            for r in &flags[1..] {
                for n in std::iter::once(Fact::Null).chain(NUMBERS.map(Fact::Int)) {
                    key += 1;
                    let fields = [("p", p.clone()), ("q", q.clone()), ("r", r.clone()), ("n", n)];
                    world.insert(reference::fact("Row", key), &fields);
                }
            }
        }
    }
    world
}

/// No value of any fact lies outside its inferred type, and leaving out the
/// assumptions a value does not depend on never changes the answer.
#[test]
fn inferred_types_contain_every_value_and_do_not_depend_on_the_context_kept() {
    let world = exact::dense_world();
    let (mut exact, mut saved, mut contexts) = (0, 0, [0, 0]);
    const CASES: u64 = 400;
    for seed in 1..=CASES {
        let mut results = Vec::new();
        for whole in [false, true] {
            let mut model = Model::new(true, whole);
            let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let (cell, metric) = case_of(&mut model, &mut random, 3);
            contexts[usize::from(whole)] += model.contexts;
            let mut values = world.carriers["Row"].iter().map(|row| match world.at(&metric, row) {
                Fact::Null => None,
                Fact::Int(n) => Some(n),
                other => panic!("not a number: {other:?}"),
            }).collect::<Vec<_>>();
            values.sort_unstable();
            values.dedup();
            assert!(model.contains(cell, &values), "seed {seed}: {metric:?}\n{values:?}\n{:?}", model.result(cell));
            if !whole {
                if model.is_exactly(cell, &values) {
                    exact += 1;
                } else {
                    eprintln!("seed {seed}: {metric:?}\n  values {values:?}  inferred {}", model.shown(cell));
                }
            }
            results.push((cell, model.result(cell).identity()));
        }
        assert_eq!(results[0], results[1], "seed {seed}");
        saved += 1;
    }
    eprintln!("{saved} expressions, {exact} exact types, contexts {} projected, {} whole", contexts[0], contexts[1]);
    assert!(contexts[0] <= contexts[1]);
    assert_eq!(exact, CASES, "all distinct input regions are represented");
}

/// The worst case keeps every condition: the innermost value reads them all.
/// The depth bound still stops the growth.
#[test]
fn a_condition_tested_again_below_is_kept() {
    let mut model = Model::new(false, false);
    let p = model.fields[2];
    let q = model.fields[0];
    let [one, two, null] = [Some(1), Some(2), None].map(|value| model.number(value));
    let inner = model.case(&[(p, one)], null);
    let between = model.case(&[(q, inner)], two);
    let outer = model.case(&[(p, between)], two);
    assert!(model.is_exactly(outer, &[Some(1), Some(2)]), "{:?}", model.result(outer));
}

/// (0,10) is split at 5. Closed on either side, the two branches cover it.
/// Open on both, the point 5 is left and the default stays reachable.
#[test]
fn two_ranges_cover_an_interval_only_with_their_common_point() {
    for (left, right, covered) in [
        (Method::Lte, Method::Gt, true),
        (Method::Lt, Method::Gte, true),
        (Method::Lt, Method::Gt, false),
    ] {
        let mut model = Model::new(true, false);
        let n = model.fields[3];
        let mut test = |method, bound: i64| model.call(method, vec![Syntax::Scalar(bound.into())], &[n]);
        let (above, below) = (test(Method::Gt, 0), test(Method::Lt, 10));
        let (first, second) = (test(left, 5), test(right, 5));
        let inside = model.call(Method::And, vec![Syntax::Input(1)], &[above, below]);
        let [one, two, three, null] = [Some(1), Some(2), Some(3), None].map(|value| model.number(value));
        let parts = model.case(&[(first, one), (second, two)], null);
        let result = model.case(&[(inside, parts)], three);
        let mut expected = vec![Some(1), Some(2), Some(3)];
        if !covered {
            expected.push(None);
        }
        assert!(model.is_exactly(result, &expected), "{left:?} {right:?}: {:?}", model.result(result));
    }
}

/// Work stopped at any point gives the complete type or the one limit
/// diagnostic, and the same amount of work always gives the same outcome.
#[test]
fn stopped_inference_is_reproducible_and_never_yields_a_partial_type() {
    let mut model = Model::new(true, false);
    let [p, q, r, _] = model.fields;
    let [one, two, three, null] = [Some(1), Some(2), Some(3), None].map(|value| model.number(value));
    let inner = model.case(&[(p, one), (q, two)], null);
    let between = model.case(&[(q, inner)], three);
    let formula = case(&model.rows, &[(r, between), (p, inner)], &two);
    let run = |steps| {
        crate::interrupt::cancel_after(steps, || {
            super::case_sharing::counted(&mut Evaluator::new(&model.types).unwrap(), &formula, &model.cells).0
        })
        .map(|value| result_type(&value).identity())
        .map_err(|error| (error.code(), error.to_string()))
    };
    let complete = run(usize::MAX).unwrap();
    let mut stopped = 0;
    for steps in 0.. {
        let outcome = run(steps);
        assert_eq!(outcome, run(steps), "{steps} steps");
        match outcome {
            Ok(found) => {
                assert_eq!(found, complete);
                break;
            }
            Err(error) => assert_eq!(error, ("resource-limit", "TypeQL request cancelled".to_owned())),
        }
        stopped += 1;
    }
    assert!(stopped > 10, "only {stopped} stopping points");
}

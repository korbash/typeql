//! On a finite fragment the inferred type is exactly the set of values.
use super::*;

/// Literals are even, so each odd number stands for a whole open interval
/// between neighbours and the facts exhaust every distinguishable case.
fn dense_world() -> World {
    let mut world = World::default();
    let flags = [Fact::Null, Fact::Bool(false), Fact::Bool(true)];
    let mut key = 0;
    for p in &flags {
        for q in &flags {
            for r in &flags[1..] {
                for n in std::iter::once(Fact::Null).chain((-1..=13).map(Fact::Int)) {
                    key += 1;
                    let fields = [("p", p.clone()), ("q", q.clone()), ("r", r.clone()), ("n", n)];
                    world.insert(reference::fact("Row", key), &fields);
                }
            }
        }
    }
    world
}

/// One test of one subject: the rules of §3.2 decide each of them fully.
/// Outside the fragment are a rejected conjunction, which says nothing by
/// rule 4, a rejected ordering of a nullable number, which gives no
/// complementary range by rule 3, and a rejected `not_` of a nullable flag:
/// rule 4 reads `not_` only from a true or a false outcome.
fn test(model: &mut Model, random: &mut Random) -> (CellId, Metric) {
    let nullable = !model.result(model.fields[3]).disjoint(&model.types["Null"]).unwrap();
    let flag = random.below(3) as usize;
    let field = (model.fields[flag], Metric::Field(NAMES[flag]));
    let amount = model.fields[3];
    let null = || Set::Values(vec![Fact::Null]);
    let n = || Box::new(Metric::Field("n"));
    match random.below(8) {
        0 | 1 => field,
        2 => (model.call(Method::Not, vec![], &[model.fields[2]]), Metric::Not(Box::new(Metric::Field(NAMES[2])))),
        3 => (
            model.call(Method::Is, vec![Syntax::Scalar(Datum::Null)], &[field.0]),
            Metric::Is(Box::new(field.1), null()),
        ),
        4 => (
            model.call(Method::Is, vec![Syntax::Scalar(Datum::Null)], &[amount]),
            Metric::Is(n(), null()),
        ),
        _ => {
            let bound = 2 * random.below(7) as i64;
            let (method, compare) = [
                (Method::Eq, Compare::Eq), (Method::Ne, Compare::Ne),
                (Method::Gt, Compare::Gt), (Method::Gte, Compare::Gte),
                (Method::Lt, Compare::Lt), (Method::Lte, Compare::Lte),
            ][random.below(if nullable { 2 } else { 6 }) as usize];
            (
                model.compared(method, bound),
                Metric::Compare(compare, n(), Box::new(Metric::Constant(Fact::Int(bound)))),
            )
        }
    }
}

fn value(model: &mut Model, random: &mut Random, depth: usize) -> (CellId, Metric) {
    if depth == 0 || random.below(4) == 0 {
        let value = random.below(5) as i64;
        let value = (value > 0).then_some(value);
        return (model.number(value), Metric::Constant(value.map_or(Fact::Null, Fact::Int)));
    }
    if random.below(4) == 0 {
        let when = test(model, random);
        let (yes, no) = (choice(model, random, depth - 1), choice(model, random, depth - 1));
        return (
            model.call(Method::Choose, vec![Syntax::Input(1), Syntax::Input(2)], &[when.0, yes.0, no.0]),
            Metric::Choose(Box::new(when.1), Box::new(yes.1), Box::new(no.1)),
        );
    }
    choice(model, random, depth - 1)
}

fn choice(model: &mut Model, random: &mut Random, depth: usize) -> (CellId, Metric) {
    let mut cells = Vec::new();
    let mut branches = Vec::new();
    for _ in 0..1 + random.below(3) {
        let (when, value) = (test(model, random), value(model, random, depth));
        cells.push((when.0, value.0));
        branches.push((when.1, value.1));
    }
    let default = value(model, random, depth);
    (model.case(&cells, default.0), Metric::Case(branches, Box::new(default.1)))
}

fn values(world: &World, metric: &Metric) -> Vec<Option<i64>> {
    let mut values = world.carriers["Row"].iter().map(|row| match world.at(metric, row) {
        Fact::Null => None,
        Fact::Int(n) => Some(n),
        other => panic!("not a number: {other:?}"),
    }).collect::<Vec<_>>();
    values.sort_unstable();
    values.dedup();
    values
}

#[test]
fn inferred_types_are_exact_on_single_subject_tests() {
    exact_on(Scale::Integer, 600);
}

/// Fractions, days and instants are ordered carriers like integers.
#[test]
fn inferred_types_are_exact_on_every_ordered_carrier() {
    for scale in [Scale::Fraction, Scale::Day, Scale::Instant] {
        exact_on(scale, 200);
    }
}

fn exact_on(scale: Scale, seeds: u64) {
    let every = dense_world();
    let mut required = every.clone();
    required.carriers.get_mut("Row").unwrap().retain(|row| every.fields[&("n", row.clone())] != Fact::Null);
    let mut inexact = Vec::new();
    for seed in 1..=seeds {
        let nullable = seed % 2 == 0;
        let world = if nullable { &every } else { &required };
        let mut model = Model::scaled(nullable, false, scale);
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let (cell, metric) = choice(&mut model, &mut random, 2);
        let values = values(world, &metric);
        assert!(model.contains(cell, &values), "seed {seed}: {metric:?}\n{values:?}\n{:?}", model.result(cell));
        if !model.is_exactly(cell, &values) {
            inexact.push((format!("{metric:?}"), values, format!("nullable {nullable} {}", model.shown(cell))));
        }
    }
    inexact.sort_by_key(|(metric, ..)| metric.len());
    for (metric, values, found) in inexact.iter().take(12) {
        eprintln!("{metric}\n  values {values:?}\n  type {found}");
    }
    assert!(inexact.is_empty(), "{scale:?}: {} of {seeds} types are wider than their values", inexact.len());
}

/// (0,10) split at 5, in every order of the branches, for a required and a
/// nullable number, written as `case`, nested `case` and `choose`.
#[test]
fn a_split_interval_is_covered_in_every_form_and_order() {
    let world = {
        let mut world = World::default();
        for (key, n) in std::iter::once(Fact::Null).chain((-1..=11).map(Fact::Int)).enumerate() {
            world.insert(reference::fact("Row", key as i64), &[("n", n), ("r", Fact::Bool(key % 2 == 0))]);
        }
        world
    };
    let mut wide = Vec::new();
    for nullable in [false, true] {
        let mut required = world.clone();
        if !nullable {
            required.carriers.get_mut("Row").unwrap().retain(|row| world.fields[&("n", row.clone())] != Fact::Null);
        }
        for (left, right) in [(Compare::Lte, Compare::Gt), (Compare::Lt, Compare::Gte), (Compare::Lt, Compare::Gt)] {
            for swapped in [false, true] {
                for form in 0..5 {
                    let mut model = Model::new(nullable, false);
                    let n = model.fields[3];
                    let compare = |model: &mut Model, compare, bound: i64| {
                        let method = match compare {
                            Compare::Lt => Method::Lt, Compare::Lte => Method::Lte,
                            Compare::Gt => Method::Gt, _ => Method::Gte,
                        };
                        let id = model.call(method, vec![Syntax::Scalar(bound.into())], &[n]);
                        let constant = Metric::Constant(Fact::Int(bound));
                        (id, Metric::Compare(compare, Box::new(Metric::Field("n")), Box::new(constant)))
                    };
                    let (above, below) = (compare(&mut model, Compare::Gt, 0), compare(&mut model, Compare::Lt, 10));
                    let mut parts = vec![compare(&mut model, left, 5), compare(&mut model, right, 5)];
                    if swapped {
                        parts.reverse();
                    }
                    let constant = |model: &mut Model, value: Option<i64>| {
                        (model.number(value), Metric::Constant(value.map_or(Fact::Null, Fact::Int)))
                    };
                    let case = |model: &mut Model, branches: &[(&(CellId, Metric), &(CellId, Metric))], default: &(CellId, Metric)| {
                        let cells = branches.iter().map(|(when, value)| (when.0, value.0)).collect::<Vec<_>>();
                        let metrics = branches.iter().map(|(when, value)| (when.1.clone(), value.1.clone())).collect();
                        (model.case(&cells, default.0), Metric::Case(metrics, Box::new(default.1.clone())))
                    };
                    let [one, two, three, null] = [Some(1), Some(2), Some(3), None].map(|v| constant(&mut model, v));
                    let split = case(&mut model, &[(&parts[0], &one), (&parts[1], &two)], &null);
                    let result = match form {
                        // One conjunction outside.
                        0 => {
                            let both = (
                                model.call(Method::And, vec![Syntax::Input(1)], &[above.0, below.0]),
                                Metric::And(Box::new(above.1.clone()), Box::new(below.1.clone())),
                            );
                            case(&mut model, &[(&both, &split)], &three)
                        }
                        // Two nested bounds.
                        1 => {
                            let inner = case(&mut model, &[(&below, &split)], &three);
                            case(&mut model, &[(&above, &inner)], &three)
                        }
                        // All tests in one flat case, the ends rejected first.
                        2 => {
                            let low = compare(&mut model, Compare::Lte, 0);
                            let high = compare(&mut model, Compare::Gte, 10);
                            let absent = (
                                model.call(Method::Is, vec![Syntax::Scalar(Datum::Null)], &[n]),
                                Metric::Is(Box::new(Metric::Field("n")), Set::Values(vec![Fact::Null])),
                            );
                            case(&mut model, &[
                                (&absent, &three), (&low, &three), (&high, &three),
                                (&parts[0], &one), (&parts[1], &two),
                            ], &null)
                        }
                        // The second arm of choose knows FALSE.
                        3 => {
                            let rest = case(&mut model, &[(&parts[1], &two)], &null);
                            let first = case(&mut model, &[(&parts[0], &one)], &null);
                            let choose = (
                                model.call(
                                    Method::Choose, vec![Syntax::Input(1), Syntax::Input(2)],
                                    &[parts[0].0, first.0, rest.0],
                                ),
                                Metric::Choose(
                                    Box::new(parts[0].1.clone()), Box::new(first.1), Box::new(rest.1),
                                ),
                            );
                            let inner = case(&mut model, &[(&below, &choose)], &three);
                            case(&mut model, &[(&above, &inner)], &three)
                        }
                        // An unrelated flag between the bounds and the split.
                        _ => {
                            let flag = (model.fields[2], Metric::Field("r"));
                            let between = case(&mut model, &[(&flag, &split)], &split);
                            let inner = case(&mut model, &[(&below, &between)], &three);
                            case(&mut model, &[(&above, &inner)], &three)
                        }
                    };
                    let values = values(&required, &result.1);
                    assert!(model.contains(result.0, &values));
                    if !model.is_exactly(result.0, &values) {
                        wide.push(format!(
                            "nullable {nullable} {left:?} {right:?} swapped {swapped} form {form}: {values:?} {}",
                            model.shown(result.0),
                        ));
                    }
                }
            }
        }
    }
    assert!(wide.is_empty(), "{}", wide.join("\n"));
}

/// Eight nested cases are typed under all the outer conditions (§3.2). The
/// ninth keeps its stored, wider type.
#[test]
fn eight_nested_cases_are_narrowed_and_the_ninth_keeps_its_stored_type() {
    for depth in [7_usize, 8, 9] {
        let mut model = Model::new(false, false);
        let flags = (0..=depth).map(|level| {
            let (item, dtype) = (super::super::setup().1, model.types["Bool"].clone());
            super::super::application::field(
                &mut model.cells, &model.rows, &item, &dtype, &format!("p{level}"), true, false,
            )
        }).collect::<Vec<_>>();
        let [one, two, three] = [1, 2, 3].map(|value| model.number(Some(value)));
        // The innermost case repeats the outermost condition.
        let mut current = model.case(&[(flags[0], one)], two);
        for flag in flags[1..depth].iter().rev() {
            current = model.case(&[(*flag, current)], three);
        }
        let outer = model.case(&[(flags[0], current)], three);
        let narrowed = model.is_exactly(outer, &[Some(1), Some(3)]);
        let stored = model.is_exactly(outer, &[Some(1), Some(2), Some(3)]);
        assert_eq!((narrowed, stored), (depth <= 8, depth > 8), "{depth}: {:?}", model.result(outer));
    }
}

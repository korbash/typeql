//! How much inference really happens, counted by the engine itself.
use super::super::super::work::{measured, Work};
use super::*;
use super::super::super::case::NESTED_CASES;

/// A chain `E0 = amount, Ei = case(pi, E(i-1), step(E(i-1)))`.
struct Chain {
    model: Model,
    /// `E0` to `En`.
    levels: Vec<CellId>,
    built: Work,
}

fn base_field(model: &mut Model, name: &str, dtype: &str) -> CellId {
    let declared = model.save(CellFormula {
        operation: Operation::Set(cell_operation::SetRecipe::Structural(model.types[dtype].clone())),
        inputs: vec![],
    });
    model.save(CellFormula {
        operation: Operation::SourceField {
            key: crate::semantic_plan::identity::MetricDeclKey {
                namespace: "demo".into(),
                name: name.into(),
                domain: model.rows,
            },
            fixture_identity: true,
            unique: false,
        },
        inputs: vec![CellInput::Cell(model.rows), CellInput::Cell(declared)],
    })
}

impl Chain {
    fn new(
        depth: usize,
        mut condition: impl FnMut(&mut Model, usize) -> CellId,
        mut step: impl FnMut(&mut Model, CellId, CellId) -> CellId,
    ) -> Self {
        let mut model = Model::new(false, false);
        let one = model.number(Some(1));
        let (levels, built) = measured(|| {
            let mut levels = vec![base_field(&mut model, "amount", "Number")];
            for level in 0..depth {
                let current = levels[level];
                let when = condition(&mut model, level);
                let next = step(&mut model, current, one);
                levels.push(model.case(&[(when, current)], next));
            }
            levels
        });
        Self { model, levels, built }
    }

    /// Solved pairs of a level and a context.
    fn solved(&self, work: &Work) -> usize {
        work.solved.iter().filter(|(cell, _)| self.levels.contains(cell)).count()
    }

    /// The top cell computed again from its saved inputs.
    fn query(&mut self, saved: bool) -> Work {
        let formula = self.model.cells[self.levels.last().unwrap()].0.clone();
        if !saved {
            self.model.graph.clear();
        }
        measured(|| self.model.save(formula)).1
    }

    fn report(&mut self, name: &str) -> [Work; 2] {
        let depth = self.levels.len() - 1;
        let queries = [self.query(true), self.query(false)];
        for (what, work) in [("build", &self.built), ("query", &queries[0]), ("reopened query", &queries[1])] {
            eprintln!(
                "{name} {depth} {what}: calls {} computed {} hits {} rules {} unique {} of levels {} support edges {} condition ops {} context {}",
                work.calls, work.computed, work.hits, work.rules, work.solved.len(), self.solved(work),
                work.support_edges, work.condition_operations, work.largest_context,
            );
        }
        queries
    }
}

fn increment(model: &mut Model, value: CellId, one: CellId) -> CellId {
    model.save(add(&value, &one))
}

/// Every level tests another flag, so nothing assumed at one level reaches
/// the expression below it: each of the n + 1 expressions is solved once.
#[test]
fn a_chain_of_independent_conditions_types_each_expression_once() {
    for depth in [8, 64, 80, 256] {
        let mut chain = Chain::new(
            depth,
            |model, level| base_field(model, &format!("p{level}"), "Bool"),
            increment,
        );
        let queries = chain.report("independent");
        assert_eq!(chain.solved(&chain.built), depth + 1);
        assert_eq!(chain.solved(&queries[0]), 1);
        assert_eq!(chain.model.result(*chain.levels.last().unwrap()), &chain.model.types["Number"]);
        // What an expression reads is found once for each saved cell.
        assert!(chain.built.support_edges <= 16 * depth, "{} edges", chain.built.support_edges);
        assert!(queries[0].support_edges == 0, "{} edges", queries[0].support_edges);
    }
}

/// The same flag at every level: the lower levels are typed again under it.
#[test]
fn a_chain_of_one_repeated_condition_grows_with_its_depth() {
    for depth in [8, 64, 80, 256] {
        let mut chain = Chain::new(depth, |model, _| model.fields[2], increment);
        chain.report("repeated");
    }
}

/// Three flags in turn: a level meets each of them again below it.
#[test]
fn a_chain_of_three_conditions_in_turn_stays_bounded() {
    for depth in [8, 64, 80, 256] {
        let mut chain = Chain::new(depth, |model, level| model.fields[level % 3], increment);
        chain.report("in turn");
    }
}

/// Nested ranges of one number: every level depends on all the levels above.
#[test]
fn a_chain_of_dependent_ranges_stays_bounded() {
    for depth in [8, 64, 80, 256] {
        let mut chain = Chain::new(
            depth,
            |model, level| {
                let number = model.fields[3];
                model.call(Method::Gt, vec![Syntax::Scalar((level as i64).into())], &[number])
            },
            increment,
        );
        chain.report("ranges");
    }
}

/// The longest chain the formula depth admits ends in its diagnostic, and
/// the levels below keep their types.
#[test]
fn a_chain_beyond_the_formula_depth_is_a_diagnostic() {
    let mut chain = Chain::new(
        512,
        |model, level| base_field(model, &format!("p{level}"), "Bool"),
        increment,
    );
    chain.report("independent");
    let types = chain.levels.iter().map(|id| &chain.model.cells[id].1.r#type).collect::<Vec<_>>();
    let first = types.iter().position(|dtype| matches!(dtype, StaticType::Error)).unwrap();
    eprintln!("first diagnostic at level {first}");
    assert!(first > 256 && types[first..].iter().all(|dtype| matches!(dtype, StaticType::Error)));
}

/// Cases nested to the limit with several branches each. Every condition
/// tests a field of its own and the bottom reads all the fields.
fn wide(name: &str, branches: usize, depth: usize, condition: impl Fn(&mut Model, CellId) -> CellId) -> Vec<Work> {
    let mut model = Model::new(name == "presence", false);
    let (item, dtype) = (super::super::setup().1, model.result(model.fields[3]).clone());
    let nullable = !dtype.disjoint(&model.types["Null"]).unwrap();
    let fields = (0..depth * branches).map(|i| super::super::application::field(
        &mut model.cells, &model.rows, &item, &dtype, &format!("a{i}"), true, nullable,
    )).collect::<Vec<_>>();
    let mut terms = fields.clone();
    while terms.len() > 1 {
        terms = terms.chunks(2).map(|pair| match pair {
            [left, right] => model.save(add(left, right)),
            _ => pair[0],
        }).collect();
    }
    let mut current = terms[0];
    (0..depth).map(|level| {
        let pairs = fields[level * branches..][..branches].iter()
            .map(|field| (condition(&mut model, *field), current)).collect::<Vec<_>>();
        let started = std::time::Instant::now();
        let (next, work) = measured(|| model.case(&pairs, current));
        current = next;
        eprintln!(
            "wide {name} {branches} level {}: calls {} unique {} condition ops {} context {} in {:?}",
            level + 1, work.calls, work.solved.len(), work.condition_operations, work.largest_context,
            started.elapsed(),
        );
        work
    }).collect()
}

/// An order of a required number changes no type the bottom reads and
/// decides no test below, so a level costs the same at any depth.
#[test]
fn wide_cases_that_decide_nothing_below_cost_the_same_at_every_level() {
    for branches in [1, 4, 8] {
        let work = wide("order", branches, NESTED_CASES + 2, |model, field| {
            model.call(Method::Gt, vec![Syntax::Scalar(5.into())], &[field])
        });
        assert!(work.last().unwrap().calls <= 4 * work[1].calls.max(work[0].calls));
    }
}

/// Presence of a nullable field narrows the sum below. Every path of
/// outcomes gives it another context, so the paths multiply up to the bound
/// on nesting: at most one more context for each branch and level.
#[test]
fn wide_cases_that_narrow_the_bottom_multiply_by_their_branches() {
    for (branches, depth) in [(1, NESTED_CASES + 2), (4, 3), (8, 2)] {
        let work = wide("presence", branches, depth, |model, field| {
            model.call(Method::IsNot, vec![], &[field])
        });
        for pair in work.windows(2) {
            assert!(pair[1].calls <= (branches + 2) * pair[0].calls);
        }
    }
}

/// A nominal base with its set.
fn reference_base(model: &mut Model, name: &str) -> (CellId, Type) {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let declaration = NominalDeclKey { namespace: "demo".into(), name: name.into() };
    let dtype = Type::Base(BaseIdentity::Declared(declaration.clone()));
    let value = Completed::new(
        Value::Set { plan: SetPlan::Static(dtype.clone()), source: Some(Source::Nominal { domain: dtype.clone() }) },
        StaticType::Set(dtype.clone()),
    ).unwrap();
    let formula = CellFormula { operation: Operation::Dimension { declaration }, inputs: vec![] };
    (insert(&mut model.cells, formula, value), dtype)
}

/// References of the current row to two bases, and a number of each target.
struct References {
    bases: [CellId; 2],
    fields: [CellId; 2],
    numbers: [CellId; 2],
}

fn references(model: &mut Model) -> References {
    let (rows, item) = (model.rows, super::super::setup().1);
    let (null, number) = (model.types["Null"].clone(), model.types["Number"].clone());
    let targets = [("Person", "person", "tier"), ("Thing", "thing", "size")].map(|(base, reference, metric)| {
        let (set, dtype) = reference_base(model, base);
        let optional = dtype.union(&null).unwrap();
        let mut field = |set, domain, result, name, optional| super::super::application::field(
            &mut model.cells, set, domain, result, name, true, optional,
        );
        let reference = field(&rows, &item, &optional, reference, true);
        (set, reference, field(&set, &dtype, &number, metric, false))
    });
    References { bases: targets.map(|t| t.0), fields: targets.map(|t| t.1), numbers: targets.map(|t| t.2) }
}

/// Calls to narrow a cell while each level is built. Every level reads the
/// level below in three arms chosen by the base of a reference, and one
/// number chooses the bases of all `count` references in turn.
fn reference_chain(count: usize, depth: usize, literal_default: bool) -> Vec<usize> {
    let mut model = Model::new(false, false);
    let References { bases, fields, numbers } = references(&mut model);
    let chosen = (1..=count).map(|k| {
        let low = model.compared(Method::Lte, k as i64);
        model.case(&[(low, fields[0])], fields[1])
    }).collect::<Vec<_>>();
    let one = model.number(Some(1));
    let mut current = base_field(&mut model, "amount", "Number");
    let mut calls = Vec::new();
    for level in 0..depth {
        let value = chosen[level % count];
        let next = model.save(add(&current, &one));
        let pairs = [0, 1].map(|i| {
            let member = model.call(Method::Is, vec![Syntax::Input(1)], &[value, bases[i]]);
            let read = model.save(CellFormula::application(value, numbers[i]));
            (member, model.call(Method::Coalesce, vec![Syntax::Input(1)], &[read, [current, next][i]]))
        });
        let last = if literal_default { one } else { next };
        let (result, work) = measured(|| model.case(&pairs, last));
        current = result;
        calls.push(work.calls);
    }
    println!("{count} references, literal default {literal_default}: calls {calls:?}");
    // No level opens more nested cases than the bound.
    assert_eq!(calls[NESTED_CASES], calls[depth - 1], "{calls:?}");
    calls
}

/// A fact about a reference concerns only the levels that read it. With as
/// many references as nested cases may be opened, the last one opened tests
/// the first reference again, and the levels between them read others.
#[test]
fn facts_about_one_reference_do_not_multiply_the_contexts_of_cases_on_others() {
    let calls = reference_chain(NESTED_CASES, 2 * NESTED_CASES, true);
    let step = calls[2] - calls[1];
    assert!((2..NESTED_CASES).all(|level| calls[level] - calls[level - 1] == step), "{calls:?}");
    assert!(calls[NESTED_CASES] <= 3 * calls[NESTED_CASES - 1], "{calls:?}");
}

/// Every arm is a number, so no decision about a reference changes the type
/// of a level and the levels below are not opened, tested again or not.
#[test]
fn a_case_with_arms_of_one_type_is_not_typed_again() {
    for count in [2, 4, NESTED_CASES] {
        let calls = reference_chain(count, 2 * NESTED_CASES, false);
        assert!(calls.iter().all(|now| *now <= 2 * calls[1]), "{calls:?}");
    }
}

/// `n > 4` decides the tests `n > 3`, `n > 2` and `n > 1` of the cases read
/// there, so the reference is a person on every row. A metric of the other
/// base does not apply to it (§3.2), as to a reference of this type.
#[test]
fn nested_thresholds_select_one_base_and_exclude_metrics_of_the_other() {
    let mut model = Model::new(false, false);
    let References { fields: [person, thing], numbers: [tier, size], .. } = references(&mut model);
    let mut value = person;
    for (bound, other) in [(1, thing), (2, person), (3, thing), (4, person)] {
        let above = model.compared(Method::Gt, bound);
        value = model.case(&[(above, value)], other);
    }
    assert_eq!(model.result(value), model.result(person));
    let read = model.save(CellFormula::application(value, tier));
    assert!(model.types["Number"].subtype(model.result(read)).unwrap());
    let mut evaluator = Evaluator::new(&model.types).unwrap();
    let saved = Saved { cells: &model.cells, graph: &mut model.graph };
    let rejected = crate::cell_evaluation::evaluate(&mut evaluator, &CellFormula::application(value, size), saved);
    let Value::Error(error) = rejected.unwrap().value else { panic!("a metric of the other base applies") };
    assert!(error.message.contains("not applicable to receiver domain"), "{}", error.message);
}

/// Where `high` is not a person, a reading of the persons' metric in a
/// nested case has no receiver left. That follows from the outer case, so
/// the nested one keeps its type (§3.2). The outer case may not read it.
#[test]
fn an_outer_case_adds_no_error_to_a_nested_one() {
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
    let outer = model.case(&[(high_person, one)], nested);
    assert!(model.types["Number"].subtype(model.result(outer)).unwrap());

    let direct = case(&model.rows, &[(high_person, one)], &read);
    let mut evaluator = Evaluator::new(&model.types).unwrap();
    let saved = Saved { cells: &model.cells, graph: &mut model.graph };
    let rejected = crate::cell_evaluation::evaluate(&mut evaluator, &direct, saved).unwrap().value;
    assert!(matches!(&rejected, Value::Error(error) if error.message.contains("not applicable")));
}

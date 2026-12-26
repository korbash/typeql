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

    /// Every level up to `depth` has the type of its values.
    fn assert_numbers(&self, depth: usize) {
        for level in &self.levels[..=depth] {
            assert_eq!(result_type(&self.model.cells[level].1), &self.model.types["Number"]);
        }
    }

    fn report(&mut self, name: &str) -> [Work; 2] {
        let depth = self.levels.len() - 1;
        let queries = [self.query(true), self.query(false)];
        for (what, work) in [("build", &self.built), ("query", &queries[0]), ("reopened query", &queries[1])] {
            eprintln!(
                "{name} {depth} {what}: calls {} computed {} hits {} rules {} unique {} keys {} of levels {} support edges {} condition ops {} context {}",
                work.calls, work.computed, work.hits, work.rules, work.solved.len(), work.keys.len(), self.solved(work),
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
        chain.assert_numbers(depth);
        // What an expression reads is found once for each saved cell.
        assert!(chain.built.support_edges <= 16 * depth, "{} edges", chain.built.support_edges);
        assert!(queries[0].support_edges == 0, "{} edges", queries[0].support_edges);
    }
}

/// Chains whose levels depend on each other: `contexts` bounds the contexts
/// a level is solved in, its own type included. A test decides the levels
/// below that repeat it, so nothing passes through them further down.
fn dependent_chain(name: &str, per_level: &[usize], condition: impl Fn(&mut Model, usize) -> CellId) {
    let mut before: Option<(usize, usize, usize)> = None;
    let period = per_level.len();
    let contexts = |level: usize| per_level[level % period];
    for depth in [8, 64, 80, 256] {
        // Compare whole periods so a nullable flag is always replaced
        // by a nullable flag and a required one by another required one.
        let depth = depth + (8 + period - depth % period) % period;
        let mut chain = Chain::new(depth, &condition, increment);
        let [saved, reopened] = chain.report(name);
        chain.assert_numbers(depth);
        let (pairs, keys) = (chain.solved(&chain.built), chain.built.keys.len());
        let allowed: usize = (0..depth).map(contexts).sum();
        assert!(pairs <= allowed, "{pairs} pairs of a level and a context");
        // A longer chain adds the same work for every complete period.
        if let Some((shorter, old_pairs, old_keys)) = before {
            let periods = (depth - shorter) / period;
            let added: usize = (shorter..depth).map(contexts).sum();
            assert_eq!((pairs - old_pairs) % periods, 0, "{name} {depth}: {pairs} after {old_pairs}");
            assert_eq!((keys - old_keys) % periods, 0, "{name} {depth}: {keys} after {old_keys}");
            assert!(keys - old_keys <= 2 * added, "{name} {depth}: {keys} after {old_keys}");
        }
        before = Some((depth, pairs, keys));
        // The top alone does not go down the chain, reopened or not.
        for work in [saved, reopened] {
            assert!(work.keys.len() <= 2 * contexts(depth - 1), "{name} {depth}: {} keys", work.keys.len());
        }
    }
}

/// The same flag at every level: the lower levels are typed again under it.
#[test]
fn a_chain_of_one_repeated_condition_grows_with_its_depth() {
    dependent_chain("repeated", &[3], |model, _| model.fields[2]);
}

/// Three flags in turn: a level meets each of them again below it.
#[test]
fn a_chain_of_three_conditions_in_turn_grows_with_its_depth() {
    // p and q have four contexts: the original, true, false and null.
    // The previous continuation conflated false and null. Required r
    // still has just the original and its two Boolean outcomes.
    dependent_chain("in turn", &[4, 4, 3], |model, level| model.fields[level % 3]);
}

/// Nested ranges of one number: every level depends on all the levels above.
#[test]
fn a_chain_of_dependent_ranges_grows_with_its_depth() {
    dependent_chain("ranges", &[3], |model, level| model.compared(Method::Gt, level as i64));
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
    // A case and the sum below it are two levels of a formula.
    let first = crate::semantic_plan::depth::MAX_FORMULA_DEPTH / 2;
    chain.assert_numbers(first - 1);
    for level in &chain.levels[first..] {
        let Value::Error(error) = &chain.model.cells[level].1.value else { panic!("deeper than the limit") };
        assert_eq!(error, &crate::semantic_plan::depth::depth_error());
        assert_eq!(error.to_string(), "formula nesting depth exceeds 1024");
    }
}

/// Cases nested to the limit with several branches each. Every condition
/// tests a field of its own and the bottom reads all the fields. All values
/// of a case are the case below it.
struct Wide {
    model: Model,
    fields: Vec<CellId>,
    /// Each level with the work of its evaluation.
    levels: Vec<(CellId, Work)>,
}

impl Wide {
    fn new(name: &str, branches: usize, depth: usize, exhaustive: bool, condition: impl Fn(&mut Model, CellId) -> CellId) -> Self {
        let mut model = Model::new(name == "presence", exhaustive);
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
        let levels = (0..depth).map(|level| {
            let pairs = fields[level * branches..][..branches].iter()
                .map(|field| (condition(&mut model, *field), current)).collect::<Vec<_>>();
            let started = std::time::Instant::now();
            let (next, work) = measured(|| model.case(&pairs, current));
            current = next;
            // No level fails, and each has the type of the sum below it.
            assert_eq!(result_type(&model.cells[&next].1), &dtype, "level {}", level + 1);
            eprintln!(
                "wide {name} {branches}{} level {}: calls {} unique {} keys {} condition ops {} context {} edges {} in {:?}",
                if exhaustive { " exhaustive" } else { "" }, level + 1, work.calls, work.solved.len(), work.keys.len(),
                work.condition_operations, work.largest_context, work.support_edges, started.elapsed(),
            );
            (next, work)
        }).collect();
        Self { model, fields, levels }
    }

    fn calls(&self) -> Vec<usize> {
        self.levels.iter().map(|(_, work)| work.calls).collect()
    }

    fn values(&self) -> Vec<(CellId, Vec<u8>)> {
        self.levels.iter().map(|(id, _)| (*id, crate::canonical::key(&self.model.cells[id].1).unwrap())).collect()
    }
}

fn above_five(model: &mut Model, field: CellId) -> CellId {
    model.call(Method::Gt, vec![Syntax::Scalar(5.into())], &[field])
}

fn present(model: &mut Model, field: CellId) -> CellId {
    model.call(Method::IsNot, vec![], &[field])
}

/// An order of a required number changes no type the bottom reads and
/// decides no test below, so a level adds the same work at any depth.
#[test]
fn wide_cases_that_decide_nothing_below_cost_the_same_at_every_level() {
    for branches in [1, 4, 8] {
        let calls = Wide::new("order", branches, NESTED_CASES + 2, false, above_five).calls();
        let step = calls[2] - calls[1];
        assert!((2..=NESTED_CASES).all(|level| calls[level] - calls[level - 1] == step), "{calls:?}");
        assert!(calls[NESTED_CASES] <= 4 * calls[1], "{calls:?}");
        assert_eq!(calls[NESTED_CASES + 1] - calls[NESTED_CASES], step, "{calls:?}");
    }
}

/// Presence of a nullable field narrows the sum below. Every path of
/// outcomes gives it another context, so the paths multiply up to the bound
/// on nesting: at most one more context for each branch and level.
#[test]
fn wide_cases_that_narrow_the_bottom_multiply_by_their_branches() {
    for (branches, depth) in [(1, NESTED_CASES + 1), (4, 3), (8, 2)] {
        let calls = Wide::new("presence", branches, depth, false, present).calls();
        for pair in calls.windows(2) {
            assert!(pair[1] > branches * pair[0] && pair[1] <= (branches + 1) * pair[0] + 1, "{calls:?}");
        }
    }
}

/// The field a level tests is read at the bottom only. Its restriction
/// still reaches that read past the historical depth cutoff.
#[test]
fn a_test_of_a_field_read_below_the_former_bound_still_reaches_it() {
    let depth = NESTED_CASES + 2;
    let mut wide = Wide::new("presence", 1, depth, false, present);
    let calls = wide.calls();
    assert!(calls[depth - 1] > calls[depth - 2], "{calls:?}");
    let below = wide.levels[depth - 2].0;
    for field in [0, 1] {
        let when = present(&mut wide.model, wide.fields[field]);
        let (top, work) = measured(|| wide.model.case(&[(when, below)], below));
        eprintln!("a{field} tested again above {} levels: calls {}", depth - 1, work.calls);
        assert!(work.calls > 1, "a{field}");
        assert_eq!(result_type(&wide.model.cells[&top].1), wide.model.result(below));
    }
}

/// The same types and plans at every level when nothing is left out.
#[test]
fn wide_cases_have_the_same_results_without_shortcuts() {
    type Condition = fn(&mut Model, CellId) -> CellId;
    for (name, branches, depth, condition) in [
        ("order", 1, NESTED_CASES + 2, above_five as Condition),
        ("order", 4, 3, above_five),
        ("presence", 1, NESTED_CASES + 2, present),
        ("presence", 4, 3, present),
    ] {
        let [normal, exhaustive] = [false, true].map(|mode| Wide::new(name, branches, depth, mode, condition));
        assert_eq!(normal.values(), exhaustive.values());
        let (normal, exhaustive) = (normal.calls(), exhaustive.calls());
        assert!(normal.iter().zip(&exhaustive).all(|(normal, all)| normal <= all), "{normal:?} {exhaustive:?}");
    }
}

/// All values of a case can be one expression and the case still says more
/// than that expression alone: either outcome of `p` decides the test inside
/// `value`, while without an outcome the test stays open. And under its own
/// condition a value must be well typed, although alone it is.
#[test]
fn equal_branch_values_are_not_the_type_of_that_value() {
    let mut model = Model::new(false, false);
    let p = model.fields[2];
    let [one, null] = [Some(1), None].map(|value| model.number(value));
    let not = model.call(Method::Not, vec![], &[p]);
    let either = model.call(Method::Or, vec![Syntax::Input(1)], &[p, not]);
    let value = model.case(&[(either, one)], null);
    assert!(model.is_exactly(value, &[Some(1)]), "{}", model.shown(value));
    let same = model.case(&[(p, value)], value);
    assert!(model.is_exactly(same, &[Some(1)]), "{}", model.shown(same));

    let References { bases, fields: [person, thing], numbers: [tier, _] } = references(&mut model);
    let chosen = model.case(&[(p, person)], thing);
    let read = model.save(CellFormula::application(chosen, tier));
    let is_thing = model.call(Method::Is, vec![Syntax::Input(1)], &[chosen, bases[1]]);
    let refused = model.case(&[(is_thing, read)], read);
    let Value::Error(error) = &model.cells[&refused].1.value else { panic!("a metric of the other base applies") };
    assert!(error.message.contains("not applicable to receiver domain"), "{error}");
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
pub(super) struct References {
    pub bases: [CellId; 2],
    pub fields: [CellId; 2],
    pub numbers: [CellId; 2],
}

pub(super) fn references(model: &mut Model) -> References {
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
    // A total result stays independent of the tests at earlier levels.
    if !literal_default {
        assert_eq!(calls[NESTED_CASES], calls[depth - 1], "{calls:?}");
    }
    calls
}

/// All references depend on one number. The first n tests divide that
/// number into n + 1 intervals. Repeating those tests cannot multiply
/// independent choices again, even beyond the former nesting cutoff.
#[test]
fn references_sharing_one_number_follow_its_intervals() {
    let count = NESTED_CASES;
    let calls = reference_chain(count, 2 * count, true);
    for (level, &actual) in calls.iter().enumerate() {
        let intervals = (level + 1).min(count) + 1;
        assert!(actual <= calls[0] * intervals * (level + 1), "{calls:?}");
    }
    assert!(calls[count] > calls[count - 1], "{calls:?}");
    assert!(calls[2 * count - 1] <= 3 * calls[count - 1], "{calls:?}");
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
